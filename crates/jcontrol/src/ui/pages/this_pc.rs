//! This PC: how other PCs see this one (its name and fingerprint) and the Appearance setting,
//! as in the approved mockup's "Pair: discover and connect" screen (design/gui-decisions.md).
//! M7-1 adds the Start at sign-in switch. The Discoverable switch and the discoverable PCs
//! nearby are under Paired PCs, as the maintainer asked for 0.1.2.

use eframe::egui::{Align, CornerRadius, Frame, Id, Layout, Margin, Stroke, TextEdit, Ui};

use crate::autostart::{self, AutostartError};

use crate::ui::pages::onboarding;
use crate::ui::shell::state::ShellState;
use crate::ui::theme::fonts::{Weight, figtree};
use crate::ui::theme::widgets::{
    Pill, card, fingerprint, key_value, page_header, pill_button, row, row_separator, switch,
};
use crate::ui::theme::{Appearance, Palette};

/// The longest name the field takes, in characters; the core also refuses one longer than an
/// advertisement carries.
const NAME_CHARS: usize = 64;

/// Draws the page. Always draws it: returns `true` for `ui::pages::show`.
pub(crate) fn show(ui: &mut Ui, pal: &Palette, state: &mut ShellState) -> bool {
    page_header(ui, pal, "This PC", "How other PCs see this one.");
    if state.portal_banner() {
        if onboarding::banner(ui, pal) {
            state.reopen_onboarding();
        }
        ui.add_space(12.0);
    }
    card(ui, pal, |ui| {
        name_row(ui, pal, state);
        row_separator(ui, pal);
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
        appearance_row(ui, pal, state);
        sign_in_row(ui, pal);
    });
    true
}

fn name_row(ui: &mut Ui, pal: &Palette, state: &mut ShellState) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| key_value(ui, pal, "Name", "Shown on your other PCs"));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // The mockup's field: the field colour, a hairline edge, fully rounded.
            let frame = Frame::new()
                .fill(pal.field)
                .stroke(Stroke::new(1.0, pal.edge2))
                .corner_radius(CornerRadius::same(255))
                .inner_margin(Margin::symmetric(12, 6));
            let edit = TextEdit::singleline(&mut state.name_edit)
                .font(figtree(14.0, Weight::Regular))
                .text_color(pal.text)
                .char_limit(NAME_CHARS)
                .frame(frame)
                .desired_width(176.0);
            // Saved when the field loses focus, which Enter also does.
            if ui.add(edit).lost_focus() {
                state.commit_name();
            }
        });
    });
}

fn appearance_row(ui: &mut Ui, pal: &Palette, state: &mut ShellState) {
    let current = state.appearance;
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
                if pill_button(ui, pal, a.label(), kind).clicked()
                    && let Some(command) = state.set_appearance(a)
                {
                    state.outbox.push(command);
                }
            }
        },
    );
}

/// The Start at sign-in switch, as the OS entry has it. The entry is the setting, so the row
/// reads it once into the window's memory and writes it when flipped, with the separator
/// above it. Draws nothing on an OS without an entry.
fn sign_in_row(ui: &mut Ui, pal: &Palette) {
    let id = Id::unique("jcontrol.this_pc.sign_in");
    let mut shown: SignIn = ui
        .ctx()
        .data_mut(|d| d.get_temp(id))
        .unwrap_or_else(|| SignIn::read(autostart::is_on()));
    if shown == SignIn::Unsupported {
        ui.ctx().data_mut(|d| d.insert_temp(id, shown));
        return;
    }
    row_separator(ui, pal);
    let mut on = matches!(shown, SignIn::Known(true) | SignIn::Failed(true, _));
    let sub = match &shown {
        SignIn::Failed(_, why) => format!("Couldn't change it: {why}"),
        _ => "Start JControl when you sign in to this PC".to_owned(),
    };
    let mut flipped = false;
    row(ui, pal, "Start at sign-in", &sub, |ui| {
        flipped = switch(ui, pal, &mut on).changed();
    });
    if flipped {
        shown = match autostart::set(on) {
            Ok(()) => SignIn::Known(on),
            // Show what the entry holds now, with why it didn't change.
            Err(e) => SignIn::Failed(autostart::is_on().unwrap_or(!on), e.to_string()),
        };
    }
    ui.ctx().data_mut(|d| d.insert_temp(id, shown));
}

/// What the Start at sign-in row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SignIn {
    /// The entry is on or off.
    Known(bool),
    /// The entry is on or off, and the last read or change failed for this reason.
    Failed(bool, String),
    /// This OS has no entry: the row isn't drawn.
    Unsupported,
}

impl SignIn {
    fn read(result: Result<bool, AutostartError>) -> Self {
        match result {
            Ok(on) => SignIn::Known(on),
            Err(AutostartError::Unsupported) => SignIn::Unsupported,
            Err(e) => SignIn::Failed(false, e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sign_in_row_hides_only_where_there_is_no_entry() {
        assert_eq!(SignIn::read(Ok(true)), SignIn::Known(true));
        assert_eq!(
            SignIn::read(Err(AutostartError::Unsupported)),
            SignIn::Unsupported
        );
        assert!(matches!(
            SignIn::read(Err(AutostartError::NoConfigDir)),
            SignIn::Failed(false, _)
        ));
    }
}
