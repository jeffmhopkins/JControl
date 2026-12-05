//! The MIME types JControl reads and offers on the Wayland clipboard, and the conversions
//! between their bytes and a [`ClipboardContent`].

use jc_core::platform::ClipboardContent;

/// The text types, best first. Each is read and written as UTF-8, as `wl-clipboard` and GTK
/// do: `UTF8_STRING`, `STRING` and `TEXT` are the names X apps under Xwayland use.
pub const TEXT: &[&str] = &[
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];

/// The image type.
pub const PNG: &str = "image/png";

/// The first bytes of every PNG file.
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The types to offer for `content`, best first.
pub fn offered(content: &ClipboardContent) -> &'static [&'static str] {
    match content {
        ClipboardContent::Text(_) => TEXT,
        ClipboardContent::Png(_) => &[PNG],
    }
}

/// The bytes of `content` for an app that asked for `mime`, or `None` when `content` is not
/// offered as `mime`.
pub fn bytes_for(content: &ClipboardContent, mime: &str) -> Option<Vec<u8>> {
    let wanted = normalize(mime);
    offered(content)
        .iter()
        .any(|offer| normalize(offer) == wanted)
        .then(|| match content {
            ClipboardContent::Text(text) => text.as_bytes().to_vec(),
            ClipboardContent::Png(png) => png.clone(),
        })
}

/// The types to try reading, in order, from what the clipboard `offers`: text first, since an
/// app that copies text often adds a picture of it, then a PNG. Each is spelled as offered.
/// With `None`, when no app has said what it offers yet, the best text type, then PNG.
pub fn to_read(offers: Option<&[String]>) -> Vec<String> {
    let Some(offers) = offers else {
        return vec![TEXT[0].to_owned(), PNG.to_owned()];
    };
    let find = |wanted: &str| {
        let wanted = normalize(wanted);
        offers.iter().find(|offer| normalize(offer) == wanted)
    };
    let text = TEXT.iter().find_map(|mime| find(mime));
    text.into_iter().chain(find(PNG)).cloned().collect()
}

/// `bytes` read as `mime`, or `None` when they aren't what the type says, such as an image
/// that is not a PNG.
pub fn decode(mime: &str, mut bytes: Vec<u8>) -> Option<ClipboardContent> {
    if normalize(mime) == PNG {
        return bytes
            .starts_with(PNG_SIGNATURE)
            .then_some(ClipboardContent::Png(bytes));
    }
    // Some X apps end their text with a NUL.
    while bytes.last() == Some(&0) {
        bytes.pop();
    }
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    };
    Some(ClipboardContent::Text(text))
}

/// `mime` lowercased and without spaces, so `text/plain; charset=UTF-8` matches.
fn normalize(mime: &str) -> String {
    mime.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|&s| s.to_owned()).collect()
    }

    #[test]
    fn text_is_read_before_an_image_and_spelled_as_offered() {
        let offers = strings(&["image/png", "text/plain; charset=UTF-8", "text/html"]);
        assert_eq!(
            to_read(Some(&offers)),
            strings(&["text/plain; charset=UTF-8", "image/png"])
        );
    }

    #[test]
    fn an_x_app_s_text_type_is_read() {
        let offers = strings(&["TARGETS", "STRING", "UTF8_STRING"]);
        assert_eq!(to_read(Some(&offers)), strings(&["UTF8_STRING"]));
    }

    #[test]
    fn nothing_jcontrol_shares_means_nothing_to_read() {
        let offers = strings(&["text/uri-list", "image/jpeg"]);
        assert!(to_read(Some(&offers)).is_empty());
    }

    #[test]
    fn unknown_offers_try_text_then_png() {
        assert_eq!(to_read(None), strings(&[TEXT[0], PNG]));
    }

    #[test]
    fn text_is_offered_under_every_text_type_and_answered_as_utf8() {
        let content = ClipboardContent::Text("héllo".to_owned());
        assert_eq!(offered(&content), TEXT);
        for mime in TEXT {
            assert_eq!(bytes_for(&content, mime), Some("héllo".as_bytes().to_vec()));
        }
        assert_eq!(
            bytes_for(&content, "text/plain;charset=UTF-8"),
            Some("héllo".as_bytes().to_vec())
        );
        assert_eq!(bytes_for(&content, PNG), None);
    }

    #[test]
    fn an_image_is_offered_only_as_png() {
        let content = ClipboardContent::Png(PNG_SIGNATURE.to_vec());
        assert_eq!(offered(&content), &[PNG]);
        assert_eq!(bytes_for(&content, PNG), Some(PNG_SIGNATURE.to_vec()));
        assert_eq!(bytes_for(&content, "text/plain"), None);
    }

    #[test]
    fn text_decodes_without_trailing_nuls_and_survives_bad_utf8() {
        assert_eq!(
            decode("UTF8_STRING", b"hi\0\0".to_vec()),
            Some(ClipboardContent::Text("hi".to_owned()))
        );
        assert_eq!(
            decode("text/plain", vec![b'a', 0xFF, b'b']),
            Some(ClipboardContent::Text("a\u{FFFD}b".to_owned()))
        );
    }

    #[test]
    fn only_real_png_bytes_decode_as_an_image() {
        let mut png = PNG_SIGNATURE.to_vec();
        png.extend_from_slice(b"rest");
        assert_eq!(
            decode("image/png", png.clone()),
            Some(ClipboardContent::Png(png))
        );
        assert_eq!(decode("image/png", b"GIF89a".to_vec()), None);
    }
}
