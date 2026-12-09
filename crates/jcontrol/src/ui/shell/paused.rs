//! The "Sharing is paused" card at the top of every page while sharing is paused, with
//! Resume, as in the mockup the maintainer picked for #115 (docs/design/gui-decisions.md,
//! decision 12). Resume does what the tray's Resume does.

use eframe::egui::{
    Align, CornerRadius, Frame, Label, Layout, Margin, Rect, RichText, Sense, Ui, vec2,
};

use crate::ui::theme::Palette;
use crate::ui::theme::fonts::{Weight, figtree};
use crate::ui::theme::widgets::{Pill, pill_button};

/// The card's title.
pub(crate) const TITLE: &str = "Sharing is paused";
/// The line under the title.
pub(crate) const BODY: &str =
    "Your mouse, keyboard and clipboard stay on this PC, and your other PCs can't cross onto it.";
/// The button's label.
pub(crate) const RESUME: &str = "Resume";

/// The width kept for the Resume button, so the text wraps beside it.
const BUTTON_ROOM: f32 = 110.0;

/// Draws the card, with the gap below it. Returns `true` when Resume was pressed.
pub(crate) fn show(ui: &mut Ui, pal: &Palette) -> bool {
    let mut resume = false;
    Frame::new()
        .fill(pal.warn)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                pause_glyph(ui, pal);
                let text_width = (ui.available_width() - BUTTON_ROOM).max(80.0);
                ui.allocate_ui_with_layout(
                    vec2(text_width, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.add(Label::new(
                            RichText::new(TITLE)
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
                    },
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    resume = pill_button(ui, pal, RESUME, Pill::Primary).clicked();
                });
            });
        });
    ui.add_space(12.0);
    resume
}

/// Two rounded bars, the pause sign, in the card's ink.
fn pause_glyph(ui: &mut Ui, pal: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
    for x in [4.0, 11.0] {
        let bar = Rect::from_min_size(rect.min + vec2(x, 3.0), vec2(3.5, 12.0));
        ui.painter()
            .rect_filled(bar, CornerRadius::same(1), pal.warn_ink);
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::Context;

    use super::*;
    use crate::ui::theme::{self, palette::DARK, palette::LIGHT};

    #[test]
    fn draws_in_both_themes_without_resuming_by_itself() {
        let ctx = Context::default();
        theme::install(&ctx);
        for pal in [&LIGHT, &DARK] {
            let mut resumed = true;
            let mut out = ctx.run_ui(Default::default(), |ui| {
                resumed = show(ui, pal);
            });
            out.textures_delta.clear();
            assert!(!resumed);
            assert!(!out.shapes.is_empty());
        }
    }
}
