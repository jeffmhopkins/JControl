//! Where the pointer goes, between the wire's pixels and Core Graphics' points.
//!
//! A peer names an absolute place in this Mac's desktop pixels, as [`crate::geometry`]
//! reported the monitors, and a relative move in pixels. Core Graphics posts the pointer in
//! points. Each display converts by its own pixels per point, so a place is converted by the
//! display it is on, and a move by the display the pointer is on. A place or move that
//! lands off every display is pulled back onto the nearest one, as a real mouse stops at the
//! desktop's edge.

use jc_core::msg::{PointerMotion, Position};

use super::events::Point;
use crate::geometry::{DisplayInfo, monitor_of};

/// One display, in both pixels and points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    /// Its top-left corner in desktop pixels, as its monitor reports it.
    pixel_origin: (f64, f64),
    /// Its size in pixels.
    pixel_size: (f64, f64),
    /// Its top-left corner in points.
    point_origin: (f64, f64),
    /// Its size in points.
    point_size: (f64, f64),
}

impl Screen {
    /// The screen for `info` on a desktop of `desktop` pixels per point
    /// ([`crate::geometry::desktop_scale`]), placed in pixels exactly as its
    /// [`jc_core::msg::Monitor`] is.
    #[must_use]
    pub fn of(info: &DisplayInfo, desktop: f64) -> Self {
        let monitor = monitor_of(info, String::new(), desktop);
        Self {
            pixel_origin: (f64::from(monitor.origin.x), f64::from(monitor.origin.y)),
            pixel_size: (f64::from(monitor.width), f64::from(monitor.height)),
            point_origin: info.origin_points,
            point_size: info.size_points,
        }
    }

    /// Pixels per point along each side; 1 for a side with no size.
    fn scale(&self) -> (f64, f64) {
        let ratio = |pixels: f64, points: f64| {
            if pixels > 0.0 && points > 0.0 {
                pixels / points
            } else {
                1.0
            }
        };
        (
            ratio(self.pixel_size.0, self.point_size.0),
            ratio(self.pixel_size.1, self.point_size.1),
        )
    }

    /// Whether `(x, y)` is on this screen, in the space whose origin and size are given.
    fn holds(origin: (f64, f64), size: (f64, f64), (x, y): (f64, f64)) -> bool {
        x >= origin.0 && x < origin.0 + size.0 && y >= origin.1 && y < origin.1 + size.1
    }

    /// How far `(x, y)` is from this screen, in the space given; 0 on it.
    fn distance(origin: (f64, f64), size: (f64, f64), (x, y): (f64, f64)) -> f64 {
        let gap = |v: f64, start: f64, len: f64| (start - v).max(v - (start + len)).max(0.0);
        gap(x, origin.0, size.0).hypot(gap(y, origin.1, size.1))
    }

    /// `(x, y)` pulled onto this screen, at most `last` short of its right and bottom edges.
    fn clamp(
        origin: (f64, f64),
        size: (f64, f64),
        last: (f64, f64),
        (x, y): (f64, f64),
    ) -> (f64, f64) {
        let side = |v: f64, start: f64, len: f64, last: f64| {
            v.max(start).min(start + (len - last).max(0.0))
        };
        (
            side(x, origin.0, size.0, last.0),
            side(y, origin.1, size.1, last.1),
        )
    }

    /// `pixel`, a place on this screen in desktop pixels, in points.
    fn points_at(&self, (x, y): (f64, f64)) -> Point {
        let (sx, sy) = self.scale();
        Point {
            x: self.point_origin.0 + (x - self.pixel_origin.0) / sx,
            y: self.point_origin.1 + (y - self.pixel_origin.1) / sy,
        }
    }
}

/// The screen nearest `place`, measured in the space `rect` gives each screen.
fn nearest(
    screens: &[Screen],
    place: (f64, f64),
    rect: impl Fn(&Screen) -> ((f64, f64), (f64, f64)),
) -> Option<&Screen> {
    screens.iter().min_by(|a, b| {
        let (ao, asz) = rect(a);
        let (bo, bsz) = rect(b);
        Screen::distance(ao, asz, place).total_cmp(&Screen::distance(bo, bsz, place))
    })
}

/// The point the pointer goes to for `at`, a place in desktop pixels, or `None` with no
/// screens.
#[must_use]
pub fn point_of(screens: &[Screen], at: Position) -> Option<Point> {
    let place = (f64::from(at.x), f64::from(at.y));
    let pixels = |s: &Screen| (s.pixel_origin, s.pixel_size);
    let screen = screens
        .iter()
        .find(|s| Screen::holds(s.pixel_origin, s.pixel_size, place))
        .or_else(|| nearest(screens, place, pixels))?;
    let place = Screen::clamp(screen.pixel_origin, screen.pixel_size, (1.0, 1.0), place);
    Some(screen.points_at(place))
}

/// The screen `at`, a point, is on, or the nearest one; `None` with no screens.
fn screen_at(screens: &[Screen], at: Point) -> Option<&Screen> {
    let points = |s: &Screen| (s.point_origin, s.point_size);
    let here = (at.x, at.y);
    screens
        .iter()
        .find(|s| Screen::holds(s.point_origin, s.point_size, here))
        .or_else(|| nearest(screens, here, points))
}

/// Where `at`, a point on the desktop, is in desktop pixels, by the display it is on (or
/// the nearest one), as the monitor list places that display: the way back from
/// [`point_of`]. `None` with no screens. Input capture reports the local pointer with it.
#[must_use]
pub fn pixel_of(screens: &[Screen], at: Point) -> Option<Position> {
    let screen = screen_at(screens, at)?;
    let (sx, sy) = screen.scale();
    Some(Position {
        x: whole(screen.pixel_origin.0 + (at.x - screen.point_origin.0) * sx),
        y: whole(screen.pixel_origin.1 + (at.y - screen.point_origin.1) * sy),
    })
}

/// Pixels per point along each side on the display `at` is on (or the nearest one); 1 with
/// no screens. Input capture scales the motion it reports by it.
#[must_use]
pub fn scale_at(screens: &[Screen], at: Point) -> (f64, f64) {
    screen_at(screens, at).map_or((1.0, 1.0), Screen::scale)
}

/// `value` rounded to whole pixels. A float to integer `as` saturates at `i32`'s range, which
/// a desktop coordinate is far inside.
fn whole(value: f64) -> i32 {
    value.round() as i32
}

/// The point the pointer goes to when it moves `by` pixels from `from`, or `None` with no
/// screens.
#[must_use]
pub fn moved_by(screens: &[Screen], from: Point, by: PointerMotion) -> Option<Point> {
    let screen = screen_at(screens, from)?;
    let (sx, sy) = screen.scale();
    let to = (
        from.x + f64::from(by.dx) / sx,
        from.y + f64::from(by.dy) / sy,
    );
    if screens
        .iter()
        .any(|s| Screen::holds(s.point_origin, s.point_size, to))
    {
        return Some(Point { x: to.0, y: to.1 });
    }
    // Off every display: it stops at the edge of the one it was on.
    let (x, y) = Screen::clamp(
        screen.point_origin,
        screen.point_size,
        (1.0 / sx, 1.0 / sy),
        to,
    );
    Some(Point { x, y })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(origin: (f64, f64), points: (f64, f64), pixels: (u32, u32)) -> Screen {
        Screen::of(
            &DisplayInfo {
                origin_points: origin,
                size_points: points,
                size_pixels: pixels,
                rotation: 0.0,
                main: false,
            },
            // The desk's scale: its Retina display's two pixels a point.
            2.0,
        )
    }

    /// A Retina laptop, 1512 by 982 points at two pixels a point, with a standard 1920 by
    /// 1080 display on its left, tops level.
    fn desk() -> Vec<Screen> {
        vec![
            screen((0.0, 0.0), (1512.0, 982.0), (3024, 1964)),
            screen((-1920.0, 0.0), (1920.0, 1080.0), (1920, 1080)),
        ]
    }

    fn at(x: i32, y: i32) -> Position {
        Position { x, y }
    }

    fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    #[test]
    fn a_place_on_a_retina_display_halves_into_points() {
        assert_eq!(point_of(&desk(), at(0, 0)), Some(pt(0.0, 0.0)));
        assert_eq!(point_of(&desk(), at(1000, 501)), Some(pt(500.0, 250.5)));
    }

    #[test]
    fn a_place_on_the_standard_display_keeps_its_pixels() {
        assert_eq!(point_of(&desk(), at(-1920, 10)), Some(pt(-1920.0, 10.0)));
        assert_eq!(point_of(&desk(), at(-1, 1079)), Some(pt(-1.0, 1079.0)));
    }

    #[test]
    fn a_place_off_the_desktop_is_pulled_onto_the_nearest_display() {
        // Below the laptop, which is shorter than its neighbour.
        assert_eq!(point_of(&desk(), at(100, 3000)), Some(pt(50.0, 981.5)));
        // Left of everything.
        assert_eq!(point_of(&desk(), at(-5000, 20)), Some(pt(-1920.0, 20.0)));
        // Past the right edge, onto the laptop's last column.
        assert_eq!(point_of(&desk(), at(9000, 5)), Some(pt(1511.5, 2.5)));
    }

    #[test]
    fn no_screens_has_no_place() {
        assert_eq!(point_of(&[], at(0, 0)), None);
        assert_eq!(
            moved_by(&[], pt(0.0, 0.0), PointerMotion { dx: 1, dy: 1 }),
            None
        );
    }

    #[test]
    fn a_move_is_scaled_by_the_display_the_pointer_is_on() {
        let by = PointerMotion { dx: 10, dy: -4 };
        assert_eq!(
            moved_by(&desk(), pt(100.0, 100.0), by),
            Some(pt(105.0, 98.0))
        );
        assert_eq!(
            moved_by(&desk(), pt(-1000.0, 100.0), by),
            Some(pt(-990.0, 96.0))
        );
    }

    #[test]
    fn a_move_crosses_onto_the_next_display() {
        let by = PointerMotion { dx: 4, dy: 0 };
        assert_eq!(moved_by(&desk(), pt(-1.0, 500.0), by), Some(pt(3.0, 500.0)));
    }

    #[test]
    fn a_move_off_the_desktop_stops_at_the_edge_of_its_display() {
        let up = PointerMotion { dx: 0, dy: -50 };
        assert_eq!(moved_by(&desk(), pt(10.0, 5.0), up), Some(pt(10.0, 0.0)));
        // Down off the laptop stops on its last row, though the taller display is nearer.
        let down = PointerMotion { dx: 0, dy: 400 };
        assert_eq!(
            moved_by(&desk(), pt(10.0, 900.0), down),
            Some(pt(10.0, 981.5))
        );
        assert_eq!(
            moved_by(&desk(), pt(-100.0, 1000.0), down),
            Some(pt(-100.0, 1079.0))
        );
    }

    #[test]
    fn a_pointer_off_every_display_moves_onto_the_nearest() {
        let by = PointerMotion { dx: 2, dy: 0 };
        assert_eq!(moved_by(&desk(), pt(10.0, -10.0), by), Some(pt(11.0, 0.0)));
    }

    #[test]
    fn a_point_goes_back_to_the_pixels_it_came_from() {
        let desk = desk();
        for at in [
            at(0, 0),
            at(1000, 500),
            at(-1920, 10),
            at(-1, 1079),
            at(3022, 1962),
        ] {
            let point = point_of(&desk, at).expect("a point");
            assert_eq!(pixel_of(&desk, point), Some(at));
        }
    }

    #[test]
    fn a_point_off_every_display_is_placed_by_the_nearest() {
        // Right of the Retina laptop: its scale, counted on from its edge.
        assert_eq!(pixel_of(&desk(), pt(1522.0, 0.0)), Some(at(3044, 0)));
        assert_eq!(pixel_of(&[], pt(0.0, 0.0)), None);
    }

    #[test]
    fn the_scale_is_the_display_the_point_is_on() {
        assert_eq!(scale_at(&desk(), pt(10.0, 10.0)), (2.0, 2.0));
        assert_eq!(scale_at(&desk(), pt(-10.0, 10.0)), (1.0, 1.0));
        assert_eq!(scale_at(&[], pt(0.0, 0.0)), (1.0, 1.0));
    }
}
