//! Theme tokens — every color/font/spacing/radius the QML UI may use
//! (card T6; card T10's preset engine replaces/extends the palette later).
//!
//! Color literals live ONLY in this file (AGENTS.md, mobile issue #622
//! parity): QML sees tokens exclusively, consumed as the `Theme` QML
//! singleton. The tokens are a Rust `#[qml_singleton]` because cxx-qt-build
//! 0.10's generated qmldir has no QML-*file*-singleton support (traced in
//! docs/protocol-notes.md, card T6); a Rust singleton object goes through
//! Qt's standard `QML_SINGLETON` metatype registration instead.
//!
//! Numeric tokens follow mobile DESIGN.md's scale; the neutral dark palette
//! below is a T6 placeholder (not an Omarchy clone — neutral, modern,
//! Linux-first) that the preset engine of card T10 retunes.

use cxx_qt_lib::QColor;

// Spacing scale (mobile DESIGN.md Spacing.kt: xs/sm/md/lg).
pub const SPACE_XS: i32 = 2;
pub const SPACE_SM: i32 = 6;
pub const SPACE_MD: i32 = 12;
pub const SPACE_LG: i32 = 18;

// Corner radii (mobile DESIGN.md Shapes.kt small/medium).
pub const RADIUS_SM: i32 = 8;
pub const RADIUS_MD: i32 = 12;

// Type scale (mobile DESIGN.md Typography: metadata 12, default 14, titles 20).
pub const FONT_SMALL: i32 = 12;
pub const FONT_DEFAULT: i32 = 14;
pub const FONT_HEADING: i32 = 20;

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qcolor.h");
        /// A Qt Gui color value.
        type QColor = cxx_qt_lib::QColor;
    }

    extern "RustQt" {
        /// Theme tokens exposed to QML as the `Theme` singleton. All tokens
        /// are CONSTANT (never change at runtime): card T10's preset engine
        /// will make them dynamic properties instead when it lands.
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        // ── colors (the ONLY color literals in the repo live behind these) ──
        #[qproperty(QColor, color_background, cxx_name = "colorBackground", READ, CONSTANT)]
        #[qproperty(QColor, color_surface, cxx_name = "colorSurface", READ, CONSTANT)]
        #[qproperty(
            QColor,
            color_surface_hover,
            cxx_name = "colorSurfaceHover",
            READ,
            CONSTANT
        )]
        #[qproperty(
            QColor,
            color_surface_selected,
            cxx_name = "colorSurfaceSelected",
            READ,
            CONSTANT
        )]
        #[qproperty(QColor, color_border, cxx_name = "colorBorder", READ, CONSTANT)]
        #[qproperty(QColor, color_text, cxx_name = "colorText", READ, CONSTANT)]
        #[qproperty(QColor, color_text_dim, cxx_name = "colorTextDim", READ, CONSTANT)]
        #[qproperty(QColor, color_accent, cxx_name = "colorAccent", READ, CONSTANT)]
        #[qproperty(QColor, color_scrim, cxx_name = "colorScrim", READ, CONSTANT)]
        // ── type scale ──
        #[qproperty(i32, font_small, cxx_name = "fontSmall", READ, CONSTANT)]
        #[qproperty(i32, font_default, cxx_name = "fontDefault", READ, CONSTANT)]
        #[qproperty(i32, font_heading, cxx_name = "fontHeading", READ, CONSTANT)]
        // ── spacing scale ──
        #[qproperty(i32, space_xs, cxx_name = "spaceXs", READ, CONSTANT)]
        #[qproperty(i32, space_sm, cxx_name = "spaceSm", READ, CONSTANT)]
        #[qproperty(i32, space_md, cxx_name = "spaceMd", READ, CONSTANT)]
        #[qproperty(i32, space_lg, cxx_name = "spaceLg", READ, CONSTANT)]
        // ── radii ──
        #[qproperty(i32, radius_sm, cxx_name = "radiusSm", READ, CONSTANT)]
        #[qproperty(i32, radius_md, cxx_name = "radiusMd", READ, CONSTANT)]
        type Theme = super::ThemeRust;
    }
}

/// Rust state behind the `Theme` QML singleton — pure constant tokens.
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
    font_small: i32,
    font_default: i32,
    font_heading: i32,
    space_xs: i32,
    space_sm: i32,
    space_md: i32,
    space_lg: i32,
    radius_sm: i32,
    radius_md: i32,
}

impl Default for ThemeRust {
    fn default() -> Self {
        // Neutral dark palette: low-chrome surfaces, one restrained accent.
        // All literals live HERE; QML references names only.
        Self {
            color_background: QColor::from_rgb(0x1b, 0x1e, 0x24),
            color_surface: QColor::from_rgb(0x23, 0x28, 0x30),
            color_surface_hover: QColor::from_rgb(0x2b, 0x31, 0x3a),
            color_surface_selected: QColor::from_rgb(0x33, 0x3a, 0x45),
            color_border: QColor::from_rgb(0x3a, 0x41, 0x50),
            color_text: QColor::from_rgb(0xe8, 0xea, 0xed),
            color_text_dim: QColor::from_rgb(0x9a, 0xa4, 0xb2),
            color_accent: QColor::from_rgb(0x5a, 0xa2, 0xff),
            color_scrim: QColor::from_rgba_f(0.0, 0.0, 0.0, 0.45),
            font_small: FONT_SMALL,
            font_default: FONT_DEFAULT,
            font_heading: FONT_HEADING,
            space_xs: SPACE_XS,
            space_sm: SPACE_SM,
            space_md: SPACE_MD,
            space_lg: SPACE_LG,
            radius_sm: RADIUS_SM,
            radius_md: RADIUS_MD,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pins the mobile DESIGN.md scale this port commits to.
    #[test]
    fn design_scale_is_pinned() {
        assert_eq!((SPACE_XS, SPACE_SM, SPACE_MD, SPACE_LG), (2, 6, 12, 18));
        assert_eq!((RADIUS_SM, RADIUS_MD), (8, 12));
        assert_eq!((FONT_SMALL, FONT_DEFAULT, FONT_HEADING), (12, 14, 20));
    }

    /// The singleton's default is constructible without a running Qt app
    /// (QColor is a plain value type) and carries the pinned numeric tokens.
    #[test]
    fn defaults_carry_the_scale() {
        let t = ThemeRust::default();
        assert_eq!(t.space_xs, SPACE_XS);
        assert_eq!(t.space_sm, SPACE_SM);
        assert_eq!(t.space_md, SPACE_MD);
        assert_eq!(t.space_lg, SPACE_LG);
        assert_eq!(t.radius_sm, RADIUS_SM);
        assert_eq!(t.radius_md, RADIUS_MD);
        assert_eq!(t.font_small, FONT_SMALL);
        assert_eq!(t.font_default, FONT_DEFAULT);
        assert_eq!(t.font_heading, FONT_HEADING);
    }
}
