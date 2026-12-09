//! Direction C, "Friendly": the look every page shares.
//!
//! Figtree type, rounded cards, pill buttons and per-PC colours, the same on Windows and
//! Ubuntu; light or dark follows the OS unless the Appearance setting overrides it
//! (docs/design/gui-decisions.md, decisions 1, 2 and 4).

pub(crate) mod colour;
pub(crate) mod fonts;
pub(crate) mod icons;
pub(crate) mod palette;
pub(crate) mod widgets;

use eframe::egui::{self, Context, CornerRadius, Margin, Stroke, Theme, ThemePreference, Visuals};

pub(crate) use icons::Icon;
pub(crate) use palette::Palette;

/// The Appearance setting on This PC: follow the OS, or force light or dark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Appearance {
    /// Follow the OS light or dark setting. The default.
    #[default]
    System,
    /// Always light.
    Light,
    /// Always dark.
    Dark,
}

impl Appearance {
    /// Every choice, in the order the picker shows them.
    pub(crate) const ALL: [Appearance; 3] =
        [Appearance::System, Appearance::Light, Appearance::Dark];

    /// The picker's label.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }

    /// The egui preference that carries it out.
    pub(crate) fn preference(self) -> ThemePreference {
        match self {
            Appearance::System => ThemePreference::System,
            Appearance::Light => ThemePreference::Light,
            Appearance::Dark => ThemePreference::Dark,
        }
    }
}

/// Installs the fonts and both themes' styles. Called once, when the window is created.
pub(crate) fn install(ctx: &Context) {
    ctx.set_fonts(fonts::definitions());
    // When the OS doesn't say, System means light, as in the mockup.
    ctx.options_mut(|o| o.fallback_theme = Theme::Light);
    for theme in [Theme::Light, Theme::Dark] {
        let pal = Palette::of(theme);
        ctx.style_mut_of(theme, |style| {
            style.visuals = visuals(theme, pal);
            style.spacing.item_spacing = egui::vec2(8.0, 6.0);
            style.spacing.button_padding = egui::vec2(16.0, 8.0);
            style.spacing.window_margin = Margin::same(0);
        });
    }
}

/// Applies the Appearance setting. egui then follows the OS by itself while it is System.
pub(crate) fn apply(ctx: &Context, appearance: Appearance) {
    ctx.set_theme(appearance.preference());
}

fn visuals(theme: Theme, pal: &Palette) -> Visuals {
    let mut v = match theme {
        Theme::Light => Visuals::light(),
        Theme::Dark => Visuals::dark(),
    };
    v.panel_fill = pal.bg;
    v.window_fill = pal.bg;
    v.extreme_bg_color = pal.field;
    v.faint_bg_color = pal.card;
    v.override_text_color = Some(pal.text);
    v.hyperlink_color = pal.accent;
    v.selection.bg_fill = pal.tint;
    v.selection.stroke = Stroke::new(1.0, pal.accent);
    v.window_corner_radius = CornerRadius::same(16);
    v.menu_corner_radius = CornerRadius::same(16);
    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(255);
        w.bg_fill = pal.chip;
        w.weak_bg_fill = pal.chip;
        w.bg_stroke = Stroke::NONE;
        w.fg_stroke = Stroke::new(1.0, pal.text);
    }
    v.widgets.noninteractive.bg_fill = pal.card;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal.edge);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, pal.text2);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_and_labels() {
        assert_eq!(Appearance::System.preference(), ThemePreference::System);
        assert_eq!(Appearance::Dark.preference(), ThemePreference::Dark);
        let labels: Vec<_> = Appearance::ALL.iter().map(|a| a.label()).collect();
        assert_eq!(labels, ["System", "Light", "Dark"]);
    }

    #[test]
    fn install_sets_both_themes() {
        let ctx = Context::default();
        install(&ctx);
        apply(&ctx, Appearance::Dark);
        assert_eq!(ctx.theme(), Theme::Dark);
        apply(&ctx, Appearance::Light);
        assert_eq!(ctx.theme(), Theme::Light);
        assert_eq!(
            ctx.style_of(Theme::Light).visuals.panel_fill,
            palette::LIGHT.bg
        );
        assert_eq!(
            ctx.style_of(Theme::Dark).visuals.panel_fill,
            palette::DARK.bg
        );
    }
}
