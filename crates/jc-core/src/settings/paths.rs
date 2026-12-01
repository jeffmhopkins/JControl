//! Where the settings file lives: `%APPDATA%\JControl` on Windows, the XDG config folder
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
    config_dir_for(cfg!(windows), |name| std::env::var_os(name))
}

/// The path of this user's settings file.
///
/// # Errors
/// [`SettingsError::NoConfigDir`] when the environment names no config folder.
pub fn settings_path() -> Result<PathBuf, SettingsError> {
    Ok(config_dir()?.join(SETTINGS_FILE))
}

/// The config folder for Windows or not, reading environment variables through `var`.
fn config_dir_for(
    windows: bool,
    var: impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, SettingsError> {
    // Only an absolute path counts: a relative one would follow the working directory.
    let absolute = |name: &str| var(name).map(PathBuf::from).filter(|p| p.is_absolute());
    if windows {
        return absolute("APPDATA")
            .map(|dir| dir.join("JControl"))
            .ok_or(SettingsError::NoConfigDir);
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
        let dir = config_dir_for(true, env(&[("APPDATA", ROOT), ("HOME", "/x")])).expect("dir");
        assert_eq!(dir, PathBuf::from(ROOT).join("JControl"));
    }

    #[test]
    fn windows_without_appdata_has_no_dir() {
        let err = config_dir_for(true, env(&[])).expect_err("no dir");
        assert!(matches!(err, SettingsError::NoConfigDir));
    }

    #[test]
    fn elsewhere_uses_xdg_config_home_first() {
        let dir =
            config_dir_for(false, env(&[("XDG_CONFIG_HOME", ROOT), ("HOME", "/x")])).expect("dir");
        assert_eq!(dir, PathBuf::from(ROOT).join("jcontrol"));
    }

    #[test]
    fn elsewhere_falls_back_to_dot_config() {
        let dir = config_dir_for(false, env(&[("HOME", ROOT)])).expect("dir");
        assert_eq!(dir, PathBuf::from(ROOT).join(".config").join("jcontrol"));
    }

    #[test]
    fn relative_or_empty_variables_are_ignored() {
        let dir =
            config_dir_for(false, env(&[("XDG_CONFIG_HOME", "rel"), ("HOME", ROOT)])).expect("dir");
        assert_eq!(dir, PathBuf::from(ROOT).join(".config").join("jcontrol"));
        let err = config_dir_for(false, env(&[("XDG_CONFIG_HOME", ""), ("HOME", "")]))
            .expect_err("no dir");
        assert!(matches!(err, SettingsError::NoConfigDir));
    }
}
