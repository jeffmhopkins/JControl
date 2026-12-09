//! One audit entry as one line of tab-separated fields:
//!
//! ```text
//! <ms since 1970> <agent hex> <agent name> <source PC hex> <action> <target PC hex> <monitor> <outcome> [<machine name> <machine address>]
//! ```
//!
//! The action is the MCP tool's name, followed by `:<width>x<height>` for a screenshot that
//! was taken or `:<n>` for the characters of `type_text`, or `connect` for a refused
//! connection. The monitor is its index, or `-`. The outcome is `done`, `refused:<switch>`,
//! `not_approved`, `failed`, `wrong_launcher`, `wrong_machine` or
//! `wrong_version`. A network agent's entry (ADR-0024) ends with two more fields: its
//! machine's name and address; a line without them is a local agent's. The agent's and the
//! machine's names and the address are the free text; a backslash, tab, carriage return or
//! newline in them is escaped.

use std::fmt::Write as _;
use std::time::{Duration, UNIX_EPOCH};

use jc_net::identity::parse_fingerprint;

use super::{AuditAction, AuditEntry, AuditMachine, AuditOutcome, AuditTarget, ImageSize};
use crate::settings::AgentSwitch;

/// The entry as one line, ending in a newline.
pub(super) fn encode(entry: &AuditEntry) -> String {
    let millis = entry
        .time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    let monitor = entry
        .target
        .monitor
        .map_or_else(|| "-".to_owned(), |m| m.to_string());
    let mut line = String::new();
    // Writing to a String can't fail.
    let _ = writeln!(
        line,
        "{millis}\t{}\t{}\t{}\t{}\t{}\t{monitor}\t{}",
        crate::settings::hex(&entry.agent),
        escape(&entry.agent_name),
        crate::settings::hex(&entry.source_pc),
        action(entry.action),
        crate::settings::hex(&entry.target.pc),
        outcome(entry.outcome),
    );
    if let Some(machine) = &entry.machine {
        line.pop();
        let _ = writeln!(
            line,
            "\t{}\t{}",
            escape(&machine.name),
            escape(&machine.address)
        );
    }
    line
}

/// The entry a line holds, or `None` when it isn't a whole, valid line.
pub(super) fn decode(line: &str) -> Option<AuditEntry> {
    let mut fields = line.split('\t');
    let millis: u64 = fields.next()?.parse().ok()?;
    let agent = parse_fingerprint(fields.next()?).ok()?;
    let agent_name = unescape(fields.next()?)?;
    let source_pc = parse_fingerprint(fields.next()?).ok()?;
    let action = parse_action(fields.next()?)?;
    let pc = parse_fingerprint(fields.next()?).ok()?;
    let monitor = match fields.next()? {
        "-" => None,
        n => Some(n.parse().ok()?),
    };
    let outcome = parse_outcome(fields.next()?)?;
    let machine = match fields.next() {
        None => None,
        Some(name) => Some(AuditMachine {
            name: unescape(name)?,
            address: unescape(fields.next()?)?,
        }),
    };
    if fields.next().is_some() {
        return None;
    }
    Some(AuditEntry {
        time: UNIX_EPOCH.checked_add(Duration::from_millis(millis))?,
        agent,
        agent_name,
        source_pc,
        action,
        target: AuditTarget { pc, monitor },
        outcome,
        machine,
    })
}

fn action(action: AuditAction) -> String {
    match action {
        AuditAction::ListPcs => "list_pcs".to_owned(),
        AuditAction::ListMonitors => "list_monitors".to_owned(),
        AuditAction::Screenshot { size: None } => "screenshot".to_owned(),
        AuditAction::Screenshot {
            size: Some(ImageSize { width, height }),
        } => format!("screenshot:{width}x{height}"),
        AuditAction::MouseMove => "mouse_move".to_owned(),
        AuditAction::MouseClick => "mouse_click".to_owned(),
        AuditAction::MouseDrag => "mouse_drag".to_owned(),
        AuditAction::Scroll => "scroll".to_owned(),
        AuditAction::KeyPress => "key_press".to_owned(),
        AuditAction::TypeText { chars } => format!("type_text:{chars}"),
        AuditAction::Connect => "connect".to_owned(),
        AuditAction::SetClipboard { chars } => format!("set_clipboard:{chars}"),
        AuditAction::SendFile { bytes } => format!("send_file:{bytes}"),
        AuditAction::SetClipboardImage { size: None } => "set_clipboard_image".to_owned(),
        AuditAction::SetClipboardImage {
            size: Some(ImageSize { width, height }),
        } => format!("set_clipboard_image:{width}x{height}"),
        AuditAction::ListWindows { count: None } => "list_windows".to_owned(),
        AuditAction::ListWindows { count: Some(count) } => format!("list_windows:{count}"),
        AuditAction::ScreenshotWindow { size: None } => "screenshot_window".to_owned(),
        AuditAction::ScreenshotWindow {
            size: Some(ImageSize { width, height }),
        } => format!("screenshot_window:{width}x{height}"),
        AuditAction::FocusWindow => "focus_window".to_owned(),
    }
}

fn parse_action(text: &str) -> Option<AuditAction> {
    let (name, size) = match text.split_once(':') {
        Some((name, size)) => (name, Some(size)),
        None => (text, None),
    };
    let plain = |action| size.is_none().then_some(action);
    match name {
        "list_pcs" => plain(AuditAction::ListPcs),
        "list_monitors" => plain(AuditAction::ListMonitors),
        "mouse_move" => plain(AuditAction::MouseMove),
        "mouse_click" => plain(AuditAction::MouseClick),
        "mouse_drag" => plain(AuditAction::MouseDrag),
        "scroll" => plain(AuditAction::Scroll),
        "key_press" => plain(AuditAction::KeyPress),
        "connect" => plain(AuditAction::Connect),
        "focus_window" => plain(AuditAction::FocusWindow),
        "screenshot_window" => Some(AuditAction::ScreenshotWindow {
            size: image_size(size)?,
        }),
        "screenshot" => Some(AuditAction::Screenshot {
            size: image_size(size)?,
        }),
        "set_clipboard_image" => Some(AuditAction::SetClipboardImage {
            size: image_size(size)?,
        }),
        "type_text" => Some(AuditAction::TypeText {
            chars: size?.parse().ok()?,
        }),
        "set_clipboard" => Some(AuditAction::SetClipboard {
            chars: size?.parse().ok()?,
        }),
        "send_file" => Some(AuditAction::SendFile {
            bytes: size?.parse().ok()?,
        }),
        "list_windows" => Some(AuditAction::ListWindows {
            count: match size {
                Some(count) => Some(count.parse().ok()?),
                None => None,
            },
        }),
        _ => None,
    }
}

/// An image's `WxH`, or `Some(None)` when there is none; `None` when it doesn't parse.
fn image_size(size: Option<&str>) -> Option<Option<ImageSize>> {
    let Some(size) = size else {
        return Some(None);
    };
    let (w, h) = size.split_once('x')?;
    Some(Some(ImageSize {
        width: w.parse().ok()?,
        height: h.parse().ok()?,
    }))
}

fn outcome(outcome: AuditOutcome) -> String {
    match outcome {
        AuditOutcome::Done => "done".to_owned(),
        AuditOutcome::Refused(switch) => format!("refused:{}", switch.key()),
        AuditOutcome::NotApproved => "not_approved".to_owned(),
        AuditOutcome::Failed => "failed".to_owned(),
        AuditOutcome::WrongLauncher => "wrong_launcher".to_owned(),
        AuditOutcome::WrongMachine => "wrong_machine".to_owned(),
        AuditOutcome::WrongVersion => "wrong_version".to_owned(),
    }
}

fn parse_outcome(text: &str) -> Option<AuditOutcome> {
    match text {
        "done" => Some(AuditOutcome::Done),
        "not_approved" => Some(AuditOutcome::NotApproved),
        "failed" => Some(AuditOutcome::Failed),
        "wrong_launcher" => Some(AuditOutcome::WrongLauncher),
        "wrong_machine" => Some(AuditOutcome::WrongMachine),
        "wrong_version" => Some(AuditOutcome::WrongVersion),
        _ => text
            .strip_prefix("refused:")
            .and_then(AgentSwitch::from_key)
            .map(AuditOutcome::Refused),
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

fn unescape(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match chars.next()? {
            '\\' => '\\',
            't' => '\t',
            'n' => '\n',
            'r' => '\r',
            _ => return None,
        });
    }
    Some(out)
}
