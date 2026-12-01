//! The virtual desktop's rectangle, and turning a point on it into the normalized
//! coordinates that `SendInput` takes for an absolute move.

use jc_proto::msg::Position;

/// The rectangle that holds every monitor, in physical pixels, as Windows reports it
/// (`SM_XVIRTUALSCREEN` and its siblings). Its origin is the primary monitor's top-left
/// corner, so `left` and `top` are negative when a monitor sits left of or above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VirtualDesktop {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

/// The largest coordinate `SendInput` takes with `MOUSEEVENTF_ABSOLUTE`.
const NORMALIZED_MAX: i64 = 65_535;

impl VirtualDesktop {
    /// `at` in the 0 to 65 535 space that `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`
    /// spans across this desktop, or `None` while the desktop is empty (no monitor). A point
    /// off the desktop lands on its nearest edge, as a real mouse would stop there.
    ///
    /// Windows maps a normalized `n` to pixel `n * width / 65 536`, rounded down, so each
    /// pixel is aimed at its centre: that lands on the right pixel on desktops up to
    /// 32 768 pixels wide.
    pub(crate) fn normalize(self, at: Position) -> Option<(i32, i32)> {
        Some((
            normalize_axis(at.x, self.left, self.width)?,
            normalize_axis(at.y, self.top, self.height)?,
        ))
    }
}

fn normalize_axis(value: i32, origin: i32, extent: i32) -> Option<i32> {
    if extent <= 0 {
        return None;
    }
    let extent = i64::from(extent);
    let offset = (i64::from(value) - i64::from(origin)).clamp(0, extent - 1);
    let normalized = ((offset * 2 + 1) * 65_536 / (extent * 2)).min(NORMALIZED_MAX);
    i32::try_from(normalized).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pixel Windows moves to for a normalized coordinate.
    fn pixel(normalized: i32, origin: i32, extent: i32) -> i32 {
        let pixel = i64::from(normalized) * i64::from(extent) / 65_536 + i64::from(origin);
        i32::try_from(pixel).expect("fits")
    }

    #[test]
    fn every_pixel_on_common_desktops_round_trips() {
        for (origin, extent) in [
            (0, 1),
            (0, 2),
            (0, 1080),
            (0, 1920),
            (-1920, 3840),
            (-2560, 7680),
            (-1440, 5760),
            (0, 15_360),
            (-8000, 32_768),
        ] {
            for value in origin..origin + extent {
                let normalized = normalize_axis(value, origin, extent).expect("non-empty");
                assert!((0..=65_535).contains(&normalized), "{value} of {extent}");
                assert_eq!(
                    pixel(normalized, origin, extent),
                    value,
                    "pixel {value} on {origin}+{extent}"
                );
            }
        }
    }

    #[test]
    fn points_off_the_desktop_stop_at_its_edge() {
        let desktop = VirtualDesktop {
            left: -1920,
            top: -200,
            width: 3840,
            height: 1280,
        };
        let (left, top) = desktop
            .normalize(Position {
                x: i32::MIN,
                y: -5000,
            })
            .expect("non-empty");
        let (right, bottom) = desktop
            .normalize(Position {
                x: i32::MAX,
                y: 9000,
            })
            .expect("non-empty");
        assert_eq!(pixel(left, -1920, 3840), -1920);
        assert_eq!(pixel(top, -200, 1280), -200);
        assert_eq!(pixel(right, -1920, 3840), 1919);
        assert_eq!(pixel(bottom, -200, 1280), 1079);
    }

    #[test]
    fn an_empty_desktop_has_nowhere_to_move() {
        let desktop = VirtualDesktop {
            left: 0,
            top: 0,
            width: 0,
            height: 1080,
        };
        assert_eq!(desktop.normalize(Position { x: 0, y: 0 }), None);
    }
}
