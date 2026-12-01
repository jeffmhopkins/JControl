//! The arithmetic of pointer injection, kept apart from the socket so it can be tested: where
//! a desktop position lands in the compositor's regions, and how wheel turns become the whole
//! notches GNOME acts on.

use jc_proto::msg::{Position, WHEEL_NOTCH, Wheel};

/// One region of an absolute pointer device, in the compositor's stage coordinates: the
/// logical pixels of GNOME's layout, or its physical ones when the layout mode is physical.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Region {
    /// Left edge.
    pub x: u32,
    /// Top edge.
    pub y: u32,
    /// Width; the region holds `x..x + width`.
    pub width: u32,
    /// Height; the region holds `y..y + height`.
    pub height: u32,
}

impl Region {
    fn contains(&self, x: f64, y: f64) -> bool {
        let (left, top) = (f64::from(self.x), f64::from(self.y));
        x >= left
            && x < left + f64::from(self.width)
            && y >= top
            && y < top + f64::from(self.height)
    }

    /// The point of this region nearest to `(x, y)`, and the squared distance to it.
    fn nearest(&self, x: f64, y: f64) -> ((f64, f64), f64) {
        let (left, top) = (f64::from(self.x), f64::from(self.y));
        // The last pixel's left edge, so the point stays inside the half-open region.
        let right = left + f64::from(self.width.saturating_sub(1));
        let bottom = top + f64::from(self.height.saturating_sub(1));
        let point = (x.clamp(left, right), y.clamp(top, bottom));
        let distance = (point.0 - x).powi(2) + (point.1 - y).powi(2);
        (point, distance)
    }
}

/// Where `at`, a point on this PC's desktop, lands in the stage, given the desktop's
/// `factor`: desktop pixels per stage pixel, the same for the whole desktop
/// (see [`super::WaylandInject::set_desktop_factor`]).
///
/// Returns the index into `regions` and the stage point. A point outside every region moves
/// to the nearest point of the nearest region, since GNOME drops absolute motion outside
/// them. `None` when there is no region, or `factor` is not a positive number.
pub(super) fn to_stage(regions: &[Region], factor: f64, at: Position) -> Option<(usize, f64, f64)> {
    if !(factor.is_finite() && factor > 0.0) {
        return None;
    }
    let (x, y) = (f64::from(at.x) / factor, f64::from(at.y) / factor);
    if let Some(index) = regions.iter().position(|r| r.contains(x, y)) {
        return Some((index, x, y));
    }
    regions
        .iter()
        .enumerate()
        .map(|(index, region)| (index, region.nearest(x, y)))
        .min_by(|a, b| a.1.1.total_cmp(&b.1.1))
        .map(|(index, ((x, y), _))| (index, x, y))
}

/// Turns wheel movement into whole notches, carrying what is left over to the next turn.
///
/// GNOME acts only on whole notches of a discrete scroll and drops the rest, so a
/// high-resolution wheel's eighths of a notch would otherwise never scroll at all.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Notches {
    x: i32,
    y: i32,
}

impl Notches {
    /// Adds `wheel` and returns the whole notches to send now, in libei's directions and
    /// [`WHEEL_NOTCH`]ths: positive `y` is down and positive `x` is right. A wheel's positive
    /// `dy` is away from the user, which scrolls up, so it is negated. Turning back the other
    /// way drops the leftover first, so a reversal answers at once.
    pub(super) fn add(&mut self, wheel: Wheel) -> (i32, i32) {
        (
            take(&mut self.x, wheel.dx),
            take(&mut self.y, wheel.dy.saturating_neg()),
        )
    }
}

fn take(left: &mut i32, delta: i32) -> i32 {
    if left.signum() * delta.signum() < 0 {
        *left = 0;
    }
    let total = left.saturating_add(delta);
    let whole = total / WHEEL_NOTCH * WHEEL_NOTCH;
    *left = total - whole;
    whole
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: Region = Region {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    const RIGHT: Region = Region {
        x: 1920,
        y: 0,
        width: 1280,
        height: 1024,
    };

    fn at(x: i32, y: i32) -> Position {
        Position { x, y }
    }

    #[test]
    fn a_point_inside_a_region_lands_there_unchanged_at_factor_one() {
        let regions = [LEFT, RIGHT];
        assert_eq!(to_stage(&regions, 1.0, at(0, 0)), Some((0, 0.0, 0.0)));
        assert_eq!(
            to_stage(&regions, 1.0, at(1919, 1079)),
            Some((0, 1919.0, 1079.0))
        );
        assert_eq!(to_stage(&regions, 1.0, at(1920, 5)), Some((1, 1920.0, 5.0)));
    }

    #[test]
    fn the_desktop_factor_divides_every_point() {
        // A 4K monitor at 200%: the desktop is 3840 wide, the stage 1920.
        let regions = [LEFT];
        assert_eq!(
            to_stage(&regions, 2.0, at(3839, 2159)),
            Some((0, 1919.5, 1079.5))
        );
        assert_eq!(
            to_stage(&regions, 1.5, at(300, 150)),
            Some((0, 200.0, 100.0))
        );
    }

    #[test]
    fn a_point_outside_every_region_moves_to_the_nearest_one() {
        let regions = [LEFT, RIGHT];
        // Below the shorter right monitor: onto its last row.
        assert_eq!(
            to_stage(&regions, 1.0, at(2000, 1050)),
            Some((1, 2000.0, 1023.0))
        );
        // Left of the desktop.
        assert_eq!(to_stage(&regions, 1.0, at(-50, 10)), Some((0, 0.0, 10.0)));
        // Past the right edge, in the right monitor's last column.
        assert_eq!(to_stage(&regions, 1.0, at(9000, 0)), Some((1, 3199.0, 0.0)));
    }

    #[test]
    fn no_regions_or_a_bad_factor_lands_nowhere() {
        assert_eq!(to_stage(&[], 1.0, at(0, 0)), None);
        assert_eq!(to_stage(&[LEFT], 0.0, at(0, 0)), None);
        assert_eq!(to_stage(&[LEFT], -1.0, at(0, 0)), None);
        assert_eq!(to_stage(&[LEFT], f64::NAN, at(0, 0)), None);
    }

    fn wheel(dx: i32, dy: i32) -> Wheel {
        Wheel { dx, dy }
    }

    #[test]
    fn a_notch_away_from_the_user_scrolls_up() {
        let mut notches = Notches::default();
        assert_eq!(notches.add(wheel(0, 120)), (0, -120));
        assert_eq!(notches.add(wheel(0, -240)), (0, 240));
        assert_eq!(notches.add(wheel(120, 0)), (120, 0));
    }

    #[test]
    fn fractions_of_a_notch_add_up() {
        let mut notches = Notches::default();
        assert_eq!(notches.add(wheel(0, 40)), (0, 0));
        assert_eq!(notches.add(wheel(0, 40)), (0, 0));
        assert_eq!(notches.add(wheel(0, 50)), (0, -120));
        assert_eq!(notches.add(wheel(0, 110)), (0, -120));
        assert_eq!(notches, Notches::default());
    }

    #[test]
    fn turning_back_drops_the_leftover() {
        let mut notches = Notches::default();
        assert_eq!(notches.add(wheel(90, 90)), (0, 0));
        assert_eq!(notches.add(wheel(-120, -120)), (-120, 120));
    }
}
