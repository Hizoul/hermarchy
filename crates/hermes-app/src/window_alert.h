#pragma once

// Card Q8c: raise + requestActivate on the main window (window_alert.rs).
// Called from the GUI thread only. There is no urgency hint: notifications
// must never change focus (card t_199ca5b3).
void hermes_request_activate();
