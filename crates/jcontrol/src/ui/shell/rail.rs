//! The icon rail: one item per page, icon over label, the current one in the accent on its
//! tint.

use eframe::egui::{CornerRadius, CursorIcon, Sense, Ui, pos2, vec2};

use crate::ui::theme::fonts::{Weight, figtree};
use crate::ui::theme::{Palette, icons};

use super::state::Page;

/// The rail's width, margins included.
pub(crate) const WIDTH: f32 = 92.0;
const ITEM_HEIGHT: f32 = 64.0;

/// Draws the rail, in its paired order once `paired`; returns the page the user picked, if any.
pub(crate) fn show(ui: &mut Ui, pal: &Palette, current: Page, paired: bool) -> Option<Page> {
    let mut picked = None;
    ui.add_space(10.0);
    ui.spacing_mut().item_spacing.y = 6.0;
    for page in Page::rail_for(paired, cfg!(target_os = "macos")) {
        let selected = page == current;
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), ITEM_HEIGHT), Sense::click());
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        if response.clicked() {
            picked = Some(page);
        }
        if ui.is_rect_visible(rect) {
            let ink = if selected { pal.accent } else { pal.text2 };
            if selected {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(14), pal.tint);
            } else if response.hovered() {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(14), pal.chip);
            }
            let icon_rect = icons::centred(
                eframe::egui::Rect::from_center_size(
                    pos2(rect.center().x, rect.top() + 10.0 + 11.0),
                    vec2(22.0, 22.0),
                ),
                22.0,
            );
            icons::paint(ui.painter(), icon_rect, page.icon(), ink);
            // M10-13: a red dot while a permission sharing needs is missing.
            if page == Page::Permissions && crate::ui::pages::permissions::needs_attention(ui.ctx())
            {
                let dot = pos2(icon_rect.right() + 1.0, icon_rect.top() + 2.0);
                ui.painter().circle_filled(dot, 5.5, pal.bg);
                ui.painter().circle_filled(dot, 4.0, pal.bad);
            }
            let galley = ui.painter().layout_no_wrap(
                page.label().to_owned(),
                figtree(12.0, Weight::SemiBold),
                ink,
            );
            let pos = pos2(
                rect.center().x - galley.size().x / 2.0,
                icon_rect.bottom() + 5.0,
            );
            ui.painter().galley(pos, galley, ink);
        }
    }
    picked
}
