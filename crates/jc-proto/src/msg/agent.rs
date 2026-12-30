//! The relayed agent messages (ADR-0015): an AI agent's request, sent by the PC it runs on
//! to a paired PC, the target's answer, and the news that an agent was approved or removed.
//!
//! An agent reaches PCs only through its **host**: the PC it runs on, through `jcontrol mcp`,
//! or for an agent on another machine (ADR-0024), the PC it connected to. A request for the
//! host itself never crosses the wire. A request for another PC goes as an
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
//! An image an agent puts on the target's clipboard (ADR-0019) goes the other way: an
//! [`AgentAction::SetClipboardImage`] request naming its length, then
//! [`Agent::ClipboardChunk`]s carrying the request's id, and the target answers once the
//! last byte is in.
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

/// The most bytes of UTF-8 text one [`AgentAction::SetClipboard`] carries (ADR-0019). A
/// target refuses a longer one. It fits one frame with room to spare.
pub const MAX_AGENT_CLIPBOARD_LEN: usize = 512 * 1024;

/// The longest file name one [`AgentAction::SendFile`] offers, in bytes. A target refuses a
/// longer one.
pub const MAX_AGENT_FILE_NAME_LEN: usize = 255;

/// The most windows one [`AgentReply::Windows`] lists (ADR-0022). A receiver refuses more;
/// a target lists the first ones, topmost first.
pub const MAX_AGENT_WINDOWS: usize = 256;

/// The longest window title or program name one [`AgentWindow`] carries, in bytes. A
/// receiver refuses a longer one; a target cuts it at a character boundary.
pub const MAX_WINDOW_TEXT_LEN: usize = 256;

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

/// One top-level window on the target's screen, as [`AgentAction::ListWindows`] lists it
/// (ADR-0022): where it is, in the same monitor pixels a screenshot of that monitor has.
///
/// Its `Debug` form shows the title's and program's length, never their text, which may
/// say what the user is reading or writing.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AgentWindow {
    /// The window's title, at most [`MAX_WINDOW_TEXT_LEN`] bytes. Untrusted text.
    pub title: String,
    /// The name of the program it belongs to, such as `notepad.exe` or `firefox`, at most
    /// [`MAX_WINDOW_TEXT_LEN`] bytes. Untrusted text; empty when the target can't tell.
    pub program: String,
    /// Whether it has the keyboard focus.
    pub focused: bool,
    /// The index, in the target's [`Monitors`] list, of the monitor it is mostly on.
    pub monitor: u16,
    /// Its left edge, in pixels from that monitor's left edge.
    pub x: u32,
    /// Its top edge, in pixels from that monitor's top edge.
    pub y: u32,
    /// Its width in pixels, cut to that monitor.
    pub width: u32,
    /// Its height in pixels, cut to that monitor.
    pub height: u32,
    /// The target's own id for it (ADR-0025): the `HWND` on Windows, the `XID` on X11, the
    /// `CGWindowID` on macOS. The same while the window exists; it means nothing on
    /// another PC. [`AgentAction::ScreenshotWindow`] and [`AgentAction::FocusWindow`] name
    /// a window by it.
    pub window: u64,
}

/// Where the image a [`AgentAction::ScreenshotWindow`] returns lies (ADR-0025): the window's
/// whole rectangle, its top-left corner given in the pixels of the monitor it is mostly on,
/// with the image's own width and height. A pixel `(px, py)` of the image is the point
/// `(x + px, y + py)` of that monitor, which may lie off it where the window does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WindowPlace {
    /// The index, in the target's [`Monitors`] list, of the monitor it is mostly on.
    pub monitor: u16,
    /// Its left edge, in pixels from that monitor's left edge; negative when it starts left
    /// of it.
    pub x: i32,
    /// Its top edge, in pixels from that monitor's top edge; negative when it starts above
    /// it.
    pub y: i32,
}

impl fmt::Debug for AgentWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "AgentWindow {{ window {}, monitor {}: {}x{} at ({}, {}), focused: {}, title: {} \
             bytes, program: {} bytes }}",
            self.window,
            self.monitor,
            self.width,
            self.height,
            self.x,
            self.y,
            self.focused,
            self.title.len(),
            self.program.len()
        )
    }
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
    /// Puts text on the target's clipboard, at most [`MAX_AGENT_CLIPBOARD_LEN`] bytes
    /// (ADR-0019). Needs the clipboard switch.
    SetClipboard {
        /// What goes on the clipboard.
        text: AgentText,
    },
    /// Asks the target to take a file from the agent's PC into its landing folder
    /// (ADR-0019). Needs the files switch. The target answers
    /// [`AgentReply::FileAccepted`]; only then does the host send the file, on a transfer
    /// stream of the same session, as a dragged file goes.
    SendFile {
        /// The file's name, at most [`MAX_AGENT_FILE_NAME_LEN`] bytes. Untrusted text: the
        /// target lands it under a safe name.
        name: String,
        /// Its length in bytes.
        len: u64,
    },
    /// Puts an image on the target's clipboard (ADR-0019): `len` bytes of a PNG file follow
    /// in [`Agent::ClipboardChunk`]s carrying the request's id, at most
    /// [`MAX_CLIPBOARD_LEN`](super::clipboard::MAX_CLIPBOARD_LEN). Needs the clipboard switch. The target answers once every
    /// byte is in, or at once when it refuses.
    SetClipboardImage {
        /// The PNG file's length in bytes.
        len: u32,
    },
    /// The target's top-level windows on screen now, topmost first, answered with
    /// [`AgentReply::Windows`] (ADR-0022). Needs the screenshots switch, since a title can
    /// say as much as the window shows.
    ListWindows,
    /// One still image of one window's own pixels, even where other windows cover it,
    /// answered with an [`AgentReply::WindowScreenshot`] and its chunks (ADR-0025). Needs
    /// the screenshots switch.
    ScreenshotWindow {
        /// The window's id from [`AgentWindow::window`].
        window: u64,
    },
    /// Restores a window if it is minimized and brings it to the front with the keyboard
    /// focus (ADR-0025). An act: needs the mouse switch, since a click on it does the same.
    FocusWindow {
        /// The window's id from [`AgentWindow::window`].
        window: u64,
    },
}

impl AgentAction {
    /// The switch under "Allow agents" this action needs as well, or `None` for
    /// [`AgentAction::ListMonitors`], which needs only "Allow agents".
    #[must_use]
    pub const fn ability(&self) -> Option<AgentRefusal> {
        match self {
            Self::ListMonitors => None,
            Self::Screenshot { .. } | Self::ListWindows | Self::ScreenshotWindow { .. } => {
                Some(AgentRefusal::ScreenshotsOff)
            }
            Self::MouseMove { .. }
            | Self::FocusWindow { .. }
            | Self::MouseClick { .. }
            | Self::MouseDrag { .. }
            | Self::Scroll { .. } => Some(AgentRefusal::MouseOff),
            Self::KeyPress { .. } | Self::TypeText { .. } => Some(AgentRefusal::KeyboardOff),
            Self::SetClipboard { .. } | Self::SetClipboardImage { .. } => {
                Some(AgentRefusal::ClipboardOff)
            }
            Self::SendFile { .. } => Some(AgentRefusal::FilesOff),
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
    /// The request is over a limit: [`MAX_TYPED_TEXT_LEN`], [`MAX_CHORD_KEYS`],
    /// [`MAX_AGENT_CLIPBOARD_LEN`], [`MAX_AGENT_FILE_NAME_LEN`], [`MAX_CLIPBOARD_LEN`](super::clipboard::MAX_CLIPBOARD_LEN) for an
    /// image, or a click count of 0.
    TooLarge,
    /// The target's clipboard switch is off (ADR-0019).
    ClipboardOff,
    /// The target's files switch is off (ADR-0019).
    FilesOff,
    /// The target's "Agents from other machines on my network" switch is off (ADR-0024).
    NetworkOff,
    /// The request names a window the target wouldn't list now, nor one of those minimized
    /// (ADR-0025): it closed, or it is one an agent isn't shown.
    NoSuchWindow,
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
            Self::ClipboardOff => Some("Clipboard"),
            Self::FilesOff => Some("Files"),
            Self::NetworkOff => Some("Agents from other machines on my network"),
            Self::NotApproved
            | Self::StoppedByUser
            | Self::NoSuchMonitor
            | Self::TooLarge
            | Self::NoSuchWindow => None,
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
            Self::NoSuchWindow => "that PC has no such window: list its windows again",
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
    /// The target allows an [`AgentAction::SendFile`]: the host may send the file now.
    FileAccepted {
        /// The request it answers.
        id: u32,
        /// The target's landing folder, as that PC spells it, for the agent to find the
        /// file in. Empty when the target has none it can name.
        folder: String,
    },
    /// The target's windows, in answer to [`AgentAction::ListWindows`] (ADR-0022).
    Windows {
        /// The request it answers.
        id: u32,
        /// The windows, topmost first, at most [`MAX_AGENT_WINDOWS`].
        windows: Vec<AgentWindow>,
    },
    /// A window's screenshot begins, in answer to [`AgentAction::ScreenshotWindow`]
    /// (ADR-0025); its [`Agent::ScreenshotChunk`]s follow, as a monitor's do.
    WindowScreenshot {
        /// The image's size and length, and the request it answers.
        start: ScreenshotStart,
        /// Where the image lies on the target's monitors.
        place: WindowPlace,
    },
}

/// An agent the sender's user approved, which runs on the sender.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ApprovedAgent {
    /// The fingerprint of the agent's public key.
    pub agent: Fingerprint,
    /// The agent's name, as it gave it when it asked to pair. Untrusted text.
    pub name: String,
    /// For a network agent (ADR-0024), the machine it runs on; `None` for an agent running
    /// on the sender itself.
    pub machine: Option<ApprovedMachine>,
}

/// The machine a network agent runs on (ADR-0024): not one of the user's PCs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ApprovedMachine {
    /// The fingerprint of the machine's identity, pinned when the agent was approved.
    pub fingerprint: Fingerprint,
    /// The machine's name, as it gave it. Untrusted text.
    pub name: String,
    /// The address it last connected from, as text, such as `192.168.1.40`.
    pub address: String,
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
    /// The next bytes of the image an [`AgentAction::SetClipboardImage`] request sent to
    /// the receiver announced (ADR-0019), at most [`SCREENSHOT_CHUNK_LEN`] each.
    ClipboardChunk(ScreenshotChunk),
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
            AgentAction::SetClipboard {
                text: AgentText(String::from("pasted ✓")),
            },
            AgentAction::SendFile {
                name: String::from("report é.pdf"),
                len: 10 * 1024 * 1024 * 1024,
            },
            AgentAction::SetClipboardImage { len: 4 },
            AgentAction::ListWindows,
            AgentAction::ScreenshotWindow {
                window: 0x0003_04a2,
            },
            AgentAction::FocusWindow {
                window: u64::from(u32::MAX) + 1,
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
            AgentRefusal::ClipboardOff,
            AgentRefusal::FilesOff,
            AgentRefusal::NetworkOff,
            AgentRefusal::NoSuchWindow,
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
                scale_percent: 100,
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
        round_trip(&Agent::ClipboardChunk(ScreenshotChunk {
            id: 6,
            bytes: vec![0x89, b'P', b'N', b'G'],
        }));
        round_trip(&Agent::Reply(AgentReply::Failed {
            id: 4,
            reason: String::from("capture failed"),
        }));
        round_trip(&Agent::Reply(AgentReply::FileAccepted {
            id: 5,
            folder: String::from("C:\\Users\\jeff\\Downloads\\JControl"),
        }));
        round_trip(&Agent::Reply(AgentReply::Windows {
            id: 7,
            windows: vec![window()],
        }));
        round_trip(&Agent::Reply(AgentReply::WindowScreenshot {
            start: ScreenshotStart {
                id: 8,
                width: 1296,
                height: 736,
                len: 4,
            },
            place: WindowPlace {
                monitor: 1,
                x: -8,
                y: 12,
            },
        }));
    }

    fn window() -> AgentWindow {
        AgentWindow {
            title: String::from("Inbox — Mail"),
            program: String::from("thunderbird"),
            focused: true,
            monitor: 1,
            x: 10,
            y: 20,
            width: 1280,
            height: 720,
            window: 0x0003_04a2,
        }
    }

    #[test]
    fn a_window_never_debugs_its_title() {
        assert_eq!(
            format!("{:?}", window()),
            "AgentWindow { window 197794, monitor 1: 1280x720 at (10, 20), focused: true, \
             title: 14 bytes, program: 11 bytes }"
        );
    }

    #[test]
    fn listing_windows_needs_the_screenshots_switch() {
        assert_eq!(
            AgentAction::ListWindows.ability(),
            Some(AgentRefusal::ScreenshotsOff)
        );
    }

    #[test]
    fn a_window_screenshot_needs_screenshots_and_focusing_one_needs_the_mouse() {
        assert_eq!(
            AgentAction::ScreenshotWindow { window: 1 }.ability(),
            Some(AgentRefusal::ScreenshotsOff)
        );
        assert_eq!(
            AgentAction::FocusWindow { window: 1 }.ability(),
            Some(AgentRefusal::MouseOff)
        );
        assert_eq!(AgentRefusal::NoSuchWindow.switch(), None);
        assert_eq!(
            AgentRefusal::NoSuchWindow.to_string(),
            "that PC has no such window: list its windows again"
        );
    }

    #[test]
    fn approval_and_removal_round_trip() {
        let agent = Fingerprint([3; crate::FINGERPRINT_LEN]);
        round_trip(&Agent::Approved(ApprovedAgent {
            agent,
            name: String::from("Claude Desktop"),
            machine: None,
        }));
        round_trip(&Agent::Approved(ApprovedAgent {
            agent,
            name: String::from("JBrain"),
            machine: Some(ApprovedMachine {
                fingerprint: Fingerprint([9; 32]),
                name: String::from("jbrain"),
                address: String::from("192.168.1.40"),
            }),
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
        assert_eq!(
            AgentAction::SetClipboard {
                text: AgentText(String::new())
            }
            .ability(),
            Some(AgentRefusal::ClipboardOff)
        );
        assert_eq!(
            AgentAction::SendFile {
                name: String::from("a.txt"),
                len: 1
            }
            .ability(),
            Some(AgentRefusal::FilesOff)
        );
        assert_eq!(
            AgentRefusal::FilesOff.to_string(),
            "the \"Files\" switch is off on that PC"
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
