//! [`Rect`]: a monitor's area in layout coordinates, and how two of them touch.

use jc_proto::msg::Monitor;

use super::{Offset, Side};

/// An area in layout coordinates: physical pixels, `left` and `top` inside, `right` and
/// `bottom` just outside. Layout coordinates are wide enough that no desktop point plus any
/// offset overflows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rect {
    /// The leftmost column inside.
    pub left: i64,
    /// The top row inside.
    pub top: i64,
    /// The first column right of it.
    pub right: i64,
    /// The first row below it.
    pub bottom: i64,
}

/// Where two areas touch: the side of the first that meets the second, the line they share
/// (a column for [`Side::Left`] and [`Side::Right`], a row for the others), and the run of
/// pixels along it, `start` inside and `end` outside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Touch {
    pub side: Side,
    pub line: i64,
    pub start: i64,
    pub end: i64,
}

impl Rect {
    /// The area `monitor` covers once its PC's desktop is placed at `offset`.
    #[must_use]
    pub fn of(monitor: &Monitor, offset: Offset) -> Self {
        let left = i64::from(monitor.origin.x) + i64::from(offset.x);
        let top = i64::from(monitor.origin.y) + i64::from(offset.y);
        Self {
            left,
            top,
            right: left + i64::from(monitor.width),
            bottom: top + i64::from(monitor.height),
        }
    }

    /// Its width in pixels.
    #[must_use]
    pub fn width(&self) -> i64 {
        self.right - self.left
    }

    /// Its height in pixels.
    #[must_use]
    pub fn height(&self) -> i64 {
        self.bottom - self.top
    }

    /// Whether it covers no pixel.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    /// Whether the pixel at `(x, y)` is inside it.
    #[must_use]
    pub fn contains(&self, x: i64, y: i64) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }

    /// The same area moved by `(dx, dy)`.
    #[must_use]
    pub(super) fn shifted(self, dx: i64, dy: i64) -> Self {
        Self {
            left: self.left + dx,
            top: self.top + dy,
            right: self.right + dx,
            bottom: self.bottom + dy,
        }
    }

    /// The smallest area holding both.
    #[must_use]
    pub(super) fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    /// Whether the two share at least one pixel. Areas that only meet along an edge don't.
    #[must_use]
    pub(super) fn overlaps(&self, other: &Self) -> bool {
        !self.is_empty()
            && !other.is_empty()
            && self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }

    /// Where this area's edge meets `other`'s along at least one pixel, if it does.
    #[must_use]
    pub(super) fn touch(&self, other: &Self) -> Option<Touch> {
        if self.is_empty() || other.is_empty() {
            return None;
        }
        let rows = (self.top.max(other.top), self.bottom.min(other.bottom));
        let columns = (self.left.max(other.left), self.right.min(other.right));
        let (side, line, (start, end)) = if self.right == other.left {
            (Side::Right, self.right, rows)
        } else if self.left == other.right {
            (Side::Left, self.left, rows)
        } else if self.bottom == other.top {
            (Side::Bottom, self.bottom, columns)
        } else if self.top == other.bottom {
            (Side::Top, self.top, columns)
        } else {
            return None;
        };
        (start < end).then_some(Touch {
            side,
            line,
            start,
            end,
        })
    }
}
