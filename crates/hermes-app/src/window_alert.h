#pragma once

// Card Q8b: window urgency hint. QWindow::alert() is not invokable from QML,
// so the Rust side calls this shim from the GUI thread (window_alert.rs).
void hermes_window_alert();
