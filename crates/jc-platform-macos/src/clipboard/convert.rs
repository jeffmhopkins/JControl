//! Conversions between the pasteboard's macOS forms and [`ClipboardContent`]'s: TIFF images
//! to PNG, and `public.file-url` strings to and from paths. Pure Rust, no OS calls, so every
//! case is unit-tested on every OS.
//!
//! [`ClipboardContent`]: jc_core::platform::ClipboardContent

use std::io::Cursor;
use std::path::{Path, PathBuf};

use tiff::ColorType;
use tiff::decoder::{Decoder, DecodingResult};
use tiff::tags::Tag;

/// The largest image, in pixels, converted from a TIFF: 8K by 4K, as on Windows. Bigger
/// images are left unshared rather than allocated.
const MAX_PIXELS: u64 = 8192 * 4096;

/// The PNG file signature.
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

/// The `ExtraSamples` value for associated (premultiplied) alpha.
const ASSOCIATED_ALPHA: u16 = 1;

/// The start of a file reference URL (`file:///.file/id=…`), which names a file by its
/// volume and inode rather than its path. Only Foundation can turn one into a path.
const FILE_REFERENCE_PATH: &str = "/.file/id=";

/// Whether `bytes` starts with the PNG signature.
#[must_use]
pub fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(&PNG_SIGNATURE)
}

/// The first image of a TIFF file as PNG bytes, or `None` when it can't be read: a malformed
/// file, a compression this build doesn't decode (it reads uncompressed, PackBits, LZW and
/// Deflate, which is what macOS writes), a colour model other than grey or RGB with or
/// without alpha, a depth other than 8 or 16 bits, or more than [`MAX_PIXELS`] pixels.
/// Premultiplied alpha, which AppKit often writes, is undone, since PNG's alpha is straight.
#[must_use]
pub fn tiff_to_png(tiff: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = Decoder::new(Cursor::new(tiff)).ok()?;
    let (width, height) = decoder.dimensions().ok()?;
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > MAX_PIXELS {
        return None;
    }
    let channels = match decoder.colortype().ok()? {
        ColorType::Gray(8 | 16) => 1,
        ColorType::GrayA(8 | 16) => 2,
        ColorType::RGB(8 | 16) => 3,
        ColorType::RGBA(8 | 16) => 4,
        _ => return None,
    };
    let premultiplied = channels % 2 == 0
        && decoder
            .find_tag(Tag::ExtraSamples)
            .ok()
            .flatten()
            .and_then(|value| value.into_u16_vec().ok())
            .and_then(|extra| extra.first().copied())
            == Some(ASSOCIATED_ALPHA);
    let samples = match decoder.read_image().ok()? {
        DecodingResult::U8(samples) => samples,
        // The high byte of each 16-bit sample: PNG out is 8 bits a channel.
        DecodingResult::U16(samples) => samples
            .iter()
            .map(|sample| sample.to_be_bytes()[0])
            .collect(),
        _ => return None,
    };
    let pixels = usize::try_from(pixels).ok()?;
    if samples.len() < pixels.checked_mul(channels)? {
        return None;
    }
    let mut rgba = Vec::with_capacity(pixels.checked_mul(4)?);
    for pixel in samples.chunks_exact(channels).take(pixels) {
        let straight = match *pixel {
            [grey] => [grey, grey, grey, u8::MAX],
            [grey, alpha] => [grey, grey, grey, alpha],
            [red, green, blue] => [red, green, blue, u8::MAX],
            [red, green, blue, alpha] => [red, green, blue, alpha],
            _ => return None,
        };
        rgba.extend_from_slice(&if premultiplied {
            unpremultiply(straight)
        } else {
            straight
        });
    }
    encode_rgba(width, height, &rgba)
}

/// A premultiplied RGBA pixel with its colour divided back out of its alpha, rounded.
fn unpremultiply([red, green, blue, alpha]: [u8; 4]) -> [u8; 4] {
    if alpha == 0 {
        return [0; 4];
    }
    let divide = |channel: u8| {
        let straight = (u32::from(channel) * 255 + u32::from(alpha) / 2) / u32::from(alpha);
        u8::try_from(straight).unwrap_or(u8::MAX)
    };
    [divide(red), divide(green), divide(blue), alpha]
}

/// `rgba` (`width` by `height`, 8 bits per channel, top row first) as PNG bytes.
fn encode_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(rgba).ok()?;
    writer.finish().ok()?;
    Some(png)
}

/// The `file://` URL of `path`, as the pasteboard's `public.file-url` holds it: no host,
/// every byte outside the URL path's safe set percent-encoded, as Foundation's
/// `fileURLWithPath:` writes it. `None` for a relative path or one that isn't UTF-8, which
/// no macOS file system gives.
#[must_use]
pub fn file_url_of(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    if !path.starts_with('/') {
        return None;
    }
    let mut url = String::from("file://");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/!$&'()*+,;=:@".contains(&byte) {
            url.push(char::from(byte));
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    Some(url)
}

/// The local path a `file://` URL names, or `None` when it isn't one: another scheme, a
/// host other than none or `localhost`, a broken percent escape, a path that isn't UTF-8,
/// or a file reference URL ([`is_file_reference_url`]), which only Foundation can resolve.
/// A folder's trailing slash is dropped.
#[must_use]
pub fn path_of_file_url(url: &str) -> Option<PathBuf> {
    let scheme = url.get(..7)?;
    if !scheme.eq_ignore_ascii_case("file://") {
        return None;
    }
    let rest = &url[7..];
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (host, encoded) = rest.split_at(rest.find('/')?);
    if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) {
        return None;
    }
    let path = String::from_utf8(percent_decode(encoded)?).ok()?;
    if path.starts_with(FILE_REFERENCE_PATH) {
        return None;
    }
    let path = match path.strip_suffix('/') {
        Some(trimmed) if !trimmed.is_empty() => trimmed,
        _ => &path,
    };
    Some(PathBuf::from(path))
}

/// Whether `url` is a file reference URL, `file:///.file/id=…`, which some apps put on the
/// pasteboard in place of a path.
#[must_use]
pub fn is_file_reference_url(url: &str) -> bool {
    url.get(..7)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file://"))
        && url[7..]
            .strip_prefix("localhost")
            .unwrap_or(&url[7..])
            .starts_with(FILE_REFERENCE_PATH)
}

/// `encoded` with each `%XX` escape turned into its byte, or `None` for a broken escape.
fn percent_decode(encoded: &str) -> Option<Vec<u8>> {
    let bytes = encoded.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%' {
            let hex = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            decoded.push(byte);
            index += 1;
        }
    }
    Some(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    use tiff::encoder::{TiffEncoder, colortype};
    use tiff::tags::ExtraSamples;

    /// A PNG's size and its pixels as 8-bit RGBA.
    fn decode(png: &[u8]) -> (u32, u32, Vec<u8>) {
        let mut reader = png::Decoder::new(Cursor::new(png))
            .read_info()
            .expect("a PNG header");
        let mut pixels = vec![0; reader.output_buffer_size().expect("a size")];
        let info = reader.next_frame(&mut pixels).expect("a frame");
        assert_eq!(info.color_type, png::ColorType::Rgba);
        pixels.truncate(info.buffer_size());
        (info.width, info.height, pixels)
    }

    /// A TIFF of one `C` image.
    fn tiff<C: colortype::ColorType>(width: u32, height: u32, data: &[C::Inner]) -> Vec<u8>
    where
        [C::Inner]: tiff::encoder::TiffValue,
    {
        let mut bytes = Cursor::new(Vec::new());
        TiffEncoder::new(&mut bytes)
            .expect("an encoder")
            .write_image::<C>(width, height, data)
            .expect("writes");
        bytes.into_inner()
    }

    #[test]
    fn an_rgb_tiff_becomes_an_opaque_png() {
        let png =
            tiff_to_png(&tiff::<colortype::RGB8>(2, 1, &[255, 0, 0, 0, 0, 255])).expect("converts");
        assert!(is_png(&png));
        assert_eq!(decode(&png), (2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]));
    }

    #[test]
    fn an_rgba_tiff_keeps_its_straight_alpha() {
        let png = tiff_to_png(&tiff::<colortype::RGBA8>(
            1,
            2,
            &[10, 20, 30, 40, 1, 2, 3, 0],
        ))
        .expect("converts");
        assert_eq!(decode(&png), (1, 2, vec![10, 20, 30, 40, 1, 2, 3, 0]));
    }

    #[test]
    fn premultiplied_alpha_is_undone() {
        let mut bytes = Cursor::new(Vec::new());
        let mut encoder = TiffEncoder::new(&mut bytes).expect("an encoder");
        let mut image = encoder
            .new_image::<colortype::RGB8>(2, 1)
            .expect("an image");
        image
            .extra_samples(&[ExtraSamples::AssociatedAlpha])
            .expect("an alpha sample");
        // Half-transparent red, premultiplied to 128; then a fully transparent pixel.
        image
            .write_data(&[128, 0, 0, 128, 0, 0, 0, 0])
            .expect("writes");
        let png = tiff_to_png(&bytes.into_inner()).expect("converts");
        assert_eq!(decode(&png).2, [255, 0, 0, 128, 0, 0, 0, 0]);
    }

    #[test]
    fn grey_and_16_bit_tiffs_convert() {
        let grey = tiff_to_png(&tiff::<colortype::Gray8>(2, 1, &[0, 200])).expect("converts");
        assert_eq!(decode(&grey).2, [0, 0, 0, 255, 200, 200, 200, 255]);
        let deep = tiff_to_png(&tiff::<colortype::RGBA16>(
            1,
            1,
            &[0xFFFF, 0x8000, 0x00FF, 0xFFFF],
        ))
        .expect("converts");
        assert_eq!(decode(&deep).2, [255, 128, 0, 255]);
    }

    #[test]
    fn what_is_not_a_tiff_is_left_unshared() {
        assert_eq!(tiff_to_png(b""), None);
        assert_eq!(tiff_to_png(b"II*\0 not really"), None);
        assert_eq!(tiff_to_png(&PNG_SIGNATURE), None);
    }

    #[test]
    fn a_cmyk_tiff_is_left_unshared() {
        assert_eq!(
            tiff_to_png(&tiff::<colortype::CMYK8>(1, 1, &[0, 0, 0, 0])),
            None
        );
    }

    #[test]
    fn png_is_recognised_by_its_signature() {
        assert!(is_png(&PNG_SIGNATURE));
        assert!(!is_png(b"II*\0"));
        assert!(!is_png(b""));
    }

    #[test]
    fn a_path_becomes_a_file_url_with_its_unsafe_bytes_escaped() {
        assert_eq!(
            file_url_of(Path::new("/Users/me/Downloads/JControl/a b#1%.txt")).as_deref(),
            Some("file:///Users/me/Downloads/JControl/a%20b%231%25.txt")
        );
        assert_eq!(
            file_url_of(Path::new("/tmp/café?.png")).as_deref(),
            Some("file:///tmp/caf%C3%A9%3F.png")
        );
        assert_eq!(file_url_of(Path::new("relative/file")), None);
    }

    #[test]
    fn a_file_url_becomes_its_path() {
        assert_eq!(
            path_of_file_url("file:///Users/me/a%20b%231%25.txt"),
            Some(PathBuf::from("/Users/me/a b#1%.txt"))
        );
        assert_eq!(
            path_of_file_url("FILE://localhost/tmp/caf%C3%A9.png"),
            Some(PathBuf::from("/tmp/café.png"))
        );
        assert_eq!(
            path_of_file_url("file:///Users/me/Folder/"),
            Some(PathBuf::from("/Users/me/Folder"))
        );
        assert_eq!(path_of_file_url("file:///"), Some(PathBuf::from("/")));
    }

    #[test]
    fn paths_round_trip_through_file_urls() {
        for path in ["/a", "/Users/me/Ünïcode/日本.txt", "/x/100% (copy)+;=@.txt"] {
            let url = file_url_of(Path::new(path)).expect("a URL");
            assert_eq!(path_of_file_url(&url), Some(PathBuf::from(path)), "{url}");
        }
    }

    #[test]
    fn what_is_not_a_local_file_url_has_no_path() {
        assert_eq!(path_of_file_url("https://example.com/a"), None);
        assert_eq!(path_of_file_url("file://server/share/a"), None);
        assert_eq!(path_of_file_url("file:///bad%2"), None);
        assert_eq!(path_of_file_url("file:///bad%zz"), None);
        assert_eq!(path_of_file_url("file:///not-utf8-%FF"), None);
        assert_eq!(path_of_file_url("file:"), None);
        assert_eq!(path_of_file_url(""), None);
    }

    #[test]
    fn file_reference_urls_are_told_apart() {
        let reference = "file:///.file/id=6571367.2773272/";
        assert!(is_file_reference_url(reference));
        assert!(is_file_reference_url("file://localhost/.file/id=1.2"));
        assert_eq!(path_of_file_url(reference), None);
        assert!(!is_file_reference_url("file:///Users/me/a.txt"));
        assert!(!is_file_reference_url("https:///.file/id=1"));
    }
}
