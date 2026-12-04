//! App-shell chrome state (card Q7): window geometry, zoom, rail collapse and
//! the last screen, persisted as `window.json` in the app's config dir
//! (`$XDG_CONFIG_HOME/rusty-hermes/`, falling back to `~/.config`, the same
//! directory the drafts file uses). Also the pure helpers the rail reads:
//! zoom steps, the connection-state mapping and the rail hint/short labels.
//!
//! Pure except for [`load_from`] / [`save_to`], which take an explicit path so
//! the roundtrip is tested against a temp directory. Nothing here touches Qt.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::shortcuts::{self, SCREENS};

/// File name inside the config dir.
pub const WINDOW_FILE_NAME: &str = "window.json";

/// Zoom bounds (percent) and the discrete steps Ctrl+= / Ctrl+- walk.
pub const ZOOM_MIN: i32 = 70;
pub const ZOOM_MAX: i32 = 200;
pub const ZOOM_DEFAULT: i32 = 100;
const ZOOM_STEPS: [i32; 9] = [70, 80, 90, 100, 110, 125, 150, 175, 200];

/// Window geometry defaults (the card: 1100x750 start, ~640x480 minimum).
pub const DEFAULT_WIDTH: i32 = 1100;
pub const DEFAULT_HEIGHT: i32 = 750;
pub const MIN_WIDTH: i32 = 640;
pub const MIN_HEIGHT: i32 = 480;
/// Upper bound that keeps a corrupt file from asking for an absurd window.
const MAX_SIDE: i32 = 8192;
/// Positions outside this range are treated as corrupt (off every display).
const MAX_POS: i32 = 20_000;

/// Everything the shell remembers between runs. Missing or invalid fields
/// fall back to the defaults (see [`parse`]); values are always in range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedWindow {
    /// Screen position; `None` when unknown (Wayland never reports one).
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
    pub zoom_percent: i32,
    pub rail_collapsed: bool,
    /// Last registry screen id; empty = the landing screen.
    pub screen: String,
    /// Q8: background desktop notifications (app-local, not gateway config).
    pub desktop_notifications: bool,
    /// Card #1657: the Kanban alerts switch (completion + needs-input
    /// notices). App-local like the chat switch.
    pub kanban_alerts: bool,
    /// t_beb2a1fe: the Inbox board picks (`None` = every board). Written by
    /// the Kanban bridge through [`crate::kanban_prefs`], never by the shell.
    pub kanban_inbox_boards: Option<Vec<String>>,
    /// t_beb2a1fe: the board slugs hidden from the Kanban tab row.
    pub kanban_hidden_tabs: Vec<String>,
    /// t_dbe4f8c9: the board the owner last switched to (`None` = never).
    /// Written by the Kanban bridge through [`crate::kanban_prefs`].
    pub kanban_last_board: Option<String>,
    /// t_dbe4f8c9: the "Open Inbox instead of the last board" switch.
    /// Off by default. Written by the Kanban bridge, never by the shell.
    pub kanban_open_inbox_on_launch: bool,
}

impl Default for SavedWindow {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            maximized: false,
            zoom_percent: ZOOM_DEFAULT,
            rail_collapsed: false,
            screen: String::new(),
            desktop_notifications: true,
            kanban_alerts: true,
            kanban_inbox_boards: None,
            kanban_hidden_tabs: Vec::new(),
            kanban_last_board: None,
            kanban_open_inbox_on_launch: false,
        }
    }
}

/// Clamp a zoom value into [`ZOOM_MIN`]..=[`ZOOM_MAX`].
pub fn clamp_zoom(percent: i32) -> i32 {
    percent.clamp(ZOOM_MIN, ZOOM_MAX)
}

/// One zoom step from `current`: `delta > 0` picks the next larger step,
/// `delta < 0` the next smaller one, `delta == 0` resets to 100%. A value
/// between two steps (e.g. 115) moves to the neighbour in that direction.
pub fn zoom_step(current: i32, delta: i32) -> i32 {
    if delta == 0 {
        return ZOOM_DEFAULT;
    }
    let current = clamp_zoom(current);
    if delta > 0 {
        ZOOM_STEPS
            .iter()
            .copied()
            .find(|&s| s > current)
            .unwrap_or(ZOOM_MAX)
    } else {
        ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|&s| s < current)
            .unwrap_or(ZOOM_MIN)
    }
}

/// Scale a design token by a zoom percent with integer rounding (100 is the
/// identity, so the unzoomed scale is byte-for-byte the Q1 numbers).
pub fn zoom_token(value: i32, percent: i32) -> i32 {
    (value * percent + 50) / 100
}

/// Map the chat gateway label (`ConnectionStatus` as text) to the rail's
/// visible states. `connecting` shows as reconnecting: both mean the
/// link is being (re)established and the user cannot send yet.
/// `reauthenticating` (card t_30973a07) is the silent renewal running after a
/// mid-session auth failure; it has its own word so the user sees why.
pub fn connection_state(gateway_label: &str) -> &'static str {
    match gateway_label {
        "connected" => "connected",
        "reconnecting" | "connecting" => "reconnecting",
        "reauthenticating" => "reauthenticating",
        _ => "offline",
    }
}

/// The rail's short label for a screen (collapsed strip). Unknown ids get
/// their first character so the strip never shows an empty button.
pub fn screen_short_label(id: &str) -> &'static str {
    match id {
        "chat" => "C",
        "sessions" => "S",
        "connect" => "Cn",
        "logs" => "L",
        "cron" => "Cr",
        "kanban" => "K",
        "settings" => "St",
        "analytics" => "A",
        _ => "?",
    }
}

/// The dim hint printed on each rail entry: the registry's nav sequence with
/// `Ctrl+` shortened to `^` (`Ctrl+1` → `^1`). Empty when unbound.
pub fn rail_hint(id: &str) -> String {
    shortcuts::action_by_id(&format!("nav.{id}"))
        .map(|a| a.sequence.replace("Ctrl+", "^"))
        .unwrap_or_default()
}

/// Screen id after `delta` steps through the registry screen table, wrapping
/// at both ends (Ctrl+Tab / Ctrl+PgDn forward, the reverse keys backward).
pub fn cycle_screen(current: &str, delta: i64) -> &'static str {
    let count = SCREENS.len() as i64;
    let index = SCREENS
        .iter()
        .position(|s| s.id == current)
        .map_or(0, |i| i as i64);
    let next = (index + delta).rem_euclid(count);
    SCREENS[next as usize].id
}

/// Parse a stored or pushed geometry/state document. Anything unparseable or
/// out of range falls back to the default for that field; the result is
/// always usable.
pub fn parse(text: &str) -> SavedWindow {
    let mut out = SavedWindow::default();
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return out;
    };
    let int = |key: &str| value.get(key).and_then(serde_json::Value::as_i64);
    let pos = |key: &str| {
        int(key)
            .and_then(|v| i32::try_from(v).ok())
            .filter(|v| v.abs() <= MAX_POS)
    };
    out.x = pos("x");
    out.y = pos("y");
    if let Some(w) = int("width").and_then(|v| i32::try_from(v).ok()) {
        out.width = w.clamp(MIN_WIDTH, MAX_SIDE);
    }
    if let Some(h) = int("height").and_then(|v| i32::try_from(v).ok()) {
        out.height = h.clamp(MIN_HEIGHT, MAX_SIDE);
    }
    out.maximized = value
        .get("maximized")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if let Some(z) = int("zoomPercent").and_then(|v| i32::try_from(v).ok()) {
        out.zoom_percent = clamp_zoom(z);
    }
    out.rail_collapsed = value
        .get("railCollapsed")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if let Some(screen) = value.get("screen").and_then(serde_json::Value::as_str)
        && SCREENS.iter().any(|s| s.id == screen)
    {
        out.screen = screen.to_owned();
    }
    out.desktop_notifications = value
        .get("desktopNotifications")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    out.kanban_alerts = value
        .get("kanbanAlerts")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    out.kanban_inbox_boards = value
        .get("kanbanInboxBoards")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        });
    out.kanban_hidden_tabs = value
        .get("kanbanHiddenTabs")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    out.kanban_last_board = value
        .get("kanbanLastBoard")
        .and_then(serde_json::Value::as_str)
        .filter(|slug| !slug.is_empty())
        .map(str::to_owned);
    out.kanban_open_inbox_on_launch = value
        .get("kanbanOpenInboxOnLaunch")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    out
}

/// Serialize the state as the on-disk JSON document (camelCase keys, the
/// same shape [`parse`] reads back).
pub fn to_json(state: &SavedWindow) -> String {
    serde_json::json!({
        "x": state.x,
        "y": state.y,
        "width": state.width,
        "height": state.height,
        "maximized": state.maximized,
        "zoomPercent": state.zoom_percent,
        "railCollapsed": state.rail_collapsed,
        "screen": state.screen,
        "desktopNotifications": state.desktop_notifications,
        "kanbanAlerts": state.kanban_alerts,
        "kanbanInboxBoards": state.kanban_inbox_boards,
        "kanbanHiddenTabs": state.kanban_hidden_tabs,
        "kanbanLastBoard": state.kanban_last_board,
        "kanbanOpenInboxOnLaunch": state.kanban_open_inbox_on_launch,
    })
    .to_string()
}

/// The geometry-only JSON handed to QML (`x`/`y` omitted when unknown).
pub fn geometry_json(state: &SavedWindow) -> String {
    let mut value = serde_json::json!({
        "width": state.width,
        "height": state.height,
        "maximized": state.maximized,
    });
    if let (Some(x), Some(y)) = (state.x, state.y) {
        value["x"] = serde_json::json!(x);
        value["y"] = serde_json::json!(y);
    }
    value.to_string()
}

/// Default `window.json` path: the app's config dir under XDG resolution.
pub fn default_window_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(|h| PathBuf::from(h).join(".config"))
        })?;
    Some(base.join("rusty-hermes").join(WINDOW_FILE_NAME))
}

/// Read a saved state. `None` when the file is absent or unreadable.
pub fn load_from(path: &Path) -> Option<SavedWindow> {
    let text = fs::read_to_string(path).ok()?;
    Some(parse(&text))
}

/// Write the state atomically (temp file + rename) and create the directory.
pub fn save_to(path: &Path, state: &SavedWindow) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, to_json(state))?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_steps_walk_the_table_and_stop_at_the_bounds() {
        assert_eq!(zoom_step(100, 1), 110);
        assert_eq!(zoom_step(100, -1), 90);
        assert_eq!(zoom_step(110, 1), 125);
        assert_eq!(zoom_step(115, 1), 125, "between steps: the neighbour wins");
        assert_eq!(zoom_step(200, 1), 200, "no zoom past the maximum");
        assert_eq!(zoom_step(70, -1), 70, "no zoom below the minimum");
        assert_eq!(zoom_step(150, 0), 100, "reset");
        // Out-of-range input is clamped before stepping.
        assert_eq!(zoom_step(500, -1), 175);
        assert_eq!(zoom_step(10, 1), 80);
    }

    #[test]
    fn zoom_tokens_scale_and_round() {
        assert_eq!(zoom_token(14, 100), 14, "100% is the identity");
        assert_eq!(zoom_token(14, 125), 18, "17.5 rounds half up");
        assert_eq!(
            zoom_token(2, 70),
            1,
            "spacing shrinks but never vanishes at 70%"
        );
        assert_eq!(zoom_token(18, 200), 36);
    }

    #[test]
    fn connection_states_map_to_three_visible_states() {
        assert_eq!(connection_state("connected"), "connected");
        assert_eq!(connection_state("reconnecting"), "reconnecting");
        assert_eq!(connection_state("connecting"), "reconnecting");
        assert_eq!(connection_state("disconnected"), "offline");
        assert_eq!(connection_state("auth_expired"), "offline");
        assert_eq!(connection_state("reauthenticating"), "reauthenticating");
        assert_eq!(connection_state(""), "offline");
    }

    #[test]
    fn rail_hints_come_from_the_registry() {
        assert_eq!(rail_hint("chat"), "^1");
        assert_eq!(rail_hint("analytics"), "^8");
        assert_eq!(rail_hint("nope"), "");
        for screen in SCREENS {
            assert_ne!(
                screen_short_label(screen.id),
                "?",
                "{} needs a short label",
                screen.id
            );
        }
    }

    #[test]
    fn screen_cycling_wraps_both_ways() {
        assert_eq!(cycle_screen("chat", 1), "sessions");
        assert_eq!(
            cycle_screen("analytics", 1),
            "chat",
            "forward wraps to the first"
        );
        assert_eq!(
            cycle_screen("chat", -1),
            "analytics",
            "backward wraps to the last"
        );
        assert_eq!(cycle_screen("kanban", 0), "kanban");
        assert_eq!(
            cycle_screen("unknown", 1),
            "sessions",
            "unknown counts from the first"
        );
    }

    #[test]
    fn garbage_and_out_of_range_fall_back_to_defaults() {
        assert_eq!(parse("not json"), SavedWindow::default());
        assert_eq!(parse("[]"), SavedWindow::default());
        let state = parse(
            r#"{"width": 10, "height": 99999, "zoomPercent": 999, "screen": "nope",
                "x": 50000, "y": -40, "maximized": "yes", "railCollapsed": true}"#,
        );
        assert_eq!(state.width, MIN_WIDTH, "too small clamps to the minimum");
        assert_eq!(state.height, MAX_SIDE, "too large clamps to the maximum");
        assert_eq!(state.zoom_percent, ZOOM_MAX);
        assert_eq!(state.screen, "", "unknown screen id is dropped");
        assert_eq!(state.x, None, "off-display x is dropped");
        assert_eq!(state.y, Some(-40));
        assert!(!state.maximized, "non-boolean maximized is ignored");
        assert!(state.rail_collapsed);
    }

    #[test]
    fn json_roundtrip_preserves_every_field() {
        let state = SavedWindow {
            x: Some(120),
            y: Some(48),
            width: 1280,
            height: 900,
            maximized: true,
            zoom_percent: 125,
            rail_collapsed: true,
            screen: "kanban".into(),
            desktop_notifications: false,
            kanban_alerts: false,
            kanban_inbox_boards: Some(vec!["ops".into(), "home".into()]),
            kanban_hidden_tabs: vec!["desktop".into()],
            kanban_last_board: Some("ops".into()),
            kanban_open_inbox_on_launch: true,
        };
        assert_eq!(parse(&to_json(&state)), state);
        let all_boards = SavedWindow {
            kanban_inbox_boards: None,
            ..state.clone()
        };
        assert_eq!(
            parse(&to_json(&all_boards)),
            all_boards,
            "null = every board"
        );
        let no_pos = SavedWindow {
            x: None,
            y: None,
            ..state.clone()
        };
        assert_eq!(parse(&to_json(&no_pos)), no_pos);
        let geometry: serde_json::Value =
            serde_json::from_str(&geometry_json(&no_pos)).expect("geometry is JSON");
        assert!(geometry.get("x").is_none(), "unknown position is omitted");
        assert_eq!(geometry["width"], 1280);
    }

    #[test]
    fn save_and_load_roundtrip_in_a_temp_config_dir() {
        let dir = std::env::temp_dir().join(format!("rh-chrome-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("rusty-hermes").join(WINDOW_FILE_NAME);
        assert_eq!(load_from(&path), None, "absent file reads as None");
        let state = SavedWindow {
            zoom_percent: 150,
            rail_collapsed: true,
            screen: "logs".into(),
            ..SavedWindow::default()
        };
        save_to(&path, &state).expect("save into the temp dir");
        assert_eq!(load_from(&path), Some(state));
        assert!(
            !path.with_extension("json.tmp").exists(),
            "temp file renamed away"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
