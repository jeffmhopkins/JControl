//! The colour tokens of direction C, "Friendly", for light and dark.
//!
//! Values come from the approved mockup (docs/design/gui-decisions.md, decision 1). Every widget
//! reads its colours from a [`Palette`], never from a literal.

use eframe::egui::{Color32, Theme};

/// The colour tokens of one theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Palette {
    /// Window background.
    pub bg: Color32,
    /// Card background.
    pub card: Color32,
    /// Text field background.
    pub field: Color32,
    /// Plain button and chip background.
    pub chip: Color32,
    /// Hairlines between rows.
    pub edge: Color32,
    /// Stronger edges: toggle track when off.
    pub edge2: Color32,
    /// Primary text.
    pub text: Color32,
    /// Secondary text.
    pub text2: Color32,
    /// Faint text and the offline dot.
    pub text3: Color32,
    /// The accent: primary buttons, the selected rail item, toggles when on.
    pub accent: Color32,
    /// Text on the accent.
    pub on_accent: Color32,
    /// A light wash of the accent: the selected rail item, waiting notes.
    pub tint: Color32,
    /// Connected.
    pub ok: Color32,
    /// Destructive actions.
    pub bad: Color32,
    /// The amber ground of the "Sharing is paused" card.
    pub warn: Color32,
    /// Text on [`Palette::warn`].
    pub warn_ink: Color32,
}

/// The light palette.
pub(crate) const LIGHT: Palette = Palette {
    bg: Color32::from_rgb(0xff, 0xff, 0xff),
    card: Color32::from_rgb(0xf5, 0xf6, 0xf9),
    field: Color32::from_rgb(0xf5, 0xf6, 0xf9),
    chip: Color32::from_rgb(0xec, 0xee, 0xf3),
    edge: Color32::from_rgb(0xe6, 0xe8, 0xee),
    edge2: Color32::from_rgb(0xcf, 0xd3, 0xdc),
    text: Color32::from_rgb(0x0e, 0x11, 0x16),
    text2: Color32::from_rgb(0x5a, 0x61, 0x70),
    text3: Color32::from_rgb(0xa3, 0xa9, 0xb5),
    accent: Color32::from_rgb(0x0a, 0x5c, 0xff),
    on_accent: Color32::from_rgb(0xff, 0xff, 0xff),
    tint: Color32::from_rgb(0xea, 0xf1, 0xff),
    ok: Color32::from_rgb(0x00, 0xa0, 0x5a),
    bad: Color32::from_rgb(0xe6, 0x26, 0x1f),
    warn: Color32::from_rgb(0xff, 0xf4, 0xdc),
    warn_ink: Color32::from_rgb(0x7a, 0x4f, 0x00),
};

/// The dark palette.
pub(crate) const DARK: Palette = Palette {
    bg: Color32::from_rgb(0x0e, 0x11, 0x16),
    card: Color32::from_rgb(0x17, 0x1b, 0x22),
    field: Color32::from_rgb(0x17, 0x1b, 0x22),
    chip: Color32::from_rgb(0x22, 0x28, 0x33),
    edge: Color32::from_rgb(0x23, 0x28, 0x33),
    edge2: Color32::from_rgb(0x3a, 0x41, 0x50),
    text: Color32::from_rgb(0xf3, 0xf5, 0xf8),
    text2: Color32::from_rgb(0xa5, 0xad, 0xbb),
    text3: Color32::from_rgb(0x5d, 0x65, 0x75),
    accent: Color32::from_rgb(0x4d, 0x8b, 0xff),
    on_accent: Color32::from_rgb(0xff, 0xff, 0xff),
    tint: Color32::from_rgb(0x15, 0x23, 0x40),
    ok: Color32::from_rgb(0x2e, 0xd1, 0x7f),
    bad: Color32::from_rgb(0xff, 0x5a, 0x52),
    warn: Color32::from_rgb(0x33, 0x29, 0x14),
    warn_ink: Color32::from_rgb(0xf5, 0xc9, 0x6a),
};

impl Palette {
    /// The palette for a resolved theme.
    pub(crate) fn of(theme: Theme) -> &'static Palette {
        match theme {
            Theme::Light => &LIGHT,
            Theme::Dark => &DARK,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_theme_has_its_own_palette() {
        assert_eq!(Palette::of(Theme::Light), &LIGHT);
        assert_eq!(Palette::of(Theme::Dark), &DARK);
        assert_ne!(LIGHT.bg, DARK.bg);
    }

    #[test]
    fn text_contrasts_with_the_background() {
        for p in [LIGHT, DARK] {
            let lum = |c: Color32| u32::from(c.r()) + u32::from(c.g()) + u32::from(c.b());
            assert!(lum(p.text).abs_diff(lum(p.bg)) > 600);
            assert!(lum(p.warn_ink).abs_diff(lum(p.warn)) > 300);
        }
    }
}
