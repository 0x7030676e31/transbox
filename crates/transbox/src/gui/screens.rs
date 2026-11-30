use super::{Event, Pending, Window, theme::*, widgets};
use crate::{log, usage};
use eframe::egui::{self, RichText, Ui};
use std::{process::Command, sync::atomic::Ordering, thread};
use transbox_storage::{MAX_BYTES, Recovery, SaveStage, Store};

pub fn draw(window: &mut Window, ui: &mut Ui) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(MARGIN.0, MARGIN.1))
        .show(ui, |ui| {
            header(ui);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if window.saved.is_some() {
                        saved(window, ui);
                    } else if window.saving.is_some() {
                        saving(window, ui);
                    } else if window.monitor.is_some() {
                        status(window, ui);
                    } else if window.busy {
                        busy(window, ui);
                    } else if window.pending.is_some() {
                        recovery(window, ui);
                    } else if window.reset_screen {
                        reset(window, ui);
                    } else {
                        unlock(window, ui);
                    }
                    if let Some(error) = &window.error {
                        ui.add_space(GAP);
                        widgets::note(ui, error, DANGER);
                    }
                });
        });
}

fn header(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("TRANSBOX").strong().color(ACCENT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            widgets::note(ui, env!("CARGO_PKG_VERSION"), MUTED);
        });
    });
    ui.add_space(GAP);
}

fn unlock(window: &mut Window, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let setup = window.is_setup();
    if setup {
        widgets::title(
            ui,
            "Create local storage",
            "Choose a password for your browser storage.",
        );
    } else {
        widgets::title(
            ui,
            "Unlock local storage",
            "Your history, saved logins and settings.",
        );
    }
    widgets::label(ui, "Password");
    let hint = if setup {
        "At least 12 characters"
    } else {
        "Your storage password"
    };
    let input = widgets::password(ui, &mut window.password, "storage-password", hint);
    if window.focus_password {
        input.request_focus();
        window.focus_password = false;
    }
    if setup {
        ui.add_space(TIGHT);
        widgets::label(ui, "Confirm password");
        widgets::password(
            ui,
            &mut window.confirmation,
            "storage-password-confirmation",
            "Repeat password",
        );
    }
    ui.add_space(TIGHT);
    widgets::label(ui, "Phone");
    device_picker(window, ui);
    if !setup && window.store.as_ref().is_some_and(Store::has_backup) {
        ui.checkbox(&mut window.backup, "Use previous saved copy");
    }
    if window.store.as_ref().is_some_and(Store::needs_recovery) {
        widgets::note(
            ui,
            "Unencrypted working files remain from an interrupted session. Unlock to recover them, or reset storage.",
            WARNING,
        );
    }
    if window.store.as_ref().is_some_and(Store::pending_cleanup) {
        widgets::note(
            ui,
            "The last session was saved, but working files remain. Unlock to finish cleanup.",
            WARNING,
        );
    }
    ui.add_space(GAP);
    let action = if setup {
        "Create & open browser"
    } else {
        "Unlock & open browser"
    };
    if widgets::primary(ui, action) || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
        window.unlock(&ctx);
    }
    if !setup && widgets::link(ui, "Reset local storage…") {
        window.reset_screen = true;
        window.error = None;
    }
    if window.all_time != usage::Amount::default() {
        ui.add_space(TIGHT);
        ui.vertical_centered(|ui| {
            widgets::note(
                ui,
                &format!(
                    "All-time traffic: {} down, {} up",
                    usage::format_bytes(window.all_time.down),
                    usage::format_bytes(window.all_time.up)
                ),
                MUTED,
            );
        });
    }
}

fn device_picker(window: &mut Window, ui: &mut Ui) {
    let selected = window.selected_device();
    let Ok(devices) = window.watcher.devices.lock() else {
        return;
    };
    if let Some(error) = &devices.error {
        widgets::card(ui, |ui| widgets::note(ui, error, DANGER));
        return;
    }
    if devices.list.is_empty() {
        let text = if devices.loaded {
            "No phone found. Connect it by USB and enable USB debugging."
        } else {
            "Looking for phones… The first launch unpacks the browser and takes about a minute."
        };
        widgets::card(ui, |ui| widgets::note(ui, text, MUTED));
        return;
    }
    let current = devices
        .list
        .iter()
        .find(|device| Some(&device.serial) == selected.as_ref());
    let text = current.map_or_else(|| "Choose a phone".to_owned(), |device| device.name());
    ui.add_enabled_ui(window.args.device.is_none(), |ui| {
        egui::ComboBox::from_id_salt("phone")
            .width(ui.available_width())
            .truncate()
            .selected_text(text)
            .show_ui(ui, |ui| {
                for device in &devices.list {
                    let label = if device.ready() {
                        device.name()
                    } else {
                        format!("{} · {}", device.name(), device.hint())
                    };
                    if ui
                        .selectable_label(Some(&device.serial) == selected.as_ref(), label)
                        .clicked()
                    {
                        window.chosen_device = Some(device.serial.clone());
                    }
                }
            });
    });
    if let Some(device) = current.filter(|device| !device.ready()) {
        widgets::note(ui, device.hint(), WARNING);
    }
}

fn busy(window: &mut Window, ui: &mut Ui) {
    widgets::title(
        ui,
        "Starting",
        "The browser opens when your phone is ready.",
    );
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(&window.status);
    });
    ui.add_space(SECTION);
    // Password derivation cannot be interrupted; a session start can.
    if window.session.load(Ordering::Relaxed) && widgets::secondary(ui, "Cancel & quit") {
        window.quit_session();
    }
}

fn status(window: &mut Window, ui: &mut Ui) {
    let Some(monitor) = window.monitor.clone() else {
        return;
    };
    let info = monitor.info();
    if info.connected {
        widgets::title(ui, "Browser is open", "Traffic goes through your phone.");
    } else {
        widgets::title(
            ui,
            "Reconnecting…",
            "Check the USB cable. Traffic is blocked meanwhile.",
        );
    }
    widgets::card(ui, |ui| {
        let (state, color) = if info.connected {
            ("Connected", ACCENT)
        } else {
            ("Disconnected", WARNING)
        };
        widgets::row(ui, "Status", state, color);
        widgets::row(ui, "Phone", &info.device, TEXT);
        widgets::row(
            ui,
            "Phone network",
            info.network.as_deref().unwrap_or("Unknown"),
            TEXT,
        );
    });
    ui.add_space(GAP);
    let totals = monitor.usage().totals();
    widgets::card(ui, |ui| {
        egui::Grid::new("usage")
            .num_columns(3)
            .min_col_width((ui.available_width() - 20.0) / 3.0)
            .spacing([10.0, 8.0])
            .show(ui, |ui| {
                for heading in ["Traffic", "Down", "Up"] {
                    widgets::label(ui, heading);
                }
                ui.end_row();
                for (name, amount) in [
                    ("This session", totals.session),
                    ("This month", totals.month),
                    ("All time", totals.all_time),
                ] {
                    ui.label(name);
                    ui.label(usage::format_bytes(amount.down));
                    ui.label(usage::format_bytes(amount.up));
                    ui.end_row();
                }
            });
    });
    widgets::note(
        ui,
        "Counted by Transbox; your carrier's figures will differ.",
        MUTED,
    );
    ui.add_space(GAP);
    if widgets::primary(ui, "Show browser") {
        window.control.focus.store(true, Ordering::Relaxed);
    }
    if widgets::secondary(ui, "Quit & save") {
        window.quit_session();
    }
    ui.columns(2, |columns| {
        if widgets::link(&mut columns[0], "Open log") {
            open_log(window);
        }
        if widgets::link(&mut columns[1], "Reset traffic totals")
            && let Err(error) = monitor.usage().reset()
        {
            window.error = Some(format!("{error:#}"));
        }
    });
}

fn open_log(window: &mut Window) {
    let program = if cfg!(windows) {
        "notepad.exe"
    } else {
        "xdg-open"
    };
    match Command::new(program)
        .arg(window.directory.join(log::FILE))
        .spawn()
    {
        // Reap the viewer whenever it exits.
        Ok(mut child) => drop(thread::spawn(move || child.wait())),
        Err(error) => window.error = Some(format!("Opening the log: {error}")),
    }
}

fn saving(window: &mut Window, ui: &mut Ui) {
    widgets::title(
        ui,
        "Saving your browser",
        "Keep Transbox running until this finishes.",
    );
    let (fraction, text) = match window.saving {
        Some(SaveStage::Packing { done, total }) => (
            0.8 * done as f32 / total.max(1) as f32,
            format!(
                "Packing {} of {}",
                usage::format_bytes(done),
                usage::format_bytes(total)
            ),
        ),
        Some(SaveStage::Encrypting) => (0.82, "Encrypting…".to_owned()),
        Some(SaveStage::Writing) => (0.9, "Writing to disk…".to_owned()),
        _ => (0.96, "Removing working files…".to_owned()),
    };
    ui.add(
        egui::ProgressBar::new(fraction)
            .desired_height(10.0)
            .fill(ACCENT),
    );
    ui.add_space(TIGHT);
    widgets::label(ui, &text);
}

fn saved(window: &mut Window, ui: &mut Ui) {
    let Some((_, size)) = window.saved else {
        return;
    };
    widgets::title(ui, "Saved & locked", "Your browser data is encrypted.");
    if size >= MAX_BYTES / 4 * 3 {
        widgets::note(
            ui,
            &format!(
                "The profile is {} of {} MiB. Clear site data in the browser before it reaches the limit.",
                size / 1024 / 1024,
                MAX_BYTES / 1024 / 1024
            ),
            WARNING,
        );
        ui.add_space(GAP);
        if widgets::primary(ui, "Close") {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

fn recovery(window: &mut Window, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let size = window.pending.as_ref().map_or(0, |pending| pending.size);
    let oversized = size > MAX_BYTES;
    widgets::title(
        ui,
        "Recover your session",
        "An interrupted shutdown left unencrypted working files. Recover them, or discard them and use the last saved copy.",
    );
    widgets::label(ui, "Phone");
    device_picker(window, ui);
    ui.add_space(GAP);
    let recover = if oversized {
        widgets::note(
            ui,
            &format!(
                "This session is {} MiB, over the {} MiB limit. Clearing site data removes offline files and site databases, and may sign you out of some sites. History, bookmarks, cookies and saved logins stay.",
                size.div_ceil(1024 * 1024),
                MAX_BYTES / 1024 / 1024
            ),
            WARNING,
        );
        "Clear site data & recover"
    } else {
        "Recover unsaved session"
    };
    if widgets::primary(ui, recover)
        && let Some(Pending {
            store, unlocked, ..
        }) = window.pending.take()
    {
        window.confirm_discard = false;
        window.start_session(store, unlocked, Recovery::Unsaved, oversized, &ctx);
    }
    if !window.confirm_discard {
        if widgets::secondary(ui, "Use last saved copy instead") {
            window.confirm_discard = true;
        }
    } else {
        widgets::note(ui, "Unsaved changes will be permanently discarded.", DANGER);
        if widgets::danger(ui, true, "Discard unsaved changes & continue")
            && let Some(Pending {
                store, unlocked, ..
            }) = window.pending.take()
        {
            window.confirm_discard = false;
            window.start_session(store, unlocked, Recovery::Saved, false, &ctx);
        }
    }
    if widgets::link(ui, "Cancel")
        && let Some(pending) = window.pending.take()
    {
        window.store = Some(pending.store);
        window.confirm_discard = false;
    }
}

fn reset(window: &mut Window, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    widgets::title(
        ui,
        "Reset local storage",
        "This deletes your browser history, saved logins, settings, encrypted backup and any interrupted session. It cannot be undone.",
    );
    widgets::label(ui, "Type RESET to confirm");
    widgets::input(
        ui,
        &mut window.reset_text,
        "reset-confirmation",
        "RESET",
        false,
    );
    ui.add_space(GAP);
    if widgets::danger(
        ui,
        window.reset_text == "RESET",
        "Delete local browser data",
    ) && let Some(store) = window.store.take()
    {
        let sender = window.sender.clone();
        window.busy = true;
        window.session.store(false, Ordering::Relaxed);
        window.status = "Resetting local storage…".into();
        thread::spawn(move || {
            let result = store.reset();
            let _ = sender.send(Event::Reset(store, result));
            ctx.request_repaint();
        });
    }
    if widgets::secondary(ui, "Cancel") {
        window.reset_screen = false;
        window.reset_text.clear();
    }
}
