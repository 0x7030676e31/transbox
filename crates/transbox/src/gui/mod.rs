//! The launcher window: unlock, session status and saving.
mod icon;
mod screens;
mod theme;
#[cfg(windows)]
mod titlebar;
mod tray;
mod widgets;

use crate::{Args, adb, assets, instance, link, log, session, settings, usage};
use anyhow::{Context, Result};
use eframe::egui;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use transbox_storage::{MAX_BYTES, OpenStore, Recovery, SaveStage, Store, Unlocked};
use zeroize::{Zeroize, Zeroizing};

/// How long the confirmation stays up before the launcher exits.
const SAVED_PAUSE: Duration = Duration::from_millis(1500);

enum Event {
    Unlocked(Store, Result<Unlocked>),
    Progress(String),
    Started(Arc<link::Monitor>),
    Saving(SaveStage),
    Finished(Store, Result<Option<u64>>),
    Reset(Store, Result<()>),
}

/// An unlocked profile waiting for the user's recovery decision.
struct Pending {
    store: Store,
    unlocked: Unlocked,
    size: u64,
}

#[derive(Default)]
struct Devices {
    list: Vec<adb::Device>,
    error: Option<String>,
    loaded: bool,
}

/// Refreshes the phone list while the window is waiting for the user.
struct DeviceWatcher {
    devices: Arc<Mutex<Devices>>,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
}

impl DeviceWatcher {
    fn start(args: &Args, ctx: egui::Context) -> Self {
        let devices = Arc::new(Mutex::new(Devices::default()));
        let paused = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let (shared, pause, stop) = (devices.clone(), paused.clone(), stopped.clone());
        let (runtime, executable) = (args.runtime.clone(), args.adb.clone());
        thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if !pause.load(Ordering::Relaxed) {
                    let result = (|| -> Result<Vec<adb::Device>> {
                        let executable = match &executable {
                            Some(path) => path.clone(),
                            None => assets::Runtime::open(runtime.as_deref())?.adb_path(),
                        };
                        adb::usb_devices(&executable)
                    })();
                    if let Ok(mut current) = shared.lock() {
                        let (list, error) = match result {
                            Ok(list) => (list, None),
                            Err(error) => (Vec::new(), Some(format!("{error:#}"))),
                        };
                        if !current.loaded || current.list != list || current.error != error {
                            *current = Devices {
                                list,
                                error,
                                loaded: true,
                            };
                            ctx.request_repaint();
                        }
                    }
                }
                thread::sleep(Duration::from_secs(2));
            }
        });
        Self {
            devices,
            paused,
            stopped,
        }
    }
}

impl Drop for DeviceWatcher {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

/// The phone a new session would use: the user's choice, else the only ready one.
fn effective_device(devices: &[adb::Device], chosen: Option<&str>) -> Option<String> {
    if let Some(chosen) = chosen
        && devices.iter().any(|device| device.serial == chosen)
    {
        return Some(chosen.to_owned());
    }
    let mut ready = devices.iter().filter(|device| device.ready());
    match (ready.next(), ready.next()) {
        (Some(only), None) => Some(only.serial.clone()),
        _ => None,
    }
}

pub fn run(args: Args, running: Arc<AtomicBool>) -> Result<()> {
    let directory = args
        .data_dir
        .clone()
        .map(Ok)
        .unwrap_or_else(transbox_storage::default_directory)?;
    let store = match Store::open(&directory)? {
        OpenStore::Acquired(store) => store,
        OpenStore::Busy => return instance::focus_existing(&directory),
    };
    log::open(store.directory());
    log!("Transbox {} started", env!("CARGO_PKG_VERSION"));
    let control = instance::Control::start(store.directory())?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Transbox")
            .with_inner_size(theme::WINDOW)
            .with_min_inner_size(theme::WINDOW)
            .with_resizable(false)
            .with_maximize_button(false)
            .with_icon(egui::IconData {
                // Windows scales this down for the title bar and taskbar, so
                // the lines are a little heavier than the drawing's finest.
                rgba: icon::render(256, 4.6, None),
                width: 256,
                height: 256,
            }),
        renderer: eframe::Renderer::Glow,
        centered: true,
        // Centring ignores the title bar and taskbar; sit higher so that the
        // bottom stays visible on small scaled displays.
        window_builder: Some(Box::new(|builder| match builder.position {
            Some(position) => builder.with_position([position.x, (position.y - 40.0).max(0.0)]),
            None => builder,
        })),
        ..Default::default()
    };
    eframe::run_native(
        "Transbox",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            #[cfg(windows)]
            titlebar::darken(cc);
            Ok(Box::new(Window::new(
                store,
                args,
                running,
                control,
                cc.egui_ctx.clone(),
            )))
        }),
    )
    .map_err(|error| anyhow::anyhow!("Opening launcher window: {error}"))
}

struct Window {
    // Stop IPC before dropping the store lock: a new controller must not have
    // its descriptor removed by the preceding instance's cleanup.
    control: instance::Control,
    store: Option<Store>,
    directory: PathBuf,
    args: Args,
    /// Cleared by Ctrl+C or a termination signal.
    running: Arc<AtomicBool>,
    /// Cleared to end the current session and save.
    session: Arc<AtomicBool>,
    sender: mpsc::Sender<Event>,
    receiver: mpsc::Receiver<Event>,
    watcher: DeviceWatcher,
    tray: Option<tray::Tray>,
    chosen_device: Option<String>,
    password: String,
    confirmation: String,
    reset_text: String,
    error: Option<String>,
    status: String,
    busy: bool,
    monitor: Option<Arc<link::Monitor>>,
    saving: Option<SaveStage>,
    saved: Option<(Instant, u64)>,
    all_time: usage::Amount,
    closing: bool,
    reset_screen: bool,
    backup: bool,
    pending: Option<Pending>,
    confirm_discard: bool,
    focus_password: bool,
}

impl Window {
    fn new(
        store: Store,
        args: Args,
        running: Arc<AtomicBool>,
        control: instance::Control,
        ctx: egui::Context,
    ) -> Self {
        let backup = !store.exists() && store.has_backup();
        let directory = store.directory().to_owned();
        let (sender, receiver) = mpsc::channel();
        let mut window = Self {
            watcher: DeviceWatcher::start(&args, ctx.clone()),
            tray: tray::Tray::new(ctx),
            chosen_device: args
                .device
                .clone()
                .or_else(|| settings::last_device(&directory)),
            store: Some(store),
            directory,
            args,
            running,
            session: Arc::new(AtomicBool::new(false)),
            control,
            sender,
            receiver,
            password: String::new(),
            confirmation: String::new(),
            reset_text: String::new(),
            error: None,
            status: String::new(),
            busy: false,
            monitor: None,
            saving: None,
            saved: None,
            all_time: usage::Amount::default(),
            closing: false,
            reset_screen: false,
            backup,
            pending: None,
            confirm_discard: false,
            focus_password: true,
        };
        window.read_usage();
        window
    }

    fn read_usage(&mut self) {
        let path = self.directory.join(usage::FILE);
        self.all_time = usage::Usage::open(Some(path), Default::default())
            .totals()
            .all_time;
    }

    fn is_setup(&self) -> bool {
        self.store
            .as_ref()
            .is_some_and(|s| !s.exists() && !s.has_backup() && !s.has_working_files())
    }

    fn selected_device(&self) -> Option<String> {
        if self.args.device.is_some() {
            return self.args.device.clone();
        }
        let devices = self.watcher.devices.lock().ok()?;
        effective_device(&devices.list, self.chosen_device.as_deref())
    }

    fn unlock(&mut self, ctx: &egui::Context) {
        let setup = self.is_setup();
        if setup && self.password.chars().count() < 12 {
            self.error = Some("Use at least 12 characters for your password.".into());
            return;
        }
        if setup && self.password != self.confirmation {
            self.error = Some("The passwords do not match.".into());
            return;
        }
        let Some(store) = self.store.take() else {
            return;
        };
        let password = Zeroizing::new(std::mem::take(&mut self.password));
        self.confirmation.zeroize();
        self.confirmation.clear();
        self.busy = true;
        self.closing = false;
        self.error = None;
        self.status = if setup {
            "Creating protected storage…"
        } else {
            "Unlocking your browser…"
        }
        .into();
        let (sender, ctx, backup) = (self.sender.clone(), ctx.clone(), self.backup);
        thread::spawn(move || {
            let result = if setup {
                store.create(&password)
            } else {
                store.unlock(&password, backup)
            };
            drop(password);
            let _ = sender.send(Event::Unlocked(store, result));
            ctx.request_repaint();
        });
    }

    fn start_session(
        &mut self,
        store: Store,
        unlocked: Unlocked,
        recovery: Recovery,
        clear_site_data: bool,
        ctx: &egui::Context,
    ) {
        self.busy = true;
        self.closing = false;
        self.error = None;
        self.status = "Preparing your browser…".into();
        self.session = Arc::new(AtomicBool::new(true));
        let device = self.selected_device();
        let (sender, ctx, args, running, focus) = (
            self.sender.clone(),
            ctx.clone(),
            self.args.clone(),
            self.session.clone(),
            self.control.focus.clone(),
        );
        thread::spawn(move || {
            let send = |event| {
                let _ = sender.send(event);
                ctx.request_repaint();
            };
            let progress = |text: &str| send(Event::Progress(text.to_owned()));
            let result = (|| -> Result<Option<u64>> {
                // Connect first: a missing phone must leave storage untouched.
                let connected = session::connect(
                    &args,
                    device.as_deref(),
                    Some(store.directory()),
                    &running,
                    progress,
                )?;
                let serial = connected.link.monitor.info().serial;
                if let Err(error) = settings::remember_device(store.directory(), &serial) {
                    log!("Could not remember the device: {error:#}");
                }
                if clear_site_data {
                    progress("Clearing site data…");
                    store.clear_site_data()?;
                }
                let profile = store.prepare(&unlocked, recovery)?;
                let monitor = connected.link.monitor.clone();
                let outcome = session::browse(
                    &args,
                    &connected,
                    &profile,
                    running,
                    focus,
                    progress,
                    || send(Event::Started(monitor.clone())),
                );
                if !outcome.safe_to_save {
                    outcome.result.context("Working files remain unencrypted. Close Chromium and recover the session on next unlock.")?;
                    anyhow::bail!("The browser did not close cleanly.");
                }
                if !outcome.started {
                    // No browser ran: keep the vault and backup as they were. An
                    // unsaved session being recovered stays for the next attempt.
                    if matches!(recovery, Recovery::Saved) {
                        store.discard()?;
                    }
                    outcome.result?;
                    return Ok(None);
                }
                // The browser is gone, so the phone is no longer needed.
                drop(connected);
                let size = store.working_size().unwrap_or(0);
                let mut shown = None;
                store
                    .save_with_progress(&unlocked, |stage| {
                        // Thousands of files must not become thousands of repaints.
                        let step = match stage {
                            SaveStage::Packing { done, total } => {
                                (0, done * 100 / total.max(1))
                            }
                            SaveStage::Encrypting => (1, 0),
                            SaveStage::Writing => (2, 0),
                            SaveStage::Cleaning => (3, 0),
                        };
                        if shown != Some(step) {
                            shown = Some(step);
                            send(Event::Saving(stage));
                        }
                    })
                    .context("Could not finish locking storage. Working files remain unencrypted; unlock again to recover them.")?;
                outcome.result?;
                Ok(Some(size))
            })();
            drop(unlocked);
            if let Err(error) = &result {
                log!("Session ended: {error:#}");
            }
            send(Event::Finished(store, result));
        });
    }

    /// End the session; the worker then closes the browser and saves.
    fn quit_session(&mut self) {
        if self.saving.is_none() {
            self.closing = true;
            self.session.store(false, Ordering::Relaxed);
            self.status = "Closing and saving…".into();
        }
    }

    fn show(ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.receiver.try_recv() {
            match event {
                Event::Unlocked(store, result) => {
                    self.busy = false;
                    match result {
                        Ok(unlocked) if self.closing => {
                            self.store = Some(store);
                            drop(unlocked);
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Ok(unlocked) if store.needs_recovery() => {
                            let size = store.working_size().unwrap_or(0);
                            self.pending = Some(Pending {
                                store,
                                unlocked,
                                size,
                            });
                        }
                        Ok(unlocked) => {
                            self.start_session(store, unlocked, Recovery::Saved, false, ctx)
                        }
                        Err(error) => {
                            self.store = Some(store);
                            self.error = Some(format!("{error:#}"));
                            self.focus_password = true;
                        }
                    }
                }
                Event::Progress(text) => self.status = text,
                Event::Started(monitor) => {
                    self.monitor = Some(monitor);
                    if !self.args.show_status {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    }
                }
                Event::Saving(stage) => {
                    if self.saving.is_none() {
                        Self::show(ctx);
                    }
                    self.saving = Some(stage);
                    self.monitor = None;
                }
                Event::Finished(store, result) => {
                    let clean_cancel = self.closing && !store.has_working_files();
                    self.store = Some(store);
                    self.busy = false;
                    self.monitor = None;
                    self.saving = None;
                    self.read_usage();
                    match result {
                        Ok(Some(size)) => self.saved = Some((Instant::now(), size)),
                        Ok(None) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                        Err(_) if clean_cancel => {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close)
                        }
                        Err(error) => {
                            self.error = Some(format!("{error:#}"));
                            self.closing = false;
                            self.focus_password = true;
                            Self::show(ctx);
                        }
                    }
                }
                Event::Reset(store, result) => {
                    self.store = Some(store);
                    self.busy = false;
                    self.reset_screen = false;
                    self.backup = false;
                    self.password.zeroize();
                    self.password.clear();
                    self.confirmation.zeroize();
                    self.confirmation.clear();
                    self.reset_text.clear();
                    self.focus_password = true;
                    self.error = result.err().map(|e| format!("{e:#}"));
                }
            }
        }
    }
}

impl eframe::App for Window {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::BACKGROUND.to_normalized_gamma_f32()
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.events(ctx);
        // Usage counters and the connection state change while visible.
        ctx.request_repaint_after(Duration::from_millis(250));
        self.watcher
            .paused
            .store(self.busy || self.saved.is_some(), Ordering::Relaxed);

        // While browsing, a second launch asks for the browser instead.
        if self.monitor.is_none() && self.control.focus.swap(false, Ordering::Relaxed) {
            Self::show(ctx);
        }
        let commands: Vec<_> = self.tray.iter().flat_map(tray::Tray::commands).collect();
        for command in commands {
            match command {
                tray::Command::Show => Self::show(ctx),
                tray::Command::Browser => {
                    if self.monitor.is_some() {
                        self.control.focus.store(true, Ordering::Relaxed);
                    } else {
                        Self::show(ctx);
                    }
                }
                tray::Command::Quit => {
                    if self.busy {
                        self.quit_session();
                    } else {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
        }
        let state = if self.saving.is_some() {
            tray::State::Saving
        } else {
            match &self.monitor {
                Some(monitor) if monitor.info().connected => tray::State::Connected,
                Some(_) => tray::State::Reconnecting,
                None => tray::State::Idle,
            }
        };
        if let Some(tray) = &mut self.tray {
            tray.set_state(state);
        }

        if ctx.input(|i| i.viewport().close_requested()) && self.busy {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.monitor.is_some() && self.tray.is_some() {
                // Closing the status window keeps browsing; the tray quits.
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            } else {
                self.quit_session();
            }
        }
        if !self.running.load(Ordering::Relaxed) {
            if self.busy {
                self.quit_session();
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if let Some((since, size)) = self.saved
            && size < MAX_BYTES / 4 * 3
            && since.elapsed() >= SAVED_PAUSE
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        screens::draw(self, ui);
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.password.zeroize();
        self.confirmation.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_choice_or_the_only_ready_phone() {
        let device = |serial: &str, state: &str| adb::Device::for_test(serial, state);
        let devices = [device("a", "device"), device("b", "device")];
        assert_eq!(effective_device(&devices, None), None);
        assert_eq!(effective_device(&devices, Some("b")).as_deref(), Some("b"));
        let devices = [device("a", "device"), device("b", "unauthorized")];
        assert_eq!(
            effective_device(&devices, Some("gone")).as_deref(),
            Some("a")
        );
        assert_eq!(effective_device(&[], Some("gone")), None);
    }
}
