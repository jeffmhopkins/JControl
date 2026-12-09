//! The card at the top of every page while another mouse-sharing app runs on this PC, as in
//! the mockup the maintainer picked (docs/design/gui-decisions.md, decision 14). It has no button: it goes
//! once the app stops.

use eframe::egui::{CornerRadius, Frame, Label, Margin, RichText, Ui};

use crate::ui::theme::Palette;
use crate::ui::theme::fonts::{Weight, figtree};

/// The card's title, for the app `app`.
pub(crate) fn title(app: &str) -> String {
    format!("{app} is running")
}

/// The line under the title.
pub(crate) const BODY: &str = "It shares the mouse too, and the two fight over the pointer, \
which can vanish. Turn it off in PowerToys on every PC.";

/// Draws the card for the app `app`, with the gap below it.
pub(crate) fn show(ui: &mut Ui, pal: &Palette, app: &str) {
    Frame::new()
        .fill(pal.warn)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(Label::new(
                RichText::new(title(app))
                    .font(figtree(15.0, Weight::SemiBold))
                    .color(pal.warn_ink),
            ));
            ui.add_space(2.0);
            ui.add(
                Label::new(
                    RichText::new(BODY)
                        .font(figtree(13.0, Weight::Regular))
                        .color(pal.warn_ink),
                )
                .wrap(),
            );
        });
    ui.add_space(12.0);
}

#[cfg(test)]
mod tests {
    use eframe::egui::Context;

    use super::*;
    use crate::ui::theme::{self, palette::DARK, palette::LIGHT};

    #[test]
    fn draws_in_both_themes() {
        let ctx = Context::default();
        theme::install(&ctx);
        for pal in [&LIGHT, &DARK] {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                show(ui, pal, "Mouse Without Borders");
            });
            out.textures_delta.clear();
            assert!(!out.shapes.is_empty());
        }
    }

    #[test]
    fn the_title_names_the_app() {
        assert_eq!(
            title("Mouse Without Borders"),
            "Mouse Without Borders is running"
        );
    }
}
