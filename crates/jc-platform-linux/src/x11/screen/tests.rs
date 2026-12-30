//! The pixel layouts, and screenshots of a real X server: each X test starts its own `Xvfb`.

use jc_core::msg::{Monitor, Orientation, Position};
use x11rb::COPY_DEPTH_FROM_PARENT;
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, WindowClass,
};
use x11rb::wrapper::ConnectionExt as _;

use super::*;
use crate::x11::clipboard::tests::Xvfb;

const BGRX: Layout = Layout {
    bits_per_pixel: 32,
    scanline_pad: 32,
    msb_first: false,
    red: 0x00ff_0000,
    green: 0x0000_ff00,
    blue: 0x0000_00ff,
};

fn monitor(x: i32, y: i32, width: u32, height: u32) -> Monitor {
    Monitor {
        name: String::from("Xvfb"),
        origin: Position { x, y },
        width,
        height,
        orientation: Orientation::Landscape,
        primary: true,
        scale_percent: 100,
    }
}

fn decode(png: &[u8]) -> Rgb {
    crate::wayland::screen::image::decode_png(png).expect("a PNG")
}

fn at(image: &Rgb, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * image.width + x) * 3) as usize;
    [image.pixels[i], image.pixels[i + 1], image.pixels[i + 2]]
}

#[test]
fn bgrx_pixels_read_as_rgb() {
    let data = [3, 2, 1, 0, 30, 20, 10, 0xff];
    let rgb = to_rgb(&BGRX, 2, 1, &data).expect("pixels");
    assert_eq!(rgb.pixels, vec![1, 2, 3, 10, 20, 30]);
}

#[test]
fn msb_first_pixels_read_as_rgb() {
    let layout = Layout {
        msb_first: true,
        ..BGRX
    };
    let rgb = to_rgb(&layout, 1, 1, &[0, 1, 2, 3]).expect("pixels");
    assert_eq!(rgb.pixels, vec![1, 2, 3]);
}

#[test]
fn rows_skip_their_scanline_padding() {
    // 24 bits a pixel, rows padded to 32 bits: one pixel takes 3 bytes and its row 4.
    let layout = Layout {
        bits_per_pixel: 24,
        ..BGRX
    };
    let data = [3, 2, 1, 0xee, 6, 5, 4, 0xee];
    let rgb = to_rgb(&layout, 1, 2, &data).expect("pixels");
    assert_eq!(rgb.pixels, vec![1, 2, 3, 4, 5, 6]);
    assert!(to_rgb(&layout, 1, 3, &data).is_none());
}

#[test]
fn channels_scale_to_eight_bits() {
    assert_eq!(channel(0x00ab_0000, 0x00ff_0000), 0xab);
    // 5-bit red of 16-bit colour, full and half.
    assert_eq!(channel(0xf800, 0xf800), 255);
    assert_eq!(channel(0x8000, 0xf800), 131);
    // 10-bit channel of 30-bit colour.
    assert_eq!(channel(0x3ff << 20, 0x3ff << 20), 255);
}

#[test]
fn a_monitor_captures_at_its_place_on_the_root() {
    let x = Xvfb::start();
    let (conn, root) = open(Some(&x.display)).expect("connected");
    let screen = &conn.setup().roots[0];
    let (white, black) = (screen.white_pixel, screen.black_pixel);
    // A white root with one black 10x10 window at (150, 60).
    conn.change_window_attributes(
        root,
        &ChangeWindowAttributesAux::new().background_pixel(white),
    )
    .expect("background");
    conn.clear_area(false, root, 0, 0, 0, 0).expect("clear");
    let window = conn.generate_id().expect("an id");
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        root,
        150,
        60,
        10,
        10,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new()
            .background_pixel(black)
            .override_redirect(1),
    )
    .expect("window");
    conn.map_window(window).expect("mapped");
    conn.sync().expect("synced");

    let mut screen = X11Screen::connect(Some(&x.display)).expect("a screen");
    let shot = screen
        .capture(&monitor(100, 50, 200, 100))
        .expect("a screenshot");
    assert_eq!((shot.width, shot.height), (200, 100));
    let image = decode(&shot.png);
    assert_eq!((image.width, image.height), (200, 100));
    assert_eq!(at(&image, 0, 0), [255, 255, 255]);
    assert_eq!(at(&image, 50, 10), [0, 0, 0]);
    assert_eq!(at(&image, 59, 19), [0, 0, 0]);
    assert_eq!(at(&image, 60, 20), [255, 255, 255]);
}

#[test]
fn an_area_off_the_root_is_an_os_error() {
    let x = Xvfb::start();
    let mut screen = X11Screen::connect(Some(&x.display)).expect("a screen");
    assert!(matches!(
        screen.capture(&monitor(1280, 0, 100, 100)),
        Err(PlatformError::Os { .. })
    ));
    assert!(matches!(
        screen.capture(&monitor(0, 0, 0, 100)),
        Err(PlatformError::Unsupported(_))
    ));
}

/// Makes a mapped `width` by `height` window at (`x`, `y`) filled with `pixel`.
fn filled(
    conn: &impl Connection,
    root: Window,
    (x, y, width, height): (i16, i16, u16, u16),
    pixel: u32,
) -> Window {
    let window = conn.generate_id().expect("an id");
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        root,
        x,
        y,
        width,
        height,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new().background_pixel(pixel),
    )
    .expect("window");
    conn.map_window(window).expect("mapped");
    window
}

/// Lists `windows` bottom to top, as a window manager would.
fn stack(conn: &impl Connection, root: Window, windows: &[Window]) {
    let atom = conn
        .intern_atom(false, b"_NET_CLIENT_LIST_STACKING")
        .expect("intern")
        .reply()
        .expect("atom")
        .atom;
    conn.change_property32(
        x11rb::protocol::xproto::PropMode::REPLACE,
        root,
        atom,
        x11rb::protocol::xproto::AtomEnum::WINDOW,
        windows,
    )
    .expect("stacking");
    conn.sync().expect("synced");
}

#[test]
fn a_covered_window_captures_its_own_pixels_and_its_place() {
    let x = Xvfb::start();
    let (conn, root) = open(Some(&x.display)).expect("connected");
    let screen = &conn.setup().roots[0];
    let (white, black) = (screen.white_pixel, screen.black_pixel);
    // A white window at (100, 50), covered on its left half by a black one.
    let below = filled(&conn, root, (100, 50, 80, 40), white);
    let above = filled(&conn, root, (60, 40, 80, 60), black);
    stack(&conn, root, &[below, above]);

    let mut screen = X11Screen::connect(Some(&x.display)).expect("a screen");
    let captured = screen
        .capture_window(u64::from(below))
        .expect("a window screenshot");
    assert_eq!(captured.origin, Position { x: 100, y: 50 });
    assert_eq!((captured.shot.width, captured.shot.height), (80, 40));
    let image = decode(&captured.shot.png);
    assert_eq!((image.width, image.height), (80, 40));
    // The covered part is the window's own white, not the black window on top.
    assert_eq!(at(&image, 5, 5), [255, 255, 255]);
    assert_eq!(at(&image, 79, 39), [255, 255, 255]);
    // The screen there still shows the window on top.
    let shown = decode(
        &screen
            .capture(&monitor(100, 50, 80, 40))
            .expect("a screenshot")
            .png,
    );
    assert_eq!(at(&shown, 5, 5), [0, 0, 0]);
}

#[test]
fn a_minimized_or_unknown_window_is_not_captured() {
    let x = Xvfb::start();
    let (conn, root) = open(Some(&x.display)).expect("connected");
    let shown = filled(&conn, root, (0, 0, 10, 10), 0);
    let minimized = filled(&conn, root, (0, 0, 10, 10), 0);
    let atom = |name: &[u8]| {
        conn.intern_atom(false, name)
            .expect("intern")
            .reply()
            .expect("atom")
            .atom
    };
    conn.change_property32(
        x11rb::protocol::xproto::PropMode::REPLACE,
        minimized,
        atom(b"_NET_WM_STATE"),
        x11rb::protocol::xproto::AtomEnum::ATOM,
        &[atom(b"_NET_WM_STATE_HIDDEN")],
    )
    .expect("state");
    stack(&conn, root, &[shown, minimized]);

    let mut screen = X11Screen::connect(Some(&x.display)).expect("a screen");
    assert_eq!(
        screen.capture_window(u64::from(minimized)),
        Err(PlatformError::Minimized)
    );
    assert_eq!(
        screen.capture_window(u64::from(u32::MAX) + 1),
        Err(PlatformError::NoSuchWindow)
    );
    assert_eq!(
        screen.capture_window(u64::from(root)),
        Err(PlatformError::NoSuchWindow)
    );
    assert_eq!(screen.focus_window(u64::from(shown)), Ok(()));
}
