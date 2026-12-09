//! Pairing, which the maintainer renamed from Paired PCs for 0.1.2: every pairing, already
//! expanded, with its status, address and fingerprint, "Arrange in layout" and "Remove" with
//! its confirm (docs/design/gui-decisions.md, decision 8, and the mockup's "Paired PCs" screen). Under them, the discoverable PCs nearby with
//! Connect, styled as in the mockup's "Pair: discover and connect" screen; the maintainer
//! moved them here from This PC for 0.1.2, with the Discoverable switch above them, so
//! pairing is all on this page. Between the two, the paired agents, with Remove, as the MCP
//! page lists them (docs/design/gui-decisions.md, decision 19); pairing a new one stays on MCP.
//!
//! The mockup also lists each PC's monitors, which arrive with the layout messages (M2), so
//! that row is left out. The OS, which a PC sends as it connects, shows in the status line,
//! and a pairing of a Mac with a PC that isn't one has the Command and Ctrl switch (M10-13,
//! docs/design/gui-decisions.md, decision 20).

use std::time::{Duration, Instant};

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    Align, CornerRadius, Frame, Grid, Label, Layout, Margin, RichText, Spinner, Ui, vec2,
};

use crate::ui::pages::mcp;
use crate::ui::shell::link::PcKeys;
use crate::ui::shell::link::{PcSummary, ShownFingerprint};
use crate::ui::shell::state::{AskStatus, Asking, Page, ShellState};
use crate::ui::theme::Palette;
use crate::ui::theme::colour::format_fingerprint;
use crate::ui::theme::fonts::{Weight, figtree, mono};
use crate::ui::theme::widgets::{
    Pill, card, colour_squares, empty_note, fingerprint, key_value, page_header, pc_avatar,
    pill_button, row_separator, row_with, status_dot, switch, timed_note,
};
use jc_core::msg::Platform;

/// What a card asks for.
enum CardAction {
    Arrange,
    Remove,
    CancelRemove,
    ConfirmRemove,
    /// The Command and Ctrl switch was turned (M10-13).
    Swap(bool),
}

/// Draws the page. Always draws it: returns `true` for `ui::pages::show`.
pub(crate) fn show(ui: &mut Ui, pal: &Palette, state: &mut ShellState) -> bool {
    let now = Instant::now();
    page_header(
        ui,
        pal,
        "Pairing",
        "These PCs stay paired until you remove them here or on the other PC.",
    );
    if state.paired.is_empty() {
        card(ui, pal, |ui| {
            empty_note(
                ui,
                pal,
                "No paired PCs yet. Pair one under Nearby PCs below.",
            );
        });
    }
    let mut acted = None;
    let colours = state.paired_colours();
    for (pc, colour) in state.paired.iter().zip(colours) {
        let removing = state.removing == Some(pc.id);
        let keys = state.keys_of(&pc.id);
        if let Some(action) = card(ui, pal, |ui| pc_card(ui, pal, pc, keys, colour, removing)) {
            acted = Some((pc.id, action));
        }
    }
    match acted {
        Some((_, CardAction::Arrange)) => state.page = Page::Layout,
        Some((id, CardAction::Remove)) => state.ask_remove(id),
        Some((_, CardAction::CancelRemove)) => state.cancel_remove(),
        Some((_, CardAction::ConfirmRemove)) => state.confirm_remove(),
        Some((id, CardAction::Swap(on))) => state.set_command_ctrl_swap(id, on),
        None => {}
    }
    agents(ui, pal);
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
    card(ui, pal, |ui| {
        discoverable_row(ui, pal, state, now);
        row_separator(ui, pal);
        nearby(ui, pal, state, now);
    });
    true
}

/// The paired agents, under a heading; nothing while no agent is paired.
fn agents(ui: &mut Ui, pal: &Palette) {
    if mcp::paired_agents(ui.ctx()).is_empty() {
        return;
    }
    ui.add_space(8.0);
    ui.add(Label::new(
        RichText::new("Paired agents")
            .font(figtree(15.0, Weight::ExtraBold))
            .color(pal.text),
    ));
    ui.add_space(4.0);
    ui.add(
        Label::new(
            RichText::new(
                "AI agents approved to use your PCs. Pair a new one, or choose what agents \
                 may do, on MCP.",
            )
            .font(figtree(13.5, Weight::Regular))
            .color(pal.text2),
        )
        .wrap(),
    );
    ui.add_space(16.0);
    mcp::show_agent_list(ui, pal);
}

fn pc_card(
    ui: &mut Ui,
    pal: &Palette,
    pc: &PcSummary,
    keys: Option<PcKeys>,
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
                // M10-13: the OS it said it runs, once it has connected.
                if let Some(k) = keys {
                    small(ui, pal, &format!("· {}", os_name(k.platform)));
                }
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
    // M10-13: the Command and Ctrl switch, on a pairing of a Mac with a PC that isn't one.
    let mut action = keys
        .filter(PcKeys::switch_shows)
        .and_then(|k| swap_row(ui, pal, &pc.name, k.swap));
    ui.add_space(12.0);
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

/// The OS a paired PC runs, as its status line names it (M10-13).
fn os_name(platform: Platform) -> &'static str {
    match platform {
        Platform::Windows => "Windows",
        Platform::Linux => "Linux",
        Platform::Mac => "macOS",
    }
}

/// The key a Mac's shortcuts use on this PC's keyboard, and the one it becomes on the
/// other: Command and Ctrl on a Mac, the other way round elsewhere.
fn swap_keys(mine: Platform) -> (&'static str, &'static str) {
    if mine == Platform::Mac {
        ("Command", "Ctrl")
    } else {
        ("Ctrl", "Command")
    }
}

/// The line under "Swap Command and Ctrl", from this PC's side.
fn swap_note(mine: Platform, name: &str) -> String {
    let (here, there) = swap_keys(mine);
    format!("{here} on this keyboard works as {there} on {name}, so {here}+C copies there too.")
}

/// The Command and Ctrl row, as in the picked mockup (docs/design/gui-decisions.md,
/// decision 20), under a hairline; returns the new state if the switch was turned.
fn swap_row(ui: &mut Ui, pal: &Palette, name: &str, on: bool) -> Option<CardAction> {
    row_separator(ui, pal);
    let mut on = on;
    let mut turned = false;
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 70.0).max(120.0);
        ui.allocate_ui(vec2(width, 0.0), |ui| {
            ui.vertical(|ui| {
                value(ui, pal, "Swap Command and Ctrl");
                ui.add_space(2.0);
                ui.add(
                    Label::new(
                        RichText::new(swap_note(Platform::ours(), name))
                            .font(figtree(12.5, Weight::Regular))
                            .color(pal.text2),
                    )
                    .wrap(),
                );
            });
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            turned = switch(ui, pal, &mut on).changed();
        });
    });
    turned.then_some(CardAction::Swap(on))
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

fn discoverable_row(ui: &mut Ui, pal: &Palette, state: &mut ShellState, now: Instant) {
    let left = state.discoverable_left(now);
    let sub = match left {
        Some(left) => {
            // Redraw as the countdown ticks, and once more when it runs out.
            ui.ctx().request_repaint_after(Duration::from_millis(
                u64::from(left.subsec_millis()).max(1),
            ));
            discoverable_note(pal, left)
        }
        None => timed_note(
            pal,
            "Turn on so a new PC can find this one and ask to pair",
            "",
            "",
        ),
    };
    let mut on = left.is_some();
    let mut flipped = false;
    row_with(ui, pal, "Discoverable", sub, |ui| {
        flipped = switch(ui, pal, &mut on).changed();
    });
    if flipped {
        state.set_discoverable(on, now);
    }
}

/// "Other PCs can find this one for 4:59.", the time in fixed-width digits so the line
/// keeps one width as it ticks.
fn discoverable_note(pal: &Palette, left: Duration) -> LayoutJob {
    timed_note(
        pal,
        "Other PCs can find this one for ",
        &countdown(left),
        ". Turns off after one pairs.",
    )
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
    fn the_countdown_rounds_up() {
        assert_eq!(countdown(Duration::from_secs(300)), "5:00");
        assert_eq!(countdown(Duration::from_millis(299_001)), "5:00");
        assert_eq!(countdown(Duration::from_millis(59_500)), "1:00");
        assert_eq!(countdown(Duration::from_millis(1)), "0:01");
    }

    /// The Discoverable note keeps one width as its countdown ticks, so the row never
    /// reflows.
    #[test]
    fn the_discoverable_note_keeps_one_width() {
        let ctx = eframe::egui::Context::default();
        crate::ui::theme::install(&ctx);
        // The fonts load at the start of the first frame.
        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        let pal = &crate::ui::theme::palette::LIGHT;
        let mut widths = Vec::new();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            for s in 1..=300 {
                let job = discoverable_note(pal, Duration::from_secs(s));
                widths.push(ui.fonts_mut(|f| f.layout_job(job)).size().x);
            }
        });
        out.textures_delta.clear();
        let first = widths[0];
        assert!(
            widths.iter().all(|&w| (w - first).abs() < 0.01),
            "widths vary: {widths:?}"
        );
    }

    /// M10-13: the switch's line names the keys from this PC's side.
    #[test]
    fn the_swap_note_reads_from_this_pcs_side() {
        assert_eq!(
            swap_note(Platform::Windows, "MacBook-Air"),
            "Ctrl on this keyboard works as Command on MacBook-Air, so Ctrl+C copies there too."
        );
        assert_eq!(
            swap_note(Platform::Mac, "Desk-PC"),
            "Command on this keyboard works as Ctrl on Desk-PC, so Command+C copies there too."
        );
    }

    /// M10-13: the switch shows only where the keys swap: a Mac with a PC that isn't one.
    #[test]
    fn the_switch_shows_on_a_pairing_with_a_mac_only() {
        let keys = |platform| PcKeys {
            id: jc_core::settings::Fingerprint([1; 32]),
            platform,
            swap: true,
        };
        let mac_here = Platform::ours() == Platform::Mac;
        assert_eq!(keys(Platform::Mac).switch_shows(), !mac_here);
        assert_eq!(keys(Platform::Windows).switch_shows(), mac_here);
        assert_eq!(keys(Platform::Linux).switch_shows(), mac_here);
    }

    /// M10-13: a card draws with its switch and OS, and without them for an unknown OS.
    #[test]
    fn a_card_draws_with_and_without_the_switch() {
        let ctx = eframe::egui::Context::default();
        crate::ui::theme::install(&ctx);
        let pc = PcSummary {
            id: jc_core::settings::Fingerprint([1; 32]),
            name: "MacBook-Air".into(),
            fingerprint: ShownFingerprint {
                hex: [1, 2, 3, 4],
                squares: [[0; 3]; 4],
            },
            connected: true,
            address: None,
        };
        let other = if Platform::ours() == Platform::Mac {
            Platform::Windows
        } else {
            Platform::Mac
        };
        for keys in [
            None,
            Some(PcKeys {
                id: pc.id,
                platform: other,
                swap: false,
            }),
        ] {
            let mut action = Some(CardAction::Arrange);
            let mut out = ctx.run_ui(Default::default(), |ui| {
                action = pc_card(
                    ui,
                    &crate::ui::theme::palette::LIGHT,
                    &pc,
                    keys,
                    eframe::egui::Color32::RED,
                    false,
                );
            });
            out.textures_delta.clear();
            assert!(action.is_none(), "nothing pressed");
        }
    }
}
