//! The Transfers settings: where received files land.
//!
//! Until the user picks a folder with the Transfers page's **Change folder**, `landing` is
//! unset and files land in `Downloads/JControl`, which the wiring works out at start. Once
//! set, it is written under `[transfers]`:
//!
//! ```toml
//! [transfers]
//! landing = "D:\\Inbox"
//! ```

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The Transfers page's settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferSettings {
    /// The folder the user chose for received files; `None` keeps the default,
    /// `Downloads/JControl`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing: Option<PathBuf>,
}

impl TransferSettings {
    /// Whether nothing differs from a fresh install, so the file leaves the table out.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// Why a folder can't be the landing folder.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InvalidLanding {
    /// A relative path would land files wherever the program happened to start.
    #[error("the landing folder must be an absolute path")]
    Relative,
    /// The path names something that isn't a folder.
    #[error("the landing folder is not a folder")]
    NotAFolder,
}

/// Checks a folder the user picked before it becomes the landing folder: it must be an
/// absolute path, and if something is there, a folder. A folder that doesn't exist yet is
/// allowed: it is created when the first file arrives, as `Downloads/JControl` is.
///
/// # Errors
/// [`InvalidLanding`] says why it can't be.
pub fn checked_landing(folder: &Path) -> Result<PathBuf, InvalidLanding> {
    if !folder.is_absolute() {
        return Err(InvalidLanding::Relative);
    }
    if folder.exists() && !folder.is_dir() {
        return Err(InvalidLanding::NotAFolder);
    }
    Ok(folder.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    struct File {
        #[serde(default, skip_serializing_if = "TransferSettings::is_default")]
        transfers: TransferSettings,
    }

    #[test]
    fn the_default_is_left_out_of_the_file() {
        let text = toml::to_string(&File::default()).expect("serializes");
        assert_eq!(text, "");
        let read: File = toml::from_str("").expect("an empty file loads");
        assert_eq!(read.transfers.landing, None);
    }

    #[test]
    fn a_chosen_folder_round_trips() {
        let dir = tempfile::tempdir().expect("scratch folder");
        let file = File {
            transfers: TransferSettings {
                landing: Some(dir.path().join("Inbox")),
            },
        };
        let text = toml::to_string(&file).expect("serializes");
        assert!(text.contains("[transfers]"), "{text}");
        let read: File = toml::from_str(&text).expect("loads");
        assert_eq!(read, file);
    }

    #[test]
    fn a_folder_must_be_absolute() {
        assert_eq!(
            checked_landing(Path::new("Inbox")),
            Err(InvalidLanding::Relative)
        );
    }

    #[test]
    fn a_file_is_not_a_folder() {
        let dir = tempfile::tempdir().expect("scratch folder");
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, b"x").expect("writes");
        assert_eq!(checked_landing(&file), Err(InvalidLanding::NotAFolder));
    }

    #[test]
    fn an_existing_or_missing_folder_is_allowed() {
        let dir = tempfile::tempdir().expect("scratch folder");
        assert_eq!(checked_landing(dir.path()), Ok(dir.path().to_path_buf()));
        let later = dir.path().join("not yet");
        assert_eq!(checked_landing(&later), Ok(later.clone()));
    }
}
