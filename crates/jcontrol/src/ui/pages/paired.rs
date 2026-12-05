//! Paired PCs: every pairing, already expanded, with its status, address and fingerprint,
//! "Arrange in layout" and "Remove" with its confirm (design/gui-decisions.md, decision 8,
//! and the mockup's "Paired PCs" screen).
//!
//! The mockup also lists each PC's OS and monitors. Neither crosses the wire yet: the
//! monitors arrive with the layout messages (M2), and the OS has no message, so both rows are
//! left out until a row sends them.

use eframe::egui::{Align, Grid, Label, Layout, RichText, Ui, vec2};

use crate::ui::shell::link::PcSummary;
use crate::ui::shell::state::{Page, ShellState};
use crate::ui::theme::Palette;
use crate::ui::theme::fonts::{Weight, figtree};
use crate::ui::theme::widgets::{
    Pill, card, empty_note, fingerprint, page_header, pc_avatar, pill_button, row_separator,
    status_dot,
};

/// What a card asks for.
enum CardAction {
    Arrange,
    Remove,
    CancelRemove,
    ConfirmRemove,
}

/// Draws the page. Always draws it: returns `true` for `ui::pages::show`.
pub(crate) fn show(ui: &mut Ui, pal: &Palette, state: &mut ShellState) -> bool {
    page_header(
        ui,
        pal,
        "Paired PCs",
        "These PCs stay paired until you remove them here or on the other PC.",
    );
    if state.paired.is_empty() {
        card(ui, pal, |ui| {
            empty_note(
                ui,
                pal,
                "No paired PCs. Make this PC discoverable on This PC.",
            );
        });
    }
    let mut acted = None;
    let colours = state.paired_colours();
    for (pc, colour) in state.paired.iter().zip(colours) {
        let removing = state.removing == Some(pc.id);
        if let Some(action) = card(ui, pal, |ui| pc_card(ui, pal, pc, colour, removing)) {
            acted = Some((pc.id, action));
        }
    }
    match acted {
        Some((_, CardAction::Arrange)) => state.page = Page::Layout,
        Some((id, CardAction::Remove)) => state.ask_remove(id),
        Some((_, CardAction::CancelRemove)) => state.cancel_remove(),
        Some((_, CardAction::ConfirmRemove)) => state.confirm_remove(),
        None => {}
    }
    ui.add_space(4.0);
    if pill_button(ui, pal, "+ Pair another PC", Pill::Plain).clicked() {
        state.page = Page::ThisPc;
    }
    true
}

fn pc_card(
    ui: &mut Ui,
    pal: &Palette,
    pc: &PcSummary,
    colour: eframe::egui::Color32,
    removing: bool,
) -> Option<CardAction> {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        pc_avatar(ui, colour);
        ui.vertical(|ui| {
            ui.add(Label::new(
                RichText::new(&pc.name)
                    .font(figtree(16.0, Weight::Medium))
                    .color(pal.text),
            ));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                status_dot(ui, pal, pc.connected);
                small(ui, pal, status(pc));
            });
        });
    });
    row_separator(ui, pal);
    if removing {
        return confirm(ui, pal, &pc.name);
    }
    Grid::new(("paired-details", pc.id.0))
        .num_columns(2)
        .spacing([20.0, 10.0])
        .min_col_width(ui.available_width() / 2.0 - 20.0)
        .show(ui, |ui| {
            detail(ui, pal, "Address", |ui| {
                value(ui, pal, pc.address.as_deref().unwrap_or("Not reached yet"));
            });
            detail(ui, pal, "Fingerprint", |ui| {
                fingerprint(ui, pal, pc.fingerprint, 14.0);
            });
            ui.end_row();
        });
    ui.add_space(12.0);
    let mut action = None;
    button_row(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if pill_button(ui, pal, "Remove", Pill::Danger).clicked() {
            action = Some(CardAction::Remove);
        }
        if pill_button(ui, pal, "Arrange in layout", Pill::Plain).clicked() {
            action = Some(CardAction::Arrange);
        }
    });
    action
}

/// The status line under a paired PC's name.
fn status(pc: &PcSummary) -> &'static str {
    if pc.connected {
        "Connected"
    } else {
        "Offline. Reconnects by itself"
    }
}

/// The Remove confirm, in place of the details.
fn confirm(ui: &mut Ui, pal: &Palette, name: &str) -> Option<CardAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.add(
            Label::new(
                RichText::new(format!(
                    "Remove {name}? This also ends the pairing on {name}. You'd need to pair \
                     again."
                ))
                .font(figtree(14.0, Weight::Medium))
                .color(pal.text),
            )
            .wrap(),
        );
    });
    ui.add_space(10.0);
    button_row(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if pill_button(ui, pal, "Remove", Pill::DangerPrimary).clicked() {
            action = Some(CardAction::ConfirmRemove);
        }
        if pill_button(ui, pal, "Cancel", Pill::Plain).clicked() {
            action = Some(CardAction::CancelRemove);
        }
    });
    action
}

/// One detail: its label in secondary text over its value.
fn detail(ui: &mut Ui, pal: &Palette, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.vertical(|ui| {
        small(ui, pal, label);
        ui.add_space(2.0);
        add(ui);
    });
}

fn value(ui: &mut Ui, pal: &Palette, text: &str) {
    ui.add(Label::new(
        RichText::new(text)
            .font(figtree(14.0, Weight::Medium))
            .color(pal.text),
    ));
}

fn small(ui: &mut Ui, pal: &Palette, text: &str) {
    ui.add(Label::new(
        RichText::new(text)
            .font(figtree(12.5, Weight::Regular))
            .color(pal.text2),
    ));
}

/// A row of buttons at the right, as tall as one button.
fn button_row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let size = vec2(ui.available_width(), ui.spacing().interact_size.y + 16.0);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), add);
}
