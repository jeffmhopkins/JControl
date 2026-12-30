//! Where windows and screenshots are, in the pixels the monitor list uses. Plain functions,
//! built and tested on every OS.
//!
//! Core Graphics gives a window's bounds in points on the global desktop, like a display's.
//! [`crate::geometry`] places each display's monitor at its origin times its own pixels per
//! point, so a window is placed the same way: from the origin of the display it is mostly
//! on, by that display's scale. A window's pixel inside a monitor is then the pixel of that
//! monitor's screenshot, Retina or not.

use jc_core::msg::{Monitor, Position};
use jc_core::platform::{DesktopWindow, PlatformError};

use crate::geometry::{DisplayInfo, desktop_scale, monitor_of};

/// Why a screenshot or the window list was refused: macOS hasn't given JControl Screen
/// Recording. Agents see it as the tool's error.
pub const NO_SCREEN_RECORDING: &str = "JControl needs Screen Recording to see this Mac's \
     screen and window titles: turn it on in System Settings, Privacy & Security, Screen & \
     System Audio Recording";

/// `SCStreamErrorUserDeclined`: ScreenCaptureKit's code for a capture the user or the system
/// refused.
pub const SC_USER_DECLINED: isize = -3801;

/// A rectangle on the global desktop, in points, top-left origin, as Core Graphics gives it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointRect {
    /// Its left edge.
    pub x: f64,
    /// Its top edge.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
}

/// One entry of `CGWindowListCopyWindowInfo`, front to back.
#[derive(Clone, PartialEq)]
pub struct WindowEntry {
    /// `kCGWindowLayer`: 0 for an application's normal windows; menus, the Dock and the
    /// menu bar sit on higher layers.
    pub layer: i64,
    /// `kCGWindowAlpha`: 0 for a window that is on screen but invisible.
    pub alpha: f64,
    /// `kCGWindowOwnerPID`.
    pub pid: i32,
    /// `kCGWindowOwnerName`, the application's name, or empty.
    pub owner: String,
    /// `kCGWindowName`, or empty: macOS gives it only to a program with Screen Recording.
    pub title: String,
    /// `kCGWindowBounds`.
    pub bounds: PointRect,
    /// `kCGWindowNumber`, the window's `CGWindowID`: its id for the window tools (ADR-0025).
    pub number: u32,
}

impl core::fmt::Debug for WindowEntry {
    /// The title's and owner's length, never their text, as for [`DesktopWindow`].
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "WindowEntry {{ layer: {}, alpha: {}, pid: {}, bounds: {:?}, title: {} bytes, \
             owner: {} bytes }}",
            self.layer,
            self.alpha,
            self.pid,
            self.bounds,
            self.title.len(),
            self.owner.len()
        )
    }
}

/// The windows of `entries` (front to back) an agent sees, topmost first: on the normal
/// layer, visible, titled, not of the process `own_pid`, and on one of `displays`, placed in
/// pixels.
///
/// The focused window is the frontmost window on the normal layer, the active application's
/// key window: macOS raises it above every other application's. When that window is
/// JControl's own, or untitled, no listed window is focused.
#[must_use]
pub fn desktop_windows(
    entries: &[WindowEntry],
    displays: &[DisplayInfo],
    own_pid: i32,
) -> Vec<DesktopWindow> {
    let normal = |e: &&WindowEntry| e.layer == 0 && e.alpha > 0.0;
    let front = entries.iter().position(|e| normal(&e));
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| normal(e) && e.pid != own_pid && !e.title.is_empty())
        .filter_map(|(n, e)| {
            let (origin, width, height) = to_pixels(e.bounds, displays)?;
            Some(DesktopWindow {
                title: e.title.clone(),
                program: e.owner.clone(),
                focused: Some(n) == front,
                origin,
                width,
                height,
                id: u64::from(e.number),
            })
        })
        .collect()
}

/// `rect` in pixels on the virtual desktop of [`crate::geometry::monitor_of`], by the scale
/// of the display of `displays` it overlaps most, or `None` when it is on none of them or
/// has no area.
#[must_use]
pub fn to_pixels(rect: PointRect, displays: &[DisplayInfo]) -> Option<(Position, u32, u32)> {
    let display = displays
        .iter()
        .filter_map(|d| Some((d, overlap(rect, d)?)))
        .max_by(|(_, a), (_, b)| a.total_cmp(b))?
        .0;
    let monitor = monitor_of(display, String::new(), desktop_scale(displays));
    let scale_x = scale(display.size_pixels.0, display.size_points.0);
    let scale_y = scale(display.size_pixels.1, display.size_points.1);
    let x = f64::from(monitor.origin.x) + (rect.x - display.origin_points.0) * scale_x;
    let y = f64::from(monitor.origin.y) + (rect.y - display.origin_points.1) * scale_y;
    let width = size(rect.width * scale_x)?;
    let height = size(rect.height * scale_y)?;
    Some((
        Position {
            x: whole(x),
            y: whole(y),
        },
        width,
        height,
    ))
}

/// Which of `displays` is the one [`crate::geometry::monitor_of`] made `monitor` from: the
/// same origin and size in pixels.
pub fn display_of<'a, I>(monitor: &Monitor, displays: &'a [(I, DisplayInfo)]) -> Option<&'a I> {
    let infos: Vec<DisplayInfo> = displays.iter().map(|(_, info)| *info).collect();
    let desktop = desktop_scale(&infos);
    displays.iter().find_map(|(id, info)| {
        let m = monitor_of(info, String::new(), desktop);
        (m.origin == monitor.origin && m.width == monitor.width && m.height == monitor.height)
            .then_some(id)
    })
}

/// The error for a ScreenCaptureKit failure with `code` and macOS's `description` of it.
#[must_use]
pub fn capture_error(code: isize, description: String) -> PlatformError {
    if code == SC_USER_DECLINED {
        PlatformError::Denied(NO_SCREEN_RECORDING)
    } else {
        PlatformError::Os {
            op: "ScreenCaptureKit",
            message: format!("error {code}: {description}"),
        }
    }
}

/// The area `rect` and `display` share, in square points, or `None` when they don't touch.
fn overlap(rect: PointRect, display: &DisplayInfo) -> Option<f64> {
    let (dx, dy) = display.origin_points;
    let (dw, dh) = display.size_points;
    let width = (rect.x + rect.width).min(dx + dw) - rect.x.max(dx);
    let height = (rect.y + rect.height).min(dy + dh) - rect.y.max(dy);
    (width > 0.0 && height > 0.0).then_some(width * height)
}

/// Pixels per point along one side; 1 for a side with no size, as the monitor list does.
fn scale(pixels: u32, points: f64) -> f64 {
    if points > 0.0 {
        f64::from(pixels) / points
    } else {
        1.0
    }
}

/// `value` rounded to a whole coordinate. A float to integer `as` saturates at `i32`'s
/// range, which a desktop coordinate is far inside.
fn whole(value: f64) -> i32 {
    value.round() as i32
}

/// `value` rounded to a whole, non-zero length, or `None` for no length.
fn size(value: f64) -> Option<u32> {
    let rounded = value.round();
    // A float to integer `as` saturates; a window is far inside u32's range.
    (rounded >= 1.0).then_some(rounded as u32)
}

#[cfg(test)]
mod tests {
    use jc_core::msg::Orientation;

    use super::*;

    fn display(origin: (f64, f64), points: (f64, f64), pixels: (u32, u32)) -> DisplayInfo {
        DisplayInfo {
            origin_points: origin,
            size_points: points,
            size_pixels: pixels,
            rotation: 0.0,
            main: origin == (0.0, 0.0),
        }
    }

    /// A standard 1920×1080 main display, and a Retina laptop display to its right.
    fn desk() -> Vec<DisplayInfo> {
        vec![
            display((0.0, 0.0), (1920.0, 1080.0), (1920, 1080)),
            display((1920.0, 0.0), (1512.0, 982.0), (3024, 1964)),
        ]
    }

    fn rect(x: f64, y: f64, width: f64, height: f64) -> PointRect {
        PointRect {
            x,
            y,
            width,
            height,
        }
    }

    fn entry(layer: i64, pid: i32, title: &str, bounds: PointRect) -> WindowEntry {
        WindowEntry {
            layer,
            alpha: 1.0,
            pid,
            owner: String::from("Safari"),
            title: String::from(title),
            bounds,
            number: 7,
        }
    }

    /// The acceptance check: a window's pixels on a Retina display, taken off its monitor's
    /// origin, are the pixels of that monitor's screenshot.
    #[test]
    fn a_window_on_a_retina_display_lands_on_its_screenshot_pixels() {
        let displays = desk();
        let retina = monitor_of(&displays[1], String::new(), desktop_scale(&displays));
        assert_eq!(retina.origin, Position { x: 3840, y: 0 });
        assert_eq!((retina.width, retina.height), (3024, 1964));

        // 100 points in and 50 down on the Retina display: 200 and 100 of its pixels.
        let (origin, width, height) =
            to_pixels(rect(2020.0, 50.0, 500.0, 300.0), &displays).expect("on a display");
        assert_eq!(
            (origin.x - retina.origin.x, origin.y - retina.origin.y),
            (200, 100)
        );
        assert_eq!((width, height), (1000, 600));
    }

    #[test]
    fn a_window_on_a_standard_display_keeps_its_points() {
        let placed = to_pixels(rect(10.0, 20.0, 800.0, 600.0), &desk());
        assert_eq!(placed, Some((Position { x: 10, y: 20 }, 800, 600)));
    }

    #[test]
    fn a_retina_display_left_of_the_main_one_places_windows_off_its_origin() {
        let displays = [
            display((0.0, 0.0), (1920.0, 1080.0), (1920, 1080)),
            display((-1512.0, 0.0), (1512.0, 982.0), (3024, 1964)),
        ];
        let placed = to_pixels(rect(-1412.0, 10.0, 100.0, 100.0), &displays);
        assert_eq!(placed, Some((Position { x: -2824, y: 20 }, 200, 200)));
    }

    #[test]
    fn a_window_across_two_displays_takes_the_scale_of_the_one_it_is_mostly_on() {
        // 100 points on the standard display, 300 on the Retina one.
        let (origin, width, _) =
            to_pixels(rect(1820.0, 0.0, 400.0, 100.0), &desk()).expect("on a display");
        assert_eq!(width, 800);
        assert_eq!(origin.x, 3840 - 200);
    }

    #[test]
    fn a_window_off_every_display_or_with_no_area_is_not_placed() {
        assert_eq!(to_pixels(rect(9000.0, 0.0, 10.0, 10.0), &desk()), None);
        assert_eq!(to_pixels(rect(10.0, 10.0, 0.0, 10.0), &desk()), None);
        assert_eq!(to_pixels(rect(10.0, 10.0, 10.0, 10.0), &[]), None);
    }

    #[test]
    fn the_list_keeps_titled_normal_windows_of_other_programs_front_first() {
        let entries = [
            entry(25, 1, "Menu bar", rect(0.0, 0.0, 1920.0, 24.0)),
            entry(0, 2, "Front", rect(10.0, 30.0, 400.0, 300.0)),
            entry(0, 3, "", rect(10.0, 30.0, 400.0, 300.0)),
            entry(0, 99, "JControl", rect(10.0, 30.0, 400.0, 300.0)),
            entry(0, 4, "Back", rect(1920.0, 0.0, 100.0, 100.0)),
            WindowEntry {
                alpha: 0.0,
                ..entry(0, 5, "Invisible", rect(0.0, 0.0, 10.0, 10.0))
            },
        ];
        let listed = desktop_windows(&entries, &desk(), 99);
        let titles: Vec<&str> = listed.iter().map(|w| w.title.as_str()).collect();
        assert_eq!(titles, ["Front", "Back"]);
        assert!(listed[0].focused);
        assert!(!listed[1].focused);
        assert_eq!(listed[0].program, "Safari");
        assert_eq!(listed[1].origin, Position { x: 3840, y: 0 });
        assert_eq!((listed[1].width, listed[1].height), (200, 200));
        // The window id is its CGWindowID (ADR-0025).
        assert_eq!(listed[0].id, 7);
    }

    #[test]
    fn no_window_is_focused_when_jcontrol_is_in_front() {
        let entries = [
            entry(0, 99, "JControl", rect(10.0, 30.0, 400.0, 300.0)),
            entry(0, 2, "Behind", rect(10.0, 30.0, 400.0, 300.0)),
        ];
        let listed = desktop_windows(&entries, &desk(), 99);
        assert_eq!(listed.len(), 1);
        assert!(!listed[0].focused);
    }

    #[test]
    fn a_monitor_maps_back_to_the_display_it_was_made_from() {
        let displays: Vec<(u32, DisplayInfo)> = desk()
            .into_iter()
            .zip([1, 2])
            .map(|(d, id)| (id, d))
            .collect();
        let retina = monitor_of(&displays[1].1, String::from("Built-in Display"), 2.0);
        assert_eq!(display_of(&retina, &displays), Some(&2));
        let gone = Monitor {
            name: String::new(),
            origin: Position { x: 5, y: 5 },
            width: 10,
            height: 10,
            orientation: Orientation::Landscape,
            primary: false,
            scale_percent: 100,
        };
        assert_eq!(display_of(&gone, &displays), None);
    }

    #[test]
    fn a_declined_capture_is_the_screen_recording_refusal() {
        assert_eq!(
            capture_error(SC_USER_DECLINED, String::from("declined")),
            PlatformError::Denied(NO_SCREEN_RECORDING)
        );
        assert_eq!(
            capture_error(-3802, String::from("failed to start")),
            PlatformError::Os {
                op: "ScreenCaptureKit",
                message: String::from("error -3802: failed to start"),
            }
        );
    }

    #[test]
    fn an_entry_never_debugs_its_text() {
        let shown = format!("{:?}", entry(0, 2, "secret", rect(0.0, 0.0, 1.0, 1.0)));
        assert!(
            !shown.contains("secret") && !shown.contains("Safari"),
            "{shown}"
        );
    }
}
