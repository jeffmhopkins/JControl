//! The XDG autostart entry: `jcontrol.desktop` in `$XDG_CONFIG_HOME/autostart`
//! (`~/.config/autostart` by default), per the freedesktop Desktop Application Autostart
//! Specification.
//!
//! Off is the same file with `Hidden=true` rather than no file: a user file hides a system
//! one of the same name, so off holds even when a package installs
//! `/etc/xdg/autostart/jcontrol.desktop`.
//!
//! On is no user file at all when a system-wide entry already runs this program: a user file
//! that only repeated it would mask it, and keep running an old path after the package
//! moved. Otherwise on is a user file running this program.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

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

/// The system-wide autostart folders, most important first: each folder of
/// `XDG_CONFIG_DIRS` (`/etc/xdg` when unset), reading environment variables through `var`.
pub(super) fn system_dirs(var: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let dirs: Vec<PathBuf> = var("XDG_CONFIG_DIRS")
        .map(|dirs| std::env::split_paths(&dirs).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|dir| dir.is_absolute())
        .collect();
    let dirs = if dirs.is_empty() {
        vec![PathBuf::from("/etc/xdg")]
    } else {
        dirs
    };
    dirs.into_iter().map(|dir| dir.join("autostart")).collect()
}

/// The user's entry in one autostart folder, over the system-wide entries of the same name.
pub(super) struct XdgEntry {
    /// The user's file.
    path: PathBuf,
    /// The system-wide files of the same name, most important first.
    system: Vec<PathBuf>,
    /// The folders a bare program name in `Exec` is looked up in: `PATH`.
    search: Vec<PathBuf>,
}

impl XdgEntry {
    /// The entry in `dir`, over the entries in `system_dirs`, with `search` for `PATH`.
    pub(super) fn new(dir: PathBuf, system_dirs: Vec<PathBuf>, search: Vec<PathBuf>) -> Self {
        XdgEntry {
            path: dir.join(FILE),
            system: system_dirs.into_iter().map(|d| d.join(FILE)).collect(),
            search,
        }
    }

    /// The user's file's text, or `None` when there is none.
    fn user_text(&self) -> Result<Option<String>, AutostartError> {
        read(&self.path)
    }

    /// The most important system-wide file's text, or `None` when there is none.
    fn system_text(&self) -> Result<Option<String>, AutostartError> {
        for path in &self.system {
            if let Some(text) = read(path)? {
                return Ok(Some(text));
            }
        }
        Ok(None)
    }

    /// The text that decides what runs at sign-in: the user's file, else a system one.
    fn effective_text(&self) -> Result<Option<String>, AutostartError> {
        match self.user_text()? {
            Some(text) => Ok(Some(text)),
            None => self.system_text(),
        }
    }

    /// Whether a system-wide entry is on and runs `command`.
    fn system_runs(&self, command: &Command) -> Result<bool, AutostartError> {
        Ok(self.system_text()?.is_some_and(|text| {
            enabled(&text)
                && self
                    .program_of(&text)
                    .is_some_and(|program| super::same_program(&program, &command.exe))
        }))
    }

    /// The program a file's `Exec` runs, a bare name looked up in `PATH`.
    fn program_of(&self, text: &str) -> Option<PathBuf> {
        let program = exec_program(text)?;
        if program.contains('/') {
            return Some(PathBuf::from(program));
        }
        self.search
            .iter()
            .map(|dir| dir.join(&program))
            .find(|path| path.is_file())
    }
}

/// A file's text, or `None` when it isn't there.
fn read(path: &Path) -> Result<Option<String>, AutostartError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(AutostartError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

impl Entry for XdgEntry {
    fn is_on(&self) -> Result<bool, AutostartError> {
        Ok(self.effective_text()?.is_some_and(|text| enabled(&text)))
    }

    fn set(&self, on: bool, command: &Command) -> Result<(), AutostartError> {
        let io = |source| AutostartError::Io {
            path: self.path.clone(),
            source,
        };
        if on && self.system_runs(command)? {
            // The system entry already does it: a user file would only mask it.
            return match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(io(e)),
                _ => Ok(()),
            };
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        std::fs::write(&self.path, desktop_file(on, command)).map_err(io)
    }

    fn program(&self) -> Result<Option<PathBuf>, AutostartError> {
        Ok(self
            .effective_text()?
            .and_then(|text| self.program_of(&text)))
    }

    fn repeats_system(&self, command: &Command) -> Result<bool, AutostartError> {
        Ok(self.user_text()?.is_some_and(|text| enabled(&text)) && self.system_runs(command)?)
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

/// The `[Desktop Entry]` group's `Exec` value, with the value escapes (`\s`, `\n`, `\t`,
/// `\r`, `\\`) undone.
fn exec_value(text: &str) -> Option<String> {
    let mut in_entry = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !in_entry || key.trim() != "Exec" {
            continue;
        }
        let mut out = String::new();
        let mut chars = value.trim().chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('s') => out.push(' '),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        }
        return Some(out);
    }
    None
}

/// The program `Exec` runs: its first argument, unquoted, with `%%` as `%`. The reverse of
/// [`exec_arg`].
fn exec_program(text: &str) -> Option<String> {
    let exec = exec_value(text)?;
    let exec = exec.trim_start();
    let mut program = String::new();
    let mut chars = exec.chars().peekable();
    if exec.starts_with('"') {
        chars.next();
        loop {
            match chars.next()? {
                '"' => break,
                '\\' => program.push(chars.next()?),
                c => program.push(c),
            }
        }
    } else {
        program.extend(chars.take_while(|c| !c.is_whitespace()));
    }
    let program = program.replace("%%", "%");
    (!program.is_empty()).then_some(program)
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

    /// A user folder and a system folder under `root`, with `root/bin` as `PATH`.
    fn entry_in(root: &Path) -> XdgEntry {
        XdgEntry::new(
            root.join("autostart"),
            vec![root.join("xdg").join("autostart")],
            vec![root.join("bin")],
        )
    }

    /// The package's system-wide entry, as `packaging/linux/` installs it.
    const PACKAGE_ENTRY: &str =
        include_str!("../../../../packaging/linux/jcontrol-autostart.desktop");

    /// `root` with the package's entry installed and its binary in `root/bin`.
    fn with_package(root: &Path) -> Command {
        let system = root.join("xdg").join("autostart");
        std::fs::create_dir_all(&system).expect("system dir");
        std::fs::write(system.join(FILE), PACKAGE_ENTRY).expect("system entry");
        std::fs::create_dir_all(root.join("bin")).expect("bin");
        let exe = root.join("bin").join("jcontrol");
        std::fs::write(&exe, b"").expect("exe");
        Command { exe }
    }

    #[test]
    fn the_system_folders_follow_xdg_config_dirs() {
        assert_eq!(
            system_dirs(env(&[("XDG_CONFIG_DIRS", "/a:rel:/b")])),
            vec![PathBuf::from("/a/autostart"), PathBuf::from("/b/autostart")]
        );
        assert_eq!(
            system_dirs(env(&[])),
            vec![PathBuf::from("/etc/xdg/autostart")]
        );
    }

    #[test]
    fn on_off_and_on_again() {
        let dir = tempfile::tempdir().expect("tempdir");
        let entry = entry_in(dir.path());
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
        let entry = XdgEntry::new(dir.path().to_owned(), Vec::new(), Vec::new());
        assert!(matches!(entry.is_on(), Err(AutostartError::Io { .. })));
    }

    #[test]
    fn the_program_round_trips_through_exec() {
        for exe in ["/usr/bin/jcontrol", "/a b/j$c\\x`y\"z/100%"] {
            let text = desktop_file(true, &command(exe));
            assert_eq!(exec_program(&text).as_deref(), Some(exe));
        }
        assert_eq!(
            exec_program("[Desktop Entry]\nExec=jcontrol --autostart\n").as_deref(),
            Some("jcontrol")
        );
        assert_eq!(exec_program("[Desktop Entry]\nName=x\n"), None);
        assert_eq!(exec_program("[Desktop Entry]\nExec=\"/unclosed\n"), None);
    }

    #[test]
    fn the_program_is_read_from_the_user_file_then_the_system_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let entry = entry_in(dir.path());
        assert_eq!(entry.program().expect("none"), None);
        let package = with_package(dir.path());
        // A bare name is looked up in PATH.
        assert_eq!(entry.program().expect("system"), Some(package.exe.clone()));
        assert!(entry.is_on().expect("system entry is on"));
        entry.set(false, &package).expect("off");
        entry.set(true, &command("/home/me/jcontrol")).expect("on");
        assert_eq!(
            entry.program().expect("user"),
            Some(PathBuf::from("/home/me/jcontrol"))
        );
    }

    /// #77: a user entry for an unpacked binary masked the package's entry.
    #[test]
    fn on_gives_way_to_a_system_entry_running_this_program() {
        let dir = tempfile::tempdir().expect("tempdir");
        let entry = entry_in(dir.path());
        let user_file = dir.path().join("autostart").join(FILE);
        // An unpacked copy ran first and wrote its own entry.
        entry.set(true, &command("/home/me/jcontrol")).expect("on");
        let package = with_package(dir.path());
        assert!(entry.repeats_system(&package).expect("read"));
        entry.set(true, &package).expect("on");
        assert!(!user_file.exists());
        assert!(entry.is_on().expect("read"));
        // Off still hides the system entry.
        entry.set(false, &package).expect("off");
        assert!(user_file.exists());
        assert!(!entry.is_on().expect("read"));
        entry.set(true, &package).expect("on");
        assert!(!user_file.exists());
    }

    #[test]
    fn a_user_file_only_repeating_the_system_entry_repeats_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let entry = entry_in(dir.path());
        let package = with_package(dir.path());
        // Written before the package was installed.
        std::fs::create_dir_all(dir.path().join("autostart")).expect("dir");
        std::fs::write(
            dir.path().join("autostart").join(FILE),
            desktop_file(true, &package),
        )
        .expect("user file");
        assert!(entry.repeats_system(&package).expect("read"));
        // An off user file is the user's choice, not a repeat.
        std::fs::write(
            dir.path().join("autostart").join(FILE),
            desktop_file(false, &package),
        )
        .expect("user file");
        assert!(!entry.repeats_system(&package).expect("read"));
        // A system entry running another program isn't this one's.
        assert!(
            !entry
                .repeats_system(&command("/home/me/jcontrol"))
                .expect("read")
        );
    }
}
