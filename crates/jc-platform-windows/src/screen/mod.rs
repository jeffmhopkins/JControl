//! Screenshots on Windows: one monitor as one PNG, taken when asked, never a stream
//! (ADR-0017).
//!
//! GDI copies the monitor's rectangle of the desktop, in physical pixels, into a DIB section
//! (`gdi.rs`), and the pixels are encoded as an opaque RGB PNG. Nothing is kept between
//! calls. `windows.rs` lists the top-level windows for `list_windows` (ADR-0022).
//!
//! One window (ADR-0025) is captured with Windows.Graphics.Capture (`wgc.rs`), falling back
//! to `PrintWindow` with `PW_RENDERFULLCONTENT` (`gdi.rs`), and cut to the window as drawn,
//! without its invisible resize border; `focus.rs` brings a window to the front.

mod focus;
mod gdi;
mod wgc;
mod windows;

use jc_core::msg::{Monitor, Position};
use jc_core::platform::{DesktopWindow, PlatformError, ScreenCapture, Screenshot, WindowShot};
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;

use crate::capture::thread::{PhysicalPixels, os_error};

/// The longest side a screenshot may have, in pixels: GDI's own limit for a bitmap side, far
/// past any monitor sold.
const MAX_SIDE: u32 = 32_767;

/// [`ScreenCapture`] on Windows, with GDI. It holds nothing: each capture opens and releases
/// its own device contexts and bitmap.
#[derive(Debug, Default)]
pub struct WindowsScreen;

impl WindowsScreen {
    /// A screen capturer for this PC.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl ScreenCapture for WindowsScreen {
    /// The image is the monitor as the user sees it, turned as it is turned, every window on
    /// it included.
    ///
    /// # Errors
    /// - [`PlatformError::Unsupported`] when the monitor has no area, or a side over
    ///   32,767 pixels.
    /// - [`PlatformError::Os`] when no monitor covers that area any more, or Windows refuses
    ///   the copy, such as while the lock screen or an elevation prompt is showing, or the
    ///   PNG could not be made.
    fn capture(&mut self, monitor: &Monitor) -> Result<Screenshot, PlatformError> {
        let png = capture_monitor(monitor)?;
        Ok(Screenshot {
            width: monitor.width,
            height: monitor.height,
            png,
        })
    }

    /// # Errors
    /// [`PlatformError::Os`] when `EnumWindows` fails.
    fn windows(&mut self) -> Result<Vec<DesktopWindow>, PlatformError> {
        windows::list()
    }

    /// The window as drawn, its own pixels: Windows.Graphics.Capture, else `PrintWindow`.
    ///
    /// # Errors
    /// - [`PlatformError::NoSuchWindow`] or [`PlatformError::Minimized`] as
    ///   [`ScreenCapture::capture_window`] says.
    /// - [`PlatformError::Unsupported`] for a window with no area or a side over 32,767
    ///   pixels.
    /// - [`PlatformError::Os`] when both ways fail, or the PNG could not be made.
    fn capture_window(&mut self, id: u64) -> Result<WindowShot, PlatformError> {
        let hwnd = windows::handle(id)?;
        let _pixels = PhysicalPixels::new();
        if windows::find(hwnd)? == windows::Found::Minimized {
            return Err(PlatformError::Minimized);
        }
        let outer = window_rect(hwnd)?;
        let drawn = windows::bounds(hwnd).unwrap_or(outer);
        let image = match wgc::capture(hwnd as usize) {
            Ok(frame) => Image {
                width: frame.width,
                height: frame.height,
                pixels: frame.bgra,
                at: placed(frame.width, frame.height, outer, drawn),
            },
            Err(_) => {
                let (width, height, len) = checked_size(
                    side(outer.right, outer.left)?,
                    side(outer.bottom, outer.top)?,
                )?;
                let pixels =
                    gdi::print_window(hwnd, width.cast_signed(), height.cast_signed(), len)?;
                Image {
                    width,
                    height,
                    pixels,
                    at: Position {
                        x: outer.left,
                        y: outer.top,
                    },
                }
            }
        };
        let image = cut_to(image, drawn);
        let png = encode_png(image.width, image.height, &bgrx_to_rgb(&image.pixels)).ok_or_else(
            || PlatformError::Os {
                op: "PNG encoding",
                message: String::from("the window's screenshot could not be encoded"),
            },
        )?;
        Ok(WindowShot {
            shot: Screenshot {
                width: image.width,
                height: image.height,
                png,
            },
            origin: image.at,
        })
    }

    /// # Errors
    /// As [`ScreenCapture::focus_window`] says.
    fn focus_window(&mut self, id: u64) -> Result<(), PlatformError> {
        focus::focus(windows::handle(id)?)
    }
}

/// A window's pixels, 4 bytes each (blue, green, red, unused), top row first, with its
/// top-left corner on the desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Image {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    at: Position,
}

/// The window rectangle, invisible resize border included.
fn window_rect(hwnd: windows_sys::Win32::Foundation::HWND) -> Result<RECT, PlatformError> {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: GetWindowRect writes one RECT into `rect`; a stale handle makes it fail.
    if unsafe { GetWindowRect(hwnd, &raw mut rect) } == 0 {
        return Err(os_error("GetWindowRect"));
    }
    Ok(rect)
}

/// The length from `low` to `high`, if positive.
fn side(high: i32, low: i32) -> Result<u32, PlatformError> {
    u32::try_from(i64::from(high) - i64::from(low))
        .ok()
        .filter(|side| *side > 0)
        .ok_or(PlatformError::Unsupported("a window with no area"))
}

/// Where a captured frame of `width` by `height` lies: Windows.Graphics.Capture gives the
/// window as drawn on current Windows, its whole rectangle on some earlier builds; any other
/// size (the window resized meanwhile) is taken from the corner as drawn.
fn placed(width: u32, height: u32, outer: RECT, drawn: RECT) -> Position {
    let size = |r: RECT| (side(r.right, r.left).ok(), side(r.bottom, r.top).ok());
    if size(outer) == (Some(width), Some(height)) && size(drawn) != size(outer) {
        Position {
            x: outer.left,
            y: outer.top,
        }
    } else {
        Position {
            x: drawn.left,
            y: drawn.top,
        }
    }
}

/// `image` cut to the part of it inside `drawn`, the window as drawn; the whole image when
/// they don't overlap, as for a window that moved meanwhile.
fn cut_to(image: Image, drawn: RECT) -> Image {
    let (left, top) = (
        i64::from(drawn.left).max(i64::from(image.at.x)),
        i64::from(drawn.top).max(i64::from(image.at.y)),
    );
    let right = i64::from(drawn.right).min(i64::from(image.at.x) + i64::from(image.width));
    let bottom = i64::from(drawn.bottom).min(i64::from(image.at.y) + i64::from(image.height));
    if right <= left || bottom <= top {
        return image;
    }
    let (Ok(dx), Ok(dy), Ok(width), Ok(height), Ok(x), Ok(y)) = (
        usize::try_from(left - i64::from(image.at.x)),
        usize::try_from(top - i64::from(image.at.y)),
        u32::try_from(right - left),
        u32::try_from(bottom - top),
        i32::try_from(left),
        i32::try_from(top),
    ) else {
        return image;
    };
    if (width, height) == (image.width, image.height) {
        return image;
    }
    let stride = image.width as usize * 4;
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for row in dy..dy + height as usize {
        let start = row * stride + dx * 4;
        match image.pixels.get(start..start + width as usize * 4) {
            Some(line) => pixels.extend_from_slice(line),
            None => return image,
        }
    }
    Image {
        width,
        height,
        pixels,
        at: Position { x, y },
    }
}

/// One monitor of this PC as PNG bytes, from its rectangle on the desktop, in physical
/// pixels, as [`WindowsDisplays`](crate::WindowsDisplays) lists it.
fn capture_monitor(monitor: &Monitor) -> Result<Vec<u8>, PlatformError> {
    let (width, height, len) = checked_size(monitor.width, monitor.height)?;
    let bgrx = gdi::grab(
        monitor.origin.x,
        monitor.origin.y,
        width.cast_signed(),
        height.cast_signed(),
        len,
    )?;
    encode_png(width, height, &bgrx_to_rgb(&bgrx)).ok_or_else(|| PlatformError::Os {
        op: "PNG encoding",
        message: String::from("the screenshot could not be encoded"),
    })
}

/// The width and height, if a screenshot can have them, with the byte length of its 32-bit
/// pixels.
fn checked_size(width: u32, height: u32) -> Result<(u32, u32, usize), PlatformError> {
    if width == 0 || height == 0 {
        return Err(PlatformError::Unsupported("a monitor with no area"));
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(PlatformError::Unsupported(
            "a monitor wider or taller than 32,767 pixels",
        ));
    }
    let len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(PlatformError::Unsupported("a monitor too large to hold"))?;
    Ok((width, height, len))
}

/// GDI's 32-bit pixels (blue, green, red, unused) as 24-bit RGB. The fourth byte is dropped:
/// GDI leaves it undefined, and the desktop is opaque.
fn bgrx_to_rgb(bgrx: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(bgrx.len() / 4 * 3);
    for pixel in bgrx.chunks_exact(4) {
        if let [b, g, r, _] = *pixel {
            rgb.extend_from_slice(&[r, g, b]);
        }
    }
    rgb
}

/// `rgb` (`width` by `height`, 8 bits per channel, top row first) as PNG bytes, or `None`
/// when its length doesn't match.
fn encode_png(width: u32, height: u32, rgb: &[u8]) -> Option<Vec<u8>> {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(rgb).ok()?;
    writer.finish().ok()?;
    Some(png)
}

#[cfg(test)]
mod tests {
    use jc_core::msg::{Orientation, Position};

    use super::*;

    fn decode(png: &[u8]) -> (png::OutputInfo, Vec<u8>) {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .expect("a PNG header");
        let mut buffer = vec![0; reader.output_buffer_size().expect("a buffer size")];
        let info = reader.next_frame(&mut buffer).expect("a frame");
        buffer.truncate(info.buffer_size());
        (info, buffer)
    }

    fn monitor(width: u32, height: u32) -> Monitor {
        Monitor {
            name: String::from("Display 1"),
            origin: Position { x: 0, y: 0 },
            width,
            height,
            orientation: Orientation::Landscape,
            primary: true,
            scale_percent: 100,
        }
    }

    #[test]
    fn gdi_pixels_become_rgb_and_drop_the_fourth_byte() {
        let bgrx = [1, 2, 3, 0, 10, 20, 30, 0xff];
        assert_eq!(bgrx_to_rgb(&bgrx), vec![3, 2, 1, 30, 20, 10]);
    }

    #[test]
    fn the_png_is_opaque_rgb_of_the_right_size_and_pixels() {
        let rgb = [255, 0, 0, 0, 255, 0, 0, 0, 255, 9, 9, 9, 1, 2, 3, 4, 5, 6];
        let png = encode_png(3, 2, &rgb).expect("a PNG");
        let (info, pixels) = decode(&png);
        assert_eq!((info.width, info.height), (3, 2));
        assert_eq!(info.color_type, png::ColorType::Rgb);
        assert_eq!(pixels, rgb);
    }

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn a_frame_is_placed_by_its_size() {
        // A window with a 7-pixel invisible border on its sides and bottom.
        let outer = rect(93, 50, 907, 657);
        let drawn = rect(100, 50, 900, 650);
        assert_eq!(placed(800, 600, outer, drawn), Position { x: 100, y: 50 });
        assert_eq!(placed(814, 607, outer, drawn), Position { x: 93, y: 50 });
        assert_eq!(placed(640, 480, outer, drawn), Position { x: 100, y: 50 });
    }

    #[test]
    fn a_window_image_is_cut_to_the_window_as_drawn() {
        // 4x3 pixels at (10, 20), each pixel's first byte its index.
        let pixels: Vec<u8> = (0..12u8).flat_map(|i| [i, 0, 0, 0]).collect();
        let image = Image {
            width: 4,
            height: 3,
            pixels,
            at: Position { x: 10, y: 20 },
        };
        let cut = cut_to(image.clone(), rect(11, 20, 13, 22));
        assert_eq!(
            (cut.width, cut.height, cut.at),
            (2, 2, Position { x: 11, y: 20 })
        );
        let firsts: Vec<u8> = cut.pixels.chunks(4).map(|p| p[0]).collect();
        assert_eq!(firsts, [1, 2, 5, 6]);
        // Off the image, or the same rectangle: unchanged.
        assert_eq!(cut_to(image.clone(), rect(0, 0, 5, 5)), image);
        assert_eq!(cut_to(image.clone(), rect(10, 20, 14, 23)), image);
    }

    #[test]
    fn pixels_of_the_wrong_length_make_no_png() {
        assert!(encode_png(2, 2, &[0; 5]).is_none());
    }

    #[test]
    fn sizes_are_checked_before_any_capture() {
        assert_eq!(
            checked_size(1920, 1080).ok(),
            Some((1920, 1080, 1920 * 1080 * 4))
        );
        assert_eq!(
            checked_size(MAX_SIDE, 1).ok(),
            Some((MAX_SIDE, 1, MAX_SIDE as usize * 4))
        );
        for (width, height) in [(0, 1080), (1920, 0), (MAX_SIDE + 1, 1), (1, MAX_SIDE + 1)] {
            assert!(
                matches!(
                    WindowsScreen::new().capture(&monitor(width, height)),
                    Err(PlatformError::Unsupported(_))
                ),
                "{width}x{height}"
            );
        }
    }

    /// Takes a real screenshot of the primary monitor. The CI runner's session has a desktop;
    /// a runner without one fails here rather than skipping (R-TEST-004).
    #[test]
    fn the_primary_monitor_captures_as_a_png_of_its_size() {
        use jc_core::platform::Displays;

        let monitors = crate::WindowsDisplays::new()
            .monitors()
            .expect("the monitor list");
        let primary = monitors
            .0
            .iter()
            .find(|m| m.primary)
            .expect("a primary monitor");
        let shot = WindowsScreen::new().capture(primary).expect("a screenshot");
        assert_eq!((shot.width, shot.height), (primary.width, primary.height));
        let (info, _) = decode(&shot.png);
        assert_eq!((info.width, info.height), (primary.width, primary.height));
    }
}
