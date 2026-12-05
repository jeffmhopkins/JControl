//! The selection targets JControl reads and offers on the X11 clipboard, and the conversions
//! between their bytes and a [`ClipboardContent`].
//!
//! Targets are named here by their X11 names; [`super::Atoms`] turns them into atoms.

use jc_core::platform::ClipboardContent;

/// A target JControl converts content to or from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// `UTF8_STRING`: text as UTF-8.
    Utf8String,
    /// `text/plain;charset=utf-8`: text as UTF-8.
    TextPlainUtf8,
    /// `text/plain`: text, read and written as UTF-8 as GTK and Qt do.
    TextPlain,
    /// `STRING`: text as ISO Latin-1 (ICCCM).
    String,
    /// `TEXT`: text in whatever encoding the owner picks; answered as `UTF8_STRING`.
    Text,
    /// `image/png`.
    Png,
}

/// The text targets, best first: the order a read tries them in.
pub const TEXT: [Target; 5] = [
    Target::Utf8String,
    Target::TextPlainUtf8,
    Target::TextPlain,
    Target::String,
    Target::Text,
];

/// The first bytes of every PNG file.
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The targets to offer for `content`, best first.
pub const fn offered(content: &ClipboardContent) -> &'static [Target] {
    match content {
        ClipboardContent::Text(_) => &TEXT,
        ClipboardContent::Png(_) => &[Target::Png],
    }
}

/// The bytes of `content` for a paste that asked for `target`, or `None` when `content` is
/// not offered as `target`.
pub fn encode(content: &ClipboardContent, target: Target) -> Option<Vec<u8>> {
    if !offered(content).contains(&target) {
        return None;
    }
    Some(match content {
        ClipboardContent::Text(text) if target == Target::String => latin1(text),
        ClipboardContent::Text(text) => text.as_bytes().to_vec(),
        ClipboardContent::Png(png) => png.clone(),
    })
}

/// The targets to try reading, in order, from what the owner `offers`: the best text target
/// first, since an app that copies text often adds a picture of it, then a PNG. With `None`,
/// when the owner didn't answer `TARGETS`, `UTF8_STRING` then `STRING`, which every text
/// owner answers.
pub fn to_read(offers: Option<&[Target]>) -> Vec<Target> {
    let Some(offers) = offers else {
        return vec![Target::Utf8String, Target::String];
    };
    let text = TEXT.into_iter().find(|target| offers.contains(target));
    let png = offers.contains(&Target::Png).then_some(Target::Png);
    text.into_iter().chain(png).collect()
}

/// `bytes` read as `target`, or `None` when they aren't what it says, such as an image that
/// is not a PNG.
pub fn decode(target: Target, mut bytes: Vec<u8>) -> Option<ClipboardContent> {
    if target == Target::Png {
        return bytes
            .starts_with(PNG_SIGNATURE)
            .then_some(ClipboardContent::Png(bytes));
    }
    // Some X apps end their text with a NUL.
    while bytes.last() == Some(&0) {
        bytes.pop();
    }
    let text = match target {
        Target::String => bytes.iter().map(|&byte| char::from(byte)).collect(),
        _ => match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
        },
    };
    Some(ClipboardContent::Text(text))
}

/// `text` in ISO Latin-1, each character outside it as `?`.
fn latin1(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png() -> Vec<u8> {
        let mut bytes = PNG_SIGNATURE.to_vec();
        bytes.extend_from_slice(b"IHDR");
        bytes
    }

    #[test]
    fn text_is_offered_under_every_text_target_and_a_png_only_as_png() {
        let text = ClipboardContent::Text(String::from("hé"));
        for target in TEXT {
            assert!(encode(&text, target).is_some(), "{target:?}");
        }
        assert_eq!(encode(&text, Target::Png), None);
        let image = ClipboardContent::Png(png());
        assert_eq!(encode(&image, Target::Png), Some(png()));
        assert_eq!(encode(&image, Target::Utf8String), None);
    }

    #[test]
    fn string_is_latin1_both_ways_and_the_rest_is_utf8() {
        let text = ClipboardContent::Text(String::from("café ✓"));
        assert_eq!(encode(&text, Target::String), Some(b"caf\xe9 ?".to_vec()));
        assert_eq!(
            encode(&text, Target::Utf8String),
            Some("café ✓".as_bytes().to_vec())
        );
        assert_eq!(
            decode(Target::String, b"caf\xe9".to_vec()),
            Some(ClipboardContent::Text(String::from("café")))
        );
        assert_eq!(
            decode(Target::Utf8String, "café".as_bytes().to_vec()),
            Some(ClipboardContent::Text(String::from("café")))
        );
    }

    #[test]
    fn text_comes_first_then_png() {
        let offers = [Target::Png, Target::String, Target::Utf8String];
        assert_eq!(
            to_read(Some(&offers)),
            vec![Target::Utf8String, Target::Png]
        );
        assert_eq!(to_read(Some(&[Target::Png])), vec![Target::Png]);
        assert_eq!(to_read(Some(&[])), Vec::new());
        assert_eq!(to_read(None), vec![Target::Utf8String, Target::String]);
    }

    #[test]
    fn a_png_must_be_one_and_trailing_nuls_are_dropped() {
        assert_eq!(decode(Target::Png, b"GIF89a".to_vec()), None);
        assert_eq!(
            decode(Target::Png, png()),
            Some(ClipboardContent::Png(png()))
        );
        assert_eq!(
            decode(Target::Text, b"hi\0\0".to_vec()),
            Some(ClipboardContent::Text(String::from("hi")))
        );
        assert_eq!(
            decode(Target::TextPlain, b"a\xffb".to_vec()),
            Some(ClipboardContent::Text(String::from("a\u{fffd}b")))
        );
    }
}
