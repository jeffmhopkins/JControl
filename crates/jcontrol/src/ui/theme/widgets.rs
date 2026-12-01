//! The widgets of direction C: page headers, rounded cards, rows, pill buttons, switches,
//! PC avatars and fingerprints. Pages build from these so every page has the same look.

use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, Frame, Label, Layout, Margin, Rect, Response,
    RichText, Sense, Stroke, StrokeKind, Ui, vec2,
};

use super::Palette;
use super::colour::{fingerprint_squares, format_fingerprint};
use super::fonts::{Weight, figtree, mono};
use super::icons::{self, Icon};

/// The page title and the line under it.
pub(crate) fn page_header(ui: &mut Ui, pal: &Palette, title: &str, sub: &str) {
    ui.add(Label::new(
        RichText::new(title)
            .font(figtree(24.0, Weight::ExtraBold))
            .color(pal.text),
    ));
    ui.add_space(4.0);
    ui.add(Label::new(
        RichText::new(sub)
            .font(figtree(13.5, Weight::Regular))
            .color(pal.text2),
    ));
    ui.add_space(16.0);
}

/// A section heading inside a page, such as "Nearby PCs".
#[expect(
    dead_code,
    reason = "for the page rows (M1-9 Nearby PCs, M9-5 MCP sections)"
)]
pub(crate) fn section_header(ui: &mut Ui, pal: &Palette, title: &str, sub: &str) {
    ui.add_space(8.0);
    ui.add(Label::new(
        RichText::new(title)
            .font(figtree(15.0, Weight::ExtraBold))
            .color(pal.text),
    ));
    ui.add_space(4.0);
    ui.add(Label::new(
        RichText::new(sub)
            .font(figtree(13.5, Weight::Regular))
            .color(pal.text2),
    ));
    ui.add_space(16.0);
}

/// A rounded card holding rows, with the gap below it.
pub(crate) fn card<R>(ui: &mut Ui, pal: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    let inner = Frame::new()
        .fill(pal.card)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        });
    ui.add_space(12.0);
    inner.inner
}

/// The hairline between two rows of a card.
#[expect(dead_code, reason = "for the page rows' multi-row cards (M1-9, M4-3)")]
pub(crate) fn row_separator(ui: &mut Ui, pal: &Palette) {
    ui.add_space(12.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, pal.edge);
    ui.add_space(12.0);
}

/// A row: a key with its explanation on the left, and `right` (a control) on the right.
pub(crate) fn row(ui: &mut Ui, pal: &Palette, key: &str, value: &str, right: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            key_value(ui, pal, key, value);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), right);
    });
}

/// A key in medium weight over its value in secondary text.
pub(crate) fn key_value(ui: &mut Ui, pal: &Palette, key: &str, value: &str) {
    ui.add(Label::new(
        RichText::new(key)
            .font(figtree(14.0, Weight::Medium))
            .color(pal.text),
    ));
    ui.add_space(2.0);
    ui.add(Label::new(
        RichText::new(value)
            .font(figtree(12.5, Weight::Regular))
            .color(pal.text2),
    ));
}

/// Secondary text for an empty list.
pub(crate) fn empty_note(ui: &mut Ui, pal: &Palette, text: &str) {
    ui.add_space(6.0);
    ui.add(Label::new(
        RichText::new(text)
            .font(figtree(13.5, Weight::Regular))
            .color(pal.text2),
    ));
    ui.add_space(6.0);
}

/// How a pill button reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pill {
    /// Chip background, primary text.
    Plain,
    /// The accent: the action a card is for.
    Primary,
    /// Chip background, red text: Remove.
    #[expect(dead_code, reason = "for M1-9's Remove on Paired PCs")]
    Danger,
    /// Red background: the confirm of a removal.
    #[expect(dead_code, reason = "for M1-9's Remove confirm on Paired PCs")]
    DangerPrimary,
}

/// A pill button: fully rounded, semibold, no border.
pub(crate) fn pill_button(ui: &mut Ui, pal: &Palette, text: &str, kind: Pill) -> Response {
    let (fill, ink) = match kind {
        Pill::Plain => (pal.chip, pal.text),
        Pill::Primary => (pal.accent, pal.on_accent),
        Pill::Danger => (pal.chip, pal.bad),
        Pill::DangerPrimary => (pal.bad, Color32::WHITE),
    };
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), figtree(13.5, Weight::SemiBold), ink);
    let size = galley.size() + vec2(32.0, 16.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if response.hovered() {
            lighten(fill, 0.06)
        } else {
            fill
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(radius(rect.height() / 2.0)), fill);
        let pos = rect.center() - galley.size() / 2.0;
        ui.painter().galley(pos, galley, ink);
        focus_ring(ui, pal, rect, &response);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// A switch, 46 by 26, accent when on. Flips `on` when clicked.
#[expect(
    dead_code,
    reason = "for M1-9's Discoverable switch and M9-5's switches"
)]
pub(crate) fn switch(ui: &mut Ui, pal: &Palette, on: &mut bool) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(46.0, 26.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let track = if *on { pal.accent } else { pal.edge2 };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(13), track);
        let x = egui::lerp((rect.left() + 13.0)..=(rect.right() - 13.0), t);
        ui.painter()
            .circle_filled(egui::pos2(x, rect.center().y), 10.0, Color32::WHITE);
        focus_ring(ui, pal, rect, &response);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// A PC's avatar: a rounded square in its colour with the monitor icon in white.
pub(crate) fn pc_avatar(ui: &mut Ui, colour: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(12), colour);
        icons::paint(
            ui.painter(),
            icons::centred(rect, 18.0),
            Icon::Pc,
            Color32::WHITE,
        );
    }
    response
}

/// A status dot: green when connected, faint otherwise.
pub(crate) fn status_dot(ui: &mut Ui, pal: &Palette, connected: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
    let colour = if connected { pal.ok } else { pal.text3 };
    ui.painter().circle_filled(rect.center(), 4.0, colour);
}

/// A fingerprint: 8 hex characters in two groups in Geist Mono, then its four colour squares.
#[expect(
    dead_code,
    reason = "for M1-9's This PC, Paired PCs and the approve prompt"
)]
pub(crate) fn fingerprint(ui: &mut Ui, pal: &Palette, bytes: [u8; 4], size: f32) {
    ui.horizontal(|ui| {
        ui.add(Label::new(
            RichText::new(format_fingerprint(bytes))
                .font(mono(size))
                .color(pal.text)
                .extra_letter_spacing(size * 0.06),
        ));
        ui.add_space(8.0);
        colour_squares(ui, bytes);
    });
}

/// The four colour squares of a fingerprint, 12 by 12 with 3 between.
pub(crate) fn colour_squares(ui: &mut Ui, bytes: [u8; 4]) {
    ui.spacing_mut().item_spacing.x = 3.0;
    for colour in fingerprint_squares(bytes) {
        let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(3), colour);
    }
}

/// An outlined focus ring for keyboard focus, in the accent.
fn focus_ring(ui: &Ui, pal: &Palette, rect: Rect, response: &Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            CornerRadius::same(radius(rect.height() / 2.0 + 2.0)),
            Stroke::new(2.0, pal.accent),
            StrokeKind::Outside,
        );
    }
}

fn lighten(c: Color32, amount: f32) -> Color32 {
    let up = |v: u8| (f32::from(v) + (255.0 - f32::from(v)) * amount).round() as u8;
    Color32::from_rgb(up(c.r()), up(c.g()), up(c.b()))
}

fn radius(r: f32) -> u8 {
    r.round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lighten_moves_toward_white() {
        let c = Color32::from_rgb(100, 0, 255);
        let l = lighten(c, 0.5);
        assert!(l.r() > c.r() && l.g() > c.g());
        assert_eq!(l.b(), 255);
        assert_eq!(lighten(c, 0.0), c);
    }
}
