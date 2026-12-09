//! `screenshot_window` on X11 (ADR-0025): one window's own pixels through the Composite
//! extension, even where other windows cover it.
//!
//! The window's frame (the window manager's top-level window around it) is redirected
//! (`RedirectWindow`, automatic), so the X server keeps its contents in an off-screen
//! pixmap; `NameWindowPixmap` names that pixmap and `GetImage` reads it in the window's own
//! visual. A compositing window manager already redirects every top-level window, and the
//! extra automatic redirection only adds a reference. Without one, the redirection is
//! JControl's for the length of the call and the pixmap is new: parts that were covered
//! hold nothing until the window repaints them, which it hasn't by the time of the read, so
//! they come back blank. The common Xorg desktops (GNOME, KDE) composite. The redirection and the pixmap are released before
//! the call returns; nothing is kept.

use jc_core::msg::Position;
use jc_core::platform::{PlatformError, Screenshot, WindowShot};
use x11rb::connection::Connection;
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, Window};

use super::{Layout, layout_for, to_rgb};
use crate::wayland::screen::image::{self, MAX_SIDE};
use crate::x11::input::os_error;

/// Why a window can't be captured without the extension.
const NO_COMPOSITE: &str = "window screenshots on an X server without the Composite extension";

/// One still image of `frame`, a top-level window, with its outer corner on the root.
///
/// # Errors
/// - [`PlatformError::Unsupported`] without Composite 0.2 or later, for a window with no
///   area or a side over 32,767 pixels, or one whose visual isn't true colour.
/// - [`PlatformError::NoSuchWindow`] when the window went away.
/// - [`PlatformError::Os`] when the X server refuses a request, or the PNG could not be
///   made.
pub(super) fn capture(
    conn: &impl Connection,
    root: Window,
    frame: Window,
) -> Result<WindowShot, PlatformError> {
    require(conn)?;
    let gone = |_| PlatformError::NoSuchWindow;
    let geometry = conn
        .get_geometry(frame)
        .map_err(os_error("GetGeometry"))?
        .reply()
        .map_err(gone)?;
    let attributes = conn
        .get_window_attributes(frame)
        .map_err(os_error("GetWindowAttributes"))?
        .reply()
        .map_err(gone)?;
    let at = conn
        .translate_coordinates(frame, root, 0, 0)
        .map_err(os_error("TranslateCoordinates"))?
        .reply()
        .map_err(gone)?;
    let border = u32::from(geometry.border_width);
    let (width, height) = outer_size(geometry.width, geometry.height, border)?;
    let layout = layout_for(conn, geometry.depth, attributes.visual)?;
    let origin = Position {
        x: i32::from(at.dst_x) - i32::from(geometry.border_width),
        y: i32::from(at.dst_y) - i32::from(geometry.border_width),
    };

    // A window already redirected manually by a compositor may refuse nothing here; an
    // error only means the server keeps it as it was, and the copy below says if that
    // leaves nothing to read.
    let _ = conn
        .composite_redirect_window(frame, Redirect::AUTOMATIC)
        .map_err(os_error("RedirectWindow"))?
        .check();
    let read = read_pixels(conn, frame, width, height, &layout);
    let _ = conn
        .composite_unredirect_window(frame, Redirect::AUTOMATIC)
        .map_err(os_error("UnredirectWindow"))?
        .check();
    let rgb = read?;
    Ok(WindowShot {
        shot: Screenshot {
            width,
            height,
            png: image::encode_png(&rgb)?,
        },
        origin,
    })
}

/// Reads the redirected `frame`'s pixmap as RGB.
fn read_pixels(
    conn: &impl Connection,
    frame: Window,
    width: u32,
    height: u32,
    layout: &Layout,
) -> Result<image::Rgb, PlatformError> {
    let pixmap = conn.generate_id().map_err(os_error("NameWindowPixmap"))?;
    conn.composite_name_window_pixmap(frame, pixmap)
        .map_err(os_error("NameWindowPixmap"))?
        .check()
        .map_err(os_error("NameWindowPixmap"))?;
    // Both fit in u16: `outer_size` checked them against MAX_SIDE.
    let (w, h) = (
        u16::try_from(width).unwrap_or(u16::MAX),
        u16::try_from(height).unwrap_or(u16::MAX),
    );
    let reply = conn
        .get_image(ImageFormat::Z_PIXMAP, pixmap, 0, 0, w, h, u32::MAX)
        .map_err(os_error("GetImage"))
        .and_then(|cookie| cookie.reply().map_err(os_error("GetImage")));
    let _ = conn.free_pixmap(pixmap);
    let reply = reply?;
    to_rgb(layout, width, height, &reply.data).ok_or(PlatformError::Os {
        op: "GetImage",
        message: String::from("the X server sent fewer pixels than asked for"),
    })
}

/// Checks that the server has Composite 0.2 or later, which `NameWindowPixmap` needs.
fn require(conn: &impl Connection) -> Result<(), PlatformError> {
    let present = conn
        .extension_information(x11rb::protocol::composite::X11_EXTENSION_NAME)
        .map_err(os_error("QueryExtension"))?
        .is_some();
    if !present {
        return Err(PlatformError::Unsupported(NO_COMPOSITE));
    }
    let version = conn
        .composite_query_version(0, 4)
        .map_err(os_error("CompositeQueryVersion"))?
        .reply()
        .map_err(os_error("CompositeQueryVersion"))?;
    if version.major_version == 0 && version.minor_version < 2 {
        return Err(PlatformError::Unsupported(NO_COMPOSITE));
    }
    Ok(())
}

/// A window's size with its border on both sides, if a screenshot can have it.
fn outer_size(width: u16, height: u16, border: u32) -> Result<(u32, u32), PlatformError> {
    let width = u32::from(width) + 2 * border;
    let height = u32::from(height) + 2 * border;
    if width == 0 || height == 0 {
        return Err(PlatformError::Unsupported("a window with no area"));
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(PlatformError::Unsupported(
            "a window wider or taller than 32,767 pixels",
        ));
    }
    Ok((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_border_is_taken_in_and_sizes_are_checked() {
        assert_eq!(outer_size(300, 200, 0).ok(), Some((300, 200)));
        assert_eq!(outer_size(300, 200, 2).ok(), Some((304, 204)));
        assert!(matches!(
            outer_size(0, 200, 0),
            Err(PlatformError::Unsupported(_))
        ));
    }
}
