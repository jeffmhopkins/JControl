//! Where the settings file lives: `%APPDATA%\JControl` on Windows,
//! `~/Library/Application Support/JControl` on macOS, the XDG config folder
//! (`~/.config/jcontrol` by default) elsewhere.

use std::ffi::OsString;
use std::path::PathBuf;

use super::SettingsError;

/// The settings file's name inside the config folder.
pub const SETTINGS_FILE: &str = "settings.toml";

/// This user's JControl config folder, from the environment of the running process.
///
/// # Errors
/// [`SettingsError::NoConfigDir`] when the environment names no config folder.
pub fn config_dir() -> Result<PathBuf, SettingsError> {
    config_dir_for(Folders::CURRENT, |name| std::env::var_os(name))
}

/// The path of this user's settings file.
///
/// # Errors
/// [`SettingsError::NoConfigDir`] when the environment names no config folder.
pub fn settings_path() -> Result<PathBuf, SettingsError> {
    Ok(config_dir()?.join(SETTINGS_FILE))
}

/// Which OS's convention places JControl's folders. The audit log's folder follows it too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Folders {
    /// `%APPDATA%` and `%LOCALAPPDATA%`.
    Windows,
    /// `~/Library/Application Support`, for settings and data alike (ADR-0023).
    Mac,
    /// The XDG base directories, on Linux and any other Unix.
    Xdg,
}

impl Folders {
    /// The convention of the OS this build runs on.
    pub(crate) const CURRENT: Self = if cfg!(windows) {
        Self::Windows
    } else if cfg!(target_os = "macos") {
        Self::Mac
    } else {
        Self::Xdg
    };
}

/// The folder name JControl uses under `~/Library/Application Support` on macOS.
pub(crate) const MAC_APP_DIR: &str = "JControl";

/// `var(name)` as a path, if it is absolute: a relative one would follow the working
/// directory, and an empty one means unset.
pub(crate) fn absolute_var(var: impl Fn(&str) -> Option<OsString>, name: &str) -> Option<PathBuf> {
    var(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// `~/Library/Application Support/JControl`, from `HOME`.
pub(crate) fn mac_app_dir(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    absolute_var(var, "HOME").map(|home| {
        home.join("Library")
            .join("Application Support")
            .join(MAC_APP_DIR)
    })
}

/// The config folder under the convention `folders`, reading environment variables through
/// `var`.
fn config_dir_for(
    folders: Folders,
    var: impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, SettingsError> {
    let absolute = |name: &str| absolute_var(&var, name);
    match folders {
        Folders::Windows => {
            return absolute("APPDATA")
                .map(|dir| dir.join("JControl"))
                .ok_or(SettingsError::NoConfigDir);
        }
        Folders::Mac => return mac_app_dir(&var).ok_or(SettingsError::NoConfigDir),
        Folders::Xdg => {}
    }
    if let Some(dir) = absolute("XDG_CONFIG_HOME") {
        return Ok(dir.join("jcontrol"));
    }
    absolute("HOME")
        .map(|home| home.join(".config").join("jcontrol"))
        .ok_or(SettingsError::NoConfigDir)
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

    // The tests build expected paths with `PathBuf::join`, so they hold on either OS; the
    // Windows case uses a path that is absolute on the OS running the test.
    #[cfg(windows)]
    const ROOT: &str = r"C:\Users\me\AppData\Roaming";
    #[cfg(not(windows))]
    const ROOT: &str = "/home/me";

    #[test]
    fn windows_uses_appdata() {
        let dir = config_dir_for(Folders::Windows, env(&[("APPDATA", ROOT), ("HOME", "/x")]))
            .expect("dir");
        assert_eq!(dir, PathBuf::from(ROOT).join("JControl"));
    }

    #[test]
    fn windows_without_appdata_has_no_dir() {
        let err = config_dir_for(Folders::Windows, env(&[])).expect_err("no dir");
        assert!(matches!(err, SettingsError::NoConfigDir));
    }

    #[test]
    fn elsewhere_uses_xdg_config_home_first() {
        let dir = config_dir_for(
            Folders::Xdg,
            env(&[("XDG_CONFIG_HOME", ROOT), ("HOME", "/x")]),
        )
        .expect("dir");
        assert_eq!(dir, PathBuf::from(ROOT).join("jcontrol"));
    }

    #[test]
    fn elsewhere_falls_back_to_dot_config() {
        let dir = config_dir_for(Folders::Xdg, env(&[("HOME", ROOT)])).expect("dir");
        assert_eq!(dir, PathBuf::from(ROOT).join(".config").join("jcontrol"));
    }

    #[test]
    fn relative_or_empty_variables_are_ignored() {
        let dir = config_dir_for(
            Folders::Xdg,
            env(&[("XDG_CONFIG_HOME", "rel"), ("HOME", ROOT)]),
        )
        .expect("dir");
        assert_eq!(dir, PathBuf::from(ROOT).join(".config").join("jcontrol"));
        let err = config_dir_for(Folders::Xdg, env(&[("XDG_CONFIG_HOME", ""), ("HOME", "")]))
            .expect_err("no dir");
        assert!(matches!(err, SettingsError::NoConfigDir));
    }

    #[test]
    fn mac_uses_application_support_and_ignores_xdg() {
        let dir = config_dir_for(
            Folders::Mac,
            env(&[("XDG_CONFIG_HOME", "/x"), ("APPDATA", "/y"), ("HOME", ROOT)]),
        )
        .expect("dir");
        assert_eq!(
            dir,
            PathBuf::from(ROOT)
                .join("Library")
                .join("Application Support")
                .join("JControl")
        );
    }

    #[test]
    fn mac_without_an_absolute_home_has_no_dir() {
        for err in [
            config_dir_for(Folders::Mac, env(&[])),
            config_dir_for(Folders::Mac, env(&[("HOME", "")])),
            config_dir_for(Folders::Mac, env(&[("HOME", "rel")])),
        ] {
            assert!(matches!(err, Err(SettingsError::NoConfigDir)));
        }
    }
}
