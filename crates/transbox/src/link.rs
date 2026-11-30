//! Keeps one phone tunnel alive behind the broker, reconnecting after USB loss.
use crate::{adb, proxy, usage::Usage};
use anyhow::{Context, Result};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use transbox_core::Traffic;

const HEARTBEAT_EVERY: Duration = Duration::from_secs(2);
/// Consecutive missed heartbeats before the tunnel is rebuilt.
const MISSES_ALLOWED: u32 = 3;
const RETRY_EVERY: Duration = Duration::from_secs(2);
const REFRESH_EVERY: Duration = Duration::from_secs(10);
/// How long a phone may stay missing before the ADB server is restarted.
const RESTART_ADB_AFTER: Duration = Duration::from_secs(20);

#[derive(Clone, Debug)]
pub struct Info {
    pub connected: bool,
    pub serial: String,
    pub device: String,
    pub network: Option<String>,
}

/// What the interface may observe and change while a session runs.
pub struct Monitor {
    info: Mutex<Info>,
    usage: Mutex<Usage>,
}

impl Monitor {
    pub fn info(&self) -> Info {
        lock(&self.info).clone()
    }

    pub fn usage(&self) -> MutexGuard<'_, Usage> {
        lock(&self.usage)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn start_phone(
    adb: adb::Adb,
    runtime: &std::path::Path,
) -> Result<(adb::PhoneSession, proxy::Upstream)> {
    let mut token = [0; 32];
    getrandom::fill(&mut token).map_err(|e| anyhow::anyhow!("Generating session token: {e}"))?;
    let token_hex: String = token.iter().map(|b| format!("{b:02x}")).collect();
    let phone = adb::PhoneSession::start(adb, runtime, &token_hex)?;
    let upstream = proxy::Upstream {
        port: phone.port,
        token,
    };
    upstream
        .heartbeat()
        .context("checking Android relay over USB")?;
    Ok((phone, upstream))
}

pub struct Link {
    pub port: u16,
    pub monitor: Arc<Monitor>,
    alive: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    supervisor: Option<JoinHandle<()>>,
}

impl Link {
    /// Connect once; afterwards only the same device serial is reconnected.
    pub fn connect(
        executable: PathBuf,
        device: Option<&str>,
        runtime: PathBuf,
        usage_file: Option<PathBuf>,
    ) -> Result<Self> {
        let adb = adb::select(executable.clone(), device)?;
        let (serial, name) = (adb.serial.clone(), adb.name.clone());
        log!("USB device: {name}");
        let (phone, upstream) = start_phone(adb, &runtime)?;
        let traffic = Arc::new(Traffic::default());
        let broker = proxy::Broker::start(traffic.clone())?;
        broker.connect(Some(upstream));
        let monitor = Arc::new(Monitor {
            info: Mutex::new(Info {
                connected: true,
                serial: serial.clone(),
                device: name,
                network: phone.adb.network(),
            }),
            usage: Mutex::new(Usage::open(usage_file, traffic)),
        });
        let port = broker.port;
        let alive = Arc::new(AtomicBool::new(true));
        let stop = Arc::new(AtomicBool::new(false));
        let (shared, broker_alive, stopping) = (monitor.clone(), alive.clone(), stop.clone());
        let supervisor = thread::spawn(move || {
            Supervisor {
                executable,
                serial,
                runtime,
                broker,
                monitor: shared,
                stop: stopping,
            }
            .run(phone, upstream);
            broker_alive.store(false, Ordering::Relaxed);
        });
        Ok(Self {
            port,
            monitor,
            alive,
            stop,
            supervisor: Some(supervisor),
        })
    }

    /// False only if the local proxy itself failed; USB loss is recoverable.
    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(supervisor) = self.supervisor.take() {
            let _ = supervisor.join();
        }
        if let Err(error) = self.monitor.usage().save() {
            log!("Could not save usage totals: {error:#}");
        }
    }
}

struct Supervisor {
    executable: PathBuf,
    serial: String,
    runtime: PathBuf,
    broker: proxy::Broker,
    monitor: Arc<Monitor>,
    stop: Arc<AtomicBool>,
}

impl Supervisor {
    fn running(&self) -> bool {
        !self.stop.load(Ordering::Relaxed) && self.broker.alive()
    }

    /// Returns early when asked to stop.
    fn pause(&self, duration: Duration) {
        let deadline = Instant::now() + duration;
        while self.running() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn run(&self, phone: adb::PhoneSession, mut upstream: proxy::Upstream) {
        let mut phone = Some(phone);
        let mut misses = 0;
        let mut refreshed = Instant::now();
        let mut outage = Outage::new();
        while self.running() {
            if let Some(session) = &phone {
                self.pause(HEARTBEAT_EVERY);
                if !self.running() {
                    break;
                }
                match upstream.heartbeat() {
                    Ok(()) => {
                        misses = 0;
                        lock(&self.monitor.info).connected = true;
                    }
                    Err(error) => {
                        misses += 1;
                        log!("Phone heartbeat missed ({misses}/{MISSES_ALLOWED}): {error}");
                    }
                }
                if misses >= MISSES_ALLOWED {
                    log!("Phone tunnel lost; reconnecting. Browser traffic is blocked meanwhile.");
                    self.broker.connect(None);
                    lock(&self.monitor.info).connected = false;
                    phone = None;
                    outage = Outage::new();
                } else if refreshed.elapsed() >= REFRESH_EVERY {
                    let network = session.adb.network();
                    lock(&self.monitor.info).network = network;
                    if let Err(error) = self.monitor.usage().save() {
                        log!("Could not save usage totals: {error:#}");
                    }
                    refreshed = Instant::now();
                }
            } else {
                let attempt = adb::select(self.executable.clone(), Some(&self.serial))
                    .and_then(|adb| start_phone(adb, &self.runtime));
                match attempt {
                    Ok((session, new)) => {
                        upstream = new;
                        self.broker.connect(Some(new));
                        let network = session.adb.network();
                        let mut info = lock(&self.monitor.info);
                        info.connected = true;
                        info.network = network;
                        drop(info);
                        phone = Some(session);
                        misses = 0;
                        log!("Phone tunnel restored.");
                    }
                    Err(error) => {
                        self.recover(&mut outage, format!("{error:#}"));
                        self.pause(RETRY_EVERY);
                    }
                }
            }
        }
        self.broker.connect(None);
    }

    /// Record why reconnecting fails and, once per outage, unstick ADB.
    fn recover(&self, outage: &mut Outage, error: String) {
        if outage.error != error {
            log!("Still reconnecting: {error}");
            outage.error = error;
        }
        if !outage.restarted && outage.since.elapsed() >= RESTART_ADB_AFTER {
            outage.restarted = true;
            if let Err(error) = adb::restart_if_no_devices(&self.executable) {
                log!("Could not restart ADB: {error:#}");
            }
        }
    }
}

/// One period without a phone.
struct Outage {
    since: Instant,
    restarted: bool,
    error: String,
}

impl Outage {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            restarted: false,
            error: String::new(),
        }
    }
}
