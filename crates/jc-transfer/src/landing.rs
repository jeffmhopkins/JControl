//! The landing folder, where received files arrive: `Downloads\JControl` on Windows and
//! `~/Downloads/JControl` on Linux.
//!
//! A file is written under a `.jcpart` name, and takes its final name only once every byte
//! is on disk. Neither name ever replaces a file already there: each is created only if it
//! doesn't exist, numbered `name (1).ext`, `name (2).ext` and so on until one is free.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use crate::name::candidate;

/// The folder's name inside Downloads.
pub const FOLDER: &str = "JControl";

/// How many numbered names are tried before giving up.
const MAX_TRIES: u32 = 10_000;

/// Where received files land.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landing {
    dir: PathBuf,
}

impl Landing {
    /// Lands files in `dir`, which is created when the first file arrives.
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Lands files in the user's `Downloads/JControl`, or `None` if the user has no home
    /// folder.
    #[must_use]
    pub fn in_downloads() -> Option<Self> {
        downloads_dir().map(|downloads| Self::new(downloads.join(FOLDER)))
    }

    /// The folder.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Creates the folder if needed, then a new `.jcpart` file for `name` (already made safe)
    /// under the first free numbered name.
    pub(crate) fn create_part(&self, name: &str) -> io::Result<PartFile> {
        std::fs::create_dir_all(&self.dir)?;
        let (file, path) = self.create_new(name, true)?;
        Ok(PartFile {
            file: Some(file),
            path,
            armed: true,
        })
    }

    /// Creates the first free numbered name for `name`, as a new empty file, and returns it.
    fn create_new(&self, name: &str, part: bool) -> io::Result<(File, PathBuf)> {
        for n in 0..MAX_TRIES {
            let path = self.dir.join(candidate(name, n, part));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((file, path)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "every numbered name is taken",
        ))
    }

    /// Gives a finished part file its final name: the first free numbered `name`. The name is
    /// first claimed by creating it empty, so the rename replaces only that claim, never
    /// another file.
    pub(crate) fn finish(&self, mut part: PartFile, name: &str) -> io::Result<PathBuf> {
        drop(part.file.take());
        let (claim, path) = self.create_new(name, false)?;
        drop(claim);
        if let Err(e) = std::fs::rename(&part.path, &path) {
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
        part.armed = false;
        Ok(path)
    }
}

/// A file being received. Deleted when dropped, unless [`Landing::finish`] renamed it.
#[derive(Debug)]
pub(crate) struct PartFile {
    file: Option<File>,
    path: PathBuf,
    armed: bool,
}

impl PartFile {
    /// The open file, to write to. `None` once taken.
    pub(crate) fn take_file(&mut self) -> Option<File> {
        self.file.take()
    }
}

impl Drop for PartFile {
    fn drop(&mut self) {
        if self.armed {
            drop(self.file.take());
            // Nothing more can be done if it fails; the `.jcpart` name says what it is.
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// The user's Downloads folder: on Linux, `XDG_DOWNLOAD_DIR` from `user-dirs.dirs` if it is
/// set there, else `~/Downloads`; on Windows, `%USERPROFILE%\Downloads`.
fn downloads_dir() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    #[cfg(target_os = "linux")]
    {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        if let Ok(text) = std::fs::read_to_string(config.join("user-dirs.dirs"))
            && let Some(dir) = xdg_download_dir(&text, &home)
        {
            return Some(dir);
        }
    }
    Some(home.join("Downloads"))
}

/// `XDG_DOWNLOAD_DIR` from the text of a `user-dirs.dirs` file, with `$HOME` expanded to
/// `home`. `None` if it isn't set, or isn't absolute, or is the home folder itself, which
/// `xdg-user-dirs` uses to mean the folder is turned off.
/// Linux only, like the file it reads; its tests run on the Linux CI.
#[cfg(target_os = "linux")]
fn xdg_download_dir(text: &str, home: &Path) -> Option<PathBuf> {
    let value = text
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?;
    let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
    let dir = match value.strip_prefix("$HOME") {
        Some("") => return None,
        Some(rest) => home.join(rest.strip_prefix('/')?),
        None => PathBuf::from(value),
    };
    (dir.is_absolute() && dir != home).then_some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn the_xdg_download_dir_is_read() {
        let home = Path::new("/home/ana");
        let text = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_DOWNLOAD_DIR=\"$HOME/Téléchargements\"\n";
        assert_eq!(
            xdg_download_dir(text, home),
            Some(PathBuf::from("/home/ana/Téléchargements"))
        );
        let absolute = "XDG_DOWNLOAD_DIR=\"/data/dl\"";
        assert_eq!(
            xdg_download_dir(absolute, home),
            Some(PathBuf::from("/data/dl"))
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_unset_relative_or_disabled_xdg_dir_is_ignored() {
        let home = Path::new("/home/ana");
        for text in [
            "",
            "XDG_DESKTOP_DIR=\"$HOME/Desktop\"",
            "XDG_DOWNLOAD_DIR=\"$HOME/\"",
            "XDG_DOWNLOAD_DIR=\"$HOME\"",
            "XDG_DOWNLOAD_DIR=\"relative\"",
            "XDG_DOWNLOAD_DIR=$HOME/unquoted",
        ] {
            assert_eq!(xdg_download_dir(text, home), None, "{text:?}");
        }
    }

    #[test]
    fn landing_is_under_downloads() {
        let landing = Landing::in_downloads().expect("the test user has a home folder");
        assert!(landing.dir().ends_with(FOLDER));
        assert!(landing.dir().parent().is_some_and(Path::is_absolute));
    }
}
