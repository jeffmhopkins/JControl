//! The pixels of a screenshot: the desktop image a portal hands back, cut down to one monitor
//! and encoded again as PNG. Pure functions, so they are tested without a desktop. The X11
//! screenshots encode with [`encode_png`] too.

use jc_core::msg::{Monitor, Position};
use jc_core::platform::PlatformError;

/// The longest side a screenshot may have, in pixels, as on Windows.
pub(crate) const MAX_SIDE: u32 = 32_767;

/// An opaque 8-bit RGB image, top row first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rgb {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// The rectangle every monitor of `monitors` fits in, on the desktop: its top-left corner,
/// width and height. `None` for no monitors, or monitors with no area.
pub(crate) fn bounds(monitors: &[Monitor]) -> Option<(Position, u32, u32)> {
    let left = monitors.iter().map(|m| i64::from(m.origin.x)).min()?;
    let top = monitors.iter().map(|m| i64::from(m.origin.y)).min()?;
    let right = monitors
        .iter()
        .map(|m| i64::from(m.origin.x) + i64::from(m.width))
        .max()?;
    let bottom = monitors
        .iter()
        .map(|m| i64::from(m.origin.y) + i64::from(m.height))
        .max()?;
    let width = u32::try_from(right - left).ok().filter(|w| *w > 0)?;
    let height = u32::try_from(bottom - top).ok().filter(|h| *h > 0)?;
    Some((
        Position {
            x: i32::try_from(left).ok()?,
            y: i32::try_from(top).ok()?,
        },
        width,
        height,
    ))
}

/// The monitor's width and height, if a screenshot can have them.
pub(crate) fn checked_size(monitor: &Monitor) -> Result<(u32, u32), PlatformError> {
    let (width, height) = (monitor.width, monitor.height);
    if width == 0 || height == 0 {
        return Err(PlatformError::Unsupported("a monitor with no area"));
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(PlatformError::Unsupported(
            "a monitor wider or taller than 32,767 pixels",
        ));
    }
    Ok((width, height))
}

/// The part of `desktop`, an image of the whole desktop whose corner is `origin` and whose
/// size on the desktop is `size`, that `monitor` covers, at the monitor's own size in pixels.
///
/// The image may hold more or fewer pixels than the desktop has coordinates, such as GNOME's
/// image of monitors at different scales, which is taken at the largest scale; the cut is
/// scaled to match and then resampled to the monitor's size, nearest pixel, so a point the
/// agent picks on the screenshot is the same point on the monitor.
///
/// # Errors
/// [`PlatformError::Os`] when the monitor lies outside the image.
pub(crate) fn cut(
    desktop: &Rgb,
    origin: Position,
    size: (u32, u32),
    monitor: &Monitor,
) -> Result<Rgb, PlatformError> {
    let (out_w, out_h) = checked_size(monitor)?;
    let outside = || PlatformError::Os {
        op: "screenshot",
        message: String::from("no monitor covers that area any more"),
    };
    if size.0 == 0 || size.1 == 0 || desktop.width == 0 || desktop.height == 0 {
        return Err(outside());
    }
    let scale_x = f64::from(desktop.width) / f64::from(size.0);
    let scale_y = f64::from(desktop.height) / f64::from(size.1);
    let left = f64::from(monitor.origin.x) - f64::from(origin.x);
    let top = f64::from(monitor.origin.y) - f64::from(origin.y);
    let (x0, y0) = (left * scale_x, top * scale_y);
    let (x1, y1) = (
        f64::from(monitor.width).mul_add(scale_x, x0),
        f64::from(monitor.height).mul_add(scale_y, y0),
    );
    // Half a pixel of slack for rounding at the image's edges.
    if x0 < -0.5
        || y0 < -0.5
        || x1 > f64::from(desktop.width) + 0.5
        || y1 > f64::from(desktop.height) + 0.5
    {
        return Err(outside());
    }
    let step_x = (x1 - x0) / f64::from(out_w);
    let step_y = (y1 - y0) / f64::from(out_h);
    let source = |start: f64, step: f64, i: u32, limit: u32| -> usize {
        let at = (f64::from(i) + 0.5).mul_add(step, start).floor();
        // Clamped into the image first, so the cast only drops the fraction.
        at.clamp(0.0, f64::from(limit - 1)) as usize
    };
    let columns: Vec<usize> = (0..out_w)
        .map(|i| source(x0, step_x, i, desktop.width))
        .collect();
    let row_len = desktop.width as usize * 3;
    let mut pixels = Vec::with_capacity(out_w as usize * out_h as usize * 3);
    for j in 0..out_h {
        let row = source(y0, step_y, j, desktop.height) * row_len;
        for &column in &columns {
            let at = row + column * 3;
            pixels.extend_from_slice(&desktop.pixels[at..at + 3]);
        }
    }
    Ok(Rgb {
        width: out_w,
        height: out_h,
        pixels,
    })
}

/// A PNG file as opaque RGB, whatever colour type and depth it was written with.
///
/// # Errors
/// [`PlatformError::Os`] when it isn't a PNG this can read.
pub(crate) fn decode_png(png: &[u8]) -> Result<Rgb, PlatformError> {
    let bad = |e: &dyn std::fmt::Display| PlatformError::Os {
        op: "reading the portal's screenshot",
        message: e.to_string(),
    };
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| bad(&e))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| bad(&"the image is too large"))?;
    let mut buffer = vec![0; size];
    let info = reader.next_frame(&mut buffer).map_err(|e| bad(&e))?;
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return Err(bad(&"an indexed image left unexpanded")),
    };
    let width = info.width as usize;
    let mut pixels = Vec::with_capacity(width * info.height as usize * 3);
    for row in buffer.chunks(info.line_size).take(info.height as usize) {
        for pixel in row.chunks_exact(channels).take(width) {
            match *pixel {
                [g] | [g, _] => pixels.extend_from_slice(&[g, g, g]),
                [r, g, b] | [r, g, b, _] => pixels.extend_from_slice(&[r, g, b]),
                _ => {}
            }
        }
    }
    if pixels.len() != width * info.height as usize * 3 {
        return Err(bad(&"the image's rows are short"));
    }
    Ok(Rgb {
        width: info.width,
        height: info.height,
        pixels,
    })
}

/// `image` as PNG bytes.
///
/// # Errors
/// [`PlatformError::Os`] when its pixels don't match its size or the encoder fails.
pub(crate) fn encode_png(image: &Rgb) -> Result<Vec<u8>, PlatformError> {
    let failed = || PlatformError::Os {
        op: "PNG encoding",
        message: String::from("the screenshot could not be encoded"),
    };
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, image.width, image.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|_| failed())?;
    writer
        .write_image_data(&image.pixels)
        .map_err(|_| failed())?;
    writer.finish().map_err(|_| failed())?;
    Ok(png)
}

#[cfg(test)]
mod tests {
    use jc_core::msg::Orientation;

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

    /// A `width` by `height` image whose pixel at (x, y) is (x, y, 7).
    fn ramp(width: u32, height: u32) -> Rgb {
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                pixels.extend_from_slice(&[x as u8, y as u8, 7]);
            }
        }
        Rgb {
            width,
            height,
            pixels,
        }
    }

    fn at(image: &Rgb, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * image.width + x) * 3) as usize;
        [image.pixels[i], image.pixels[i + 1], image.pixels[i + 2]]
    }

    #[test]
    fn bounds_cover_every_monitor_even_left_of_zero() {
        let monitors = [monitor(0, 0, 40, 30), monitor(-20, 10, 20, 30)];
        assert_eq!(bounds(&monitors), Some((Position { x: -20, y: 0 }, 60, 40)));
        assert_eq!(bounds(&[]), None);
        assert_eq!(bounds(&[monitor(0, 0, 0, 0)]), None);
    }

    #[test]
    fn a_cut_at_the_same_scale_copies_the_monitors_pixels() {
        let desktop = ramp(60, 40);
        let right = monitor(40, 10, 20, 30);
        let shot = cut(&desktop, Position { x: 0, y: 0 }, (60, 40), &right).expect("a cut");
        assert_eq!((shot.width, shot.height), (20, 30));
        assert_eq!(at(&shot, 0, 0), [40, 10, 7]);
        assert_eq!(at(&shot, 19, 29), [59, 39, 7]);
    }

    #[test]
    fn a_desktop_left_of_zero_is_cut_from_its_own_corner() {
        let desktop = ramp(60, 40);
        let left = monitor(-20, 10, 20, 30);
        let shot = cut(&desktop, Position { x: -20, y: 0 }, (60, 40), &left).expect("a cut");
        assert_eq!(at(&shot, 0, 0), [0, 10, 7]);
        assert_eq!(at(&shot, 19, 0), [19, 10, 7]);
    }

    #[test]
    fn an_image_at_twice_the_desktops_scale_comes_back_at_the_monitors_size() {
        // The desktop is 30 by 20 in coordinates, the image 60 by 40 pixels.
        let desktop = ramp(60, 40);
        let right = monitor(10, 0, 20, 20);
        let shot = cut(&desktop, Position { x: 0, y: 0 }, (30, 20), &right).expect("a cut");
        assert_eq!((shot.width, shot.height), (20, 20));
        // Monitor pixel (0, 0) covers image pixels 20..22 by 0..2.
        assert_eq!(at(&shot, 0, 0), [21, 1, 7]);
        assert_eq!(at(&shot, 19, 19), [59, 39, 7]);
    }

    #[test]
    fn a_monitor_outside_the_image_is_refused() {
        let desktop = ramp(20, 20);
        let gone = monitor(30, 0, 20, 20);
        assert!(matches!(
            cut(&desktop, Position { x: 0, y: 0 }, (20, 20), &gone),
            Err(PlatformError::Os { .. })
        ));
        assert!(matches!(
            cut(
                &desktop,
                Position { x: 0, y: 0 },
                (20, 20),
                &monitor(0, 0, 0, 5)
            ),
            Err(PlatformError::Unsupported(_))
        ));
    }

    #[test]
    fn png_round_trips_and_rgba_or_gray_reads_as_rgb() {
        let image = ramp(3, 2);
        let png = encode_png(&image).expect("a PNG");
        assert_eq!(decode_png(&png).expect("decoded"), image);

        let mut rgba = Vec::new();
        let mut encoder = png::Encoder::new(&mut rgba, 2, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("header");
        writer
            .write_image_data(&[1, 2, 3, 255, 4, 5, 6, 0])
            .expect("pixels");
        writer.finish().expect("finish");
        assert_eq!(
            decode_png(&rgba).expect("decoded").pixels,
            vec![1, 2, 3, 4, 5, 6]
        );

        let mut gray = Vec::new();
        let mut encoder = png::Encoder::new(&mut gray, 1, 1);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Sixteen);
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(&[0x80, 0x00]).expect("pixels");
        writer.finish().expect("finish");
        assert_eq!(decode_png(&gray).expect("decoded").pixels, vec![0x80; 3]);
    }

    #[test]
    fn not_a_png_is_an_os_error() {
        assert!(matches!(decode_png(b"nope"), Err(PlatformError::Os { .. })));
    }

    #[test]
    fn oversized_monitors_are_unsupported() {
        assert!(matches!(
            checked_size(&monitor(0, 0, MAX_SIDE + 1, 1)),
            Err(PlatformError::Unsupported(_))
        ));
    }
}
