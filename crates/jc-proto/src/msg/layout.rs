//! The monitor list: each PC tells its peers what monitors it has, where they sit on its
//! virtual desktop, their resolution and how each is turned, so the layout can draw every
//! monitor to scale and compute where the pointer crosses.
//!
//! Each PC's operating system owns the arrangement of its own monitors; JControl only reads
//! it and moves a PC's monitors as one unit.
//!
//! Where each PC sits beside the others is the user's, set in the layout editor on any PC, and
//! shared as an [`Arrangement`] so every PC crosses at the same edges.

use serde::{Deserialize, Serialize};

use super::{Fingerprint, Position};

/// How a monitor is turned.
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Orientation {
    /// Not rotated.
    Landscape,
    /// Rotated a quarter turn, standing tall.
    Portrait,
    /// Upside down.
    LandscapeFlipped,
    /// Rotated three quarter turns, standing tall.
    PortraitFlipped,
}

impl Orientation {
    /// Whether the monitor stands taller than it is wide.
    #[must_use]
    pub const fn is_portrait(self) -> bool {
        matches!(self, Self::Portrait | Self::PortraitFlipped)
    }
}

/// One monitor of a PC, as its display settings report it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Monitor {
    /// The name its user sees in the display settings, such as the model, to name it in the
    /// layout editor. Not unique: two monitors of one model share it.
    pub name: String,
    /// Its top-left corner on the PC's virtual desktop, in physical pixels.
    pub origin: Position,
    /// Its width on the desktop in physical pixels, as turned: a 1080 by 1920 portrait
    /// monitor is 1080 wide.
    pub width: u32,
    /// Its height on the desktop in physical pixels, as turned.
    pub height: u32,
    /// How it is turned.
    pub orientation: Orientation,
    /// Whether it is the PC's primary monitor.
    pub primary: bool,
    /// Its display scale in percent, as the PC's display settings have it: how many of the
    /// desktop's pixels make one of the units its apps lay out in. 100 where a pixel is a
    /// unit, 150 at a 150% scale, 200 on a Retina display. A PC that can't tell says 100.
    /// Read it with [`Monitor::scale`], which doesn't trust a peer's number.
    pub scale_percent: u16,
}

impl Monitor {
    /// The scale of a monitor whose PC can't tell, or sent a number outside
    /// [`Monitor::SCALES`]: a pixel is a unit.
    pub const NO_SCALE: u16 = 100;

    /// The display scales taken at their word, in percent.
    pub const SCALES: std::ops::RangeInclusive<u16> = 50..=1000;

    /// Its display scale in percent ([`Monitor::scale_percent`]), or [`Monitor::NO_SCALE`]
    /// for a number no display has.
    #[must_use]
    pub const fn scale(&self) -> u16 {
        if *Self::SCALES.start() <= self.scale_percent && self.scale_percent <= *Self::SCALES.end()
        {
            self.scale_percent
        } else {
            Self::NO_SCALE
        }
    }

    /// The monitor's resolution as the panel reports it, before turning: width then height.
    #[must_use]
    pub const fn resolution(&self) -> (u32, u32) {
        if self.orientation.is_portrait() {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }

    /// Whether `point` on the desktop is on this monitor.
    #[must_use]
    pub fn contains(&self, point: Position) -> bool {
        let x = i64::from(point.x) - i64::from(self.origin.x);
        let y = i64::from(point.y) - i64::from(self.origin.y);
        (0..i64::from(self.width)).contains(&x) && (0..i64::from(self.height)).contains(&y)
    }
}

/// The sender's monitors, in the order its display settings list them. Sent once a
/// connection is up and again whenever the monitors change; each list replaces the last.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Monitors(pub Vec<Monitor>);

/// Which arrangement is newer: a higher `number` wins, and between two edits with the same
/// number, made on two PCs at once, the higher `editor` fingerprint wins. Every PC compares
/// the same way, so all of them keep the same one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Revision {
    /// One more than the revision the edit started from.
    pub number: u64,
    /// The PC where the user made the edit.
    pub editor: [u8; super::FINGERPRINT_LEN],
}

/// One PC's place in an [`Arrangement`]: where its desktop's origin sits in layout
/// coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Place {
    /// The PC.
    pub pc: Fingerprint,
    /// Its desktop origin's column in the layout.
    pub x: i32,
    /// Its desktop origin's row in the layout.
    pub y: i32,
}

/// Where every PC the sender knows sits, as the user last arranged them. Sent once a
/// connection is up, after an edit, and on to the other peers when a newer one arrives. A
/// receiver keeps it only when its [`Revision`] is newer than the one it has, and ignores the
/// places of PCs it isn't paired with.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Arrangement {
    /// Which edit this is.
    pub revision: Revision,
    /// Each PC's place, the sender's included.
    pub places: Vec<Place>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode, encode};

    fn two_monitors() -> Monitors {
        Monitors(vec![
            Monitor {
                name: String::from("DELL U2720Q"),
                origin: Position { x: 0, y: 0 },
                width: 3840,
                height: 2160,
                orientation: Orientation::Landscape,
                primary: true,
                scale_percent: 150,
            },
            Monitor {
                name: String::from("Écran 2"),
                origin: Position { x: -1080, y: -300 },
                width: 1080,
                height: 1920,
                orientation: Orientation::Portrait,
                primary: false,
                scale_percent: 100,
            },
        ])
    }

    #[test]
    fn a_monitor_list_round_trips() {
        for list in [two_monitors(), Monitors(Vec::new())] {
            let bytes = encode(&list).expect("encodes");
            assert_eq!(decode::<Monitors>(&bytes).expect("decodes"), list);
        }
        for orientation in [
            Orientation::Landscape,
            Orientation::Portrait,
            Orientation::LandscapeFlipped,
            Orientation::PortraitFlipped,
        ] {
            let bytes = encode(&orientation).expect("encodes");
            assert_eq!(decode::<Orientation>(&bytes).expect("decodes"), orientation);
        }
    }

    #[test]
    fn an_arrangement_round_trips_and_revisions_order() {
        let arrangement = Arrangement {
            revision: Revision {
                number: 7,
                editor: [3; crate::FINGERPRINT_LEN],
            },
            places: vec![
                Place {
                    pc: Fingerprint([1; crate::FINGERPRINT_LEN]),
                    x: 0,
                    y: 0,
                },
                Place {
                    pc: Fingerprint([2; crate::FINGERPRINT_LEN]),
                    x: -1920,
                    y: 1080,
                },
            ],
        };
        let bytes = encode(&arrangement).expect("encodes");
        assert_eq!(decode::<Arrangement>(&bytes).expect("decodes"), arrangement);
        let low = Revision {
            number: 7,
            editor: [1; crate::FINGERPRINT_LEN],
        };
        assert!(
            arrangement.revision > low,
            "a tie goes to the higher editor"
        );
        let next = Revision {
            number: 8,
            editor: [0; crate::FINGERPRINT_LEN],
        };
        assert!(next > arrangement.revision, "a later edit wins");
    }

    #[test]
    fn a_portrait_monitor_reports_its_panel_resolution() {
        let list = two_monitors();
        assert_eq!(list.0[0].resolution(), (3840, 2160));
        assert_eq!(list.0[1].resolution(), (1920, 1080));
        assert!(list.0[1].orientation.is_portrait());
    }

    #[test]
    fn containment_covers_the_monitor_and_stops_at_its_edges() {
        let portrait = &two_monitors().0[1];
        assert!(portrait.contains(Position { x: -1080, y: -300 }));
        assert!(portrait.contains(Position { x: -1, y: 1619 }));
        assert!(!portrait.contains(Position { x: 0, y: 0 }));
        assert!(!portrait.contains(Position { x: -1080, y: 1620 }));
        assert!(!portrait.contains(Position { x: -1081, y: 0 }));
    }

    #[test]
    fn a_scale_no_display_has_reads_as_none() {
        let at = |scale_percent| Monitor {
            scale_percent,
            ..two_monitors().0.remove(0)
        };
        for good in [50, 100, 125, 150, 200, 1000] {
            assert_eq!(at(good).scale(), good);
        }
        for bad in [0, 49, 1001, u16::MAX] {
            assert_eq!(at(bad).scale(), Monitor::NO_SCALE);
        }
    }
}
