// Card Q8c: raise + requestActivate shim (see window_alert.h).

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
