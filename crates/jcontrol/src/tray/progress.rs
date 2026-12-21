//! The progress ring on the tray icon while a file transfer runs (docs/design/gui-decisions.md,
//! decision 5: transfers are seamless, with no prompt and no pop-up).
//!
//! The Transfers page [`publish`]es how far the running transfers have got, as one fraction
//! over all their bytes, and each tray backend reads it back with [`current`] when the shell
//! hands it the menu, every frame, redrawing the icon only when the ring moved a step. The
//! ring has [`STEPS`] steps, so a 10 GB transfer redraws the icon about a hundred times, not
//! once per chunk. With no transfer running the icon is the plain mark.

use std::sync::atomic::{AtomicU32, Ordering};

use super::icon::{Rgba, mark};
use crate::ui::theme::palette::{DARK, LIGHT};

/// How many steps the ring moves in, from empty to full.
pub(crate) const STEPS: u16 = 100;

/// No transfer is running: the icon is the plain mark.
const IDLE: u32 = u32::MAX;

/// The ring's step, or [`IDLE`]. One per process, since there is one tray icon.
static RING: AtomicU32 = AtomicU32::new(IDLE);

/// How far the running transfers have got, together: bytes done over bytes in all, from
/// `(done, total)` per running transfer. `None` when none is running. A transfer whose
/// length isn't known yet counts as just started.
pub(crate) fn overall(running: impl IntoIterator<Item = (u64, u64)>) -> Option<f32> {
    let mut any = false;
    let (mut done, mut total) = (0u128, 0u128);
    for (d, t) in running {
        any = true;
        done += u128::from(d.min(t));
        total += u128::from(t);
    }
    if !any {
        return None;
    }
    if total == 0 {
        return Some(0.0);
    }
    Some((done as f64 / total as f64) as f32)
}

/// The ring's step for `fraction`, from 0 to [`STEPS`].
pub(crate) fn step(fraction: f32) -> u16 {
    let f = if fraction.is_finite() {
        fraction.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (f * f32::from(STEPS)).floor() as u16
}

/// Sets the ring from how far the running transfers have got, or takes it off with `None`.
/// Returns whether the step changed, so the caller wakes the window to redraw the tray only
/// then.
pub(crate) fn publish(fraction: Option<f32>) -> bool {
    let next = fraction.map_or(IDLE, |f| u32::from(step(f)));
    RING.swap(next, Ordering::Relaxed) != next
}

/// The arc's colour on a dark or light taskbar: the window's accent for that theme.
#[cfg_attr(
    not(any(windows, target_os = "linux", target_os = "macos", test)),
    expect(
        dead_code,
        reason = "only the Windows, Linux and macOS trays draw the ring"
    )
)]
pub(crate) fn accent(dark: bool) -> [u8; 3] {
    let c = if dark { DARK.accent } else { LIGHT.accent };
    [c.r(), c.g(), c.b()]
}

/// The ring's step now, or `None` while no transfer runs.
#[cfg_attr(
    not(any(windows, target_os = "linux", target_os = "macos", test)),
    expect(
        dead_code,
        reason = "only the Windows, Linux and macOS trays draw the ring"
    )
)]
pub(crate) fn current() -> Option<u16> {
    let v = RING.load(Ordering::Relaxed);
    u16::try_from(v).ok().filter(|&s| s <= STEPS)
}

/// The tray icon at `size` pixels: the mark in `ink`, and around it while a transfer runs, a
/// faint full ring in `ink` with the part done drawn over it in `accent`, clockwise from the
/// top, as in the mockup. With `step` `None` it is the plain mark, drawn at full size.
#[cfg_attr(
    not(any(windows, target_os = "linux", target_os = "macos", test)),
    expect(
        dead_code,
        reason = "only the Windows, Linux and macOS trays draw the ring"
    )
)]
pub(crate) fn icon(size: u32, ink: [u8; 3], accent: [u8; 3], step: Option<u16>) -> Rgba {
    let Some(step) = step else {
        return mark(size, ink);
    };
    let s = size as f32;
    // The mockup's 28-unit ring around a 22-unit icon: radius 12, track 2, arc 2.5. The mark
    // shrinks to sit inside the ring.
    let k = s / 28.0;
    let (cx, cy, r) = (s / 2.0, s / 2.0, 12.0 * k);
    let track_half = 1.0 * k;
    let arc_half = 1.25 * k;
    let sweep = f32::from(step.min(STEPS)) / f32::from(STEPS) * std::f32::consts::TAU;

    let inner = ((s * 16.0 / 28.0).round() as u32).max(1);
    let glyph = mark(inner, ink);
    let offset = (size - inner) / 2;

    let mut out = Rgba {
        size,
        pixels: vec![0; (size * size * 4) as usize],
    };
    for y in 0..size {
        for x in 0..size {
            let (px, py) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let i = ((y * size + x) * 4) as usize;
            // The mark, then the track, then the arc, each over what lies below.
            let (gx, gy) = (x.wrapping_sub(offset), y.wrapping_sub(offset));
            if gx < inner && gy < inner {
                let g = ((gy * inner + gx) * 4) as usize;
                if let Some(src) = glyph.pixels.get(g..g + 4) {
                    blend(
                        &mut out.pixels,
                        i,
                        [src[0], src[1], src[2]],
                        f32::from(src[3]) / 255.0,
                    );
                }
            }
            let ring_d = ((px * px + py * py).sqrt() - r).abs();
            let track = coverage(ring_d - track_half) * 0.25;
            blend(&mut out.pixels, i, ink, track);
            let arc = coverage(arc_distance(px, py, r, sweep) - arc_half);
            blend(&mut out.pixels, i, accent, arc);
        }
    }
    out
}

/// Distance from a point, relative to the centre, to the arc of radius `r` that starts at the
/// top and runs clockwise (on screen, y down) through `sweep` radians, with round ends.
fn arc_distance(px: f32, py: f32, r: f32, sweep: f32) -> f32 {
    if sweep <= 0.0 {
        return f32::INFINITY;
    }
    // The angle clockwise from the top, from 0 to τ.
    let a = px.atan2(-py).rem_euclid(std::f32::consts::TAU);
    if a <= sweep {
        return ((px * px + py * py).sqrt() - r).abs();
    }
    let end = |t: f32| (r * t.sin(), -r * t.cos());
    let (sx, sy) = end(0.0);
    let (ex, ey) = end(sweep);
    let to_start = ((px - sx).powi(2) + (py - sy).powi(2)).sqrt();
    let to_end = ((px - ex).powi(2) + (py - ey).powi(2)).sqrt();
    to_start.min(to_end)
}

/// The share of a pixel a shape covers, from its signed distance in pixels.
fn coverage(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

/// Draws `rgb` at `alpha` over the pixel at byte `i`, "over" compositing on straight alpha.
fn blend(pixels: &mut [u8], i: usize, rgb: [u8; 3], alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    let Some(px) = pixels.get_mut(i..i + 4) else {
        return;
    };
    let below = f32::from(px[3]) / 255.0;
    let out_a = alpha + below * (1.0 - alpha);
    if out_a <= 0.0 {
        return;
    }
    for c in 0..3 {
        let top = f32::from(rgb[c]) * alpha;
        let under = f32::from(px[c]) * below * (1.0 - alpha);
        px[c] = ((top + under) / out_a).round().clamp(0.0, 255.0) as u8;
    }
    px[3] = (out_a * 255.0).round() as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    const INK: [u8; 3] = [0x0e, 0x11, 0x16];
    const ACCENT: [u8; 3] = [0x0a, 0x5c, 0xff];

    fn px(img: &Rgba, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * img.size + x) * 4) as usize;
        [
            img.pixels[i],
            img.pixels[i + 1],
            img.pixels[i + 2],
            img.pixels[i + 3],
        ]
    }

    /// The pixel on the ring at `deg` degrees clockwise from the top.
    fn on_ring(img: &Rgba, deg: f32) -> [u8; 4] {
        let s = img.size as f32;
        let r = 12.0 * s / 28.0;
        let t = deg.to_radians();
        let x = s / 2.0 + r * t.sin();
        let y = s / 2.0 - r * t.cos();
        px(img, x as u32, y as u32)
    }

    #[test]
    fn overall_weighs_transfers_by_their_bytes() {
        assert_eq!(overall([]), None);
        assert_eq!(overall([(5, 10)]), Some(0.5));
        // 1 of 1 done and 0 of 9: a tenth, not a half.
        assert_eq!(overall([(1, 1), (0, 9)]), Some(0.1));
        // A length not known yet: just started.
        assert_eq!(overall([(0, 0)]), Some(0.0));
        // Done past the length never reads past full.
        assert_eq!(overall([(20, 10)]), Some(1.0));
        // Ten 10 GB files don't overflow.
        let big = 10_000_000_000u64;
        assert_eq!(overall((0..10).map(|_| (big / 2, big))), Some(0.5));
    }

    #[test]
    fn steps_are_clamped() {
        assert_eq!(step(0.0), 0);
        assert_eq!(step(0.614), 61);
        assert_eq!(step(1.0), STEPS);
        assert_eq!(step(2.0), STEPS);
        assert_eq!(step(-1.0), 0);
        assert_eq!(step(f32::NAN), 0);
    }

    // The only test that touches the process-wide ring, so no other test races it.
    #[test]
    fn publishing_reports_only_a_change_of_step() {
        assert!(publish(Some(0.5)));
        assert_eq!(current(), Some(50));
        assert!(!publish(Some(0.501)), "same step");
        assert!(publish(Some(0.52)));
        assert!(publish(None));
        assert_eq!(current(), None);
        assert!(!publish(None));
    }

    #[test]
    fn the_arc_takes_the_accent_of_the_taskbar_shade() {
        assert_eq!(accent(false), [0x0a, 0x5c, 0xff]);
        assert_eq!(accent(true), [0x4d, 0x8b, 0xff]);
    }

    #[test]
    fn idle_is_the_plain_mark() {
        assert_eq!(icon(32, INK, ACCENT, None), mark(32, INK));
    }

    #[test]
    fn the_arc_runs_clockwise_from_the_top() {
        let img = icon(56, INK, ACCENT, Some(25)); // a quarter: top to the right
        assert_eq!(img.pixels.len(), 56 * 56 * 4);
        let accent_at = |deg: f32| {
            let [r, g, b, a] = on_ring(&img, deg);
            a > 200 && b > 200 && r < 80 && g < 140
        };
        assert!(accent_at(10.0));
        assert!(accent_at(60.0));
        assert!(!accent_at(150.0));
        assert!(!accent_at(270.0));
        // The rest of the ring is the faint track in the ink.
        let [r, _, _, a] = on_ring(&img, 200.0);
        assert!(a > 30 && a < 120, "track alpha {a}");
        assert_eq!(r, INK[0]);
    }

    #[test]
    fn an_empty_ring_shows_only_the_track_and_a_full_one_all_accent() {
        let empty = icon(56, INK, ACCENT, Some(0));
        assert!(on_ring(&empty, 90.0)[3] < 120);
        let full = icon(56, INK, ACCENT, Some(STEPS));
        for deg in [0.0, 90.0, 180.0, 270.0, 359.0] {
            let [_, _, b, a] = on_ring(&full, deg);
            assert!(a > 200 && b > 200, "{deg}");
        }
    }

    #[test]
    fn the_mark_stays_inside_the_ring() {
        let img = icon(56, INK, ACCENT, Some(50));
        // The corners are clear, and the mark's arrow crosses the middle.
        assert_eq!(px(&img, 0, 0)[3], 0);
        assert_eq!(px(&img, 55, 55)[3], 0);
        let ink: usize = (20..36)
            .flat_map(|y| (16..40).map(move |x| (x, y)))
            .filter(|&(x, y)| px(&img, x, y)[3] > 128)
            .count();
        assert!(ink > 20, "mark pixels {ink}");
    }

    #[test]
    fn arc_distance_has_round_ends() {
        // A quarter arc of radius 10: the point at the top is on it, the bottom is far.
        let q = std::f32::consts::FRAC_PI_2;
        assert!(arc_distance(0.0, -10.0, 10.0, q).abs() < 1e-4);
        assert!(arc_distance(10.0, 0.0, 10.0, q).abs() < 1e-3);
        assert!((arc_distance(0.0, 10.0, 10.0, q) - 14.142).abs() < 0.01);
        assert_eq!(arc_distance(0.0, -10.0, 10.0, 0.0), f32::INFINITY);
    }
}
