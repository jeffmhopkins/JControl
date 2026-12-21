//! Start at sign-in: a per-user entry that starts JControl when the user signs in. On
//! Windows it is a value under `HKCU\...\CurrentVersion\Run`; on Linux an XDG autostart
//! file, `jcontrol.desktop` in `~/.config/autostart`; on macOS a LaunchAgent in
//! `~/Library/LaunchAgents`. No admin rights on any.
//!
//! It is on by default: the first run turns it on and leaves a marker in the config folder,
//! so a later run never turns it back on after the user turned it off. The entry itself is
//! the setting; This PC's switch reads and writes it here.
//!
//! The entry follows the running program: each start that finds it on but running another
//! path rewrites it, so moving or installing JControl doesn't leave it pointing at the old
//! copy. A build under a Cargo `target` folder never touches it, so `cargo run` doesn't
//! register itself.

#[cfg(target_os = "linux")]
mod linux;
// Plain file handling: tested on every OS.
#[cfg(any(target_os = "macos", test))]
mod macos;
#[cfg(windows)]
mod windows;

use std::io;
use std::path::{Path, PathBuf};

use jc_core::settings::config_dir;

/// The argument the entry starts JControl with, so a run can tell it was started at sign-in.
pub(crate) const AUTOSTART_ARG: &str = "--autostart";

/// The marker file in the config folder: the first run's default has been applied.
const MARKER: &str = "autostart-default-applied";

/// Why the entry couldn't be read or written.
#[derive(Debug, thiserror::Error)]
pub(crate) enum AutostartError {
    /// This OS has no sign-in entry JControl knows how to write.
    #[cfg_attr(
        all(not(test), any(windows, target_os = "linux", target_os = "macos")),
        expect(dead_code, reason = "only other OSes build without an entry")
    )]
    #[error("starting at sign-in isn't supported on this OS")]
    Unsupported,
    /// The environment names no config folder for the entry or the marker.
    #[error("no config folder: set HOME, XDG_CONFIG_HOME or APPDATA")]
    NoConfigDir,
    /// The running program's own path couldn't be found.
    #[error("couldn't find the path of jcontrol itself")]
    NoExe(#[source] io::Error),
    /// The running program is a development build, which is never registered.
    #[error("{0} is a development build under a Cargo target folder, so it isn't registered")]
    DevBuild(PathBuf),
    /// A file couldn't be read or written.
    #[error("couldn't write {path}")]
    Io {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        #[source]
        source: io::Error,
    },
    /// The registry refused a read or write.
    #[cfg(windows)]
    #[error("the registry refused: {0}")]
    Registry(#[from] windows_result::Error),
}

/// What the entry runs: this program, with [`AUTOSTART_ARG`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Command {
    /// The program's absolute path.
    pub exe: PathBuf,
}

impl Command {
    /// The running program.
    fn current() -> Result<Self, AutostartError> {
        std::env::current_exe()
            .map(|exe| Command { exe })
            .map_err(AutostartError::NoExe)
    }
}

/// One OS's sign-in entry.
pub(crate) trait Entry {
    /// Whether the entry is there and turned on.
    ///
    /// # Errors
    /// When the entry exists but can't be read.
    fn is_on(&self) -> Result<bool, AutostartError>;

    /// Turns the entry on, running `command`, or off.
    ///
    /// # Errors
    /// When the entry can't be written.
    fn set(&self, on: bool, command: &Command) -> Result<(), AutostartError>;

    /// The program the entry runs, or `None` when there is no entry or no program in it.
    ///
    /// # Errors
    /// When the entry exists but can't be read.
    fn program(&self) -> Result<Option<PathBuf>, AutostartError>;

    /// Whether the user's own entry is on while a system-wide one already runs `command`, so
    /// the user's only masks it and should give way. Only Linux has system-wide entries.
    ///
    /// # Errors
    /// When an entry exists but can't be read.
    fn repeats_system(&self, _command: &Command) -> Result<bool, AutostartError> {
        Ok(false)
    }
}

/// This user's entry on this OS.
fn entry() -> Result<Box<dyn Entry>, AutostartError> {
    #[cfg(target_os = "linux")]
    {
        let var = |name: &str| std::env::var_os(name);
        let dir = linux::autostart_dir(var).ok_or(AutostartError::NoConfigDir)?;
        let search = var("PATH")
            .map(|path| std::env::split_paths(&path).collect())
            .unwrap_or_default();
        Ok(Box::new(linux::XdgEntry::new(
            dir,
            linux::system_dirs(var),
            search,
        )))
    }
    #[cfg(windows)]
    {
        Ok(Box::new(windows::RunEntry::current_user()))
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
            .ok_or(AutostartError::NoConfigDir)?;
        Ok(Box::new(macos::LaunchAgent::new(&macos::agents_dir(&home))))
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        Err(AutostartError::Unsupported)
    }
}

/// Whether JControl starts at sign-in.
///
/// # Errors
/// When the entry can't be read.
pub(crate) fn is_on() -> Result<bool, AutostartError> {
    entry()?.is_on()
}

/// Turns starting at sign-in on or off: This PC's switch.
///
/// # Errors
/// When the entry or the marker can't be written.
pub(crate) fn set(on: bool) -> Result<(), AutostartError> {
    let command = Command::current()?;
    if on && dev_build(&command.exe) {
        return Err(AutostartError::DevBuild(command.exe));
    }
    entry()?.set(on, &command)?;
    // The user chose: the first-run default must never undo it.
    write_marker(&marker_path()?)
}

/// Whether this run was started by the sign-in entry, which passes [`AUTOSTART_ARG`]: the
/// window then starts hidden in the tray.
pub(crate) fn started_at_sign_in() -> bool {
    std::env::args_os().skip(1).any(|a| a == AUTOSTART_ARG)
}

/// What [`apply_default`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Applied {
    /// Nothing: a development build leaves the entry alone.
    DevBuild,
    /// The first run turned the entry on.
    Default,
    /// The entry was on but ran another program, or only repeated a system-wide one: it now
    /// runs this one.
    Followed,
    /// Nothing needed doing.
    Unchanged,
}

/// Applies the default, on, the first time JControl runs for this user, and points an entry
/// that is on at this program. Run once at start.
///
/// # Errors
/// When the entry or the marker can't be read or written.
pub(crate) fn apply_default() -> Result<(), AutostartError> {
    let command = Command::current()?;
    match apply_default_with(&*entry()?, &command, &marker_path()?)? {
        Applied::DevBuild => eprintln!(
            "jcontrol: leaving the sign-in entry alone: {} is a development build under a \
             Cargo target folder",
            command.exe.display()
        ),
        Applied::Followed => eprintln!(
            "jcontrol: the sign-in entry ran another copy of jcontrol; it now runs {}",
            command.exe.display()
        ),
        Applied::Default | Applied::Unchanged => {}
    }
    Ok(())
}

/// [`apply_default`] for this entry, command and marker file.
fn apply_default_with(
    entry: &dyn Entry,
    command: &Command,
    marker: &Path,
) -> Result<Applied, AutostartError> {
    // Neither the default nor the marker: the first installed run still applies it.
    if dev_build(&command.exe) {
        return Ok(Applied::DevBuild);
    }
    if !marker.exists() {
        entry.set(true, command)?;
        write_marker(marker)?;
        return Ok(Applied::Default);
    }
    // Off stays off, whatever it would run.
    if !entry.is_on()? {
        return Ok(Applied::Unchanged);
    }
    let runs_this = entry
        .program()?
        .is_some_and(|program| same_program(&program, &command.exe));
    if runs_this && !entry.repeats_system(command)? {
        return Ok(Applied::Unchanged);
    }
    entry.set(true, command)?;
    Ok(Applied::Followed)
}

/// Whether `exe` is a build under a Cargo target folder: a folder named `target` beside a
/// `Cargo.toml`, or any folder holding the `CACHEDIR.TAG` Cargo writes in its target folder
/// (which `CARGO_TARGET_DIR` may name anything).
fn dev_build(exe: &Path) -> bool {
    exe.ancestors().skip(1).any(|dir| {
        let beside_manifest = dir.file_name().is_some_and(|name| name == "target")
            && dir
                .parent()
                .is_some_and(|parent| parent.join("Cargo.toml").is_file());
        beside_manifest
            || std::fs::read_to_string(dir.join("CACHEDIR.TAG"))
                .is_ok_and(|tag| tag.contains("created by cargo"))
    })
}

/// Whether two paths name the same program: equal, equal once resolved, or, on Windows,
/// equal but for case.
fn same_program(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    if cfg!(windows) && a.as_os_str().eq_ignore_ascii_case(b.as_os_str()) {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn marker_path() -> Result<PathBuf, AutostartError> {
    config_dir()
        .map(|dir| dir.join(MARKER))
        .map_err(|_| AutostartError::NoConfigDir)
}

fn write_marker(path: &Path) -> Result<(), AutostartError> {
    let io = |source| AutostartError::Io {
        path: path.to_owned(),
        source,
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(io)?;
    }
    std::fs::write(path, b"").map_err(io)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// An entry in memory, counting writes.
    #[derive(Default)]
    struct Fake {
        on: RefCell<bool>,
        program: RefCell<Option<PathBuf>>,
        repeats_system: bool,
        writes: RefCell<u32>,
    }

    impl Fake {
        fn running(on: bool, program: &str) -> Self {
            Fake {
                on: RefCell::new(on),
                program: RefCell::new(Some(PathBuf::from(program))),
                ..Fake::default()
            }
        }
    }

    impl Entry for Fake {
        fn is_on(&self) -> Result<bool, AutostartError> {
            Ok(*self.on.borrow())
        }
        fn set(&self, on: bool, command: &Command) -> Result<(), AutostartError> {
            *self.on.borrow_mut() = on;
            *self.program.borrow_mut() = Some(command.exe.clone());
            *self.writes.borrow_mut() += 1;
            Ok(())
        }
        fn program(&self) -> Result<Option<PathBuf>, AutostartError> {
            Ok(self.program.borrow().clone())
        }
        fn repeats_system(&self, _: &Command) -> Result<bool, AutostartError> {
            Ok(self.repeats_system)
        }
    }

    /// A marker that is already there: not the first run.
    fn later_run() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join(MARKER);
        write_marker(&marker).expect("marker");
        (dir, marker)
    }

    fn command() -> Command {
        Command {
            exe: PathBuf::from("/opt/jcontrol/jcontrol"),
        }
    }

    #[test]
    fn the_first_run_turns_it_on_and_leaves_the_marker() {
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("jcontrol").join(MARKER);
        let entry = Fake::default();
        let applied = apply_default_with(&entry, &command(), &marker).expect("default");
        assert_eq!(applied, Applied::Default);
        assert!(entry.is_on().expect("read"));
        assert!(marker.exists());
    }

    #[test]
    fn a_later_run_leaves_the_users_choice_alone() {
        let (_dir, marker) = later_run();
        let entry = Fake::default();
        apply_default_with(&entry, &command(), &marker).expect("default");
        assert!(!entry.is_on().expect("read"));
        assert_eq!(*entry.writes.borrow(), 0);
    }

    #[test]
    fn an_entry_that_is_off_stays_off_whatever_it_runs() {
        let (_dir, marker) = later_run();
        let entry = Fake::running(false, "/old/jcontrol");
        let applied = apply_default_with(&entry, &command(), &marker).expect("default");
        assert_eq!(applied, Applied::Unchanged);
        assert_eq!(*entry.writes.borrow(), 0);
    }

    /// #77: the entry kept the path of whichever copy ran first.
    #[test]
    fn an_entry_running_another_copy_follows_this_one() {
        let (_dir, marker) = later_run();
        let entry = Fake::running(true, "/home/me/Downloads/jcontrol");
        let applied = apply_default_with(&entry, &command(), &marker).expect("default");
        assert_eq!(applied, Applied::Followed);
        assert!(entry.is_on().expect("read"));
        assert_eq!(
            entry.program().expect("read"),
            Some(PathBuf::from("/opt/jcontrol/jcontrol"))
        );
    }

    #[test]
    fn an_entry_with_no_program_in_it_is_rewritten() {
        let (_dir, marker) = later_run();
        let entry = Fake {
            on: RefCell::new(true),
            ..Fake::default()
        };
        let applied = apply_default_with(&entry, &command(), &marker).expect("default");
        assert_eq!(applied, Applied::Followed);
    }

    #[test]
    fn an_entry_already_running_this_copy_is_left_alone() {
        let (_dir, marker) = later_run();
        let entry = Fake::running(true, "/opt/jcontrol/jcontrol");
        let applied = apply_default_with(&entry, &command(), &marker).expect("default");
        assert_eq!(applied, Applied::Unchanged);
        assert_eq!(*entry.writes.borrow(), 0);
    }

    #[test]
    fn an_entry_repeating_the_system_one_gives_way() {
        let (_dir, marker) = later_run();
        let entry = Fake {
            repeats_system: true,
            ..Fake::running(true, "/opt/jcontrol/jcontrol")
        };
        let applied = apply_default_with(&entry, &command(), &marker).expect("default");
        assert_eq!(applied, Applied::Followed);
        assert_eq!(*entry.writes.borrow(), 1);
    }

    /// A Cargo project in `root`, with a build in its `target` folder.
    fn cargo_build(root: &Path) -> Command {
        let debug = root.join("target").join("debug");
        std::fs::create_dir_all(&debug).expect("target");
        std::fs::write(root.join("Cargo.toml"), "[workspace]\n").expect("manifest");
        Command {
            exe: debug.join("jcontrol"),
        }
    }

    /// #77: a developer's first `cargo run` registered `target/debug/jcontrol`.
    #[test]
    fn a_development_build_never_touches_the_entry() {
        let dir = tempfile::tempdir().expect("tempdir");
        let command = cargo_build(dir.path());
        let marker = dir.path().join("config").join(MARKER);
        let entry = Fake::default();
        let applied = apply_default_with(&entry, &command, &marker).expect("default");
        assert_eq!(applied, Applied::DevBuild);
        assert_eq!(*entry.writes.borrow(), 0);
        // The first installed run still applies the default.
        assert!(!marker.exists());
        // Nor does it take over an installed copy's entry.
        write_marker(&marker).expect("marker");
        let entry = Fake::running(true, "/opt/jcontrol/jcontrol");
        apply_default_with(&entry, &command, &marker).expect("default");
        assert_eq!(*entry.writes.borrow(), 0);
    }

    #[test]
    fn a_target_folder_is_told_apart() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(dev_build(&cargo_build(dir.path()).exe));
        // A custom CARGO_TARGET_DIR, known by Cargo's cache tag.
        let custom = dir.path().join("builds");
        std::fs::create_dir_all(custom.join("release")).expect("dir");
        std::fs::write(
            custom.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n\
             # This file is a cache directory tag created by cargo.\n",
        )
        .expect("tag");
        assert!(dev_build(&custom.join("release").join("jcontrol")));
        // A folder named target with no Cargo project around it is just a folder.
        let plain = dir.path().join("apps").join("target");
        std::fs::create_dir_all(&plain).expect("dir");
        assert!(!dev_build(&plain.join("jcontrol")));
        assert!(!dev_build(Path::new("/usr/bin/jcontrol")));
    }

    #[test]
    fn the_same_program_by_another_path_is_the_same() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("jcontrol");
        std::fs::write(&exe, b"").expect("exe");
        assert!(same_program(&exe, &exe));
        assert!(same_program(&dir.path().join(".").join("jcontrol"), &exe));
        assert!(!same_program(&dir.path().join("other"), &exe));
    }
}
