//! Loopback SOCKS entry point. Its port outlives individual phone tunnels.
use anyhow::{Context, Result};
use std::{
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};
use transbox_core::Traffic;

/// The authenticated end of one ADB forwarding rule.
#[derive(Clone, Copy)]
pub struct Upstream {
    pub port: u16,
    pub token: [u8; 32],
}

impl Upstream {
    fn open(&self, operation: u8, timeout: Duration) -> std::io::Result<TcpStream> {
        let mut stream = TcpStream::connect_timeout(
            &SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)),
            Duration::from_secs(2),
        )?;
        transbox_core::authenticate_within(&mut stream, &self.token, operation, timeout)?;
        Ok(stream)
    }

    pub fn heartbeat(&self) -> std::io::Result<()> {
        self.open(transbox_core::HEARTBEAT, Duration::from_secs(3))
            .map(drop)
    }
}

pub struct Broker {
    pub port: u16,
    upstream: Arc<Mutex<Option<Upstream>>>,
    running: Arc<AtomicBool>,
}

impl Broker {
    pub fn start(traffic: Arc<Traffic>) -> Result<Self> {
        let listener =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).context("opening the local proxy port")?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let upstream = Arc::new(Mutex::new(None::<Upstream>));
        let running = Arc::new(AtomicBool::new(true));
        let (current, alive) = (upstream.clone(), running.clone());
        let active = Arc::new(AtomicUsize::new(0));
        thread::spawn(move || {
            while alive.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((client, _)) => {
                        // Without a phone the connection is refused. There is
                        // deliberately no other route.
                        let Some(upstream) = current.lock().ok().and_then(|guard| *guard) else {
                            continue;
                        };
                        if active.load(Ordering::Relaxed) >= 128 {
                            continue;
                        }
                        active.fetch_add(1, Ordering::Relaxed);
                        let (active, traffic) = (active.clone(), traffic.clone());
                        thread::spawn(move || {
                            forward(client, upstream, traffic);
                            active.fetch_sub(1, Ordering::Relaxed);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(20))
                    }
                    Err(e) => {
                        log!("Local proxy stopped: {e}");
                        alive.store(false, Ordering::Relaxed);
                    }
                }
            }
        });
        Ok(Self {
            port,
            upstream,
            running,
        })
    }

    pub fn connect(&self, upstream: Option<Upstream>) {
        if let Ok(mut current) = self.upstream.lock() {
            *current = upstream;
        }
    }

    pub fn alive(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }
}

impl Drop for Broker {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
    }
}

fn forward(client: TcpStream, upstream: Upstream, traffic: Arc<Traffic>) {
    let result = (|| -> std::io::Result<()> {
        let remote = upstream.open(transbox_core::CONNECT, transbox_core::HANDSHAKE_TIMEOUT)?;
        remote.set_nodelay(true)?;
        client.set_nodelay(true)?;
        transbox_core::bridge_counted(client, remote, Some(traffic))?;
        Ok(())
    })();
    // Per-site failures are normal. Never retry through a desktop connection.
    if let Err(error) = result
        && !matches!(
            error.kind(),
            std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::BrokenPipe
        )
    {
        log!("Tunnel stream ended: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn refuses_without_a_phone_and_keeps_its_port_across_upstreams() {
        let broker = Broker::start(Arc::new(Traffic::default())).unwrap();
        let address = (Ipv4Addr::LOCALHOST, broker.port);
        let mut refused = TcpStream::connect(address).unwrap();
        refused
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        assert!(matches!(refused.read(&mut [0]), Ok(0) | Err(_)));

        for round in [1u8, 2] {
            let relay = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            broker.connect(Some(Upstream {
                port: relay.local_addr().unwrap().port(),
                token: [round; 32],
            }));
            let server = thread::spawn(move || {
                let (mut stream, _) = relay.accept().unwrap();
                transbox_core::accept_auth(&mut stream, &[round; 32]).unwrap();
                stream.write_all(&[round]).unwrap();
            });
            let mut client = TcpStream::connect(address).unwrap();
            let mut answer = [0];
            client.read_exact(&mut answer).unwrap();
            assert_eq!(answer, [round]);
            server.join().unwrap();
        }
    }
}
