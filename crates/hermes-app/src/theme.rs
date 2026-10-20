//! Theme tokens + resolution engine (cards T6/T10).
//!
//! Every color the QML UI may use lives behind the `Theme` QML singleton;
//! color literals live ONLY in this module (AGENTS.md, mobile issue #622
//! parity). The engine follows card T10's design stance, recorded in
//! docs/protocol-notes.md (omarchy-theme section):
//!
//! - The DEFAULT preset is the neutral, modern Linux-first palette ported
//!   1:1 from mobile's Slate (`../mobile/.../theme/presets/DefaultScheme.kt`)
//!   with its semantic `HermesStatusColors` (success/warning/error/info are
//!   ALWAYS semantic tokens — never derived from any scheme, not even under
//!   the Omarchy adapter).
//! - When the host runs Omarchy, the adapter in [`omarchy`] reads the live
//!   current-theme state (`<XDG_STATE_HOME>/omarchy/current/theme/colors.toml`,
//!   the exact paths the upstream consumer binaries read) and maps it into
//!   the same token schema — one upstream value per token, nothing invented,
//!   graceful DEFAULT fallback on ANY failure.
//! - A mtime/size poll (QML `Timer` → `Theme.poll()`) hot-reloads the
//!   palette when the user switches their Omarchy theme. The resolver reads
//!   the state dir through the standard `XDG_STATE_HOME` (or `$HOME/.local/
//!   state`) — the selftest seeds that with an upstream-schema fixture.
//!
//! The numeric tokens (spacing/type/radius) follow mobile DESIGN.md's scale
//! and never change at runtime (CONSTANT properties).

mod omarchy;

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QColor, QString};
use std::fs;
use std::path::{Path, PathBuf};

use crate::chrome;

// ── numeric scale (pinned by tests; mobile DESIGN.md Spacing/Shapes/Type) ──

pub const SPACE_XS: i32 = 2;
pub const SPACE_SM: i32 = 6;
pub const SPACE_MD: i32 = 12;
pub const SPACE_LG: i32 = 18;

// Flat shape (Q1, Omarchy look): square corners on every surface.
pub const RADIUS_SM: i32 = 0;
pub const RADIUS_MD: i32 = 0;

/// Default border width in px (Q1 flat shape). An Omarchy
/// `[controls] normal-border-width` in shell.toml overrides it.
pub const BORDER_WIDTH: i32 = 1;

pub const FONT_SMALL: i32 = 12;
pub const FONT_DEFAULT: i32 = 14;
pub const FONT_HEADING: i32 = 20;

/// Monospace family token (E1.3 processes-panel output tails, mobile parity:
/// the inspection logs render `FontFamily.Monospace`). A fontconfig alias —
/// resolved per host at render time, so no concrete face is hard-pinned.
pub const FONT_MONO_FAMILY: &str = "monospace";

/// UI font family token (Q1): the same fontconfig alias, so the whole app
/// follows the user's Omarchy font (`omarchy-font-set` rewrites the alias).
pub const FONT_FAMILY: &str = "monospace";

/// The modal-scrim veil alpha baked into every preset's scrim token (T6's
/// scrim behaviour carried over; the color behind is per-preset now).
const SCRIM_ALPHA: f32 = 0.45;

// ── token schema (the desktop equivalent of mobile's PaletteColors) ──

/// Which mode a palette renders; every preset ships both.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Dark,
    Light,
}

#[derive(Clone)]
pub(crate) struct SchemeColors {
    pub background: QColor,
    pub surface: QColor,
    pub surface_hover: QColor,
    pub surface_selected: QColor,
    pub border: QColor,
    pub text: QColor,
    pub text_dim: QColor,
    pub accent: QColor,
    pub scrim: QColor,
    /// Q1: darker tier (Omarchy `darker_background`) for recessed surfaces.
    pub surface_alt: QColor,
    /// Q1: text selection highlight (alpha baked in).
    pub selection: QColor,
    /// Q1: text drawn on top of the accent fill.
    pub text_on_accent: QColor,
    /// Q1: hyperlink color (the accent).
    pub link: QColor,
}

/// Port of mobile `HermesStatusColors` (semantic model, `on*` on fills).
#[derive(Clone)]
pub(crate) struct StatusColors {
    pub success: QColor,
    pub success_container: QColor,
    pub on_success: QColor,
    pub warning: QColor,
    pub warning_container: QColor,
    pub on_warning: QColor,
    pub error: QColor,
    pub error_container: QColor,
    pub on_error: QColor,
    pub on_error_container: QColor,
    pub info: QColor,
    pub info_container: QColor,
    pub on_info: QColor,
    pub neutral: QColor,
}

#[derive(Clone)]
pub(crate) struct ModePalette {
    pub scheme: SchemeColors,
    pub status: StatusColors,
    pub controls: ControlTokens,
    pub surfaces: Surfaces,
}

/// One floating surface (menu, popup, tooltip): background + text + border,
/// plus the selected row pair (only menus draw selected rows).
#[derive(Clone)]
pub(crate) struct Surface {
    pub background: QColor,
    pub text: QColor,
    pub border: QColor,
    pub selected_background: QColor,
    pub selected_text: QColor,
}

/// Floating-surface tokens (Q2): Omarchy `[menu]`, `[popups]`, `[tooltip]`.
#[derive(Clone)]
pub(crate) struct Surfaces {
    pub menu: Surface,
    pub popup: Surface,
    pub tooltip: Surface,
}

impl Surfaces {
    /// Non-Omarchy hosts: menus, popups and tooltips use the scheme tiers.
    pub(crate) fn from_scheme(s: &SchemeColors) -> Surfaces {
        let surface = |background: &QColor| Surface {
            background: background.clone(),
            text: s.text.clone(),
            border: s.border.clone(),
            selected_background: s.surface_selected.clone(),
            selected_text: s.text.clone(),
        };
        Surfaces {
            menu: surface(&s.surface),
            popup: surface(&s.surface),
            tooltip: surface(&s.surface_alt),
        }
    }

    /// Placeholder for a literal palette; `default_preset` derives the real
    /// values from the scheme right after construction.
    pub(crate) fn unset() -> Surfaces {
        let blank = || Surface {
            background: col((0, 0, 0)),
            text: col((0, 0, 0)),
            border: col((0, 0, 0)),
            selected_background: col((0, 0, 0)),
            selected_text: col((0, 0, 0)),
        };
        Surfaces {
            menu: blank(),
            popup: blank(),
            tooltip: blank(),
        }
    }
}

/// Control chrome tokens (Q1). Alpha is baked into each QColor; Q2 applies
/// them to every control. `border_width` is the app-wide px width.
#[derive(Clone)]
pub(crate) struct ControlTokens {
    pub fill: QColor,
    pub border: QColor,
    pub hover_fill: QColor,
    pub hover_border: QColor,
    pub focus_border: QColor,
    pub selected_fill: QColor,
    pub pressed_fill: QColor,
    pub border_width: i32,
}

/// Source values for [`ControlTokens`]: channel triples plus fractional
/// alphas, as Omarchy's shell.toml `[controls]` section declares them.
#[derive(Clone)]
pub(crate) struct ControlSpec {
    pub fill: (u8, u8, u8),
    pub fill_alpha: f32,
    pub border: (u8, u8, u8),
    pub border_alpha: f32,
    pub border_width: i32,
    pub hover_color: (u8, u8, u8),
    pub hover_fill_alpha: f32,
    pub hover_border: (u8, u8, u8),
    pub hover_border_alpha: f32,
    pub focus_border: (u8, u8, u8),
    pub focus_border_alpha: f32,
    pub selected_color: (u8, u8, u8),
    pub selected_fill_alpha: f32,
    pub pressed_fill_alpha: f32,
    pub selection_fill_alpha: f32,
}

/// The flat control defaults, used by non-Omarchy hosts and for any key an
/// Omarchy shell.toml omits. Values match the owner's generated Omarchy 4.0.6
/// shell.toml (docs/omarchy-owner/shell.toml).
pub(crate) fn default_control_spec(fg: (u8, u8, u8)) -> ControlSpec {
    ControlSpec {
        fill: fg,
        fill_alpha: 0.04,
        border: fg,
        border_alpha: 0.4,
        border_width: BORDER_WIDTH,
        hover_color: fg,
        hover_fill_alpha: 0.08,
        hover_border: fg,
        hover_border_alpha: 0.25,
        focus_border: fg,
        focus_border_alpha: 0.25,
        selected_color: fg,
        selected_fill_alpha: 0.18,
        pressed_fill_alpha: 0.22,
        selection_fill_alpha: 0.35,
    }
}

/// Resolve a spec into tokens. Focus rule (Q1 decision): when the focus ring
/// has the same color as the hover border and an alpha under 0.6 (Omarchy's
/// default makes focus identical to hover), the ring is the accent at full
/// alpha, so keyboard focus stays clearly visible. Hover and selected fills
/// use their own state colors (Q2); pressed darkens the normal fill.
pub(crate) fn control_tokens(spec: &ControlSpec, accent: (u8, u8, u8)) -> ControlTokens {
    let (focus, focus_alpha) =
        if spec.focus_border == spec.hover_border && spec.focus_border_alpha < 0.6 {
            (accent, 1.0)
        } else {
            (spec.focus_border, spec.focus_border_alpha)
        };
    ControlTokens {
        fill: rgba(spec.fill, spec.fill_alpha),
        border: rgba(spec.border, spec.border_alpha),
        hover_fill: rgba(spec.hover_color, spec.hover_fill_alpha),
        hover_border: rgba(spec.hover_border, spec.hover_border_alpha),
        focus_border: rgba(focus, focus_alpha),
        selected_fill: rgba(spec.selected_color, spec.selected_fill_alpha),
        pressed_fill: rgba(spec.fill, spec.pressed_fill_alpha),
        border_width: spec.border_width,
    }
}

/// A channel triple at a fractional alpha (0 invisible … 1 opaque).
pub(crate) fn rgba(c: (u8, u8, u8), alpha: f32) -> QColor {
    QColor::from_rgba_f(
        f32::from(c.0) / 255.0,
        f32::from(c.1) / 255.0,
        f32::from(c.2) / 255.0,
        alpha,
    )
}

/// The adapter's resolved Omarchy scheme (channel triples; `hex` forms).
pub(crate) struct Palette {
    pub background: (u8, u8, u8),
    pub foreground: (u8, u8, u8),
    pub accent: (u8, u8, u8),
    pub muted: (u8, u8, u8),
    pub selection: (u8, u8, u8),
    pub lighter_background: (u8, u8, u8),
    pub darker_background: (u8, u8, u8),
    pub dark_foreground: (u8, u8, u8),
}

fn col(c: (u8, u8, u8)) -> QColor {
    QColor::from_rgb(i32::from(c.0), i32::from(c.1), i32::from(c.2))
}

/// A color with the scrim veil alpha applied (only token that carries one).
fn veiled(c: (u8, u8, u8)) -> QColor {
    QColor::from_rgba_f(
        f32::from(c.0) / 255.0,
        f32::from(c.1) / 255.0,
        f32::from(c.2) / 255.0,
        SCRIM_ALPHA,
    )
}

// ── DEFAULT preset: port of mobile Slate (presets/DefaultScheme.kt) ──

/// The DEFAULT preset — neutral slate surfaces with teal accent notes, both
/// modes, ported verbatim from mobile's `DefaultScheme.kt` swatches (values
/// commented with their mobile names). Desktop token mapping:
/// background=background, surface=surfaceContainer, surface_hover=
/// surfaceContainerHigh, surface_selected=surfaceContainerHighest,
/// border=outlineVariant, text=onBackground, text_dim=onSurfaceVariant,
/// accent=primary, scrim=scrim slot at SCRIM_ALPHA. Status colors are the
/// preset's own `HermesStatusColors` port (semantic, never scheme-derived).
pub(crate) fn default_preset() -> ModePalettePair {
    // Dark (Slate Dark — "bright" high-visibility accents on dark surfaces).
    let dark = ModePalette {
        surfaces: Surfaces::unset(),
        scheme: SchemeColors {
            background: col((0x0f, 0x14, 0x16)),       // SlateDarkBg0
            surface: col((0x1b, 0x20, 0x22)),          // surfaceContainer = SlateDarkBg2
            surface_hover: col((0x25, 0x2b, 0x2d)),    // surfaceContainerHigh = bg3
            surface_selected: col((0x30, 0x36, 0x38)), // containerHighest = bg4
            border: col((0x25, 0x2b, 0x2d)),           // outlineVariant = SlateDarkBg3
            text: col((0xde, 0xe3, 0xe5)),             // onBackground = SlateDarkFg1
            text_dim: col((0xbe, 0xc8, 0xca)),         // onSurfaceVariant = SlateDarkFg3
            accent: col((0x80, 0xd5, 0xd2)),           // primary = SlateBrightTeal
            scrim: veiled((0x0f, 0x14, 0x16)),         // scheme scrim slot (bg0)
            surface_alt: col((0x25, 0x2b, 0x2d)),      // surfaceContainerHigh (desktop tier)
            selection: rgba((0x80, 0xd5, 0xd2), 0.35), // accent at the selection alpha
            text_on_accent: col((0x0f, 0x14, 0x16)),   // bg0 on the bright teal
            link: col((0x80, 0xd5, 0xd2)),             // accent
        },
        status: StatusColors {
            success: col((0x81, 0xd6, 0x92)),           // SlateBrightGreen
            success_container: col((0x25, 0x2b, 0x2d)), // SlateDarkBg3
            on_success: col((0x0f, 0x14, 0x16)),        // SlateDarkBg0
            warning: col((0xec, 0xc2, 0x48)),           // SlateBrightYellow
            warning_container: col((0x25, 0x2b, 0x2d)),
            on_warning: col((0x0f, 0x14, 0x16)),
            error: col((0xff, 0xb4, 0xab)), // SlateBrightRed
            error_container: col((0x25, 0x2b, 0x2d)),
            on_error: col((0x0f, 0x14, 0x16)),
            on_error_container: col((0xff, 0xb4, 0xab)), // SlateBrightRed
            info: col((0x8e, 0xce, 0xff)),               // SlateBrightInfo
            info_container: col((0x25, 0x2b, 0x2d)),
            on_info: col((0x0f, 0x14, 0x16)),
            neutral: col((0x9e, 0x9e, 0x9e)), // mobile StatusGrey default
        },
        controls: control_tokens(
            &default_control_spec((0xde, 0xe3, 0xe5)),
            (0x80, 0xd5, 0xd2),
        ),
    };

    // Light (Slate Light — "faded" muted accents for light-surface contrast).
    let light = ModePalette {
        surfaces: Surfaces::unset(),
        scheme: SchemeColors {
            background: col((0xf5, 0xfa, 0xfc)),       // SlateLightBg0
            surface: col((0xe9, 0xee, 0xf0)),          // surfaceContainer = SlateLightBg2
            surface_hover: col((0xe3, 0xe8, 0xea)),    // surfaceContainerHigh = bg3
            surface_selected: col((0xde, 0xe3, 0xe5)), // containerHighest = bg4
            border: col((0xe3, 0xe8, 0xea)),           // outlineVariant = SlateLightBg3
            text: col((0x17, 0x1c, 0x1e)),             // onBackground = SlateLightFg1
            text_dim: col((0x3f, 0x48, 0x4a)),         // onSurfaceVariant = SlateLightFg3
            accent: col((0x00, 0x6a, 0x68)),           // primary = SlateFadedTeal
            scrim: veiled((0xf5, 0xfa, 0xfc)),         // scheme scrim slot (bg0)
            surface_alt: col((0xe3, 0xe8, 0xea)),      // surfaceContainerHigh (desktop tier)
            selection: rgba((0x00, 0x6a, 0x68), 0.35), // accent at the selection alpha
            text_on_accent: col((0xf5, 0xfa, 0xfc)),   // bg0 on the faded teal
            link: col((0x00, 0x6a, 0x68)),             // accent
        },
        status: StatusColors {
            success: col((0x12, 0x6d, 0x2b)),           // SlateFadedGreen
            success_container: col((0xe3, 0xe8, 0xea)), // SlateLightBg3
            on_success: col((0xf5, 0xfa, 0xfc)),        // SlateLightBg0
            warning: col((0x72, 0x5c, 0x00)),           // SlateFadedYellow
            warning_container: col((0xe3, 0xe8, 0xea)),
            on_warning: col((0xf5, 0xfa, 0xfc)),
            error: col((0xba, 0x1a, 0x1a)), // SlateFadedRed
            error_container: col((0xe3, 0xe8, 0xea)),
            on_error: col((0xf5, 0xfa, 0xfc)),
            on_error_container: col((0xba, 0x1a, 0x1a)), // SlateFadedRed
            info: col((0x00, 0x63, 0x93)),               // SlateFadedInfo
            info_container: col((0xe3, 0xe8, 0xea)),
            on_info: col((0xf5, 0xfa, 0xfc)),
            neutral: col((0x9e, 0x9e, 0x9e)), // mobile StatusGrey default
        },
        controls: control_tokens(
            &default_control_spec((0x17, 0x1c, 0x1e)),
            (0x00, 0x6a, 0x68),
        ),
    };

    let mut pair = ModePalettePair { dark, light };
    pair.dark.surfaces = Surfaces::from_scheme(&pair.dark.scheme);
    pair.light.surfaces = Surfaces::from_scheme(&pair.light.scheme);
    pair
}

pub(crate) struct ModePalettePair {
    pub dark: ModePalette,
    pub light: ModePalette,
}

impl ModePalettePair {
    pub(crate) fn palette(&self, mode: Mode) -> &ModePalette {
        match mode {
            Mode::Dark => &self.dark,
            Mode::Light => &self.light,
        }
    }
}

// ── resolution (adapter → fallback) ──

/// What the resolver produced: the palette to render plus where it came from.
pub(crate) struct Resolution {
    pub palette: ModePalette,
    pub source: String,
    pub is_dark: bool,
    pub scale: Scale,
}

/// Type and spacing scale (Q2 owner decisions). The DEFAULT preset keeps the
/// Q1 values; an Omarchy shell.toml derives them from `[font] base-size` and
/// `[spacing] scale`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Scale {
    pub font_small: i32,
    pub font_default: i32,
    pub font_heading: i32,
    pub font_title: i32,
    pub space_xs: i32,
    pub space_sm: i32,
    pub space_md: i32,
    pub space_lg: i32,
}

impl Scale {
    /// The DEFAULT preset scale (the Q1 numbers, unscaled).
    pub(crate) const DEFAULT: Scale = Scale {
        font_small: FONT_SMALL,
        font_default: FONT_DEFAULT,
        font_heading: FONT_HEADING,
        font_title: 16,
        space_xs: SPACE_XS,
        space_sm: SPACE_SM,
        space_md: SPACE_MD,
        space_lg: SPACE_LG,
    };

    /// Type scale from the Omarchy `[font] base-size` (the rem root): body =
    /// base, small = base × 0.917, heading = base × 1.333, title = base × 1.167.
    pub(crate) fn from_base_font(base: i32) -> Scale {
        let scaled = |factor: f32| (base as f32 * factor).round() as i32;
        Scale {
            font_small: scaled(0.917),
            font_default: base,
            font_heading: scaled(1.333),
            font_title: scaled(1.167),
            ..Scale::DEFAULT
        }
    }

    /// Multiply every spacing token by the Omarchy `[spacing] scale` factor.
    pub(crate) fn with_space_factor(self, factor: f32) -> Scale {
        let scaled = |v: i32| (v as f32 * factor).round() as i32;
        Scale {
            space_xs: scaled(self.space_xs),
            space_sm: scaled(self.space_sm),
            space_md: scaled(self.space_md),
            space_lg: scaled(self.space_lg),
            ..self
        }
    }
}

/// The Omarchy current-theme state dir: `<XDG_STATE_HOME>/omarchy/current/
/// theme` (state root defaults to `$HOME/.local/state` — the exact paths the
/// upstream `omarchy-theme-*` binaries read; missing HOME degrades to a
/// relative path that cannot exist, i.e. the DEFAULT fallback).
pub(crate) fn omarchy_state_dir() -> PathBuf {
    let root = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join(".local/state"))
                .unwrap_or_default()
        });
    root.join("omarchy/current/theme")
}

/// Default-mode override for TESTS AND DEBUGGING ONLY (`RUSTY_HERMES_THEME=
/// light|dark`): how the DEFAULT preset renders when there is no Omarchy
/// state (or it fails). An active Omarchy theme always decides its own mode.
fn default_mode() -> Mode {
    match std::env::var("RUSTY_HERMES_THEME").as_deref() {
        Ok("light") => Mode::Light,
        _ => Mode::Dark,
    }
}

/// Resolve a theme against an explicit state dir (`None` = force the
/// DEFAULT preset — the tests and the selftest fallback probe use this).
pub(crate) fn resolve(dir: Option<&Path>, default_mode: Mode) -> Resolution {
    if let Some(dir) = dir
        && let Some(theme) = omarchy::load(dir)
    {
        return Resolution {
            palette: theme.palette,
            source: format!("omarchy:{}", theme.name),
            is_dark: matches!(theme.mode, Mode::Dark),
            scale: theme.scale,
        };
    }
    let pair = default_preset();
    Resolution {
        palette: pair.palette(default_mode).clone(),
        source: String::from("default"),
        is_dark: matches!(default_mode, Mode::Dark),
        scale: Scale::DEFAULT,
    }
}

/// The production resolution: the host's live Omarchy state, else DEFAULT.
pub(crate) fn resolve_current() -> Resolution {
    resolve(Some(&omarchy_state_dir()), default_mode())
}

/// Selftest only: point `XDG_STATE_HOME` at a fresh state dir holding an
/// upstream-schema Omarchy fixture (real catppuccin swatches + the real
/// `theme.name` sibling) so the offscreen replay exercises the adapter path.
pub fn seed_selftest_state() {
    let dir = std::env::temp_dir().join("rusty-hermes-selftest-state");
    let theme_dir = dir.join("omarchy/current/theme");
    let _ = fs::create_dir_all(&theme_dir);
    fs::write(theme_dir.join("colors.toml"), omarchy::SELFTEST_FIXTURE)
        .expect("selftest fixture colors.toml");
    fs::write(dir.join("omarchy/current/theme.name"), "catppuccin")
        .expect("selftest fixture theme.name");
    // SAFETY: single-threaded startup, before any Qt object reads the env.
    unsafe { std::env::set_var("XDG_STATE_HOME", &dir) };
}

/// `--screenshot` only: seed `<state_root>/omarchy/current/` with the capture
/// fixture — the owner's light palette, or the catppuccin dark fixture. The
/// caller points `XDG_STATE_HOME` at `state_root` (a temp dir, never the
/// user's real state); the `none` preset seeds nothing (DEFAULT renders).
pub(crate) fn seed_screenshot_state(state_root: &Path, light: bool) -> std::io::Result<()> {
    let current = state_root.join("omarchy/current");
    let theme_dir = current.join("theme");
    fs::create_dir_all(&theme_dir)?;
    let (colors, name) = if light {
        (omarchy::SCREENSHOT_FIXTURE_LIGHT, "screenshot-light")
    } else {
        (omarchy::SELFTEST_FIXTURE, "catppuccin")
    };
    fs::write(theme_dir.join("colors.toml"), colors)?;
    fs::write(current.join("theme.name"), name)
}

// ── QML singleton bridge ──

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qcolor.h");
        /// A Qt Gui color value.
        type QColor = cxx_qt_lib::QColor;
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        /// Theme tokens exposed to QML as the `Theme` singleton. Every color
        /// re-resolves when the host's Omarchy theme switches: the shared
        /// `paletteChanged` NOTIFY (T7's single-explicit-signal pattern)
        /// makes ALL bindings re-read; the numeric tokens never change
        /// (CONSTANT, no notify needed).
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        // ── scheme (the ONLY color literals live in this module) ──
        #[qproperty(QColor, color_background, cxx_name = "colorBackground", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_surface, cxx_name = "colorSurface", READ, NOTIFY = palette_changed)]
        #[qproperty(
            QColor,
            color_surface_hover,
            cxx_name = "colorSurfaceHover",
            READ,
            NOTIFY = palette_changed
        )]
        #[qproperty(
            QColor,
            color_surface_selected,
            cxx_name = "colorSurfaceSelected",
            READ,
            NOTIFY = palette_changed
        )]
        #[qproperty(QColor, color_border, cxx_name = "colorBorder", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_text, cxx_name = "colorText", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_text_dim, cxx_name = "colorTextDim", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_accent, cxx_name = "colorAccent", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_scrim, cxx_name = "colorScrim", READ, NOTIFY = palette_changed)]
        // ── semantic status (never scheme-derived, card rule) ──
        #[qproperty(QColor, color_success, cxx_name = "colorSuccess", READ, NOTIFY = palette_changed)]
        #[qproperty(
            QColor,
            color_success_container,
            cxx_name = "colorSuccessContainer",
            READ,
            NOTIFY = palette_changed
        )]
        #[qproperty(QColor, color_on_success, cxx_name = "colorOnSuccess", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_warning, cxx_name = "colorWarning", READ, NOTIFY = palette_changed)]
        #[qproperty(
            QColor,
            color_warning_container,
            cxx_name = "colorWarningContainer",
            READ,
            NOTIFY = palette_changed
        )]
        #[qproperty(QColor, color_on_warning, cxx_name = "colorOnWarning", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_error, cxx_name = "colorError", READ, NOTIFY = palette_changed)]
        #[qproperty(
            QColor,
            color_error_container,
            cxx_name = "colorErrorContainer",
            READ,
            NOTIFY = palette_changed
        )]
        #[qproperty(QColor, color_on_error, cxx_name = "colorOnError", READ, NOTIFY = palette_changed)]
        #[qproperty(
            QColor,
            color_on_error_container,
            cxx_name = "colorOnErrorContainer",
            READ,
            NOTIFY = palette_changed
        )]
        #[qproperty(QColor, color_info, cxx_name = "colorInfo", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_info_container, cxx_name = "colorInfoContainer", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_on_info, cxx_name = "colorOnInfo", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_neutral, cxx_name = "colorNeutral", READ, NOTIFY = palette_changed)]
        // ── Q1 look tokens (flat shell; Q2 applies them to every control) ──
        #[qproperty(QColor, color_surface_alt, cxx_name = "colorSurfaceAlt", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_selection, cxx_name = "colorSelection", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_text_on_accent, cxx_name = "colorTextOnAccent", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_link, cxx_name = "colorLink", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_control_fill, cxx_name = "colorControlFill", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_control_border, cxx_name = "colorControlBorder", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_control_hover_fill, cxx_name = "colorControlHoverFill", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_control_hover_border, cxx_name = "colorControlHoverBorder", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_control_focus_border, cxx_name = "colorControlFocusBorder", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_control_selected_fill, cxx_name = "colorControlSelectedFill", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_control_pressed_fill, cxx_name = "colorControlPressedFill", READ, NOTIFY = palette_changed)]
        // ── floating surfaces (Q2: Omarchy [menu] / [popups] / [tooltip]) ──
        #[qproperty(QColor, color_menu_background, cxx_name = "colorMenuBackground", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_menu_text, cxx_name = "colorMenuText", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_menu_border, cxx_name = "colorMenuBorder", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_menu_selected_background, cxx_name = "colorMenuSelectedBackground", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_menu_selected_text, cxx_name = "colorMenuSelectedText", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_popup_background, cxx_name = "colorPopupBackground", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_popup_text, cxx_name = "colorPopupText", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_popup_border, cxx_name = "colorPopupBorder", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_tooltip_background, cxx_name = "colorTooltipBackground", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_tooltip_text, cxx_name = "colorTooltipText", READ, NOTIFY = palette_changed)]
        #[qproperty(QColor, color_tooltip_border, cxx_name = "colorTooltipBorder", READ, NOTIFY = palette_changed)]
        // ── type + spacing scale (Q2: shell.toml [font] base-size, [spacing] scale;
        // NOTIFY so an Omarchy theme switch re-derives them) ──
        #[qproperty(i32, font_small, cxx_name = "fontSmall", READ, NOTIFY = palette_changed)]
        #[qproperty(i32, font_default, cxx_name = "fontDefault", READ, NOTIFY = palette_changed)]
        #[qproperty(i32, font_heading, cxx_name = "fontHeading", READ, NOTIFY = palette_changed)]
        #[qproperty(i32, font_title, cxx_name = "fontTitle", READ, NOTIFY = palette_changed)]
        #[qproperty(QString, font_mono_family, cxx_name = "fontMonoFamily", READ, CONSTANT)]
        #[qproperty(QString, font_family, cxx_name = "fontFamily", READ, CONSTANT)]
        #[qproperty(i32, space_xs, cxx_name = "spaceXs", READ, NOTIFY = palette_changed)]
        #[qproperty(i32, space_sm, cxx_name = "spaceSm", READ, NOTIFY = palette_changed)]
        #[qproperty(i32, space_md, cxx_name = "spaceMd", READ, NOTIFY = palette_changed)]
        #[qproperty(i32, space_lg, cxx_name = "spaceLg", READ, NOTIFY = palette_changed)]
        #[qproperty(i32, radius_sm, cxx_name = "radiusSm", READ, CONSTANT)]
        #[qproperty(i32, radius_md, cxx_name = "radiusMd", READ, CONSTANT)]
        #[qproperty(i32, border_width, cxx_name = "borderWidth", READ, NOTIFY = palette_changed)]
        // ── Q7 zoom: a percent (70..200) applied to the font + spacing tokens
        // above; NOTIFY so every binding re-reads on a zoom step ──
        #[qproperty(i32, zoom_percent, cxx_name = "zoomPercent", READ, NOTIFY = palette_changed)]
        // ── resolution state (what is currently applied) ──
        #[qproperty(QString, theme_source, cxx_name = "themeSource", READ, NOTIFY = palette_changed)]
        #[qproperty(bool, is_dark, cxx_name = "isDark", READ, NOTIFY = palette_changed)]
        type Theme = super::ThemeRust;

        /// Shared property-change notification for the resolved palette.
        #[qsignal]
        #[cxx_name = "paletteChanged"]
        fn palette_changed(self: Pin<&mut Self>);

        /// Watcher tick: re-stat the Omarchy state files and re-resolve when
        /// either changed (main.qml's 2 s Timer; keep Qt on the GUI thread).
        #[qinvokable]
        fn poll(self: Pin<&mut Self>);

        /// Q7 zoom: set the UI zoom percent (clamped to 70..200). Re-derives
        /// the font + spacing tokens and notifies every binding; a no-op when
        /// the value is unchanged. Shell owns the steps; QML forwards them.
        #[qinvokable]
        #[cxx_name = "setZoomPercent"]
        fn set_zoom_percent(self: Pin<&mut Self>, percent: i32);

        /// Selftest probe (T6 debugMatchAction precedent): force the DEFAULT
        /// preset regardless of host state — the fallback path.
        #[qinvokable]
        #[cxx_name = "debugApplyDefault"]
        fn debug_apply_default(self: Pin<&mut Self>);

        /// Selftest probe: rewrite the seeded state fixture to the light
        /// upstream theme so a following `poll()` exercises the REAL
        /// watcher loop (stat change → re-resolve → notify).
        #[qinvokable]
        #[cxx_name = "debugLightFixture"]
        fn debug_light_fixture(self: Pin<&mut Self>);

        /// Selftest probe: re-resolve from the current host state dir.
        #[qinvokable]
        #[cxx_name = "debugApplyCurrent"]
        fn debug_apply_current(self: Pin<&mut Self>);
    }
}

/// File stamp pair for the watcher (mtime+size of one state file).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    mtime: (i64, u32),
    size: u64,
}

impl Stamp {
    fn of(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        let mtime = meta
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        Some(Stamp {
            mtime: (mtime.as_secs() as i64, mtime.subsec_nanos()),
            size: meta.len(),
        })
    }
}

/// mtime+size watcher over the two Omarchy state files. Poll-only by design
/// (no inotify dep): theme state changes only when a user switches themes.
struct WatchState {
    dir: PathBuf,
    colors: Option<Stamp>,
    name: Option<Stamp>,
    shell: Option<Stamp>,
}

impl WatchState {
    fn fresh(dir: PathBuf) -> Self {
        let colors = Stamp::of(&dir.join("colors.toml"));
        let name = Stamp::of(&dir.parent().unwrap_or(&dir).join("theme.name"));
        let shell = Stamp::of(&dir.join("shell.toml"));
        Self {
            dir,
            colors,
            name,
            shell,
        }
    }

    /// Re-stat both files; true when anything changed since last time
    /// (first call settles the cache without reporting a false change).
    fn refresh(&mut self) -> bool {
        let colors = Stamp::of(&self.dir.join("colors.toml"));
        let name = Stamp::of(&self.dir.parent().unwrap_or(&self.dir).join("theme.name"));
        let shell = Stamp::of(&self.dir.join("shell.toml"));
        let changed = self.colors != colors || self.name != name || self.shell != shell;
        self.colors = colors;
        self.name = name;
        self.shell = shell;
        changed
    }
}

/// Rust state behind the `Theme` QML singleton — resolved tokens + watcher.
/// Field names mirror the Q_PROPERTY declarations (property storage).
pub struct ThemeRust {
    color_background: QColor,
    color_surface: QColor,
    color_surface_hover: QColor,
    color_surface_selected: QColor,
    color_border: QColor,
    color_text: QColor,
    color_text_dim: QColor,
    color_accent: QColor,
    color_scrim: QColor,
    color_success: QColor,
    color_success_container: QColor,
    color_on_success: QColor,
    color_warning: QColor,
    color_warning_container: QColor,
    color_on_warning: QColor,
    color_error: QColor,
    color_error_container: QColor,
    color_on_error: QColor,
    color_on_error_container: QColor,
    color_info: QColor,
    color_info_container: QColor,
    color_on_info: QColor,
    color_neutral: QColor,
    color_surface_alt: QColor,
    color_selection: QColor,
    color_text_on_accent: QColor,
    color_link: QColor,
    color_control_fill: QColor,
    color_control_border: QColor,
    color_control_hover_fill: QColor,
    color_control_hover_border: QColor,
    color_control_focus_border: QColor,
    color_control_selected_fill: QColor,
    color_control_pressed_fill: QColor,
    color_menu_background: QColor,
    color_menu_text: QColor,
    color_menu_border: QColor,
    color_menu_selected_background: QColor,
    color_menu_selected_text: QColor,
    color_popup_background: QColor,
    color_popup_text: QColor,
    color_popup_border: QColor,
    color_tooltip_background: QColor,
    color_tooltip_text: QColor,
    color_tooltip_border: QColor,
    font_small: i32,
    font_default: i32,
    font_heading: i32,
    font_title: i32,
    font_mono_family: QString,
    font_family: QString,
    space_xs: i32,
    space_sm: i32,
    space_md: i32,
    space_lg: i32,
    radius_sm: i32,
    radius_md: i32,
    border_width: i32,
    /// Q7 zoom percent and the UNZOOMED type/spacing scale it applies to
    /// (`sync_scale` derives the NOTIFY token fields from the two).
    zoom_percent: i32,
    base_scale: Scale,
    theme_source: QString,
    is_dark: bool,
    watch: WatchState,
}

impl Default for ThemeRust {
    fn default() -> Self {
        let resolution = resolve_current();
        let mut theme = Self::from_resolution(&resolution);
        theme.watch = WatchState::fresh(omarchy_state_dir());
        theme
    }
}

impl ThemeRust {
    fn from_resolution(resolution: &Resolution) -> Self {
        let s = &resolution.palette.scheme;
        let status = &resolution.palette.status;
        let c = &resolution.palette.controls;
        let m = &resolution.palette.surfaces;
        let scale = resolution.scale;
        Self {
            color_background: s.background.clone(),
            color_surface: s.surface.clone(),
            color_surface_hover: s.surface_hover.clone(),
            color_surface_selected: s.surface_selected.clone(),
            color_border: s.border.clone(),
            color_text: s.text.clone(),
            color_text_dim: s.text_dim.clone(),
            color_accent: s.accent.clone(),
            color_scrim: s.scrim.clone(),
            color_success: status.success.clone(),
            color_success_container: status.success_container.clone(),
            color_on_success: status.on_success.clone(),
            color_warning: status.warning.clone(),
            color_warning_container: status.warning_container.clone(),
            color_on_warning: status.on_warning.clone(),
            color_error: status.error.clone(),
            color_error_container: status.error_container.clone(),
            color_on_error: status.on_error.clone(),
            color_on_error_container: status.on_error_container.clone(),
            color_info: status.info.clone(),
            color_info_container: status.info_container.clone(),
            color_on_info: status.on_info.clone(),
            color_neutral: status.neutral.clone(),
            color_surface_alt: s.surface_alt.clone(),
            color_selection: s.selection.clone(),
            color_text_on_accent: s.text_on_accent.clone(),
            color_link: s.link.clone(),
            color_control_fill: c.fill.clone(),
            color_control_border: c.border.clone(),
            color_control_hover_fill: c.hover_fill.clone(),
            color_control_hover_border: c.hover_border.clone(),
            color_control_focus_border: c.focus_border.clone(),
            color_control_selected_fill: c.selected_fill.clone(),
            color_control_pressed_fill: c.pressed_fill.clone(),
            color_menu_background: m.menu.background.clone(),
            color_menu_text: m.menu.text.clone(),
            color_menu_border: m.menu.border.clone(),
            color_menu_selected_background: m.menu.selected_background.clone(),
            color_menu_selected_text: m.menu.selected_text.clone(),
            color_popup_background: m.popup.background.clone(),
            color_popup_text: m.popup.text.clone(),
            color_popup_border: m.popup.border.clone(),
            color_tooltip_background: m.tooltip.background.clone(),
            color_tooltip_text: m.tooltip.text.clone(),
            color_tooltip_border: m.tooltip.border.clone(),
            font_small: scale.font_small,
            font_default: scale.font_default,
            font_heading: scale.font_heading,
            font_title: scale.font_title,
            font_mono_family: QString::from(FONT_MONO_FAMILY),
            font_family: QString::from(FONT_FAMILY),
            space_xs: scale.space_xs,
            space_sm: scale.space_sm,
            space_md: scale.space_md,
            space_lg: scale.space_lg,
            radius_sm: RADIUS_SM,
            radius_md: RADIUS_MD,
            border_width: c.border_width,
            zoom_percent: chrome::ZOOM_DEFAULT,
            base_scale: scale,
            theme_source: QString::from(resolution.source.as_str()),
            is_dark: resolution.is_dark,
            watch: WatchState {
                dir: PathBuf::new(),
                colors: None,
                name: None,
                shell: None,
            },
        }
    }

    /// Copy a resolution onto the property storage (GUI thread).
    fn apply(&mut self, resolution: &Resolution) {
        let next = Self::from_resolution(resolution);
        self.color_background = next.color_background;
        self.color_surface = next.color_surface;
        self.color_surface_hover = next.color_surface_hover;
        self.color_surface_selected = next.color_surface_selected;
        self.color_border = next.color_border;
        self.color_text = next.color_text;
        self.color_text_dim = next.color_text_dim;
        self.color_accent = next.color_accent;
        self.color_scrim = next.color_scrim;
        self.color_success = next.color_success;
        self.color_success_container = next.color_success_container;
        self.color_on_success = next.color_on_success;
        self.color_warning = next.color_warning;
        self.color_warning_container = next.color_warning_container;
        self.color_on_warning = next.color_on_warning;
        self.color_error = next.color_error;
        self.color_error_container = next.color_error_container;
        self.color_on_error = next.color_on_error;
        self.color_on_error_container = next.color_on_error_container;
        self.color_info = next.color_info;
        self.color_info_container = next.color_info_container;
        self.color_on_info = next.color_on_info;
        self.color_neutral = next.color_neutral;
        self.color_surface_alt = next.color_surface_alt;
        self.color_selection = next.color_selection;
        self.color_text_on_accent = next.color_text_on_accent;
        self.color_link = next.color_link;
        self.color_control_fill = next.color_control_fill;
        self.color_control_border = next.color_control_border;
        self.color_control_hover_fill = next.color_control_hover_fill;
        self.color_control_hover_border = next.color_control_hover_border;
        self.color_control_focus_border = next.color_control_focus_border;
        self.color_control_selected_fill = next.color_control_selected_fill;
        self.color_control_pressed_fill = next.color_control_pressed_fill;
        self.color_menu_background = next.color_menu_background;
        self.color_menu_text = next.color_menu_text;
        self.color_menu_border = next.color_menu_border;
        self.color_menu_selected_background = next.color_menu_selected_background;
        self.color_menu_selected_text = next.color_menu_selected_text;
        self.color_popup_background = next.color_popup_background;
        self.color_popup_text = next.color_popup_text;
        self.color_popup_border = next.color_popup_border;
        self.color_tooltip_background = next.color_tooltip_background;
        self.color_tooltip_text = next.color_tooltip_text;
        self.color_tooltip_border = next.color_tooltip_border;
        self.base_scale = next.base_scale;
        self.sync_scale();
        self.theme_source = next.theme_source;
        self.is_dark = next.is_dark;
        self.border_width = next.border_width;
    }

    /// Derive the zoomed type + spacing tokens from the base scale. At 100%
    /// the tokens equal the base scale exactly (zoom_token is the identity).
    fn sync_scale(&mut self) {
        let z = self.zoom_percent;
        let s = self.base_scale;
        self.font_small = chrome::zoom_token(s.font_small, z);
        self.font_default = chrome::zoom_token(s.font_default, z);
        self.font_heading = chrome::zoom_token(s.font_heading, z);
        self.font_title = chrome::zoom_token(s.font_title, z);
        self.space_xs = chrome::zoom_token(s.space_xs, z);
        self.space_sm = chrome::zoom_token(s.space_sm, z);
        self.space_md = chrome::zoom_token(s.space_md, z);
        self.space_lg = chrome::zoom_token(s.space_lg, z);
    }
}

impl qobject::Theme {
    /// Mutate the Rust state in one borrow (T7's pattern; plain data is Unpin).
    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut ThemeRust)) {
        f(self.as_mut().rust_mut().get_mut());
    }

    /// Q7 zoom: clamp, store, re-derive the scaled tokens, notify once.
    pub fn set_zoom_percent(mut self: Pin<&mut Self>, percent: i32) {
        let next = chrome::clamp_zoom(percent);
        if self.as_ref().rust().zoom_percent == next {
            return;
        }
        self.as_mut().rust_set(|rust| {
            rust.zoom_percent = next;
            rust.sync_scale();
        });
        self.as_mut().palette_changed();
    }

    /// Watcher tick (2 s Timer in main.qml; selftest calls it directly too).
    pub fn poll(mut self: Pin<&mut Self>) {
        let mut changed = false;
        self.as_mut().rust_set(|rust| {
            if rust.watch.refresh() {
                changed = true;
                let resolution = resolve(Some(&rust.watch.dir.clone()), default_mode());
                rust.apply(&resolution);
            }
        });
        if changed {
            self.as_mut().palette_changed();
        }
    }

    pub fn debug_apply_default(mut self: Pin<&mut Self>) {
        let resolution = resolve(None, default_mode());
        self.as_mut().rust_set(|rust| rust.apply(&resolution));
        self.as_mut().palette_changed();
    }

    pub fn debug_light_fixture(mut self: Pin<&mut Self>) {
        self.as_mut().rust_set(|rust| {
            fs::write(
                rust.watch.dir.join("colors.toml"),
                omarchy::SELFTEST_FIXTURE_LIGHT,
            )
            .expect("selftest light fixture colors.toml");
            // theme.name lives in the PARENT (omarchy/current/), upstream
            // layout — the reader resolves it from the theme dir's parent.
            fs::write(
                rust.watch
                    .dir
                    .parent()
                    .unwrap_or(&rust.watch.dir)
                    .join("theme.name"),
                "latte",
            )
            .expect("selftest light fixture theme.name");
        });
    }

    pub fn debug_apply_current(mut self: Pin<&mut Self>) {
        let dir = self.as_ref().rust().watch.dir.clone();
        let resolution = resolve(Some(&dir), default_mode());
        self.as_mut().rust_set(|rust| rust.apply(&resolution));
        self.as_mut().palette_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(c: &QColor) -> String {
        format!(
            "#{:02x}{:02x}{:02x}",
            (c.red_f().abs() * 255.0).round() as u8,
            (c.green_f().abs() * 255.0).round() as u8,
            (c.blue_f().abs() * 255.0).round() as u8
        )
    }

    /// Pins the mobile DESIGN.md scale this port commits to.
    #[test]
    fn design_scale_is_pinned() {
        assert_eq!((SPACE_XS, SPACE_SM, SPACE_MD, SPACE_LG), (2, 6, 12, 18));
        assert_eq!((RADIUS_SM, RADIUS_MD), (0, 0), "flat shape: square corners");
        assert_eq!(BORDER_WIDTH, 1, "flat shape: 1px borders");
        assert_eq!(
            FONT_FAMILY, "monospace",
            "UI font follows the fontconfig alias"
        );
        assert_eq!((FONT_SMALL, FONT_DEFAULT, FONT_HEADING), (12, 14, 20));
    }

    /// The DEFAULT preset = the mobile Slate port, both modes; values from
    /// mobile presets/DefaultScheme.kt verbatim.
    #[test]
    fn default_is_the_mobile_slate_port() {
        let pair = default_preset();
        let dark = &pair.dark.scheme;
        assert_eq!(hex(&dark.background), "#0f1416", "SlateDarkBg0");
        assert_eq!(hex(&dark.surface), "#1b2022", "surfaceContainer");
        assert_eq!(hex(&dark.surface_hover), "#252b2d", "surfaceContainerHigh");
        assert_eq!(
            hex(&dark.surface_selected),
            "#303638",
            "surfaceContainerHighest"
        );
        assert_eq!(hex(&dark.border), "#252b2d", "outlineVariant");
        assert_eq!(hex(&dark.text), "#dee3e5", "onBackground fg1");
        assert_eq!(hex(&dark.text_dim), "#bec8ca", "onSurfaceVariant fg3");
        assert_eq!(hex(&dark.accent), "#80d5d2", "SlateBrightTeal");

        let light = &pair.light.scheme;
        assert_eq!(hex(&light.background), "#f5fafc", "SlateLightBg0");
        assert_eq!(hex(&light.surface), "#e9eef0");
        assert_eq!(hex(&light.surface_hover), "#e3e8ea");
        assert_eq!(hex(&light.surface_selected), "#dee3e5");
        assert_eq!(hex(&light.border), "#e3e8ea");
        assert_eq!(hex(&light.text), "#171c1e", "SlateLightFg1");
        assert_eq!(hex(&light.text_dim), "#3f484a", "SlateLightFg3");
        assert_eq!(hex(&light.accent), "#006a68", "SlateFadedTeal");
    }

    /// The status sets are the mobile HermesStatusColors port, per mode.
    #[test]
    fn default_status_sets_are_the_mobile_port() {
        let pair = default_preset();
        assert_eq!(
            hex(&pair.dark.status.success),
            "#81d692",
            "SlateBrightGreen"
        );
        assert_eq!(
            hex(&pair.dark.status.warning),
            "#ecc248",
            "SlateBrightYellow"
        );
        assert_eq!(hex(&pair.dark.status.error), "#ffb4ab", "SlateBrightRed");
        assert_eq!(hex(&pair.dark.status.error_container), "#252b2d", "bg3");
        assert_eq!(hex(&pair.dark.status.on_error), "#0f1416", "bg0");
        assert_eq!(hex(&pair.dark.status.on_error_container), "#ffb4ab");
        assert_eq!(hex(&pair.dark.status.info), "#8eceff", "SlateBrightInfo");
        assert_eq!(
            hex(&pair.light.status.success),
            "#126d2b",
            "SlateFadedGreen"
        );
        assert_eq!(
            hex(&pair.light.status.warning),
            "#725c00",
            "SlateFadedYellow"
        );
        assert_eq!(hex(&pair.light.status.error), "#ba1a1a", "SlateFadedRed");
        assert_eq!(hex(&pair.light.status.info), "#006393", "SlateFadedInfo");
        assert_eq!(hex(&pair.light.status.neutral), "#9e9e9e", "StatusGrey");
    }

    /// The scrim carries the veil alpha (T6 behavior carried into the token).
    /// QColor quantizes channels to 16 bits — allow that precision.
    #[test]
    fn scrim_carries_the_veil_alpha() {
        let pair = default_preset();
        assert!((pair.dark.scheme.scrim.alpha_f() - SCRIM_ALPHA).abs() < 1e-3);
        assert_eq!(
            hex(&pair.dark.scheme.scrim),
            hex(&pair.dark.scheme.background),
            "scrim color = the scheme scrim slot (bg0 for slate)"
        );
    }

    /// `resolve(None)` forces the DEFAULT preset (fallback path), for the
    /// requested mode, marked with the generic source.
    #[test]
    fn resolve_none_is_the_default_preset() {
        let resolution = resolve(None, Mode::Dark);
        assert_eq!(resolution.source, "default");
        assert!(resolution.is_dark);
        assert_eq!(hex(&resolution.palette.scheme.background), "#0f1416");
        let light = resolve(None, Mode::Light);
        assert!(!light.is_dark);
        assert_eq!(hex(&light.palette.scheme.background), "#f5fafc");
        assert_ne!(
            light.palette.status.error,
            resolve(None, Mode::Dark).palette.status.error,
            "modes keep their own status sets"
        );
    }

    /// The watcher reports a created/removed state file, but not an
    /// unchanged second stat (poll discipline).
    #[test]
    fn watch_detects_state_appearance() {
        let dir = std::env::temp_dir().join(format!("rusty-hermes-watch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("watch fixture dir");
        let mut watch = WatchState {
            dir: dir.clone(),
            colors: None,
            name: None,
            shell: None,
        };

        assert!(!watch.refresh(), "first refresh settles the cache");
        fs::write(dir.join("colors.toml"), omarchy::SELFTEST_FIXTURE).expect("fixture");
        assert!(watch.refresh(), "a created colors.toml is a change");
        assert!(!watch.refresh(), "unchanged files are not re-reported");
        fs::remove_file(dir.join("colors.toml")).expect("fixture gone");
        assert!(watch.refresh(), "a removed colors.toml is a change");
    }

    /// The THEME state dir resolves from XDG_STATE_HOME (the selftest seam);
    /// this only checks the layout of the returned path, never the env
    /// value of THIS machine (parallel tests must not touch it).
    #[test]
    fn state_dir_layout_is_omarchy_current_theme() {
        let dir = omarchy_state_dir();
        assert_eq!(
            dir.file_name().and_then(|f| f.to_str()),
            Some("theme"),
            "current theme dir …/omarchy/current/theme"
        );
        assert_eq!(
            dir.parent()
                .and_then(|p| p.file_name())
                .and_then(|f| f.to_str()),
            Some("current")
        );
    }

    /// from_resolution applies everything the singleton exposes.
    #[test]
    fn from_resolution_populates_the_singleton_fields() {
        let resolution = resolve(None, Mode::Light);
        let theme = ThemeRust::from_resolution(&resolution);
        assert_eq!(hex(&theme.color_background), "#f5fafc");
        assert_eq!(hex(&theme.color_error), "#ba1a1a");
        assert!(!theme.is_dark);
        assert_eq!(theme.theme_source.to_string(), "default");
        assert_eq!(theme.space_md, SPACE_MD);
        assert_eq!(theme.font_default, FONT_DEFAULT);
        assert_eq!(theme.font_mono_family.to_string(), FONT_MONO_FAMILY);
    }
}
