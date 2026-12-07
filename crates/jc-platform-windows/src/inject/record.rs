//! The record of the user's Mouse Keys settings while JControl has Mouse Keys on, so the
//! next start can put them back after a crash ([`super::pointer`]).
//!
//! One line in `mouse-keys-restore` in the settings folder: the four settings as decimal
//! numbers, separated by spaces. Plain safe file calls; anything unreadable counts as no
//! record.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use jc_core::platform::PlatformError;
use jc_core::settings::config_dir;

use super::pointer::MouseKeys;

/// The record's name inside the settings folder.
const RECORD_FILE: &str = "mouse-keys-restore";

/// Where the record lives, if the environment names a settings folder.
fn path() -> Option<PathBuf> {
    config_dir().ok().map(|dir| dir.join(RECORD_FILE))
}

/// The record's text for `keys`.
fn format(keys: MouseKeys) -> String {
    format!(
        "{} {} {} {}\n",
        keys.flags, keys.max_speed, keys.time_to_max_speed, keys.ctrl_speed
    )
}

/// The settings in a record's text, or `None` if it isn't one.
fn parse(text: &str) -> Option<MouseKeys> {
    let mut numbers = text.split_whitespace().map(str::parse::<u32>);
    let mut next = || numbers.next()?.ok();
    let keys = MouseKeys {
        flags: next()?,
        max_speed: next()?,
        time_to_max_speed: next()?,
        ctrl_speed: next()?,
    };
    next().is_none().then_some(keys)
}

/// The recorded settings, if a readable record is left.
pub(crate) fn read() -> Option<MouseKeys> {
    parse(&std::fs::read_to_string(path()?).ok()?)
}

/// Writes the record, or removes it for `None`. Removing one that isn't there is fine.
pub(crate) fn write(saved: Option<MouseKeys>) -> Result<(), PlatformError> {
    let os = |op: &'static str| {
        move |error: std::io::Error| PlatformError::Os {
            op,
            message: error.to_string(),
        }
    };
    let path = path().ok_or_else(|| PlatformError::Os {
        op: "config_dir",
        message: "no settings folder".into(),
    })?;
    match saved {
        Some(keys) => {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(os("create_dir_all"))?;
            }
            write_whole(&path, &format(keys)).map_err(os("write"))
        }
        None => match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(os("remove_file")(error))
            }
            _ => Ok(()),
        },
    }
}

/// Replaces the file at `path` with `text` whole: a temporary file beside it is written,
/// flushed to disk and renamed over it, so a crash leaves the old record or the new one,
/// never part of one (#48).
fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let written = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        // Best effort: the temporary file is useless once the write has failed.
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_reads_back_as_written() {
        let keys = MouseKeys {
            flags: 0x0000_00A3,
            max_speed: 40,
            time_to_max_speed: 3000,
            ctrl_speed: u32::MAX,
        };
        assert_eq!(parse(&format(keys)), Some(keys));
    }

    #[test]
    fn a_whole_write_replaces_the_record_and_leaves_no_temporary_file() {
        let dir = std::env::temp_dir().join(format!("jc-record-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(RECORD_FILE);
        write_whole(&path, "1 2 3 4\n").unwrap();
        write_whole(&path, "5 6 7 8\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "5 6 7 8\n");
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, [RECORD_FILE]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn anything_else_is_no_record() {
        for text in ["", "1 2 3", "1 2 3 4 5", "1 2 x 4", "-1 2 3 4"] {
            assert_eq!(parse(text), None, "{text:?}");
        }
    }
}
