//! The XDG autostart entry: `jcontrol.desktop` in `$XDG_CONFIG_HOME/autostart`
//! (`~/.config/autostart` by default), per the freedesktop Desktop Application Autostart
//! Specification.
//!
//! Off is the same file with `Hidden=true` rather than no file: a user file hides a system
//! one of the same name, so off holds even when a package installs
//! `/etc/xdg/autostart/jcontrol.desktop`.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;

use super::{AUTOSTART_ARG, AutostartError, Command, Entry};

/// The entry's file name. A package's system-wide autostart file must use the same name, so
/// this one overrides it.
pub(super) const FILE: &str = "jcontrol.desktop";

/// The autostart folder, reading environment variables through `var`.
pub(super) fn autostart_dir(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    // Only an absolute path counts, as for the settings folder.
    let absolute = |name: &str| var(name).map(PathBuf::from).filter(|p| p.is_absolute());
    absolute("XDG_CONFIG_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".config")))
        .map(|config| config.join("autostart"))
}

/// The entry in one autostart folder.
pub(super) struct XdgEntry {
    path: PathBuf,
}

impl XdgEntry {
    /// The entry in `dir`.
    pub(super) fn new(dir: PathBuf) -> Self {
        XdgEntry {
            path: dir.join(FILE),
        }
    }

    fn io(&self, source: io::Error) -> AutostartError {
        AutostartError::Io {
            path: self.path.clone(),
            source,
        }
    }
}

impl Entry for XdgEntry {
    fn is_on(&self) -> Result<bool, AutostartError> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => Ok(enabled(&text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(self.io(e)),
        }
    }

    fn set(&self, on: bool, command: &Command) -> Result<(), AutostartError> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| self.io(e))?;
        }
        std::fs::write(&self.path, desktop_file(on, command)).map_err(|e| self.io(e))
    }
}

/// The file's text.
fn desktop_file(on: bool, command: &Command) -> String {
    let exec = format!(
        "{} {AUTOSTART_ARG}",
        exec_arg(&command.exe.to_string_lossy())
    );
    let hidden = if on { "false" } else { "true" };
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=JControl\n\
         Comment=Share one mouse, keyboard and clipboard between PCs\n\
         Exec={exec}\n\
         Icon=jcontrol\n\
         Terminal=false\n\
         Hidden={hidden}\n\
         X-GNOME-Autostart-enabled={on}\n"
    )
}

/// One `Exec` argument, quoted: inside the quotes `"`, `` ` ``, `$` and `\` take a
/// backslash, `%` is doubled, and then the value's own escape doubles every backslash.
fn exec_arg(arg: &str) -> String {
    let mut out = String::from("\"");
    for c in arg.chars() {
        match c {
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Whether a desktop file's text leaves the entry on: neither `Hidden=true` nor
/// `X-GNOME-Autostart-enabled=false` in its `[Desktop Entry]` group.
fn enabled(text: &str) -> bool {
    let mut in_entry = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match (key.trim(), value.trim()) {
            ("Hidden", "true") | ("X-GNOME-Autostart-enabled", "false") => return false,
            _ => {}
        }
    }
    true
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

    fn command(exe: &str) -> Command {
        Command {
            exe: PathBuf::from(exe),
        }
    }

    #[test]
    fn the_folder_follows_xdg_config_home_then_home() {
        let dir = autostart_dir(env(&[("XDG_CONFIG_HOME", "/c"), ("HOME", "/h")]));
        assert_eq!(dir, Some(PathBuf::from("/c/autostart")));
        let dir = autostart_dir(env(&[("XDG_CONFIG_HOME", "rel"), ("HOME", "/h")]));
        assert_eq!(dir, Some(PathBuf::from("/h/.config/autostart")));
        assert_eq!(autostart_dir(env(&[("HOME", "")])), None);
    }

    #[test]
    fn on_off_and_on_again() {
        let dir = tempfile::tempdir().expect("tempdir");
        let entry = XdgEntry::new(dir.path().join("autostart"));
        assert!(!entry.is_on().expect("no file yet"));
        entry.set(true, &command("/usr/bin/jcontrol")).expect("on");
        assert!(entry.is_on().expect("read"));
        entry
            .set(false, &command("/usr/bin/jcontrol"))
            .expect("off");
        assert!(!entry.is_on().expect("read"));
        // Off keeps the file, so it hides a system-wide one of the same name.
        assert!(dir.path().join("autostart").join(FILE).exists());
        entry.set(true, &command("/usr/bin/jcontrol")).expect("on");
        assert!(entry.is_on().expect("read"));
    }

    #[test]
    fn the_file_runs_this_program_at_sign_in() {
        let text = desktop_file(true, &command("/usr/bin/jcontrol"));
        assert!(text.starts_with("[Desktop Entry]\n"));
        assert!(text.contains("\nExec=\"/usr/bin/jcontrol\" --autostart\n"));
        assert!(text.contains("\nHidden=false\n"));
        assert!(enabled(&text));
        assert!(!enabled(&desktop_file(
            false,
            &command("/usr/bin/jcontrol")
        )));
    }

    #[test]
    fn exec_quotes_reserved_characters() {
        assert_eq!(exec_arg("/a b/jc"), "\"/a b/jc\"");
        assert_eq!(exec_arg("/a$b"), "\"/a\\\\$b\"");
        assert_eq!(exec_arg("/a\\b"), "\"/a\\\\\\\\b\"");
        assert_eq!(exec_arg("/100%"), "\"/100%%\"");
    }

    #[test]
    fn a_user_turned_off_entry_reads_off() {
        assert!(!enabled(
            "[Desktop Entry]\nExec=jcontrol\nX-GNOME-Autostart-enabled=false\n"
        ));
        assert!(!enabled("[Desktop Entry]\nHidden = true\n"));
        // Only the [Desktop Entry] group counts.
        assert!(enabled(
            "[Desktop Entry]\nExec=jcontrol\n[Desktop Action x]\nHidden=true\n"
        ));
    }

    #[test]
    fn an_unreadable_entry_is_an_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        // A folder where the file should be can't be read as text.
        std::fs::create_dir_all(dir.path().join(FILE)).expect("dir");
        let entry = XdgEntry::new(dir.path().to_owned());
        assert!(matches!(entry.is_on(), Err(AutostartError::Io { .. })));
    }
}
