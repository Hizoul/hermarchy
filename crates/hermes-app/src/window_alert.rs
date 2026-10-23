//! Card Q8b: window urgency hint for background notifications.
//!
//! When a desktop notification fires (the window is inactive), the window is
//! also flagged urgent so the compositor marks it. `QWindow::alert` lives in
//! Qt, not in QML, so the call goes through the small C++ shim in
//! `window_alert.cpp`.
//!
//! The notifier runs on engine threads, so it never touches Qt: [`request`]
//! sends a unit message over an mpsc channel. The shell's pump Timer (main.qml
//! -> `Shell::pumpAlerts`) calls [`pump`] on the GUI thread, which drains the
//! channel and calls the shim at most once per pump tick.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

#[cxx_qt::bridge]
mod window_alert_ffi {
    unsafe extern "C++" {
        include!("window_alert.h");

        /// `QWindow::alert(0)` on every visible, inactive top-level window.
        /// Must run on the GUI thread.
        fn hermes_window_alert();

        /// Card Q8c: raise the main window and ask for focus (un-minimizes
        /// it first). Must run on the GUI thread.
        fn hermes_request_activate();
    }
}

/// One mpsc pair. Sender is shared by the notifier threads; the receiver is
/// only drained on the GUI thread.
struct Channel {
    tx: Mutex<Sender<()>>,
    rx: Mutex<Receiver<()>>,
}

impl Channel {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx: Mutex::new(tx),
            rx: Mutex::new(rx),
        }
    }

    fn request(&self) {
        if let Ok(tx) = self.tx.lock() {
            // The receiver lives in the process-wide static, so a send can
            // only fail after shutdown; nothing to do then.
            let _ = tx.send(());
        }
    }

    /// Number of queued requests; they are consumed.
    fn take_pending(&self) -> usize {
        let Ok(rx) = self.rx.lock() else {
            return 0;
        };
        let mut count = 0;
        while rx.try_recv().is_ok() {
            count += 1;
        }
        count
    }
}

fn channel() -> &'static Channel {
    static CHANNEL: OnceLock<Channel> = OnceLock::new();
    CHANNEL.get_or_init(Channel::new)
}

/// Ask for the urgency hint. Safe from any thread; never blocks.
pub fn request() {
    channel().request();
}

/// GUI thread only: drain pending requests and flag the window once if any
/// were queued. Called from the shell pump Timer.
pub fn pump() {
    if channel().take_pending() > 0 {
        // GUI thread only: the shim calls QWindow APIs (see the module docs).
        window_alert_ffi::hermes_window_alert();
    }
}

/// Card Q8c, GUI thread only: a notification was clicked, so raise the window
/// and ask the compositor for focus. Focus-stealing prevention may refuse the
/// focus; the urgency hint (see [`pump`]) is still set then.
pub fn raise() {
    window_alert_ffi::hermes_request_activate();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_queue_and_drain_once() {
        let channel = Channel::new();
        assert_eq!(channel.take_pending(), 0, "starts empty");
        channel.request();
        channel.request();
        assert_eq!(channel.take_pending(), 2, "every request is queued");
        assert_eq!(channel.take_pending(), 0, "drained requests are consumed");
    }

    #[test]
    fn request_from_another_thread_reaches_the_drain() {
        let channel = std::sync::Arc::new(Channel::new());
        let sender = std::sync::Arc::clone(&channel);
        std::thread::spawn(move || sender.request())
            .join()
            .expect("thread");
        assert_eq!(channel.take_pending(), 1);
    }
}
