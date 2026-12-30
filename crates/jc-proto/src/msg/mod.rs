//! The wire messages, and [`Message`], the envelope every control-stream frame carries.
//!
//! Each message family has its own module. A family's row adds its variant to [`Message`]
//! **at the end**: `postcard` encodes a variant by its position, so a variant in the middle
//! would change the encoding of every one after it. Any change here bumps
//! [`PROTOCOL_VERSION`](crate::PROTOCOL_VERSION) (R-NET-002).

mod agent;
mod agent_link;
mod clipboard;
mod hello;
mod input;
mod layout;
mod pairing;
mod transfer;

use serde::{Deserialize, Serialize};

pub use agent::{
    Agent, AgentAction, AgentRefusal, AgentReply, AgentRequest, AgentText, AgentWindow,
    ApprovedAgent, ApprovedMachine, MAX_AGENT_CLIPBOARD_LEN, MAX_AGENT_FILE_NAME_LEN,
    MAX_AGENT_WINDOWS, MAX_CHORD_KEYS, MAX_SCREENSHOT_LEN, MAX_TYPED_TEXT_LEN, MAX_WINDOW_TEXT_LEN,
    MonitorPoint, SCREENSHOT_CHUNK_LEN, ScreenshotChunk, ScreenshotStart, WindowPlace,
};
pub use agent_link::{
    AgentLinkHello, AgentLinkOpen, LinkMismatch, MAX_LINK_NAME_LEN, MAX_RELEASE_LEN,
};
pub use clipboard::{
    CLIPBOARD_CHUNK_LEN, Clipboard, ClipboardChunk, ClipboardFormat, ClipboardStart,
    MAX_CLIPBOARD_LEN,
};
pub use clipboard::{ClipboardFile, ClipboardFiles, MAX_CLIPBOARD_FILES, MAX_CLIPBOARD_FILES_LEN};
pub use hello::{Hello, HelloRefused, Platform, VersionMismatch};
pub use input::{
    Activation, Button, ButtonEvent, Input, KeyEvent, PointerMotion, Position, Press, ScanCode,
    Stamp, WHEEL_NOTCH, Wheel,
};
pub use layout::{Arrangement, Place, Revision};
pub use layout::{Monitor, Monitors, Orientation};
pub use pairing::{FINGERPRINT_LEN, Fingerprint, PairRequest, Pairing};
pub use transfer::{
    Chunk, Failure, MAX_CHUNK_LEN, Offer, Refusal, TransferFrame, TransferReply, chunk_data,
    chunk_frame_header,
};

/// One message on a connection's control stream.
///
/// The first two variants are frozen ([`hello`](self::hello)), so any two versions can
/// exchange them. Add new variants at the end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Message {
    /// The first message each side sends. Frozen at position 0.
    Hello(Hello),
    /// The answer to a [`Hello`] whose version isn't spoken. Frozen at position 1.
    HelloRefused(HelloRefused),
    /// Pairing request, approve, decline and unpair.
    Pairing(Pairing),
    /// Pointer, button, wheel and key events, and the enter and leave that hand them over.
    Input(Input),
    /// The sender's monitor list.
    Monitors(Monitors),
    /// A copy from the sender's clipboard, in chunks.
    Clipboard(Clipboard),
    /// Where every PC the sender knows sits, as the user last arranged them.
    Arrangement(Arrangement),
    /// An agent's request relayed from the PC it runs on, the answer, and agent approvals
    /// and removals (ADR-0015).
    Agent(Agent),
    /// The sender's operating system, sent right behind its [`Hello`] (ADR-0023).
    Platform(Platform),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode_frame, encode, encode_frame};

    #[test]
    fn every_envelope_round_trips_through_a_frame() {
        let messages = [
            Message::Hello(Hello::ours()),
            Message::HelloRefused(HelloRefused {
                speaks: 1,
                received: 2,
            }),
            Message::Pairing(Pairing::Request(PairRequest {
                name: String::from("laptop"),
                fingerprint: Fingerprint([1; FINGERPRINT_LEN]),
            })),
            Message::Pairing(Pairing::Approve),
            Message::Pairing(Pairing::Decline),
            Message::Pairing(Pairing::Unpair),
            Message::Input(Input::Leave),
            Message::Input(Input::Key(KeyEvent {
                key: ScanCode(0xE048),
                press: Press::Down,
            })),
            Message::Monitors(Monitors(vec![Monitor {
                name: String::from("main"),
                origin: Position { x: 0, y: 0 },
                width: 2560,
                height: 1440,
                orientation: Orientation::Landscape,
                primary: true,
                scale_percent: 100,
            }])),
            Message::Clipboard(Clipboard::Start(ClipboardStart {
                id: 1,
                format: ClipboardFormat::Png,
                len: 4,
            })),
            Message::Clipboard(Clipboard::Chunk(ClipboardChunk {
                id: 1,
                bytes: vec![0x89, b'P', b'N', b'G'],
            })),
            Message::Arrangement(Arrangement {
                revision: Revision {
                    number: 2,
                    editor: [9; FINGERPRINT_LEN],
                },
                places: vec![Place {
                    pc: Fingerprint([9; FINGERPRINT_LEN]),
                    x: -2560,
                    y: 0,
                }],
            }),
            Message::Agent(Agent::Request(AgentRequest {
                id: 1,
                agent: Fingerprint([4; FINGERPRINT_LEN]),
                action: AgentAction::Screenshot { monitor: 0 },
            })),
            Message::Agent(Agent::Removed(Fingerprint([4; FINGERPRINT_LEN]))),
            Message::Platform(Platform::Mac),
            Message::Platform(Platform::Windows),
        ];
        let mut stream = Vec::new();
        for message in &messages {
            stream.extend(encode_frame(message).expect("encodes"));
        }
        let mut rest = stream.as_slice();
        for expected in &messages {
            let (got, used) = decode_frame::<Message>(rest)
                .expect("decodes")
                .expect("whole frame");
            assert_eq!(&got, expected);
            rest = &rest[used..];
        }
        assert!(rest.is_empty());
    }

    /// The frozen hello encodings, byte for byte. If this fails, a change broke the one
    /// exchange every version must be able to read: put it back.
    #[test]
    fn the_hello_encodings_are_frozen() {
        let hello = Message::Hello(Hello {
            protocol_version: 300,
        });
        assert_eq!(encode(&hello).expect("encodes"), [0x00, 0xac, 0x02]);
        let refused = Message::HelloRefused(HelloRefused {
            speaks: 1,
            received: 2,
        });
        assert_eq!(encode(&refused).expect("encodes"), [0x01, 0x01, 0x02]);
    }
}
