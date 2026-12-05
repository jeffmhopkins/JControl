//! The files of a `text/uri-list` (RFC 2483), as an XDND drag's source hands them over.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;
use std::path::PathBuf;

/// The local files `list` names, in order. Comment lines, URIs that aren't `file:`, and files
/// on another host are left out.
pub fn files(list: &[u8]) -> Vec<PathBuf> {
    list.split(|&byte| byte == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .filter(|line| !line.is_empty() && !line.starts_with(b"#"))
        .filter_map(file_path)
        .collect()
}

/// The path of one `file:` URI on this host, or `None`.
fn file_path(uri: &[u8]) -> Option<PathBuf> {
    let rest = strip_prefix_ignore_case(uri, b"file:")?;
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

fn strip_prefix_ignore_case<'a>(bytes: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    let head = bytes.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| bytes.get(prefix.len()..))
        .flatten()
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

    #[test]
    fn local_files_are_read_in_order() {
        let list = b"file:///home/ann/a.txt\r\nfile://localhost/tmp/b%20c.png\r\nfile:/srv/d\r\n";
        assert_eq!(
            files(list),
            vec![
                PathBuf::from("/home/ann/a.txt"),
                PathBuf::from("/tmp/b c.png"),
                PathBuf::from("/srv/d"),
            ]
        );
    }

    #[test]
    fn comments_other_schemes_and_other_hosts_are_left_out() {
        let list = b"# from Files\nhttps://example.com/x\nfile://nas/share/x\nFILE:///ok\n\n";
        assert_eq!(files(list), vec![PathBuf::from("/ok")]);
    }

    #[test]
    fn escapes_give_raw_bytes_and_broken_ones_are_left_out() {
        let decoded = files(b"file:///tmp/%C3%A9%ff\nfile:///tmp/%zz\nfile:///tmp/%4");
        assert_eq!(
            decoded,
            vec![PathBuf::from(OsString::from_vec(
                b"/tmp/\xc3\xa9\xff".to_vec()
            ))]
        );
    }

    #[test]
    fn an_empty_list_has_no_files() {
        assert!(files(b"").is_empty());
        assert!(files(b"file://").is_empty());
    }
}
