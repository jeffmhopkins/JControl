//! Conversions between the clipboard's Windows formats and [`ClipboardContent`]'s: UTF-16
//! text, device-independent bitmaps (`CF_DIB`, `CF_DIBV5`) to and from PNG, and `CF_HDROP`
//! file lists to and from paths. Pure Rust, no OS calls, so every case is unit-tested.
//!
//! [`ClipboardContent`]: jc_core::platform::ClipboardContent

use std::ffi::OsString;
use std::io::Cursor;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

/// The largest image, in pixels, converted from a bitmap: 8K by 4K. Bigger bitmaps are left
/// unshared rather than allocated.
const MAX_PIXELS: u64 = 8192 * 4096;

/// The PNG file signature.
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

/// `BITMAPINFOHEADER.biCompression` values this module reads.
const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const BI_PNG: u32 = 5;
const BI_ALPHABITFIELDS: u32 = 6;

/// The size of `BITMAPINFOHEADER`, the smallest header a DIB has.
const INFO_HEADER_SIZE: usize = 40;
/// The size of `BITMAPV5HEADER`, the header [`png_to_dib`] writes.
const V5_HEADER_SIZE: usize = 124;
/// `LCS_sRGB`: the colour space tag `'sRGB'`.
const LCS_SRGB: u32 = 0x7352_4742;
/// `LCS_GM_IMAGES`: the perceptual rendering intent.
const LCS_GM_IMAGES: u32 = 4;

/// The size of `DROPFILES`, the header of a `CF_HDROP` buffer: `pFiles` (the list's
/// offset), `pt` (two `LONG`s), `fNC` and `fWide`.
const DROPFILES_SIZE: usize = 20;

/// The paths in a `CF_HDROP` buffer: a `DROPFILES` header, then the paths, each ended by a
/// NUL, with one more NUL after the last. Wide (UTF-16) lists are read; the old ANSI form,
/// which no current app writes, is read as Latin-1. `None` for a buffer too short for its
/// header or offset.
pub(super) fn paths_from_hdrop(bytes: &[u8]) -> Option<Vec<PathBuf>> {
    let header = bytes.get(..DROPFILES_SIZE)?;
    let offset = usize::try_from(u32::from_le_bytes(header[0..4].try_into().ok()?)).ok()?;
    let wide = u32::from_le_bytes(header[16..20].try_into().ok()?) != 0;
    let list = bytes.get(offset..)?;
    let mut paths = Vec::new();
    if wide {
        let units: Vec<u16> = list
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        for path in units.split(|&unit| unit == 0) {
            if path.is_empty() {
                break;
            }
            paths.push(PathBuf::from(OsString::from_wide(path)));
        }
    } else {
        for path in list.split(|&byte| byte == 0) {
            if path.is_empty() {
                break;
            }
            paths.push(PathBuf::from(
                path.iter().map(|&b| char::from(b)).collect::<String>(),
            ));
        }
    }
    Some(paths)
}

/// A wide `CF_HDROP` buffer listing `paths`.
pub(super) fn hdrop_from_paths(paths: &[PathBuf]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(DROPFILES_SIZE + 2);
    // `DROPFILES_SIZE` is 20, so it fits a `u32`.
    bytes.extend_from_slice(&(DROPFILES_SIZE as u32).to_le_bytes());
    bytes.extend_from_slice(&[0; 12]); // pt and fNC
    bytes.extend_from_slice(&1_u32.to_le_bytes()); // fWide
    for path in paths {
        for unit in path.as_os_str().encode_wide() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes.extend_from_slice(&[0, 0]);
    }
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

/// The text in a `CF_UNICODETEXT` buffer: little-endian UTF-16, up to its first NUL.
pub(super) fn text_from_utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|&unit| unit != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

/// `text` as a `CF_UNICODETEXT` buffer: little-endian UTF-16 ending in a NUL.
pub(super) fn text_to_utf16(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain(core::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// Whether `bytes` start with the PNG signature.
pub(super) fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(&PNG_SIGNATURE)
}

/// A packed DIB (a `BITMAPINFOHEADER`, `BITMAPV4HEADER` or `BITMAPV5HEADER`, its masks and
/// colour table, then its pixels) as PNG bytes, or `None` when it is malformed, compressed
/// other than as PNG, or bigger than [`MAX_PIXELS`].
pub(super) fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    let bitmap = Dib::parse(dib)?;
    if let Some(png) = bitmap.embedded_png {
        return Some(png.to_vec());
    }
    encode_rgba(bitmap.width, bitmap.height, &bitmap.to_rgba()?)
}

/// `png` as a packed DIB with a `BITMAPV5HEADER`: 32 bits per pixel, bottom-up, straight
/// alpha in the top byte.
///
/// # Errors
/// The decoder's message when `png` is not a PNG it can read.
pub(super) fn png_to_dib(png: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = png::Decoder::new(Cursor::new(png));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| String::from("the image is too big"))?;
    let mut pixels = vec![0; size];
    let info = reader
        .next_frame(&mut pixels)
        .map_err(|error| error.to_string())?;
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return Err(String::from("an unexpanded palette")),
    };
    let width = i32::try_from(info.width).map_err(|_| String::from("the image is too wide"))?;
    let height = i32::try_from(info.height).map_err(|_| String::from("the image is too tall"))?;
    let row_bytes = info.width as usize * 4;
    let image_size = u32::try_from(row_bytes * info.height as usize)
        .map_err(|_| String::from("the image is too big"))?;

    let mut dib = Vec::with_capacity(V5_HEADER_SIZE + image_size as usize);
    dib.extend_from_slice(&(V5_HEADER_SIZE as u32).to_le_bytes()); // bV5Size
    dib.extend_from_slice(&width.to_le_bytes());
    dib.extend_from_slice(&height.to_le_bytes()); // positive: bottom-up
    dib.extend_from_slice(&1u16.to_le_bytes()); // bV5Planes
    dib.extend_from_slice(&32u16.to_le_bytes()); // bV5BitCount
    dib.extend_from_slice(&BI_BITFIELDS.to_le_bytes());
    dib.extend_from_slice(&image_size.to_le_bytes());
    dib.extend_from_slice(&[0; 16]); // pixels per metre (x, y), colours used, important
    for mask in [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff, 0xff00_0000] {
        dib.extend_from_slice(&mask.to_le_bytes()); // red, green, blue, alpha
    }
    dib.extend_from_slice(&LCS_SRGB.to_le_bytes());
    dib.extend_from_slice(&[0; 48]); // endpoints (36 bytes), then gamma red, green, blue
    dib.extend_from_slice(&LCS_GM_IMAGES.to_le_bytes());
    dib.extend_from_slice(&[0; 12]); // profile data, profile size, reserved
    debug_assert_eq!(dib.len(), V5_HEADER_SIZE);

    for row in pixels
        .chunks_exact(info.line_size)
        .take(info.height as usize)
        .rev()
    {
        for pixel in row.chunks_exact(channels).take(info.width as usize) {
            let (r, g, b, a) = match *pixel {
                [gray] => (gray, gray, gray, 0xff),
                [gray, alpha] => (gray, gray, gray, alpha),
                [r, g, b] => (r, g, b, 0xff),
                [r, g, b, a] => (r, g, b, a),
                _ => return Err(String::from("a malformed pixel")),
            };
            dib.extend_from_slice(&[b, g, r, a]);
        }
    }
    Ok(dib)
}

/// `rgba` (`width` by `height`, 8 bits per channel, top row first) as PNG bytes.
pub(super) fn encode_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(rgba).ok()?;
    writer.finish().ok()?;
    Some(png)
}

/// Reads a little-endian `u32` at `offset`.
fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let field = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes(field.try_into().ok()?))
}

/// Reads a little-endian `u16` at `offset`.
fn u16_at(bytes: &[u8], offset: usize) -> Option<u16> {
    let field = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes(field.try_into().ok()?))
}

/// One channel of a bit-field pixel: where its bits are, and how many.
#[derive(Debug, Clone, Copy)]
struct Channel {
    mask: u32,
    shift: u32,
    bits: u32,
}

impl Channel {
    fn new(mask: u32) -> Self {
        let shift = if mask == 0 { 0 } else { mask.trailing_zeros() };
        Self {
            mask,
            shift,
            bits: (mask >> shift).count_ones(),
        }
    }

    /// This channel of `pixel`, scaled to 8 bits, or `None` when the mask is empty.
    fn read(self, pixel: u32) -> Option<u8> {
        if self.bits == 0 {
            return None;
        }
        let value = u64::from((pixel & self.mask) >> self.shift);
        let max = (1u64 << self.bits) - 1;
        u8::try_from((value * 255 + max / 2) / max).ok()
    }
}

/// How a DIB's pixels are laid out.
enum Layout<'a> {
    /// 1, 4 or 8 bits per pixel, indexing a table of `RGBQUAD`s (blue, green, red, unused).
    Palette(&'a [u8]),
    /// 24 bits per pixel: blue, green, red bytes.
    Bgr,
    /// 16 or 32 bits per pixel, split by masks; `alpha` is `None` for an opaque bitmap.
    Fields {
        red: Channel,
        green: Channel,
        blue: Channel,
        alpha: Option<Channel>,
    },
}

/// A parsed packed DIB, borrowing its pixels.
struct Dib<'a> {
    width: u32,
    height: u32,
    top_down: bool,
    bit_count: u16,
    layout: Layout<'a>,
    pixels: &'a [u8],
    /// The pixels when the DIB wraps a PNG (`BI_PNG`).
    embedded_png: Option<&'a [u8]>,
}

impl<'a> Dib<'a> {
    fn parse(dib: &'a [u8]) -> Option<Self> {
        let header_size = usize::try_from(u32_at(dib, 0)?).ok()?;
        if header_size < INFO_HEADER_SIZE || header_size > dib.len() {
            return None;
        }
        let width = i32::from_le_bytes(dib.get(4..8)?.try_into().ok()?);
        let height = i32::from_le_bytes(dib.get(8..12)?.try_into().ok()?);
        let bit_count = u16_at(dib, 14)?;
        let compression = u32_at(dib, 16)?;
        let colours_used = u32_at(dib, 32)?;

        let width = u32::try_from(width).ok().filter(|&width| width > 0)?;
        let top_down = height < 0;
        let height = height.unsigned_abs();
        if height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
            return None;
        }

        // Bit-field masks sit inside a V2 or later header, or after a plain one.
        let mut offset = header_size;
        let masks = match compression {
            BI_BITFIELDS | BI_ALPHABITFIELDS => {
                let count = if compression == BI_ALPHABITFIELDS {
                    4
                } else {
                    3
                };
                let at = if header_size >= INFO_HEADER_SIZE + 12 {
                    INFO_HEADER_SIZE
                } else {
                    offset += count * 4;
                    header_size
                };
                let alpha = if count == 4 || header_size >= INFO_HEADER_SIZE + 16 {
                    u32_at(dib, at + 12)?
                } else {
                    0
                };
                Some([
                    u32_at(dib, at)?,
                    u32_at(dib, at + 4)?,
                    u32_at(dib, at + 8)?,
                    alpha,
                ])
            }
            BI_RGB | BI_PNG => None,
            _ => return None,
        };

        let table_entries = match (bit_count, colours_used) {
            (1 | 4 | 8, 0) => 1usize << bit_count,
            (_, used) => usize::try_from(used).ok()?,
        };
        let table_start = offset;
        offset = offset.checked_add(table_entries.checked_mul(4)?)?;
        let rest = dib.get(offset..)?;

        if compression == BI_PNG {
            return is_png(rest).then_some(Self {
                width,
                height,
                top_down,
                bit_count,
                layout: Layout::Bgr,
                pixels: &[],
                embedded_png: Some(rest),
            });
        }

        let layout = match (bit_count, masks) {
            (1 | 4 | 8, None) => Layout::Palette(dib.get(table_start..offset)?),
            (24, None) => Layout::Bgr,
            (16, None) => Layout::Fields {
                red: Channel::new(0x7c00),
                green: Channel::new(0x03e0),
                blue: Channel::new(0x001f),
                alpha: None,
            },
            (32, None) => Layout::Fields {
                red: Channel::new(0x00ff_0000),
                green: Channel::new(0x0000_ff00),
                blue: Channel::new(0x0000_00ff),
                // The top byte is officially unused; many apps put alpha there.
                alpha: Some(Channel::new(0xff00_0000)),
            },
            (16 | 32, Some([red, green, blue, alpha])) => Layout::Fields {
                red: Channel::new(red),
                green: Channel::new(green),
                blue: Channel::new(blue),
                alpha: (alpha != 0).then(|| Channel::new(alpha)),
            },
            _ => return None,
        };

        let stride = Self::stride(width, bit_count)?;
        let size = usize::try_from(height).ok()?.checked_mul(stride)?;
        let pixels = rest.get(..size)?;
        Some(Self {
            width,
            height,
            top_down,
            bit_count,
            layout,
            pixels,
            embedded_png: None,
        })
    }

    /// Bytes per row: each row is padded to a whole number of 32-bit words.
    fn stride(width: u32, bit_count: u16) -> Option<usize> {
        let bits = u64::from(width).checked_mul(u64::from(bit_count))?;
        usize::try_from(bits.div_ceil(32) * 4).ok()
    }

    /// The pixels as RGBA, top row first.
    fn to_rgba(&self) -> Option<Vec<u8>> {
        let width = usize::try_from(self.width).ok()?;
        let height = usize::try_from(self.height).ok()?;
        let stride = Self::stride(self.width, self.bit_count)?;
        let mut rgba = Vec::with_capacity(width.checked_mul(height)?.checked_mul(4)?);
        let mut any_alpha = false;
        for y in 0..height {
            let row_index = if self.top_down { y } else { height - 1 - y };
            let row = self
                .pixels
                .get(row_index * stride..(row_index + 1) * stride)?;
            for x in 0..width {
                let [r, g, b, a] = self.pixel(row, x)?;
                any_alpha |= a != 0;
                rgba.extend_from_slice(&[r, g, b, a]);
            }
        }
        // An alpha channel that is zero everywhere was never written: the bitmap is opaque.
        if !any_alpha {
            for pixel in rgba.chunks_exact_mut(4) {
                pixel[3] = 0xff;
            }
        }
        Some(rgba)
    }

    /// The pixel at column `x` of `row`, as RGBA.
    fn pixel(&self, row: &[u8], x: usize) -> Option<[u8; 4]> {
        match &self.layout {
            Layout::Palette(table) => {
                let bits = usize::from(self.bit_count);
                let bit = x * bits;
                let byte = *row.get(bit / 8)?;
                let index = (byte >> (8 - bits - bit % 8)) & (u8::MAX >> (8 - bits));
                let entry = table.get(usize::from(index) * 4..usize::from(index) * 4 + 3)?;
                Some([entry[2], entry[1], entry[0], 0xff])
            }
            Layout::Bgr => {
                let bgr = row.get(x * 3..x * 3 + 3)?;
                Some([bgr[2], bgr[1], bgr[0], 0xff])
            }
            Layout::Fields {
                red,
                green,
                blue,
                alpha,
            } => {
                let value = if self.bit_count == 16 {
                    u32::from(u16_at(row, x * 2)?)
                } else {
                    u32_at(row, x * 4)?
                };
                Some([
                    red.read(value).unwrap_or(0),
                    green.read(value).unwrap_or(0),
                    blue.read(value).unwrap_or(0),
                    alpha.and_then(|alpha| alpha.read(value)).unwrap_or(0xff),
                ])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_list_round_trips_through_hdrop() {
        let paths = vec![
            PathBuf::from(r"C:\Users\me\report.pdf"),
            PathBuf::from(r"D:\Fotos\été 2026.jpg"),
        ];
        let bytes = hdrop_from_paths(&paths);
        assert_eq!(&bytes[..4], &20_u32.to_le_bytes());
        assert_eq!(&bytes[16..20], &1_u32.to_le_bytes());
        assert!(bytes.ends_with(&[0, 0, 0, 0]));
        assert_eq!(paths_from_hdrop(&bytes), Some(paths));
    }

    #[test]
    fn an_ansi_hdrop_is_read() {
        let mut bytes = 20_u32.to_le_bytes().to_vec();
        bytes.extend_from_slice(&[0; 16]); // pt, fNC and fWide = 0
        bytes.extend_from_slice(b"C:\\a.txt\0C:\\b.txt\0\0");
        assert_eq!(
            paths_from_hdrop(&bytes),
            Some(vec![PathBuf::from(r"C:\a.txt"), PathBuf::from(r"C:\b.txt")])
        );
    }

    #[test]
    fn a_short_or_bad_hdrop_is_refused() {
        assert_eq!(paths_from_hdrop(&[0; 19]), None);
        let mut bytes = 400_u32.to_le_bytes().to_vec();
        bytes.extend_from_slice(&[0; 16]);
        assert_eq!(paths_from_hdrop(&bytes), None, "an offset past the end");
        let empty = hdrop_from_paths(&[]);
        assert_eq!(paths_from_hdrop(&empty), Some(Vec::new()));
    }

    /// Decodes `png` to (width, height, RGBA pixels).
    fn decode(png: &[u8]) -> (u32, u32, Vec<u8>) {
        let mut decoder = png::Decoder::new(Cursor::new(png));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().expect("a PNG");
        let mut pixels = vec![0; reader.output_buffer_size().expect("a size")];
        let info = reader.next_frame(&mut pixels).expect("a frame");
        assert_eq!(info.color_type, png::ColorType::Rgba);
        pixels.truncate(info.buffer_size());
        (info.width, info.height, pixels)
    }

    /// A `BITMAPINFOHEADER` for `width` by `height` (negative: top-down).
    fn info_header(width: i32, height: i32, bit_count: u16, compression: u32) -> Vec<u8> {
        let mut header = Vec::new();
        header.extend_from_slice(&40u32.to_le_bytes());
        header.extend_from_slice(&width.to_le_bytes());
        header.extend_from_slice(&height.to_le_bytes());
        header.extend_from_slice(&1u16.to_le_bytes());
        header.extend_from_slice(&bit_count.to_le_bytes());
        header.extend_from_slice(&compression.to_le_bytes());
        header.extend_from_slice(&[0; 20]);
        header
    }

    #[test]
    fn text_round_trips_through_utf16_and_stops_at_the_nul() {
        let text = "héllo, 世界 🖱";
        let mut bytes = text_to_utf16(text);
        assert_eq!(&bytes[bytes.len() - 2..], [0, 0]);
        bytes.extend_from_slice(&text_to_utf16("left over"));
        assert_eq!(text_from_utf16(&bytes), text);
        assert_eq!(text_from_utf16(&[]), "");
        assert_eq!(text_from_utf16(&[b'a', 0, b'b']), "a");
    }

    #[test]
    fn a_png_round_trips_through_a_dib() {
        // 3 by 2, top row first: red, green, blue; then half-transparent white, clear, black.
        let rgba = [
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, //
            255, 255, 255, 128, 0, 0, 0, 0, 0, 0, 0, 255,
        ];
        let png = encode_rgba(3, 2, &rgba).expect("encodes");
        let dib = png_to_dib(&png).expect("converts");
        assert_eq!(dib.len(), V5_HEADER_SIZE + 3 * 2 * 4);
        // Bottom-up: the first pixel stored is the bottom-left one, as blue, green, red, alpha.
        assert_eq!(
            dib[V5_HEADER_SIZE..V5_HEADER_SIZE + 4],
            [255, 255, 255, 128]
        );
        let back = dib_to_png(&dib).expect("converts back");
        assert_eq!(decode(&back), (3, 2, rgba.to_vec()));
    }

    #[test]
    fn a_grey_png_becomes_an_opaque_dib() {
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, 2, 1);
        encoder.set_color(png::ColorType::Grayscale);
        let mut writer = encoder.write_header().expect("a header");
        writer.write_image_data(&[0, 200]).expect("pixels");
        writer.finish().expect("finishes");
        let back = dib_to_png(&png_to_dib(&png).expect("converts")).expect("converts back");
        assert_eq!(decode(&back).2, [0, 0, 0, 255, 200, 200, 200, 255]);
    }

    #[test]
    fn a_24_bit_bottom_up_dib_with_row_padding_converts() {
        let mut dib = info_header(1, 2, 24, BI_RGB);
        // Bottom row first: blue; then the top row: red. Each row pads 3 bytes to 4.
        dib.extend_from_slice(&[255, 0, 0, 0, 0, 0, 255, 0]);
        let (width, height, rgba) = decode(&dib_to_png(&dib).expect("converts"));
        assert_eq!((width, height), (1, 2));
        assert_eq!(rgba, [255, 0, 0, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn a_32_bit_dib_with_no_alpha_written_is_opaque() {
        let mut dib = info_header(2, -1, 32, BI_RGB);
        dib.extend_from_slice(&[1, 2, 3, 0, 4, 5, 6, 0]);
        let rgba = decode(&dib_to_png(&dib).expect("converts")).2;
        assert_eq!(rgba, [3, 2, 1, 255, 6, 5, 4, 255]);
    }

    #[test]
    fn a_32_bit_dib_keeps_alpha_once_any_is_written() {
        let mut dib = info_header(2, -1, 32, BI_RGB);
        dib.extend_from_slice(&[1, 2, 3, 0, 4, 5, 6, 77]);
        let rgba = decode(&dib_to_png(&dib).expect("converts")).2;
        assert_eq!(rgba, [3, 2, 1, 0, 6, 5, 4, 77]);
    }

    #[test]
    fn bit_field_masks_after_a_plain_header_are_read() {
        // 16-bit 5-6-5: masks follow the 40-byte header.
        let mut dib = info_header(1, 1, 16, BI_BITFIELDS);
        for mask in [0xf800u32, 0x07e0, 0x001f] {
            dib.extend_from_slice(&mask.to_le_bytes());
        }
        dib.extend_from_slice(&0xf800u16.to_le_bytes());
        dib.extend_from_slice(&[0, 0]);
        assert_eq!(
            decode(&dib_to_png(&dib).expect("converts")).2,
            [255, 0, 0, 255]
        );
    }

    #[test]
    fn a_default_16_bit_dib_is_5_5_5() {
        let mut dib = info_header(1, 1, 16, BI_RGB);
        dib.extend_from_slice(&0x03e0u16.to_le_bytes());
        dib.extend_from_slice(&[0, 0]);
        assert_eq!(
            decode(&dib_to_png(&dib).expect("converts")).2,
            [0, 255, 0, 255]
        );
    }

    #[test]
    fn a_palette_dib_converts() {
        let mut dib = info_header(9, 1, 1, BI_RGB);
        // Two colours: black, then white.
        dib.extend_from_slice(&[0, 0, 0, 0, 255, 255, 255, 0]);
        // 1 0 0 0 0 0 0 1 | 1, then padding to 4 bytes.
        dib.extend_from_slice(&[0b1000_0001, 0b1000_0000, 0, 0]);
        let rgba = decode(&dib_to_png(&dib).expect("converts")).2;
        let white = [255, 255, 255, 255];
        let black = [0, 0, 0, 255];
        let expected: Vec<u8> = [
            white, black, black, black, black, black, black, white, white,
        ]
        .concat();
        assert_eq!(rgba, expected);

        let mut dib = info_header(2, 1, 8, BI_RGB);
        dib[32..36].copy_from_slice(&3u32.to_le_bytes()); // 3 colours used
        dib.extend_from_slice(&[0, 0, 0, 0, 0, 0, 255, 0, 0, 255, 0, 0]);
        dib.extend_from_slice(&[2, 1, 0, 0]);
        assert_eq!(
            decode(&dib_to_png(&dib).expect("converts")).2,
            [0, 255, 0, 255, 255, 0, 0, 255]
        );
    }

    #[test]
    fn a_dib_wrapping_a_png_hands_the_png_on() {
        let png = encode_rgba(1, 1, &[1, 2, 3, 4]).expect("encodes");
        let mut dib = info_header(1, 1, 0, BI_PNG);
        dib.extend_from_slice(&png);
        assert_eq!(dib_to_png(&dib), Some(png));
    }

    #[test]
    fn malformed_and_oversized_dibs_are_refused() {
        assert_eq!(dib_to_png(&[]), None);
        assert_eq!(
            dib_to_png(&info_header(1, 1, 24, BI_RGB)),
            None,
            "no pixels"
        );
        assert_eq!(dib_to_png(&info_header(0, 1, 24, BI_RGB)), None, "no width");
        assert_eq!(
            dib_to_png(&info_header(1, 0, 24, BI_RGB)),
            None,
            "no height"
        );
        assert_eq!(
            dib_to_png(&info_header(1, 1, 24, 1)),
            None,
            "run-length encoded"
        );
        assert_eq!(
            dib_to_png(&info_header(1, 1, 7, BI_RGB)),
            None,
            "7 bits per pixel"
        );
        let mut huge = info_header(65_536, 65_536, 1, BI_RGB);
        huge.extend_from_slice(&[0; 8]);
        assert_eq!(dib_to_png(&huge), None, "over the pixel cap");
        let mut short_header = 39u32.to_le_bytes().to_vec();
        short_header.extend_from_slice(&[0; 64]);
        assert_eq!(dib_to_png(&short_header), None);
    }

    #[test]
    fn a_png_that_is_not_one_is_refused() {
        assert!(png_to_dib(b"not a png").is_err());
        assert!(is_png(&encode_rgba(1, 1, &[0; 4]).expect("encodes")));
        assert!(!is_png(b"GIF89a"));
    }
}
