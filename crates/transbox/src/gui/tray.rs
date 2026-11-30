//! Notification-area icon on Windows. Other platforms keep the window only.
#[derive(Clone, Copy)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Command {
    Show,
    Browser,
    Quit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Connected,
    Reconnecting,
    Saving,
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    pub struct Tray;
    impl Tray {
        pub fn new(_ctx: eframe::egui::Context) -> Option<Self> {
            None
        }
        pub fn commands(&self) -> Vec<Command> {
            Vec::new()
        }
        pub fn set_state(&mut self, _state: State) {}
    }
}

#[cfg(windows)]
mod platform {
    use super::{super::icon, *};
    use eframe::egui::Context;
    use std::sync::{Arc, mpsc};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
        menu::{Menu, MenuEvent, MenuItem},
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};

    pub struct Tray {
        icon: TrayIcon,
        commands: mpsc::Receiver<Command>,
        state: State,
    }

    impl Tray {
        /// Must be called on the thread that runs the window's message loop.
        pub fn new(ctx: Context) -> Option<Self> {
            match Self::create(ctx) {
                Ok(tray) => Some(tray),
                Err(error) => {
                    log!("System tray unavailable: {error:#}");
                    None
                }
            }
        }

        fn create(ctx: Context) -> anyhow::Result<Self> {
            let show = MenuItem::new("Show status", true, None);
            let browser = MenuItem::new("Show browser", true, None);
            let quit = MenuItem::new("Quit && save", true, None);
            let menu = Menu::new();
            menu.append_items(&[&show, &browser, &quit])?;
            let icon = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_icon(image(State::Idle)?)
                .with_tooltip(tooltip(State::Idle))
                .build()?;
            let (sender, commands) = mpsc::channel();
            let (menu_sender, menu_ctx) = (sender.clone(), ctx.clone());
            let (show, browser, quit) =
                (show.id().clone(), browser.id().clone(), quit.id().clone());
            MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
                let command = if event.id == show {
                    Command::Show
                } else if event.id == browser {
                    Command::Browser
                } else if event.id == quit {
                    Command::Quit
                } else {
                    return;
                };
                let _ = menu_sender.send(command);
                menu_ctx.request_repaint();
            })));
            TrayIconEvent::set_event_handler(Some(move |event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    let _ = sender.send(Command::Show);
                    ctx.request_repaint();
                }
            }));
            Ok(Self {
                icon,
                commands,
                state: State::Idle,
            })
        }

        pub fn commands(&self) -> Vec<Command> {
            self.commands.try_iter().collect()
        }

        pub fn set_state(&mut self, state: State) {
            if self.state != state {
                self.state = state;
                if let Ok(image) = image(state) {
                    let _ = self.icon.set_icon(Some(image));
                }
                let _ = self.icon.set_tooltip(Some(tooltip(state)));
            }
        }
    }

    fn tooltip(state: State) -> &'static str {
        match state {
            State::Idle => "Transbox",
            State::Connected => "Transbox: connected through your phone",
            State::Reconnecting => "Transbox: reconnecting, traffic blocked",
            State::Saving => "Transbox: saving",
        }
    }

    /// The application icon, with a mark whose colour reflects the state.
    fn image(state: State) -> anyhow::Result<Icon> {
        let dot = match state {
            State::Idle => None,
            State::Connected => Some([63, 211, 95]),
            State::Reconnecting => Some([255, 176, 32]),
            State::Saving => Some([76, 157, 255]),
        };
        // The notification area's own size (24 pixels at 150% scaling).
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
        let weight = if size >= 32 { 4.2 } else { 5.0 };
        Ok(Icon::from_rgba(
            icon::render(size, weight, dot),
            size,
            size,
        )?)
    }
}

pub use platform::Tray;
