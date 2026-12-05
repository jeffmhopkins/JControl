//! The screen layout: where each PC's monitors sit beside the other PCs' monitors, and the
//! edges the pointer crosses between PCs.
//!
//! Every monitor is held at its real size in physical pixels, as its PC's display settings
//! report it ([`Monitor`]), so the layout editor draws them to scale: a portrait monitor
//! stands tall. Each PC's operating system owns the arrangement of its own monitors, so a PC
//! moves only as one unit: the layout stores one [`Offset`] per PC, and a point on that PC's
//! desktop sits at the point plus its offset in layout coordinates.
//!
//! A dragged PC [snaps](Layout::snap) to the nearest edge of another PC's monitor, touching it
//! along at least one pixel and overlapping no other PC. Where a monitor of one PC meets a
//! monitor of another, the pointer crosses ([`Layout::edges`], [`Layout::cross`]); on the
//! rest of a longer edge it stops.
//!
//! Where each PC sits is the user's: an edit in the layout editor on any PC is an
//! [`Arrangement`], numbered by its [`Revision`] and shared with the paired PCs, so every PC
//! [builds](Layout::arranged) the same layout from it and the same monitor lists. A PC the
//! arrangement doesn't place yet, and every PC before the user's first edit, is placed by
//! fingerprint, each right of the ones before it.
//!
//! The layout is kept in the settings file ([`crate::settings`]), this PC included, with the
//! revision of the arrangement it was built from.

mod rect;
mod stored;

#[cfg(test)]
mod tests;

use jc_proto::msg::{Arrangement, Monitor, Monitors, Place, Position, Revision};
use serde::{Deserialize, Serialize};

pub use rect::Rect;

use crate::settings::Fingerprint;

/// Where a PC's desktop sits in the layout: its desktop's origin, in layout coordinates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Offset {
    /// Columns right of the layout's origin; negative left of it.
    pub x: i32,
    /// Rows below the layout's origin; negative above it.
    pub y: i32,
}

impl Offset {
    /// The offset at `(x, y)` in layout coordinates, if it fits an [`Offset`].
    fn at(x: i64, y: i64) -> Option<Self> {
        Some(Self {
            x: i32::try_from(x).ok()?,
            y: i32::try_from(y).ok()?,
        })
    }
}

/// A side of a monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// Its left edge.
    Left,
    /// Its right edge.
    Right,
    /// Its top edge.
    Top,
    /// Its bottom edge.
    Bottom,
}

impl Side {
    /// The step from a pixel to its neighbour past this side.
    const fn step(self) -> (i64, i64) {
        match self {
            Self::Left => (-1, 0),
            Self::Right => (1, 0),
            Self::Top => (0, -1),
            Self::Bottom => (0, 1),
        }
    }
}

/// One monitor of one PC: the PC, and the monitor's place in that PC's list.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MonitorRef {
    /// The PC.
    pub pc: Fingerprint,
    /// The monitor's index in the PC's monitor list.
    pub index: usize,
}

/// A run of pixels where a monitor of one PC meets a monitor of another, so the pointer
/// crosses between them.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Edge {
    /// One monitor, of the PC listed first in the layout.
    pub from: MonitorRef,
    /// The monitor it meets, of another PC.
    pub to: MonitorRef,
    /// The side of `from` that meets `to`.
    pub side: Side,
    /// The line they share, in layout coordinates: the column `to` starts at for
    /// [`Side::Right`], the column `from` starts at for [`Side::Left`], and the matching row
    /// for [`Side::Bottom`] and [`Side::Top`].
    pub line: i64,
    /// The first pixel along the line where the pointer crosses.
    pub start: i64,
    /// The first pixel along the line past the crossing.
    pub end: i64,
}

impl Edge {
    /// How many pixels cross.
    #[must_use]
    pub fn pixels(&self) -> u64 {
        u64::try_from(self.end - self.start).unwrap_or(0)
    }
}

/// Where the pointer lands when it crosses to another PC.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Hop {
    /// The monitor it lands on.
    pub to: MonitorRef,
    /// The point it lands on, on that PC's desktop.
    pub at: Position,
}

/// A PC in the layout: its monitors as last reported, and where its desktop sits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedPc {
    fingerprint: Fingerprint,
    offset: Offset,
    monitors: Vec<Monitor>,
}

impl PlacedPc {
    /// The PC.
    #[must_use]
    pub fn fingerprint(&self) -> &Fingerprint {
        &self.fingerprint
    }

    /// Where its desktop sits in the layout.
    #[must_use]
    pub fn offset(&self) -> Offset {
        self.offset
    }

    /// Its monitors, as its display settings last listed them. Empty until it reports them.
    #[must_use]
    pub fn monitors(&self) -> &[Monitor] {
        &self.monitors
    }

    /// Each monitor's area in layout coordinates, in list order.
    pub fn rects(&self) -> impl Iterator<Item = Rect> + '_ {
        self.rects_at(self.offset)
    }

    fn rects_at(&self, offset: Offset) -> impl Iterator<Item = Rect> + '_ {
        self.monitors.iter().map(move |m| Rect::of(m, offset))
    }
}

/// A layout failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LayoutError {
    /// The PC isn't in the layout.
    #[error("PC {} is not in the layout", crate::settings::hex(.0))]
    UnknownPc(Fingerprint),
    /// The PC would cover a monitor of another PC.
    #[error(
        "PC {} would overlap PC {}",
        crate::settings::hex(pc),
        crate::settings::hex(other)
    )]
    Overlap {
        /// The PC being placed.
        pc: Fingerprint,
        /// A PC it would overlap.
        other: Fingerprint,
    },
    /// The same PC is listed twice in the settings file.
    #[error("PC {} is listed twice in the layout", crate::settings::hex(.0))]
    DuplicatePc(Fingerprint),
}

/// Every PC's place, this PC's included. PCs are kept in the order they joined the layout.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "stored::LayoutFile", into = "stored::LayoutFile")]
pub struct Layout {
    pcs: Vec<PlacedPc>,
    /// The arrangement the PCs' places come from; `None` until the user first moves a PC.
    revision: Option<Revision>,
}

impl Layout {
    /// An empty layout.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds the layout every PC builds from the same arrangement and monitor lists.
    ///
    /// With a `revision`, each PC that `places` names sits at its place. Taken in fingerprint
    /// order, one whose monitors now overlap a PC before it snaps from there, and then one
    /// that meets no other PC does. Every
    /// other PC, and every PC when `revision` is `None`, is placed by the fallback: in
    /// fingerprint order, right of the ones before it, snapped ([`Layout::set_monitors`]). A
    /// PC with no monitor isn't placed.
    #[must_use]
    pub fn arranged(
        revision: Option<Revision>,
        places: &[(Fingerprint, Offset)],
        lists: impl IntoIterator<Item = (Fingerprint, Monitors)>,
    ) -> Self {
        let mut lists: Vec<(Fingerprint, Monitors)> = lists
            .into_iter()
            .filter(|(_, monitors)| !monitors.0.is_empty())
            .collect();
        lists.sort_by_key(|(pc, _)| pc.0);
        lists.dedup_by_key(|(pc, _)| pc.0);
        let mut layout = Self {
            pcs: Vec::new(),
            revision,
        };
        let place = |pc: &Fingerprint| {
            revision?;
            places
                .iter()
                .find(|(p, _)| p == pc)
                .map(|(_, offset)| *offset)
        };
        let (placed, rest): (Vec<_>, Vec<_>) =
            lists.into_iter().partition(|(pc, _)| place(pc).is_some());
        // Each placed PC that overlaps one before it snaps from its place; once all are in,
        // one that meets no other snaps too.
        for (pc, monitors) in placed {
            let offset = place(&pc).unwrap_or_default();
            layout.pcs.push(PlacedPc {
                fingerprint: pc,
                offset,
                monitors: monitors.0,
            });
            let index = layout.pcs.len() - 1;
            if layout.overlapped_by(index, offset).is_some() {
                layout.settle(index);
            }
        }
        for index in 0..layout.pcs.len() {
            layout.settle(index);
        }
        for (pc, monitors) in rest {
            layout.set_monitors(&pc, monitors);
        }
        layout
    }

    /// The arrangement this layout comes from, or `None` before the user first moved a PC.
    #[must_use]
    pub fn revision(&self) -> Option<Revision> {
        self.revision
    }

    /// Records that the PCs' places come from the arrangement at `revision`.
    pub fn set_revision(&mut self, revision: Option<Revision>) {
        self.revision = revision;
    }

    /// Every PC's place, in layout order.
    #[must_use]
    pub fn places(&self) -> Vec<(Fingerprint, Offset)> {
        self.pcs
            .iter()
            .map(|pc| (pc.fingerprint, pc.offset))
            .collect()
    }

    /// The arrangement to share: the revision and every PC's place. `None` before the user
    /// first moved a PC, when every PC places them all by the fallback.
    #[must_use]
    pub fn arrangement(&self) -> Option<Arrangement> {
        Some(Arrangement {
            revision: self.revision?,
            places: self
                .pcs
                .iter()
                .map(|pc| Place {
                    pc: pc.fingerprint,
                    x: pc.offset.x,
                    y: pc.offset.y,
                })
                .collect(),
        })
    }

    /// Whether no PC is in it.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pcs.is_empty()
    }

    /// The PCs, in the order they joined.
    #[must_use]
    pub fn pcs(&self) -> &[PlacedPc] {
        &self.pcs
    }

    /// The PC with this fingerprint.
    #[must_use]
    pub fn pc(&self, fingerprint: &Fingerprint) -> Option<&PlacedPc> {
        self.pcs.iter().find(|pc| &pc.fingerprint == fingerprint)
    }

    /// The smallest area holding every monitor, for the editor to scale the drawing to. `None`
    /// while no PC has reported a monitor.
    #[must_use]
    pub fn bounds(&self) -> Option<Rect> {
        self.pcs
            .iter()
            .flat_map(PlacedPc::rects)
            .filter(|r| !r.is_empty())
            .reduce(Rect::union)
    }

    /// Records a PC's monitors, as its display settings now list them, and returns where it
    /// sits.
    ///
    /// A PC new to the layout is placed right of the others, snapped to the nearest monitor;
    /// the first one sits at the layout's origin. A PC already placed keeps its offset,
    /// unless its new monitors would overlap another PC or no longer meet any: then it snaps
    /// again from where it is.
    pub fn set_monitors(&mut self, fingerprint: &Fingerprint, monitors: Monitors) -> Offset {
        let index = if let Some(index) = self.index(fingerprint) {
            self.pcs[index].monitors = monitors.0;
            index
        } else {
            let pc = PlacedPc {
                fingerprint: *fingerprint,
                offset: Offset::default(),
                monitors: monitors.0,
            };
            let offset = self.beside_the_rest(&pc).unwrap_or_default();
            self.pcs.push(PlacedPc { offset, ..pc });
            self.pcs.len() - 1
        };
        self.settle(index);
        self.pcs[index].offset
    }

    /// Takes a PC out of the layout, when it is unpaired, and returns it.
    pub fn remove(&mut self, fingerprint: &Fingerprint) -> Option<PlacedPc> {
        let index = self.index(fingerprint)?;
        Some(self.pcs.remove(index))
    }

    /// Where a PC dragged to `proposed` snaps: the nearest offset at which one of its
    /// monitors meets another PC's monitor along at least one pixel and none overlaps
    /// another PC's. `None` when no other PC has monitors to snap to.
    ///
    /// # Errors
    /// [`LayoutError::UnknownPc`] when the PC isn't in the layout.
    pub fn snap(
        &self,
        fingerprint: &Fingerprint,
        proposed: Offset,
    ) -> Result<Option<Offset>, LayoutError> {
        let index = self
            .index(fingerprint)
            .ok_or(LayoutError::UnknownPc(*fingerprint))?;
        Ok(self.snap_index(index, proposed))
    }

    /// Drops a PC dragged to `proposed`: it moves, as one unit, to where it [snaps](Self::snap),
    /// and returns that offset. With nothing to snap to it stays at `proposed`.
    ///
    /// # Errors
    /// [`LayoutError::UnknownPc`] when the PC isn't in the layout, or
    /// [`LayoutError::Overlap`] when there is nothing to snap to and `proposed` overlaps
    /// another PC. Either way the layout is unchanged.
    pub fn move_pc(
        &mut self,
        fingerprint: &Fingerprint,
        proposed: Offset,
    ) -> Result<Offset, LayoutError> {
        let index = self
            .index(fingerprint)
            .ok_or(LayoutError::UnknownPc(*fingerprint))?;
        let offset = match self.snap_index(index, proposed) {
            Some(offset) => offset,
            None => {
                if let Some(other) = self.overlapped_by(index, proposed) {
                    return Err(LayoutError::Overlap {
                        pc: *fingerprint,
                        other: self.pcs[other].fingerprint,
                    });
                }
                proposed
            }
        };
        self.pcs[index].offset = offset;
        Ok(offset)
    }

    /// Every run of pixels where the pointer crosses between two PCs, with how many pixels
    /// cross, in layout order.
    #[must_use]
    pub fn edges(&self) -> Vec<Edge> {
        let mut edges = Vec::new();
        for (a, pc_a) in self.pcs.iter().enumerate() {
            for pc_b in &self.pcs[a + 1..] {
                for (i, ra) in pc_a.rects().enumerate() {
                    for (j, rb) in pc_b.rects().enumerate() {
                        if let Some(touch) = ra.touch(&rb) {
                            edges.push(Edge {
                                from: MonitorRef {
                                    pc: pc_a.fingerprint,
                                    index: i,
                                },
                                to: MonitorRef {
                                    pc: pc_b.fingerprint,
                                    index: j,
                                },
                                side: touch.side,
                                line: touch.line,
                                start: touch.start,
                                end: touch.end,
                            });
                        }
                    }
                }
            }
        }
        edges
    }

    /// The monitor under a point in layout coordinates, for the editor's simulated pointer.
    #[must_use]
    pub fn locate(&self, x: i64, y: i64) -> Option<MonitorRef> {
        self.pcs.iter().find_map(|pc| {
            pc.rects()
                .position(|r| r.contains(x, y))
                .map(|index| MonitorRef {
                    pc: pc.fingerprint,
                    index,
                })
        })
    }

    /// Where the pointer goes when it is at `at` on PC `from`'s desktop and pushes past
    /// `toward`: onto another PC when the next pixel that way is on that PC's monitor.
    /// `None` when the next pixel is on one of `from`'s own monitors (its operating system
    /// moves the pointer there), or on no monitor at all (the pointer stops), or when `at`
    /// isn't on one of `from`'s monitors.
    #[must_use]
    pub fn cross(&self, from: &Fingerprint, at: Position, toward: Side) -> Option<Hop> {
        let pc = self.pc(from)?;
        let x = i64::from(at.x) + i64::from(pc.offset.x);
        let y = i64::from(at.y) + i64::from(pc.offset.y);
        if !pc.rects().any(|r| r.contains(x, y)) {
            return None;
        }
        let (dx, dy) = toward.step();
        let (nx, ny) = (x + dx, y + dy);
        if pc.rects().any(|r| r.contains(nx, ny)) {
            return None;
        }
        let to = self.locate(nx, ny)?;
        let target = self.pc(&to.pc)?;
        let at = Position {
            x: i32::try_from(nx - i64::from(target.offset.x)).ok()?,
            y: i32::try_from(ny - i64::from(target.offset.y)).ok()?,
        };
        Some(Hop { to, at })
    }

    fn index(&self, fingerprint: &Fingerprint) -> Option<usize> {
        self.pcs
            .iter()
            .position(|pc| &pc.fingerprint == fingerprint)
    }

    /// Every other PC's monitor areas.
    fn others(&self, index: usize) -> Vec<(usize, Rect)> {
        self.pcs
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != index)
            .flat_map(|(i, pc)| pc.rects().map(move |r| (i, r)))
            .filter(|(_, r)| !r.is_empty())
            .collect()
    }

    /// The first other PC that PC `index` would overlap at `offset`.
    fn overlapped_by(&self, index: usize, offset: Offset) -> Option<usize> {
        let others = self.others(index);
        self.pcs[index].rects_at(offset).find_map(|mine| {
            others
                .iter()
                .find(|(_, r)| mine.overlaps(r))
                .map(|(i, _)| *i)
        })
    }

    /// Whether PC `index` meets another PC along at least one pixel where it sits.
    fn meets_another(&self, index: usize) -> bool {
        let others = self.others(index);
        self.pcs[index]
            .rects()
            .any(|mine| others.iter().any(|(_, r)| mine.touch(r).is_some()))
    }

    /// Snaps PC `index` again when it overlaps another PC or meets none; with nothing to snap
    /// to, an overlapping PC moves right of the rest.
    fn settle(&mut self, index: usize) {
        let offset = self.pcs[index].offset;
        let overlapping = self.overlapped_by(index, offset).is_some();
        if !overlapping && (self.meets_another(index) || self.others(index).is_empty()) {
            return;
        }
        if let Some(snapped) = self.snap_index(index, offset) {
            self.pcs[index].offset = snapped;
        } else if overlapping && let Some(beside) = self.beside_the_rest(&self.pcs[index]) {
            self.pcs[index].offset = beside;
        }
    }

    /// The offset that puts `pc` just right of every other PC, its top level with the
    /// rightmost monitor's top. `None` when no other PC has monitors.
    fn beside_the_rest(&self, pc: &PlacedPc) -> Option<Offset> {
        let others: Vec<Rect> = self
            .pcs
            .iter()
            .filter(|other| other.fingerprint != pc.fingerprint)
            .flat_map(PlacedPc::rects)
            .filter(|r| !r.is_empty())
            .collect();
        let rightmost = others.iter().copied().max_by_key(|r| r.right)?;
        let Some(mine) = pc.rects_at(Offset::default()).reduce(Rect::union) else {
            return Offset::at(rightmost.right, rightmost.top);
        };
        Offset::at(rightmost.right - mine.left, rightmost.top - mine.top)
    }

    /// The nearest offset to `proposed` at which PC `index` meets another PC and overlaps
    /// none. Ties go to the first candidate found, so the result is deterministic.
    ///
    /// Along each touching line the free spots are runs between blockers, so the nearest one
    /// is the proposed position clamped into the touching range, a range end, or a spot where
    /// one of its monitors just clears another PC's monitor: every such spot is tried.
    fn snap_index(&self, index: usize, proposed: Offset) -> Option<Offset> {
        let others = self.others(index);
        let mine: Vec<Rect> = self.pcs[index]
            .rects_at(Offset::default())
            .filter(|r| !r.is_empty())
            .collect();
        let (px, py) = (i64::from(proposed.x), i64::from(proposed.y));
        let mut best: Option<(i128, Offset)> = None;
        let mut consider = |x: i64, y: i64| {
            let Some(offset) = Offset::at(x, y) else {
                return;
            };
            let fits = mine.iter().all(|m| {
                let m = m.shifted(x, y);
                others.iter().all(|(_, r)| !m.overlaps(r))
            });
            if !fits {
                return;
            }
            let distance = i128::from(x - px).pow(2) + i128::from(y - py).pow(2);
            if best.is_none_or(|(d, _)| distance < d) {
                best = Some((distance, offset));
            }
        };
        // Where one of its monitors just clears another PC's, along each axis.
        let clear_rows: Vec<i64> = mine
            .iter()
            .flat_map(|k| {
                others
                    .iter()
                    .flat_map(|(_, o)| [o.bottom - k.top, o.top - k.bottom])
            })
            .collect();
        let clear_columns: Vec<i64> = mine
            .iter()
            .flat_map(|k| {
                others
                    .iter()
                    .flat_map(|(_, o)| [o.right - k.left, o.left - k.right])
            })
            .collect();
        let stops = |p: i64, lo: i64, hi: i64, clear: &[i64]| -> Vec<i64> {
            let mut stops = vec![p.clamp(lo, hi), lo, hi];
            stops.extend(clear.iter().copied().filter(|c| (lo..=hi).contains(c)));
            stops
        };
        for m in &mine {
            for (_, n) in &others {
                // Side by side: rows overlap by at least one pixel.
                let (lo, hi) = (n.top - m.bottom + 1, n.bottom - m.top - 1);
                if lo <= hi {
                    let ys = stops(py, lo, hi, &clear_rows);
                    for x in [n.left - m.right, n.right - m.left] {
                        for &y in &ys {
                            consider(x, y);
                        }
                    }
                }
                // One above the other: columns overlap by at least one pixel.
                let (lo, hi) = (n.left - m.right + 1, n.right - m.left - 1);
                if lo <= hi {
                    let xs = stops(px, lo, hi, &clear_columns);
                    for y in [n.top - m.bottom, n.bottom - m.top] {
                        for &x in &xs {
                            consider(x, y);
                        }
                    }
                }
            }
        }
        best.map(|(_, offset)| offset)
    }
}
