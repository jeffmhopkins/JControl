//! [`X11Screen`]: [`ScreenCapture`] on X11, one monitor as one PNG, taken when asked, never a
//! stream (ADR-0018), and the window manager's windows for `list_windows` ([`windows`],
//! ADR-0022).
//!
//! `GetImage` copies the monitor's rectangle of the root window, in the root's own pixels,
//! which on X11 are the physical pixels RandR places monitors in. The reply's pixels are
//! read by the root visual's colour masks, in the server's byte order and scanline padding,
//! and encoded as an opaque RGB PNG. X11 asks nobody: any client of the session can read the
//! screen. Nothing is kept between calls.
//!
//! One window is captured through Composite ([`composite`], ADR-0025), and brought to the
//! front through the window manager ([`windows::focus`]).

mod composite;
#[cfg(test)]
mod tests;
mod windows;

use jc_core::msg::Monitor;
use jc_core::platform::{DesktopWindow, PlatformError, ScreenCapture, Screenshot, WindowShot};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, ImageOrder, Visualid, Window};
use x11rb::rust_connection::RustConnection;

use super::input::{open, os_error};
use crate::wayland::screen::image::{self, Rgb};

/// How the root window's pixels are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    /// Bits a pixel takes in an image: 32 for the usual depth 24.
    bits_per_pixel: u8,
    /// Bits each row is padded to.
    scanline_pad: u8,
    /// Whether the server sends a pixel's bytes most significant first.
    msb_first: bool,
    /// The root visual's channel masks.
    red: u32,
    green: u32,
    blue: u32,
}

/// Takes screenshots on an X server.
#[derive(Debug)]
pub struct X11Screen {
    conn: RustConnection,
    root: Window,
    layout: Layout,
}

impl X11Screen {
    /// Connects to the X server `display`, or to `$DISPLAY` when `None`, and reads how its
    /// root window's pixels are laid out.
    ///
    /// # Errors
    /// - [`PlatformError::Unsupported`] when the root's pixels aren't 24 or 32 bits of true
    ///   colour, such as an 8-bit palette.
    /// - [`PlatformError::Os`] when the X server can't be reached.
    pub fn connect(display: Option<&str>) -> Result<Self, PlatformError> {
        let (conn, root) = open(display)?;
        let layout = layout_of(&conn, root)?;
        Ok(Self { conn, root, layout })
    }
}

impl ScreenCapture for X11Screen {
    /// # Errors
    /// - [`PlatformError::Unsupported`] for a monitor with no area or a side over 32,767
    ///   pixels.
    /// - [`PlatformError::Os`] when the X server refuses the copy, such as for an area off
    ///   the root window, or the PNG could not be made.
    fn capture(&mut self, monitor: &Monitor) -> Result<Screenshot, PlatformError> {
        let (width, height) = image::checked_size(monitor)?;
        let too_far = || PlatformError::Os {
            op: "GetImage",
            message: String::from("no monitor covers that area any more"),
        };
        let x = i16::try_from(monitor.origin.x).map_err(|_| too_far())?;
        let y = i16::try_from(monitor.origin.y).map_err(|_| too_far())?;
        let (w, h) = (
            u16::try_from(width).map_err(|_| too_far())?,
            u16::try_from(height).map_err(|_| too_far())?,
        );
        let reply = self
            .conn
            .get_image(ImageFormat::Z_PIXMAP, self.root, x, y, w, h, u32::MAX)
            .map_err(os_error("GetImage"))?
            .reply()
            .map_err(os_error("GetImage"))?;
        let rgb = to_rgb(&self.layout, width, height, &reply.data).ok_or(PlatformError::Os {
            op: "GetImage",
            message: String::from("the X server sent fewer pixels than asked for"),
        })?;
        Ok(Screenshot {
            width,
            height,
            png: image::encode_png(&rgb)?,
        })
    }

    /// # Errors
    /// - [`PlatformError::Unsupported`] when no window manager publishes a client list.
    /// - [`PlatformError::Os`] when the X server refuses a request.
    fn windows(&mut self) -> Result<Vec<DesktopWindow>, PlatformError> {
        windows::list(&self.conn, self.root, std::process::id())
    }

    /// The window's frame, as the window manager draws it, through Composite.
    ///
    /// # Errors
    /// - [`PlatformError::NoSuchWindow`] or [`PlatformError::Minimized`] as
    ///   [`ScreenCapture::capture_window`] says.
    /// - [`PlatformError::Unsupported`] without a window manager's list or the Composite
    ///   extension.
    /// - [`PlatformError::Os`] when the X server refuses a request.
    fn capture_window(&mut self, id: u64) -> Result<WindowShot, PlatformError> {
        let window = Window::try_from(id).map_err(|_| PlatformError::NoSuchWindow)?;
        if windows::find(&self.conn, self.root, window, std::process::id())?
            == windows::Found::Minimized
        {
            return Err(PlatformError::Minimized);
        }
        let frame = windows::frame_of(&self.conn, self.root, window)?;
        composite::capture(&self.conn, self.root, frame)
    }

    /// # Errors
    /// As [`ScreenCapture::focus_window`] says; the window manager acts on the request
    /// after this returns.
    fn focus_window(&mut self, id: u64) -> Result<(), PlatformError> {
        let window = Window::try_from(id).map_err(|_| PlatformError::NoSuchWindow)?;
        windows::focus(&self.conn, self.root, window, std::process::id())
    }
}

/// The root window's pixel layout, from the connection's setup.
fn layout_of(conn: &RustConnection, root: Window) -> Result<Layout, PlatformError> {
    let screen = conn
        .setup()
        .roots
        .iter()
        .find(|screen| screen.root == root)
        .ok_or(PlatformError::Os {
            op: "XOpenDisplay",
            message: String::from("the root window's screen is missing"),
        })?;
    layout_for(conn, screen.root_depth, screen.root_visual)
}

/// The pixel layout of an image of `depth` bits in `visual`, from the connection's setup:
/// the root's, or a window's own, such as a 32-bit window with an alpha channel.
fn layout_for(
    conn: &impl Connection,
    depth: u8,
    visual: Visualid,
) -> Result<Layout, PlatformError> {
    let setup = conn.setup();
    let unsupported = PlatformError::Unsupported("screenshots of a screen without true colour");
    let visual = setup
        .roots
        .iter()
        .flat_map(|screen| screen.allowed_depths.iter())
        .flat_map(|depth| depth.visuals.iter())
        .find(|candidate| candidate.visual_id == visual)
        .ok_or(unsupported.clone())?;
    let format = setup
        .pixmap_formats
        .iter()
        .find(|format| format.depth == depth)
        .ok_or(unsupported.clone())?;
    if !matches!(format.bits_per_pixel, 24 | 32)
        || visual.red_mask == 0
        || visual.green_mask == 0
        || visual.blue_mask == 0
    {
        return Err(unsupported);
    }
    Ok(Layout {
        bits_per_pixel: format.bits_per_pixel,
        scanline_pad: format.scanline_pad,
        msb_first: setup.image_byte_order == ImageOrder::MSB_FIRST,
        red: visual.red_mask,
        green: visual.green_mask,
        blue: visual.blue_mask,
    })
}

/// A `ZPixmap` image's `data`, `width` by `height` pixels laid out as `layout` says, as
/// opaque RGB. `None` when `data` is too short.
fn to_rgb(layout: &Layout, width: u32, height: u32, data: &[u8]) -> Option<Rgb> {
    let bytes = usize::from(layout.bits_per_pixel / 8);
    let pad = usize::from(layout.scanline_pad.max(8));
    let row_bits = (width as usize).checked_mul(usize::from(layout.bits_per_pixel))?;
    let stride = row_bits.div_ceil(pad) * pad / 8;
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 3);
    for row in 0..height as usize {
        let start = row.checked_mul(stride)?;
        let line = data.get(start..start.checked_add(width as usize * bytes)?)?;
        for pixel in line.chunks_exact(bytes) {
            let value = pixel.iter().enumerate().fold(0_u32, |value, (i, &byte)| {
                let shift = if layout.msb_first {
                    8 * (bytes - 1 - i)
                } else {
                    8 * i
                };
                value | (u32::from(byte) << shift)
            });
            pixels.extend_from_slice(&[
                channel(value, layout.red),
                channel(value, layout.green),
                channel(value, layout.blue),
            ]);
        }
    }
    Some(Rgb {
        width,
        height,
        pixels,
    })
}

/// The channel `mask` picks out of `value`, scaled to 8 bits.
fn channel(value: u32, mask: u32) -> u8 {
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones();
    let raw = (value & mask) >> shift;
    let scaled = match bits {
        0 => 0,
        8 => raw,
        b if b > 8 => raw >> (b - 8),
        // Fewer than 8 bits, such as 5 or 6 in 16-bit colour: stretch to the full range.
        b => raw * 255 / ((1 << b) - 1),
    };
    u8::try_from(scaled).unwrap_or(u8::MAX)
}
