//! File drag between PCs: files dragged off a crossing edge travel with the pointer, and land
//! on the PC where the button comes up.
//!
//! [`FileDrag`] follows the [`Crossing`](crate::crossing::Crossing) step by step, and reads
//! the local drag through the platform's [`DragDrop`]:
//!
//! - **Leaving.** When a local event takes the pointer away (the holder goes from
//!   [`Holder::Here`] to [`Holder::Away`]) while a mouse button is held, it asks the platform
//!   which files are being dragged. If there are some, it ends the drag on this PC
//!   ([`DragDrop::end_drag`]) and carries the files. This happens before the crossing's own
//!   effects are carried out, since the crossing releases every held button on this PC as
//!   the pointer leaves, and that release must not drop the files at the edge.
//! - **Dropping.** While the pointer is away, the release of the button that held the drag
//!   drops the files on the PC the pointer is on: [`FileDrag::captured`] answers with
//!   [`Dropped`], and [`send_dropped`] starts one transfer per file to that PC, where they
//!   land in JControl's folder under its Downloads.
//! - **Following.** The files follow the pointer: handed on to a third PC, they drop there.
//! - **Abandoning.** Escape while away, or the pointer coming home without a release (it
//!   crossed back, its session closed, JControl stopped), ends the drag with nothing sent.
//!
//! Nothing is sent before the release, so a drag that comes back leaves nothing behind on
//! the other PC. The receiving PC needs nothing from its platform.

mod send;
#[cfg(test)]
mod tests;

use std::path::PathBuf;

use jc_proto::msg::{Button, Press, ScanCode};

use crate::crossing::Holder;
use crate::platform::{CapturedEvent, DragDrop, PlatformError};
use crate::settings::Fingerprint;

pub use send::{OpenTransfer, OutgoingFile, send_dropped};

/// The Escape key, which abandons a drag as it does on the desktop.
pub const ESCAPE: ScanCode = ScanCode(0x0001);

/// Files dropped on a peer: send them to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropped {
    /// The PC the pointer was on at the release.
    pub to: Fingerprint,
    /// The dragged files, as the platform named them.
    pub files: Vec<PathBuf>,
}

/// A drag carried off this PC, waiting for its release.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Carried {
    files: Vec<PathBuf>,
    /// The button that holds the drag; its release drops the files.
    button: Button,
}

/// The file drag of one PC. See the [module docs](self).
#[derive(Debug)]
pub struct FileDrag<D> {
    platform: D,
    /// The buttons the user holds on this PC, in the order they went down, while the pointer
    /// is not away.
    held: Vec<Button>,
    carried: Option<Carried>,
    last_error: Option<PlatformError>,
}

impl<D: DragDrop> FileDrag<D> {
    /// A file drag that reads the local drag through `platform`.
    pub const fn new(platform: D) -> Self {
        Self {
            platform,
            held: Vec::new(),
            carried: None,
            last_error: None,
        }
    }

    /// The files carried off this PC and not yet dropped, if any.
    #[must_use]
    pub fn carried(&self) -> Option<&[PathBuf]> {
        self.carried.as_ref().map(|c| c.files.as_slice())
    }

    /// The last platform call that failed, taken. A drag the platform can't see
    /// ([`PlatformError::Unsupported`]) is not an error: the pointer just crosses without it.
    pub fn take_error(&mut self) -> Option<PlatformError> {
        self.last_error.take()
    }

    /// The local mouse or keyboard did `event`, which took the crossing from `before` to
    /// `after`. Call it after [`Crossing::captured`](crate::crossing::Crossing::captured) has
    /// worked out the event's effects and **before** they are carried out, so a drag leaving
    /// this PC ends here before the crossing releases its button.
    ///
    /// Returns the files to send when this event dropped them on a peer.
    pub fn captured(
        &mut self,
        event: CapturedEvent,
        before: Holder,
        after: Holder,
    ) -> Option<Dropped> {
        let mut dropped = None;
        match before {
            Holder::Away { .. } => dropped = self.while_away(event, after),
            Holder::Here | Holder::Controlled { .. } => {
                if let CapturedEvent::Button(button) = event {
                    match button.press {
                        Press::Down if !self.held.contains(&button.button) => {
                            self.held.push(button.button);
                        }
                        Press::Down => {}
                        Press::Up => self.held.retain(|b| *b != button.button),
                    }
                }
                if matches!((before, after), (Holder::Here, Holder::Away { .. })) {
                    self.leaving();
                }
            }
        }
        self.moved(after);
        dropped
    }

    /// Any other step of the crossing (a peer's message, a session opening or closing, a new
    /// layout, the pointer sent home) left it at `after`. A drag carried away ends, with
    /// nothing dropped, once the pointer is no longer away.
    pub fn moved(&mut self, after: Holder) {
        if !matches!(after, Holder::Away { .. }) {
            self.carried = None;
        }
    }

    /// The pointer is leaving with the buttons in `held` down: carry the dragged files, if
    /// any, and end the drag here.
    fn leaving(&mut self) {
        let held = std::mem::take(&mut self.held);
        // The primary button holds an ordinary drag; any other held one, a drag with it.
        let Some(button) = held
            .iter()
            .copied()
            .find(|b| *b == Button::Left)
            .or_else(|| held.first().copied())
        else {
            return;
        };
        let files = match self.platform.dragged_files() {
            Ok(Some(files)) if !files.is_empty() => files,
            Ok(_) | Err(PlatformError::Unsupported(_)) => return,
            Err(error) => {
                self.last_error = Some(error);
                return;
            }
        };
        if let Err(error) = self.platform.end_drag() {
            self.last_error = Some(error);
        }
        self.carried = Some(Carried { files, button });
    }

    /// While away: the release of the drag's button drops its files where the pointer is;
    /// Escape abandons them.
    fn while_away(&mut self, event: CapturedEvent, after: Holder) -> Option<Dropped> {
        let carried = self.carried.as_ref()?;
        match event {
            CapturedEvent::Button(button)
                if button.button == carried.button && button.press == Press::Up =>
            {
                let carried = self.carried.take()?;
                match after {
                    Holder::Away { peer, .. } => Some(Dropped {
                        to: peer,
                        files: carried.files,
                    }),
                    Holder::Here | Holder::Controlled { .. } => None,
                }
            }
            CapturedEvent::Key(key) if key.key == ESCAPE && key.press == Press::Down => {
                self.carried = None;
                None
            }
            _ => None,
        }
    }
}
