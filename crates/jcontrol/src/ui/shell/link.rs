//! The channels between the window and the core. The window never locks the core's state:
//! the core sends it [`ShellUpdate`]s and it answers with [`ShellCommand`]s
//! (ARCHITECTURE › Process model).

use std::sync::mpsc::{self, Receiver, SendError, Sender};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use eframe::egui::Context;
use jc_core::settings::Fingerprint;

use jc_core::crossing::swap::swaps_between;
use jc_core::layout::Layout;
use jc_core::msg::Platform;

use crate::ui::banner::Controlling;
use crate::ui::pages::layout::LayoutPc;
use crate::ui::pages::mcp::{McpAction, McpUpdate};
use crate::ui::pages::onboarding::{Answer, Prompt};
use crate::ui::pages::transfers::{TransferAction, TransferView};
use crate::ui::theme::Appearance;

/// A fingerprint as the window shows it: 8 hex characters and four colour squares
/// (docs/design/gui-decisions.md, decision 3). The window derives neither: the wiring fills it from
/// `jc-net`'s short fingerprint (its hex bytes and its Okabe-Ito swatches), the one source of
/// truth, so every screen shows the same squares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShownFingerprint {
    /// The four bytes the 8 hex characters show.
    pub hex: [u8; 4],
    /// The four squares' colours, as sRGB, left to right.
    pub squares: [[u8; 3]; 4],
}

/// One paired PC, as the window shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PcSummary {
    /// Its full fingerprint, which names it in commands.
    pub id: Fingerprint,
    /// The name the PC gave itself.
    pub name: String,
    /// Its fingerprint.
    pub fingerprint: ShownFingerprint,
    /// Whether the encrypted link to it is up.
    pub connected: bool,
    /// Where it was last reached, if it ever was.
    pub address: Option<String>,
}

/// A paired PC's keyboard setting (M10-13): the platform it said it runs, and its Command
/// and Ctrl switch. Sent apart from [`PcSummary`], since the platform is known only once it
/// has connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PcKeys {
    /// The paired PC.
    pub id: Fingerprint,
    /// The platform it said it runs, as it last connected.
    pub platform: Platform,
    /// Whether Command and Ctrl swap on this PC's keys going to it.
    pub swap: bool,
}

impl PcKeys {
    /// Whether its Command and Ctrl switch shows: when exactly one of the two PCs is a Mac,
    /// the only pairing where the keys swap (`jc_core::crossing::swap::swaps_between`).
    pub(crate) fn switch_shows(&self) -> bool {
        swaps_between(Platform::ours(), self.platform)
    }
}

/// A discoverable PC on this network that isn't paired, under This PC's Nearby PCs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NearbyPc {
    /// The fingerprint it advertised, which names it in [`ShellCommand::Connect`].
    pub id: Fingerprint,
    /// The name it advertised.
    pub name: String,
    /// Its fingerprint, as shown.
    pub fingerprint: ShownFingerprint,
}

/// A PC asking to pair with this one: the approve prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PairPrompt {
    /// Names the prompt in [`ShellCommand::Answer`].
    pub prompt: u64,
    /// The asking PC's fingerprint, which picks its colour.
    pub id: Fingerprint,
    /// The name it gave.
    pub name: String,
    /// Its address, as shown under the name.
    pub address: String,
    /// Its fingerprint, as shown.
    pub fingerprint: ShownFingerprint,
}

/// How asking a nearby PC to pair ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AskOutcome {
    /// Its user approved: the PCs are paired.
    Paired,
    /// Its user declined.
    Declined,
    /// It couldn't be reached, or the pairing couldn't be stored; the text says which.
    Failed(String),
}

/// What the core tells the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShellUpdate {
    /// This PC's own fingerprint.
    Identity {
        /// This PC's fingerprint.
        fingerprint: ShownFingerprint,
    },
    /// This PC's name, as saved.
    Name(String),
    /// Every paired PC, replacing the last list.
    Pairings(Vec<PcSummary>),
    /// The discoverable window: how long it has left, or `None` when it is shut.
    Discoverable(Option<Duration>),
    /// The discoverable PCs on this network, replacing the last list.
    Nearby(Vec<NearbyPc>),
    /// Asking the nearby PC `id` to pair ended.
    Asked {
        /// The PC that was asked.
        id: Fingerprint,
        /// How it ended.
        outcome: AskOutcome,
    },
    /// A PC asks to pair: show the approve prompt.
    Prompt(PairPrompt),
    /// The asking PC went away, or the prompt was answered elsewhere: take it down.
    PromptWithdrawn(u64),
    /// Whether sharing is paused.
    Paused(bool),
    /// Whether the last copy of files was too large to share (#148): true until the next
    /// copy.
    FilesTooLarge(bool),
    /// Another mouse-sharing app running on this PC, such as Mouse Without Borders, or
    /// `None` once none is. Only Windows looks.
    #[cfg_attr(
        not(any(test, windows)),
        expect(dead_code, reason = "only the Windows watch sends it")
    )]
    OtherSharingApp(Option<&'static str>),
    /// The saved Appearance setting.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the row that saves Appearance sends it")
    )]
    Appearance(Appearance),
    /// Where the Wayland portal prompts stand. Only a Wayland session sends it, and the
    /// first one opens the first-start page while a prompt is not yet allowed.
    #[cfg_attr(
        not(any(test, target_os = "linux")),
        expect(dead_code, reason = "only the Linux portal wiring (M5-6) sends it")
    )]
    Portals {
        /// The InputCapture prompt.
        capture: Answer,
        /// The RemoteDesktop prompt.
        remote: Answer,
    },
    /// The Transfers page: the landing folder and every transfer, newest first, replacing
    /// the last list. Sent when one starts or ends, and while any runs (M4-4).
    Transfers {
        /// Where received files land, as the page spells it.
        folder: String,
        /// Every transfer the page shows.
        transfers: Vec<TransferView>,
    },
    /// The Layout page: the layout and the names of the PCs in it, replacing the last. Sent
    /// whenever either changes (M2-9).
    Layout {
        /// Every PC's place and monitors.
        layout: Layout,
        /// The PCs in it, as the page names them.
        pcs: Vec<LayoutPc>,
    },
    /// The MCP page and the agent pairing prompt (M9-6): the switches, the paired agents,
    /// Agent pairing, the log, and agents asking to pair.
    Mcp(Box<McpUpdate>),
    /// An agent took control of this PC, or `None` once its control ended: the banner, the
    /// border and the tray dot (M9-6).
    AgentControl(Option<Controlling>),
    /// Each paired PC's platform and Command and Ctrl switch, for the PCs whose platform is
    /// known, replacing the last list (M10-13).
    Keys(Vec<PcKeys>),
}

/// What the window asks of the core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShellCommand {
    /// Pause or resume sharing.
    SetPaused(bool),
    /// Make this PC discoverable.
    MakeDiscoverable,
    /// Open or shut the discoverable window: the Discoverable switch on Pairing.
    SetDiscoverable(bool),
    /// Rename this PC.
    SetName(String),
    /// Ask the nearby PC with this fingerprint to pair.
    Connect(Fingerprint),
    /// Stop waiting for the PC asked last.
    CancelConnect,
    /// Answer an approve prompt.
    Answer {
        /// The prompt, as [`PairPrompt::prompt`] named it.
        prompt: u64,
        /// Approve, or decline.
        approve: bool,
    },
    /// Delete the pairing with this PC, here and on it.
    Unpair(Fingerprint),
    /// Save the Appearance setting.
    SetAppearance(Appearance),
    /// Show this portal prompt now; the user pressed the first-start page's button.
    AskPortal(Prompt),
    /// The user pressed something on the Transfers page.
    Transfer(TransferAction),
    /// The user dropped a PC somewhere else on the Layout page: save and share this layout.
    Layout(Layout),
    /// The user pressed something on the MCP page or the agent pairing prompt (M9-6).
    Mcp(McpAction),
    /// Stop on the agent banner: end the agent's control now (M9-6).
    StopAgent,
    /// Turn a paired PC's Command and Ctrl switch on or off, and save it (M10-13).
    SetCommandCtrlSwap {
        /// The paired PC.
        pc: Fingerprint,
        /// On: Command and Ctrl swap on this PC's keys going to it.
        on: bool,
    },
    /// The user quit JControl.
    Quit,
}

/// The window's end of the link.
pub(crate) struct ShellLink {
    /// Updates from the core.
    pub updates: Receiver<ShellUpdate>,
    /// Commands to the core.
    pub commands: Sender<ShellCommand>,
    /// Filled once the window exists, so an update wakes it.
    pub waker: Arc<OnceLock<Context>>,
}

/// The core's end of the link.
pub(crate) struct CoreLink {
    /// Updates to the window.
    pub updates: Updates,
    /// Commands from the window.
    pub commands: Receiver<ShellCommand>,
}

/// Sends updates to the window. Clones send to the same window.
#[derive(Clone)]
pub(crate) struct Updates {
    tx: Sender<ShellUpdate>,
    waker: Arc<OnceLock<Context>>,
}

impl Updates {
    /// Sends an update and wakes the window, even while it is hidden.
    pub(crate) fn send(&self, update: ShellUpdate) -> Result<(), SendError<ShellUpdate>> {
        self.tx.send(update)?;
        if let Some(ctx) = self.waker.get() {
            ctx.request_repaint();
        }
        Ok(())
    }
}

#[cfg(test)]
impl CoreLink {
    /// Sends an update and wakes the window.
    pub(crate) fn send(&self, update: ShellUpdate) -> Result<(), SendError<ShellUpdate>> {
        self.updates.send(update)
    }
}

/// A connected pair of ends.
pub(crate) fn pair() -> (ShellLink, CoreLink) {
    let (up_tx, up_rx) = mpsc::channel();
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let waker = Arc::new(OnceLock::new());
    (
        ShellLink {
            updates: up_rx,
            commands: cmd_tx,
            waker: Arc::clone(&waker),
        },
        CoreLink {
            updates: Updates { tx: up_tx, waker },
            commands: cmd_rx,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_and_commands_cross() {
        let (shell, core) = pair();
        core.send(ShellUpdate::Paused(true)).expect("send");
        assert_eq!(shell.updates.try_recv(), Ok(ShellUpdate::Paused(true)));
        shell
            .commands
            .send(ShellCommand::MakeDiscoverable)
            .expect("send");
        assert_eq!(core.commands.try_recv(), Ok(ShellCommand::MakeDiscoverable));
    }

    #[test]
    fn an_update_wakes_the_window() {
        let (shell, core) = pair();
        let ctx = Context::default();
        assert!(shell.waker.set(ctx.clone()).is_ok());
        core.send(ShellUpdate::Paused(false)).expect("send");
        assert!(ctx.has_requested_repaint());
    }
}
