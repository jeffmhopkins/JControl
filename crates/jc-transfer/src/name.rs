//! Safe file names from the name a sender offered, and the numbered names that keep a
//! landing file from overwriting another.
//!
//! The same rules apply on every OS, so a name that lands on Linux would also land on
//! Windows.

/// The longest name, in bytes, that both NTFS (255 UTF-16 units) and ext4 (255 bytes) take.
const MAX_NAME_BYTES: usize = 255;

/// The longest extension kept whole when a name has to be shortened.
const MAX_KEPT_EXTENSION: usize = 16;

/// The suffix of a file still being received.
pub(crate) const PART_SUFFIX: &str = ".jcpart";

/// Windows device names, which name a device rather than a file in any folder, with or
/// without an extension.
const RESERVED: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

/// Makes the name a sender offered safe to create in the landing folder.
///
/// Keeps only the last path component (so `../../x` and `C:\x` both become `x`), replaces
/// control characters and the characters Windows forbids with `_`, drops the trailing dots
/// and spaces Windows ignores, prefixes `_` to a Windows device name, and shortens it to
/// 255 bytes, keeping a short extension. Returns `None` when nothing is left, as for `..`.
#[must_use]
pub fn safe_name(offered: &str) -> Option<String> {
    let last = offered.rsplit(['/', '\\']).next().unwrap_or_default();
    let replaced: String = last
        .chars()
        .map(|c| {
            if c.is_control()
                || is_bidi_control(c)
                || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*')
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = replaced
        .trim_start_matches(' ')
        .trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        return None;
    }
    let mut name = trimmed.to_owned();
    if is_reserved(&name) {
        name.insert(0, '_');
    }
    Some(fit(&name, ""))
}

/// Whether `c` changes the direction text is shown in, which could make a name show a false
/// extension (`invoice\u{202E}fdp.exe` shows as `invoiceexe.pdf`).
const fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Whether `name`'s part before its first dot is a Windows device name.
fn is_reserved(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    if RESERVED.iter().any(|r| stem.eq_ignore_ascii_case(r)) {
        return true;
    }
    let upper = stem.to_ascii_uppercase();
    for prefix in ["COM", "LPT"] {
        if let Some(digit) = upper.strip_prefix(prefix)
            && (matches!(digit, "¹" | "²" | "³")
                || (digit.len() == 1 && digit.bytes().all(|b| b.is_ascii_digit())))
        {
            return true;
        }
    }
    false
}

/// Splits `name` into its stem and its extension, the extension with its dot. A name whose
/// only dot is its first character, like `.bashrc`, has no extension.
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(0) | None => (name, ""),
        Some(dot) => name.split_at(dot),
    }
}

/// The `n`th candidate for `name`: `name` itself for 0, then `stem (n).ext`; with
/// `.jcpart` added for a file still being received. Always at most 255 bytes.
pub(crate) fn candidate(name: &str, n: u32, part: bool) -> String {
    let (stem, extension) = split_extension(name);
    let numbered = if n == 0 {
        name.to_owned()
    } else {
        format!("{stem} ({n}){extension}")
    };
    if part {
        fit(&numbered, PART_SUFFIX)
    } else {
        fit(&numbered, "")
    }
}

/// `name` then `suffix`, shortened to at most [`MAX_NAME_BYTES`] by cutting the end of the
/// stem, on a character boundary, keeping a short extension and all of `suffix`.
fn fit(name: &str, suffix: &str) -> String {
    if name.len() + suffix.len() <= MAX_NAME_BYTES {
        return format!("{name}{suffix}");
    }
    let (stem, extension) = match split_extension(name) {
        (stem, extension) if extension.len() <= MAX_KEPT_EXTENSION => (stem, extension),
        _ => (name, ""),
    };
    let budget = MAX_NAME_BYTES.saturating_sub(extension.len() + suffix.len());
    let mut end = budget.min(stem.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    let cut = stem
        .get(..end)
        .unwrap_or_default()
        .trim_end_matches(['.', ' ']);
    format!("{cut}{extension}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_name_is_kept() {
        assert_eq!(safe_name("report.pdf").as_deref(), Some("report.pdf"));
        assert_eq!(safe_name("été 2026.jpg").as_deref(), Some("été 2026.jpg"));
        assert_eq!(safe_name(".bashrc").as_deref(), Some(".bashrc"));
    }

    #[test]
    fn only_the_last_component_is_kept() {
        assert_eq!(safe_name("../../etc/passwd").as_deref(), Some("passwd"));
        assert_eq!(safe_name(r"C:\Windows\win.ini").as_deref(), Some("win.ini"));
        assert_eq!(safe_name("/abs/path/x.txt").as_deref(), Some("x.txt"));
    }

    #[test]
    fn nothing_left_is_refused() {
        for name in ["", ".", "..", "dir/", "...", "  ", r"a\.."] {
            assert_eq!(safe_name(name), None, "{name:?}");
        }
    }

    #[test]
    fn forbidden_characters_are_replaced() {
        assert_eq!(
            safe_name("a<b>c:d\"e|f?g*h").as_deref(),
            Some("a_b_c_d_e_f_g_h")
        );
        assert_eq!(safe_name("tab\there\n").as_deref(), Some("tab_here_"));
    }

    #[test]
    fn direction_controls_are_replaced() {
        assert_eq!(
            safe_name("invoice\u{202E}fdp.exe").as_deref(),
            Some("invoice_fdp.exe")
        );
        assert_eq!(safe_name("a\u{200F}b\u{2066}c").as_deref(), Some("a_b_c"));
    }

    #[test]
    fn trailing_dots_and_spaces_go() {
        assert_eq!(safe_name("notes.txt. . ").as_deref(), Some("notes.txt"));
        assert_eq!(safe_name("  lead").as_deref(), Some("lead"));
    }

    #[test]
    fn device_names_are_prefixed() {
        for name in [
            "CON",
            "con.txt",
            "Nul",
            "aux.tar.gz",
            "COM1",
            "lpt9.log",
            "PRN ",
        ] {
            let safe = safe_name(name).expect("a name");
            assert!(safe.starts_with('_'), "{name:?} became {safe:?}");
        }
        for name in ["CONSOLE", "COM10", "com", "nullable.txt"] {
            assert_eq!(safe_name(name).as_deref(), Some(name));
        }
    }

    #[test]
    fn a_long_name_keeps_its_extension_and_fits() {
        let long = format!("{}.pdf", "é".repeat(200));
        let safe = safe_name(&long).expect("a name");
        assert!(safe.len() <= MAX_NAME_BYTES);
        assert!(safe.ends_with("é.pdf"));
        let part = candidate(&safe, 12, true);
        assert!(part.len() <= MAX_NAME_BYTES);
        assert!(part.ends_with(".pdf.jcpart"), "{part}");
    }

    #[test]
    fn candidates_are_numbered_before_the_extension() {
        assert_eq!(candidate("a.tar.gz", 0, false), "a.tar.gz");
        assert_eq!(candidate("a.tar.gz", 2, false), "a.tar (2).gz");
        assert_eq!(candidate("Makefile", 1, false), "Makefile (1)");
        assert_eq!(candidate(".bashrc", 1, false), ".bashrc (1)");
        assert_eq!(candidate("x.bin", 0, true), "x.bin.jcpart");
        assert_eq!(candidate("x.bin", 3, true), "x (3).bin.jcpart");
    }
}
