//! Where the pointer barriers go.
//!
//! The InputCapture portal starts a capture when the pointer pushes against a barrier, and a
//! barrier must lie on the outside edge of the desktop: an edge of a zone (a monitor, in
//! stage coordinates) that no other zone touches. Barriers go on every such edge, or only on
//! the parts of them where the pointer crosses to another PC, once those are known
//! ([`PortalCapture::set_crossing_edges`](super::PortalCapture::set_crossing_edges)).

use crate::wayland::displays::StageMap;

/// A side of a monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// The left edge.
    Left,
    /// The right edge.
    Right,
    /// The top edge.
    Top,
    /// The bottom edge.
    Bottom,
}

/// A stretch of a monitor's edge.
///
/// `line` is the coordinate the edge lies on, one past the monitor: for [`Side::Right`],
/// the monitor's left plus its width; for [`Side::Left`], its left. `start` to `end`, `end`
/// not included, is the stretch along it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Edge {
    /// Which side of the monitor.
    pub side: Side,
    /// The x of a left or right edge, or the y of a top or bottom one.
    pub line: i32,
    /// Where the stretch starts along the edge.
    pub start: i32,
    /// Where it ends, not included.
    pub end: i32,
}

/// A zone the portal reports: one monitor's rectangle on the stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Zone {
    /// Left.
    pub x: i32,
    /// Top.
    pub y: i32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

impl Zone {
    fn right(self) -> i32 {
        self.x.saturating_add_unsigned(self.width)
    }

    fn bottom(self) -> i32 {
        self.y.saturating_add_unsigned(self.height)
    }

    /// The edge on `side`, whole.
    fn edge(self, side: Side) -> Edge {
        let (line, start, end) = match side {
            Side::Left => (self.x, self.y, self.bottom()),
            Side::Right => (self.right(), self.y, self.bottom()),
            Side::Top => (self.y, self.x, self.right()),
            Side::Bottom => (self.bottom(), self.x, self.right()),
        };
        Edge {
            side,
            line,
            start,
            end,
        }
    }
}

const fn opposite(side: Side) -> Side {
    match side {
        Side::Left => Side::Right,
        Side::Right => Side::Left,
        Side::Top => Side::Bottom,
        Side::Bottom => Side::Top,
    }
}

/// Removes `cut` from every span in `spans`.
fn subtract(spans: Vec<(i32, i32)>, cut: (i32, i32)) -> Vec<(i32, i32)> {
    let mut out = Vec::with_capacity(spans.len() + 1);
    for (start, end) in spans {
        if cut.1 <= start || cut.0 >= end {
            out.push((start, end));
            continue;
        }
        if cut.0 > start {
            out.push((start, cut.0));
        }
        if cut.1 < end {
            out.push((cut.1, end));
        }
    }
    out
}

/// The outside edges of the desktop: each zone's edges, less the parts another zone
/// touches. In zone order, then left, right, top, bottom.
#[must_use]
pub fn outer_edges(zones: &[Zone]) -> Vec<Edge> {
    let mut edges = Vec::new();
    for (index, zone) in zones.iter().enumerate() {
        for side in [Side::Left, Side::Right, Side::Top, Side::Bottom] {
            let edge = zone.edge(side);
            let mut spans = vec![(edge.start, edge.end)];
            for (other_index, other) in zones.iter().enumerate() {
                if other_index == index {
                    continue;
                }
                let facing = other.edge(opposite(side));
                if facing.line == edge.line {
                    spans = subtract(spans, (facing.start, facing.end));
                }
            }
            edges.extend(spans.into_iter().filter(|(start, end)| start < end).map(
                |(start, end)| Edge {
                    side,
                    line: edge.line,
                    start,
                    end,
                },
            ));
        }
    }
    edges
}

/// The barriers to set: the outer edges, cut down to `crossing` when given (in desktop
/// coordinates, mapped to the stage with `map`). Each is `(x1, y1, x2, y2)` on the stage,
/// both ends included, as the portal takes them.
#[must_use]
pub fn barriers(
    zones: &[Zone],
    crossing: Option<&[Edge]>,
    map: StageMap,
) -> Vec<(i32, i32, i32, i32)> {
    let outer = outer_edges(zones);
    let chosen: Vec<Edge> = match crossing {
        None => outer,
        Some(crossing) => {
            let mut chosen = Vec::new();
            for wanted in crossing {
                let wanted = Edge {
                    side: wanted.side,
                    line: map.coordinate_to_stage(wanted.line),
                    start: map.coordinate_to_stage(wanted.start),
                    end: map.coordinate_to_stage(wanted.end),
                };
                for edge in &outer {
                    if edge.side == wanted.side && edge.line == wanted.line {
                        let start = edge.start.max(wanted.start);
                        let end = edge.end.min(wanted.end);
                        if start < end {
                            chosen.push(Edge {
                                start,
                                end,
                                ..*edge
                            });
                        }
                    }
                }
            }
            chosen
        }
    };
    chosen
        .into_iter()
        .map(|edge| {
            let last = edge.end - 1;
            match edge.side {
                Side::Left | Side::Right => (edge.line, edge.start, edge.line, last),
                Side::Top | Side::Bottom => (edge.start, edge.line, last, edge.line),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn zone(x: i32, y: i32, width: u32, height: u32) -> Zone {
        Zone {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn one_monitor_has_four_outer_edges() {
        let b = barriers(&[zone(0, 0, 1920, 1080)], None, StageMap::IDENTITY);
        assert_eq!(
            b,
            [
                (0, 0, 0, 1079),
                (1920, 0, 1920, 1079),
                (0, 0, 1919, 0),
                (0, 1080, 1919, 1080),
            ]
        );
    }

    #[test]
    fn where_two_monitors_touch_there_is_no_barrier() {
        // A 1080p monitor right of a taller 1440p one, their tops aligned.
        let zones = [zone(0, 0, 2560, 1440), zone(2560, 0, 1920, 1080)];
        let edges = outer_edges(&zones);
        // The first one's right edge is outside only below the second.
        assert!(edges.contains(&Edge {
            side: Side::Right,
            line: 2560,
            start: 1080,
            end: 1440
        }));
        // The second one's left edge is touched all along.
        assert!(!edges.iter().any(|e| e.side == Side::Left && e.line == 2560));
        assert_eq!(edges.iter().filter(|e| e.side == Side::Right).count(), 2);
    }

    #[test]
    fn crossing_edges_narrow_the_barriers_and_are_mapped_to_the_stage() {
        // One 4K monitor at 200%: 1920 by 1080 on the stage.
        let zones = [zone(0, 0, 1920, 1080)];
        let map = crate::wayland::displays::StageMap::IDENTITY;
        assert_eq!(map.factor(), 1.0);
        let crossing = [Edge {
            side: Side::Right,
            line: 1920,
            start: 100,
            end: 5000,
        }];
        assert_eq!(
            barriers(&zones, Some(&crossing), map),
            [(1920, 100, 1920, 1079)]
        );
        // An edge that isn't outside, or is on another line, gets no barrier.
        let inside = [Edge {
            side: Side::Right,
            line: 1000,
            start: 0,
            end: 1080,
        }];
        assert!(barriers(&zones, Some(&inside), map).is_empty());
        assert!(barriers(&zones, Some(&[]), map).is_empty());
    }

    #[test]
    fn crossing_edges_in_desktop_pixels_land_on_the_scaled_stage() {
        let state = crate::wayland::displays::DisplayState {
            layout_mode: crate::wayland::displays::LayoutMode::Logical,
            monitors: vec![crate::wayland::displays::LogicalMonitor {
                x: 0,
                y: 0,
                scale: 2.0,
                transform: 0,
                primary: true,
                mode: Some((3840, 2160)),
                name: String::new(),
            }],
        };
        let (_, map) = crate::wayland::displays::layout(&state);
        let crossing = [Edge {
            side: Side::Top,
            line: 0,
            start: 1920,
            end: 3840,
        }];
        assert_eq!(
            barriers(&[zone(0, 0, 1920, 1080)], Some(&crossing), map),
            [(960, 0, 1919, 0)]
        );
    }
}
