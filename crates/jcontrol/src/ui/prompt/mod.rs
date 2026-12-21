//! The approve prompt: "<name> wants to connect", over the window, with the asking PC's
//! fingerprint in hex and colour squares and Approve or Decline; then "Paired with <name>"
//! or "Declined" until closed. As in the approved mockup's "Approve prompt" screen
//! (docs/design/gui-decisions.md).
//!
//! The prompt only closes on a button: a click on the backdrop or Escape doesn't answer it,
//! since an answer by accident would pair, or turn away, a PC the user meant to check.

use eframe::egui::{
    Color32, Context, CornerRadius, Frame, Id, Label, Margin, Modal, RichText, Sense, Stroke, Ui,
    vec2,
};

use crate::ui::shell::state::{Page, PromptResult, ShellState};
use crate::ui::theme::fonts::{Weight, figtree, mono};
use crate::ui::theme::widgets::{Pill, colour_squares, pill_button};
use crate::ui::theme::{Icon, Palette, colour::format_fingerprint, icons};

/// The prompt's width, as in the mockup.
const WIDTH: f32 = 380.0;

/// What a button on the prompt did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pressed {
    Approve(u64),
    Decline(u64),
    Close,
    Arrange,
}

/// Draws the prompt over the window if one is open: the oldest unanswered request, else the
/// last answer's result.
pub(crate) fn show(ctx: &Context, pal: &Palette, state: &mut ShellState) {
    let pressed = if let Some(prompt) = state.prompts.first() {
        let colour = state.colour_of(&prompt.id);
        modal(ctx, pal, |ui| {
            avatar(ui, colour, Icon::Pc);
            title(ui, pal, &format!("{} wants to connect", prompt.name));
            sub(ui, pal, &prompt.address);
            fingerprint_box(ui, pal, &prompt.name, prompt);
            let mut pressed = None;
            buttons(ui, |ui| {
                if pill_button(ui, pal, "Decline", Pill::Plain).clicked() {
                    pressed = Some(Pressed::Decline(prompt.prompt));
                }
                if pill_button(ui, pal, "Approve", Pill::Primary).clicked() {
                    pressed = Some(Pressed::Approve(prompt.prompt));
                }
            });
            pressed
        })
    } else if let Some(result) = &state.prompt_result {
        let result = result.clone();
        modal(ctx, pal, |ui| result_body(ui, pal, state, &result))
    } else {
        None
    };
    match pressed {
        Some(Pressed::Approve(id)) => state.answer(id, true),
        Some(Pressed::Decline(id)) => state.answer(id, false),
        Some(Pressed::Close) => state.close_prompt_result(),
        Some(Pressed::Arrange) => {
            state.close_prompt_result();
            state.page = Page::Layout;
        }
        None => {}
    }
}

fn result_body(
    ui: &mut Ui,
    pal: &Palette,
    state: &ShellState,
    result: &PromptResult,
) -> Option<Pressed> {
    let mut pressed = None;
    match result {
        PromptResult::Paired { id, name } => {
            avatar(ui, state.colour_of(id), Icon::Link);
            title(ui, pal, &format!("Paired with {name}"));
            sub(
                ui,
                pal,
                &format!(
                    "Discoverable is now off. Place {name} in the layout so the pointer knows \
                     where it sits."
                ),
            );
            ui.add_space(18.0);
            buttons(ui, |ui| {
                if pill_button(ui, pal, "Close", Pill::Plain).clicked() {
                    pressed = Some(Pressed::Close);
                }
                if pill_button(ui, pal, "Arrange screens", Pill::Primary).clicked() {
                    pressed = Some(Pressed::Arrange);
                }
            });
        }
        PromptResult::Declined { name } => {
            title(ui, pal, "Declined");
            sub(
                ui,
                pal,
                &format!("{name} was told no. It can ask again while this PC is discoverable."),
            );
            ui.add_space(18.0);
            buttons(ui, |ui| {
                if pill_button(ui, pal, "Close", Pill::Plain).clicked() {
                    pressed = Some(Pressed::Close);
                }
            });
        }
    }
    pressed
}

/// The prompt's card over a dimmed window, centred.
fn modal<R>(ctx: &Context, pal: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    let frame = Frame::new()
        .fill(pal.bg)
        .corner_radius(CornerRadius::same(16))
        .stroke(Stroke::new(1.0, pal.edge))
        .inner_margin(Margin::same(26));
    Modal::new(Id::unique("jcontrol-pair-prompt"))
        .frame(frame)
        .backdrop_color(Color32::from_black_alpha(71))
        .show(ctx, |ui| {
            ui.set_width(WIDTH - 52.0);
            ui.vertical_centered(add).inner
        })
        .inner
}

/// The PC's avatar, 56 square, in its colour.
fn avatar(ui: &mut Ui, colour: Color32, icon: Icon) {
    let (rect, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(18), colour);
    icons::paint(
        ui.painter(),
        icons::centred(rect, 28.0),
        icon,
        Color32::WHITE,
    );
    ui.add_space(12.0);
}

fn title(ui: &mut Ui, pal: &Palette, text: &str) {
    ui.add(
        Label::new(
            RichText::new(text)
                .font(figtree(24.0, Weight::ExtraBold))
                .color(pal.text),
        )
        .wrap(),
    );
    ui.add_space(4.0);
}

fn sub(ui: &mut Ui, pal: &Palette, text: &str) {
    ui.add(
        Label::new(
            RichText::new(text)
                .font(figtree(13.5, Weight::Regular))
                .color(pal.text2),
        )
        .wrap(),
    );
}

/// The tinted box: "Check <name> shows the same fingerprint", then the fingerprint large.
fn fingerprint_box(
    ui: &mut Ui,
    pal: &Palette,
    name: &str,
    prompt: &crate::ui::shell::link::PairPrompt,
) {
    ui.add_space(14.0);
    Frame::new()
        .fill(pal.tint)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add(Label::new(
                    RichText::new(format!("Check {name} shows the same fingerprint"))
                        .font(figtree(12.5, Weight::Regular))
                        .color(pal.text2),
                ));
                ui.add_space(2.0);
                ui.add(Label::new(
                    RichText::new(format_fingerprint(prompt.fingerprint.hex))
                        .font(mono(22.0))
                        .color(pal.text)
                        .extra_letter_spacing(22.0 * 0.06),
                ));
                ui.add_space(6.0);
                // Four 12-point squares with 3 between: 57 wide, centred by hand.
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 57.0) / 2.0);
                    colour_squares(ui, pal, prompt.fingerprint.squares);
                });
            });
        });
    ui.add_space(18.0);
}

/// A row of buttons, centred.
fn buttons(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    // Lay them out once off screen to learn their width, then centre them.
    let id = Id::unique("jcontrol-prompt-buttons");
    let width: f32 = ui.ctx().data(|d| d.get_temp(id)).unwrap_or(0.0);
    let response = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
        let start = ui.cursor().left();
        add(ui);
        ui.cursor().left() - start - 8.0
    });
    if (response.inner - width).abs() > 0.5 {
        ui.ctx().data_mut(|d| d.insert_temp(id, response.inner));
        ui.ctx().request_repaint();
    }
}
