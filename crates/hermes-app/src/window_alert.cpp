// Card Q8b: QWindow::alert shim (see window_alert.h).

#include "window_alert.h"

#include <QGuiApplication>
#include <QWindow>

void hermes_request_activate() {
    // The shell has one main window: raise the first visible top-level one.
    for (QWindow *window : QGuiApplication::topLevelWindows()) {
        if (!window->isVisible()) {
            continue;
        }
        if (window->windowStates() & Qt::WindowMinimized) {
            window->showNormal();
        }
        window->raise();
        window->requestActivate();
        break;
    }
}

void hermes_window_alert() {
    // Every visible top-level window that is not active gets the hint. The
    // shell has one main window; an active window never needs the hint.
    for (QWindow *window : QGuiApplication::topLevelWindows()) {
        if (window->isVisible() && !window->isActive()) {
            // alert(0): the hint lasts until the window receives focus.
            window->alert(0);
        }
    }
}
