//! The MCP page and the agent pairing prompt (ADR-0017), as in the approved mockup's "MCP
//! tab" and "Agent asks to pair" screens (design/gui-decisions.md, decision 9).
//!
//! The page has the "Allow agents to control this PC" switch; under it, dimmed until it is
//! on, what agents may do here (screenshots, mouse, keyboard, pasting text and receiving
//! files (ADR-0019)), then where agents may connect from ("Agents on my other PCs" and
//! "Agents from other machines on my network", ADR-0024),
//! the paired agents with Remove and its confirm, the Agent pairing switch, which turns
//! itself off after two minutes or once an agent pairs, and the latest activity log entries.
//! The screenshot switch says that a screenshot may leave the LAN through the agent's own
//! AI provider, and so does the prompt.
//!
//! Like the Transfers page, the page keeps its state in the window's memory: the wiring
//! hands it what the core says with [`apply`] and takes what the user pressed with
//! [`take_actions`]. [`show_prompt`] draws the agent pairing prompt over the window.
//!
//! The paired agents also show on Pairing ([`show_agent_list`], the same list with Remove)
//! and on Layout ([`paired_agents`], badges under the PC each runs on), as the maintainer
//! picked from design/agents-on-pairing-layout/ (Pairing from option A, Layout from B).

use std::time::{Duration, Instant};

use eframe::egui::{
    Align, Align2, Color32, Context, CornerRadius, FontId, Frame, Id, Label, Layout, Margin, Modal,
    Painter, Rect, RichText, Sense, Stroke, Ui, vec2,
};
use jc_core::settings::Fingerprint;

use crate::ui::shell::link::ShownFingerprint;
use crate::ui::theme::colour::format_fingerprint;
use crate::ui::theme::fonts::{Weight, figtree, mono};
use crate::ui::theme::widgets::{
    Pill, card, colour_squares, empty_note, fingerprint, page_header, pill_button, row_separator,
    switch,
};
use crate::ui::theme::{Icon, Palette, icons};

/// How long Agent pairing stays on, unless an agent pairs first (ADR-0017).
pub(crate) const AGENT_PAIRING_FOR: Duration = Duration::from_secs(2 * 60);

/// How many log entries the page lists; older ones are in the log file.
pub(crate) const LOG_SHOWN: usize = 8;

/// The prompt's width, as the PC approve prompt's.
const PROMPT_WIDTH: f32 = 380.0;

/// The dimming of the sections under the main switch while it is off, as in the mockup.
const OFF_OPACITY: f32 = 0.45;

/// This PC's agent switches (ADR-0017): every one is off on install.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Switches {
    /// "Allow agents to control this PC".
    pub allowed: bool,
    /// Agents may take screenshots.
    pub screenshots: bool,
    /// Agents may move and click the mouse.
    pub mouse: bool,
    /// Agents may type and press keys.
    pub keyboard: bool,
    /// Agents paired on another of the user's PCs may reach this one.
    pub other_pcs: bool,
    /// Agents may put text on the clipboard (ADR-0019).
    pub clipboard: bool,
    /// Agents may send files into the landing folder (ADR-0019).
    pub files: bool,
    /// Agents on another machine on the LAN, not one of the user's PCs, may connect (ADR-0024).
    pub network: bool,
}

/// A paired agent, as the page lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentView {
    /// Its key's fingerprint, which names it in [`McpAction::Remove`].
    pub id: Fingerprint,
    /// The name it gave, such as "Claude Desktop".
    pub name: String,
    /// The PC it runs on.
    pub host: String,
    /// That PC's fingerprint, which picks its colour.
    pub host_id: Fingerprint,
    /// That PC's colour, which the shell fills in from `host_id`.
    pub host_colour: Color32,
    /// Its fingerprint, as the agent itself prints it.
    pub fingerprint: ShownFingerprint,
    /// How long ago it last acted on this PC; `None` if it never has.
    pub last_used: Option<Duration>,
    /// A network agent's machine address (ADR-0024); `None` for an agent on one of the PCs.
    pub address: Option<String>,
}

/// One activity log entry, as the page lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LogLine {
    /// The local time, such as "17:52:08".
    pub time: String,
    /// The agent's name.
    pub agent: String,
    /// What it did or was refused, such as "Screenshot of Main-PC 1".
    pub action: String,
}

/// An agent asking to pair: the agent pairing prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentPrompt {
    /// Names the prompt in [`McpAction::Answer`].
    pub prompt: u64,
    /// The agent's key fingerprint.
    pub id: Fingerprint,
    /// The name it gave.
    pub name: String,
    /// The PC it runs on.
    pub host: String,
    /// That PC's fingerprint, which picks its colour.
    pub host_id: Fingerprint,
    /// That PC's colour, which the shell fills in from `host_id`.
    pub host_colour: Color32,
    /// Its fingerprint, which the agent also prints.
    pub fingerprint: ShownFingerprint,
    /// The program that started the agent and who signed it, such as "Claude.exe, signed by
    /// Anthropic, PBC" (M9-9); `None` leaves the line out.
    pub launcher: Option<String>,
    /// A network agent's machine address (ADR-0024): the prompt then says the machine isn't
    /// one of the user's PCs. `None` for an agent on one of the PCs.
    pub address: Option<String>,
}

/// What the core tells the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum McpUpdate {
    /// This PC's switches, as saved.
    Switches(Switches),
    /// Every paired agent.
    Agents(Vec<AgentView>),
    /// Agent pairing is on for this long, or off with `None`.
    AgentPairing(Option<Duration>),
    /// The latest log entries, newest first.
    Log(Vec<LogLine>),
    /// An agent asks to pair.
    Prompt(AgentPrompt),
    /// An agent's ask has gone: it gave up, or Agent pairing turned off.
    PromptWithdrawn(u64),
}

/// What the user pressed on the page or the prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum McpAction {
    /// A switch changed: the switches as they now are.
    SetSwitches(Switches),
    /// The Agent pairing switch.
    SetAgentPairing(bool),
    /// Remove, confirmed: the agent is removed on every PC.
    Remove(Fingerprint),
    /// Approve or Decline on the prompt.
    Answer {
        /// The prompt answered.
        prompt: u64,
        /// Approve.
        approve: bool,
    },
    /// "Open log folder".
    OpenLogFolder,
}

/// What the prompt shows once it is answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PromptResult {
    /// "Paired with <name>".
    Paired(String),
    /// "Declined".
    Declined,
}

/// What [`show_prompt`] asks of the shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromptOutcome {
    /// Nothing.
    None,
    /// "Open MCP" on the result: show the MCP page.
    OpenPage,
}

/// The page's state.
#[derive(Debug, Clone, Default)]
pub(crate) struct McpPage {
    /// Whether the core has sent the switches yet; until then the shell shows its
    /// placeholder.
    pub known: bool,
    /// The switches.
    pub switches: Switches,
    /// The paired agents.
    pub agents: Vec<AgentView>,
    /// When Agent pairing turns off; `None` while it is off.
    pub pairing_until: Option<Instant>,
    /// The latest log entries, newest first.
    pub log: Vec<LogLine>,
    /// The agent whose Remove waits for its confirm.
    pub removing: Option<Fingerprint>,
    /// Open prompts, oldest first; the window shows the first.
    pub prompts: Vec<AgentPrompt>,
    /// The answered prompt's result, shown until closed.
    pub result: Option<PromptResult>,
    /// What the user pressed, for the wiring.
    pub actions: Vec<McpAction>,
}

impl McpPage {
    /// Takes an update from the core at `now`. Returns `true` when the window should come up:
    /// a new prompt, which shows in the window, as a PC's does.
    pub(crate) fn apply(&mut self, update: McpUpdate, now: Instant) -> bool {
        match update {
            McpUpdate::Switches(s) => {
                self.known = true;
                self.switches = s;
            }
            McpUpdate::Agents(list) => {
                if let Some(id) = self.removing
                    && !list.iter().any(|a| a.id == id)
                {
                    self.removing = None;
                }
                self.agents = list;
            }
            McpUpdate::AgentPairing(left) => {
                self.pairing_until = left.and_then(|d| now.checked_add(d));
            }
            McpUpdate::Log(mut lines) => {
                lines.truncate(LOG_SHOWN);
                self.log = lines;
            }
            McpUpdate::Prompt(prompt) => {
                if !self.prompts.iter().any(|p| p.prompt == prompt.prompt) {
                    self.prompts.push(prompt);
                }
                return true;
            }
            McpUpdate::PromptWithdrawn(id) => self.prompts.retain(|p| p.prompt != id),
        }
        false
    }

    /// How long Agent pairing has left at `now`; `None` once it is off.
    pub(crate) fn pairing_left(&self, now: Instant) -> Option<Duration> {
        self.pairing_until
            .map(|until| until.saturating_duration_since(now))
            .filter(|left| !left.is_zero())
    }

    /// A switch changed.
    pub(crate) fn set_switches(&mut self, switches: Switches) {
        if switches != self.switches {
            self.switches = switches;
            self.actions.push(McpAction::SetSwitches(switches));
        }
    }

    /// The Agent pairing switch.
    pub(crate) fn set_agent_pairing(&mut self, on: bool, now: Instant) {
        self.pairing_until = if on {
            now.checked_add(AGENT_PAIRING_FOR)
        } else {
            None
        };
        self.actions.push(McpAction::SetAgentPairing(on));
    }

    /// Remove on an agent: ask to confirm first.
    pub(crate) fn ask_remove(&mut self, id: Fingerprint) {
        self.removing = Some(id);
    }

    /// Cancel on the confirm.
    pub(crate) fn cancel_remove(&mut self) {
        self.removing = None;
    }

    /// Remove on the confirm.
    pub(crate) fn confirm_remove(&mut self) {
        if let Some(id) = self.removing.take() {
            self.actions.push(McpAction::Remove(id));
        }
    }

    /// Approve or Decline on the prompt on screen. Approving turns Agent pairing off here at
    /// once, as the core does once an agent pairs.
    pub(crate) fn answer(&mut self, prompt: u64, approve: bool) {
        let Some(at) = self.prompts.iter().position(|p| p.prompt == prompt) else {
            return;
        };
        let asked = self.prompts.remove(at);
        self.result = Some(if approve {
            self.pairing_until = None;
            PromptResult::Paired(asked.name)
        } else {
            PromptResult::Declined
        });
        self.actions.push(McpAction::Answer { prompt, approve });
    }

    /// Close on the result.
    pub(crate) fn close_result(&mut self) {
        self.result = None;
    }
}

/// "Last used 4 min ago", "Last used yesterday", "Not used yet".
pub(crate) fn last_used(ago: Option<Duration>) -> String {
    let Some(ago) = ago else {
        return String::from("Not used yet");
    };
    let mins = ago.as_secs() / 60;
    match mins {
        0 => String::from("Last used just now"),
        m if m < 60 => format!("Last used {m} min ago"),
        m if m < 24 * 60 => format!("Last used {} h ago", m / 60),
        m if m < 48 * 60 => String::from("Last used yesterday"),
        m => format!("Last used {} days ago", m / (24 * 60)),
    }
}

/// "1:59": minutes and seconds left, rounded up.
pub(crate) fn countdown(left: Duration) -> String {
    let s = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    format!("{}:{:02}", s / 60, s % 60)
}

/// Where the page keeps its state in the window's memory.
fn key() -> Id {
    Id::unique("jcontrol.mcp_page")
}

fn load(ctx: &Context) -> McpPage {
    ctx.data_mut(|d| d.get_temp::<McpPage>(key()))
        .unwrap_or_default()
}

fn store(ctx: &Context, page: McpPage) {
    ctx.data_mut(|d| d.insert_temp(key(), page));
}

/// Hands the page an update from the core and redraws. Returns `true` when the window should
/// come up, for a new prompt.
pub(crate) fn apply(ctx: &Context, update: McpUpdate) -> bool {
    let mut page = load(ctx);
    let show = page.apply(update, Instant::now());
    store(ctx, page);
    ctx.request_repaint();
    show
}

/// What the user pressed since the last call, oldest first.
pub(crate) fn take_actions(ctx: &Context) -> Vec<McpAction> {
    let mut page = load(ctx);
    let actions = std::mem::take(&mut page.actions);
    store(ctx, page);
    actions
}

/// The paired agents, as the core last sent them.
pub(crate) fn paired_agents(ctx: &Context) -> Vec<AgentView> {
    load(ctx).agents
}

/// Draws the paired agents' card as this page has it, Remove and its confirm included but
/// not Agent pairing, for the Pairing page. Draws nothing and returns `false` while no agent
/// is paired.
pub(crate) fn show_agent_list(ui: &mut Ui, pal: &Palette) -> bool {
    let ctx = ui.ctx().clone();
    let mut page = load(&ctx);
    if page.agents.is_empty() {
        return false;
    }
    match card(ui, pal, |ui| agents(ui, pal, &page)) {
        Some(Pressed::Remove(id)) => page.ask_remove(id),
        Some(Pressed::CancelRemove) => page.cancel_remove(),
        Some(Pressed::ConfirmRemove) => page.confirm_remove(),
        _ => {}
    }
    store(&ctx, page);
    true
}

/// What a press on the page asks for.
enum Pressed {
    Switches(Switches),
    Pairing(bool),
    Remove(Fingerprint),
    CancelRemove,
    ConfirmRemove,
    OpenLog,
}

/// Draws the page; `false` until the core sent the switches, leaving it to the placeholder.
pub(crate) fn show(ui: &mut Ui, pal: &Palette) -> bool {
    let ctx = ui.ctx().clone();
    let mut page = load(&ctx);
    if !page.known {
        return false;
    }
    let now = Instant::now();
    let pressed = draw(ui, pal, &page, now);
    match pressed {
        Some(Pressed::Switches(s)) => page.set_switches(s),
        Some(Pressed::Pairing(on)) => page.set_agent_pairing(on, now),
        Some(Pressed::Remove(id)) => page.ask_remove(id),
        Some(Pressed::CancelRemove) => page.cancel_remove(),
        Some(Pressed::ConfirmRemove) => page.confirm_remove(),
        Some(Pressed::OpenLog) => page.actions.push(McpAction::OpenLogFolder),
        None => {}
    }
    if page.pairing_left(now).is_some() {
        // The countdown ticks.
        ctx.request_repaint_after(Duration::from_millis(250));
    }
    store(&ctx, page);
    true
}

/// Switch rows with separators between them; true if one changed.
fn switch_rows<const N: usize>(
    ui: &mut Ui,
    pal: &Palette,
    rows: [(&str, &str, &mut bool); N],
) -> bool {
    let mut changed = false;
    for (i, (key, value, on)) in rows.into_iter().enumerate() {
        if i > 0 {
            row_separator(ui, pal);
        }
        changed |= switch_row(ui, pal, key, value, on);
    }
    changed
}

fn draw(ui: &mut Ui, pal: &Palette, page: &McpPage, now: Instant) -> Option<Pressed> {
    let mut pressed = None;
    let mut s = page.switches;
    page_header(
        ui,
        pal,
        "MCP",
        "Let AI agents on your PCs or your network take screenshots, use the mouse and keyboard, \
         paste and send files, through the Model Context Protocol. Off unless you turn it on.",
    );
    card(ui, pal, |ui| {
        let note = if s.allowed && s.network {
            "On. Only agents you approved can connect, from your own PCs or your network."
        } else if s.allowed {
            "On. Only agents you approved can connect, and only from your own PCs."
        } else {
            "Off. No agent can see or touch this PC."
        };
        if switch_row(
            ui,
            pal,
            "Allow agents to control this PC",
            note,
            &mut s.allowed,
        ) {
            pressed = Some(Pressed::Switches(s));
        }
    });
    let allowed = page.switches.allowed;
    ui.scope(|ui| {
        if !allowed {
            ui.multiply_opacity(OFF_OPACITY);
            ui.disable();
        }
        section(
            ui,
            pal,
            "What agents may do here",
            "Applies to every paired agent. Each one is off until you turn it on.",
        );
        card(ui, pal, |ui| {
            let rows: [(&str, &str, &mut bool); 5] = [
                (
                    "Take screenshots",
                    "A still image of one monitor, only when the agent asks. Never a live \
                     stream. It may leave your network through the agent's AI provider.",
                    &mut s.screenshots,
                ),
                (
                    "Move and click the mouse",
                    "Your own mouse always wins: move it and the agent stops.",
                    &mut s.mouse,
                ),
                (
                    "Type and press keys",
                    "Can't reach the Windows sign-in or admin prompts.",
                    &mut s.keyboard,
                ),
                (
                    "Paste text",
                    "Puts text on this PC's clipboard, replacing what you copied, for the agent \
                     to paste.",
                    &mut s.clipboard,
                ),
                (
                    "Receive files",
                    "Files the agent sends land in your transfers folder, never replacing one \
                     there, and show on Transfers.",
                    &mut s.files,
                ),
            ];
            if switch_rows(ui, pal, rows) {
                pressed = Some(Pressed::Switches(s));
            }
        });
        section(
            ui,
            pal,
            "Where agents may connect from",
            "An agent on this PC can always connect. Each one asks to pair first.",
        );
        card(ui, pal, |ui| {
            let rows = [
                (
                    "Agents on my other PCs",
                    "Agents paired on a paired PC can reach this one too, over the encrypted \
                     link",
                    &mut s.other_pcs,
                ),
                (
                    "Agents from other machines on my network",
                    "A machine that isn't one of your PCs, such as a home server, over the same \
                     encrypted link",
                    &mut s.network,
                ),
            ];
            if switch_rows(ui, pal, rows) {
                pressed = Some(Pressed::Switches(s));
            }
        });
        section(
            ui,
            pal,
            "Paired agents",
            "Approved once, like a PC. Removing one here removes it everywhere. Approval keeps \
             out other people and other PCs, not programs already running as you.",
        );
        card(ui, pal, |ui| {
            if let Some(p) = agents(ui, pal, page) {
                pressed = Some(p);
            }
            row_separator(ui, pal);
            let left = page.pairing_left(now);
            let mut on = left.is_some();
            // The time left shows once, in the box below, so the note never changes width.
            let note = if left.is_some() {
                "On for two minutes, or until an agent pairs."
            } else {
                "Turn on, then start the agent so it can ask to pair"
            };
            if switch_row(ui, pal, "Agent pairing", note, &mut on) {
                pressed = Some(Pressed::Pairing(on));
            }
            if let Some(left) = left {
                waiting(ui, pal, left);
            }
        });
        section(
            ui,
            pal,
            "Activity",
            "Every action an agent took on this PC. Kept on this PC only; screenshots aren't \
             saved, and typed text isn't recorded.",
        );
        card(ui, pal, |ui| {
            log(ui, pal, &page.log);
            row_separator(ui, pal);
            if log_footer(ui, pal) {
                pressed = Some(Pressed::OpenLog);
            }
        });
    });
    pressed
}

/// A row with a switch on the right; `true` when the user flipped it.
fn switch_row(ui: &mut Ui, pal: &Palette, key: &str, value: &str, on: &mut bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let text_width = (ui.available_width() - 46.0 - 16.0).max(0.0);
        ui.allocate_ui_with_layout(vec2(text_width, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_max_width(text_width);
            ui.add(Label::new(
                RichText::new(key)
                    .font(figtree(14.0, Weight::Medium))
                    .color(pal.text),
            ));
            ui.add_space(2.0);
            ui.add(
                Label::new(
                    RichText::new(value)
                        .font(figtree(12.5, Weight::Regular))
                        .color(pal.text2),
                )
                .wrap(),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            changed = switch(ui, pal, on).changed();
        });
    });
    changed
}

/// A section's heading and the line under it, between cards.
fn section(ui: &mut Ui, pal: &Palette, title: &str, sub: &str) {
    ui.add_space(8.0);
    ui.add(Label::new(
        RichText::new(title)
            .font(figtree(15.0, Weight::ExtraBold))
            .color(pal.text),
    ));
    ui.add_space(4.0);
    ui.add(
        Label::new(
            RichText::new(sub)
                .font(figtree(13.5, Weight::Regular))
                .color(pal.text2),
        )
        .wrap(),
    );
    ui.add_space(12.0);
}

/// The paired agents, each with Remove, or its confirm in its place.
fn agents(ui: &mut Ui, pal: &Palette, page: &McpPage) -> Option<Pressed> {
    if page.agents.is_empty() {
        empty_note(ui, pal, "No agents paired. Turn on Agent pairing below.");
        return None;
    }
    let mut pressed = None;
    for (i, agent) in page.agents.iter().enumerate() {
        if i > 0 {
            row_separator(ui, pal);
        }
        if page.removing == Some(agent.id) {
            ui.add(
                Label::new(
                    RichText::new(format!(
                        "Remove {}? It can't act on any of your PCs until it pairs again.",
                        agent.name
                    ))
                    .font(figtree(14.0, Weight::Medium))
                    .color(pal.text),
                )
                .wrap(),
            );
            ui.add_space(10.0);
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), ui.spacing().interact_size.y + 16.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if pill_button(ui, pal, "Remove", Pill::DangerPrimary).clicked() {
                        pressed = Some(Pressed::ConfirmRemove);
                    }
                    if pill_button(ui, pal, "Cancel", Pill::Plain).clicked() {
                        pressed = Some(Pressed::CancelRemove);
                    }
                },
            );
            continue;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            agent_avatar(ui, pal, 34.0);
            ui.vertical(|ui| {
                ui.add(Label::new(
                    RichText::new(&agent.name)
                        .font(figtree(14.0, Weight::Medium))
                        .color(pal.text),
                ));
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    host_square(ui, agent.host_colour);
                    let on = match &agent.address {
                        Some(address) => format!("on {} · {address}", agent.host),
                        None => format!("on {}", agent.host),
                    };
                    small(ui, pal, &on);
                    ui.add_space(6.0);
                    fingerprint(ui, pal, agent.fingerprint, 12.5);
                    ui.add_space(6.0);
                    small(ui, pal, &last_used(agent.last_used));
                });
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if pill_button(ui, pal, "Remove", Pill::Danger).clicked() {
                    pressed = Some(Pressed::Remove(agent.id));
                }
            });
        });
    }
    pressed
}

/// The command an agent's MCP settings run.
const MCP_COMMAND: &str = "jcontrol mcp";

/// The countdown's font: Geist Mono, so every digit is as wide as the next and the time left
/// keeps one width as it ticks.
fn timer_font() -> FontId {
    mono(12.5)
}

/// The tinted box while Agent pairing is on: the time left, then the two steps, with the
/// command on a field of its own and a Copy button.
fn waiting(ui: &mut Ui, pal: &Palette, left: Duration) {
    ui.add_space(10.0);
    Frame::new()
        .fill(pal.tint)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(Label::new(
                    RichText::new("Waiting for an agent to ask")
                        .font(figtree(14.0, Weight::SemiBold))
                        .color(pal.text),
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    time_left(ui, pal, left);
                });
            });
            ui.add_space(10.0);
            step(
                ui,
                pal,
                "1",
                "In your agent's MCP settings, add this command:",
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                // Under the step's text, past its number.
                ui.add_space(26.0);
                command_field(ui, pal);
            });
            ui.add_space(8.0);
            step(ui, pal, "2", "Start the agent. You'll approve it here.");
        });
}

/// "1:43 left" on a pill in the window colour, in fixed-width digits.
fn time_left(ui: &mut Ui, pal: &Palette, left: Duration) {
    let galley = ui.painter().layout_no_wrap(
        format!("{} left", countdown(left)),
        timer_font(),
        pal.accent,
    );
    let size = galley.size() + vec2(20.0, 8.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(radius(size.y / 2.0)), pal.bg);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, pal.accent);
}

/// One numbered step: the number on an accent dot, then the text.
fn step(ui: &mut Ui, pal: &Palette, number: &str, text: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 9.0, pal.accent);
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            number,
            figtree(11.5, Weight::ExtraBold),
            pal.on_accent,
        );
        ui.add(
            Label::new(
                RichText::new(text)
                    .font(figtree(13.5, Weight::Regular))
                    .color(pal.text),
            )
            .wrap(),
        );
    });
}

/// The command on a field of its own, never wrapped, with Copy on the right.
fn command_field(ui: &mut Ui, pal: &Palette) {
    Frame::new()
        .fill(pal.bg)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin {
            left: 12,
            right: 6,
            top: 6,
            bottom: 6,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                // As tall as the Copy pill, so the command sits centred beside it.
                ui.set_min_height(33.0);
                ui.add(
                    Label::new(RichText::new(MCP_COMMAND).font(mono(13.5)).color(pal.text))
                        .extend(),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if pill_button(ui, pal, "Copy", Pill::Plain).clicked() {
                        ui.ctx().copy_text(MCP_COMMAND.to_owned());
                    }
                });
            });
        });
}

/// The latest log entries: time, agent, action.
/// The gap between the log's columns.
const LOG_GAP: f32 = 14.0;
/// The widest share of the card the agent column takes; a longer name is cut short.
const LOG_AGENT_SHARE: f32 = 0.3;

/// The latest log entries: the time, the agent, and what it did. The time and agent keep one
/// line each, with a long agent name cut short (the full name shows on hover), and the action
/// takes the rest of the width, wrapping under itself, so no row runs past the card.
fn log(ui: &mut Ui, pal: &Palette, lines: &[LogLine]) {
    if lines.is_empty() {
        empty_note(ui, pal, "No agent has acted on this PC yet.");
        return;
    }
    let width = ui.available_width();
    let widest = |text: fn(&LogLine) -> &str, font: FontId| {
        lines
            .iter()
            .map(|l| {
                ui.painter()
                    .layout_no_wrap(text(l).to_owned(), font.clone(), pal.text)
                    .size()
                    .x
            })
            .fold(0.0_f32, f32::max)
            .ceil()
    };
    let time_w = widest(|l| &l.time, mono(12.0));
    let agent_w = widest(|l| &l.agent, figtree(13.0, Weight::SemiBold))
        .min((width * LOG_AGENT_SHARE).floor());
    let action_w = (width - time_w - agent_w - 2.0 * LOG_GAP).max(0.0);
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            ui.add_space(6.0);
        }
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = LOG_GAP;
            log_cell(ui, time_w, |ui| {
                // The mono digits sit a little lower, on the same baseline as the text.
                ui.add_space(1.0);
                ui.add(Label::new(
                    RichText::new(&line.time).font(mono(12.0)).color(pal.text2),
                ));
            });
            log_cell(ui, agent_w, |ui| {
                ui.add(
                    Label::new(
                        RichText::new(&line.agent)
                            .font(figtree(13.0, Weight::SemiBold))
                            .color(pal.text),
                    )
                    .truncate(),
                );
            });
            log_cell(ui, action_w, |ui| {
                let label = Label::new(
                    RichText::new(&line.action)
                        .font(figtree(13.0, Weight::Regular))
                        .color(pal.text2),
                );
                ui.add(label.wrap());
            });
        });
    }
}

/// One column of a log row, exactly `width` wide.
fn log_cell(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        add(ui);
    });
}

/// The line under the log, with Open log folder on the right; the line wraps before it
/// pushes the button out of the card. `true` when the button was pressed.
fn log_footer(ui: &mut Ui, pal: &Palette) -> bool {
    const BUTTON: &str = "Open log folder";
    let button_w = ui
        .painter()
        .layout_no_wrap(BUTTON.to_owned(), figtree(13.5, Weight::SemiBold), pal.text)
        .size()
        .x
        + 32.0;
    let mut pressed = false;
    ui.horizontal(|ui| {
        let text_w = (ui.available_width() - button_w - 16.0).max(0.0);
        log_cell(ui, text_w, |ui| {
            ui.add(
                Label::new(
                    RichText::new("Older entries are in the log file, kept for 30 days")
                        .font(figtree(12.5, Weight::Regular))
                        .color(pal.text2),
                )
                .wrap(),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            pressed = pill_button(ui, pal, BUTTON, Pill::Plain).clicked();
        });
    });
    pressed
}

fn small(ui: &mut Ui, pal: &Palette, text: &str) {
    ui.add(Label::new(
        RichText::new(text)
            .font(figtree(12.5, Weight::Regular))
            .color(pal.text2),
    ));
}

/// The small square in the colour of the PC an agent runs on.
fn host_square(ui: &mut Ui, colour: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(3), colour);
}

/// An agent's avatar: a rounded square in the text colour with the agent icon in the window
/// colour, so it reads apart from the PCs' coloured ones.
pub(crate) fn agent_avatar(ui: &mut Ui, pal: &Palette, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    if ui.is_rect_visible(rect) {
        let r = (size * 12.0 / 34.0).round().clamp(0.0, 255.0) as u8;
        ui.painter()
            .rect_filled(rect, CornerRadius::same(r), pal.text);
        let icon = Rect::from_center_size(rect.center(), vec2(size * 0.53, size * 0.53));
        paint_agent_icon(ui.painter(), icon, pal.bg);
    }
}

/// The agent icon, a robot head, drawn to fill `rect` (square) in `colour`.
pub(crate) fn paint_agent_icon(painter: &Painter, rect: Rect, colour: Color32) {
    icons::paint(painter, rect, Icon::Agent, colour);
}

/// What a button on the prompt did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PromptPressed {
    Approve(u64),
    Decline(u64),
    Close,
    Open,
}

/// Draws the agent pairing prompt over the window if one is open: the oldest unanswered ask,
/// else the last answer's result. Like the PC prompt, it closes only on a button.
pub(crate) fn show_prompt(ctx: &Context, pal: &Palette) -> PromptOutcome {
    let mut page = load(ctx);
    let pressed = if let Some(prompt) = page.prompts.first() {
        let caps = page.switches;
        modal(ctx, pal, |ui| prompt_body(ui, pal, prompt, caps))
    } else if let Some(result) = page.result.clone() {
        modal(ctx, pal, |ui| result_body(ui, pal, &result))
    } else {
        return PromptOutcome::None;
    };
    let mut outcome = PromptOutcome::None;
    match pressed {
        Some(PromptPressed::Approve(id)) => page.answer(id, true),
        Some(PromptPressed::Decline(id)) => page.answer(id, false),
        Some(PromptPressed::Close) => page.close_result(),
        Some(PromptPressed::Open) => {
            page.close_result();
            outcome = PromptOutcome::OpenPage;
        }
        None => {}
    }
    store(ctx, page);
    outcome
}

fn prompt_body(
    ui: &mut Ui,
    pal: &Palette,
    prompt: &AgentPrompt,
    caps: Switches,
) -> Option<PromptPressed> {
    agent_avatar(ui, pal, 56.0);
    ui.add_space(12.0);
    title(
        ui,
        pal,
        &format!("{} wants to control your PCs", prompt.name),
    );
    ui.horizontal(|ui| {
        // Centred: the line's width is known only once laid out, so measure it first.
        let host = match &prompt.address {
            Some(address) => format!("{} · {address}", prompt.host),
            None => prompt.host.clone(),
        };
        let text = format!("An MCP agent running on {host}");
        let galley =
            ui.painter()
                .layout_no_wrap(text.clone(), figtree(13.5, Weight::Regular), pal.text2);
        let width = galley.size().x + 10.0 + 6.0;
        ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add(Label::new(
            RichText::new("An MCP agent running on")
                .font(figtree(13.5, Weight::Regular))
                .color(pal.text2),
        ));
        host_square(ui, prompt.host_colour);
        ui.add(Label::new(
            RichText::new(&host)
                .font(figtree(13.5, Weight::Regular))
                .color(pal.text2),
        ));
    });
    if prompt.address.is_some() {
        ui.add_space(2.0);
        sub(
            ui,
            pal,
            "Another machine on your network, not one of your PCs",
        );
    } else if let Some(launcher) = &prompt.launcher {
        ui.add_space(2.0);
        sub(ui, pal, &format!("Started by {launcher}"));
    }
    ui.add_space(12.0);
    capability_chips(ui, pal, caps);
    ui.add_space(12.0);
    Frame::new()
        .fill(pal.tint)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                small(ui, pal, "The agent's window shows the same fingerprint");
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    let galley = ui.painter().layout_no_wrap(
                        format_fingerprint(prompt.fingerprint.hex),
                        mono(22.0),
                        pal.text,
                    );
                    let width = galley.size().x + 8.0 + 4.0 * 12.0 + 3.0 * 3.0;
                    ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
                    ui.add(Label::new(
                        RichText::new(format_fingerprint(prompt.fingerprint.hex))
                            .font(mono(22.0))
                            .color(pal.text)
                            .extra_letter_spacing(22.0 * 0.06),
                    ));
                    ui.add_space(8.0);
                    colour_squares(ui, pal, prompt.fingerprint.squares);
                });
            });
        });
    ui.add_space(8.0);
    sub(
        ui,
        pal,
        "Screenshots it takes may leave your network through its AI provider.",
    );
    ui.add_space(18.0);
    let mut pressed = None;
    buttons(ui, |ui| {
        if pill_button(ui, pal, "Decline", Pill::Plain).clicked() {
            pressed = Some(PromptPressed::Decline(prompt.prompt));
        }
        if pill_button(ui, pal, "Approve", Pill::Primary).clicked() {
            pressed = Some(PromptPressed::Approve(prompt.prompt));
        }
    });
    pressed
}

fn result_body(ui: &mut Ui, pal: &Palette, result: &PromptResult) -> Option<PromptPressed> {
    let mut pressed = None;
    match result {
        PromptResult::Paired(name) => {
            agent_avatar(ui, pal, 56.0);
            ui.add_space(12.0);
            title(ui, pal, &format!("Paired with {name}"));
            sub(
                ui,
                pal,
                "Agent pairing is now off. It can do what the MCP page allows, and you'll see a \
                 banner whenever it acts.",
            );
            ui.add_space(18.0);
            buttons(ui, |ui| {
                if pill_button(ui, pal, "Close", Pill::Plain).clicked() {
                    pressed = Some(PromptPressed::Close);
                }
                if pill_button(ui, pal, "Open MCP", Pill::Primary).clicked() {
                    pressed = Some(PromptPressed::Open);
                }
            });
        }
        PromptResult::Declined => {
            title(ui, pal, "Declined");
            sub(
                ui,
                pal,
                "The agent was told no. It can ask again while Agent pairing is on.",
            );
            ui.add_space(18.0);
            buttons(ui, |ui| {
                if pill_button(ui, pal, "Close", Pill::Plain).clicked() {
                    pressed = Some(PromptPressed::Close);
                }
            });
        }
    }
    pressed
}

/// The three abilities as chips, in the accent when this PC allows them.
fn capability_chips(ui: &mut Ui, pal: &Palette, caps: Switches) {
    let chips = [
        ("Screenshots", caps.screenshots),
        ("Mouse", caps.mouse),
        ("Keyboard", caps.keyboard),
    ];
    let font = figtree(12.5, Weight::SemiBold);
    let galleys: Vec<_> = chips
        .iter()
        .map(|&(t, on)| {
            let ink = if on { pal.accent } else { pal.text2 };
            (
                ui.painter().layout_no_wrap(t.to_owned(), font.clone(), ink),
                on,
            )
        })
        .collect();
    let gap = 8.0;
    let width: f32 = galleys.iter().map(|(g, _)| g.size().x + 20.0).sum::<f32>() + gap * 2.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
        for (galley, on) in galleys {
            let size = galley.size() + vec2(20.0, 8.0);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let fill = if on { pal.tint } else { pal.chip };
            let ink = if on { pal.accent } else { pal.text2 };
            ui.painter()
                .rect_filled(rect, CornerRadius::same(radius(size.y / 2.0)), fill);
            ui.painter()
                .galley(rect.center() - galley.size() / 2.0, galley, ink);
        }
    });
}

/// The prompt's card over a dimmed window, centred.
fn modal<R>(ctx: &Context, pal: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    let frame = Frame::new()
        .fill(pal.bg)
        .corner_radius(CornerRadius::same(16))
        .stroke(Stroke::new(1.0, pal.edge))
        .inner_margin(Margin::same(26));
    Modal::new(Id::unique("jcontrol-agent-prompt"))
        .frame(frame)
        .backdrop_color(Color32::from_black_alpha(71))
        .show(ctx, |ui| {
            ui.set_width(PROMPT_WIDTH - 52.0);
            ui.vertical_centered(add).inner
        })
        .inner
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

/// The prompt's buttons, centred, as tall as one button.
fn buttons(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        // Two pills of about 100 points: centre them.
        ui.add_space(((ui.available_width() - 200.0) / 2.0).max(0.0));
        add(ui);
    });
}

fn radius(r: f32) -> u8 {
    r.round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(byte: u8) -> Fingerprint {
        Fingerprint([byte; 32])
    }

    fn shown(hex: [u8; 4]) -> ShownFingerprint {
        ShownFingerprint {
            hex,
            squares: [
                [0xe6, 0x9f, 0x00],
                [0, 0, 0],
                [0x56, 0xb4, 0xe9],
                [0xcc, 0x79, 0xa7],
            ],
        }
    }

    fn agent(byte: u8, name: &str) -> AgentView {
        AgentView {
            id: id(byte),
            name: name.to_owned(),
            host: String::from("Main-PC"),
            host_id: id(1),
            host_colour: Color32::from_rgb(0x0a, 0x5c, 0xff),
            fingerprint: shown([0xc7, 0xa2, 0x19, 0xe4]),
            last_used: Some(Duration::from_secs(4 * 60)),
            address: None,
        }
    }

    fn prompt(n: u64, name: &str) -> AgentPrompt {
        AgentPrompt {
            prompt: n,
            id: id(9),
            name: name.to_owned(),
            host: String::from("Main-PC"),
            host_id: id(1),
            host_colour: Color32::from_rgb(0x0a, 0x5c, 0xff),
            fingerprint: shown([0xe2, 0x18, 0x7c, 0x5b]),
            launcher: None,
            address: None,
        }
    }

    fn sample() -> McpPage {
        let mut page = McpPage::default();
        let now = Instant::now();
        page.apply(
            McpUpdate::Switches(Switches {
                allowed: true,
                screenshots: true,
                mouse: true,
                ..Switches::default()
            }),
            now,
        );
        page.apply(
            McpUpdate::Agents(vec![agent(1, "Claude Desktop"), agent(2, "Claude Code")]),
            now,
        );
        page.apply(
            McpUpdate::Log(vec![LogLine {
                time: String::from("17:52:08"),
                agent: String::from("Claude Desktop"),
                action: String::from("Screenshot of Main-PC 1"),
            }]),
            now,
        );
        page
    }

    #[test]
    fn every_switch_is_off_until_the_core_says_otherwise() {
        let page = McpPage::default();
        assert!(!page.known);
        assert_eq!(page.switches, Switches::default());
        let s = Switches::default();
        assert!(
            !(s.allowed
                || s.screenshots
                || s.mouse
                || s.keyboard
                || s.other_pcs
                || s.clipboard
                || s.files)
        );
    }

    #[test]
    fn a_switch_change_is_sent_once() {
        let mut page = sample();
        let mut s = page.switches;
        s.keyboard = true;
        page.set_switches(s);
        page.set_switches(s);
        assert_eq!(page.actions, vec![McpAction::SetSwitches(s)]);
    }

    #[test]
    fn agent_pairing_turns_itself_off_after_two_minutes() {
        let mut page = sample();
        let now = Instant::now();
        page.set_agent_pairing(true, now);
        assert_eq!(page.actions, vec![McpAction::SetAgentPairing(true)]);
        assert_eq!(page.pairing_left(now), Some(AGENT_PAIRING_FOR));
        let later = now + AGENT_PAIRING_FOR - Duration::from_secs(1);
        assert_eq!(page.pairing_left(later), Some(Duration::from_secs(1)));
        assert_eq!(page.pairing_left(now + AGENT_PAIRING_FOR), None);
        // The core's word wins: it turns pairing off once an agent pairs anywhere.
        page.apply(McpUpdate::AgentPairing(Some(Duration::from_secs(30))), now);
        assert_eq!(page.pairing_left(now), Some(Duration::from_secs(30)));
        page.apply(McpUpdate::AgentPairing(None), now);
        assert_eq!(page.pairing_left(now), None);
    }

    #[test]
    fn approving_an_agent_turns_agent_pairing_off() {
        let mut page = sample();
        let now = Instant::now();
        page.set_agent_pairing(true, now);
        page.actions.clear();
        assert!(page.apply(McpUpdate::Prompt(prompt(7, "Claude Desktop")), now));
        page.answer(7, true);
        assert_eq!(page.pairing_left(now), None);
        assert!(page.prompts.is_empty());
        assert_eq!(
            page.result,
            Some(PromptResult::Paired(String::from("Claude Desktop")))
        );
        assert_eq!(
            page.actions,
            vec![McpAction::Answer {
                prompt: 7,
                approve: true
            }]
        );
    }

    #[test]
    fn declining_leaves_agent_pairing_on() {
        let mut page = sample();
        let now = Instant::now();
        page.set_agent_pairing(true, now);
        page.apply(McpUpdate::Prompt(prompt(7, "Some agent")), now);
        page.answer(7, false);
        assert!(page.pairing_left(now).is_some());
        assert_eq!(page.result, Some(PromptResult::Declined));
    }

    #[test]
    fn a_prompt_shows_once_and_goes_when_withdrawn() {
        let mut page = sample();
        let now = Instant::now();
        page.apply(McpUpdate::Prompt(prompt(7, "A")), now);
        page.apply(McpUpdate::Prompt(prompt(7, "A")), now);
        assert_eq!(page.prompts.len(), 1);
        assert!(!page.apply(McpUpdate::PromptWithdrawn(7), now));
        assert!(page.prompts.is_empty());
        // A late answer to a prompt that has gone does nothing.
        page.answer(7, true);
        assert!(page.actions.is_empty());
        assert_eq!(page.result, None);
    }

    #[test]
    fn remove_asks_to_confirm_first() {
        let mut page = sample();
        page.ask_remove(id(1));
        assert!(page.actions.is_empty());
        page.cancel_remove();
        assert_eq!(page.removing, None);
        page.ask_remove(id(1));
        page.confirm_remove();
        assert_eq!(page.actions, vec![McpAction::Remove(id(1))]);
        assert_eq!(page.removing, None);
    }

    #[test]
    fn a_confirm_goes_once_its_agent_has_gone() {
        let mut page = sample();
        page.ask_remove(id(1));
        page.apply(
            McpUpdate::Agents(vec![agent(2, "Claude Code")]),
            Instant::now(),
        );
        assert_eq!(page.removing, None);
    }

    #[test]
    fn the_log_lists_only_the_latest_entries() {
        let mut page = sample();
        let lines = (0..20)
            .map(|i| LogLine {
                time: format!("17:52:{i:02}"),
                agent: String::from("A"),
                action: String::from("Click"),
            })
            .collect();
        page.apply(McpUpdate::Log(lines), Instant::now());
        assert_eq!(page.log.len(), LOG_SHOWN);
        assert_eq!(page.log[0].time, "17:52:00");
    }

    #[test]
    fn last_used_reads_like_the_mockup() {
        assert_eq!(last_used(None), "Not used yet");
        assert_eq!(
            last_used(Some(Duration::from_secs(20))),
            "Last used just now"
        );
        assert_eq!(
            last_used(Some(Duration::from_secs(4 * 60))),
            "Last used 4 min ago"
        );
        assert_eq!(
            last_used(Some(Duration::from_secs(3 * 3600))),
            "Last used 3 h ago"
        );
        assert_eq!(
            last_used(Some(Duration::from_secs(30 * 3600))),
            "Last used yesterday"
        );
        assert_eq!(
            last_used(Some(Duration::from_secs(5 * 24 * 3600))),
            "Last used 5 days ago"
        );
    }

    #[test]
    fn the_countdown_rounds_up() {
        assert_eq!(countdown(Duration::from_secs(120)), "2:00");
        assert_eq!(countdown(Duration::from_millis(119_001)), "2:00");
        assert_eq!(countdown(Duration::from_millis(59_500)), "1:00");
        assert_eq!(countdown(Duration::from_secs(5)), "0:05");
    }

    /// The countdown keeps one width as it ticks, so the box around it never reflows.
    #[test]
    fn the_countdown_keeps_one_width() {
        let ctx = Context::default();
        crate::ui::theme::install(&ctx);
        // The fonts load at the start of the first frame.
        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        let mut widths = Vec::new();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            for s in 0..=AGENT_PAIRING_FOR.as_secs() {
                let text = format!("{} left", countdown(Duration::from_secs(s)));
                let galley = ui.painter().layout_no_wrap(
                    text,
                    timer_font(),
                    crate::ui::theme::palette::LIGHT.text,
                );
                widths.push(galley.size().x);
            }
        });
        out.textures_delta.clear();
        let first = widths[0];
        assert!(
            widths.iter().all(|&w| (w - first).abs() < 0.01),
            "widths vary: {widths:?}"
        );
    }

    /// A long agent name or action, and the footer, never draw wider than the card.
    #[test]
    fn long_log_lines_stay_inside_the_card() {
        let ctx = Context::default();
        crate::ui::theme::install(&ctx);
        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        let lines = vec![
            LogLine {
                time: String::from("16:41:44"),
                agent: String::from("Claude Desktop on a machine with a very long name"),
                action: String::from(
                    "Listed the monitors of DESKTOP-EH3BKSF (refused: Allow agents to control \
                     this PC)",
                ),
            },
            LogLine {
                time: String::from("16:41:40"),
                agent: String::from("claude-code"),
                action: "x".repeat(400),
            },
        ];
        let pal = &crate::ui::theme::palette::LIGHT;
        let width = 360.0;
        let mut drawn = None;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.allocate_ui_with_layout(vec2(width, 2000.0), Layout::top_down(Align::Min), |ui| {
                ui.set_max_width(width);
                let left = ui.min_rect().left();
                log(ui, pal, &lines);
                row_separator(ui, pal);
                log_footer(ui, pal);
                drawn = Some(ui.min_rect().right() - left);
            });
        });
        out.textures_delta.clear();
        let drawn = drawn.expect("the frame ran");
        assert!(drawn <= width + 0.5, "drew {drawn} wide in {width}");
    }

    /// Runs one frame of the page and the prompt in both themes, as the window does.
    fn frame(ctx: &Context) {
        for pal in [
            &crate::ui::theme::palette::LIGHT,
            &crate::ui::theme::palette::DARK,
        ] {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                assert!(show(ui, pal));
                show_prompt(ui.ctx(), pal);
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    fn the_page_waits_for_the_core() {
        let ctx = Context::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            assert!(!show(ui, &crate::ui::theme::palette::LIGHT));
        });
        out.textures_delta.clear();
    }

    #[test]
    fn the_page_and_prompt_draw_in_every_state() {
        let ctx = Context::default();
        ctx.set_fonts(crate::ui::theme::fonts::definitions());
        store(&ctx, sample());
        frame(&ctx);
        // Off: the sections under the switch are dimmed.
        apply(&ctx, McpUpdate::Switches(Switches::default()));
        frame(&ctx);
        // Agent pairing on, a prompt, a confirm, and no agents or log.
        let mut page = load(&ctx);
        page.set_agent_pairing(true, Instant::now());
        page.ask_remove(id(1));
        store(&ctx, page);
        let mut asked = prompt(3, "Claude Desktop");
        asked.launcher = Some(String::from("Claude.exe, signed by Anthropic, PBC"));
        assert!(apply(&ctx, McpUpdate::Prompt(asked)));
        frame(&ctx);
        apply(&ctx, McpUpdate::Agents(Vec::new()));
        apply(&ctx, McpUpdate::Log(Vec::new()));
        let mut page = load(&ctx);
        page.answer(3, true);
        store(&ctx, page);
        frame(&ctx);
        let mut page = load(&ctx);
        page.result = Some(PromptResult::Declined);
        store(&ctx, page);
        frame(&ctx);
        assert_eq!(
            take_actions(&ctx),
            vec![
                McpAction::SetAgentPairing(true),
                McpAction::Answer {
                    prompt: 3,
                    approve: true
                }
            ]
        );
        assert!(take_actions(&ctx).is_empty());
    }

    #[test]
    fn the_pairing_page_list_shows_only_once_an_agent_is_paired() {
        let ctx = Context::default();
        crate::ui::theme::install(&ctx);
        let draw = |ctx: &Context| {
            let mut drawn = false;
            let mut out = ctx.run_ui(Default::default(), |ui| {
                drawn = show_agent_list(ui, &crate::ui::theme::palette::LIGHT);
            });
            out.textures_delta.clear();
            drawn
        };
        assert!(!draw(&ctx));
        apply(&ctx, McpUpdate::Agents(vec![agent(1, "Claude Desktop")]));
        assert!(draw(&ctx));
        assert_eq!(paired_agents(&ctx), vec![agent(1, "Claude Desktop")]);
        // Its Remove confirm is the MCP page's: the same state, so it shows on both.
        let mut page = load(&ctx);
        page.ask_remove(id(1));
        store(&ctx, page);
        assert!(draw(&ctx));
        assert_eq!(load(&ctx).removing, Some(id(1)));
    }
}
