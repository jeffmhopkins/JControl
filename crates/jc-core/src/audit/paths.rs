//! Where the audit log lives: `%LOCALAPPDATA%\JControl` on Windows, the XDG data folder
//! (`~/.local/share/jcontrol` by default) elsewhere.

use std::ffi::OsString;
use std::path::PathBuf;

use super::AuditError;

/// The audit log's name inside the data folder.
pub const AUDIT_FILE: &str = "agent-audit.log";

/// This user's JControl data folder, from the environment of the running process.
///
/// # Errors
/// [`AuditError::NoDataDir`] when the environment names no data folder.
pub fn data_dir() -> Result<PathBuf, AuditError> {
    data_dir_for(cfg!(windows), |name| std::env::var_os(name))
}

/// The path of this user's audit log.
///
/// # Errors
/// [`AuditError::NoDataDir`] when the environment names no data folder.
pub fn audit_path() -> Result<PathBuf, AuditError> {
    Ok(data_dir()?.join(AUDIT_FILE))
}

/// The data folder for Windows or not, reading environment variables through `var`.
fn data_dir_for(
    windows: bool,
    var: impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, AuditError> {
    // Only an absolute path counts: a relative one would follow the working directory.
    let absolute = |name: &str| var(name).map(PathBuf::from).filter(|p| p.is_absolute());
    if windows {
        return absolute("LOCALAPPDATA")
            .map(|dir| dir.join("JControl"))
            .ok_or(AuditError::NoDataDir);
    }
    if let Some(dir) = absolute("XDG_DATA_HOME") {
        return Ok(dir.join("jcontrol"));
    }
    absolute("HOME")
        .map(|home| home.join(".local").join("share").join("jcontrol"))
        .ok_or(AuditError::NoDataDir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    // Expected paths are built with `PathBuf::join`, so the tests hold on either OS; the
    // root is absolute on the OS running the test.
    #[cfg(windows)]
    const ROOT: &str = r"C:\Users\me\AppData\Local";
    #[cfg(not(windows))]
    const ROOT: &str = "/home/me";

    #[test]
    fn windows_uses_localappdata() {
        let dir =
            data_dir_for(true, env(&[("LOCALAPPDATA", ROOT), ("APPDATA", "/x")])).expect("dir");
        assert_eq!(dir, PathBuf::from(ROOT).join("JControl"));
        assert!(matches!(
            data_dir_for(true, env(&[("APPDATA", ROOT)])),
            Err(AuditError::NoDataDir)
        ));
    }

    #[test]
    fn elsewhere_uses_xdg_data_home_then_local_share() {
        let dir =
            data_dir_for(false, env(&[("XDG_DATA_HOME", ROOT), ("HOME", "/x")])).expect("dir");
        assert_eq!(dir, PathBuf::from(ROOT).join("jcontrol"));
        let dir = data_dir_for(false, env(&[("HOME", ROOT)])).expect("dir");
        assert_eq!(
            dir,
            PathBuf::from(ROOT)
                .join(".local")
                .join("share")
                .join("jcontrol")
        );
    }

    #[test]
    fn relative_or_empty_variables_are_ignored() {
        let dir =
            data_dir_for(false, env(&[("XDG_DATA_HOME", "rel"), ("HOME", ROOT)])).expect("dir");
        assert_eq!(
            dir,
            PathBuf::from(ROOT)
                .join(".local")
                .join("share")
                .join("jcontrol")
        );
        assert!(matches!(
            data_dir_for(false, env(&[("XDG_DATA_HOME", ""), ("HOME", "")])),
            Err(AuditError::NoDataDir)
        ));
    }
}
