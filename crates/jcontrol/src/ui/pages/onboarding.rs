//! The first-start page on a Wayland desktop: what GNOME's two portal prompts mean, before
//! they appear (ADR-0014 › Consequences). Built as in the approved mockup
//! (design/gui-decisions.md; mockup https://claude.ai/artifact/MR6b2vAHpSKXWmAjE6XGiD).
//!
//! The page asks for nothing itself: its button tells the shell which prompt to show next,
//! and the Wayland backend opens it. Each prompt is shown only when the user presses the
//! button, so neither pops up unexplained.

use eframe::egui::{
    Align, Color32, CornerRadius, Frame, Label, Layout, Margin, Painter, Rect, RichText, Sense,
    Spinner, Stroke, StrokeKind, TextFormat, Ui, epaint::PathShape, text::LayoutJob, vec2,
};

use crate::ui::theme::Palette;
use crate::ui::theme::fonts::{Weight, figtree};
use crate::ui::theme::icons::{self, Icon};
use crate::ui::theme::widgets::{Pill, pill_button};

/// One of the two portal prompts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Prompt {
    /// The InputCapture portal: this PC's mouse and keyboard go to the others.
    Capture,
    /// The RemoteDesktop portal: the other PCs move the pointer and type here.
    RemoteDesktop,
}

impl Prompt {
    /// Both prompts, in the order the page asks them.
    pub(crate) const BOTH: [Prompt; 2] = [Prompt::Capture, Prompt::RemoteDesktop];
}

/// Where a prompt stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Answer {
    /// Not shown yet.
    #[default]
    NotAsked,
    /// Ubuntu's window is open.
    Waiting,
    /// The user allowed it.
    Allowed,
    /// The user denied or cancelled it.
    #[cfg_attr(
        not(any(test, target_os = "linux")),
        expect(dead_code, reason = "only the Linux portal wiring (M5-6) reports it")
    )]
    Denied,
}

/// What the page knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Onboarding {
    /// The InputCapture prompt.
    pub capture: Answer,
    /// The RemoteDesktop prompt.
    pub remote: Answer,
    /// No StatusNotifierWatcher is running, so there is no tray icon.
    pub tray_missing: bool,
}

/// What the page asks the shell to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OnboardingAction {
    /// Show this prompt now.
    Ask(Prompt),
    /// Leave the page for now; This PC carries a banner until both are answered.
    SetUpLater,
    /// Done here: go on to pairing, on Paired PCs.
    PairPc,
}

/// The page's main button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MainButton {
    /// Show the first prompt.
    First,
    /// Show the second prompt.
    Second,
    /// A prompt is open: the button waits, disabled.
    Waiting,
    /// Every prompt is answered, one or more with no.
    ContinueAnyway,
    /// Both allowed.
    PairPc,
}

impl MainButton {
    /// The button's text.
    pub(crate) fn label(self) -> &'static str {
        match self {
            MainButton::First => "Show the first question",
            MainButton::Second => "Show the second question",
            MainButton::Waiting => "Answer Ubuntu's window",
            MainButton::ContinueAnyway => "Continue anyway",
            MainButton::PairPc => "Pair a PC",
        }
    }
}

impl Onboarding {
    /// The answer to `prompt`.
    pub(crate) fn answer(&self, prompt: Prompt) -> Answer {
        match prompt {
            Prompt::Capture => self.capture,
            Prompt::RemoteDesktop => self.remote,
        }
    }

    /// Both prompts allowed: the page has nothing left to ask.
    pub(crate) fn all_allowed(&self) -> bool {
        Prompt::BOTH
            .iter()
            .all(|&p| self.answer(p) == Answer::Allowed)
    }

    /// Whether the page should still show at start: a prompt is not yet allowed.
    pub(crate) fn needed(&self) -> bool {
        !self.all_allowed()
    }

    /// The main button, from where the prompts stand.
    pub(crate) fn main_button(&self) -> MainButton {
        let answers = Prompt::BOTH.map(|p| self.answer(p));
        if answers.contains(&Answer::Waiting) {
            MainButton::Waiting
        } else if self.all_allowed() {
            MainButton::PairPc
        } else if answers[0] == Answer::NotAsked {
            MainButton::First
        } else if answers[1] == Answer::NotAsked {
            MainButton::Second
        } else {
            MainButton::ContinueAnyway
        }
    }

    /// What pressing the main button asks for.
    pub(crate) fn main_action(&self) -> Option<OnboardingAction> {
        match self.main_button() {
            MainButton::First => Some(OnboardingAction::Ask(Prompt::Capture)),
            MainButton::Second => Some(OnboardingAction::Ask(Prompt::RemoteDesktop)),
            MainButton::Waiting => None,
            MainButton::ContinueAnyway | MainButton::PairPc => Some(OnboardingAction::PairPc),
        }
    }

    /// The prompt whose card is outlined as the current step.
    pub(crate) fn current(&self) -> Option<Prompt> {
        let waiting = Prompt::BOTH
            .into_iter()
            .find(|&p| self.answer(p) == Answer::Waiting);
        waiting.or_else(|| {
            Prompt::BOTH
                .into_iter()
                .find(|&p| self.answer(p) == Answer::NotAsked)
        })
    }
}

/// A run of text, plain or quoted in the primary colour.
enum Span {
    Plain(&'static str),
    Quote(&'static str),
}

/// What a prompt's card says.
struct Words {
    title: &'static str,
    what: &'static str,
    guide: &'static [Span],
    denied: &'static str,
    icon: CardIcon,
}

fn words(prompt: Prompt) -> Words {
    match prompt {
        Prompt::Capture => Words {
            title: "Use this mouse and keyboard on your other PCs",
            what: "When the pointer reaches the edge of this screen, JControl takes over the \
                   mouse and keyboard and sends them to the PC on that side.",
            guide: &[
                Span::Plain(" Ubuntu will ask to let JControl "),
                Span::Quote("capture input"),
                Span::Plain(". Press "),
                Span::Quote("Allow"),
                Span::Plain("."),
            ],
            denied: "Your mouse and keyboard stay on this PC. You can still control this PC \
                     from another one.",
            icon: CardIcon::Mouse,
        },
        Prompt::RemoteDesktop => Words {
            title: "Let your other PCs control this one",
            what: "When you move to this PC from another one, JControl moves the pointer, \
                   types and shares the clipboard here.",
            guide: &[
                Span::Plain(" Ubuntu will ask about "),
                Span::Quote("Remote Desktop"),
                Span::Plain(". Keep "),
                Span::Quote("Allow remote interaction"),
                Span::Plain(" ticked and press "),
                Span::Quote("Share"),
                Span::Plain("."),
            ],
            denied: "Your other PCs can't move the pointer or type here. This PC can still \
                     control them.",
            icon: CardIcon::Pc,
        },
    }
}

/// The icon in a card's tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardIcon {
    Mouse,
    Pc,
    Check,
    Cross,
}

/// Draws the page.
pub(crate) fn show(ui: &mut Ui, pal: &Palette, state: &Onboarding) -> Option<OnboardingAction> {
    let mut action = None;
    header(ui, pal, state.all_allowed());
    ui.add_space(16.0);
    for prompt in Prompt::BOTH {
        if let Some(a) = prompt_card(ui, pal, state, prompt) {
            action = Some(a);
        }
        ui.add_space(12.0);
    }
    if state.tray_missing {
        tray_note(ui, pal);
        ui.add_space(12.0);
    }
    ui.add_space(8.0);
    if let Some(a) = footer(ui, pal, state) {
        action = Some(a);
    }
    action
}

/// The banner This PC shows while a prompt is unanswered. Returns `true` on "Set up now".
pub(crate) fn banner(ui: &mut Ui, pal: &Palette) -> bool {
    let mut pressed = false;
    outlined_card(ui, pal, true, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            tile(ui, wash(pal.card, pal.accent), pal.accent, CardIcon::Mouse);
            ui.vertical(|ui| {
                text(
                    ui,
                    "Ubuntu still needs your OK",
                    15.0,
                    Weight::SemiBold,
                    pal.text,
                );
                text(
                    ui,
                    "Two questions before the mouse and keyboard can move between PCs.",
                    13.5,
                    Weight::Regular,
                    pal.text2,
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                pressed = pill_button(ui, pal, "Set up now", Pill::Primary).clicked();
            });
        });
    });
    pressed
}

fn header(ui: &mut Ui, pal: &Palette, done: bool) {
    let (title, sub) = if done {
        (
            "You're all set",
            "Ubuntu remembers both answers, so JControl won't ask again. Next, pair this PC \
             with your other one.",
        )
    } else {
        (
            "Welcome to JControl",
            "Ubuntu keeps apps away from your mouse and keyboard unless you say yes. It will \
             ask twice. Here's what each question means.",
        )
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        let (rect, _) = ui.allocate_exact_size(vec2(52.0, 52.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(16), pal.accent);
        icons::paint(
            ui.painter(),
            icons::centred(rect, 30.0),
            Icon::Mark,
            pal.on_accent,
        );
        ui.vertical(|ui| {
            text(ui, title, 26.0, Weight::ExtraBold, pal.text);
            ui.add_space(3.0);
            text(ui, sub, 14.0, Weight::Regular, pal.text2);
        });
    });
}

fn prompt_card(
    ui: &mut Ui,
    pal: &Palette,
    state: &Onboarding,
    prompt: Prompt,
) -> Option<OnboardingAction> {
    let answer = state.answer(prompt);
    let words = words(prompt);
    let current = state.current() == Some(prompt);
    let (tile_fill, tile_ink, icon) = match answer {
        Answer::Allowed => (wash(pal.card, pal.ok), pal.ok, CardIcon::Check),
        Answer::Denied => (wash(pal.card, pal.bad), pal.bad, CardIcon::Cross),
        Answer::NotAsked | Answer::Waiting => (wash(pal.card, pal.accent), pal.accent, words.icon),
    };
    let mut action = None;
    outlined_card(ui, pal, current, |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            tile(ui, tile_fill, tile_ink, icon);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    text(ui, words.title, 16.0, Weight::SemiBold, pal.text);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if status(ui, pal, answer) {
                            action = Some(OnboardingAction::Ask(prompt));
                        }
                    });
                });
                ui.add_space(4.0);
                ui.add(Label::new(body(pal, &words, answer)).wrap());
            });
        });
    });
    action
}

/// The card's right side: the prompt's status, or "Ask again" after a no. Returns `true`
/// when "Ask again" is pressed.
fn status(ui: &mut Ui, pal: &Palette, answer: Answer) -> bool {
    match answer {
        Answer::Denied => pill_button(ui, pal, "Ask again", Pill::Primary).clicked(),
        Answer::Allowed => {
            chip(ui, wash(pal.card, pal.ok), pal.ok, "Allowed", false);
            false
        }
        Answer::Waiting => {
            chip(ui, pal.tint, pal.accent, "Waiting for you", true);
            false
        }
        Answer::NotAsked => {
            chip(ui, pal.chip, pal.text2, "Not asked yet", false);
            false
        }
    }
}

/// The card's text: what the prompt is for and how to answer it, or what a no means.
fn body(pal: &Palette, words: &Words, answer: Answer) -> LayoutJob {
    let mut job = LayoutJob::default();
    let plain = TextFormat::simple(figtree(13.5, Weight::Regular), pal.text2);
    let strong = |colour: Color32| TextFormat::simple(figtree(13.5, Weight::SemiBold), colour);
    match answer {
        Answer::Denied => {
            job.append("Not allowed. ", 0.0, strong(pal.bad));
            job.append(words.denied, 0.0, plain);
        }
        Answer::Allowed => job.append(words.what, 0.0, plain),
        Answer::NotAsked | Answer::Waiting => {
            job.append(words.what, 0.0, plain.clone());
            for span in words.guide {
                match span {
                    Span::Plain(s) => job.append(s, 0.0, plain.clone()),
                    Span::Quote(s) => {
                        job.append(&format!("\u{201c}{s}\u{201d}"), 0.0, strong(pal.text))
                    }
                }
            }
        }
    }
    job
}

fn tray_note(ui: &mut Ui, pal: &Palette) {
    Frame::new()
        .fill(wash(pal.bg, pal.bad))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                paint_icon(ui.painter(), rect, CardIcon::Cross, pal.bad);
                let mut job = LayoutJob::default();
                let plain = TextFormat::simple(figtree(13.5, Weight::Regular), pal.text);
                job.append(
                    "No tray icon area.",
                    0.0,
                    TextFormat::simple(figtree(13.5, Weight::SemiBold), pal.bad),
                );
                job.append(" Turn on ", 0.0, plain.clone());
                job.append(
                    "\u{201c}Ubuntu AppIndicators\u{201d}",
                    0.0,
                    TextFormat::simple(figtree(13.5, Weight::SemiBold), pal.text),
                );
                job.append(
                    " in the Extensions app. Until then, closing this window quits JControl.",
                    0.0,
                    plain,
                );
                ui.add(Label::new(job).wrap());
            });
        });
}

fn footer(ui: &mut Ui, pal: &Palette, state: &Onboarding) -> Option<OnboardingAction> {
    let main = state.main_button();
    let mut action = None;
    ui.horizontal(|ui| {
        if main != MainButton::PairPc {
            text(
                ui,
                "Nothing is shared until you pair a PC.",
                13.5,
                Weight::Regular,
                pal.text2,
            );
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let response = ui
                .add_enabled_ui(main != MainButton::Waiting, |ui| {
                    pill_button(ui, pal, main.label(), Pill::Primary)
                })
                .inner;
            if response.clicked() {
                action = state.main_action();
            }
            if main != MainButton::PairPc
                && pill_button(ui, pal, "Set up later", Pill::Plain).clicked()
            {
                action = Some(OnboardingAction::SetUpLater);
            }
        });
    });
    action
}

/// A card, outlined in the accent when it is the current step.
fn outlined_card(ui: &mut Ui, pal: &Palette, outlined: bool, add: impl FnOnce(&mut Ui)) {
    let stroke = if outlined {
        Stroke::new(2.0, pal.accent)
    } else {
        Stroke::NONE
    };
    Frame::new()
        .fill(pal.card)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// A 40-pixel rounded tile with an icon.
fn tile(ui: &mut Ui, fill: Color32, ink: Color32, icon: CardIcon) {
    let (rect, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(12), fill);
    paint_icon(ui.painter(), icons::centred(rect, 22.0), icon, ink);
}

/// A rounded status chip, with a spinner while waiting.
fn chip(ui: &mut Ui, fill: Color32, ink: Color32, label: &str, spinning: bool) {
    Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(255))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if spinning {
                    ui.add(Spinner::new().size(12.0).color(ink));
                }
                text(ui, label, 12.5, Weight::SemiBold, ink);
            });
        });
}

fn text(ui: &mut Ui, s: &str, size: f32, weight: Weight, colour: Color32) {
    ui.add(Label::new(RichText::new(s).font(figtree(size, weight)).color(colour)).wrap());
}

/// `colour` washed over `base`, for the tiles and chips of a state.
fn wash(base: Color32, colour: Color32) -> Color32 {
    base.lerp_to_gamma(colour, 0.14)
}

/// The page's own icons on a 24-unit grid; the monitor comes from the theme.
fn paint_icon(painter: &Painter, rect: Rect, icon: CardIcon, colour: Color32) {
    let k = rect.width() / 24.0;
    let p = |x: f32, y: f32| rect.min + vec2(x * k, y * k);
    let line = |pts: &[(f32, f32)], width: f32| {
        let points = pts.iter().map(|&(x, y)| p(x, y)).collect();
        painter.add(PathShape::line(points, Stroke::new(width * k, colour)));
    };
    match icon {
        CardIcon::Pc => icons::paint(painter, rect, Icon::Pc, colour),
        CardIcon::Mouse => {
            painter.rect_stroke(
                Rect::from_min_max(p(6.0, 3.0), p(18.0, 21.0)),
                CornerRadius::same(radius(6.0 * k)),
                Stroke::new(1.8 * k, colour),
                StrokeKind::Middle,
            );
            line(&[(12.0, 7.0), (12.0, 11.0)], 1.8);
        }
        CardIcon::Check => line(&[(5.0, 12.5), (9.5, 17.0), (19.0, 7.5)], 2.4),
        CardIcon::Cross => {
            line(&[(7.0, 7.0), (17.0, 17.0)], 2.4);
            line(&[(17.0, 7.0), (7.0, 17.0)], 2.4);
        }
    }
}

fn radius(r: f32) -> u8 {
    r.round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::{self, Appearance};

    fn with(capture: Answer, remote: Answer) -> Onboarding {
        Onboarding {
            capture,
            remote,
            tray_missing: false,
        }
    }

    #[test]
    fn the_button_steps_through_both_prompts() {
        use Answer::*;
        let start = with(NotAsked, NotAsked);
        assert!(start.needed());
        assert_eq!(start.main_button(), MainButton::First);
        assert_eq!(
            start.main_action(),
            Some(OnboardingAction::Ask(Prompt::Capture))
        );
        assert_eq!(start.current(), Some(Prompt::Capture));

        let asking = with(Waiting, NotAsked);
        assert_eq!(asking.main_button(), MainButton::Waiting);
        assert_eq!(asking.main_action(), None);
        assert_eq!(asking.current(), Some(Prompt::Capture));

        let second = with(Allowed, NotAsked);
        assert_eq!(second.main_button(), MainButton::Second);
        assert_eq!(
            second.main_action(),
            Some(OnboardingAction::Ask(Prompt::RemoteDesktop))
        );
        assert_eq!(second.current(), Some(Prompt::RemoteDesktop));

        let done = with(Allowed, Allowed);
        assert!(!done.needed());
        assert_eq!(done.main_button(), MainButton::PairPc);
        assert_eq!(done.main_action(), Some(OnboardingAction::PairPc));
        assert_eq!(done.current(), None);
    }

    #[test]
    fn a_no_moves_on_and_can_be_asked_again() {
        use Answer::*;
        // A no to the first prompt still leads to the second, not back to the first.
        assert_eq!(with(Denied, NotAsked).main_button(), MainButton::Second);
        let both = with(Allowed, Denied);
        assert!(both.needed());
        assert_eq!(both.main_button(), MainButton::ContinueAnyway);
        assert_eq!(both.main_action(), Some(OnboardingAction::PairPc));
        assert_eq!(both.current(), None);
        assert_eq!(MainButton::ContinueAnyway.label(), "Continue anyway");
    }

    #[test]
    fn every_state_lays_out_in_both_themes() {
        use Answer::*;
        let ctx = eframe::egui::Context::default();
        theme::install(&ctx);
        let states = [
            with(NotAsked, NotAsked),
            with(Waiting, NotAsked),
            with(Allowed, Denied),
            with(Allowed, Allowed),
            Onboarding {
                tray_missing: true,
                ..Onboarding::default()
            },
        ];
        for appearance in [Appearance::Light, Appearance::Dark] {
            theme::apply(&ctx, appearance);
            for state in states {
                let mut out = ctx.run_ui(Default::default(), |ui| {
                    let pal = Palette::of(ui.ctx().theme());
                    assert_eq!(show(ui, pal, &state), None);
                    assert!(!banner(ui, pal));
                });
                out.textures_delta.clear();
                assert!(!out.shapes.is_empty(), "{state:?} drew nothing");
            }
        }
    }

    #[test]
    fn washes_sit_between_the_card_and_the_colour() {
        let w = wash(Color32::WHITE, Color32::from_rgb(0, 160, 90));
        assert!(w.r() < 255 && w.r() > 200);
        assert_eq!(wash(Color32::WHITE, Color32::WHITE), Color32::WHITE);
    }
}
