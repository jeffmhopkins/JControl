//! Where the pointer barriers go on KDE Plasma.
//!
//! KWin's InputCapture portal (`xdg-desktop-portal-kde`) takes a barrier only when it lies
//! along the **whole** edge of one screen, both ends included, and no other screen has an
//! edge on that line within its stretch. Any other barrier is refused: the portal lists it in
//! `failed_barriers` and still answers success, so a refused barrier just never fires.
//! GNOME takes any stretch of an outside edge, so [`crate::wayland::capture::barriers`] cuts
//! barriers down to the crossing stretches and around neighbouring screens; on KWin those
//! barriers would all be refused whenever the peer's edge is shorter than this screen's.
//!
//! So on Plasma a barrier is always a whole screen edge that no other screen touches, and a
//! crossing edge chooses the whole screen edges it overlaps. Pushing against the part of
//! such an edge where no PC lies starts a capture that the runtime doesn't swallow, and
//! [`crate::wayland::capture::state`] releases it within its decision time, as for any push
//! against an edge that leads nowhere. A screen edge that another screen touches only in
//! part can't carry a barrier on KWin at all, so a crossing there is not offered.

use crate::wayland::capture::{Edge, Side, barriers::Zone};
use crate::wayland::displays::StageMap;

/// One barrier as the portal takes it: `(x1, y1, x2, y2)` on the stage, both ends included.
pub type Barrier = (i32, i32, i32, i32);

/// A zone's whole edge on `side`.
fn whole_edge(zone: Zone, side: Side) -> Edge {
    let right = zone.x.saturating_add_unsigned(zone.width);
    let bottom = zone.y.saturating_add_unsigned(zone.height);
    let (line, start, end) = match side {
        Side::Left => (zone.x, zone.y, bottom),
        Side::Right => (right, zone.y, bottom),
        Side::Top => (zone.y, zone.x, right),
        Side::Bottom => (bottom, zone.x, right),
    };
    Edge {
        side,
        line,
        start,
        end,
    }
}

/// The barrier along `edge`, both ends included.
const fn to_barrier(edge: Edge) -> Barrier {
    let last = edge.end - 1;
    match edge.side {
        Side::Left | Side::Right => (edge.line, edge.start, edge.line, last),
        Side::Top | Side::Bottom => (edge.start, edge.line, last, edge.line),
    }
}

/// Whether KWin's portal takes `barrier` with these screens: it is straight, lies along the
/// whole of one screen's edge, and no other screen has an edge on its line anywhere within
/// it, both ends included.
#[must_use]
pub fn accepted(barrier: Barrier, zones: &[Zone]) -> bool {
    let (x1, y1, x2, y2) = barrier;
    // Turned so the barrier is vertical: `line` is its x, `low..=high` its stretch.
    let (line, low, high, vertical) = if x1 == x2 {
        (x1, y1.min(y2), y1.max(y2), true)
    } else if y1 == y2 {
        (y1, x1.min(x2), x1.max(x2), false)
    } else {
        return false;
    };
    let mut fills = 0_usize;
    for zone in zones {
        // The zone's two edges across the line, and its stretch along it, both ends included.
        let (near, far, start, size) = if vertical {
            (
                zone.x,
                zone.x.saturating_add_unsigned(zone.width),
                zone.y,
                zone.height,
            )
        } else {
            (
                zone.y,
                zone.y.saturating_add_unsigned(zone.height),
                zone.x,
                zone.width,
            )
        };
        let last = start.saturating_add_unsigned(size) - 1;
        if size == 0 || last < low || start > high {
            continue;
        }
        if line != near && line != far {
            continue;
        }
        if start == low && last == high {
            fills += 1;
        } else {
            // It touches this screen's edge without filling it exactly.
            return false;
        }
    }
    // Two screens filling the same stretch from both sides of the line: between screens.
    fills == 1
}

/// The barriers to set on Plasma ([module docs](self)): every whole screen edge KWin takes,
/// or, when `crossing` is given (in desktop coordinates, mapped to the stage with `map`),
/// only those overlapping a crossing edge on the same side and line. Zones that mirror
/// another (the same rectangle) count once. In zone order, then left, right, top, bottom.
#[must_use]
pub fn barriers(zones: &[Zone], crossing: Option<&[Edge]>, map: StageMap) -> Vec<Barrier> {
    let mut unique: Vec<Zone> = Vec::with_capacity(zones.len());
    for zone in zones {
        if zone.width > 0 && zone.height > 0 && !unique.contains(zone) {
            unique.push(*zone);
        }
    }
    let wanted: Option<Vec<Edge>> = crossing.map(|crossing| {
        crossing
            .iter()
            .map(|edge| Edge {
                side: edge.side,
                line: map.coordinate_to_stage(edge.line),
                start: map.coordinate_to_stage(edge.start),
                end: map.coordinate_to_stage(edge.end),
            })
            .collect()
    });
    let mut out = Vec::new();
    for zone in &unique {
        for side in [Side::Left, Side::Right, Side::Top, Side::Bottom] {
            let edge = whole_edge(*zone, side);
            let chosen = wanted.as_ref().is_none_or(|wanted| {
                wanted.iter().any(|w| {
                    w.side == edge.side
                        && w.line == edge.line
                        && w.start.max(edge.start) < w.end.min(edge.end)
                })
            });
            let barrier = to_barrier(edge);
            if chosen && accepted(barrier, &unique) && !out.contains(&barrier) {
                out.push(barrier);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wayland::capture::barriers as gnome;

    const fn zone(x: i32, y: i32, width: u32, height: u32) -> Zone {
        Zone {
            x,
            y,
            width,
            height,
        }
    }

    const fn edge(side: Side, line: i32, start: i32, end: i32) -> Edge {
        Edge {
            side,
            line,
            start,
            end,
        }
    }

    #[test]
    fn one_screen_gets_its_four_whole_edges() {
        let zones = [zone(0, 0, 1920, 1080)];
        assert_eq!(
            barriers(&zones, None, StageMap::IDENTITY),
            vec![
                (0, 0, 0, 1079),
                (1920, 0, 1920, 1079),
                (0, 0, 1919, 0),
                (0, 1080, 1919, 1080),
            ]
        );
    }

    #[test]
    fn the_portals_own_examples_are_judged_as_kwin_judges_them() {
        let zones = [zone(0, 0, 1920, 1080), zone(1920, 0, 1920, 1080)];
        // The left edge of the left screen, whole: taken.
        assert!(accepted((0, 0, 0, 1079), &zones));
        // Part of it: refused.
        assert!(!accepted((0, 0, 0, 500), &zones));
        // Between the two screens: refused.
        assert!(!accepted((1920, 0, 1920, 1079), &zones));
        // Diagonal: refused.
        assert!(!accepted((0, 0, 10, 10), &zones));
        // On no screen's edge: refused.
        assert!(!accepted((100, 0, 100, 1079), &zones));
    }

    #[test]
    fn a_crossing_shorter_than_the_screen_edge_takes_the_whole_edge() {
        // The peer is a smaller monitor beside the top half of the right edge.
        let zones = [zone(0, 0, 2560, 1440)];
        let crossing = [edge(Side::Right, 2560, 0, 720)];
        let kde = barriers(&zones, Some(&crossing), StageMap::IDENTITY);
        assert_eq!(kde, vec![(2560, 0, 2560, 1439)]);
        // GNOME's cut barrier is exactly what KWin refuses.
        let cut = gnome::barriers(&zones, Some(&crossing), StageMap::IDENTITY);
        assert_eq!(cut, vec![(2560, 0, 2560, 719)]);
        assert!(!accepted(cut[0], &zones));
    }

    #[test]
    fn an_edge_another_screen_touches_in_part_gets_no_barrier() {
        // A small screen beside the lower half of a tall one's right edge.
        let zones = [zone(0, 0, 1920, 2160), zone(1920, 1080, 1920, 1080)];
        let all = barriers(&zones, None, StageMap::IDENTITY);
        assert!(!all.contains(&(1920, 0, 1920, 2159)));
        // The small screen's right edge is free and whole.
        assert!(all.contains(&(3840, 1080, 3840, 2159)));
        for barrier in &all {
            assert!(accepted(*barrier, &zones), "{barrier:?}");
        }
        // Asked for the free upper half of the tall screen's right edge: nothing KWin takes.
        let crossing = [edge(Side::Right, 1920, 0, 1080)];
        assert!(barriers(&zones, Some(&crossing), StageMap::IDENTITY).is_empty());
    }

    #[test]
    fn every_barrier_set_is_one_kwin_takes() {
        let layouts: [&[Zone]; 4] = [
            &[zone(0, 0, 1920, 1080), zone(1920, 0, 1920, 1080)],
            &[zone(0, 0, 1920, 1080), zone(0, 1080, 1920, 1080)],
            &[zone(0, 0, 1920, 1080), zone(1920, 200, 1280, 1024)],
            &[zone(-1080, -400, 1080, 1920), zone(0, 0, 2560, 1440)],
        ];
        for zones in layouts {
            for barrier in barriers(zones, None, StageMap::IDENTITY) {
                assert!(accepted(barrier, zones), "{barrier:?} in {zones:?}");
            }
        }
    }

    #[test]
    fn side_by_side_screens_keep_their_outer_edges_only() {
        let zones = [zone(0, 0, 1920, 1080), zone(1920, 0, 1920, 1080)];
        assert_eq!(
            barriers(&zones, None, StageMap::IDENTITY),
            vec![
                (0, 0, 0, 1079),
                (0, 0, 1919, 0),
                (0, 1080, 1919, 1080),
                (3840, 0, 3840, 1079),
                (1920, 0, 3839, 0),
                (1920, 1080, 3839, 1080),
            ]
        );
    }

    #[test]
    fn crossing_edges_are_mapped_to_the_stage_first() {
        // Every monitor at scale 2: the stage is half the desktop.
        let map = crate::wayland::kde::displays::tests::map_at(2.0);
        let zones = [zone(0, 0, 1920, 1080)];
        let crossing = [edge(Side::Left, 0, 200, 1000)];
        assert_eq!(
            barriers(&zones, Some(&crossing), map),
            vec![(0, 0, 0, 1079)]
        );
        // A crossing on a line no screen edge lies on chooses nothing.
        let elsewhere = [edge(Side::Left, -10, 0, 2160)];
        assert!(barriers(&zones, Some(&elsewhere), map).is_empty());
    }

    #[test]
    fn a_mirrored_screen_counts_once() {
        let zones = [zone(0, 0, 1920, 1080), zone(0, 0, 1920, 1080)];
        assert_eq!(barriers(&zones, None, StageMap::IDENTITY).len(), 4);
    }
}
