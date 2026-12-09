//! A captured image's pixels as a PNG: the size checks before a capture, and the encoding
//! after it. Plain functions, built and tested on every OS.

use jc_core::platform::PlatformError;

/// The longest side a screenshot may have, in pixels: far past any display a Mac drives, and
/// the same limit the Windows screenshots keep.
pub const MAX_SIDE: u32 = 32_767;

/// The width and height, if a screenshot can have them, with the byte length of its 32-bit
/// pixels.
///
/// # Errors
/// [`PlatformError::Unsupported`] for a side of 0 or over [`MAX_SIDE`].
pub fn checked_size(width: u32, height: u32) -> Result<(usize, usize, usize), PlatformError> {
    if width == 0 || height == 0 {
        return Err(PlatformError::Unsupported("a monitor with no area"));
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(PlatformError::Unsupported(
            "a monitor wider or taller than 32,767 pixels",
        ));
    }
    let (width, height) = (width as usize, height as usize);
    let len = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(PlatformError::Unsupported("a monitor too large to hold"))?;
    Ok((width, height, len))
}

/// 32-bit pixels in red, green, blue, unused order, as a bitmap context drawn with
/// `kCGImageAlphaNoneSkipLast` holds them, as 24-bit RGB. The desktop is opaque.
#[must_use]
pub fn rgbx_to_rgb(rgbx: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(rgbx.len() / 4 * 3);
    for pixel in rgbx.chunks_exact(4) {
        if let [r, g, b, _] = *pixel {
            rgb.extend_from_slice(&[r, g, b]);
        }
    }
    rgb
}

/// `rgb` (`width` by `height`, 8 bits per channel, top row first) as PNG bytes, or `None`
/// when its length doesn't match.
#[must_use]
pub fn encode_png(width: u32, height: u32, rgb: &[u8]) -> Option<Vec<u8>> {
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

    #[test]
    fn rgbx_pixels_become_rgb_and_drop_the_fourth_byte() {
        let rgbx = [1, 2, 3, 0, 10, 20, 30, 0xff];
        assert_eq!(rgbx_to_rgb(&rgbx), vec![1, 2, 3, 10, 20, 30]);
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
            checked_size(3024, 1964).ok(),
            Some((3024, 1964, 3024 * 1964 * 4))
        );
        assert_eq!(
            checked_size(MAX_SIDE, 1).ok(),
            Some((MAX_SIDE as usize, 1, MAX_SIDE as usize * 4))
        );
        for (width, height) in [(0, 1080), (1920, 0), (MAX_SIDE + 1, 1), (1, MAX_SIDE + 1)] {
            assert!(
                matches!(
                    checked_size(width, height),
                    Err(PlatformError::Unsupported(_))
                ),
                "{width}x{height}"
            );
        }
    }
}
