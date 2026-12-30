//! The layout's shape in the settings file.
//!
//! `revision` and `editor` name the arrangement the places come from ([`Revision`]); both are
//! absent until the user first moves a PC, and a file without them loads as such.
//!
//! A monitor's display scale is not kept: a PC reads its own monitors when it starts and a
//! peer sends its list when it connects, so a loaded monitor is at
//! [`Monitor::NO_SCALE`] until then.
//!
//! It mirrors the wire types rather than reusing their serde shape, so a change to a message
//! never changes the settings file without a schema bump.
//!
//! ```toml
//! [layout]
//! revision = 4
//! editor = "<64 hex digits>"
//!
//! [[layout.pc]]
//! fingerprint = "<64 hex digits>"
//! x = 1920
//! y = 0
//!
//! [[layout.pc.monitors]]
//! name = "DELL U2720Q"
//! x = 0
//! y = 0
//! width = 2160
//! height = 3840
//! orientation = "portrait"
//! primary = true
//! ```

use jc_proto::msg::{Monitor, Orientation, Position, Revision};
use serde::{Deserialize, Serialize};

use super::{Layout, LayoutError, Offset, PlacedPc};
use crate::settings::Fingerprint;

/// The `[layout]` table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct LayoutFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    editor: Option<Hex>,
    #[serde(default, rename = "pc")]
    pcs: Vec<PcEntry>,
}

/// One `[[layout.pc]]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PcEntry {
    #[serde(with = "crate::settings::fingerprint_hex")]
    fingerprint: Fingerprint,
    x: i32,
    y: i32,
    #[serde(default)]
    monitors: Vec<MonitorEntry>,
}

/// One `[[layout.pc.monitors]]`, a [`Monitor`].
#[derive(Debug, Clone, Serialize, Deserialize)]
struct MonitorEntry {
    name: String,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    orientation: OrientationEntry,
    #[serde(default)]
    primary: bool,
}

/// An [`Orientation`], by name.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum OrientationEntry {
    Landscape,
    Portrait,
    LandscapeFlipped,
    PortraitFlipped,
}

impl From<Orientation> for OrientationEntry {
    fn from(orientation: Orientation) -> Self {
        match orientation {
            Orientation::Landscape => Self::Landscape,
            Orientation::Portrait => Self::Portrait,
            Orientation::LandscapeFlipped => Self::LandscapeFlipped,
            Orientation::PortraitFlipped => Self::PortraitFlipped,
        }
    }
}

impl From<OrientationEntry> for Orientation {
    fn from(entry: OrientationEntry) -> Self {
        match entry {
            OrientationEntry::Landscape => Self::Landscape,
            OrientationEntry::Portrait => Self::Portrait,
            OrientationEntry::LandscapeFlipped => Self::LandscapeFlipped,
            OrientationEntry::PortraitFlipped => Self::PortraitFlipped,
        }
    }
}

impl From<&Monitor> for MonitorEntry {
    fn from(monitor: &Monitor) -> Self {
        Self {
            name: monitor.name.clone(),
            x: monitor.origin.x,
            y: monitor.origin.y,
            width: monitor.width,
            height: monitor.height,
            orientation: monitor.orientation.into(),
            primary: monitor.primary,
        }
    }
}

impl From<MonitorEntry> for Monitor {
    fn from(entry: MonitorEntry) -> Self {
        Self {
            name: entry.name,
            origin: Position {
                x: entry.x,
                y: entry.y,
            },
            width: entry.width,
            height: entry.height,
            orientation: entry.orientation.into(),
            primary: entry.primary,
            scale_percent: Monitor::NO_SCALE,
        }
    }
}

/// A fingerprint, as 64 hex digits.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(transparent)]
struct Hex(#[serde(with = "crate::settings::fingerprint_hex")] Fingerprint);

impl From<Layout> for LayoutFile {
    fn from(layout: Layout) -> Self {
        Self {
            revision: layout.revision.map(|r| r.number),
            editor: layout.revision.map(|r| Hex(Fingerprint(r.editor))),
            pcs: layout
                .pcs
                .iter()
                .map(|pc| PcEntry {
                    fingerprint: pc.fingerprint,
                    x: pc.offset.x,
                    y: pc.offset.y,
                    monitors: pc.monitors.iter().map(MonitorEntry::from).collect(),
                })
                .collect(),
        }
    }
}

impl TryFrom<LayoutFile> for Layout {
    type Error = LayoutError;

    /// Refuses a layout that lists a PC twice. Monitors that overlap are kept as they are:
    /// they are settled when that PC's monitors are next reported. A revision without its
    /// editor, or an editor without its revision, counts as no revision.
    fn try_from(file: LayoutFile) -> Result<Self, Self::Error> {
        let mut layout = Self::new();
        if let (Some(number), Some(editor)) = (file.revision, file.editor) {
            layout.revision = Some(Revision {
                number,
                editor: editor.0.0,
            });
        }
        for entry in file.pcs {
            if layout.pc(&entry.fingerprint).is_some() {
                return Err(LayoutError::DuplicatePc(entry.fingerprint));
            }
            layout.pcs.push(PlacedPc {
                fingerprint: entry.fingerprint,
                offset: Offset {
                    x: entry.x,
                    y: entry.y,
                },
                monitors: entry.monitors.into_iter().map(Monitor::from).collect(),
            });
        }
        Ok(layout)
    }
}
