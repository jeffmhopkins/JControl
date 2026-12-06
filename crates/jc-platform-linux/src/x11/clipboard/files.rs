//! Copied files on the Linux clipboard (ADR-0020), shared by the X11 and Wayland clipboards:
//! `text/uri-list` (RFC 2483), which file managers and most apps read, and GNOME's
//! `x-special/gnome-copied-files`, which Nautilus reads to paste a copy. Pure byte
//! conversions, so every case is unit-tested.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};

/// The MIME type of a list of URIs.
pub(crate) const URI_LIST: &str = "text/uri-list";

/// GNOME's copied-files type: `copy` or `cut` on the first line, then one URI per line.
pub(crate) const GNOME_COPIED_FILES: &str = "x-special/gnome-copied-files";

/// The types JControl offers copied files under, best first.
pub(crate) const OFFERED: &[&str] = &[GNOME_COPIED_FILES, URI_LIST];

/// `paths` as a `text/uri-list`: one `file://` URI per line, each line ended by CRLF.
pub(crate) fn uri_list(paths: &[PathBuf]) -> Vec<u8> {
    let mut out = Vec::new();
    for path in paths {
        out.extend_from_slice(&uri(path));
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// `paths` as `x-special/gnome-copied-files`, marked to be copied, never moved.
pub(crate) fn gnome_copied_files(paths: &[PathBuf]) -> Vec<u8> {
    let mut out = b"copy".to_vec();
    for path in paths {
        out.push(b'\n');
        out.extend_from_slice(&uri(path));
    }
    out
}

/// The bytes for `paths` as the type `mime`, or `None` for a type they aren't offered as.
pub(crate) fn bytes_for(paths: &[PathBuf], mime: &str) -> Option<Vec<u8>> {
    if mime.eq_ignore_ascii_case(URI_LIST) {
        Some(uri_list(paths))
    } else if mime.eq_ignore_ascii_case(GNOME_COPIED_FILES) {
        Some(gnome_copied_files(paths))
    } else {
        None
    }
}

/// The local files a list read as `mime` names, in order, or `None` for a type that isn't a
/// file list. Comment lines, URIs that aren't `file:`, and files on another host are left
/// out; GNOME's first line (`copy` or `cut`) is skipped.
pub(crate) fn parse(mime: &str, bytes: &[u8]) -> Option<Vec<PathBuf>> {
    let gnome = mime.eq_ignore_ascii_case(GNOME_COPIED_FILES);
    if !gnome && !mime.eq_ignore_ascii_case(URI_LIST) {
        return None;
    }
    let lines = bytes
        .split(|&byte| byte == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .skip(usize::from(gnome));
    Some(
        lines
            .filter(|line| !line.is_empty() && !line.starts_with(b"#"))
            .filter_map(file_path)
            .collect(),
    )
}

/// The `file://` URI of `path`, with every byte outside RFC 3986's unreserved set and `/`
/// percent-encoded.
fn uri(path: &Path) -> Vec<u8> {
    let mut out = b"file://".to_vec();
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            out.push(byte);
        } else {
            out.extend_from_slice(format!("%{byte:02X}").as_bytes());
        }
    }
    out
}

/// The path of one `file:` URI on this host, or `None`.
fn file_path(uri: &[u8]) -> Option<PathBuf> {
    let head = uri.get(..5)?;
    if !head.eq_ignore_ascii_case(b"file:") {
        return None;
    }
    let rest = uri.get(5..)?;
    let path = match rest.strip_prefix(b"//") {
        // `file://host/path`: only an empty host or `localhost` is this PC.
        Some(authority_and_path) => {
            let slash = authority_and_path.iter().position(|&byte| byte == b'/')?;
            let (host, path) = authority_and_path.split_at(slash);
            if !host.is_empty() && !host.eq_ignore_ascii_case(b"localhost") {
                return None;
            }
            path
        }
        // `file:/path`, as some apps write it.
        None if rest.starts_with(b"/") => rest,
        None => return None,
    };
    let path = percent_decode(path)?;
    (!path.is_empty()).then(|| PathBuf::from(OsString::from_vec(path)))
}

/// `bytes` with each `%XX` turned into its byte, or `None` for a broken escape.
fn percent_decode(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == b'%' {
            let (hex, tail) = tail.split_at_checked(2)?;
            let high = char::from(*hex.first()?).to_digit(16)?;
            let low = char::from(*hex.get(1)?).to_digit(16)?;
            out.push(u8::try_from(high * 16 + low).ok()?);
            rest = tail;
        } else {
            out.push(byte);
            rest = tail;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> Vec<PathBuf> {
        vec![
            PathBuf::from("/home/me/Downloads/JControl/report.pdf"),
            PathBuf::from("/home/me/Été 2026/photo #1.jpg"),
        ]
    }

    #[test]
    fn a_uri_list_round_trips() {
        let list = uri_list(&paths());
        assert_eq!(
            list,
            b"file:///home/me/Downloads/JControl/report.pdf\r\n\
              file:///home/me/%C3%89t%C3%A9%202026/photo%20%231.jpg\r\n"
                .to_vec()
        );
        assert_eq!(parse(URI_LIST, &list), Some(paths()));
    }

    #[test]
    fn gnome_s_list_says_copy_and_round_trips() {
        let list = gnome_copied_files(&paths());
        assert!(list.starts_with(b"copy\nfile:///home/me/"));
        assert_eq!(parse(GNOME_COPIED_FILES, &list), Some(paths()));
        // Nautilus's cut reads the same; JControl never moves the files.
        assert_eq!(
            parse(GNOME_COPIED_FILES, b"cut\nfile:///tmp/a"),
            Some(vec![PathBuf::from("/tmp/a")])
        );
    }

    #[test]
    fn comments_other_hosts_and_other_schemes_are_left_out() {
        let list = b"# a comment\r\nfile://localhost/tmp/a\r\nfile://elsewhere/tmp/b\r\n\
                     https://example.com/c\r\nfile:/tmp/d\r\nfile:///tmp/bad%zz\r\n";
        assert_eq!(
            parse(URI_LIST, list),
            Some(vec![PathBuf::from("/tmp/a"), PathBuf::from("/tmp/d")])
        );
    }

    #[test]
    fn only_file_list_types_are_parsed_or_answered() {
        assert_eq!(parse("text/plain", b"file:///tmp/a"), None);
        assert_eq!(bytes_for(&paths(), "text/plain"), None);
        assert_eq!(bytes_for(&paths(), URI_LIST), Some(uri_list(&paths())));
        assert_eq!(
            bytes_for(&paths(), GNOME_COPIED_FILES),
            Some(gnome_copied_files(&paths()))
        );
    }
}
