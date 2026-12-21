//! The dot on the tray icon while an agent acts on this PC (ADR-0017), as in the approved
//! mockup's "Agent in control" screen: a dot in the accent at the icon's top right, with a
//! clear ring round it so it reads on any taskbar.
//!
//! The agent wiring ([`crate::wire::agents`]) [`publish`]es whether an agent is in control,
//! and the Windows and Mac tray reads it back with [`current`] when it redraws the icon, and adds the
//! dot with [`with_dot`]. Like the transfer ring, it is one flag per process, since there is
//! one tray icon. The Linux tray draws it the same way, on the white mark GNOME's dark top bar
//! shows, in the dark theme's accent (M9-7).

use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
use super::icon::Rgba;

/// Whether an agent is in control of this PC now.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// The dot's radius, as a share of the icon's size: the mockup's 9-point dot on a 22-point
/// icon, a touch larger so it reads at 16 pixels.
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
const DOT: f32 = 0.22;

/// The clear ring round the dot, as a share of the icon's size: the mockup's 2 points.
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
const RING: f32 = 2.0 / 22.0;

/// Sets whether an agent is in control. Returns whether that changed, so the caller redraws
/// the tray icon only then.
pub(crate) fn publish(active: bool) -> bool {
    ACTIVE.swap(active, Ordering::Relaxed) != active
}

/// Whether an agent is in control now.
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub(crate) fn current() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// `icon` with the dot in `accent` at its top right, the icon cleared in a ring round it.
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub(crate) fn with_dot(mut icon: Rgba, accent: [u8; 3]) -> Rgba {
    let s = icon.size as f32;
    let r = (DOT * s / 2.0).max(2.0);
    let ring = (RING * s).max(1.0);
    let (cx, cy) = (s - r, r);
    for y in 0..icon.size {
        for x in 0..icon.size {
            let (px, py) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let d = (px * px + py * py).sqrt();
            let i = ((y * icon.size + x) * 4) as usize;
            let Some(px) = icon.pixels.get_mut(i..i + 4) else {
                continue;
            };
            // Coverage of the dot, and of the dot with its clear ring.
            let dot = (r + 0.5 - d).clamp(0.0, 1.0);
            let clear = (r + ring + 0.5 - d).clamp(0.0, 1.0);
            let under = f32::from(px[3]) / 255.0 * (1.0 - clear);
            let alpha = dot + under * (1.0 - dot);
            if alpha <= 0.0 {
                px.copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            for c in 0..3 {
                let v =
                    (f32::from(accent[c]) * dot + f32::from(px[c]) * under * (1.0 - dot)) / alpha;
                px[c] = v.round().clamp(0.0, 255.0) as u8;
            }
            px[3] = (alpha * 255.0).round() as u8;
        }
    }
    icon
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray::icon::mark;

    fn at(img: &Rgba, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * img.size + x) * 4) as usize;
        [
            img.pixels[i],
            img.pixels[i + 1],
            img.pixels[i + 2],
            img.pixels[i + 3],
        ]
    }

    #[test]
    fn publish_reports_a_change_only() {
        // The one test that moves the process-wide flag.
        assert!(!current());
        assert!(publish(true));
        assert!(current());
        assert!(!publish(true));
        assert!(publish(false));
        assert!(!current());
    }

    #[test]
    fn the_dot_is_the_accent_at_the_top_right() {
        let size = 32;
        let img = with_dot(mark(size, [0, 0, 0]), [10, 92, 255]);
        let r = (DOT * size as f32 / 2.0) as u32;
        assert_eq!(at(&img, size - r - 1, r), [10, 92, 255, 255]);
        // The rest of the icon is the mark as it was.
        let plain = mark(size, [0, 0, 0]);
        assert_eq!(at(&img, 2, 20), at(&plain, 2, 20));
        assert_eq!(at(&img, 12, 22), at(&plain, 12, 22));
    }

    #[test]
    fn a_clear_ring_keeps_the_dot_apart_from_the_mark() {
        // A solid icon shows the ring plainly.
        let size = 44;
        let solid = Rgba {
            size,
            pixels: [255, 255, 255, 255].repeat((size * size) as usize),
        };
        let img = with_dot(solid, [10, 92, 255]);
        let s = size as f32;
        let r = DOT * s / 2.0;
        let ring = RING * s;
        // Just outside the dot, along its left: clear.
        let x = (s - r - r - ring / 2.0) as u32;
        assert_eq!(at(&img, x, r as u32)[3], 0);
        // Far away: untouched.
        assert_eq!(at(&img, 2, size - 2), [255, 255, 255, 255]);
    }
}
