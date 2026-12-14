//! Card Q0 `--screenshot` capture mode (the dev loop's eyes).
//!
//!   hermarchy --screenshot <screen-id> <out.png>
//!              [--theme-fixture light|dark|none] [--size WxH]
//!
//! Runs offscreen, renders ONE real screen against the in-memory fixtures the
//! `*Smoke.qml` drivers already use (no sockets, no stores), grabs the window
//! to `<out.png>` and exits 0. Every failure exits non-zero with a message.
//!
//! Isolation: `prepare` points HOME and every XDG base dir at a fresh temp
//! root, so the user's real config/state is never read or written. The Omarchy
//! state is seeded there for `light`/`dark`; `none` leaves it empty so the
//! DEFAULT preset renders.

use std::path::PathBuf;

use crate::shortcuts::SCREENS;

/// Default capture size (the card's acceptance: 1280x800).
pub const DEFAULT_WIDTH: u32 = 1280;
pub const DEFAULT_HEIGHT: u32 = 800;

/// Upper bound on a requested dimension (guards against absurd grabs).
const MAX_DIMENSION: u32 = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeFixture {
    /// Owner's Omarchy 4 light palette (QOL-PLAN Q3).
    Light,
    /// The catppuccin dark Omarchy fixture from `theme/omarchy.rs`.
    Dark,
    /// No Omarchy state: the DEFAULT preset.
    None,
}

impl ThemeFixture {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "light" => Ok(Self::Light),
            "dark" => Ok(Self::Dark),
            "none" => Ok(Self::None),
            other => Err(format!(
                "--theme-fixture must be light, dark or none (got {other:?})"
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShotRequest {
    pub screen: String,
    pub out: PathBuf,
    pub theme: ThemeFixture,
    pub width: u32,
    pub height: u32,
    /// Q7: `--zoom <pct>` / `--rail collapsed|expanded` seed the temp
    /// window state (None = no flags, nothing seeded).
    pub window: Option<crate::chrome::SavedWindow>,
}

/// Parse the process argv. `Ok(None)` = `--screenshot` absent (normal run).
pub fn parse_args(args: &[String]) -> Result<Option<ShotRequest>, String> {
    let Some(flag) = args.iter().position(|a| a == "--screenshot") else {
        return Ok(None);
    };
    if args.iter().any(|a| a == "--demo") {
        return Err("--demo and --screenshot cannot be combined".to_string());
    }
    let screen = args.get(flag + 1).ok_or(
        "usage: --screenshot <screen-id> <out.png> [--theme-fixture light|dark|none] [--size WxH]",
    )?;
    let out = args.get(flag + 2).ok_or(
        "usage: --screenshot <screen-id> <out.png> [--theme-fixture light|dark|none] [--size WxH]",
    )?;

    let known: Vec<&str> = SCREENS.iter().map(|s| s.id).collect();
    if !is_known_screen(screen) {
        return Err(format!(
            "unknown screen {screen:?} (expected one of: {})",
            known.join(", ")
        ));
    }
    if !out.to_ascii_lowercase().ends_with(".png") {
        return Err(format!("output must be a .png path (got {out:?})"));
    }

    let mut theme = ThemeFixture::None;
    let mut width = DEFAULT_WIDTH;
    let mut height = DEFAULT_HEIGHT;
    let mut zoom: Option<i32> = None;
    let mut rail: Option<bool> = None;
    let mut board: Option<String> = None;
    let mut rest = args[flag + 3..].iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--theme-fixture" => {
                let value = rest.next().ok_or("--theme-fixture needs a value")?;
                theme = ThemeFixture::parse(value)?;
            }
            "--size" => {
                let value = rest.next().ok_or("--size needs a value like 1280x800")?;
                (width, height) = parse_size(value)?;
            }
            "--zoom" => {
                let value = rest.next().ok_or("--zoom needs a percent like 125")?;
                let percent: i32 = value
                    .parse()
                    .map_err(|_| format!("--zoom must be a percent (got {value:?})"))?;
                zoom = Some(crate::chrome::clamp_zoom(percent));
            }
            "--rail" => {
                let value = rest.next().ok_or("--rail needs collapsed or expanded")?;
                rail = Some(match value.as_str() {
                    "collapsed" => true,
                    "expanded" => false,
                    other => {
                        return Err(format!(
                            "--rail must be collapsed or expanded (got {other:?})"
                        ));
                    }
                });
            }
            // Kanban captures start on the named board instead of the launch
            // Inbox; seeded through window.json like the zoom/rail state.
            "--board" => {
                let value = rest.next().ok_or("--board needs a board slug")?;
                board = Some(value.to_owned());
            }
            // Card Q10: the chat capture leaves one inline prompt on screen
            // (read by the QML gate from argv, see Screenshot.qml). Card Q10b
            // adds `batch` for the multi-question block.
            "--prompts" => {
                let value = rest
                    .next()
                    .ok_or("--prompts needs approval, clarify or batch")?;
                if value != "approval" && value != "clarify" && value != "batch" {
                    return Err(format!(
                        "--prompts must be approval, clarify or batch (got {value:?})"
                    ));
                }
            }
            // Other argv entries belong to the normal app/smoke flags.
            _ => {}
        }
    }

    let window =
        (zoom.is_some() || rail.is_some() || board.is_some()).then(|| crate::chrome::SavedWindow {
            zoom_percent: zoom.unwrap_or(crate::chrome::ZOOM_DEFAULT),
            rail_collapsed: rail.unwrap_or(false),
            kanban_last_board: board,
            ..crate::chrome::SavedWindow::default()
        });

    Ok(Some(ShotRequest {
        screen: screen.clone(),
        out: PathBuf::from(out),
        theme,
        width,
        height,
        window,
    }))
}

/// `--demo` request: the same fixture wiring as `--screenshot`, but the window
/// stays open and interactive (no capture, no exit). `Ok(None)` = absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DemoRequest {
    pub theme: ThemeFixture,
}

/// Parse `--demo [--theme-fixture light|dark|none]`. Default fixture: none.
pub fn parse_demo_args(args: &[String]) -> Result<Option<DemoRequest>, String> {
    if !args.iter().any(|a| a == "--demo") {
        return Ok(None);
    }
    if args.iter().any(|a| a == "--screenshot") {
        return Err("--demo and --screenshot cannot be combined".to_string());
    }
    let mut theme = ThemeFixture::None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == "--theme-fixture" {
            let value = rest.next().ok_or("--theme-fixture needs a value")?;
            theme = ThemeFixture::parse(value)?;
        }
    }
    Ok(Some(DemoRequest { theme }))
}

/// `WxH`, both positive and at most [`MAX_DIMENSION`].
pub fn parse_size(value: &str) -> Result<(u32, u32), String> {
    let (w, h) = value
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("--size must be WxH (got {value:?})"))?;
    let w: u32 = w
        .parse()
        .map_err(|_| format!("bad width in --size {value:?}"))?;
    let h: u32 = h
        .parse()
        .map_err(|_| format!("bad height in --size {value:?}"))?;
    if w == 0 || h == 0 || w > MAX_DIMENSION || h > MAX_DIMENSION {
        return Err(format!(
            "--size dimensions must be 1..={MAX_DIMENSION} (got {value:?})"
        ));
    }
    Ok((w, h))
}

/// The temp root for one capture run (unique per process).
pub fn temp_root() -> PathBuf {
    std::env::temp_dir().join(format!("hermarchy-shot-{}", std::process::id()))
}

/// Isolate the process before any Qt object exists, then seed the theme.
///
/// Must run single-threaded at startup (edition-2024 `set_var` is unsafe for
/// that reason). Environment written here: HOME + XDG_{STATE,CONFIG,DATA,
/// CACHE}_HOME under [`temp_root`], and QT_QPA_PLATFORM=offscreen unless the
/// caller chose a platform.
pub fn prepare(request: &ShotRequest) -> std::io::Result<()> {
    if let Some(parent) = request.out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    prepare_state(request.theme)?;
    if let Some(seed) = std::env::var_os("T03_SEED_PROFILES") {
        let dir = temp_root().join("config").join("hermarchy");
        std::fs::create_dir_all(&dir)?;
        std::fs::copy(seed, dir.join("profiles.toml"))?;
    }
    // Q7: seed the temp config dir (XDG_CONFIG_HOME, set above) so the shell
    // starts with the requested zoom / rail state — never the user's file.
    if let Some(window) = &request.window {
        let path = temp_root()
            .join("config")
            .join("hermarchy")
            .join(crate::chrome::WINDOW_FILE_NAME);
        crate::chrome::save_to(&path, window)?;
    }
    Ok(())
}

/// The isolation half of [`prepare`], shared with `--demo` (no output file).
pub fn prepare_state(theme: ThemeFixture) -> std::io::Result<()> {
    let root = temp_root();
    let home = root.join("home");
    let state = root.join("state");
    std::fs::create_dir_all(&home)?;
    std::fs::create_dir_all(&state)?;
    std::fs::create_dir_all(root.join("config"))?;
    std::fs::create_dir_all(root.join("data"))?;
    std::fs::create_dir_all(root.join("cache"))?;
    match theme {
        ThemeFixture::Light => crate::theme::seed_screenshot_state(&state, true)?,
        ThemeFixture::Dark => crate::theme::seed_screenshot_state(&state, false)?,
        ThemeFixture::None => {}
    }
    // SAFETY: called from main() before QGuiApplication or any thread exists.
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::set_var("XDG_STATE_HOME", &state);
        std::env::set_var("XDG_CONFIG_HOME", root.join("config"));
        std::env::set_var("XDG_DATA_HOME", root.join("data"));
        std::env::set_var("XDG_CACHE_HOME", root.join("cache"));
        if std::env::var_os("QT_QPA_PLATFORM").is_none() {
            std::env::set_var("QT_QPA_PLATFORM", "offscreen");
        }
    }
    Ok(())
}

/// Best-effort removal of the temp root after a successful capture.
pub fn cleanup() {
    let _ = std::fs::remove_dir_all(temp_root());
}

/// The screen-specific readiness gate lives in QML (Screenshot.qml); this is
/// only the id check the QML side mirrors, kept here so it is unit-tested.
pub fn is_known_screen(id: &str) -> bool {
    SCREENS.iter().any(|s| s.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn demo_flag_parses_theme_and_excludes_screenshot() {
        assert_eq!(parse_demo_args(&argv(&["hermes-app"])), Ok(None));
        assert_eq!(
            parse_demo_args(&argv(&["hermes-app", "--demo"])),
            Ok(Some(DemoRequest {
                theme: ThemeFixture::None
            }))
        );
        assert_eq!(
            parse_demo_args(&argv(&["hermes-app", "--demo", "--theme-fixture", "dark"])),
            Ok(Some(DemoRequest {
                theme: ThemeFixture::Dark
            }))
        );
        assert!(
            parse_demo_args(&argv(&["hermes-app", "--demo", "--theme-fixture", "pink"])).is_err()
        );
        assert!(
            parse_args(&argv(&["--demo", "--screenshot", "chat", "x.png"])).is_err(),
            "demo and screenshot are exclusive"
        );
    }

    #[test]
    fn absent_flag_is_a_normal_run() {
        assert_eq!(parse_args(&argv(&["hermes-app", "--selftest"])), Ok(None));
    }

    #[test]
    fn minimal_request_takes_the_defaults() {
        let req = parse_args(&argv(&["--screenshot", "chat", "out/chat.png"]))
            .unwrap()
            .unwrap();
        assert_eq!(req.screen, "chat");
        assert_eq!(req.out, PathBuf::from("out/chat.png"));
        assert_eq!(req.theme, ThemeFixture::None);
        assert_eq!((req.width, req.height), (1280, 800));
    }

    #[test]
    fn full_request_parses_theme_and_size() {
        let req = parse_args(&argv(&[
            "--screenshot",
            "kanban",
            "a.PNG",
            "--theme-fixture",
            "light",
            "--size",
            "1024x768",
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(req.screen, "kanban");
        assert_eq!(req.theme, ThemeFixture::Light);
        assert_eq!((req.width, req.height), (1024, 768));
    }

    #[test]
    fn unknown_screen_is_rejected_with_the_registry_list() {
        let err = parse_args(&argv(&["--screenshot", "nope", "x.png"])).unwrap_err();
        assert!(err.contains("unknown screen"), "{err}");
        assert!(err.contains("chat") && err.contains("analytics"), "{err}");
    }

    #[test]
    fn every_registry_screen_is_accepted() {
        for screen in SCREENS.iter() {
            assert!(
                parse_args(&argv(&["--screenshot", screen.id, "x.png"])).is_ok(),
                "{}",
                screen.id
            );
            assert!(is_known_screen(screen.id));
        }
    }

    #[test]
    fn missing_arguments_and_bad_output_are_errors() {
        assert!(parse_args(&argv(&["--screenshot"])).is_err());
        assert!(parse_args(&argv(&["--screenshot", "chat"])).is_err());
        assert!(parse_args(&argv(&["--screenshot", "chat", "x.jpg"])).is_err());
    }

    #[test]
    fn bad_theme_and_size_values_are_errors() {
        assert!(
            parse_args(&argv(&[
                "--screenshot",
                "chat",
                "x.png",
                "--theme-fixture",
                "blue"
            ]))
            .is_err()
        );
        assert!(parse_args(&argv(&["--screenshot", "chat", "x.png", "--theme-fixture"])).is_err());
        assert!(parse_args(&argv(&["--screenshot", "chat", "x.png", "--size", "big"])).is_err());
        assert!(parse_args(&argv(&["--screenshot", "chat", "x.png", "--size", "0x800"])).is_err());
        assert!(
            parse_args(&argv(&[
                "--screenshot",
                "chat",
                "x.png",
                "--size",
                "99999x10"
            ]))
            .is_err()
        );
    }

    #[test]
    fn size_accepts_capital_x() {
        assert_eq!(parse_size("640X480"), Ok((640, 480)));
    }
}
