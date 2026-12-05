//! The channels between the window and the core. The window never locks the core's state:
//! the core sends it [`ShellUpdate`]s and it answers with [`ShellCommand`]s
//! (ARCHITECTURE › Process model).

use std::sync::mpsc::{self, Receiver, SendError, Sender};
use std::sync::{Arc, OnceLock};

use eframe::egui::Context;

use crate::ui::pages::onboarding::{Answer, Prompt};
use crate::ui::theme::Appearance;

/// A fingerprint as the window shows it: 8 hex characters and four colour squares
/// (design/gui-decisions.md, decision 3). The window derives neither: the wiring fills it from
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
    /// The name the PC gave itself.
    pub name: String,
    /// Its fingerprint.
    pub fingerprint: ShownFingerprint,
    /// Whether the encrypted link to it is up.
    pub connected: bool,
}

/// What the core tells the window.
#[cfg_attr(not(test), expect(dead_code, reason = "the core sends once wired"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShellUpdate {
    /// This PC's own fingerprint.
    Identity {
        /// This PC's fingerprint.
        fingerprint: ShownFingerprint,
    },
    /// Every paired PC, replacing the last list.
    Pairings(Vec<PcSummary>),
    /// Whether sharing is paused.
    Paused(bool),
    /// The saved Appearance setting.
    Appearance(Appearance),
    /// Where the Wayland portal prompts stand. Only a Wayland session sends it, and the
    /// first one opens the first-start page while a prompt is not yet allowed.
    Portals {
        /// The InputCapture prompt.
        capture: Answer,
        /// The RemoteDesktop prompt.
        remote: Answer,
    },
}

/// What the window asks of the core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShellCommand {
    /// Pause or resume sharing.
    SetPaused(bool),
    /// Make this PC discoverable.
    MakeDiscoverable,
    /// Save the Appearance setting.
    SetAppearance(Appearance),
    /// Show this portal prompt now; the user pressed the first-start page's button.
    AskPortal(Prompt),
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
#[cfg_attr(not(test), expect(dead_code, reason = "the core reads it once wired"))]
pub(crate) struct CoreLink {
    updates: Sender<ShellUpdate>,
    /// Commands from the window.
    pub commands: Receiver<ShellCommand>,
    waker: Arc<OnceLock<Context>>,
}

#[cfg_attr(not(test), expect(dead_code, reason = "the core sends once wired"))]
impl CoreLink {
    /// Sends an update and wakes the window, even while it is hidden.
    pub(crate) fn send(&self, update: ShellUpdate) -> Result<(), SendError<ShellUpdate>> {
        self.updates.send(update)?;
        if let Some(ctx) = self.waker.get() {
            ctx.request_repaint();
        }
        Ok(())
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
            updates: up_tx,
            commands: cmd_rx,
            waker,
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
