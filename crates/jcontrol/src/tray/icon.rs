//! The JControl mark as pixels, for the tray icon and the window icon, and a PC's colour
//! square for its tray menu line. Drawn from the mark's geometry with antialiased distance
//! fields, so no image files or image crates are needed.

/// An RGBA image, row by row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rgba {
    /// Width and height in pixels.
    pub size: u32,
    /// `size × size × 4` bytes.
    pub pixels: Vec<u8>,
}

/// The mark: two screens and an arrow between them, on the 24-unit grid of the mockup's
/// icon, stroked in `ink` with transparent ground.
pub(crate) fn mark(size: u32, ink: [u8; 3]) -> Rgba {
    let k = size as f32 / 24.0;
    let half = 1.0 * k; // stroke width 2 on the grid
    coverage_image(size, ink, |x, y| {
        let (gx, gy) = (x / k, y / k);
        let d = [
            round_rect_outline(gx, gy, 2.0, 6.0, 8.0, 10.0, 1.5),
            round_rect_outline(gx, gy, 14.0, 6.0, 8.0, 10.0, 1.5),
            segment(gx, gy, (8.0, 11.0), (16.0, 11.0)),
            segment(gx, gy, (13.5, 8.5), (16.0, 11.0)),
            segment(gx, gy, (16.0, 11.0), (13.5, 13.5)),
        ]
        .into_iter()
        .fold(f32::INFINITY, f32::min);
        d * k - half
    })
}

/// The mark in white on a rounded square of `fill`: the window icon.
pub(crate) fn app_icon(size: u32, fill: [u8; 3]) -> Rgba {
    let tile = coverage_image(size, fill, |x, y| {
        let s = size as f32;
        rounded_box(x - s / 2.0, y - s / 2.0, s / 2.0, s / 2.0, s * 0.22)
    });
    let inset = size / 8;
    let glyph = mark(size - 2 * inset, [255, 255, 255]);
    let mut out = tile;
    for gy in 0..glyph.size {
        for gx in 0..glyph.size {
            let src = ((gy * glyph.size + gx) * 4) as usize;
            let dst = (((gy + inset) * size + gx + inset) * 4) as usize;
            let a = f32::from(glyph.pixels.get(src + 3).copied().unwrap_or(0)) / 255.0;
            for c in 0..3 {
                if let (Some(&g), Some(o)) =
                    (glyph.pixels.get(src + c), out.pixels.get_mut(dst + c))
                {
                    *o = (f32::from(g) * a + f32::from(*o) * (1.0 - a)).round() as u8;
                }
            }
        }
    }
    out
}

/// A rounded square of `colour`, for a PC's line in the tray menu.
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub(crate) fn square(size: u32, colour: [u8; 3]) -> Rgba {
    coverage_image(size, colour, |x, y| {
        let s = size as f32;
        rounded_box(
            x - s / 2.0,
            y - s / 2.0,
            s / 2.0 - 1.0,
            s / 2.0 - 1.0,
            s * 0.2,
        )
    })
}

/// An image whose alpha is the coverage of the shape `dist` describes: negative inside,
/// in pixels, sampled at pixel centres.
fn coverage_image(size: u32, rgb: [u8; 3], dist: impl Fn(f32, f32) -> f32) -> Rgba {
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let d = dist(x as f32 + 0.5, y as f32 + 0.5);
            let alpha = (0.5 - d).clamp(0.0, 1.0);
            pixels.extend_from_slice(&rgb);
            pixels.push((alpha * 255.0).round() as u8);
        }
    }
    Rgba { size, pixels }
}

/// Signed distance to a box centred on the origin with half extents `hx`, `hy` and corner
/// radius `r`.
fn rounded_box(px: f32, py: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let qx = px.abs() - hx + r;
    let qy = py.abs() - hy + r;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - r
}

/// Distance to the outline of a rounded rectangle.
fn round_rect_outline(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    rounded_box(px - (x + w / 2.0), py - (y + h / 2.0), w / 2.0, h / 2.0, r).abs()
}

/// Distance to a segment.
fn segment(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (abx, aby) = (b.0 - a.0, b.1 - a.1);
    let (apx, apy) = (px - a.0, py - a.1);
    let t = ((apx * abx + apy * aby) / (abx * abx + aby * aby)).clamp(0.0, 1.0);
    let (dx, dy) = (apx - abx * t, apy - aby * t);
    (dx * dx + dy * dy).sqrt()
}

/// The sizes `packaging/windows/jcontrol.ico` holds: those Windows asks for in Explorer, the
/// Start menu, the taskbar and Settings > Apps, at 100% to 200% scaling.
#[cfg(test)]
const ICO_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

/// The app icon as a Windows `.ico` file, one 32-bit bitmap per size, with straight alpha
/// and an AND mask that marks the fully transparent pixels. `crates/jcontrol/build.rs`
/// embeds the checked-in file in jcontrol.exe, and the installer uses it for itself.
#[cfg(test)]
fn ico(fill: [u8; 3]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = ICO_SIZES.iter().map(|&s| dib(&app_icon(s, fill))).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    for (&size, image) in ICO_SIZES.iter().zip(&images) {
        // A width or height of 256 is written as 0.
        let side = (size % 256) as u8;
        out.extend_from_slice(&[side, side, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(image.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += image.len();
    }
    for image in images {
        out.extend_from_slice(&image);
    }
    out
}

/// One icon image: a BITMAPINFOHEADER whose height counts the colour rows and the mask's,
/// then the BGRA rows and the 1-bit mask rows, each bottom-up.
#[cfg(test)]
fn dib(img: &Rgba) -> Vec<u8> {
    let size = img.size as usize;
    let mask_row = size.div_ceil(32) * 4;
    let image_bytes = size * size * 4 + mask_row * size;
    let mut out = Vec::with_capacity(40 + image_bytes);
    for field in [40, img.size, img.size * 2] {
        out.extend_from_slice(&field.to_le_bytes());
    }
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(image_bytes as u32).to_le_bytes());
    out.extend_from_slice(&[0; 16]);
    let rows = || img.pixels.chunks(size * 4).rev();
    for row in rows() {
        for p in row.chunks(4) {
            out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    for row in rows() {
        let mut bits = vec![0u8; mask_row];
        for (x, p) in row.chunks(4).enumerate() {
            if p[3] == 0 {
                bits[x / 8] |= 0x80 >> (x % 8);
            }
        }
        out.extend_from_slice(&bits);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(img: &Rgba, x: u32, y: u32) -> u8 {
        img.pixels[((y * img.size + x) * 4 + 3) as usize]
    }

    #[test]
    fn the_mark_has_ink_on_its_strokes_and_none_elsewhere() {
        let img = mark(24, [0, 0, 0]);
        assert_eq!(img.pixels.len(), 24 * 24 * 4);
        // On the left screen's left edge (x = 2) and the arrow's shaft (y = 11).
        assert!(alpha(&img, 2, 10) > 200);
        assert!(alpha(&img, 12, 11) > 200);
        // Inside the left screen, and a corner of the icon.
        assert_eq!(alpha(&img, 5, 11), 0);
        assert_eq!(alpha(&img, 0, 0), 0);
    }

    #[test]
    fn the_mark_scales() {
        let small = mark(16, [255, 255, 255]);
        let big = mark(64, [255, 255, 255]);
        let ink = |i: &Rgba| i.pixels.chunks(4).filter(|p| p[3] > 0).count();
        assert!(ink(&big) > ink(&small) * 8);
    }

    #[test]
    fn the_app_icon_is_a_filled_tile_with_a_white_mark() {
        let img = app_icon(64, [10, 92, 255]);
        assert_eq!(alpha(&img, 32, 2), 255);
        assert_eq!(alpha(&img, 0, 0), 0);
        // The arrow's shaft at grid y = 11 lands at 8 + 11 × 2 = 30 px.
        let i = ((31 * 64 + 32) * 4) as usize;
        assert!(img.pixels[i] > 200 && img.pixels[i + 1] > 200);
    }

    #[test]
    fn a_square_is_its_colour() {
        let img = square(16, [255, 180, 0]);
        let i = ((8 * 16 + 8) * 4) as usize;
        assert_eq!(&img.pixels[i..i + 4], &[255, 180, 0, 255]);
        assert_eq!(alpha(&img, 0, 0), 0);
    }

    #[test]
    fn distances() {
        assert!((segment(0.0, 1.0, (-1.0, 0.0), (1.0, 0.0)) - 1.0).abs() < 1e-6);
        assert!((segment(3.0, 0.0, (-1.0, 0.0), (1.0, 0.0)) - 2.0).abs() < 1e-6);
        assert!(rounded_box(0.0, 0.0, 2.0, 2.0, 0.5) < 0.0);
        assert!((rounded_box(3.0, 0.0, 2.0, 2.0, 0.5) - 1.0).abs() < 1e-6);
    }

    /// The checked-in `.ico` is the app icon in the light theme's accent, as the window and
    /// packaging/linux/jcontrol.svg show it. After changing the mark, rewrite the file with
    /// `JCONTROL_WRITE_ICO=1 cargo test -p jcontrol windows_icon_file`.
    #[test]
    fn the_windows_icon_file_is_the_app_icon() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packaging/windows/jcontrol.ico");
        let want = ico([0x0a, 0x5c, 0xff]);
        if std::env::var_os("JCONTROL_WRITE_ICO").is_some() {
            std::fs::write(&path, &want).expect("write jcontrol.ico");
        }
        let have = std::fs::read(&path).expect("read packaging/windows/jcontrol.ico");
        assert!(
            have == want,
            "packaging/windows/jcontrol.ico isn't the app icon: rewrite it with \
             JCONTROL_WRITE_ICO=1 cargo test -p jcontrol windows_icon_file"
        );
    }

    #[test]
    fn an_icon_image_is_a_bottom_up_bitmap_with_a_mask() {
        let img = app_icon(16, [10, 92, 255]);
        let d = dib(&img);
        assert_eq!(d.len(), 40 + 16 * 16 * 4 + 4 * 16);
        assert_eq!(&d[4..12], &[16, 0, 0, 0, 32, 0, 0, 0]);
        // The first colour row is the image's last: its middle is the tile's blue.
        let mid = 40 + 8 * 4;
        assert_eq!(&d[mid..mid + 4], &[255, 92, 10, 255]);
        // The mask marks the transparent corners of the bottom row, and nothing of a middle
        // row, which the tile fills edge to edge.
        let mask = 40 + 16 * 16 * 4;
        assert_eq!((d[mask] & 0x80, d[mask + 1] & 0x01), (0x80, 0x01));
        assert_eq!(&d[mask + 8 * 4..mask + 8 * 4 + 2], &[0, 0]);
    }
}
