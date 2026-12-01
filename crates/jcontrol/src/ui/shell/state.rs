//! What the shell remembers between frames, and the rules it follows, with no egui in the
//! way so tests can drive them.

use crate::tray::menu::{TrayAction, TrayMenu, TrayPc};
use crate::ui::pages::onboarding::{Answer, Onboarding, OnboardingAction, Prompt};
use crate::ui::theme::{Appearance, Icon, colour::pc_colours};

use super::link::{PcSummary, ShellCommand, ShellUpdate, ShownFingerprint};

/// A page of the window, one per rail item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    /// Paired PCs: first in the rail.
    Paired,
    /// This PC: name, fingerprint, Appearance, discovery.
    ThisPc,
    /// The screen layout editor.
    Layout,
    /// File transfers.
    Transfers,
}

impl Page {
    /// The rail, top to bottom (design/gui-decisions.md, decision 8: Paired PCs first).
    pub(crate) const RAIL: [Page; 4] = [Page::Paired, Page::ThisPc, Page::Layout, Page::Transfers];

    /// The rail label.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Page::Paired => "Paired PCs",
            Page::ThisPc => "This PC",
            Page::Layout => "Layout",
            Page::Transfers => "Transfers",
        }
    }

    /// The rail icon.
    pub(crate) fn icon(self) -> Icon {
        match self {
            Page::Paired => Icon::Link,
            Page::ThisPc => Icon::Pc,
            Page::Layout => Icon::Layout,
            Page::Transfers => Icon::Transfer,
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
    /// The Appearance setting.
    pub appearance: Appearance,
    /// Set once the user chose Quit, so the close isn't turned into a hide.
    pub quitting: bool,
    /// The Wayland portal prompts, once the core reported them; `None` off Wayland.
    pub portals: Option<Onboarding>,
    /// The first-start page is on screen, in place of the rail and the pages.
    pub onboarding_open: bool,
}

impl Default for ShellState {
    fn default() -> Self {
        let mut s = ShellState {
            page: Page::ThisPc,
            own_fingerprint: None,
            paired: Vec::new(),
            paused: false,
            appearance: Appearance::System,
            quitting: false,
            portals: None,
            onboarding_open: false,
        };
        s.page = s.home();
        s
    }
}

impl ShellState {
    /// The page the window opens on: Paired PCs once a PC is paired, otherwise This PC
    /// (design/gui-decisions.md, decision 8).
    pub(crate) fn home(&self) -> Page {
        if self.paired.is_empty() {
            Page::ThisPc
        } else {
            Page::Paired
        }
    }

    /// Opens the window on its home page: a tray left click, or "Settings…".
    pub(crate) fn open(&mut self) -> WindowEffect {
        self.page = self.home();
        WindowEffect::Show
    }

    /// Takes an update from the core.
    pub(crate) fn apply(&mut self, update: ShellUpdate) {
        match update {
            ShellUpdate::Identity { fingerprint } => self.own_fingerprint = Some(fingerprint),
            ShellUpdate::Pairings(list) => {
                self.paired = list;
                if self.paired.is_empty() && self.page == Page::Paired {
                    self.page = Page::ThisPc;
                }
            }
            ShellUpdate::Paused(p) => self.paused = p,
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
            OnboardingAction::SetUpLater | OnboardingAction::PairPc => {
                self.onboarding_open = false;
                self.page = Page::ThisPc;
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
                self.page = Page::ThisPc;
                (WindowEffect::Show, Some(ShellCommand::MakeDiscoverable))
            }
            TrayAction::Quit => {
                self.quitting = true;
                (WindowEffect::Quit, Some(ShellCommand::Quit))
            }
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

    fn pc(name: &str, fp: [u8; 4], connected: bool) -> PcSummary {
        PcSummary {
            name: name.to_owned(),
            fingerprint: shown(fp),
            connected,
        }
    }

    #[test]
    fn the_rail_starts_with_paired_pcs() {
        assert_eq!(Page::RAIL[0], Page::Paired);
        let labels: Vec<_> = Page::RAIL.iter().map(|p| p.label()).collect();
        assert_eq!(labels, ["Paired PCs", "This PC", "Layout", "Transfers"]);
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
    fn removing_the_last_pairing_leaves_paired_pcs() {
        let mut s = ShellState::default();
        s.apply(ShellUpdate::Pairings(vec![pc(
            "Office-PC",
            [1, 2, 3, 4],
            true,
        )]));
        s.open();
        s.apply(ShellUpdate::Pairings(vec![]));
        assert_eq!(s.page, Page::ThisPc);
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
    fn make_discoverable_shows_this_pc() {
        let mut s = ShellState::default();
        s.apply(ShellUpdate::Pairings(vec![pc(
            "Office-PC",
            [1, 2, 3, 4],
            true,
        )]));
        let (effect, cmd) = s.on_tray(TrayAction::MakeDiscoverable);
        assert_eq!(effect, WindowEffect::Show);
        assert_eq!(cmd, Some(ShellCommand::MakeDiscoverable));
        assert_eq!(s.page, Page::ThisPc);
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
}
