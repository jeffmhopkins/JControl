//! Screenshots on Windows: one monitor as one PNG, taken when asked, never a stream
//! (ADR-0017).
//!
//! GDI copies the monitor's rectangle of the desktop, in physical pixels, into a DIB section
//! (`gdi.rs`), and the pixels are encoded as an opaque RGB PNG. Nothing is kept between
//! calls. `windows.rs` lists the top-level windows for `list_windows` (ADR-0022).

mod gdi;
mod windows;

use jc_core::msg::Monitor;
use jc_core::platform::{DesktopWindow, PlatformError, ScreenCapture, Screenshot};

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
