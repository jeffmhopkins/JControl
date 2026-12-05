//! The pages until their rows fill them in: each page's header from the mockup, and what the
//! shell itself owns. This PC carries the Appearance setting; Paired PCs lists the paired
//! PCs' heads. The page rows (M1-9, M2-6, M4-3) replace these through `ui::pages::show`.

use eframe::egui::{Label, RichText, Ui};

use crate::ui::pages::onboarding;
use crate::ui::theme::fonts::{Weight, figtree};
use crate::ui::theme::widgets::{
    Pill, card, empty_note, fingerprint, page_header, pc_avatar, pill_button, row, row_separator,
    status_dot,
};
use crate::ui::theme::{Appearance, Palette};

use super::state::{Page, ShellState};

/// What a placeholder page asks the shell to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PageAction {
    /// Go to another page.
    Go(Page),
    /// The Appearance picker changed.
    Appearance(Appearance),
    /// "Set up now" on the portal banner: back to the first-start page.
    SetUpPortals,
}

/// Draws the placeholder for `state.page`.
pub(crate) fn show(ui: &mut Ui, pal: &Palette, state: &ShellState) -> Option<PageAction> {
    match state.page {
        Page::Paired => paired(ui, pal, state),
        Page::ThisPc => this_pc(ui, pal, state),
        Page::Layout => {
            page_header(
                ui,
                pal,
                "Screen layout",
                "Every monitor at its real resolution and orientation, read from each PC. \
                 Drag a PC's monitors into place; move your mouse over them to try the hand-off.",
            );
            None
        }
        Page::Transfers => {
            page_header(
                ui,
                pal,
                "File transfer",
                "Drops just land here, with no prompt or pop-up. The tray icon shows a ring \
                 while a transfer runs.",
            );
            None
        }
    }
}

fn paired(ui: &mut Ui, pal: &Palette, state: &ShellState) -> Option<PageAction> {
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
    for (pc, colour) in state.paired.iter().zip(state.paired_colours()) {
        card(ui, pal, |ui| {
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
                        let text = if pc.connected {
                            "Connected"
                        } else {
                            "Offline. Reconnects by itself"
                        };
                        ui.add(Label::new(
                            RichText::new(text)
                                .font(figtree(12.5, Weight::Regular))
                                .color(pal.text2),
                        ));
                    });
                });
            });
        });
    }
    ui.add_space(4.0);
    pill_button(ui, pal, "+ Pair another PC", Pill::Plain)
        .clicked()
        .then_some(PageAction::Go(Page::ThisPc))
}

fn this_pc(ui: &mut Ui, pal: &Palette, state: &ShellState) -> Option<PageAction> {
    page_header(ui, pal, "This PC", "How other PCs see this one.");
    let current = state.appearance;
    let mut picked = None;
    if state.portal_banner() {
        if onboarding::banner(ui, pal) {
            picked = Some(PageAction::SetUpPortals);
        }
        ui.add_space(12.0);
    }
    card(ui, pal, |ui| {
        if let Some(own) = state.own_fingerprint {
            row(
                ui,
                pal,
                "Fingerprint",
                "Other PCs show this when you pair",
                |ui| fingerprint(ui, pal, own, 14.0),
            );
            row_separator(ui, pal);
        }
        row(
            ui,
            pal,
            "Appearance",
            "System follows the OS light or dark setting",
            |ui| {
                // The row's right side lays out right to left: add the pills last first.
                ui.spacing_mut().item_spacing.x = 6.0;
                for a in Appearance::ALL.into_iter().rev() {
                    let kind = if a == current {
                        Pill::Primary
                    } else {
                        Pill::Plain
                    };
                    if pill_button(ui, pal, a.label(), kind).clicked() {
                        picked = Some(PageAction::Appearance(a));
                    }
                }
            },
        );
    });
    picked
}
