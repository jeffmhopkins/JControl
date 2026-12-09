//! What the shell remembers between frames, and the rules it follows, with no egui in the
//! way so tests can drive them.

use std::time::{Duration, Instant};

use jc_core::settings::Fingerprint;

use crate::tray::menu::{TrayAction, TrayMenu, TrayPc, UpdateLine};
use crate::ui::banner::Controlling;
use crate::ui::pages::mcp::McpUpdate;
use crate::ui::pages::onboarding::{Answer, Onboarding, OnboardingAction, Prompt};
use crate::ui::theme::{Appearance, Icon, colour::pc_colours};
use crate::update::{UpdateRequest, UpdateStatus};

use super::link::PcKeys;
use super::link::{
    AskOutcome, NearbyPc, PairPrompt, PcSummary, ShellCommand, ShellUpdate, ShownFingerprint,
};

/// How long the discoverable window stays open, shown until the core says otherwise
/// (`jc_discovery::window::DEFAULT_DISCOVERABLE_FOR`).
const DISCOVERABLE_FOR: Duration = Duration::from_secs(5 * 60);

/// Asking a nearby PC to pair, from This PC's Connect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Asking {
    /// The PC asked.
    pub id: Fingerprint,
    /// Its name.
    pub name: String,
    /// Where it stands.
    pub status: AskStatus,
}

/// Where asking a nearby PC stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AskStatus {
    /// Waiting for its user to approve.
    Waiting,
    /// Its user declined.
    Declined,
    /// It failed; the text says why.
    Failed(String),
}

/// What the approve prompt shows once it is answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PromptResult {
    /// "Paired with <name>".
    Paired {
        /// The PC paired.
        id: Fingerprint,
        /// Its name.
        name: String,
    },
    /// "Declined".
    Declined {
        /// The PC declined.
        name: String,
    },
}

/// A page of the window, one per rail item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    /// Pairing: first in the rail until a PC is paired, then second, after Layout.
    Paired,
    /// This PC: name, fingerprint, Appearance, Start at sign-in.
    ThisPc,
    /// The screen layout editor.
    Layout,
    /// File transfers.
    Transfers,
    /// MCP: what AI agents may do on this PC (ADR-0017).
    Mcp,
    /// About: the version, whether a newer one is out, and the repo's links.
    About,
    /// Permissions: the macOS permissions and their System Settings panes, on a Mac only
    /// (M10-13).
    Permissions,
}

impl Page {
    /// The rail, top to bottom, while no PC is paired (design/gui-decisions.md, decision 8:
    /// Paired PCs, now Pairing, first).
    pub(crate) const RAIL: [Page; 6] = [
        Page::Paired,
        Page::ThisPc,
        Page::Layout,
        Page::Transfers,
        Page::Mcp,
        Page::About,
    ];

    /// The rail, top to bottom, once a PC is paired: Layout, Pairing, This PC, then the rest
    /// in their usual order (the maintainer's order, cmsg_01RuSWLNPy6CV1CUKTiLkjjfPpVxZyeCWmuVjJJfDoNAY3).
    pub(crate) const RAIL_PAIRED: [Page; 6] = [
        Page::Layout,
        Page::Paired,
        Page::ThisPc,
        Page::Transfers,
        Page::Mcp,
        Page::About,
    ];

    /// The rail for this PC: [`Page::RAIL_PAIRED`] once a PC is paired, otherwise
    /// [`Page::RAIL`].
    pub(crate) fn rail(paired: bool) -> [Page; 6] {
        if paired {
            Page::RAIL_PAIRED
        } else {
            Page::RAIL
        }
    }

    /// The rail for this PC, with Permissions above About on a Mac (M10-13).
    pub(crate) fn rail_for(paired: bool, mac: bool) -> Vec<Page> {
        let mut pages = Page::rail(paired).to_vec();
        if mac {
            let about = pages.len() - 1;
            pages.insert(about, Page::Permissions);
        }
        pages
    }

    /// The rail label.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Page::Paired => "Pairing",
            Page::ThisPc => "This PC",
            Page::Layout => "Layout",
            Page::Transfers => "Transfers",
            Page::Mcp => "MCP",
            Page::About => "About",
            Page::Permissions => "Permissions",
        }
    }

    /// The rail icon.
    pub(crate) fn icon(self) -> Icon {
        match self {
            Page::Paired => Icon::Link,
            Page::ThisPc => Icon::Pc,
            Page::Layout => Icon::Layout,
            Page::Transfers => Icon::Transfer,
            Page::Mcp => Icon::Agent,
            Page::About => Icon::Info,
            Page::Permissions => Icon::Shield,
        }
    }
}

/// What the window does after an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowEffect {
    /// Nothing.
    None,
    /// Show the window, raised and focused.
    Show,
    /// Hide the window; the tray stays.
    Hide,
    /// Close the window and end the process.
    Quit,
}

/// The shell's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShellState {
    /// The page on screen.
    pub page: Page,
    /// This PC's fingerprint, once the core sent it.
    pub own_fingerprint: Option<ShownFingerprint>,
    /// The paired PCs.
    pub paired: Vec<PcSummary>,
    /// Whether sharing is paused.
    pub paused: bool,
    /// Whether the last copy of files was too large to share (#148).
    pub files_too_large: bool,
    /// Another mouse-sharing app running on this PC, while one is: its card shows.
    pub other_sharing_app: Option<&'static str>,
    /// The Appearance setting.
    pub appearance: Appearance,
    /// Set once the user chose Quit, so the close isn't turned into a hide.
    pub quitting: bool,
    /// The Wayland portal prompts, once the core reported them; `None` off Wayland.
    pub portals: Option<Onboarding>,
    /// The first-start page is on screen, in place of the rail and the pages.
    pub onboarding_open: bool,
    /// This PC's name, as saved.
    pub name: String,
    /// The Name field's text while the user edits it.
    pub name_edit: String,
    /// When the discoverable window shuts; `None` while it is shut.
    pub discoverable_until: Option<Instant>,
    /// The discoverable PCs nearby.
    pub nearby: Vec<NearbyPc>,
    /// Asking a nearby PC to pair, while it is under way or after it failed.
    pub asking: Option<Asking>,
    /// Open approve prompts, oldest first; the window shows the first.
    pub prompts: Vec<PairPrompt>,
    /// The answered prompt's result, shown until closed.
    pub prompt_result: Option<PromptResult>,
    /// The paired PC whose Remove is waiting for its confirm.
    pub removing: Option<Fingerprint>,
    /// Commands the pages gave this frame, for the shell to send.
    pub outbox: Vec<ShellCommand>,
    /// Whether the core has sent the pairings yet.
    pub pairings_known: bool,
    /// The agent in control of this PC, while one is: the banner and border show (M9-6).
    pub agent: Option<Controlling>,
    /// Where an update stands (ADR-0021), copied from the updater every frame.
    pub update: UpdateStatus,
    /// A check or an update the user asked for this frame, for the shell to start.
    pub update_request: Option<UpdateRequest>,
    /// On a Mac, whether Input Monitoring or Accessibility is missing, once read; `None`
    /// elsewhere (M10-13).
    pub permissions_needed: Option<bool>,
    /// Each paired PC's platform and Command and Ctrl switch (M10-13).
    pub keys: Vec<PcKeys>,
}

impl Default for ShellState {
    fn default() -> Self {
        let mut s = ShellState {
            page: Page::ThisPc,
            own_fingerprint: None,
            paired: Vec::new(),
            paused: false,
            files_too_large: false,
            other_sharing_app: None,
            appearance: Appearance::System,
            quitting: false,
            portals: None,
            onboarding_open: false,
            name: String::new(),
            name_edit: String::new(),
            discoverable_until: None,
            nearby: Vec::new(),
            asking: None,
            prompts: Vec::new(),
            prompt_result: None,
            removing: None,
            outbox: Vec::new(),
            pairings_known: false,
            agent: None,
            update: UpdateStatus::Idle,
            update_request: None,
            permissions_needed: None,
            keys: Vec::new(),
        };
        s.page = s.home();
        s
    }
}

impl ShellState {
    /// The page the window opens on: Pairing once a PC is paired, otherwise This PC
    /// (design/gui-decisions.md, decision 8).
    pub(crate) fn home(&self) -> Page {
        // M10-13: a Mac opens on Permissions until sharing has what it needs.
        if self.permissions_needed == Some(true) {
            return Page::Permissions;
        }
        if self.paired.is_empty() {
            Page::ThisPc
        } else {
            Page::Paired
        }
    }

    /// Takes whether a needed macOS permission is missing (M10-13). The first reading that
    /// finds one missing opens Permissions, as the Wayland first-start page opens on its first
    /// report.
    #[cfg_attr(
        not(any(test, target_os = "macos")),
        expect(dead_code, reason = "only a Mac reads its permissions")
    )]
    pub(crate) fn set_permissions_needed(&mut self, needed: bool) {
        let first = self.permissions_needed.is_none();
        self.permissions_needed = Some(needed);
        if first && needed {
            self.page = Page::Permissions;
        }
    }

    /// The platform and Command and Ctrl switch of the paired PC `id`, once its platform is
    /// known (M10-13).
    pub(crate) fn keys_of(&self, id: &Fingerprint) -> Option<PcKeys> {
        self.keys.iter().find(|k| k.id == *id).copied()
    }

    /// Turns the paired PC `id`'s Command and Ctrl switch on or off: shown at once, saved
    /// by the core (M10-13).
    pub(crate) fn set_command_ctrl_swap(&mut self, id: Fingerprint, on: bool) {
        if let Some(k) = self.keys.iter_mut().find(|k| k.id == id) {
            k.swap = on;
        }
        self.outbox
            .push(ShellCommand::SetCommandCtrlSwap { pc: id, on });
    }

    /// Opens the window on its home page: a tray left click, or "Settings…".
    pub(crate) fn open(&mut self) -> WindowEffect {
        self.page = self.home();
        WindowEffect::Show
    }

    /// Takes an update from the core: what the window does about it.
    pub(crate) fn apply(&mut self, update: ShellUpdate) -> WindowEffect {
        match update {
            ShellUpdate::Identity { fingerprint } => self.own_fingerprint = Some(fingerprint),
            ShellUpdate::Name(name) => {
                self.name_edit.clone_from(&name);
                self.name = name;
            }
            ShellUpdate::Pairings(list) => {
                self.paired = list;
                if !self.pairings_known {
                    // The core's first list decides where the window opens.
                    self.pairings_known = true;
                    self.page = self.home();
                }
                if let Some(id) = self.removing
                    && !self.paired.iter().any(|p| p.id == id)
                {
                    self.removing = None;
                }
            }
            ShellUpdate::Discoverable(left) => {
                self.discoverable_until = left.and_then(|d| Instant::now().checked_add(d));
            }
            ShellUpdate::Nearby(list) => self.nearby = list,
            ShellUpdate::Asked { id, outcome } => self.asked(id, outcome),
            ShellUpdate::Prompt(prompt) => {
                if !self.prompts.iter().any(|p| p.prompt == prompt.prompt) {
                    self.prompts.push(prompt);
                }
                // The prompt shows in the window, so bring it up even from the tray.
                return WindowEffect::Show;
            }
            ShellUpdate::PromptWithdrawn(id) => self.prompts.retain(|p| p.prompt != id),
            ShellUpdate::Paused(p) => self.paused = p,
            ShellUpdate::FilesTooLarge(t) => self.files_too_large = t,
            ShellUpdate::OtherSharingApp(app) => self.other_sharing_app = app,
            ShellUpdate::Appearance(a) => self.appearance = a,
            ShellUpdate::Portals { capture, remote } => {
                let first = self.portals.is_none();
                let state = self.portals.get_or_insert_with(Onboarding::default);
                state.capture = capture;
                state.remote = remote;
                if first && state.needed() {
                    self.onboarding_open = true;
                }
            }
            ShellUpdate::AgentControl(control) => self.agent = control,
            ShellUpdate::Keys(keys) => self.keys = keys,
            // The page keeps its list in the window's memory: the shell hands it over.
            ShellUpdate::Transfers { .. } | ShellUpdate::Layout { .. } | ShellUpdate::Mcp(_) => {}
        }
        WindowEffect::None
    }

    fn asked(&mut self, id: Fingerprint, outcome: AskOutcome) {
        let Some(asking) = self.asking.as_mut().filter(|a| a.id == id) else {
            return;
        };
        match outcome {
            AskOutcome::Paired => self.asking = None,
            AskOutcome::Declined => asking.status = AskStatus::Declined,
            AskOutcome::Failed(why) => asking.status = AskStatus::Failed(why),
        }
    }

    /// How long the discoverable window has left at `now`; `None` once it is shut.
    pub(crate) fn discoverable_left(&self, now: Instant) -> Option<Duration> {
        self.discoverable_until
            .map(|until| until.saturating_duration_since(now))
            .filter(|left| !left.is_zero())
    }

    /// The Discoverable switch, on Pairing.
    pub(crate) fn set_discoverable(&mut self, on: bool, now: Instant) {
        self.discoverable_until = if on {
            now.checked_add(DISCOVERABLE_FOR)
        } else {
            None
        };
        if on {
            // A Connect still waiting can't be answered by a PC that is itself discoverable,
            // but it doesn't hurt either: leave it.
            self.asking = self
                .asking
                .take()
                .filter(|a| a.status == AskStatus::Waiting);
        }
        self.outbox.push(ShellCommand::SetDiscoverable(on));
    }

    /// Connect on a nearby PC: ask it to pair, and wait for its user.
    pub(crate) fn connect(&mut self, pc: &NearbyPc) {
        if self
            .asking
            .as_ref()
            .is_some_and(|a| a.status == AskStatus::Waiting)
        {
            return;
        }
        self.asking = Some(Asking {
            id: pc.id,
            name: pc.name.clone(),
            status: AskStatus::Waiting,
        });
        self.outbox.push(ShellCommand::Connect(pc.id));
    }

    /// Cancel while waiting, or dismissing a failed ask.
    pub(crate) fn cancel_connect(&mut self) {
        if let Some(asking) = self.asking.take()
            && asking.status == AskStatus::Waiting
        {
            self.outbox.push(ShellCommand::CancelConnect);
        }
    }

    /// The Name field lost focus or the user pressed Enter: save it if it changed.
    pub(crate) fn commit_name(&mut self) {
        let name = self.name_edit.trim().to_owned();
        if name.is_empty() {
            self.name_edit.clone_from(&self.name);
        } else if name != self.name {
            self.name_edit.clone_from(&name);
            self.outbox.push(ShellCommand::SetName(name));
        }
    }

    /// Approve or Decline on the prompt on screen.
    pub(crate) fn answer(&mut self, prompt: u64, approve: bool) {
        let Some(at) = self.prompts.iter().position(|p| p.prompt == prompt) else {
            return;
        };
        let asked = self.prompts.remove(at);
        self.prompt_result = Some(if approve {
            PromptResult::Paired {
                id: asked.id,
                name: asked.name,
            }
        } else {
            PromptResult::Declined { name: asked.name }
        });
        self.outbox.push(ShellCommand::Answer { prompt, approve });
    }

    /// Close on the answered prompt's result.
    pub(crate) fn close_prompt_result(&mut self) {
        self.prompt_result = None;
    }

    /// Remove on a paired PC: ask to confirm first.
    pub(crate) fn ask_remove(&mut self, id: Fingerprint) {
        self.removing = Some(id);
    }

    /// Cancel on the Remove confirm.
    pub(crate) fn cancel_remove(&mut self) {
        self.removing = None;
    }

    /// Remove on the confirm: delete the pairing here and on the other PC.
    pub(crate) fn confirm_remove(&mut self) {
        if let Some(id) = self.removing.take() {
            self.outbox.push(ShellCommand::Unpair(id));
        }
    }

    /// The colour of a PC, paired or not, as it shows among this PC's pairings.
    pub(crate) fn colour_of(&self, id: &Fingerprint) -> eframe::egui::Color32 {
        let short = |f: &Fingerprint| [f.0[0], f.0[1], f.0[2], f.0[3]];
        let mut fps: Vec<[u8; 4]> = self.paired.iter().map(|p| p.fingerprint.hex).collect();
        if let Some(own) = self.own_fingerprint {
            fps.push(own.hex);
        }
        let at = match self.paired.iter().position(|p| p.id == *id) {
            Some(at) => at,
            None => {
                fps.push(short(id));
                fps.len() - 1
            }
        };
        pc_colours(&fps)
            .get(at)
            .copied()
            .unwrap_or(crate::ui::theme::colour::PC_COLOURS[0])
    }

    /// The colour of `id`, this PC's own included, as it shows among this PC's pairings.
    pub(crate) fn pc_colour(&self, id: &Fingerprint) -> eframe::egui::Color32 {
        let own = self
            .own_fingerprint
            .filter(|own| own.hex == [id.0[0], id.0[1], id.0[2], id.0[3]]);
        if own.is_none() {
            return self.colour_of(id);
        }
        let mut fps: Vec<[u8; 4]> = self.paired.iter().map(|p| p.fingerprint.hex).collect();
        fps.extend(own.map(|o| o.hex));
        pc_colours(&fps)
            .last()
            .copied()
            .unwrap_or(crate::ui::theme::colour::PC_COLOURS[0])
    }

    /// Fills in the colour of each agent's PC in an MCP page update, which the core names by
    /// fingerprint only (M9-6).
    pub(crate) fn colour_mcp(&self, update: &mut McpUpdate) {
        match update {
            McpUpdate::Agents(agents) => {
                for agent in agents {
                    agent.host_colour = self.pc_colour(&agent.host_id);
                }
            }
            McpUpdate::Prompt(prompt) => prompt.host_colour = self.pc_colour(&prompt.host_id),
            _ => {}
        }
    }

    /// Records whether there is a tray area, which the first-start page mentions.
    pub(crate) fn set_tray_missing(&mut self, missing: bool) {
        if let Some(state) = self.portals.as_mut() {
            state.tray_missing = missing;
        }
    }

    /// Acts on the first-start page: what to tell the core.
    pub(crate) fn on_onboarding(&mut self, action: OnboardingAction) -> Option<ShellCommand> {
        match action {
            OnboardingAction::Ask(prompt) => {
                let state = self.portals.as_mut()?;
                let answer = match prompt {
                    Prompt::Capture => &mut state.capture,
                    Prompt::RemoteDesktop => &mut state.remote,
                };
                *answer = Answer::Waiting;
                Some(ShellCommand::AskPortal(prompt))
            }
            OnboardingAction::SetUpLater => {
                self.onboarding_open = false;
                self.page = Page::ThisPc;
                None
            }
            OnboardingAction::PairPc => {
                self.onboarding_open = false;
                self.page = Page::Paired;
                None
            }
        }
    }

    /// Whether This PC carries the "Ubuntu still needs your OK" banner: a prompt is not yet
    /// allowed and the first-start page was put off.
    pub(crate) fn portal_banner(&self) -> bool {
        !self.onboarding_open && self.portals.is_some_and(|p| p.needed())
    }

    /// "Set up now" on the banner: back to the first-start page.
    pub(crate) fn reopen_onboarding(&mut self) {
        self.onboarding_open = true;
    }

    /// Resume on the "Sharing is paused" card: the same as the tray's Resume.
    pub(crate) fn resume(&mut self) {
        if self.paused {
            self.paused = false;
            self.outbox.push(ShellCommand::SetPaused(false));
        }
    }

    /// Acts on a tray action: what the window does, and what to tell the core.
    pub(crate) fn on_tray(&mut self, action: TrayAction) -> (WindowEffect, Option<ShellCommand>) {
        match action {
            TrayAction::OpenSettings => (self.open(), None),
            TrayAction::TogglePause => {
                self.paused = !self.paused;
                (
                    WindowEffect::None,
                    Some(ShellCommand::SetPaused(self.paused)),
                )
            }
            TrayAction::MakeDiscoverable => {
                self.page = Page::Paired;
                self.discoverable_until = Instant::now().checked_add(DISCOVERABLE_FOR);
                (WindowEffect::Show, Some(ShellCommand::MakeDiscoverable))
            }
            TrayAction::Quit => {
                self.quitting = true;
                (WindowEffect::Quit, Some(ShellCommand::Quit))
            }
            TrayAction::StopAgent => (WindowEffect::None, Some(ShellCommand::StopAgent)),
            // The tray's update line: checks, or installs what a check found, and shows This
            // PC, where the Version row says how it goes.
            TrayAction::Update => {
                self.press_update();
                self.page = Page::ThisPc;
                (WindowEffect::Show, None)
            }
        }
    }

    /// The Version row's button or the tray's update line was pressed: asks for what the
    /// update's status calls for, unless one is under way.
    pub(crate) fn press_update(&mut self) {
        if let Some(request) = self.update.next_request() {
            self.update_request = Some(request);
        }
    }

    /// The window's close button: hides to the tray when there is one, else quits.
    pub(crate) fn on_close(&mut self, has_tray: bool) -> (WindowEffect, Option<ShellCommand>) {
        if self.quitting {
            (WindowEffect::None, None)
        } else if has_tray {
            (WindowEffect::Hide, None)
        } else {
            self.quitting = true;
            (WindowEffect::Quit, Some(ShellCommand::Quit))
        }
    }

    /// The Appearance picker changed.
    pub(crate) fn set_appearance(&mut self, appearance: Appearance) -> Option<ShellCommand> {
        if self.appearance == appearance {
            return None;
        }
        self.appearance = appearance;
        Some(ShellCommand::SetAppearance(appearance))
    }

    /// The colour of each paired PC, in list order, computed over this PC and every paired
    /// one so it matches what the other PCs show.
    pub(crate) fn paired_colours(&self) -> Vec<eframe::egui::Color32> {
        let mut fps: Vec<[u8; 4]> = self.paired.iter().map(|p| p.fingerprint.hex).collect();
        if let Some(own) = self.own_fingerprint {
            fps.push(own.hex);
        }
        pc_colours(&fps)
            .into_iter()
            .take(self.paired.len())
            .collect()
    }

    /// The tray menu for this state.
    pub(crate) fn tray_menu(&self) -> TrayMenu {
        let pcs = self
            .paired
            .iter()
            .zip(self.paired_colours())
            .map(|(p, c)| TrayPc {
                name: p.name.clone(),
                colour: [c.r(), c.g(), c.b()],
                connected: p.connected,
            })
            .collect();
        TrayMenu {
            pcs,
            paused: self.paused,
            files_too_large: self.files_too_large,
            update: UpdateLine::of(&self.update),
            #[cfg(any(target_os = "linux", test))]
            agent: self.agent.is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(hex: [u8; 4]) -> ShownFingerprint {
        ShownFingerprint {
            hex,
            squares: [[0, 0, 0]; 4],
        }
    }

    fn id(fp: [u8; 4]) -> Fingerprint {
        let mut bytes = [0; 32];
        bytes[..4].copy_from_slice(&fp);
        Fingerprint(bytes)
    }

    fn pc(name: &str, fp: [u8; 4], connected: bool) -> PcSummary {
        PcSummary {
            id: id(fp),
            name: name.to_owned(),
            fingerprint: shown(fp),
            connected,
            address: None,
        }
    }

    #[test]
    fn the_rail_starts_with_paired_pcs() {
        assert_eq!(Page::RAIL[0], Page::Paired);
        let labels: Vec<_> = Page::RAIL.iter().map(|p| p.label()).collect();
        assert_eq!(
            labels,
            ["Pairing", "This PC", "Layout", "Transfers", "MCP", "About"]
        );
        assert_eq!(Page::rail(false), Page::RAIL);
    }

    #[test]
    fn once_paired_the_rail_starts_with_layout_then_pairing_then_this_pc() {
        let labels: Vec<_> = Page::rail(true).iter().map(|p| p.label()).collect();
        assert_eq!(
            labels,
            ["Layout", "Pairing", "This PC", "Transfers", "MCP", "About"]
        );
        // Both orders hold every page once.
        let mut a = Page::RAIL.map(|p| p.label());
        let mut b = Page::RAIL_PAIRED.map(|p| p.label());
        a.sort_unstable();
        b.sort_unstable();
        assert_eq!(a, b);
    }

    #[test]
    fn opens_on_this_pc_without_pairings() {
        let mut s = ShellState::default();
        assert_eq!(s.page, Page::ThisPc);
        assert_eq!(s.on_tray(TrayAction::OpenSettings).0, WindowEffect::Show);
        assert_eq!(s.page, Page::ThisPc);
    }

    #[test]
    fn opens_on_paired_pcs_once_one_is_paired() {
        let mut s = ShellState::default();
        s.apply(ShellUpdate::Pairings(vec![pc(
            "Office-PC",
            [1, 2, 3, 4],
            true,
        )]));
        s.page = Page::Layout;
        assert_eq!(s.open(), WindowEffect::Show);
        assert_eq!(s.page, Page::Paired);
    }

    #[test]
    fn the_first_pairings_from_the_core_pick_the_start_page() {
        let mut s = ShellState::default();
        assert_eq!(s.page, Page::ThisPc);
        s.apply(ShellUpdate::Pairings(vec![pc(
            "Office-PC",
            [1, 2, 3, 4],
            true,
        )]));
        assert_eq!(s.page, Page::Paired);
        // Later lists leave the page the user is on.
        s.page = Page::Layout;
        s.apply(ShellUpdate::Pairings(vec![
            pc("Office-PC", [1, 2, 3, 4], true),
            pc("Den", [5, 6, 7, 8], false),
        ]));
        assert_eq!(s.page, Page::Layout);
    }

    #[test]
    fn removing_the_last_pairing_stays_on_paired_pcs_for_its_nearby_pcs() {
        let mut s = ShellState::default();
        s.apply(ShellUpdate::Pairings(vec![pc(
            "Office-PC",
            [1, 2, 3, 4],
            true,
        )]));
        s.open();
        s.apply(ShellUpdate::Pairings(vec![]));
        assert_eq!(s.page, Page::Paired);
    }

    #[test]
    fn close_hides_to_the_tray() {
        let mut s = ShellState::default();
        assert_eq!(s.on_close(true), (WindowEffect::Hide, None));
        assert!(!s.quitting);
    }

    #[test]
    fn close_without_a_tray_quits() {
        let mut s = ShellState::default();
        assert_eq!(
            s.on_close(false),
            (WindowEffect::Quit, Some(ShellCommand::Quit))
        );
        assert!(s.quitting);
    }

    #[test]
    fn quit_from_the_tray_lets_the_close_through() {
        let mut s = ShellState::default();
        assert_eq!(
            s.on_tray(TrayAction::Quit),
            (WindowEffect::Quit, Some(ShellCommand::Quit))
        );
        assert_eq!(s.on_close(true), (WindowEffect::None, None));
    }

    #[test]
    fn pause_toggles_and_tells_the_core() {
        let mut s = ShellState::default();
        assert_eq!(
            s.on_tray(TrayAction::TogglePause),
            (WindowEffect::None, Some(ShellCommand::SetPaused(true)))
        );
        assert_eq!(
            s.on_tray(TrayAction::TogglePause).1,
            Some(ShellCommand::SetPaused(false))
        );
    }

    #[test]
    fn resume_on_the_card_unpauses_and_tells_the_core() {
        let mut s = ShellState::default();
        s.resume();
        assert!(s.outbox.is_empty(), "not paused: nothing to resume");
        s.on_tray(TrayAction::TogglePause);
        s.resume();
        assert!(!s.paused);
        assert_eq!(s.outbox, vec![ShellCommand::SetPaused(false)]);
        assert!(!s.tray_menu().paused);
    }

    #[test]
    fn another_sharing_app_is_kept_until_it_stops() {
        let mut s = ShellState::default();
        assert_eq!(s.other_sharing_app, None);
        s.apply(ShellUpdate::OtherSharingApp(Some("Mouse Without Borders")));
        assert_eq!(s.other_sharing_app, Some("Mouse Without Borders"));
        s.apply(ShellUpdate::OtherSharingApp(None));
        assert_eq!(s.other_sharing_app, None);
    }

    #[test]
    fn files_too_large_reach_the_tray_menu_until_cleared() {
        let mut s = ShellState::default();
        assert!(!s.tray_menu().files_too_large);
        s.apply(ShellUpdate::FilesTooLarge(true));
        assert!(s.tray_menu().files_too_large);
        s.apply(ShellUpdate::FilesTooLarge(false));
        assert!(!s.tray_menu().files_too_large);
    }

    #[test]
    fn make_discoverable_shows_paired_pcs() {
        let mut s = ShellState::default();
        s.apply(ShellUpdate::Pairings(vec![pc(
            "Office-PC",
            [1, 2, 3, 4],
            true,
        )]));
        let (effect, cmd) = s.on_tray(TrayAction::MakeDiscoverable);
        assert_eq!(effect, WindowEffect::Show);
        assert_eq!(cmd, Some(ShellCommand::MakeDiscoverable));
        assert_eq!(s.page, Page::Paired);
    }

    #[test]
    fn appearance_changes_are_sent_once() {
        let mut s = ShellState::default();
        assert_eq!(
            s.set_appearance(Appearance::Dark),
            Some(ShellCommand::SetAppearance(Appearance::Dark))
        );
        assert_eq!(s.set_appearance(Appearance::Dark), None);
        s.apply(ShellUpdate::Appearance(Appearance::Light));
        assert_eq!(s.appearance, Appearance::Light);
    }

    fn portals(capture: Answer, remote: Answer) -> ShellUpdate {
        ShellUpdate::Portals { capture, remote }
    }

    #[test]
    fn the_first_start_page_opens_only_on_wayland_with_a_prompt_left() {
        let mut s = ShellState::default();
        assert!(!s.onboarding_open && !s.portal_banner());
        s.apply(portals(Answer::NotAsked, Answer::NotAsked));
        assert!(s.onboarding_open);

        let mut done = ShellState::default();
        done.apply(portals(Answer::Allowed, Answer::Allowed));
        assert!(!done.onboarding_open && !done.portal_banner());
    }

    #[test]
    fn asking_marks_the_prompt_waiting_and_tells_the_core() {
        let mut s = ShellState::default();
        assert_eq!(
            s.on_onboarding(OnboardingAction::Ask(Prompt::Capture)),
            None
        );
        s.apply(portals(Answer::NotAsked, Answer::NotAsked));
        assert_eq!(
            s.on_onboarding(OnboardingAction::Ask(Prompt::Capture)),
            Some(ShellCommand::AskPortal(Prompt::Capture))
        );
        assert_eq!(s.portals.map(|p| p.capture), Some(Answer::Waiting));
        // The core's answer replaces it; a later report never reopens a closed page.
        s.apply(portals(Answer::Allowed, Answer::NotAsked));
        assert_eq!(s.portals.map(|p| p.capture), Some(Answer::Allowed));
    }

    #[test]
    fn set_up_later_leaves_a_banner_on_this_pc() {
        let mut s = ShellState::default();
        s.apply(portals(Answer::Allowed, Answer::Denied));
        assert_eq!(s.on_onboarding(OnboardingAction::SetUpLater), None);
        assert!(!s.onboarding_open);
        assert_eq!(s.page, Page::ThisPc);
        assert!(s.portal_banner());
        s.apply(portals(Answer::Allowed, Answer::Denied));
        assert!(!s.onboarding_open, "a later report doesn't reopen it");
        s.reopen_onboarding();
        assert!(s.onboarding_open && !s.portal_banner());
        s.apply(portals(Answer::Allowed, Answer::Allowed));
        assert_eq!(s.on_onboarding(OnboardingAction::PairPc), None);
        assert_eq!(s.page, Page::Paired);
        assert!(!s.portal_banner());
    }

    #[test]
    fn the_page_learns_whether_there_is_a_tray() {
        let mut s = ShellState::default();
        s.set_tray_missing(true);
        assert_eq!(s.portals, None);
        s.apply(portals(Answer::NotAsked, Answer::NotAsked));
        s.set_tray_missing(true);
        assert!(s.portals.is_some_and(|p| p.tray_missing));
    }

    #[test]
    fn the_tray_menu_lists_pcs_in_their_colours() {
        let mut s = ShellState::default();
        s.apply(ShellUpdate::Identity {
            fingerprint: shown([0x5b, 0x20, 0xe7, 0xd1]),
        });
        s.apply(ShellUpdate::Pairings(vec![
            pc("Office-PC", [0xa4, 0x1e, 0x0c, 0x97], true),
            pc("Ubuntu-Box", [0x3c, 0x88, 0xf0, 0x6a], false),
        ]));
        let menu = s.tray_menu();
        assert_eq!(menu.pcs.len(), 2);
        assert_eq!(menu.pcs[0].name, "Office-PC");
        assert_ne!(menu.pcs[0].colour, menu.pcs[1].colour);
        let colours = s.paired_colours();
        assert_eq!(
            menu.pcs[1].colour,
            [colours[1].r(), colours[1].g(), colours[1].b()]
        );
    }

    fn nearby(name: &str, fp: [u8; 4]) -> NearbyPc {
        NearbyPc {
            id: id(fp),
            name: name.to_owned(),
            fingerprint: shown(fp),
        }
    }

    fn prompt(n: u64, name: &str, fp: [u8; 4]) -> PairPrompt {
        PairPrompt {
            prompt: n,
            id: id(fp),
            name: name.to_owned(),
            address: "192.168.1.42".to_owned(),
            fingerprint: shown(fp),
        }
    }

    #[test]
    fn the_discoverable_switch_counts_down_and_tells_the_core() {
        let mut s = ShellState::default();
        let now = Instant::now();
        s.set_discoverable(true, now);
        assert_eq!(s.outbox, [ShellCommand::SetDiscoverable(true)]);
        assert_eq!(s.discoverable_left(now), Some(DISCOVERABLE_FOR));
        assert_eq!(s.discoverable_left(now + DISCOVERABLE_FOR), None);
        s.set_discoverable(false, now);
        assert_eq!(s.discoverable_left(now), None);
        // The core's word replaces the guess: a pairing shut it.
        s.set_discoverable(true, now);
        s.apply(ShellUpdate::Discoverable(None));
        assert_eq!(s.discoverable_left(Instant::now()), None);
    }

    #[test]
    fn make_discoverable_from_the_tray_shows_the_countdown() {
        let mut s = ShellState::default();
        s.on_tray(TrayAction::MakeDiscoverable);
        assert!(s.discoverable_left(Instant::now()).is_some());
    }

    #[test]
    fn connect_waits_then_reports_a_decline() {
        let mut s = ShellState::default();
        let den = nearby("Den-Laptop", [0x9d, 0x04, 0x71, 0xbe]);
        s.connect(&den);
        assert_eq!(s.outbox, [ShellCommand::Connect(den.id)]);
        assert_eq!(
            s.asking.as_ref().map(|a| &a.status),
            Some(&AskStatus::Waiting)
        );
        // A second Connect while waiting does nothing.
        s.connect(&nearby("Other", [1, 1, 1, 1]));
        assert_eq!(s.outbox.len(), 1);
        // An answer about another PC is ignored.
        s.apply(ShellUpdate::Asked {
            id: id([1, 1, 1, 1]),
            outcome: AskOutcome::Declined,
        });
        assert_eq!(
            s.asking.as_ref().map(|a| &a.status),
            Some(&AskStatus::Waiting)
        );
        s.apply(ShellUpdate::Asked {
            id: den.id,
            outcome: AskOutcome::Declined,
        });
        assert_eq!(
            s.asking.as_ref().map(|a| &a.status),
            Some(&AskStatus::Declined)
        );
        // Dismissing a finished ask tells the core nothing.
        s.cancel_connect();
        assert_eq!(s.asking, None);
        assert_eq!(s.outbox.len(), 1);
    }

    #[test]
    fn cancel_while_waiting_tells_the_core_and_approval_clears_it() {
        let mut s = ShellState::default();
        let den = nearby("Den-Laptop", [0x9d, 0x04, 0x71, 0xbe]);
        s.connect(&den);
        s.cancel_connect();
        assert_eq!(s.outbox.last(), Some(&ShellCommand::CancelConnect));
        s.connect(&den);
        s.apply(ShellUpdate::Asked {
            id: den.id,
            outcome: AskOutcome::Paired,
        });
        assert_eq!(s.asking, None);
    }

    #[test]
    fn a_prompt_shows_the_window_and_is_answered_once() {
        let mut s = ShellState::default();
        let ubuntu = prompt(7, "Ubuntu-Box", [0x3c, 0x88, 0xf0, 0x6a]);
        assert_eq!(
            s.apply(ShellUpdate::Prompt(ubuntu.clone())),
            WindowEffect::Show
        );
        s.apply(ShellUpdate::Prompt(ubuntu.clone()));
        assert_eq!(s.prompts.len(), 1, "the same prompt is listed once");
        s.answer(7, true);
        assert_eq!(
            s.outbox,
            [ShellCommand::Answer {
                prompt: 7,
                approve: true
            }]
        );
        assert_eq!(
            s.prompt_result,
            Some(PromptResult::Paired {
                id: ubuntu.id,
                name: "Ubuntu-Box".to_owned()
            })
        );
        assert!(s.prompts.is_empty());
        s.answer(7, false);
        assert_eq!(
            s.outbox.len(),
            1,
            "an answered prompt can't be answered again"
        );
        s.close_prompt_result();
        assert_eq!(s.prompt_result, None);
    }

    #[test]
    fn a_withdrawn_prompt_comes_down() {
        let mut s = ShellState::default();
        s.apply(ShellUpdate::Prompt(prompt(1, "A", [1, 0, 0, 0])));
        s.apply(ShellUpdate::Prompt(prompt(2, "B", [2, 0, 0, 0])));
        s.apply(ShellUpdate::PromptWithdrawn(1));
        assert_eq!(s.prompts.iter().map(|p| p.prompt).collect::<Vec<_>>(), [2]);
        s.answer(2, false);
        assert_eq!(
            s.prompt_result,
            Some(PromptResult::Declined {
                name: "B".to_owned()
            })
        );
    }

    #[test]
    fn remove_asks_to_confirm_before_unpairing() {
        let mut s = ShellState::default();
        let office = pc("Office-PC", [0xa4, 0x1e, 0x0c, 0x97], true);
        s.apply(ShellUpdate::Pairings(vec![office.clone()]));
        s.ask_remove(office.id);
        s.cancel_remove();
        assert!(s.outbox.is_empty());
        s.ask_remove(office.id);
        s.confirm_remove();
        assert_eq!(s.outbox, [ShellCommand::Unpair(office.id)]);
        assert_eq!(s.removing, None);
        // A pairing the other PC removed takes its confirm with it.
        s.ask_remove(office.id);
        s.apply(ShellUpdate::Pairings(vec![]));
        assert_eq!(s.removing, None);
    }

    #[test]
    fn the_name_is_saved_only_when_it_changed() {
        let mut s = ShellState::default();
        s.apply(ShellUpdate::Name("Main-PC".to_owned()));
        assert_eq!(s.name_edit, "Main-PC");
        s.commit_name();
        assert!(s.outbox.is_empty());
        s.name_edit = "  Den  ".to_owned();
        s.commit_name();
        assert_eq!(s.outbox, [ShellCommand::SetName("Den".to_owned())]);
        s.name_edit = "   ".to_owned();
        s.commit_name();
        assert_eq!(
            s.name_edit, "Main-PC",
            "an empty name goes back to the saved one"
        );
        assert_eq!(s.outbox.len(), 1);
    }

    #[test]
    fn a_pc_keeps_its_colour_from_prompt_to_pairing() {
        let mut s = ShellState::default();
        s.apply(ShellUpdate::Identity {
            fingerprint: shown([0x5b, 0x20, 0xe7, 0xd1]),
        });
        let ubuntu = pc("Ubuntu-Box", [0x3c, 0x88, 0xf0, 0x6a], true);
        let before = s.colour_of(&ubuntu.id);
        s.apply(ShellUpdate::Pairings(vec![ubuntu.clone()]));
        assert_eq!(s.colour_of(&ubuntu.id), before);
        assert_eq!(s.paired_colours()[0], before);
    }

    #[test]
    fn agents_and_their_prompts_take_their_pcs_colours() {
        use crate::ui::pages::mcp::AgentPrompt;
        let mut s = ShellState::default();
        let own = [0x5b, 0x20, 0xe7, 0xd1];
        s.apply(ShellUpdate::Identity {
            fingerprint: shown(own),
        });
        let office = pc("Office-PC", [0xa4, 0x1e, 0x0c, 0x97], true);
        s.apply(ShellUpdate::Pairings(vec![office.clone()]));
        let mut prompt = McpUpdate::Prompt(AgentPrompt {
            prompt: 0,
            id: id([9, 9, 9, 9]),
            name: "Claude".to_owned(),
            host: "Main-PC".to_owned(),
            host_id: id(own),
            host_colour: eframe::egui::Color32::TRANSPARENT,
            fingerprint: shown([1, 2, 3, 4]),
            launcher: None,
            address: None,
        });
        s.colour_mcp(&mut prompt);
        let McpUpdate::Prompt(prompt) = prompt else {
            unreachable!()
        };
        let all = pc_colours(&[office.fingerprint.hex, own]);
        assert_eq!(prompt.host_colour, all[1], "this PC's own colour");
        assert_eq!(s.pc_colour(&office.id), all[0]);
        assert_eq!(s.pc_colour(&office.id), s.paired_colours()[0]);
    }

    #[test]
    fn the_agent_in_control_is_kept_until_its_control_ends() {
        let mut s = ShellState::default();
        let control = Controlling {
            agent: "Claude".to_owned(),
            monitors: vec![crate::ui::banner::ControlMonitor {
                rect: [0, 0, 1920, 1080],
                dpi: Some(96),
            }],
        };
        assert_eq!(
            s.apply(ShellUpdate::AgentControl(Some(control.clone()))),
            WindowEffect::None
        );
        assert_eq!(s.agent, Some(control));
        s.apply(ShellUpdate::AgentControl(None));
        assert_eq!(s.agent, None);
    }

    /// M10-13: a Mac's rail has Permissions above About; other rails are unchanged.
    #[test]
    fn permissions_is_in_a_macs_rail_only() {
        for paired in [false, true] {
            assert_eq!(Page::rail_for(paired, false), Page::rail(paired).to_vec());
            let mac = Page::rail_for(paired, true);
            assert_eq!(mac.len(), 7);
            assert_eq!(mac[5], Page::Permissions);
            assert_eq!(mac[6], Page::About);
        }
    }

    /// M10-13: the first reading with a needed permission missing opens Permissions, and
    /// the window comes back to it until both are allowed.
    #[test]
    fn a_mac_opens_on_permissions_until_both_are_allowed() {
        let mut s = ShellState::default();
        s.set_permissions_needed(true);
        assert_eq!(s.page, Page::Permissions);
        s.page = Page::About;
        s.set_permissions_needed(true);
        assert_eq!(
            s.page,
            Page::About,
            "a later reading doesn't pull the user back"
        );
        assert_eq!(s.open(), WindowEffect::Show);
        assert_eq!(s.page, Page::Permissions);
        s.set_permissions_needed(false);
        s.open();
        assert_eq!(s.page, Page::ThisPc);

        let mut granted = ShellState::default();
        granted.set_permissions_needed(false);
        assert_eq!(granted.page, Page::ThisPc);
    }

    /// M10-13: turning the switch shows at once and asks the core to save it.
    #[test]
    fn the_command_ctrl_switch_is_sent_to_the_core() {
        use jc_core::msg::Platform;
        let mut s = ShellState::default();
        let id = Fingerprint([7; 32]);
        s.apply(ShellUpdate::Keys(vec![PcKeys {
            id,
            platform: Platform::Mac,
            swap: true,
        }]));
        assert_eq!(s.keys_of(&id).map(|k| k.swap), Some(true));
        s.set_command_ctrl_swap(id, false);
        assert_eq!(s.keys_of(&id).map(|k| k.swap), Some(false));
        assert_eq!(
            s.outbox,
            [ShellCommand::SetCommandCtrlSwap { pc: id, on: false }]
        );
        assert_eq!(s.keys_of(&Fingerprint([8; 32])), None);
    }
}
