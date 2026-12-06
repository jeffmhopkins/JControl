//! The relayed agent messages (ADR-0015): an AI agent's request, sent by the PC it runs on
//! to a paired PC, the target's answer, and the news that an agent was approved or removed.
//!
//! An agent reaches PCs only through `jcontrol mcp` on the PC it runs on, its **host**. A
//! request for the host itself never crosses the wire. A request for another PC goes as an
//! [`AgentRequest`] over the existing session with that PC, and the target answers it with
//! one [`AgentReply`] carrying the request's id. A screenshot comes back as a
//! [`ScreenshotStart`] followed by [`ScreenshotChunk`]s of at most [`SCREENSHOT_CHUNK_LEN`]
//! bytes each, as the clipboard sends a copy, so input on the same control stream can go
//! between them.
//!
//! None of these carries trust by itself. The target acts only on a request from a paired PC
//! (R-NET-003), for an agent its own list says was approved on that PC, and only while its
//! own switches allow the action; otherwise it answers [`AgentReply::Refused`] naming the
//! switch that refused. An agent is an id, the [`Fingerprint`] of its public key, the same
//! SHA-256 digest a PC's certificate has.
//!
//! Neither typed text nor screenshot bytes show in a `Debug` form: [`AgentText`] and
//! [`ScreenshotChunk`] show their size only, as the audit log keeps them.

use core::fmt;

use serde::{Deserialize, Serialize};

use super::input::{Button, ScanCode, Wheel};
use super::layout::Monitors;
use super::pairing::Fingerprint;

/// The most bytes one [`ScreenshotChunk`] carries. A receiver refuses a longer chunk.
pub const SCREENSHOT_CHUNK_LEN: usize = 64 * 1024;

/// The largest screenshot sent, in bytes of its PNG file. A bigger one is answered with
/// [`AgentReply::Failed`] instead.
pub const MAX_SCREENSHOT_LEN: u32 = 64 * 1024 * 1024;

/// The most bytes of UTF-8 text one [`AgentAction::TypeText`] carries. A target refuses a
/// longer one.
pub const MAX_TYPED_TEXT_LEN: usize = 16 * 1024;

/// The most keys one [`AgentAction::KeyPress`] holds down at once. A target refuses more.
pub const MAX_CHORD_KEYS: usize = 8;

/// A point on one monitor of the target PC, in that monitor's physical pixels from its
/// top-left corner: the pixel an agent sees in a [`AgentAction::Screenshot`] of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MonitorPoint {
    /// The monitor's index in the target's [`Monitors`] list.
    pub monitor: u16,
    /// Pixels right of the monitor's left edge.
    pub x: u32,
    /// Pixels below the monitor's top edge.
    pub y: u32,
}

/// Text an agent types. Its `Debug` form shows the length, never the text, which may be
/// private.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AgentText(pub String);

impl fmt::Debug for AgentText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AgentText({} bytes)", self.0.len())
    }
}

/// What an agent asks a PC to do: one MCP tool call, but `list_pcs`, which its host answers.
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AgentAction {
    /// The target's monitors, answered with [`AgentReply::Monitors`]. Needs only the
    /// "Allow agents" switch.
    ListMonitors,
    /// One still image of one monitor, answered with a [`ScreenshotStart`] and its chunks.
    /// Needs the screenshots switch.
    Screenshot {
        /// The monitor's index in the target's [`Monitors`] list.
        monitor: u16,
    },
    /// Moves the pointer to a point. Needs the mouse switch.
    MouseMove {
        /// Where the pointer goes.
        to: MonitorPoint,
    },
    /// Moves the pointer to a point and clicks a button there. Needs the mouse switch.
    MouseClick {
        /// Where the click lands.
        at: MonitorPoint,
        /// Which button.
        button: Button,
        /// How many clicks, 1 for a single click and 2 for a double click.
        count: u8,
    },
    /// Presses a button at one point, moves to another and releases it there. Needs the
    /// mouse switch.
    MouseDrag {
        /// Where the button goes down.
        from: MonitorPoint,
        /// Where it comes up.
        to: MonitorPoint,
        /// Which button.
        button: Button,
    },
    /// Moves the pointer to a point and turns the wheel there. Needs the mouse switch.
    Scroll {
        /// Where the pointer is while it scrolls.
        at: MonitorPoint,
        /// How far, in 120ths of a notch, as the user's own wheel.
        wheel: Wheel,
    },
    /// Presses keys down in order, then releases them in reverse, such as `Ctrl+C`. At most
    /// [`MAX_CHORD_KEYS`]. Needs the keyboard switch.
    KeyPress {
        /// The keys, by scan code, in the order they go down.
        keys: Vec<ScanCode>,
    },
    /// Types text as the user's keyboard would, at most [`MAX_TYPED_TEXT_LEN`] bytes. Needs
    /// the keyboard switch.
    TypeText {
        /// What to type.
        text: AgentText,
    },
}

impl AgentAction {
    /// The switch under "Allow agents" this action needs as well, or `None` for
    /// [`AgentAction::ListMonitors`], which needs only "Allow agents".
    #[must_use]
    pub const fn ability(&self) -> Option<AgentRefusal> {
        match self {
            Self::ListMonitors => None,
            Self::Screenshot { .. } => Some(AgentRefusal::ScreenshotsOff),
            Self::MouseMove { .. }
            | Self::MouseClick { .. }
            | Self::MouseDrag { .. }
            | Self::Scroll { .. } => Some(AgentRefusal::MouseOff),
            Self::KeyPress { .. } | Self::TypeText { .. } => Some(AgentRefusal::KeyboardOff),
        }
    }
}

/// An agent's request, sent by its host to the PC it targets.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AgentRequest {
    /// Names this request's reply. The host picks it; it differs from the requests still
    /// waiting for a reply on the same session.
    pub id: u32,
    /// The agent asking: the fingerprint of its public key.
    pub agent: Fingerprint,
    /// What it asks.
    pub action: AgentAction,
}

/// Why a target refused a request. Each but the last few names the switch that refused it,
/// so the agent can tell its user which one to turn on.
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AgentRefusal {
    /// The target's "Allow agents to control this PC" switch is off.
    AgentsOff,
    /// The target's screenshots switch is off.
    ScreenshotsOff,
    /// The target's mouse switch is off.
    MouseOff,
    /// The target's keyboard switch is off.
    KeyboardOff,
    /// The target's "Agents on my other PCs" switch is off.
    OtherPcsOff,
    /// The target doesn't know the agent as approved on the PC that sent the request.
    NotApproved,
    /// The target's user took control back: Stop, `Ctrl+Alt+Esc` or their own mouse or
    /// keyboard.
    StoppedByUser,
    /// The request names a monitor the target doesn't have, or a point off it.
    NoSuchMonitor,
    /// The request is over a limit: [`MAX_TYPED_TEXT_LEN`], [`MAX_CHORD_KEYS`], or a click
    /// count of 0.
    TooLarge,
}

impl AgentRefusal {
    /// The name of the switch that refused, as the target's settings window shows it, or
    /// `None` when no switch did.
    #[must_use]
    pub const fn switch(self) -> Option<&'static str> {
        match self {
            Self::AgentsOff => Some("Allow agents to control this PC"),
            Self::ScreenshotsOff => Some("Screenshots"),
            Self::MouseOff => Some("Mouse"),
            Self::KeyboardOff => Some("Keyboard"),
            Self::OtherPcsOff => Some("Agents on my other PCs"),
            Self::NotApproved | Self::StoppedByUser | Self::NoSuchMonitor | Self::TooLarge => None,
        }
    }
}

impl fmt::Display for AgentRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(switch) = self.switch() {
            return write!(f, "the \"{switch}\" switch is off on that PC");
        }
        f.write_str(match self {
            Self::NotApproved => "this agent is not approved on that PC",
            Self::StoppedByUser => "the user took control back on that PC",
            Self::NoSuchMonitor => "that PC has no such monitor, or the point is off it",
            _ => "the request is over a limit",
        })
    }
}

/// A screenshot begins: `len` bytes of a PNG file follow in [`ScreenshotChunk`]s carrying
/// the request's id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ScreenshotStart {
    /// The [`AgentRequest::id`] it answers.
    pub id: u32,
    /// The image's width in physical pixels.
    pub width: u32,
    /// The image's height in physical pixels.
    pub height: u32,
    /// How many bytes follow, at most [`MAX_SCREENSHOT_LEN`].
    pub len: u32,
}

/// The next bytes of the screenshot answering request `id`, in order.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ScreenshotChunk {
    /// The [`AgentRequest::id`] the screenshot answers.
    pub id: u32,
    /// At most [`SCREENSHOT_CHUNK_LEN`] bytes.
    pub bytes: Vec<u8>,
}

impl fmt::Debug for ScreenshotChunk {
    /// Shows the size, never the pixels.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ScreenshotChunk {{ id: {}, {} bytes }}",
            self.id,
            self.bytes.len()
        )
    }
}

/// The target's answer to an [`AgentRequest`], carrying its id.
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentReply {
    /// The action was done.
    Done {
        /// The request it answers.
        id: u32,
    },
    /// The target's monitors, in answer to [`AgentAction::ListMonitors`].
    Monitors {
        /// The request it answers.
        id: u32,
        /// The monitors, in the order the indexes in a [`MonitorPoint`] count.
        monitors: Monitors,
    },
    /// A screenshot begins; its chunks follow.
    Screenshot(ScreenshotStart),
    /// The target refused the request.
    Refused {
        /// The request it answers.
        id: u32,
        /// Why, naming the switch when one refused.
        refusal: AgentRefusal,
    },
    /// The target allowed the request but couldn't do it, such as a capture the OS failed.
    Failed {
        /// The request it answers.
        id: u32,
        /// What went wrong, for the agent to show. Holds no typed text or pixels.
        reason: String,
    },
}

/// An agent the sender's user approved, which runs on the sender.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ApprovedAgent {
    /// The fingerprint of the agent's public key.
    pub agent: Fingerprint,
    /// The agent's name, as it gave it when it asked to pair. Untrusted text.
    pub name: String,
}

/// The agent messages.
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Agent {
    /// An agent running on the sender asks the receiver to act.
    Request(AgentRequest),
    /// The receiver's answer to a request it was sent.
    Reply(AgentReply),
    /// The next bytes of a screenshot a [`AgentReply::Screenshot`] began.
    ScreenshotChunk(ScreenshotChunk),
    /// The sender's user approved an agent that runs on the sender. The receiver records
    /// it with the sender as its host, so it can check later requests against it.
    Approved(ApprovedAgent),
    /// The sender's user removed this agent. The receiver removes it too, refuses it from
    /// then on, and tells its other paired PCs.
    Removed(Fingerprint),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode, encode};
    use crate::msg::{Monitor, Orientation, Position};

    fn round_trip(message: &Agent) {
        let bytes = encode(message).expect("encodes");
        assert_eq!(&decode::<Agent>(&bytes).expect("decodes"), message);
    }

    fn point(monitor: u16, x: u32, y: u32) -> MonitorPoint {
        MonitorPoint { monitor, x, y }
    }

    #[test]
    fn every_request_round_trips() {
        let agent = Fingerprint([0x5a; crate::FINGERPRINT_LEN]);
        let actions = [
            AgentAction::ListMonitors,
            AgentAction::Screenshot { monitor: 1 },
            AgentAction::MouseMove {
                to: point(0, 640, 480),
            },
            AgentAction::MouseClick {
                at: point(1, 10, 20),
                button: Button::Right,
                count: 2,
            },
            AgentAction::MouseDrag {
                from: point(0, 1, 2),
                to: point(1, 3_839, 2_159),
                button: Button::Left,
            },
            AgentAction::Scroll {
                at: point(0, 5, 5),
                wheel: Wheel { dx: 0, dy: -240 },
            },
            AgentAction::KeyPress {
                keys: vec![ScanCode(0x1D), ScanCode(0x2E)],
            },
            AgentAction::TypeText {
                text: AgentText(String::from("Grüße, 世界")),
            },
        ];
        for (id, action) in (1..).zip(actions) {
            round_trip(&Agent::Request(AgentRequest { id, agent, action }));
        }
    }

    #[test]
    fn every_reply_round_trips() {
        let refusals = [
            AgentRefusal::AgentsOff,
            AgentRefusal::ScreenshotsOff,
            AgentRefusal::MouseOff,
            AgentRefusal::KeyboardOff,
            AgentRefusal::OtherPcsOff,
            AgentRefusal::NotApproved,
            AgentRefusal::StoppedByUser,
            AgentRefusal::NoSuchMonitor,
            AgentRefusal::TooLarge,
        ];
        for refusal in refusals {
            round_trip(&Agent::Reply(AgentReply::Refused { id: 9, refusal }));
        }
        round_trip(&Agent::Reply(AgentReply::Done { id: 1 }));
        round_trip(&Agent::Reply(AgentReply::Monitors {
            id: 2,
            monitors: Monitors(vec![Monitor {
                name: String::from("DELL U2720Q"),
                origin: Position { x: -3840, y: 0 },
                width: 3840,
                height: 2160,
                orientation: Orientation::Landscape,
                primary: false,
            }]),
        }));
        round_trip(&Agent::Reply(AgentReply::Screenshot(ScreenshotStart {
            id: 3,
            width: 2560,
            height: 1440,
            len: 4,
        })));
        round_trip(&Agent::ScreenshotChunk(ScreenshotChunk {
            id: 3,
            bytes: vec![0x89, b'P', b'N', b'G'],
        }));
        round_trip(&Agent::Reply(AgentReply::Failed {
            id: 4,
            reason: String::from("capture failed"),
        }));
    }

    #[test]
    fn approval_and_removal_round_trip() {
        let agent = Fingerprint([3; crate::FINGERPRINT_LEN]);
        round_trip(&Agent::Approved(ApprovedAgent {
            agent,
            name: String::from("Claude Desktop"),
        }));
        round_trip(&Agent::Removed(agent));
    }

    #[test]
    fn typed_text_and_pixels_never_debug() {
        let text = format!("{:?}", AgentText(String::from("hunter2")));
        assert_eq!(text, "AgentText(7 bytes)");
        let chunk = format!(
            "{:?}",
            ScreenshotChunk {
                id: 1,
                bytes: vec![0xff; 3],
            }
        );
        assert_eq!(chunk, "ScreenshotChunk { id: 1, 3 bytes }");
    }

    #[test]
    fn each_action_needs_its_switch() {
        assert_eq!(AgentAction::ListMonitors.ability(), None);
        assert_eq!(
            AgentAction::Screenshot { monitor: 0 }.ability(),
            Some(AgentRefusal::ScreenshotsOff)
        );
        assert_eq!(
            AgentAction::MouseMove { to: point(0, 0, 0) }.ability(),
            Some(AgentRefusal::MouseOff)
        );
        assert_eq!(
            AgentAction::TypeText {
                text: AgentText(String::new())
            }
            .ability(),
            Some(AgentRefusal::KeyboardOff)
        );
    }

    #[test]
    fn a_refusal_names_its_switch() {
        assert_eq!(
            AgentRefusal::MouseOff.to_string(),
            "the \"Mouse\" switch is off on that PC"
        );
        assert_eq!(AgentRefusal::NotApproved.switch(), None);
        assert_eq!(
            AgentRefusal::NotApproved.to_string(),
            "this agent is not approved on that PC"
        );
    }
}
