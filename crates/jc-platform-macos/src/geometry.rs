//! Monitors from what Core Graphics says about a display.
//!
//! Core Graphics places each display on one global desktop in points, its top-left corner
//! at the main display's top-left, y going down, and gives each display's size in pixels.
//! The wire wants pixels ([`Monitor`]), one desktop with no two monitors overlapping.
//!
//! Every origin is scaled by one factor for the whole desktop: the largest pixels per point
//! of any display ([`desktop_scale`]). Each display's pixel rectangle then fits inside its
//! point rectangle scaled by that factor, so displays that don't overlap in points never
//! overlap in pixels, whatever their own scales (#218). Within that room each display sits
//! against the side nearest the main display: a display left of the main display's left
//! edge keeps its right edge, one above keeps its bottom edge, any other keeps its left or
//! top edge. So a display touching the main display touches it in pixels too. On a desktop
//! whose displays share a scale this is exact; with mixed scales a display that touches
//! only another side display may leave a gap. Checked on a real Mac in M10-18.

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

/// The pixels per point that every origin on a desktop of `displays` is scaled by: the
/// largest of any display along either side, and 1 for an empty desktop.
#[must_use]
pub fn desktop_scale(displays: &[DisplayInfo]) -> f64 {
    displays
        .iter()
        .flat_map(|d| {
            [
                scale(d.size_pixels.0, d.size_points.0),
                scale(d.size_pixels.1, d.size_points.1),
            ]
        })
        .fold(1.0, f64::max)
}

/// The [`Monitor`] for `info`, named `name`, on a desktop scaled by `desktop` pixels per
/// point ([`desktop_scale`]).
#[must_use]
pub fn monitor_of(info: &DisplayInfo, name: String, desktop: f64) -> Monitor {
    let (width, height) = info.size_pixels;
    Monitor {
        name,
        origin: Position {
            x: place(info.origin_points.0, info.size_points.0, width, desktop),
            y: place(info.origin_points.1, info.size_points.1, height, desktop),
        },
        width,
        height,
        orientation: orientation_of(info.rotation),
        primary: info.main,
        scale_percent: scale_percent(scale(width, info.size_points.0)),
    }
}

/// Every display as a monitor on one desktop, in [`sort_monitors`]' order.
#[must_use]
pub fn monitors_of(displays: Vec<(DisplayInfo, String)>) -> Vec<Monitor> {
    let infos: Vec<DisplayInfo> = displays.iter().map(|(info, _)| *info).collect();
    let desktop = desktop_scale(&infos);
    let mut monitors: Vec<Monitor> = displays
        .into_iter()
        .map(|(info, name)| monitor_of(&info, name, desktop))
        .collect();
    sort_monitors(&mut monitors);
    monitors
}

/// The pixel origin along one side of a display at `origin` points, `points` long and
/// `pixels` long, on a desktop scaled by `desktop`. A display wholly before the main
/// display's origin keeps its far edge, so it stays against the main display.
fn place(origin: f64, points: f64, pixels: u32, desktop: f64) -> i32 {
    let end = origin + points;
    if end <= 0.0 {
        to_pixels(end * desktop) - to_pixels(f64::from(pixels))
    } else {
        to_pixels(origin * desktop)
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

/// Pixels per point as [`Monitor::scale_percent`]; a ratio no display has is
/// [`Monitor::NO_SCALE`].
fn scale_percent(per_point: f64) -> u16 {
    let percent = (per_point * 100.0).round();
    if percent >= f64::from(*Monitor::SCALES.start())
        && percent <= f64::from(*Monitor::SCALES.end())
    {
        // In range, so the cast only drops a fraction that rounding already removed.
        percent as u16
    } else {
        Monitor::NO_SCALE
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

    fn main(origin: (f64, f64), points: (f64, f64), pixels: (u32, u32)) -> DisplayInfo {
        DisplayInfo {
            main: true,
            ..display(origin, points, pixels)
        }
    }

    /// Whether two monitors share any pixel.
    fn overlap(a: &Monitor, b: &Monitor) -> bool {
        let (ax, ay, bx, by) = (
            i64::from(a.origin.x),
            i64::from(a.origin.y),
            i64::from(b.origin.x),
            i64::from(b.origin.y),
        );
        ax < bx + i64::from(b.width)
            && bx < ax + i64::from(a.width)
            && ay < by + i64::from(b.height)
            && by < ay + i64::from(a.height)
    }

    #[test]
    fn a_standard_desktop_keeps_its_points_as_pixels() {
        let ms = monitors_of(vec![
            (main((0.0, 0.0), (1920.0, 1080.0), (1920, 1080)), "A".into()),
            (
                display((1920.0, -200.0), (1920.0, 1080.0), (1920, 1080)),
                "B".into(),
            ),
        ]);
        assert_eq!(ms[1].origin, Position { x: 1920, y: -200 });
        assert_eq!((ms[1].width, ms[1].height), (1920, 1080));
        assert_eq!(ms[1].orientation, Orientation::Landscape);
    }

    #[test]
    fn a_retina_desktop_is_scaled_to_pixels() {
        let ms = monitors_of(vec![
            (
                main((0.0, 0.0), (1512.0, 982.0), (3024, 1964)),
                "Built-in".into(),
            ),
            (
                display((-1512.0, 0.0), (1512.0, 982.0), (3024, 1964)),
                "Studio".into(),
            ),
        ]);
        assert_eq!(ms[1].origin, Position { x: -3024, y: 0 });
        assert_eq!((ms[1].width, ms[1].height), (3024, 1964));
    }

    #[test]
    fn a_standard_display_right_of_a_retina_laptop_does_not_overlap_it() {
        // #218: the most common Mac desk.
        let ms = monitors_of(vec![
            (
                main((0.0, 0.0), (1512.0, 982.0), (3024, 1964)),
                "Built-in".into(),
            ),
            (
                display((1512.0, 0.0), (1920.0, 1080.0), (1920, 1080)),
                "Dell".into(),
            ),
        ]);
        assert!(!overlap(&ms[0], &ms[1]), "{ms:?}");
        // It still touches the laptop's right edge.
        assert_eq!(ms[1].origin.x, 3024);
        // Each display says its own pixels per point.
        assert_eq!((ms[0].scale_percent, ms[1].scale_percent), (200, 100));
    }

    #[test]
    fn displays_left_of_and_above_the_main_display_stay_against_it() {
        let ms = monitors_of(vec![
            (
                main((0.0, 0.0), (1512.0, 982.0), (3024, 1964)),
                "Built-in".into(),
            ),
            (
                display((-1920.0, 0.0), (1920.0, 1080.0), (1920, 1080)),
                "Left".into(),
            ),
            (
                display((0.0, -1080.0), (1920.0, 1080.0), (1920, 1080)),
                "Above".into(),
            ),
        ]);
        let left = ms.iter().find(|m| m.name == "Left").expect("left");
        let above = ms.iter().find(|m| m.name == "Above").expect("above");
        assert_eq!(left.origin.x + 1920, 0);
        assert_eq!(above.origin.y + 1080, 0);
        for a in &ms {
            for b in &ms {
                assert!(std::ptr::eq(a, b) || !overlap(a, b), "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn mixed_scales_in_a_row_never_overlap() {
        // Four displays in a row, alternating 2x and 1x, with the main one second.
        let mut displays = Vec::new();
        let mut x = -1512.0;
        for (n, two_x) in [true, false, true, false].into_iter().enumerate() {
            let (pts, px) = if two_x {
                ((1512.0, 982.0), (3024, 1964))
            } else {
                ((1920.0, 1080.0), (1920, 1080))
            };
            let mut info = display((x, 0.0), pts, px);
            info.main = n == 1;
            displays.push((info, format!("{n}")));
            x += pts.0;
        }
        let ms = monitors_of(displays);
        for a in &ms {
            for b in &ms {
                assert!(std::ptr::eq(a, b) || !overlap(a, b), "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn a_desktop_with_no_size_is_not_scaled() {
        assert!(
            (desktop_scale(&[display((0.0, 0.0), (0.0, 0.0), (0, 0))]) - 1.0).abs() < f64::EPSILON
        );
        let m = monitor_of(&display((10.0, 20.0), (0.0, 0.0), (0, 0)), "x".into(), 1.0);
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
                monitor_of(&info, String::new(), 1.0)
            })
            .collect();
        sort_monitors(&mut ms);
        let xs: Vec<i32> = ms.iter().map(|m| m.origin.x).collect();
        assert_eq!(xs, [500, -100, 0]);
    }
}
