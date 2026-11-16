//! Card Q8c: raise the main window when a notification is clicked.
//!
//! `QWindow::raise` and `requestActivate` live in Qt, not in QML, so the call
//! goes through the small C++ shim in `window_alert.cpp`. It runs on the GUI
//! thread only: the shell's pump Timer (main.qml -> `Shell::pumpAlerts`)
//! drains the notification clicks and calls [`raise`].
//!
//! There is no urgency hint. Card t_199ca5b3 (owner decision 2026-11-15)
//! withdrew `QWindow::alert(0)`: on Hyprland with `misc:focus_on_activate=true`
//! it focused the window and switched to its workspace. Notifications never
//! change focus; only a click does.

#[cxx_qt::bridge]
mod window_alert_ffi {
    unsafe extern "C++" {
        include!("window_alert.h");

        /// Card Q8c: raise the main window and ask for focus (un-minimizes
        /// it first). Must run on the GUI thread.
        fn hermes_request_activate();
    }
}

/// Card Q8c, GUI thread only: a notification was clicked, so raise the window
/// and ask for focus. Focus-stealing prevention may refuse the focus; the
/// window is still raised then.
pub fn raise() {
    window_alert_ffi::hermes_request_activate();
}
