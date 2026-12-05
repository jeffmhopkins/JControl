//! This PC: how other PCs see this one (its name and fingerprint), the Appearance setting,
//! the Discoverable switch, and the discoverable PCs nearby with Connect, as in the approved
//! mockup's "Pair: discover and connect" screen (design/gui-decisions.md). M7-1 adds the
//! Start at sign-in switch.

use std::time::{Duration, Instant};

use eframe::egui::{
    Align, CornerRadius, Frame, Id, Label, Layout, Margin, RichText, Spinner, Stroke, TextEdit, Ui,
    vec2,
};

use crate::autostart::{self, AutostartError};

use crate::ui::pages::onboarding;
use crate::ui::shell::link::ShownFingerprint;
use crate::ui::shell::state::{AskStatus, Asking, ShellState};
use crate::ui::theme::fonts::{Weight, figtree};
use crate::ui::theme::widgets::{
    Pill, card, colour_squares, empty_note, fingerprint, key_value, page_header, pc_avatar,
    pill_button, row, row_separator, switch,
};
use crate::ui::theme::{Appearance, Palette, colour::format_fingerprint, fonts::mono};

/// The longest name the field takes, in characters; the core also refuses one longer than an
/// advertisement carries.
const NAME_CHARS: usize = 64;

/// Draws the page. Always draws it: returns `true` for `ui::pages::show`.
pub(crate) fn show(ui: &mut Ui, pal: &Palette, state: &mut ShellState) -> bool {
    let now = Instant::now();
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
        row_separator(ui, pal);
        if sign_in_row(ui, pal) {
            row_separator(ui, pal);
        }
        discoverable_row(ui, pal, state, now);
    });
    ui.add_space(8.0);
    ui.add(Label::new(
        RichText::new("Nearby PCs")
            .font(figtree(15.0, Weight::ExtraBold))
            .color(pal.text),
    ));
    ui.add_space(4.0);
    ui.add(Label::new(
        RichText::new("Discoverable PCs on this network.")
            .font(figtree(13.5, Weight::Regular))
            .color(pal.text2),
    ));
    ui.add_space(16.0);
    card(ui, pal, |ui| nearby(ui, pal, state, now));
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
/// reads it once into the window's memory and writes it when flipped. Returns `false`, and
/// draws nothing, on an OS without an entry.
fn sign_in_row(ui: &mut Ui, pal: &Palette) -> bool {
    let id = Id::unique("jcontrol.this_pc.sign_in");
    let mut shown: SignIn = ui
        .ctx()
        .data_mut(|d| d.get_temp(id))
        .unwrap_or_else(|| SignIn::read(autostart::is_on()));
    if shown == SignIn::Unsupported {
        ui.ctx().data_mut(|d| d.insert_temp(id, shown));
        return false;
    }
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
    true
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

fn discoverable_row(ui: &mut Ui, pal: &Palette, state: &mut ShellState, now: Instant) {
    let left = state.discoverable_left(now);
    let sub = match left {
        Some(left) => {
            // Redraw as the countdown ticks, and once more when it runs out.
            ui.ctx().request_repaint_after(Duration::from_millis(
                u64::from(left.subsec_millis()).max(1),
            ));
            format!(
                "Other PCs can find this one for {}. Turns off after one pairs.",
                countdown(left)
            )
        }
        None => "Turn on so a new PC can find this one and ask to pair".to_owned(),
    };
    let mut on = left.is_some();
    let mut flipped = false;
    row(ui, pal, "Discoverable", &sub, |ui| {
        flipped = switch(ui, pal, &mut on).changed();
    });
    if flipped {
        state.set_discoverable(on, now);
    }
}

/// `4:59`: minutes and seconds left, rounded up so it never shows `0:00` while open.
pub(crate) fn countdown(left: Duration) -> String {
    let secs = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn nearby(ui: &mut Ui, pal: &Palette, state: &mut ShellState, now: Instant) {
    if state.discoverable_left(now).is_some() {
        wait_note(ui, pal, |ui| {
            note_text(ui, pal, "Waiting for a PC to ask. You'll approve it here.");
        });
        return;
    }
    if let Some(asking) = state.asking.clone() {
        asking_rows(ui, pal, state, &asking);
        return;
    }
    if state.nearby.is_empty() {
        empty_note(
            ui,
            pal,
            "No discoverable PCs yet. Turn on Discoverable on the other PC and it shows here.",
        );
        return;
    }
    let mut picked = None;
    for (i, pc) in state.nearby.iter().enumerate() {
        if i > 0 {
            row_separator(ui, pal);
        }
        let colour = state.colour_of(&pc.id);
        if pc_row(ui, pal, colour, &pc.name, "Discoverable", |ui| {
            pill_button(ui, pal, "Connect", Pill::Primary).clicked()
        }) {
            picked = Some(pc.clone());
        }
    }
    if let Some(pc) = picked {
        state.connect(&pc);
    }
}

fn asking_rows(ui: &mut Ui, pal: &Palette, state: &mut ShellState, asking: &Asking) {
    let colour = state.colour_of(&asking.id);
    let (sub, button) = match asking.status {
        AskStatus::Waiting => ("Discoverable", "Cancel"),
        AskStatus::Declined | AskStatus::Failed(_) => ("Not paired", "OK"),
    };
    if pc_row(ui, pal, colour, &asking.name, sub, |ui| {
        pill_button(ui, pal, button, Pill::Plain).clicked()
    }) {
        state.cancel_connect();
    }
    ui.add_space(10.0);
    match &asking.status {
        AskStatus::Waiting => {
            let own = state.own_fingerprint;
            wait_note(ui, pal, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    note_text(ui, pal, &format!("Waiting for {} to approve.", asking.name));
                    if let Some(own) = own {
                        note_text(ui, pal, " It will show ");
                        inline_fingerprint(ui, pal, own);
                    }
                });
            });
        }
        AskStatus::Declined => note_text(
            ui,
            pal,
            &format!(
                "{} declined. It can be asked again while it is discoverable.",
                asking.name
            ),
        ),
        AskStatus::Failed(why) => note_text(ui, pal, &format!("Couldn't pair: {why}")),
    }
}

/// A PC's avatar, name and a line under it, with `right` (its button) on the right. Returns
/// what `right` returned.
fn pc_row(
    ui: &mut Ui,
    pal: &Palette,
    colour: eframe::egui::Color32,
    name: &str,
    sub: &str,
    right: impl FnOnce(&mut Ui) -> bool,
) -> bool {
    let mut out = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        pc_avatar(ui, colour);
        ui.vertical(|ui| key_value(ui, pal, name, sub));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| out = right(ui));
    });
    out
}

/// The tinted note with a spinner: something is being waited for.
pub(crate) fn wait_note(ui: &mut Ui, pal: &Palette, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(pal.tint)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.add(Spinner::new().size(18.0).color(pal.accent));
                add(ui);
            });
        });
}

fn note_text(ui: &mut Ui, pal: &Palette, text: &str) {
    ui.add(Label::new(
        RichText::new(text)
            .font(figtree(13.5, Weight::Regular))
            .color(pal.text),
    ));
}

/// A fingerprint inside a sentence: its 8 characters and its squares.
fn inline_fingerprint(ui: &mut Ui, pal: &Palette, fp: ShownFingerprint) {
    ui.add(Label::new(
        RichText::new(format_fingerprint(fp.hex))
            .font(mono(13.5))
            .color(pal.text),
    ));
    ui.add_space(8.0);
    ui.scope(|ui| {
        ui.spacing_mut().interact_size = vec2(12.0, 12.0);
        colour_squares(ui, pal, fp.squares);
    });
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

    #[test]
    fn the_countdown_rounds_up() {
        assert_eq!(countdown(Duration::from_secs(300)), "5:00");
        assert_eq!(countdown(Duration::from_millis(299_001)), "5:00");
        assert_eq!(countdown(Duration::from_millis(59_500)), "1:00");
        assert_eq!(countdown(Duration::from_millis(1)), "0:01");
    }
}
