//! Monitors from what Core Graphics says about a display.
//!
//! Core Graphics places each display on one global desktop in points, its top-left corner
//! at the main display's top-left, y going down, and gives each display's size in pixels.
//! The wire wants pixels ([`Monitor`]), so each display's origin is scaled by that display's
//! own pixels per point. On a desktop whose displays share a scale that is exact. With a
//! Retina display beside a standard one it keeps each display's size and the order of the
//! displays, but the gaps between them grow or shrink; the layout editor places monitors
//! by their edges, so the shared edge stays the same edge. Checked on a real Mac in M10-18.

use jc_core::msg::{Monitor, Orientation, Position};

/// One display as Core Graphics reports it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayInfo {
    /// Its top-left corner on the global desktop, in points: `CGDisplayBounds`' origin.
    pub origin_points: (f64, f64),
    /// Its size on the desktop in points, as turned: `CGDisplayBounds`' size.
    pub size_points: (f64, f64),
    /// Its size in pixels, as turned: `CGDisplayPixelsWide` and `CGDisplayPixelsHigh`.
    pub size_pixels: (u32, u32),
    /// How far it is turned clockwise, in degrees: `CGDisplayRotation`.
    pub rotation: f64,
    /// Whether it is the main display, the one with the menu bar.
    pub main: bool,
}

/// The [`Monitor`] for `info`, named `name`.
#[must_use]
pub fn monitor_of(info: &DisplayInfo, name: String) -> Monitor {
    let (width, height) = info.size_pixels;
    let scale_x = scale(width, info.size_points.0);
    let scale_y = scale(height, info.size_points.1);
    Monitor {
        name,
        origin: Position {
            x: to_pixels(info.origin_points.0 * scale_x),
            y: to_pixels(info.origin_points.1 * scale_y),
        },
        width,
        height,
        orientation: orientation_of(info.rotation),
        primary: info.main,
    }
}

/// Pixels per point along one side; 1 for a side with no size.
fn scale(pixels: u32, points: f64) -> f64 {
    if points > 0.0 {
        f64::from(pixels) / points
    } else {
        1.0
    }
}

/// `value` rounded to whole pixels. A float to integer `as` saturates at `i32`'s range, which
/// a desktop coordinate is far inside.
fn to_pixels(value: f64) -> i32 {
    value.round() as i32
}

/// The orientation of a display turned `degrees` clockwise, to the nearest quarter turn.
#[must_use]
pub fn orientation_of(degrees: f64) -> Orientation {
    let quarter = (degrees / 90.0).round().rem_euclid(4.0);
    if quarter == 1.0 {
        Orientation::Portrait
    } else if quarter == 2.0 {
        Orientation::LandscapeFlipped
    } else if quarter == 3.0 {
        Orientation::PortraitFlipped
    } else {
        Orientation::Landscape
    }
}

/// Monitors in the order the layout editor lists them: the main display first, then left to
/// right and top to bottom.
pub fn sort_monitors(monitors: &mut [Monitor]) {
    monitors.sort_by_key(|m| (!m.primary, m.origin.x, m.origin.y));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(origin: (f64, f64), points: (f64, f64), pixels: (u32, u32)) -> DisplayInfo {
        DisplayInfo {
            origin_points: origin,
            size_points: points,
            size_pixels: pixels,
            rotation: 0.0,
            main: false,
        }
    }

    #[test]
    fn a_standard_display_keeps_its_points_as_pixels() {
        let m = monitor_of(
            &display((1920.0, -200.0), (1920.0, 1080.0), (1920, 1080)),
            "Dell".into(),
        );
        assert_eq!(m.origin, Position { x: 1920, y: -200 });
        assert_eq!((m.width, m.height), (1920, 1080));
        assert_eq!(m.orientation, Orientation::Landscape);
    }

    #[test]
    fn a_retina_display_is_scaled_to_pixels() {
        let m = monitor_of(
            &display((-1512.0, 0.0), (1512.0, 982.0), (3024, 1964)),
            "Built-in Retina Display".into(),
        );
        assert_eq!(m.origin, Position { x: -3024, y: 0 });
        assert_eq!((m.width, m.height), (3024, 1964));
    }

    #[test]
    fn a_display_with_no_size_is_not_scaled() {
        let m = monitor_of(&display((10.0, 20.0), (0.0, 0.0), (0, 0)), "x".into());
        assert_eq!(m.origin, Position { x: 10, y: 20 });
    }

    #[test]
    fn rotation_rounds_to_quarter_turns() {
        assert_eq!(orientation_of(0.0), Orientation::Landscape);
        assert_eq!(orientation_of(90.0), Orientation::Portrait);
        assert_eq!(orientation_of(180.0), Orientation::LandscapeFlipped);
        assert_eq!(orientation_of(270.0), Orientation::PortraitFlipped);
        assert_eq!(orientation_of(-90.0), Orientation::PortraitFlipped);
        assert_eq!(orientation_of(360.0), Orientation::Landscape);
        assert_eq!(orientation_of(89.6), Orientation::Portrait);
    }

    #[test]
    fn the_main_display_sorts_first_then_left_to_right() {
        let mut ms: Vec<Monitor> = [(-100, false), (500, true), (0, false)]
            .into_iter()
            .map(|(x, main)| {
                let mut info = display((f64::from(x), 0.0), (100.0, 100.0), (100, 100));
                info.main = main;
                monitor_of(&info, String::new())
            })
            .collect();
        sort_monitors(&mut ms);
        let xs: Vec<i32> = ms.iter().map(|m| m.origin.x).collect();
        assert_eq!(xs, [500, -100, 0]);
    }
}
