//! The record of the user's Mouse Keys settings while JControl has Mouse Keys on, so the
//! next start can put them back after a crash ([`super::pointer`]).
//!
//! One line in `mouse-keys-restore` in the settings folder: the four settings as decimal
//! numbers, separated by spaces. Plain safe file calls; anything unreadable counts as no
//! record.

use std::path::PathBuf;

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
            std::fs::write(&path, format(keys)).map_err(os("write"))
        }
        None => match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(os("remove_file")(error))
            }
            _ => Ok(()),
        },
    }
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
    fn anything_else_is_no_record() {
        for text in ["", "1 2 3", "1 2 3 4 5", "1 2 x 4", "-1 2 3 4"] {
            assert_eq!(parse(text), None, "{text:?}");
        }
    }
}
