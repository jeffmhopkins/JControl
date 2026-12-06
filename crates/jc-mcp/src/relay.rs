//! What `jcontrol mcp` and the JControl process say to each other over the local channel.
//!
//! An agent's MCP client starts `jcontrol mcp`, which holds no state: each tool call becomes
//! one [`Call`] to the running JControl process, which acts on it (or relays it to a peer
//! over its existing session) and answers with one [`Reply`] (ADR-0015 › Decision).
//!
//! Before any call, the agent proves it holds its key: [`ToMain::Hello`] names its public
//! key, the process answers [`FromMain::Challenge`], and [`ToMain::Proof`] signs it
//! ([`crate::agent_key`]). The process then says where the agent stands with
//! [`FromMain::Status`]. Only an [`AgentStatus::Approved`] agent's calls are acted on.
//!
//! These types never leave the PC: the messages a PC relays to a peer are `jc-proto`'s.

use jc_proto::msg::{Button, Monitor, ScanCode};
use serde::{Deserialize, Serialize};

/// The local channel's own version, which [`ToMain::Hello`] carries. The process refuses a
/// `jcontrol mcp` of another version ([`AgentStatus::WrongVersion`]); both come from one
/// install, so they differ only while an update is half done.
pub const LOCAL_VERSION: u16 = 1;

/// The longest agent name the process accepts, in characters.
pub const MAX_NAME_CHARS: usize = 64;

/// The longest text one `type_text` call types, in characters.
pub const MAX_TEXT_CHARS: usize = 4096;

/// Sent by `jcontrol mcp` to the JControl process.
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToMain {
    /// The first message on a connection.
    Hello(Hello),
    /// The answer to [`FromMain::Challenge`]: the agent's signature over it
    /// ([`crate::agent_key::challenge_message`]).
    Proof(Vec<u8>),
    /// A tool call, sent only once the agent is [`AgentStatus::Approved`]. One at a time:
    /// the next waits for this one's [`FromMain::Reply`].
    Call(Call),
}

/// Who the agent is, and whether it asks to pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// [`LOCAL_VERSION`] of the sender.
    pub version: u16,
    /// The agent's name, as the pairing prompt and the banner show it, such as "Claude".
    pub name: String,
    /// The agent's public key: an uncompressed P-384 point
    /// ([`crate::agent_key::AgentKey::public_key`]). Its SHA-256 is the agent's fingerprint.
    pub public_key: Vec<u8>,
    /// Whether an agent this PC doesn't know asks to pair. `jcontrol mcp` asks once, when it
    /// starts; its tool calls don't, so a refused agent's calls never raise a prompt.
    pub ask_to_pair: bool,
}

/// Sent by the JControl process to `jcontrol mcp`.
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromMain {
    /// A fresh random value for the agent to sign.
    Challenge([u8; 32]),
    /// Where the agent stands. After [`AgentStatus::PairingAsked`], a second `Status` follows
    /// once the user answers the prompt, or it closes.
    Status(AgentStatus),
    /// The answer to one [`ToMain::Call`].
    Reply(Reply),
}

/// Where an agent stands with this PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentStatus {
    /// The agent is paired with this PC (approved here, or on a PC this one is paired with):
    /// its calls are acted on, each subject to the target PC's own switches.
    Approved,
    /// This PC doesn't know the agent, and the agent didn't ask to pair.
    NotPaired,
    /// The agent asked to pair and the prompt is on screen; another `Status` follows.
    PairingAsked,
    /// The agent asked to pair, but this PC's **Agent pairing** switch is off.
    PairingOff,
    /// The user pressed Decline, or the prompt closed unanswered.
    Declined,
    /// The process speaks another [`LOCAL_VERSION`], given here.
    WrongVersion(u16),
    /// The agent's signature didn't verify, or its hello was malformed.
    BadProof,
}

/// A point on one monitor, in physical pixels from its top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Point {
    /// Pixels right of the monitor's left edge.
    pub x: u32,
    /// Pixels below the monitor's top edge.
    pub y: u32,
}

/// A PC, as named in a tool call: its name or its id from `list_pcs`. The process resolves
/// it among this PC and its paired PCs.
pub type PcRef = String;

/// One tool call. Every call but [`Call::ListPcs`] names its target PC, and every pointer
/// call its monitor, by its index in [`Reply::Monitors`].
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Call {
    /// This PC and the paired PCs.
    ListPcs,
    /// A PC's monitors.
    ListMonitors {
        /// The PC.
        pc: PcRef,
    },
    /// One still image of one monitor, as PNG. Never a stream.
    Screenshot {
        /// The PC.
        pc: PcRef,
        /// The monitor's index.
        monitor: u32,
    },
    /// Moves the pointer.
    MouseMove {
        /// The PC.
        pc: PcRef,
        /// The monitor's index.
        monitor: u32,
        /// Where to.
        to: Point,
    },
    /// Clicks a button, at a point or where the pointer is.
    MouseClick {
        /// The PC.
        pc: PcRef,
        /// The monitor's index.
        monitor: u32,
        /// Where to click; `None` clicks where the pointer is.
        at: Option<Point>,
        /// Which button.
        button: Button,
        /// 1 for a click, 2 for a double click, 3 for a triple click.
        clicks: u8,
    },
    /// Presses a button at one point, moves to another and releases it there.
    MouseDrag {
        /// The PC.
        pc: PcRef,
        /// The monitor's index.
        monitor: u32,
        /// Where the button goes down.
        from: Point,
        /// Where it comes up.
        to: Point,
        /// Which button.
        button: Button,
    },
    /// Turns the wheel, at a point or where the pointer is.
    Scroll {
        /// The PC.
        pc: PcRef,
        /// The monitor's index.
        monitor: u32,
        /// Where to scroll; `None` scrolls where the pointer is.
        at: Option<Point>,
        /// Notches right; negative is left.
        dx: i32,
        /// Notches down, which scrolls the page down; negative is up.
        dy: i32,
    },
    /// Presses keys together, in order, then releases them in reverse, such as Ctrl+C.
    KeyPress {
        /// The PC.
        pc: PcRef,
        /// The keys, modifiers first ([`crate::keys::parse_chord`]).
        keys: Vec<ScanCode>,
    },
    /// Types text as the PC's user would, whatever its keyboard layout.
    TypeText {
        /// The PC.
        pc: PcRef,
        /// The text, at most [`MAX_TEXT_CHARS`] characters.
        text: String,
    },
}

impl Call {
    /// The PC the call is for, or `None` for [`Call::ListPcs`].
    #[must_use]
    pub fn pc(&self) -> Option<&str> {
        match self {
            Self::ListPcs => None,
            Self::ListMonitors { pc }
            | Self::Screenshot { pc, .. }
            | Self::MouseMove { pc, .. }
            | Self::MouseClick { pc, .. }
            | Self::MouseDrag { pc, .. }
            | Self::Scroll { pc, .. }
            | Self::KeyPress { pc, .. }
            | Self::TypeText { pc, .. } => Some(pc),
        }
    }
}

/// A PC an agent can name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PcInfo {
    /// Its id: the short form of its fingerprint, as JControl's windows show it.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Whether it is the PC `jcontrol mcp` runs on.
    pub this_pc: bool,
    /// Whether it is connected now. A PC that isn't refuses every call but `list_pcs`.
    pub online: bool,
}

/// One monitor's still image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screenshot {
    /// The image, as PNG.
    pub png: Vec<u8>,
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
}

/// The answer to one [`Call`].
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reply {
    /// The input was played.
    Done,
    /// The answer to [`Call::ListPcs`].
    Pcs(Vec<PcInfo>),
    /// The answer to [`Call::ListMonitors`], in index order.
    Monitors(Vec<Monitor>),
    /// The answer to [`Call::Screenshot`].
    Screenshot(Screenshot),
    /// The target PC refused the call.
    Refused {
        /// The target PC's name.
        pc: String,
        /// Why.
        why: Refusal,
    },
    /// The call failed, for a reason the process gives as text.
    Failed(String),
}

/// Why a PC refused an agent's call. Each names the switch, or what else, refused it.
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    /// "Allow agents to control this PC" is off.
    AgentsOff,
    /// Its "Screenshots" switch is off.
    ScreenshotsOff,
    /// Its "Mouse" switch is off.
    MouseOff,
    /// Its "Keyboard" switch is off.
    KeyboardOff,
    /// Its "Agents on my other PCs" switch is off, and the agent runs on another PC.
    OtherPcsOff,
    /// The agent isn't approved on any PC this one is paired with.
    NotApproved,
    /// No PC has that name or id.
    UnknownPc,
    /// The PC has no monitor with that index.
    UnknownMonitor,
    /// The point is outside the monitor.
    OutsideMonitor,
    /// The PC isn't connected.
    Offline,
    /// The PC's user took control back (Stop, `Ctrl+Alt+Esc`, or their own mouse or
    /// keyboard). The agent may try again.
    StoppedByUser,
}

impl Refusal {
    /// Why, in words an agent can act on, naming the switch.
    #[must_use]
    pub const fn explain(self) -> &'static str {
        match self {
            Self::AgentsOff => "its \"Allow agents to control this PC\" switch is off",
            Self::ScreenshotsOff => "its \"Screenshots\" switch for agents is off",
            Self::MouseOff => "its \"Mouse\" switch for agents is off",
            Self::KeyboardOff => "its \"Keyboard\" switch for agents is off",
            Self::OtherPcsOff => "its \"Agents on my other PCs\" switch is off",
            Self::NotApproved => "this agent isn't approved on any PC it is paired with",
            Self::UnknownPc => "no PC has that name or id; call list_pcs",
            Self::UnknownMonitor => "it has no monitor with that index; call list_monitors",
            Self::OutsideMonitor => "the point is outside the monitor; call list_monitors",
            Self::Offline => "it isn't connected",
            Self::StoppedByUser => "its user took back control; try again if they agree",
        }
    }
}

#[cfg(test)]
mod tests {
    use jc_proto::codec::{decode, encode};
    use jc_proto::msg::{Orientation, Position};

    use super::*;

    fn round_trip<T>(value: &T)
    where
        T: Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        let bytes = encode(value).expect("encodes");
        assert_eq!(&decode::<T>(&bytes).expect("decodes"), value);
    }

    #[test]
    fn every_local_message_round_trips() {
        round_trip(&ToMain::Hello(Hello {
            version: LOCAL_VERSION,
            name: "Claude".into(),
            public_key: vec![4; 97],
            ask_to_pair: true,
        }));
        round_trip(&ToMain::Proof(vec![1, 2, 3]));
        let pc = || "Desk".to_owned();
        let at = Point { x: 10, y: 20 };
        for call in [
            Call::ListPcs,
            Call::ListMonitors { pc: pc() },
            Call::Screenshot {
                pc: pc(),
                monitor: 1,
            },
            Call::MouseMove {
                pc: pc(),
                monitor: 0,
                to: at,
            },
            Call::MouseClick {
                pc: pc(),
                monitor: 0,
                at: None,
                button: Button::Right,
                clicks: 2,
            },
            Call::MouseDrag {
                pc: pc(),
                monitor: 0,
                from: at,
                to: Point { x: 0, y: 0 },
                button: Button::Left,
            },
            Call::Scroll {
                pc: pc(),
                monitor: 0,
                at: Some(at),
                dx: 0,
                dy: -3,
            },
            Call::KeyPress {
                pc: pc(),
                keys: vec![ScanCode(0x1D), ScanCode(0x2E)],
            },
            Call::TypeText {
                pc: pc(),
                text: "héllo".into(),
            },
        ] {
            round_trip(&ToMain::Call(call));
        }
        round_trip(&FromMain::Challenge([7; 32]));
        round_trip(&FromMain::Status(AgentStatus::WrongVersion(9)));
        round_trip(&FromMain::Reply(Reply::Pcs(vec![PcInfo {
            id: "5B20 E7D1".into(),
            name: "Desk".into(),
            this_pc: true,
            online: true,
        }])));
        round_trip(&FromMain::Reply(Reply::Monitors(vec![Monitor {
            name: "DELL".into(),
            origin: Position { x: -1920, y: 0 },
            width: 1920,
            height: 1080,
            orientation: Orientation::Landscape,
            primary: false,
        }])));
        round_trip(&FromMain::Reply(Reply::Screenshot(Screenshot {
            png: vec![0x89, b'P', b'N', b'G'],
            width: 1,
            height: 1,
        })));
        round_trip(&FromMain::Reply(Reply::Refused {
            pc: "Desk".into(),
            why: Refusal::MouseOff,
        }));
        round_trip(&FromMain::Reply(Reply::Failed("no".into())));
    }

    #[test]
    fn every_call_but_list_pcs_names_its_pc() {
        assert_eq!(Call::ListPcs.pc(), None);
        assert_eq!(
            Call::TypeText {
                pc: "Desk".into(),
                text: String::new()
            }
            .pc(),
            Some("Desk")
        );
    }

    #[test]
    fn every_refusal_says_why() {
        for why in [
            Refusal::AgentsOff,
            Refusal::ScreenshotsOff,
            Refusal::MouseOff,
            Refusal::KeyboardOff,
            Refusal::OtherPcsOff,
        ] {
            assert!(why.explain().contains("switch"), "{why:?} names its switch");
        }
    }
}
