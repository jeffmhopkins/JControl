//! The Transfers page: every file sent or received, each with its PC's colour, a progress bar
//! while it runs, and Cancel (design/gui-decisions.md, decisions 1 and 5).
//!
//! Transfers are seamless: a drop lands in the landing folder with no prompt and no pop-up.
//! This page and the ring on the tray icon ([`crate::tray::progress`]) are the only places
//! that show one. The page keeps its state in the window's memory, as the Layout page does:
//! the core hands it the landing folder and the transfers with [`set`], and takes what the
//! user pressed with [`take_actions`]. Until the core has sent the landing folder, the page
//! falls back to the shell's placeholder.

use std::collections::{HashMap, HashSet};

use eframe::egui::{
    Align, Color32, Context, CornerRadius, Id, Label, Layout, Rect, RichText, Sense, Ui, vec2,
};

use crate::tray::progress;
use crate::ui::shell::state::ShellState;
use crate::ui::theme::fonts::{Weight, figtree, mono};
use crate::ui::theme::icons::{self, Icon};
use crate::ui::theme::widgets::{Pill, card, empty_note, page_header, pill_button, row_separator};
use crate::ui::theme::{Palette, colour::format_fingerprint};

/// Which way a file travels.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the core builds transfers once wired (M4-4)")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    /// From the other PC to this one.
    Incoming,
    /// From this PC to the other one.
    Outgoing,
}

/// Where a transfer stands, as the core reports it.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the core builds transfers once wired (M4-4)")
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TransferState {
    /// Moving: `done` of `total` bytes. `total` is 0 until the receiver has the offer.
    Running {
        /// Bytes so far.
        done: u64,
        /// The file's length.
        total: u64,
    },
    /// Landed, or sent in full.
    Done {
        /// The file's length.
        total: u64,
    },
    /// Cancelled on either PC, after `done` of `total` bytes.
    Cancelled {
        /// Bytes that had moved.
        done: u64,
        /// The file's length.
        total: u64,
    },
    /// Couldn't finish; the receiver deleted what it wrote.
    Failed {
        /// Why, in a few words for the page.
        reason: String,
    },
}

/// One transfer, as the page shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TransferView {
    /// The core's id for it; actions name it.
    pub id: u64,
    /// The file's name, or a name for a group such as "site-photos (38 files)".
    pub name: String,
    /// Which way it travels.
    pub direction: Direction,
    /// The other PC's fingerprint, as its 4 shown bytes: picks its colour.
    pub peer: [u8; 4],
    /// The other PC's name.
    pub peer_name: String,
    /// Where it stands.
    pub state: TransferState,
}

/// What the user pressed on the page, for the core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransferAction {
    /// Cancel a running transfer, on both PCs.
    Cancel(u64),
    /// Open the folder holding a finished transfer's file, with the file selected.
    ShowInFolder(u64),
    /// Send a cancelled or failed outgoing transfer again.
    Retry(u64),
    /// Pick another landing folder.
    ChangeFolder,
}

/// A transfer's speed, measured from the progress the core reports.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rate {
    /// When the last sample came, in seconds on the window's clock.
    at: f64,
    /// Bytes done then.
    done: u64,
    /// Bytes per second, smoothed; `None` until two samples.
    bps: Option<f64>,
}

/// How long the speed takes to follow a change, in seconds.
const SMOOTHING_S: f64 = 2.0;

/// The page's state.
#[derive(Debug, Clone, Default)]
struct TransfersPage {
    /// The landing folder, as the core spells it; `None` until the core sent it.
    folder: Option<String>,
    /// The transfers, running ones first, otherwise in the core's order.
    transfers: Vec<TransferView>,
    /// Each running transfer's speed.
    rates: HashMap<u64, Rate>,
    /// Transfers the user cancelled that the core still reports running.
    cancelling: HashSet<u64>,
    /// Presses not yet taken by the core.
    actions: Vec<TransferAction>,
}

impl TransfersPage {
    /// Takes the core's list at `now` seconds, measuring each running transfer's speed.
    fn set(&mut self, folder: String, mut transfers: Vec<TransferView>, now: f64) {
        let mut rates = HashMap::new();
        for t in &transfers {
            let TransferState::Running { done, .. } = t.state else {
                continue;
            };
            let rate = match self.rates.get(&t.id) {
                Some(prev) if now > prev.at && done >= prev.done => {
                    let dt = now - prev.at;
                    let seen = (done - prev.done) as f64 / dt;
                    let k = 1.0 - (-dt / SMOOTHING_S).exp();
                    let bps = prev.bps.map_or(seen, |old| old + (seen - old) * k);
                    Rate {
                        at: now,
                        done,
                        bps: Some(bps),
                    }
                }
                Some(prev) if now <= prev.at && done == prev.done => *prev,
                _ => Rate {
                    at: now,
                    done,
                    bps: None,
                },
            };
            rates.insert(t.id, rate);
        }
        self.rates = rates;
        self.cancelling.retain(|id| self.rates.contains_key(id));
        transfers.sort_by_key(|t| !matches!(t.state, TransferState::Running { .. }));
        self.transfers = transfers;
        self.folder = Some(folder);
    }

    /// How far the running transfers have got together, for the tray ring.
    fn ring(&self) -> Option<f32> {
        progress::overall(self.transfers.iter().filter_map(|t| match t.state {
            TransferState::Running { done, total } => Some((done, total)),
            _ => None,
        }))
    }

    fn press(&mut self, action: TransferAction) {
        if let TransferAction::Cancel(id) = action
            && !self.cancelling.insert(id)
        {
            return;
        }
        self.actions.push(action);
    }

    /// The line under a running transfer's bar: "6.1 of 10 GB, 918 MB/s, 4 s left".
    fn meta(&self, id: u64, done: u64, total: u64) -> String {
        if self.cancelling.contains(&id) {
            return "Cancelling…".to_owned();
        }
        if total == 0 {
            return "Starting…".to_owned();
        }
        let mut s = of(done, total);
        if let Some(bps) = self.rates.get(&id).and_then(|r| r.bps)
            && bps >= 1.0
        {
            s.push_str(&format!(", {}/s", bytes(bps as u64)));
            let left = total.saturating_sub(done) as f64 / bps;
            s.push_str(&format!(", {}", time_left(left)));
        }
        s
    }
}

/// The line under a transfer's name: which PC, and for a finished one how it ended.
fn subtitle(t: &TransferView) -> String {
    let way = match t.direction {
        Direction::Incoming => "From",
        Direction::Outgoing => "To",
    };
    let pc = &t.peer_name;
    match &t.state {
        TransferState::Running { .. } => format!("{way} {pc}"),
        TransferState::Done { total } => format!("{way} {pc}, {}, done", bytes(*total)),
        TransferState::Cancelled { done, total } => {
            format!("{way} {pc}, cancelled at {}", of(*done, *total))
        }
        TransferState::Failed { reason } => format!("{way} {pc}, failed: {reason}"),
    }
}

/// The button on a transfer's row, if it has one.
fn button(t: &TransferView, cancelling: bool) -> Option<(&'static str, TransferAction)> {
    match (&t.state, t.direction) {
        (TransferState::Running { .. }, _) if !cancelling => {
            Some(("Cancel", TransferAction::Cancel(t.id)))
        }
        (TransferState::Done { .. }, _) => {
            Some(("Show in folder", TransferAction::ShowInFolder(t.id)))
        }
        (TransferState::Cancelled { .. } | TransferState::Failed { .. }, Direction::Outgoing) => {
            Some(("Retry", TransferAction::Retry(t.id)))
        }
        _ => None,
    }
}

/// A size in decimal units, as the mockup writes them: "918 MB", "1.4 GB", "10 GB".
fn bytes(n: u64) -> String {
    let (div, unit) = unit_for(n);
    format!("{} {unit}", scaled(n, div))
}

/// "2.1 of 40 GB": `done` in the unit of `total`.
fn of(done: u64, total: u64) -> String {
    let (div, unit) = unit_for(total);
    format!("{} of {} {unit}", scaled(done, div), scaled(total, div))
}

fn unit_for(n: u64) -> (f64, &'static str) {
    match n {
        n if n >= 1_000_000_000 => (1e9, "GB"),
        n if n >= 1_000_000 => (1e6, "MB"),
        n if n >= 1_000 => (1e3, "KB"),
        _ => (1.0, "bytes"),
    }
}

/// One decimal below 10, none from 10 up, and never a trailing ".0".
fn scaled(n: u64, div: f64) -> String {
    let v = n as f64 / div;
    if div > 1.0 && v < 9.95 {
        let s = format!("{v:.1}");
        s.strip_suffix(".0").map_or(s.clone(), str::to_owned)
    } else {
        format!("{}", v.round() as u64)
    }
}

/// "4 s left", "3 min left", "1 h 5 min left".
fn time_left(secs: f64) -> String {
    let s = secs.max(1.0).ceil() as u64;
    match s {
        s if s < 60 => format!("{s} s left"),
        s if s < 3600 => format!("{} min left", s.div_ceil(60)),
        s => format!("{} h {} min left", s / 3600, (s % 3600).div_ceil(60)),
    }
}

/// Where the page keeps its state in the window's memory.
fn key() -> Id {
    Id::unique("jcontrol.transfers_page")
}

fn load(ctx: &Context) -> TransfersPage {
    ctx.data_mut(|d| d.get_temp::<TransfersPage>(key()))
        .unwrap_or_default()
}

fn store(ctx: &Context, page: TransfersPage) {
    ctx.data_mut(|d| d.insert_temp(key(), page));
}

/// Gives the page the landing folder and every transfer as the core now has them, moves the
/// tray ring, and redraws. Call it on each progress report; the ring and the page redraw
/// only as often as the window does.
/// Tests drive the page's model instead, so none moves the process-wide ring under
/// `tray::progress`'s own test.
#[expect(dead_code, reason = "the core sends transfers once wired (M4-4)")]
pub(crate) fn set(ctx: &Context, folder: String, transfers: Vec<TransferView>) {
    let now = ctx.input(|i| i.time);
    let mut page = load(ctx);
    page.set(folder, transfers, now);
    progress::publish(page.ring());
    store(ctx, page);
    ctx.request_repaint();
}

/// What the user pressed since the last call, oldest first.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the core takes the actions once wired (M4-4)")
)]
pub(crate) fn take_actions(ctx: &Context) -> Vec<TransferAction> {
    let mut page = load(ctx);
    let actions = std::mem::take(&mut page.actions);
    store(ctx, page);
    actions
}

/// Draws the page; `false` until the core sent the landing folder, leaving it to the
/// placeholder.
pub(crate) fn show(ui: &mut Ui, pal: &Palette, state: &mut ShellState) -> bool {
    let ctx = ui.ctx().clone();
    let mut page = load(&ctx);
    let Some(folder) = page.folder.clone() else {
        return false;
    };
    page_header(
        ui,
        pal,
        "File transfer",
        "Drops just land here, with no prompt or pop-up. The tray icon shows a ring while a \
         transfer runs.",
    );
    card(ui, pal, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.add(Label::new(
                    RichText::new("Landing folder")
                        .font(figtree(14.0, Weight::Medium))
                        .color(pal.text),
                ));
                ui.add_space(2.0);
                ui.add(Label::new(
                    RichText::new(&folder).font(mono(12.5)).color(pal.text2),
                ));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if pill_button(ui, pal, "Change", Pill::Plain).clicked() {
                    page.press(TransferAction::ChangeFolder);
                }
            });
        });
    });
    let colours = peer_colours(state);
    card(ui, pal, |ui| {
        if page.transfers.is_empty() {
            empty_note(
                ui,
                pal,
                "Nothing sent or received yet. Drag a file onto another PC's screen to send it.",
            );
            return;
        }
        let mut pressed = None;
        for (i, t) in page.transfers.iter().enumerate() {
            if i > 0 {
                row_separator(ui, pal);
            }
            if let Some(action) = transfer_row(ui, pal, &page, t, &colours) {
                pressed = Some(action);
            }
        }
        if let Some(action) = pressed {
            page.press(action);
        }
    });
    store(&ctx, page);
    true
}

/// Each paired PC's colour, by its fingerprint's shown bytes.
fn peer_colours(state: &ShellState) -> HashMap<[u8; 4], Color32> {
    state
        .paired
        .iter()
        .map(|p| p.fingerprint.hex)
        .zip(state.paired_colours())
        .collect()
}

/// One transfer: its avatar, name and line, its button, and while it runs the bar and the
/// line under it.
fn transfer_row(
    ui: &mut Ui,
    pal: &Palette,
    page: &TransfersPage,
    t: &TransferView,
    colours: &HashMap<[u8; 4], Color32>,
) -> Option<TransferAction> {
    let cancelling = page.cancelling.contains(&t.id);
    // A cancelled or failed transfer, or one with a PC no longer paired, goes grey.
    let colour = match t.state {
        TransferState::Running { .. } | TransferState::Done { .. } => colours.get(&t.peer),
        _ => None,
    };
    let mut pressed = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        avatar(ui, pal, colour.copied());
        ui.vertical(|ui| {
            ui.add(
                Label::new(
                    RichText::new(&t.name)
                        .font(figtree(14.0, Weight::Medium))
                        .color(pal.text),
                )
                .truncate(),
            )
            .on_hover_text(format!("{} ({})", t.peer_name, format_fingerprint(t.peer)));
            ui.add_space(2.0);
            ui.add(Label::new(
                RichText::new(subtitle(t))
                    .font(figtree(12.5, Weight::Regular))
                    .color(pal.text2),
            ));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some((label, action)) = button(t, cancelling)
                && pill_button(ui, pal, label, Pill::Plain).clicked()
            {
                pressed = Some(action);
            }
        });
    });
    if let TransferState::Running { done, total } = t.state {
        ui.add_space(8.0);
        let fraction = if total == 0 {
            0.0
        } else {
            (done as f64 / total as f64).min(1.0) as f32
        };
        bar(ui, pal, fraction);
        ui.add_space(6.0);
        ui.add(Label::new(
            RichText::new(page.meta(t.id, done, total))
                .font(figtree(12.5, Weight::Regular))
                .color(pal.text2),
        ));
    }
    pressed
}

/// A transfer's avatar: a rounded square in its PC's colour with the transfer icon in white,
/// or in the chip colour with a grey icon.
fn avatar(ui: &mut Ui, pal: &Palette, colour: Option<Color32>) {
    let (rect, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let (fill, ink) = colour.map_or((pal.chip, pal.text2), |c| (c, Color32::WHITE));
        ui.painter().rect_filled(rect, CornerRadius::same(12), fill);
        icons::paint(
            ui.painter(),
            icons::centred(rect, 18.0),
            Icon::Transfer,
            ink,
        );
    }
}

/// The progress bar: 10 high, fully rounded, the accent over the hairline colour.
fn bar(ui: &mut Ui, pal: &Palette, fraction: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 10.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(5), pal.edge);
        let f = fraction.clamp(0.0, 1.0);
        if f > 0.0 {
            let w = (rect.width() * f).max(rect.height());
            let done = Rect::from_min_size(rect.min, vec2(w, rect.height()));
            ui.painter()
                .rect_filled(done, CornerRadius::same(5), pal.accent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::shell::link::{PcSummary, ShellUpdate, ShownFingerprint};
    use crate::ui::shell::state::Page;
    use crate::ui::theme::{self, Appearance};

    const UBUNTU: [u8; 4] = [0x3c, 0x88, 0xf0, 0x6a];
    const OFFICE: [u8; 4] = [0xa4, 0x1e, 0x0c, 0x97];
    const GB: u64 = 1_000_000_000;

    fn view(id: u64, peer: [u8; 4], direction: Direction, state: TransferState) -> TransferView {
        TransferView {
            id,
            name: format!("file-{id}"),
            direction,
            peer,
            peer_name: if peer == UBUNTU {
                "Ubuntu-Box"
            } else {
                "Office-PC"
            }
            .to_owned(),
            state,
        }
    }

    /// The mockup's three transfers.
    fn mockup() -> Vec<TransferView> {
        vec![
            view(
                2,
                OFFICE,
                Direction::Outgoing,
                TransferState::Done {
                    total: 1_400_000_000,
                },
            ),
            view(
                1,
                UBUNTU,
                Direction::Incoming,
                TransferState::Running {
                    done: 6_100_000_000,
                    total: 10 * GB,
                },
            ),
            view(
                3,
                OFFICE,
                Direction::Outgoing,
                TransferState::Cancelled {
                    done: 2_100_000_000,
                    total: 40 * GB,
                },
            ),
        ]
    }

    fn paired_state() -> ShellState {
        let mut s = ShellState::default();
        let fp = |hex| ShownFingerprint {
            hex,
            squares: [[0, 0, 0]; 4],
        };
        s.apply(ShellUpdate::Identity {
            fingerprint: fp([0x5b, 0x20, 0xe7, 0xd1]),
        });
        s.apply(ShellUpdate::Pairings(vec![
            PcSummary {
                id: jc_core::settings::Fingerprint([OFFICE[0]; 32]),
                name: "Office-PC".to_owned(),
                fingerprint: fp(OFFICE),
                connected: true,
                address: None,
            },
            PcSummary {
                id: jc_core::settings::Fingerprint([UBUNTU[0]; 32]),
                name: "Ubuntu-Box".to_owned(),
                fingerprint: fp(UBUNTU),
                connected: true,
                address: None,
            },
        ]));
        s
    }

    #[test]
    fn sizes_read_as_in_the_mockup() {
        assert_eq!(bytes(10 * GB), "10 GB");
        assert_eq!(bytes(1_400_000_000), "1.4 GB");
        assert_eq!(bytes(918_000_000), "918 MB");
        assert_eq!(bytes(2_000_000), "2 MB");
        assert_eq!(bytes(512), "512 bytes");
        assert_eq!(of(6_100_000_000, 10 * GB), "6.1 of 10 GB");
        assert_eq!(of(2_100_000_000, 40 * GB), "2.1 of 40 GB");
        assert_eq!(of(0, 10 * GB), "0 of 10 GB");
        assert_eq!(of(9_990_000_000, 10 * GB), "10 of 10 GB");
    }

    #[test]
    fn time_left_reads_in_seconds_minutes_and_hours() {
        assert_eq!(time_left(0.2), "1 s left");
        assert_eq!(time_left(4.3), "5 s left");
        assert_eq!(time_left(150.0), "3 min left");
        assert_eq!(time_left(3900.0), "1 h 5 min left");
    }

    #[test]
    fn each_row_says_where_it_goes_and_how_it_ended() {
        let rows = mockup();
        assert_eq!(subtitle(&rows[0]), "To Office-PC, 1.4 GB, done");
        assert_eq!(subtitle(&rows[1]), "From Ubuntu-Box");
        assert_eq!(
            subtitle(&rows[2]),
            "To Office-PC, cancelled at 2.1 of 40 GB"
        );
        let failed = view(
            4,
            UBUNTU,
            Direction::Incoming,
            TransferState::Failed {
                reason: "the disk is full".to_owned(),
            },
        );
        assert_eq!(
            subtitle(&failed),
            "From Ubuntu-Box, failed: the disk is full"
        );
    }

    #[test]
    fn buttons_follow_the_state() {
        let rows = mockup();
        assert_eq!(
            button(&rows[0], false),
            Some(("Show in folder", TransferAction::ShowInFolder(2)))
        );
        assert_eq!(
            button(&rows[1], false),
            Some(("Cancel", TransferAction::Cancel(1)))
        );
        assert_eq!(button(&rows[1], true), None, "already cancelling");
        assert_eq!(
            button(&rows[2], false),
            Some(("Retry", TransferAction::Retry(3)))
        );
        // Only the sender can send again.
        let incoming = view(
            5,
            UBUNTU,
            Direction::Incoming,
            TransferState::Cancelled { done: 1, total: 2 },
        );
        assert_eq!(button(&incoming, false), None);
    }

    #[test]
    fn running_transfers_come_first() {
        let mut page = TransfersPage::default();
        page.set("~/Downloads/JControl".to_owned(), mockup(), 0.0);
        let ids: Vec<u64> = page.transfers.iter().map(|t| t.id).collect();
        assert_eq!(ids, [1, 2, 3]);
    }

    #[test]
    fn speed_and_time_left_come_from_the_reports() {
        let mut page = TransfersPage::default();
        let at = |done| {
            vec![view(
                1,
                UBUNTU,
                Direction::Incoming,
                TransferState::Running {
                    done,
                    total: 10 * GB,
                },
            )]
        };
        page.set(String::new(), at(GB), 10.0);
        assert_eq!(
            page.meta(1, GB, 10 * GB),
            "1 of 10 GB",
            "one sample: no speed"
        );
        page.set(String::new(), at(GB + 918_000_000), 11.0);
        assert_eq!(
            page.meta(1, GB + 918_000_000, 10 * GB),
            "1.9 of 10 GB, 918 MB/s, 9 s left"
        );
        // A repeated report at the same time keeps the speed.
        page.set(String::new(), at(GB + 918_000_000), 11.0);
        assert!(page.rates[&1].bps.is_some());
        // Once it stops running, its speed is forgotten.
        page.set(String::new(), Vec::new(), 12.0);
        assert!(page.rates.is_empty());
    }

    #[test]
    fn the_ring_counts_only_running_transfers() {
        let mut page = TransfersPage::default();
        page.set(String::new(), mockup(), 0.0);
        assert_eq!(page.ring(), Some(0.61));
        page.set(String::new(), vec![mockup().remove(0)], 1.0);
        assert_eq!(page.ring(), None);
    }

    #[test]
    fn cancel_is_sent_once_and_shows_until_the_core_agrees() {
        let mut page = TransfersPage::default();
        page.set(String::new(), mockup(), 0.0);
        page.press(TransferAction::Cancel(1));
        page.press(TransferAction::Cancel(1));
        assert_eq!(page.actions, [TransferAction::Cancel(1)]);
        assert_eq!(page.meta(1, 0, 10 * GB), "Cancelling…");
        let mut rows = mockup();
        rows[1].state = TransferState::Cancelled {
            done: 6_100_000_000,
            total: 10 * GB,
        };
        page.set(String::new(), rows, 1.0);
        assert!(page.cancelling.is_empty());
    }

    #[test]
    fn actions_are_taken_once() {
        let ctx = Context::default();
        let mut page = TransfersPage::default();
        page.press(TransferAction::ChangeFolder);
        page.press(TransferAction::Retry(3));
        store(&ctx, page);
        assert_eq!(
            take_actions(&ctx),
            [TransferAction::ChangeFolder, TransferAction::Retry(3)]
        );
        assert!(take_actions(&ctx).is_empty());
    }

    #[test]
    fn rows_take_their_pcs_colours() {
        let state = paired_state();
        let colours = peer_colours(&state);
        let all = state.paired_colours();
        assert_eq!(colours[&OFFICE], all[0]);
        assert_eq!(colours[&UBUNTU], all[1]);
    }

    #[test]
    fn falls_back_to_the_placeholder_until_the_core_sends_the_folder() {
        let ctx = Context::default();
        theme::install(&ctx);
        let mut state = ShellState {
            page: Page::Transfers,
            ..ShellState::default()
        };
        let mut shown = true;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            shown = show(ui, &crate::ui::theme::palette::LIGHT, &mut state);
        });
        out.textures_delta.clear();
        assert!(!shown);
    }

    /// Lays the page out with the mockup's transfers and with none, light and dark.
    #[test]
    fn lays_out_in_both_themes() {
        let ctx = Context::default();
        theme::install(&ctx);
        let mut state = paired_state();
        state.page = Page::Transfers;
        for rows in [mockup(), Vec::new()] {
            let mut page = TransfersPage::default();
            page.set("C:\\Users\\jeff\\Downloads\\JControl".to_owned(), rows, 0.0);
            store(&ctx, page);
            for appearance in [Appearance::Light, Appearance::Dark] {
                theme::apply(&ctx, appearance);
                let mut shown = false;
                let mut out = ctx.run_ui(Default::default(), |ui| {
                    let pal = Palette::of(ui.ctx().theme());
                    shown = show(ui, pal, &mut state);
                });
                out.textures_delta.clear();
                assert!(shown);
                assert!(!out.shapes.is_empty());
            }
        }
        assert!(take_actions(&ctx).is_empty(), "nothing pressed");
    }
}
