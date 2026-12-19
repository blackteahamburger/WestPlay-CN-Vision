//! The companion starts hidden. Its first ready signal, the startup timeout
//! and a manual tray restore can arrive in any order.

use std::sync::Mutex;

use tauri::{AppHandle, Manager, WebviewWindow};
use westplay_host::settings::WindowSettings;

use super::SettingsStore;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Destination {
    Window,
    Taskbar,
    Tray,
}

pub(super) struct Launch(Mutex<Option<Destination>>);

impl Launch {
    pub(super) fn new(set_up: bool, settings: WindowSettings) -> Self {
        // Always show onboarding, including after reinstalling with saved preferences.
        let destination = if !set_up || !settings.start_minimised {
            Destination::Window
        } else if settings.tray {
            Destination::Tray
        } else {
            Destination::Taskbar
        };
        Self(Mutex::new(Some(destination)))
    }

    fn take(&self) -> Option<Destination> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

/// Re-read the live option for each minimise or close request.
pub(super) fn use_tray(app: &AppHandle) -> bool {
    app.try_state::<SettingsStore>().is_some_and(|store| store.shared.get().window.tray)
}

pub(super) fn start(window: &WebviewWindow) {
    let Some(destination) = window.state::<Launch>().take() else { return };
    let result = match destination {
        Destination::Window => window.show().and_then(|()| window.set_focus()),
        // Mark the hidden window minimised before showing its taskbar entry.
        Destination::Taskbar => window.minimize().and_then(|()| window.show()),
        Destination::Tray => window.hide(),
    };
    if let Err(error) = result {
        westplay_host::log!("[window] startup in {destination:?} failed: {error}");
        let _ = window.show();
    } else {
        westplay_host::startup::mark(&format!("app: window startup {destination:?}"));
    }
}

pub(super) fn restore(app: &AppHandle) {
    // A user opening the app from the tray during startup takes precedence.
    let _ = app.state::<Launch>().take();
    if let Some(window) = app.get_webview_window("main") {
        // Showing an iconic window first could send another minimise event.
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_respects_both_options_once_and_never_hides_onboarding() {
        for (start_minimised, tray, expected) in [
            (false, false, Destination::Window),
            (false, true, Destination::Window),
            (true, false, Destination::Taskbar),
            (true, true, Destination::Tray),
        ] {
            let settings = WindowSettings { start_minimised, tray };
            let launch = Launch::new(true, settings);
            assert_eq!(launch.take(), Some(expected));
            assert_eq!(launch.take(), None, "late ready signal or timeout");
            assert_eq!(Launch::new(false, settings).take(), Some(Destination::Window));
        }
    }

    #[test]
    fn restoring_early_cancels_a_pending_minimised_start() {
        let launch = Launch::new(true, WindowSettings { start_minimised: true, tray: true });
        let _ = launch.take();
        assert_eq!(launch.take(), None);
    }
}
