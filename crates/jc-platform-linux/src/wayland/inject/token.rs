//! [`RestoreToken`]: where the RemoteDesktop portal's restore token is kept between runs, so
//! the portal asks the user once rather than at every start.

use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use jc_core::platform::PlatformError;

/// The token's file name in JControl's state folder.
const FILE_NAME: &str = "remote-desktop-token";

/// A file holding the portal's restore token.
///
/// The token lets this user's session skip the portal's prompt, so the file is readable by
/// its owner only. It holds nothing else: no key, and nothing a peer sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreToken {
    path: PathBuf,
}

impl RestoreToken {
    /// The token kept at `path`.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The token in JControl's state folder: `$XDG_STATE_HOME/jcontrol`, or
    /// `~/.local/state/jcontrol` when that is unset. `None` when neither variable is set to an
    /// absolute path.
    #[must_use]
    pub fn in_state_folder() -> Option<Self> {
        state_folder(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("HOME"))
            .map(|folder| Self::at(folder.join("jcontrol").join(FILE_NAME)))
    }

    /// The file's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The saved token, or `None` when there is none or it can't be read: the portal then
    /// asks again, which is the safe way to fail.
    #[must_use]
    pub fn load(&self) -> Option<String> {
        let token = fs::read_to_string(&self.path).ok()?;
        let token = token.trim();
        (!token.is_empty()).then(|| token.to_owned())
    }

    /// Saves `token` in place of any earlier one, creating the folder if needed. The file is
    /// written beside the old one and renamed over it, so a crash leaves one or the other.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the folder or the file can't be written.
    pub fn save(&self, token: &str) -> Result<(), PlatformError> {
        self.write(token).map_err(|error| PlatformError::Os {
            op: "saving the remote desktop restore token",
            message: error.to_string(),
        })
    }

    fn write(&self, token: &str) -> io::Result<()> {
        if let Some(folder) = self.path.parent() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(folder)?;
        }
        let mut temp = self.path.clone().into_os_string();
        temp.push(".tmp");
        let temp = PathBuf::from(temp);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(token.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, &self.path)
    }

    /// Forgets the token, so the portal asks again at the next start. A missing file is not
    /// an error.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the file exists and can't be removed.
    pub fn clear(&self) -> Result<(), PlatformError> {
        match fs::remove_file(&self.path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(PlatformError::Os {
                op: "removing the remote desktop restore token",
                message: error.to_string(),
            }),
            _ => Ok(()),
        }
    }
}

/// The XDG state folder from the two variables, ignoring relative paths as the XDG base
/// directory specification says to.
fn state_folder(xdg_state_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let absolute = |value: OsString| Some(PathBuf::from(value)).filter(|p| p.is_absolute());
    xdg_state_home.and_then(absolute).or_else(|| {
        home.and_then(absolute)
            .map(|home| home.join(".local/state"))
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn a_saved_token_loads_back_and_only_its_owner_can_read_it() {
        let folder = tempfile::tempdir().expect("temp folder");
        let token = RestoreToken::at(folder.path().join("jcontrol").join(FILE_NAME));
        assert_eq!(token.load(), None);

        token.save("abc-123").expect("saves");
        assert_eq!(token.load().as_deref(), Some("abc-123"));
        let mode = fs::metadata(token.path())
            .expect("file")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let parent = token.path().parent().expect("parent");
        let mode = fs::metadata(parent).expect("folder").permissions().mode();
        assert_eq!(mode & 0o777, 0o700);

        token.save("def-456").expect("replaces");
        assert_eq!(token.load().as_deref(), Some("def-456"));
        let entries = fs::read_dir(parent).expect("folder").count();
        assert_eq!(entries, 1, "no temporary file is left behind");
    }

    #[test]
    fn a_blank_file_holds_no_token() {
        let folder = tempfile::tempdir().expect("temp folder");
        let token = RestoreToken::at(folder.path().join(FILE_NAME));
        fs::write(token.path(), " \n").expect("writes");
        assert_eq!(token.load(), None);
    }

    #[test]
    fn clearing_forgets_the_token_and_is_fine_twice() {
        let folder = tempfile::tempdir().expect("temp folder");
        let token = RestoreToken::at(folder.path().join(FILE_NAME));
        token.save("abc").expect("saves");
        token.clear().expect("clears");
        assert_eq!(token.load(), None);
        token.clear().expect("nothing to clear");
    }

    #[test]
    fn the_state_folder_follows_xdg() {
        let some = |s: &str| Some(OsString::from(s));
        assert_eq!(
            state_folder(some("/state"), some("/home/me")),
            Some(PathBuf::from("/state"))
        );
        assert_eq!(
            state_folder(None, some("/home/me")),
            Some(PathBuf::from("/home/me/.local/state"))
        );
        assert_eq!(
            state_folder(some("relative"), some("/home/me")),
            Some(PathBuf::from("/home/me/.local/state"))
        );
        assert_eq!(state_folder(None, some("relative")), None);
        assert_eq!(state_folder(None, None), None);
    }
}
