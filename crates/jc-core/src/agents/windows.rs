//! `list_windows` (ADR-0022): the windows a platform lists on the virtual desktop, placed on
//! the monitor each is mostly on, in that monitor's pixels, the coordinates a screenshot
//! of it and the pointer tools take.

use jc_proto::msg::{
    AgentWindow, MAX_AGENT_WINDOWS, MAX_WINDOW_TEXT_LEN, Monitor, Position, WindowPlace,
};

use super::cap;
use crate::platform::DesktopWindow;

/// The windows of `listed`, topmost first, each on the monitor of `monitors` it overlaps
/// most and cut to that monitor. A window on no monitor is left out, and at most
/// [`MAX_AGENT_WINDOWS`] are kept. Titles and program names are cut to
/// [`MAX_WINDOW_TEXT_LEN`] bytes, without control characters.
pub(super) fn place(listed: Vec<DesktopWindow>, monitors: &[Monitor]) -> Vec<AgentWindow> {
    listed
        .into_iter()
        .filter_map(|window| {
            let (index, rect) = monitors
                .iter()
                .enumerate()
                .filter_map(|(index, monitor)| Some((index, overlap(&window, monitor)?)))
                .max_by_key(|(_, rect)| u64::from(rect.2) * u64::from(rect.3))?;
            Some(AgentWindow {
                title: cap(&window.title, MAX_WINDOW_TEXT_LEN),
                program: cap(&window.program, MAX_WINDOW_TEXT_LEN),
                focused: window.focused,
                monitor: u16::try_from(index).ok()?,
                x: rect.0,
                y: rect.1,
                width: rect.2,
                height: rect.3,
                window: window.id,
            })
        })
        .take(MAX_AGENT_WINDOWS)
        .collect()
}

/// Where a window's image, `width` by `height` pixels from `origin` on the virtual desktop,
/// lies (ADR-0025): its corner in the pixels of the monitor of `monitors` it overlaps most,
/// or `None` when it is on no monitor.
pub(super) fn locate(
    origin: Position,
    width: u32,
    height: u32,
    monitors: &[Monitor],
) -> Option<WindowPlace> {
    let area = DesktopWindow {
        title: String::new(),
        program: String::new(),
        focused: false,
        origin,
        width,
        height,
        id: 0,
    };
    let (index, monitor) = monitors
        .iter()
        .enumerate()
        .filter_map(|(index, monitor)| {
            let rect = overlap(&area, monitor)?;
            Some(((index, monitor), u64::from(rect.2) * u64::from(rect.3)))
        })
        .max_by_key(|(_, size)| *size)?
        .0;
    Some(WindowPlace {
        monitor: u16::try_from(index).ok()?,
        x: i32::try_from(i64::from(origin.x) - i64::from(monitor.origin.x)).ok()?,
        y: i32::try_from(i64::from(origin.y) - i64::from(monitor.origin.y)).ok()?,
    })
}

/// Whether a window list a peer sent keeps to the limits.
pub(super) fn valid(windows: &[AgentWindow]) -> bool {
    windows.len() <= MAX_AGENT_WINDOWS
        && windows
            .iter()
            .all(|w| w.title.len() <= MAX_WINDOW_TEXT_LEN && w.program.len() <= MAX_WINDOW_TEXT_LEN)
}

/// The part of `window` on `monitor`, as left, top, width and height in the monitor's
/// pixels, or `None` when they don't overlap.
fn overlap(window: &DesktopWindow, monitor: &Monitor) -> Option<(u32, u32, u32, u32)> {
    let (wl, wt) = (i64::from(window.origin.x), i64::from(window.origin.y));
    let (wr, wb) = (wl + i64::from(window.width), wt + i64::from(window.height));
    let (ml, mt) = (i64::from(monitor.origin.x), i64::from(monitor.origin.y));
    let (mr, mb) = (
        ml + i64::from(monitor.width),
        mt + i64::from(monitor.height),
    );
    let (left, top) = (wl.max(ml), wt.max(mt));
    let (right, bottom) = (wr.min(mr), wb.min(mb));
    if right <= left || bottom <= top {
        return None;
    }
    Some((
        u32::try_from(left - ml).ok()?,
        u32::try_from(top - mt).ok()?,
        u32::try_from(right - left).ok()?,
        u32::try_from(bottom - top).ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use jc_proto::msg::{Orientation, Position};

    use super::*;

    fn monitor(x: i32, y: i32, width: u32, height: u32) -> Monitor {
        Monitor {
            name: String::from("Display"),
            origin: Position { x, y },
            width,
            height,
            orientation: Orientation::Landscape,
            primary: x == 0 && y == 0,
            scale_percent: 100,
        }
    }

    fn window(title: &str, x: i32, y: i32, width: u32, height: u32) -> DesktopWindow {
        DesktopWindow {
            title: title.to_owned(),
            program: String::from("app"),
            focused: false,
            origin: Position { x, y },
            width,
            height,
            id: 7,
        }
    }

    /// Two 1920x1080 monitors: index 0 at the origin, index 1 to its left.
    fn two() -> Vec<Monitor> {
        vec![monitor(0, 0, 1920, 1080), monitor(-1920, 0, 1920, 1080)]
    }

    #[test]
    fn a_window_is_given_in_its_monitors_pixels() {
        let placed = place(vec![window("left", -1800, 100, 800, 600)], &two());
        assert_eq!(placed.len(), 1);
        let w = &placed[0];
        assert_eq!(
            (w.monitor, w.x, w.y, w.width, w.height),
            (1, 120, 100, 800, 600)
        );
        assert_eq!((w.title.as_str(), w.program.as_str()), ("left", "app"));
        assert_eq!(w.window, 7);
    }

    #[test]
    fn a_window_image_is_placed_whole_on_the_monitor_it_is_mostly_on() {
        // 300 pixels on monitor 1, 500 on monitor 0: its corner is left of monitor 0.
        assert_eq!(
            locate(Position { x: -300, y: -8 }, 800, 400, &two()),
            Some(WindowPlace {
                monitor: 0,
                x: -300,
                y: -8
            })
        );
        assert_eq!(
            locate(Position { x: -1800, y: 100 }, 800, 600, &two()),
            Some(WindowPlace {
                monitor: 1,
                x: 120,
                y: 100
            })
        );
        assert_eq!(locate(Position { x: 5000, y: 0 }, 10, 10, &two()), None);
    }

    #[test]
    fn a_window_across_two_monitors_goes_to_the_one_it_is_mostly_on_and_is_cut_to_it() {
        // 300 pixels on monitor 1, 500 on monitor 0.
        let placed = place(vec![window("across", -300, 0, 800, 400)], &two());
        let w = &placed[0];
        assert_eq!(
            (w.monitor, w.x, w.y, w.width, w.height),
            (0, 0, 0, 500, 400)
        );
    }

    #[test]
    fn a_window_on_no_monitor_is_left_out_and_order_is_kept() {
        let placed = place(
            vec![
                window("top", 0, 0, 10, 10),
                window("off", 5000, 5000, 10, 10),
                window("below", 100, 100, 10, 10),
            ],
            &two(),
        );
        let titles: Vec<&str> = placed.iter().map(|w| w.title.as_str()).collect();
        assert_eq!(titles, ["top", "below"]);
    }

    #[test]
    fn long_titles_and_too_many_windows_are_cut() {
        let long = "é".repeat(MAX_WINDOW_TEXT_LEN);
        let many = (0..MAX_AGENT_WINDOWS + 5)
            .map(|_| window(&long, 0, 0, 10, 10))
            .collect();
        let placed = place(many, &two());
        assert_eq!(placed.len(), MAX_AGENT_WINDOWS);
        assert!(placed[0].title.len() <= MAX_WINDOW_TEXT_LEN);
        assert!(valid(&placed));
    }

    #[test]
    fn a_peers_list_over_the_limits_is_not_valid() {
        let mut placed = place(vec![window("ok", 0, 0, 10, 10)], &two());
        assert!(valid(&placed));
        placed[0].title = "x".repeat(MAX_WINDOW_TEXT_LEN + 1);
        assert!(!valid(&placed));
    }
}
