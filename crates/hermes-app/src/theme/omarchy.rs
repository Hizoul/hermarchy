//! Omarchy current-theme adapter (card T10, design recorded in
//! docs/protocol-notes.md omarchy-theme section).
//!
//! Reads the host's live Omarchy theme state — the canonical consumer paths
//! the upstream binaries themselves use — and maps it 1:1 into the desktop
//! token schema. This is adaptation, never a clone: only the neutral scheme
//! colors follow Omarchy; the semantic status set stays the DEFAULT preset's
//! (success/warning/error/info are never derived from a scheme). ANY failure
//! (no state dir, unparseable/missing keys, non-hex values) returns `None`
//! and the caller falls back to the neutral DEFAULT preset for the same mode.
//!
//! Upstream sources traced 2026-10-14 (omacom/omarchy, branch `quattro`):
//! `bin/omarchy-theme-color` (parse + alias + derivation + mode cascade),
//! `themes/catppuccin/colors.toml` / `themes/catppuccin-latte/colors.toml`
//! (schema), `config/omarchy/themed/alacritty.toml.tpl.sample` (template
//! variables). The parser mirrors upstream's line discipline instead of
//! "real TOML": line-based `key = value`, quotes stripped, `#`-comments and
//! charset outcasts skipped (announced upstream, silent here — the fallback
//! makes the outcome visible).

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use super::{
    ControlSpec, Mode, ModePalette, Palette, Scale, SchemeColors, Surface, Surfaces, col,
    control_tokens, default_control_spec, default_preset, rgba, veiled,
};
use cxx_qt_lib::QColor;

/// A resolved Omarchy theme: display name, resolved mode, mapped palette.
pub(crate) struct OmarchyTheme {
    pub name: String,
    pub mode: Mode,
    pub palette: ModePalette,
    pub scale: Scale,
}

/// Canonical ↔ legacy short-name pairs (upstream `legacy_palette_alias`).
/// Canonical names take precedence when a theme defines both forms.
const LEGACY_PAIRS: [(&str, &str); 8] = [
    ("background", "bg"),
    ("dark_background", "dark_bg"),
    ("darker_background", "darker_bg"),
    ("lighter_background", "lighter_bg"),
    ("foreground", "fg"),
    ("dark_foreground", "dark_fg"),
    ("light_foreground", "light_fg"),
    ("bright_foreground", "bright_fg"),
];

/// Load the host's current Omarchy theme from `<state>/omarchy/current/theme`
/// (`colors.toml` + `theme.name` sibling). `Ok(None)` = "not Omarchy (yet)" —
/// the graceful fallback the caller applies.
pub(crate) fn load(dir: &Path) -> Option<OmarchyTheme> {
    let text = fs::read_to_string(dir.join("colors.toml")).ok()?;
    let mut colors = parse(&text);
    let palette = resolve_palette(&mut colors, dir)?;
    let mode = resolve_mode(&colors, dir);
    let name = theme_name(dir);
    // shell.toml is optional and never fatal: missing or unreadable = flat defaults.
    let shell = parse_shell(&fs::read_to_string(dir.join("shell.toml")).unwrap_or_default());
    Some(OmarchyTheme {
        name,
        mode,
        palette: map_tokens(&palette, mode, &shell),
        scale: shell_scale(&shell),
    })
}

/// Display name from the sibling `theme.name` state file (cosmetic only).
fn theme_name(dir: &Path) -> String {
    dir.parent()
        .and_then(|parent| fs::read_to_string(parent.join("theme.name")).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// Parse upstream-style: quotes stripped, comments/empties/outcasts skipped.
fn parse(text: &str) -> HashMap<String, String> {
    let mut colors = HashMap::new();
    for line in text.lines() {
        let Some((raw_key, raw_value)) = line.split_once('=') else {
            continue;
        };
        // Upstream strips quotes/spaces from the key wholesale.
        let key: String = raw_key
            .chars()
            .filter(|c| !matches!(c, '"' | '\'' | ' '))
            .collect();
        if key.is_empty() || key.starts_with('#') {
            continue;
        }
        if !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            // Announced upstream; the desktop fallback makes it visible.
            continue;
        }
        let Some(value) = extract_value(raw_value) else {
            continue;
        };
        if !value_charset_ok(&value) {
            continue;
        }
        colors.insert(key, value);
    }
    colors
}

/// Quoted values take the span between the first quote char and the next one
/// (inline comments ignored); bare values are whitespace-trimmed (upstream
/// discipline — an unquoted tail comment survives too, matching upstream).
fn extract_value(raw: &str) -> Option<String> {
    let quotes = ['"', '\''];
    if let Some(quote_pos) = raw.find(quotes) {
        let after = &raw[quote_pos + 1..];
        let end = after.find(quotes)?;
        return Some(after[..end].to_string());
    }
    Some(raw.trim().to_string())
}

/// Upstream value charset (accepted, then only hex is mapped).
fn value_charset_ok(value: &str) -> bool {
    value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "#(),._+/% -".contains(c))
}

/// Upstream chain semantics: first PRESENT key of `keys` (after the
/// legacy/ANSI alias fills ran).
fn chain(colors: &HashMap<String, String>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| colors.get(*key).cloned())
}

/// Resolve the consumed subset of the upstream alias/derivation cascade.
/// `None` = incomplete palette (background/foreground/accent required).
fn resolve_palette(colors: &mut HashMap<String, String>, _dir: &Path) -> Option<Palette> {
    // Canonical ← legacy short names.
    for (canonical, legacy) in LEGACY_PAIRS {
        if !colors.contains_key(canonical)
            && let Some(value) = colors.get(legacy)
        {
            colors.insert(canonical.to_string(), value.clone());
        }
    }
    // Old pre-semantic palettes define ANSI names only; background/foreground
    // fall back to color0/color7 (upstream same order).
    for (key, ansi) in [("background", "color0"), ("foreground", "color7")] {
        if !colors.contains_key(key)
            && let Some(value) = colors.get(ansi)
        {
            colors.insert(key.to_string(), value.clone());
        }
    }

    let background = parse_hex3(colors.get("background")?)?;
    let foreground = parse_hex3(colors.get("foreground")?)?;
    let accent = parse_hex3(colors.get("accent")?)?;

    // Derivations when a consumed key is absent (upstream cascade order).
    let lighter_background =
        parse_hex3(chain(colors, &["lighter_background", "color0", "background"])?.as_str())?;
    // `dark_foreground` fills the CHAIN KEY itself (upstream order: color8 |
    // foreground) so the muted derivation below can fall through to it.
    if !colors.contains_key("dark_foreground")
        && let Some(value) = colors.get("color8").or_else(|| colors.get("foreground"))
    {
        colors.insert(String::from("dark_foreground"), value.clone());
    }
    let muted = parse_hex3(chain(colors, &["muted", "color8", "dark_foreground"])?.as_str())?;
    let darker_background = parse_hex3(
        chain(
            colors,
            &["darker_background", "dark_background", "background"],
        )?
        .as_str(),
    )?;
    let dark_foreground = parse_hex3(colors.get("dark_foreground")?)?;
    let selection = parse_hex3(
        chain(
            colors,
            &[
                "selection",
                "selection_background",
                "color8",
                "color0",
                "background",
            ],
        )?
        .as_str(),
    )?;

    Some(Palette {
        background,
        foreground,
        accent,
        muted,
        selection,
        lighter_background,
        darker_background,
        dark_foreground,
    })
}

/// Mode precedence (upstream): `mode` key → legacy `theme_type` key →
/// `light.mode` file beside colors.toml → background luminance (> 382 total
/// of the R/G/B channel ints ⇒ light) → `dark`. Anything non-"light"
/// resolves dark, matching upstream's literal consumers.
fn resolve_mode(colors: &HashMap<String, String>, dir: &Path) -> Mode {
    let declared = colors
        .get("mode")
        .or_else(|| colors.get("theme_type"))
        .map(String::as_str)
        .unwrap_or("");
    if declared.is_empty() {
        if dir.join("light.mode").is_file() {
            return Mode::Light;
        }
        if let Some((r, g, b, _)) = colors.get("background").and_then(|v| parse_hex(v)) {
            return if u16::from(r) + u16::from(g) + u16::from(b) > 382 {
                Mode::Light
            } else {
                Mode::Dark
            };
        }
        return Mode::Dark;
    }
    if declared == "light" {
        Mode::Light
    } else {
        Mode::Dark
    }
}

/// Map a resolved Omarchy palette into desktop tokens — one upstream value
/// per token, own semantic role, nothing invented. Status colors are NEVER
/// from the scheme: the DEFAULT preset's semantic set for the resolved mode.
/// Q1 tier map (docs/protocol-notes.md omarchy-theme section) covers the full
/// colors.toml tier set; the control chrome comes from shell.toml `[controls]`.
fn map_tokens(p: &Palette, mode: Mode, shell: &Shell) -> ModePalette {
    let spec = control_spec(shell, p);
    // A border must stay visible on the background (WCAG 1.4.11: 3:1). Muted
    // is too faint on light surfaces (#9e9e9e on #fafafa ≈ 2.6:1), so the
    // border falls back to dark_foreground whenever muted misses 3:1.
    let border = if contrast(p.muted, p.background) >= 3.0 {
        p.muted
    } else {
        p.dark_foreground
    };
    let scheme = SchemeColors {
        background: col(p.background),
        surface: col(p.lighter_background),
        surface_hover: col(p.selection),
        surface_selected: col(p.selection),
        surface_alt: col(p.darker_background),
        border: col(border),
        text: col(p.foreground),
        text_dim: col(p.dark_foreground),
        accent: col(p.accent),
        scrim: veiled(p.background),
        selection: rgba(p.selection, spec.selection_fill_alpha),
        text_on_accent: col(p.background),
        link: col(p.accent),
    };
    let fallback = Surfaces::from_scheme(&scheme);
    ModePalette {
        surfaces: shell_surfaces(shell, &fallback),
        scheme,
        status: default_preset().palette(mode).status.clone(),
        controls: control_tokens(&spec, p.accent),
    }
}

/// Floating surfaces from shell.toml `[menu]`, `[popups]` and `[tooltip]`;
/// any key a section omits keeps the scheme-derived fallback.
fn shell_surfaces(shell: &Shell, fallback: &Surfaces) -> Surfaces {
    let surface = |section: &str, base: &Surface| Surface {
        background: shell_color(shell, section, "background").unwrap_or(base.background.clone()),
        text: shell_color(shell, section, "text").unwrap_or(base.text.clone()),
        border: shell_color(shell, section, "border").unwrap_or(base.border.clone()),
        selected_background: shell_color(shell, section, "selected-background")
            .unwrap_or(base.selected_background.clone()),
        selected_text: shell_color(shell, section, "selected-text")
            .unwrap_or(base.selected_text.clone()),
    };
    Surfaces {
        menu: surface("menu", &fallback.menu),
        popup: surface("popups", &fallback.popup),
        tooltip: surface("tooltip", &fallback.tooltip),
    }
}

/// A shell.toml colour key at its `<key>-alpha` companion (default opaque).
/// `hyprland.<name>` values resolve against `[hyprland]`; a gradient counts
/// as its first colour.
fn shell_color(shell: &Shell, section: &str, key: &str) -> Option<QColor> {
    let raw = section_value(shell, section, key)?;
    let raw = match raw.strip_prefix("hyprland.") {
        Some(name) => section_value(shell, "hyprland", name)?,
        None => raw,
    };
    let rgb = first_hex(raw)?;
    let alpha = section_value(shell, section, &format!("{key}-alpha"))
        .and_then(first_number)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    Some(rgba(rgb, alpha))
}

/// Type and spacing scale from shell.toml `[font] base-size` and
/// `[spacing] scale`. Missing or invalid values keep the DEFAULT numbers.
fn shell_scale(shell: &Shell) -> Scale {
    let base = section_value(shell, "font", "base-size")
        .and_then(first_number)
        .map(|v| v.round() as i32)
        .filter(|v| *v > 0);
    let mut scale = match base {
        Some(base) => Scale::from_base_font(base),
        None => Scale::DEFAULT,
    };
    if let Some(factor) = section_value(shell, "spacing", "scale")
        .and_then(first_number)
        .filter(|f| f.is_finite() && *f > 0.0)
    {
        scale = scale.with_space_factor(factor);
    }
    scale
}

/// shell.toml, parsed: section → key → value (quotes stripped, comments dropped).
type Shell = HashMap<String, HashMap<String, String>>;

/// Tolerant shell.toml reader: `[section]` headers, `key = value` lines. A
/// quoted value takes the span between its quotes; a bare value loses any
/// trailing ` # comment`. Anything unparseable is skipped (defaults apply).
fn parse_shell(text: &str) -> Shell {
    let mut shell = Shell::new();
    let mut section = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            section = name.trim().to_string();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let value = if let Some(quoted) = value.strip_prefix('"') {
            match quoted.find('"') {
                Some(end) => quoted[..end].to_string(),
                None => continue,
            }
        } else {
            value.split(" #").next().unwrap_or(value).trim().to_string()
        };
        shell
            .entry(section.clone())
            .or_default()
            .insert(key.trim().to_string(), value);
    }
    shell
}

fn section_value<'a>(shell: &'a Shell, section: &str, key: &str) -> Option<&'a str> {
    shell.get(section)?.get(key).map(String::as_str)
}

/// First hex color of a value (a Hyprland gradient counts as its first color).
fn first_hex(value: &str) -> Option<(u8, u8, u8)> {
    value.split_whitespace().find_map(parse_hex3)
}

/// First CSS-style scalar of a value (`"2 1"` → 2).
fn first_number(value: &str) -> Option<f32> {
    value.split_whitespace().next()?.parse().ok()
}

/// Control chrome spec: the flat defaults overridden by shell.toml `[controls]`.
fn control_spec(shell: &Shell, p: &Palette) -> ControlSpec {
    let mut spec = default_control_spec(p.foreground);
    let controls = |key: &str| section_value(shell, "controls", key);
    let hex = |key: &str| controls(key).and_then(first_hex);
    let alpha = |key: &str| {
        controls(key)
            .and_then(first_number)
            .map(|a| a.clamp(0.0, 1.0))
    };
    if let Some(c) = hex("normal-color") {
        spec.fill = c;
    }
    if let Some(c) = hex("hover-cursor-color") {
        spec.hover_color = c;
    }
    if let Some(c) = hex("selected-color") {
        spec.selected_color = c;
    }
    if let Some(c) = hex("normal-border") {
        spec.border = c;
    }
    if let Some(c) = hex("hover-cursor-border") {
        spec.hover_border = c;
    }
    if let Some(c) = hex("focus-border") {
        spec.focus_border = c;
    }
    if let Some(w) = controls("normal-border-width").and_then(first_number) {
        spec.border_width = w.round().max(0.0) as i32;
    }
    if let Some(a) = alpha("normal-fill-alpha") {
        spec.fill_alpha = a;
    }
    if let Some(a) = alpha("normal-border-alpha") {
        spec.border_alpha = a;
    }
    if let Some(a) = alpha("hover-cursor-fill-alpha") {
        spec.hover_fill_alpha = a;
    }
    if let Some(a) = alpha("hover-cursor-border-alpha") {
        spec.hover_border_alpha = a;
    }
    if let Some(a) = alpha("focus-border-alpha") {
        spec.focus_border_alpha = a;
    }
    if let Some(a) = alpha("selected-fill-alpha") {
        spec.selected_fill_alpha = a;
    }
    if let Some(a) = alpha("pressed-fill-alpha") {
        spec.pressed_fill_alpha = a;
    }
    if let Some(a) = alpha("selection-fill-alpha") {
        spec.selection_fill_alpha = a;
    }
    spec
}

/// WCAG relative luminance of an sRGB triple.
fn luminance(c: (u8, u8, u8)) -> f32 {
    let lin = |v: u8| {
        let s = f32::from(v) / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.0) + 0.7152 * lin(c.1) + 0.0722 * lin(c.2)
}

/// WCAG contrast ratio, 1.0 (none) to 21.0 (black on white).
fn contrast(a: (u8, u8, u8), b: (u8, u8, u8)) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Parse `#RRGGBB` / `#RRGGBBAA` (case-insensitive); anything else → `None`
/// (a non-hex Omarchy value — like the rgba() lists the charset accepts —
/// counts as absent for this adapter; every upstream theme uses hex).
pub(crate) fn parse_hex(s: &str) -> Option<(u8, u8, u8, u8)> {
    let hex = s.strip_prefix('#')?;
    if hex.len() != 6 && hex.len() != 8 {
        return None;
    }
    let byte = |span: &str| u8::from_str_radix(span, 16).ok();
    let r = byte(&hex[0..2])?;
    let g = byte(&hex[2..4])?;
    let b = byte(&hex[4..6])?;
    let a = if hex.len() == 8 {
        byte(&hex[6..8])?
    } else {
        0xff
    };
    Some((r, g, b, a))
}

/// The token schema carries opaque colors — an explicit `#RRGGBBAA` alpha is
/// accepted but dropped (the only translucency in the token set is the
/// structural scrim veil).
fn parse_hex3(s: &str) -> Option<(u8, u8, u8)> {
    parse_hex(s).map(|(r, g, b, _)| (r, g, b))
}

/// Upstream catppuccin colors.toml, verbatim — the selftest fixture so the
/// offscreen replay exercises the real upstream schema and the real state
/// layout (`<XDG_STATE_HOME>/omarchy/current/theme/colors.toml`).
pub(crate) const SELFTEST_FIXTURE: &str = concat!(
    "mode = \"dark\"\n",
    "\n",
    "accent = \"#89b4fa\"\n",
    "selection = \"#45475a\"\n",
    "muted = \"#585b70\"\n",
    "\n",
    "background = \"#1e1e2e\"\n",
    "dark_background = \"#161622\"\n",
    "darker_background = \"#101019\"\n",
    "lighter_background = \"#313244\"\n",
    "\n",
    "foreground = \"#cdd6f4\"\n",
    "dark_foreground = \"#6c7086\"\n",
    "light_foreground = \"#bac2de\"\n",
    "bright_foreground = \"#cdd6f4\"\n",
    "\n",
    "red = \"#f38ba8\"\n",
    "yellow = \"#f9e2af\"\n",
    "orange = \"#f6b6ab\"\n",
    "green = \"#a6e3a1\"\n",
    "cyan = \"#94e2d5\"\n",
    "blue = \"#89b4fa\"\n",
    "magenta = \"#f5c2e7\"\n",
    "brown = \"#7b5b55\"\n",
    "\n",
    "bright_red = \"#f38ba8\"\n",
    "bright_yellow = \"#f9e2af\"\n",
    "bright_green = \"#a6e3a1\"\n",
    "bright_cyan = \"#94e2d5\"\n",
    "bright_blue = \"#89b4fa\"\n",
    "bright_magenta = \"#f5c2e7\"\n",
);

/// Upstream-schema latte fixture for the selftest watcher step: only the
/// keys a modern light theme carries (subset chosen from upstream
/// catppuccin-latte's real swatches; `color8` exercises the muted chain).
pub(crate) const SELFTEST_FIXTURE_LIGHT: &str = concat!(
    "mode = \"light\"\n",
    "\n",
    "accent = \"#1e66f5\"\n",
    "selection = \"#ccd0da\"\n",
    "muted = \"#acb0be\"\n",
    "\n",
    "background = \"#eff1f5\"\n",
    "lighter_background = \"#dce0e8\"\n",
    "\n",
    "foreground = \"#4c4f69\"\n",
    "\n",
    "color8 = \"#9ca0b0\"\n",
);

/// Card Q0 `--screenshot --theme-fixture light`: the owner's Omarchy 4 light
/// palette (QOL-PLAN Q3) — flat surfaces, dark text, the blue accent. Only the
/// keys the adapter maps; `mode = "light"` makes the whole UI resolve light.
pub(crate) const SCREENSHOT_FIXTURE_LIGHT: &str = concat!(
    "mode = \"light\"\n",
    "\n",
    "accent = \"#3264eb\"\n",
    "selection = \"#d0d0d0\"\n",
    "muted = \"#9e9e9e\"\n",
    "\n",
    "background = \"#fafafa\"\n",
    "dark_background = \"#ececec\"\n",
    "darker_background = \"#dedede\"\n",
    "lighter_background = \"#f5f5f5\"\n",
    "\n",
    "foreground = \"#212121\"\n",
    "dark_foreground = \"#757575\"\n",
    "light_foreground = \"#424242\"\n",
);

#[cfg(test)]
mod tests {
    use super::*;

    /// Owner's real Omarchy 4.0.6 light theme state (docs/omarchy-owner/,
    /// commit 8cbfb65): the reference values for the Q1 mapping tests.
    const OWNER_COLORS: &str = include_str!("../../../../docs/omarchy-owner/colors.toml");
    const OWNER_SHELL: &str = include_str!("../../../../docs/omarchy-owner/shell.toml");

    fn write_state(
        name: &str,
        toml: &str,
        theme_name: Option<&str>,
        light_mode: bool,
    ) -> std::path::PathBuf {
        // The REAL upstream state layout: <state>/omarchy/current/{theme/,
        // theme.name}; light.mode lives in the theme dir (beside colors.toml).
        let current = std::env::temp_dir()
            .join(format!("rusty-hermes-theme-{name}"))
            .join("omarchy/current");
        let dir = current.join("theme");
        let _ = fs::remove_dir_all(&current);
        fs::create_dir_all(&dir).expect("fixture state dir");
        fs::write(dir.join("colors.toml"), toml).expect("fixture toml");
        if let Some(n) = theme_name {
            fs::write(current.join("theme.name"), n).expect("fixture theme.name");
        }
        if light_mode {
            fs::write(dir.join("light.mode"), "").expect("fixture light.mode");
        }
        dir
    }

    fn hex(c: &cxx_qt_lib::QColor) -> String {
        format!(
            "#{:02x}{:02x}{:02x}",
            (c.red_f().abs() * 255.0).round() as u8,
            (c.green_f().abs() * 255.0).round() as u8,
            (c.blue_f().abs() * 255.0).round() as u8
        )
    }

    /// Upstream catppuccin colors.toml parses and maps onto the token schema.
    #[test]
    fn upstream_dark_theme_maps_to_tokens() {
        let dir = write_state("catppuccin", SELFTEST_FIXTURE, Some("catppuccin"), false);
        let theme = load(&dir).expect("upstream fixture resolves");
        assert_eq!(theme.name, "catppuccin");
        assert!(matches!(theme.mode, Mode::Dark));
        let s = &theme.palette.scheme;
        assert_eq!(hex(&s.background), "#1e1e2e");
        assert_eq!(hex(&s.surface), "#313244", "surface = lighter_background");
        assert_eq!(hex(&s.surface_hover), "#45475a", "hover = selection");
        assert_eq!(hex(&s.surface_selected), "#45475a");
        assert_eq!(
            hex(&s.border),
            "#6c7086",
            "muted #585b70 is 2.5:1 on #1e1e2e (under 3:1) → dark_foreground"
        );
        assert_eq!(hex(&s.text), "#cdd6f4");
        assert_eq!(hex(&s.text_dim), "#6c7086", "dim = dark_foreground tier");
        assert_eq!(hex(&s.accent), "#89b4fa");
        assert_eq!(hex(&s.scrim), "#1e1e2e", "scrim = background + veil alpha");
    }

    /// Status colors stay SEMANTIC under Omarchy — the DEFAULT preset's set,
    /// never the omarchy scheme (card rule "never a clone" on status).
    #[test]
    fn status_colors_stay_semantic_under_omarchy() {
        let dir = write_state("status", SELFTEST_FIXTURE, None, false);
        let theme = load(&dir).expect("resolves");
        let slate_pair = default_preset();
        let slate_status = slate_pair.palette(Mode::Dark);
        assert_eq!(
            theme.palette.status.success, slate_status.status.success,
            "dark slate success (#81d692) survives the omarchy adapter"
        );
        assert_ne!(
            theme.palette.status.success, theme.palette.scheme.accent,
            "status must not mirror the scheme accent color"
        );
    }

    /// Upstream light theme: `mode = "light"` header drives the mode.
    #[test]
    fn latte_resolves_light() {
        let toml = concat!(
            "mode = \"light\"\n",
            "accent = \"#1e66f5\"\n",
            "selection = \"#ccd0da\"\n",
            "muted = \"#acb0be\"\n",
            "background = \"#eff1f5\"\n",
            "lighter_background = \"#dce0e8\"\n",
            "foreground = \"#4c4f69\"\n",
            "color8 = \"#9ca0b0\"\n",
        );
        let dir = write_state("latte", toml, None, false);
        let theme = load(&dir).expect("latte resolves");
        assert!(matches!(theme.mode, Mode::Light));
        let s = &theme.palette.scheme;
        assert_eq!(hex(&s.background), "#eff1f5");
        assert_eq!(hex(&s.surface), "#dce0e8");
        assert_eq!(
            hex(&s.border),
            "#9ca0b0",
            "muted #acb0be misses 3:1 → dark_fg"
        );
        assert_eq!(hex(&s.text_dim), "#9ca0b0", "dim = dark_foreground tier");
        assert_eq!(hex(&s.accent), "#1e66f5");
        // Light mode keeps the LIGHT slate status set (semantic pairs hold).
        assert_eq!(
            theme.palette.status.error,
            default_preset().palette(Mode::Light).status.error,
            "light slate status set under a light omarchy theme"
        );
    }

    /// Mode precedence: `theme_type` (legacy) → `light.mode` file →
    /// background luminance → dark, in that order.
    #[test]
    fn mode_fallback_cascade() {
        let toml = "background = \"#eff1f5\"\naccent = \"#1e66f5\"\nforeground = \"#4c4f69\"\n";
        // No mode key, light.mode file present → light.
        let with_file = write_state("light-mode", toml, None, true);
        let theme = load(&with_file).expect("resolves");
        assert!(matches!(theme.mode, Mode::Light), "light.mode file wins");
        // No mode key, no file, light background (239+241+245 = 725 > 382).
        let bare = write_state("lum-light", toml, None, false);
        assert!(matches!(load(&bare).expect("resolves").mode, Mode::Light));
        // Dark background (sum 106) → dark without any declaration.
        let dark_toml =
            "background = \"#1e1e2e\"\naccent = \"#89b4fa\"\nforeground = \"#cdd6f4\"\n";
        let bare_dark = write_state("lum-dark", dark_toml, None, false);
        assert!(matches!(
            load(&bare_dark).expect("resolves").mode,
            Mode::Dark
        ));
        // Legacy theme_type key still honored.
        let legacy = "theme_type = \"light\"\nbackground = \"#1e1e2e\"\naccent = \"#89b4fa\"\nforeground = \"#cdd6f4\"\n";
        let legacy_dir = write_state("legacy-mode", legacy, None, false);
        assert!(matches!(
            load(&legacy_dir).expect("resolves").mode,
            Mode::Light
        ));
    }

    /// Legacy short names (bg/fg/…) fill the canonical keys.
    #[test]
    fn legacy_names_alias() {
        let toml = "bg = \"#0f1416\"\nfg = \"#cdd6f4\"\naccent = \"#89b4fa\"\ncolor8 = \"#585b70\"\nselection = \"#252b2d\"\n";
        let dir = write_state("legacy-names", toml, None, false);
        let theme = load(&dir).expect("legacy palette resolves");
        let s = &theme.palette.scheme;
        assert_eq!(hex(&s.background), "#0f1416");
        assert_eq!(hex(&s.text), "#cdd6f4");
        assert_eq!(hex(&s.border), "#585b70");
    }

    /// Old ANSI-only palettes (pre colors.toml era) have no `accent` — they
    /// fall back instead of producing a wrong palette.
    #[test]
    fn ansi_only_palette_falls_back() {
        let toml = "color0 = \"#0f1416\"\ncolor7 = \"#cdd6f4\"\ncolor1 = \"#ff0000\"\n";
        let dir = write_state("ansi-only", toml, None, false);
        assert!(load(&dir).is_none(), "no accent → fallback to DEFAULT");
    }

    /// Charset outcasts are skipped, not fatal: a broken value makes the key
    /// absent, an incomplete palette then falls back.
    #[test]
    fn charset_outcasts_and_quoted_comments() {
        // Inline comment after a quoted value is ignored (upstream quoted
        // extraction), so accent stays valid below:
        let good = "accent = \"#89b4fa\" # upstream catppuccin blue\nbackground = \"#1e1e2e\"\nforeground = \"#cdd6f4\"\ncolor8 = \"#585b70\"\n";
        let dir = write_state("comments", good, None, false);
        let theme = load(&dir).expect("quoted inline comment ignored");
        assert_eq!(hex(&theme.palette.scheme.accent), "#89b4fa");

        // A `;` in the value is outside the upstream charset → skipped →
        // accent missing → fallback (never a raw wrong color).
        let outcast = "accent = \"#1;2c\"\nbackground = \"#1e1e2e\"\nforeground = \"#cdd6f4\"\n";
        let bad = write_state("outcast", outcast, None, false);
        assert!(load(&bad).is_none(), "charset outcast key counts as absent");
    }

    /// Non-hex legal values (rgb()/rgba()/bare words) count as absent →
    /// fallback rather than a wrong parse.
    #[test]
    fn non_hex_values_fall_back() {
        let toml = "background = \"rgba(30, 30, 46, 0.9)\"\naccent = \"#89b4fa\"\nforeground = \"#cdd6f4\"\n";
        let dir = write_state("nonhex", toml, None, false);
        assert!(load(&dir).is_none());
    }

    /// Missing colors.toml entirely is just "not Omarchy" (the everyday case
    /// on a non-Omarchy host — the fallback IS the live path there).
    #[test]
    fn missing_state_is_none() {
        let dir = std::env::temp_dir().join("rusty-hermes-no-such-state");
        assert!(load(&dir).is_none());
    }

    /// Derivations chain exactly like upstream when consumed keys are absent
    /// (this theme defines only color8 — muted/selection derive from it).
    #[test]
    fn minimal_theme_derives_tiers() {
        let toml = "background = \"#1e1e2e\"\nforeground = \"#cdd6f4\"\naccent = \"#89b4fa\"\ncolor8 = \"#585b70\"\n";
        let dir = write_state("minimal", toml, None, false);
        let theme = load(&dir).expect("minimal resolves");
        let s = &theme.palette.scheme;
        assert_eq!(hex(&s.border), "#585b70", "muted ← color8");
        assert_eq!(hex(&s.surface_selected), "#585b70", "selection ← color8");
        assert_eq!(hex(&s.surface), "#1e1e2e", "lighter ← color0 ← background");
    }

    // Upstream `mix_color` rounding is NOT in the ported subset: the
    // cascade's shade derivations cover only chains `first()` can resolve;
    // bright-*/brown/darker_background mixes are never consumed by the
    // token map (see protocol-notes).

    /// Hex grammar: 6/8 digits only, both cases, junk rejected.
    #[test]
    fn hex_grammar() {
        assert_eq!(parse_hex("#1e1e2E"), Some((0x1e, 0x1e, 0x2e, 0xff)));
        assert_eq!(parse_hex("#DEE3E5"), Some((0xde, 0xe3, 0xe5, 0xff)));
        assert_eq!(parse_hex("#81d69280"), Some((0x81, 0xd6, 0x92, 0x80)));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("rgb(10,20,30)"), None);
        assert_eq!(parse_hex(""), None);
        assert_eq!(parse_hex("#"), None);
        assert_eq!(parse_hex("#zzzzzz"), None);
    }

    /// Owner light fixtures (docs/omarchy-owner/, commit 8cbfb65) map onto the
    /// flat light tokens: full tier set, readable text, visible border, a
    /// keyboard focus ring that is never as faint as hover.
    #[test]
    fn owner_light_theme_maps_to_flat_tokens() {
        let dir = write_state("owner-light", OWNER_COLORS, Some("owner-light"), false);
        fs::write(dir.join("shell.toml"), OWNER_SHELL).expect("owner shell.toml");
        let theme = load(&dir).expect("owner light resolves");
        assert!(matches!(theme.mode, Mode::Light));
        let s = &theme.palette.scheme;
        assert_eq!(hex(&s.background), "#fafafa");
        assert_eq!(hex(&s.surface), "#f5f5f5", "lighter tier");
        assert_eq!(hex(&s.surface_alt), "#dedede", "darker tier");
        assert_eq!(hex(&s.surface_hover), "#d0d0d0", "selection tier");
        assert_eq!(hex(&s.text), "#212121");
        assert_eq!(hex(&s.text_dim), "#757575", "dark_foreground tier");
        assert_eq!(hex(&s.accent), "#3264eb");
        assert_eq!(hex(&s.link), "#3264eb");
        assert_eq!(hex(&s.text_on_accent), "#fafafa");
        assert_eq!(
            hex(&s.border),
            "#757575",
            "muted #9e9e9e is ~2.6:1 on #fafafa"
        );
        assert!(
            contrast(
                parse_hex3("#212121").unwrap(),
                parse_hex3("#fafafa").unwrap()
            ) >= 4.5,
            "body text contrast"
        );
        assert!(
            contrast(
                parse_hex3("#757575").unwrap(),
                parse_hex3("#fafafa").unwrap()
            ) >= 3.0,
            "border visible on #fafafa"
        );
        assert!(
            (s.selection.alpha_f() - 0.35).abs() < 1e-2,
            "selection alpha"
        );

        let c = &theme.palette.controls;
        assert_eq!(c.border_width, 1);
        assert_eq!(hex(&c.fill), "#212121");
        assert!((c.fill.alpha_f() - 0.04).abs() < 1e-2);
        assert_eq!(hex(&c.focus_border), "#3264eb", "focus ring = accent");
        assert!(
            (c.focus_border.alpha_f() - 1.0).abs() < 1e-3,
            "focus ring at full alpha"
        );
        assert!((c.hover_fill.alpha_f() - 0.08).abs() < 1e-2);
    }

    /// shell.toml keys override the flat defaults; the rest stay default.
    #[test]
    fn shell_toml_overrides_controls() {
        let shell = concat!(
            "[controls]\n",
            "normal-border-width = \"2 1\"\n",
            "normal-fill-alpha = 0.10 # override\n",
            "focus-border = \"#3264eb\"\n",
            "focus-border-alpha = 0.9\n",
            "[font]\n",
            "base-size = 12\n",
        );
        let dir = write_state("shell-override", SELFTEST_FIXTURE, None, false);
        fs::write(dir.join("shell.toml"), shell).expect("shell fixture");
        let theme = load(&dir).expect("resolves");
        let c = &theme.palette.controls;
        assert_eq!(c.border_width, 2, "list form takes the first scalar");
        assert!(
            (c.fill.alpha_f() - 0.10).abs() < 1e-2,
            "inline comment ignored"
        );
        assert_eq!(hex(&c.focus_border), "#3264eb", "explicit focus color");
        assert!(
            (c.focus_border.alpha_f() - 0.9).abs() < 1e-2,
            "alpha ≥ 0.6 keeps the explicit ring"
        );
        assert!(
            (c.hover_fill.alpha_f() - 0.08).abs() < 1e-2,
            "missing key falls back"
        );
    }

    /// Owner type scale: `[font] base-size = 12` derives the Omarchy ratios,
    /// `[spacing] scale` multiplies the space tokens, a missing file keeps
    /// the Q1 numbers.
    #[test]
    fn shell_toml_derives_type_and_spacing_scale() {
        let dir = write_state("scale-owner", SELFTEST_FIXTURE, None, false);
        let flat = load(&dir).expect("resolves").scale;
        assert_eq!(flat, Scale::DEFAULT, "no shell.toml keeps the Q1 numbers");
        let owner = concat!(
            "[font]\n",
            "base-size = 12\n",
            "[spacing]\n",
            "scale = 1.5\n",
        );
        fs::write(dir.join("shell.toml"), owner).expect("owner shell");
        let scale = load(&dir).expect("resolves").scale;
        assert_eq!(scale.font_default, 12, "body = base");
        assert_eq!(scale.font_small, 11, "base × 0.917");
        assert_eq!(scale.font_heading, 16, "base × 1.333");
        assert_eq!(scale.font_title, 14, "base × 1.167");
        assert_eq!(
            (
                scale.space_xs,
                scale.space_sm,
                scale.space_md,
                scale.space_lg
            ),
            (3, 9, 18, 27),
            "spacing scale multiplies each token"
        );
    }

    /// Owner surfaces: `[menu]`, `[popups]` and `[tooltip]` read their own
    /// colours, `hyprland.*` references resolve, and per-state control colours
    /// (hover-cursor-color, selected-color) feed their own fills.
    #[test]
    fn shell_toml_maps_surfaces_and_state_colors() {
        let dir = write_state("surfaces", SELFTEST_FIXTURE, None, false);
        let shell = concat!(
            "[hyprland]\n",
            "active-border = \"#3264eb\"\n",
            "[controls]\n",
            "hover-cursor-color = \"#ff0000\"\n",
            "hover-cursor-fill-alpha = 0.5\n",
            "selected-color = \"#00ff00\"\n",
            "selected-fill-alpha = 0.5\n",
            "[menu]\n",
            "background = \"#fafafa\"\n",
            "selected-background = \"#212121\"\n",
            "selected-background-alpha = 0.08\n",
            "[popups]\n",
            "border = \"hyprland.active-border\"\n",
            "border-alpha = 1.0\n",
            "[tooltip]\n",
            "background = \"#101010\"\n",
            "background-alpha = 0.97\n",
        );
        fs::write(dir.join("shell.toml"), shell).expect("surface shell");
        let theme = load(&dir).expect("resolves");
        let s = &theme.palette.surfaces;
        assert_eq!(hex(&s.menu.background), "#fafafa", "menu background");
        assert!(
            (s.menu.selected_background.alpha_f() - 0.08).abs() < 1e-2,
            "selected-background-alpha baked in"
        );
        assert_eq!(hex(&s.popup.border), "#3264eb", "hyprland ref resolved");
        assert_eq!(hex(&s.tooltip.background), "#101010", "tooltip background");
        assert!(
            (s.tooltip.background.alpha_f() - 0.97).abs() < 1e-2,
            "tooltip alpha baked in"
        );
        let c = &theme.palette.controls;
        assert_eq!(hex(&c.hover_fill), "#ff0000", "hover uses its own colour");
        assert_eq!(
            hex(&c.selected_fill),
            "#00ff00",
            "selected uses its own colour"
        );
        assert!(
            (c.fill.alpha_f() - 0.04).abs() < 1e-2,
            "normal fill keeps the flat default alpha"
        );
    }

    /// Missing or broken shell.toml = flat defaults, never a failed load.
    #[test]
    fn missing_shell_toml_uses_flat_defaults() {
        let dir = write_state("no-shell", SELFTEST_FIXTURE, None, false);
        let theme = load(&dir).expect("resolves without shell.toml");
        let c = &theme.palette.controls;
        assert_eq!(c.border_width, 1);
        // Default focus = hover border (same color, alpha 0.25) → accent ring.
        assert_eq!(hex(&c.focus_border), "#89b4fa");
        fs::write(dir.join("shell.toml"), "[controls\n garbage = = =\n").expect("broken shell");
        let broken = load(&dir).expect("broken shell.toml still resolves");
        assert_eq!(broken.palette.controls.border_width, 1);
    }

    /// The screenshot fixture is the owner's light palette: every key it
    /// carries must equal the owner's colors.toml.
    #[test]
    fn screenshot_fixture_matches_owner_colors() {
        let owner = parse(OWNER_COLORS);
        for (key, value) in parse(SCREENSHOT_FIXTURE_LIGHT) {
            assert_eq!(owner.get(&key), Some(&value), "fixture key {key}");
        }
    }
}
