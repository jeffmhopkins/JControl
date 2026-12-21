//! Permissions, on a Mac only (M10-13): Input Monitoring, Accessibility, Screen Recording and
//! Local Network, each with its live state and a button that opens its pane in System
//! Settings. Built as in the mockup the maintainer picked (docs/design/gui-decisions.md,
//! decision 20): one card with a row per permission, a tag saying what it is for, a green
//! "Allowed" or "Open System Settings", and an amber note while one of the first two, which
//! sharing needs, is missing. A Mac opens the window here until both are allowed, and the
//! rail item carries a red dot until then.
//!
//! The page keeps what it knows in the window's memory. On a Mac the shell refreshes it on
//! the frames it draws through [`poll`], at most once a second (Local Network every ten), from
//! the preflight calls, which never prompt (`jc_platform_macos::Permission`). The window
//! builds that crate only on a Mac, so the page has its own [`Permission`].

use std::time::{Duration, Instant};

use eframe::egui::epaint::PathShape;
use eframe::egui::{
    Align, Color32, Context, CornerRadius, Frame, Id, Label, Layout, Margin, RichText, Sense,
    Stroke, Ui, vec2,
};

use crate::ui::theme::Palette;
use crate::ui::theme::fonts::{Weight, figtree};
use crate::ui::theme::widgets::{Pill, card, page_header, pill_button, row_separator};

/// How often the states are read again.
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only a Mac reads them")
)]
const REFRESH: Duration = Duration::from_secs(1);
/// How often Local Network is probed again: each probe sends a packet.
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only a Mac reads them")
)]
const NETWORK_REFRESH: Duration = Duration::from_secs(10);
/// Room on a row's right for its button or "Allowed".
const RIGHT: f32 = 190.0;

/// One permission, in the page's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Permission {
    /// Input Monitoring: reading this Mac's keys and pointer.
    InputMonitoring,
    /// Accessibility: holding this Mac's input, and posting the other PCs'.
    Accessibility,
    /// Screen Recording: screenshots and window lists for agents.
    ScreenRecording,
    /// Local Network: finding and reaching the other PCs.
    LocalNetwork,
}

impl Permission {
    /// Every permission, top to bottom.
    pub(crate) const ALL: [Permission; 4] = [
        Permission::InputMonitoring,
        Permission::Accessibility,
        Permission::ScreenRecording,
        Permission::LocalNetwork,
    ];

    /// Its name, as System Settings spells it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Permission::InputMonitoring => "Input Monitoring",
            Permission::Accessibility => "Accessibility",
            Permission::ScreenRecording => "Screen Recording",
            Permission::LocalNetwork => "Local Network",
        }
    }

    /// What JControl does with it.
    fn why(self) -> &'static str {
        match self {
            Permission::InputMonitoring => {
                "Read this Mac's mouse and keyboard, to send them to your other PCs."
            }
            Permission::Accessibility => {
                "Hold this Mac's input while another PC has control, and let your other PCs \
                 move the pointer and type here."
            }
            Permission::ScreenRecording => {
                "Screenshots and window lists, for AI agents you allow on MCP."
            }
            Permission::LocalNetwork => {
                "Find your other PCs and connect to them. macOS asks the first time JControl \
                 looks."
            }
        }
    }

    /// The tag beside its name.
    fn tag(self) -> &'static str {
        match self {
            Permission::InputMonitoring | Permission::Accessibility => "Needed",
            Permission::ScreenRecording => "For agents",
            Permission::LocalNetwork => "For finding PCs",
        }
    }

    /// Whether sharing this Mac's mouse and keyboard needs it: the first two.
    pub(crate) fn needed(self) -> bool {
        matches!(
            self,
            Permission::InputMonitoring | Permission::Accessibility
        )
    }

    fn index(self) -> usize {
        match self {
            Permission::InputMonitoring => 0,
            Permission::Accessibility => 1,
            Permission::ScreenRecording => 2,
            Permission::LocalNetwork => 3,
        }
    }
}

/// Each permission's state, in [`Permission::ALL`]'s order: `Some(true)` allowed,
/// `Some(false)` not, `None` while macOS can't say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Granted(pub [Option<bool>; 4]);

impl Granted {
    /// The state of `p`.
    pub(crate) fn of(self, p: Permission) -> Option<bool> {
        self.0[p.index()]
    }

    /// The needed permissions that aren't allowed yet, in order.
    pub(crate) fn missing_needed(self) -> Vec<Permission> {
        Permission::ALL
            .into_iter()
            .filter(|p| p.needed() && self.of(*p) != Some(true))
            .collect()
    }
}

/// What the page knows, in the window's memory.
#[derive(Debug, Clone, Default)]
struct Known {
    granted: Option<Granted>,
    read_at: Option<Instant>,
    /// When Local Network was last probed; only a Mac probes it.
    #[cfg(target_os = "macos")]
    network_read_at: Option<Instant>,
    opened: Vec<Permission>,
}

fn key() -> Id {
    Id::unique("jcontrol.permissions_page")
}

fn known(ctx: &Context) -> Known {
    ctx.data_mut(|d| d.get_temp::<Known>(key()))
        .unwrap_or_default()
}

fn store(ctx: &Context, k: Known) {
    ctx.data_mut(|d| d.insert_temp(key(), k));
}

/// Sets the states, as read just now: the tests' way in, since `poll` reads them itself.
#[cfg_attr(not(test), expect(dead_code, reason = "only the tests set them"))]
pub(crate) fn set(ctx: &Context, granted: Granted) {
    let mut k = known(ctx);
    k.granted = Some(granted);
    k.read_at = Some(Instant::now());
    store(ctx, k);
}

/// The states, once read; `None` off a Mac and before the first read.
pub(crate) fn granted(ctx: &Context) -> Option<Granted> {
    known(ctx).granted
}

/// Whether a needed permission is missing: the rail's red dot, and where the window opens.
pub(crate) fn needs_attention(ctx: &Context) -> bool {
    granted(ctx).is_some_and(|g| !g.missing_needed().is_empty())
}

/// The panes the user asked to open since the last call, oldest first.
#[cfg_attr(
    not(any(test, target_os = "macos")),
    expect(dead_code, reason = "only a Mac opens them")
)]
pub(crate) fn take_opened(ctx: &Context) -> Vec<Permission> {
    let mut k = known(ctx);
    let opened = std::mem::take(&mut k.opened);
    store(ctx, k);
    opened
}

/// On a Mac: reads the states again if the last read is a second old (Local Network, whose
/// probe sends a packet, every ten seconds), and opens the panes the user asked for. Runs
/// only on the frames the window draws anyway; while `watching` (the page is on screen) it
/// asks for one a second, so a permission turned on in System Settings shows without a
/// click.
#[cfg(target_os = "macos")]
pub(crate) fn poll(ctx: &Context, watching: bool) {
    for p in take_opened(ctx) {
        if let Err(e) = mac(p).open_pane() {
            eprintln!("jcontrol: couldn't open System Settings: {e}");
        }
    }
    let mut k = known(ctx);
    let due = |at: Option<Instant>, every| at.is_none_or(|at: Instant| at.elapsed() >= every);
    if due(k.read_at, REFRESH) {
        let mut g = k.granted.unwrap_or_default();
        for p in Permission::ALL {
            if p != Permission::LocalNetwork {
                g.0[p.index()] = mac(p).granted();
            }
        }
        if due(k.network_read_at, NETWORK_REFRESH) {
            let p = Permission::LocalNetwork;
            g.0[p.index()] = mac(p).granted();
            k.network_read_at = Some(Instant::now());
        }
        k.granted = Some(g);
        k.read_at = Some(Instant::now());
        store(ctx, k);
    }
    if watching {
        ctx.request_repaint_after(REFRESH);
    }
}

#[cfg(target_os = "macos")]
fn mac(p: Permission) -> jc_platform_macos::Permission {
    match p {
        Permission::InputMonitoring => jc_platform_macos::Permission::InputMonitoring,
        Permission::Accessibility => jc_platform_macos::Permission::Accessibility,
        Permission::ScreenRecording => jc_platform_macos::Permission::ScreenRecording,
        Permission::LocalNetwork => jc_platform_macos::Permission::LocalNetwork,
    }
}

/// The amber note's text while a needed permission is missing.
fn note(missing: &[Permission]) -> Option<String> {
    let names: Vec<&str> = missing.iter().map(|p| p.name()).collect();
    if names.is_empty() {
        return None;
    }
    Some(format!(
        "This Mac can't share its mouse and keyboard until you allow {}.",
        names.join(" and ")
    ))
}

/// Draws the page. Always draws it: returns `true` for `ui::pages::show`.
pub(crate) fn show(ui: &mut Ui, pal: &Palette) -> bool {
    let ctx = ui.ctx().clone();
    let granted = granted(&ctx).unwrap_or_default();
    page_header(
        ui,
        pal,
        "Permissions",
        "macOS asks you to allow these by hand in System Settings. This page updates by itself.",
    );
    if let Some(text) = note(&granted.missing_needed()) {
        Frame::new()
            .fill(pal.warn)
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::symmetric(16, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(
                    Label::new(
                        RichText::new(text)
                            .font(figtree(13.5, Weight::Medium))
                            .color(pal.warn_ink),
                    )
                    .wrap(),
                );
            });
        ui.add_space(12.0);
    }
    let mut opened = Vec::new();
    card(ui, pal, |ui| {
        for (i, p) in Permission::ALL.into_iter().enumerate() {
            if i > 0 {
                row_separator(ui, pal);
            }
            if permission_row(ui, pal, p, granted.of(p) == Some(true)) {
                opened.push(p);
            }
        }
    });
    if Permission::ALL.iter().any(|p| granted.of(*p) != Some(true)) {
        ui.add_space(4.0);
        ui.add(
            Label::new(
                RichText::new(
                    "Each button opens its own pane in System Settings › Privacy & Security.",
                )
                .font(figtree(12.5, Weight::Regular))
                .color(pal.text3),
            )
            .wrap(),
        );
    }
    if !opened.is_empty() {
        let mut k = known(&ctx);
        k.opened.extend(opened);
        store(&ctx, k);
    }
    true
}

/// One permission's row; returns whether its button was pressed.
fn permission_row(ui: &mut Ui, pal: &Palette, p: Permission, allowed: bool) -> bool {
    let mut pressed = false;
    ui.horizontal(|ui| {
        let width = (ui.available_width() - RIGHT).max(120.0);
        ui.allocate_ui(vec2(width, 0.0), |ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add(Label::new(
                        RichText::new(p.name())
                            .font(figtree(14.0, Weight::Medium))
                            .color(pal.text),
                    ));
                    tag(ui, pal, p.tag(), p.needed());
                });
                ui.add_space(2.0);
                ui.add(
                    Label::new(
                        RichText::new(p.why())
                            .font(figtree(12.5, Weight::Regular))
                            .color(pal.text2),
                    )
                    .wrap(),
                );
            });
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if allowed {
                allowed_mark(ui, pal);
            } else {
                let kind = if p.needed() {
                    Pill::Primary
                } else {
                    Pill::Plain
                };
                pressed = pill_button(ui, pal, "Open System Settings", kind).clicked();
            }
        });
    });
    pressed
}

/// The small tag beside a name: tinted for the needed ones, a chip for the rest.
fn tag(ui: &mut Ui, pal: &Palette, text: &str, strong: bool) {
    let (fill, ink) = if strong {
        (pal.tint, pal.accent)
    } else {
        (pal.chip, pal.text2)
    };
    Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.add(Label::new(
                RichText::new(text)
                    .font(figtree(11.0, Weight::SemiBold))
                    .color(ink),
            ));
        });
}

/// "Allowed" in green after a tick in a green circle. Laid out right to left, so the word
/// goes in first.
fn allowed_mark(ui: &mut Ui, pal: &Palette) {
    ui.spacing_mut().item_spacing.x = 6.0;
    ui.add(Label::new(
        RichText::new("Allowed")
            .font(figtree(13.0, Weight::SemiBold))
            .color(pal.ok),
    ));
    let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().circle_filled(rect.center(), 8.0, pal.ok);
        let k = 16.0 / 24.0;
        let p = |x: f32, y: f32| rect.min + vec2(x * k, y * k);
        ui.painter().add(PathShape::line(
            vec![p(7.0, 12.5), p(10.5, 16.0), p(17.0, 9.0)],
            Stroke::new(2.0, Color32::WHITE),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_two_are_needed() {
        let needed: Vec<Permission> = Permission::ALL.into_iter().filter(|p| p.needed()).collect();
        assert_eq!(
            needed,
            [Permission::InputMonitoring, Permission::Accessibility]
        );
    }

    #[test]
    fn an_unknown_state_counts_as_missing() {
        let g = Granted([Some(true), None, Some(false), None]);
        assert_eq!(g.missing_needed(), [Permission::Accessibility]);
        assert_eq!(
            Granted([Some(true), Some(true), Some(false), None]).missing_needed(),
            []
        );
    }

    #[test]
    fn the_note_names_what_is_missing() {
        assert_eq!(note(&[]), None);
        assert_eq!(
            note(&[Permission::Accessibility]).as_deref(),
            Some("This Mac can't share its mouse and keyboard until you allow Accessibility.")
        );
        assert_eq!(
            note(&[Permission::InputMonitoring, Permission::Accessibility]).as_deref(),
            Some(
                "This Mac can't share its mouse and keyboard until you allow Input Monitoring \
                 and Accessibility."
            )
        );
    }

    #[test]
    fn attention_follows_the_needed_permissions() {
        let ctx = Context::default();
        assert!(!needs_attention(&ctx), "nothing read yet: off a Mac");
        set(
            &ctx,
            Granted([Some(true), Some(false), Some(true), Some(true)]),
        );
        assert!(needs_attention(&ctx));
        set(&ctx, Granted([Some(true), Some(true), Some(false), None]));
        assert!(!needs_attention(&ctx), "the optional ones don't count");
    }

    /// The page draws in every state without a panic, and a press is queued for the shell.
    #[test]
    fn the_page_draws_and_queues_nothing_unpressed() {
        let ctx = Context::default();
        crate::ui::theme::install(&ctx);
        for g in [
            Granted::default(),
            Granted([Some(true), Some(false), Some(false), Some(true)]),
            Granted([Some(true); 4]),
        ] {
            set(&ctx, g);
            let mut shown = false;
            let mut out = ctx.run_ui(Default::default(), |ui| {
                shown = show(ui, &crate::ui::theme::palette::LIGHT);
            });
            out.textures_delta.clear();
            assert!(shown);
        }
        assert!(take_opened(&ctx).is_empty());
    }
}
