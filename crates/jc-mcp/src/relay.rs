//! What `jcontrol mcp` and the JControl process say to each other over the local channel.
//!
//! An agent's MCP client starts `jcontrol mcp`, which holds no state: each tool call becomes
//! one [`Call`] to the running JControl process, which acts on it (or relays it to a peer
//! over its existing session) and answers with one [`Reply`] (ADR-0017 › Decision).
//!
//! Before any call, the agent proves it holds its key: [`ToMain::Hello`] names its public
//! key, the process answers [`FromMain::Challenge`], and [`ToMain::Proof`] signs it
//! ([`crate::agent_key`]). The process then says where the agent stands with
//! [`FromMain::Status`]. Only an [`AgentStatus::Approved`] agent's calls are acted on.
//!
//! For a local agent these types never leave the PC: the messages a PC relays to a peer are
//! `jc-proto`'s. A network agent (ADR-0024) sends the same frames over its QUIC link, after
//! the link's hellos agree on `PROTOCOL_VERSION`; so a change here that alters their
//! encoding bumps both [`LOCAL_VERSION`] and `PROTOCOL_VERSION` (R-NET-002).

use jc_proto::msg::{AgentAction, AgentRefusal, AgentWindow, Monitors, WindowPlace};
use serde::{Deserialize, Serialize};

/// The local channel's own version, which [`ToMain::Hello`] carries. The process refuses a
/// `jcontrol mcp` of another version ([`AgentStatus::WrongVersion`]); both come from one
/// install, so they differ only while an update is half done.
pub const LOCAL_VERSION: u16 = 4;

/// The longest agent name the process accepts, in characters.
pub const MAX_NAME_CHARS: usize = 64;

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
    /// The user removed this key's agent: this PC never approves the key again. The agent
    /// makes a new key under the same name and asks to pair with that.
    Removed,
    /// The agent is paired, but the program that started this `jcontrol mcp` isn't the one
    /// it was paired from (ADR-0018): the connection is refused, and logged.
    WrongLauncher,
    /// The program that started this `jcontrol mcp` couldn't be identified, or the channel's
    /// other end isn't this JControl's own `jcontrol`: the agent is never paired or served.
    UnknownLauncher,
    /// A network agent (ADR-0024), but this PC's "Agents from other machines on my network"
    /// switch is off: it is neither paired nor served.
    NetworkOff,
    /// A network agent whose key was approved with another machine's identity, or a key
    /// approved on this PC's own channel arriving over the network: refused, and logged.
    WrongMachine,
}

/// A PC, as named in a tool call: its name or its id from `list_pcs`. The process resolves
/// it among this PC and its paired PCs.
pub type PcRef = String;

/// One tool call.
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Call {
    /// This PC and the paired PCs, which the process answers itself.
    ListPcs,
    /// Every other tool: one of `jc-proto`'s agent actions for one PC. The process acts on
    /// it when the PC is this one, and otherwise sends it to that PC as an
    /// [`AgentRequest`](jc_proto::msg::AgentRequest) over its session.
    Act {
        /// The PC.
        pc: PcRef,
        /// What to do there.
        action: AgentAction,
    },
    /// `send_file` (ADR-0019): sends the file at `path` on this PC into the landing folder
    /// of the PC named. The process reads the file, asks that PC with an
    /// [`AgentAction::SendFile`], and only once it accepts sends the file as a dragged file
    /// goes, or copies it into this PC's own landing folder when it names this PC.
    SendFile {
        /// The PC.
        pc: PcRef,
        /// The file's path on this PC.
        path: String,
    },
    /// `set_clipboard` with an image (ADR-0019): puts the PNG on the clipboard of the PC
    /// named, sending it there in chunks when that is another PC.
    SetClipboardImage {
        /// The PC.
        pc: PcRef,
        /// The image, a PNG file, at most
        /// [`MAX_CLIPBOARD_LEN`](jc_proto::msg::MAX_CLIPBOARD_LEN) bytes.
        png: Vec<u8>,
    },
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

/// One monitor's still image, put back together from its chunks.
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
    /// The answer to [`AgentAction::ListMonitors`], in index order.
    Monitors(Monitors),
    /// The answer to [`AgentAction::Screenshot`].
    Screenshot(Screenshot),
    /// The target PC refused the call.
    Refused {
        /// The target PC's name.
        pc: String,
        /// Why, naming the switch when one refused.
        why: AgentRefusal,
    },
    /// The call failed, such as for a PC no one has named or one that isn't connected, for
    /// a reason the process gives as text.
    Failed(String),
    /// The answer to [`Call::SendFile`]: the file arrived.
    FileSent(FileSent),
    /// The answer to [`AgentAction::ListWindows`], topmost first (ADR-0022).
    Windows(Vec<AgentWindow>),
    /// The answer to [`AgentAction::ScreenshotWindow`] (ADR-0025): the window's image and
    /// where it lies.
    WindowShot {
        /// The image.
        shot: Screenshot,
        /// Where it lies on the target's monitors.
        place: WindowPlace,
    },
}

/// A file `send_file` delivered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSent {
    /// The target PC's name.
    pub pc: String,
    /// The file's length in bytes.
    pub bytes: u64,
    /// Where it landed, as the target spells it: its full path when this PC is the target,
    /// otherwise the target's landing folder, where it took its own name or, when that was
    /// taken, a numbered one such as `name (1).ext`.
    pub landed: String,
    /// Whether `landed` is the file's full path rather than its folder.
    pub exact: bool,
}

#[cfg(test)]
mod tests {
    use jc_proto::codec::{decode, encode};
    use jc_proto::msg::{
        AgentText, Button, Monitor, MonitorPoint, Orientation, Position, ScanCode, Wheel,
    };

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
        round_trip(&ToMain::Call(Call::ListPcs));
        let at = MonitorPoint {
            monitor: 1,
            x: 10,
            y: 20,
        };
        for action in [
            AgentAction::ListMonitors,
            AgentAction::ListWindows,
            AgentAction::ScreenshotWindow { window: 7 },
            AgentAction::FocusWindow { window: 7 },
            AgentAction::Screenshot { monitor: 1 },
            AgentAction::MouseClick {
                at,
                button: Button::Right,
                count: 2,
            },
            AgentAction::Scroll {
                at,
                wheel: Wheel { dx: 0, dy: -240 },
            },
            AgentAction::KeyPress {
                keys: vec![ScanCode(0x1D), ScanCode(0x2E)],
            },
            AgentAction::TypeText {
                text: AgentText("héllo".into()),
            },
        ] {
            round_trip(&ToMain::Call(Call::Act {
                pc: "Desk".into(),
                action,
            }));
        }
        round_trip(&FromMain::Challenge([7; 32]));
        round_trip(&FromMain::Status(AgentStatus::WrongVersion(9)));
        round_trip(&FromMain::Reply(Reply::Pcs(vec![PcInfo {
            id: "5B20 E7D1".into(),
            name: "Desk".into(),
            this_pc: true,
            online: true,
        }])));
        round_trip(&FromMain::Reply(Reply::Monitors(Monitors(vec![Monitor {
            name: "DELL".into(),
            origin: Position { x: -1920, y: 0 },
            width: 1920,
            height: 1080,
            orientation: Orientation::Landscape,
            primary: false,
            scale_percent: 100,
        }]))));
        round_trip(&FromMain::Reply(Reply::Screenshot(Screenshot {
            png: vec![0x89, b'P', b'N', b'G'],
            width: 1,
            height: 1,
        })));
        round_trip(&FromMain::Reply(Reply::Windows(vec![AgentWindow {
            title: "Inbox".into(),
            program: String::new(),
            focused: false,
            monitor: 0,
            x: 1,
            y: 2,
            width: 3,
            height: 4,
            window: 0x0003_04a2,
        }])));
        round_trip(&FromMain::Reply(Reply::WindowShot {
            shot: Screenshot {
                png: vec![0x89, b'P', b'N', b'G'],
                width: 1,
                height: 1,
            },
            place: WindowPlace {
                monitor: 0,
                x: -7,
                y: 0,
            },
        }));
        round_trip(&FromMain::Reply(Reply::Refused {
            pc: "Desk".into(),
            why: AgentRefusal::MouseOff,
        }));
        round_trip(&FromMain::Reply(Reply::Failed("no".into())));
        round_trip(&ToMain::Call(Call::Act {
            pc: "Desk".into(),
            action: AgentAction::SetClipboard {
                text: AgentText("pasted".into()),
            },
        }));
        round_trip(&ToMain::Call(Call::SendFile {
            pc: "Desk".into(),
            path: "C:\\Users\\me\\report.pdf".into(),
        }));
        round_trip(&ToMain::Call(Call::SetClipboardImage {
            pc: "Desk".into(),
            png: vec![0x89, b'P', b'N', b'G'],
        }));
        round_trip(&FromMain::Reply(Reply::FileSent(FileSent {
            pc: "Desk".into(),
            bytes: 1234,
            landed: "/home/me/Downloads/JControl".into(),
            exact: false,
        })));
    }
}
