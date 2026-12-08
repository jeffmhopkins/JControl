//! A region of a screenshot: the rectangle an agent asked for, cut out of the monitor's
//! image and encoded again as PNG.
//!
//! The target PC always captures the whole monitor, as before; `jcontrol mcp` cuts the
//! region out before it hands the image to the agent, so the wire and every platform's
//! capture stay as they are. A region's pixels are the monitor's own pixels: its pixel
//! (x, y) is the monitor's pixel (left + x, top + y), the point the mouse tools take.

use core::fmt;

/// A rectangle on one monitor, in that monitor's pixels from its top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    /// Pixels from the monitor's left edge to the region's.
    pub left: u32,
    /// Pixels from the monitor's top edge to the region's.
    pub top: u32,
    /// The region's width in pixels, at least 1.
    pub width: u32,
    /// The region's height in pixels, at least 1.
    pub height: u32,
}

/// Why a region couldn't be cut out.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CropError {
    /// The region has no pixel on the monitor.
    #[error(
        "the region starts at ({left}, {top}), outside the monitor's {width} by {height} pixels"
    )]
    Outside {
        /// The region's left edge.
        left: u32,
        /// The region's top edge.
        top: u32,
        /// The monitor image's width.
        width: u32,
        /// The monitor image's height.
        height: u32,
    },
    /// A width or height of 0.
    #[error("the region's width and height must be at least 1 pixel")]
    Empty,
    /// The image the PC sent couldn't be read or written again.
    #[error("couldn't cut the region out of the screenshot: {0}")]
    Image(String),
}

impl Region {
    /// The region from the arguments an agent gave: `x` and `y` default to the monitor's
    /// top-left corner, and `width` and `height` to the rest of the monitor. `None` when it
    /// gave none of them, for the whole monitor.
    ///
    /// # Errors
    /// [`CropError::Empty`] for a width or height of 0.
    pub fn from_args(
        x: Option<u32>,
        y: Option<u32>,
        width: Option<u32>,
        height: Option<u32>,
    ) -> Result<Option<Self>, CropError> {
        if x.is_none() && y.is_none() && width.is_none() && height.is_none() {
            return Ok(None);
        }
        if width == Some(0) || height == Some(0) {
            return Err(CropError::Empty);
        }
        Ok(Some(Self {
            left: x.unwrap_or(0),
            top: y.unwrap_or(0),
            width: width.unwrap_or(u32::MAX),
            height: height.unwrap_or(u32::MAX),
        }))
    }

    /// This region, cut down to an image `width` by `height` pixels.
    ///
    /// # Errors
    /// [`CropError::Outside`] when no pixel of it is on the image.
    pub fn within(self, width: u32, height: u32) -> Result<Self, CropError> {
        if self.left >= width || self.top >= height {
            return Err(CropError::Outside {
                left: self.left,
                top: self.top,
                width,
                height,
            });
        }
        Ok(Self {
            left: self.left,
            top: self.top,
            width: self.width.min(width - self.left),
            height: self.height.min(height - self.top),
        })
    }
}

impl fmt::Display for Region {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} by {} pixels from ({}, {})",
            self.width, self.height, self.left, self.top
        )
    }
}

/// The most pixels a screenshot whose region is cut may have: twice an 8K monitor's
/// 7680 by 4320. A PC's reported size above it is refused before anything is decoded.
pub const MAX_PIXELS: u64 = 1 << 26;

/// The part of the PNG image `png`, `width` by `height` pixels as the PC said, that `region`
/// covers, as PNG, and the region as cut down to the image.
///
/// The decoder may use as much memory as that size needs at 4 bytes a pixel, plus 1 MiB,
/// so an 8K monitor's region can be cut; a size over [`MAX_PIXELS`], or an image whose
/// header gives another size, is refused before its pixels are allocated.
///
/// # Errors
/// [`CropError::Outside`] when no pixel of the region is on the image, and
/// [`CropError::Image`] when the image is too large, isn't the size the PC said, or can't
/// be read or encoded again.
pub fn crop(
    png: &[u8],
    width: u32,
    height: u32,
    region: Region,
) -> Result<(Vec<u8>, Region), CropError> {
    let bad = |e: &dyn fmt::Display| CropError::Image(e.to_string());
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_PIXELS {
        return Err(bad(&"the screenshot is too large to cut a region from"));
    }
    // At most 4 bytes a pixel, plus room for the decoder's own buffers.
    let limits = png::Limits {
        bytes: usize::try_from(pixels * 4 + (1 << 20)).unwrap_or(usize::MAX),
    };
    let mut decoder = png::Decoder::new_with_limits(std::io::Cursor::new(png), limits);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| bad(&e))?;
    if reader.info().size() != (width, height) {
        return Err(bad(&"the image isn't the size the PC said"));
    }
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| bad(&"the image is too large"))?;
    let mut buffer = vec![0; size];
    let info = reader.next_frame(&mut buffer).map_err(|e| bad(&e))?;
    let (color, channels) = match info.color_type {
        png::ColorType::Grayscale => (png::ColorType::Grayscale, 1),
        png::ColorType::GrayscaleAlpha => (png::ColorType::GrayscaleAlpha, 2),
        png::ColorType::Rgb => (png::ColorType::Rgb, 3),
        png::ColorType::Rgba => (png::ColorType::Rgba, 4),
        png::ColorType::Indexed => return Err(bad(&"an indexed image left unexpanded")),
    };
    let region = region.within(info.width, info.height)?;
    let stride = info.line_size;
    let (left, width) = (
        region.left as usize * channels,
        region.width as usize * channels,
    );
    let mut pixels = Vec::with_capacity(width * region.height as usize);
    for row in region.top..region.top + region.height {
        let start = row as usize * stride + left;
        let line = buffer
            .get(start..start + width)
            .ok_or_else(|| bad(&"the image is shorter than its header says"))?;
        pixels.extend_from_slice(line);
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, region.width, region.height);
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| bad(&e))?;
    writer.write_image_data(&pixels).map_err(|e| bad(&e))?;
    writer.finish().map_err(|e| bad(&e))?;
    Ok((out, region))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `width` by `height` RGB PNG whose pixel at (x, y) is (x, y, 7).
    fn ramp(width: u32, height: u32) -> Vec<u8> {
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                pixels.extend_from_slice(&[x as u8, y as u8, 7]);
            }
        }
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(&pixels).expect("pixels");
        writer.finish().expect("finished");
        png
    }

    /// The image's width, height and RGB pixels.
    fn pixels(png: &[u8]) -> (u32, u32, Vec<u8>) {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .expect("png");
        let mut buffer = vec![0; reader.output_buffer_size().expect("size")];
        let info = reader.next_frame(&mut buffer).expect("frame");
        buffer.truncate(info.buffer_size());
        (info.width, info.height, buffer)
    }

    fn region(left: u32, top: u32, width: u32, height: u32) -> Region {
        Region {
            left,
            top,
            width,
            height,
        }
    }

    #[test]
    fn no_arguments_is_the_whole_monitor() {
        assert_eq!(Region::from_args(None, None, None, None), Ok(None));
    }

    #[test]
    fn missing_arguments_reach_the_monitor_edges() {
        let only_corner = Region::from_args(Some(10), Some(20), None, None)
            .expect("valid")
            .expect("a region");
        assert_eq!(only_corner.within(100, 50), Ok(region(10, 20, 90, 30)));
        let only_size = Region::from_args(None, None, Some(30), Some(40))
            .expect("valid")
            .expect("a region");
        assert_eq!(only_size.within(100, 50), Ok(region(0, 0, 30, 40)));
    }

    #[test]
    fn an_empty_region_is_refused() {
        assert_eq!(
            Region::from_args(Some(0), Some(0), Some(0), Some(5)),
            Err(CropError::Empty)
        );
    }

    #[test]
    fn a_region_past_the_edge_is_cut_down_and_one_outside_is_refused() {
        assert_eq!(
            region(90, 40, 50, 50).within(100, 50),
            Ok(region(90, 40, 10, 10))
        );
        assert_eq!(
            region(100, 0, 5, 5).within(100, 50),
            Err(CropError::Outside {
                left: 100,
                top: 0,
                width: 100,
                height: 50
            })
        );
    }

    #[test]
    fn the_cut_keeps_the_monitor_pixels_it_covers() {
        let (png, cut) = crop(&ramp(16, 12), 16, 12, region(3, 4, 5, 2)).expect("cropped");
        assert_eq!(cut, region(3, 4, 5, 2));
        let (width, height, rgb) = pixels(&png);
        assert_eq!((width, height), (5, 2));
        assert_eq!(&rgb[..3], &[3, 4, 7]);
        assert_eq!(&rgb[rgb.len() - 3..], &[7, 5, 7]);
    }

    #[test]
    fn a_region_off_the_bottom_right_is_cut_to_the_image() {
        let (png, cut) = crop(&ramp(16, 12), 16, 12, region(10, 10, 100, 100)).expect("cropped");
        assert_eq!(cut, region(10, 10, 6, 2));
        assert_eq!(pixels(&png).0, 6);
    }

    #[test]
    fn an_image_of_another_size_than_the_pc_said_is_an_image_error() {
        assert!(matches!(
            crop(&ramp(16, 12), 8, 12, region(0, 0, 1, 1)),
            Err(CropError::Image(_))
        ));
    }

    /// A `width` by `height` RGB PNG of one colour, quick to make at any size.
    fn solid(width: u32, height: u32) -> Vec<u8> {
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("header");
        writer
            .write_image_data(&vec![9; width as usize * height as usize * 3])
            .expect("pixels");
        writer.finish().expect("finished");
        png
    }

    #[test]
    fn a_size_over_the_cap_is_refused_before_decoding() {
        // A PC claiming 65535 by 65535 gets no 16 GiB buffer: the bytes aren't even read.
        assert_eq!(
            crop(b"not a png", 65_535, 65_535, region(0, 0, 1, 1)),
            Err(CropError::Image(String::from(
                "the screenshot is too large to cut a region from"
            )))
        );
    }

    #[test]
    fn a_header_larger_than_the_pc_said_is_refused_before_allocating() {
        assert_eq!(
            crop(&solid(64, 64), 8, 8, region(0, 0, 1, 1)),
            Err(CropError::Image(String::from(
                "the image isn't the size the PC said"
            )))
        );
    }

    #[test]
    fn an_8k_monitor_fits_the_decoder_limit() {
        // 7680 by 4320 RGB is about 100 MB of pixels, past png's default 64 MiB limit.
        let (png, cut) =
            crop(&solid(7680, 4320), 7680, 4320, region(7000, 4000, 10, 10)).expect("cropped");
        assert_eq!(cut, region(7000, 4000, 10, 10));
        assert_eq!(pixels(&png).0, 10);
    }

    #[test]
    fn bytes_that_are_not_a_png_are_an_image_error() {
        assert!(matches!(
            crop(b"not a png", 1, 1, region(0, 0, 1, 1)),
            Err(CropError::Image(_))
        ));
    }
}
