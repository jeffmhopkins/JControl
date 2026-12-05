//! Start at sign-in: a per-user entry that starts JControl when the user signs in. On
//! Windows it is a value under `HKCU\...\CurrentVersion\Run`; on Linux an XDG autostart
//! file, `jcontrol.desktop` in `~/.config/autostart`. No admin rights either way.
//!
//! It is on by default: the first run turns it on and leaves a marker in the config folder,
//! so a later run never turns it back on after the user turned it off. The entry itself is
//! the setting; This PC's switch reads and writes it here.

#[cfg(target_os = "linux")]
mod linux;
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
        all(not(test), any(windows, target_os = "linux")),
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
}

/// This user's entry on this OS.
fn entry() -> Result<Box<dyn Entry>, AutostartError> {
    #[cfg(target_os = "linux")]
    {
        let dir = linux::autostart_dir(|name| std::env::var_os(name))
            .ok_or(AutostartError::NoConfigDir)?;
        Ok(Box::new(linux::XdgEntry::new(dir)))
    }
    #[cfg(windows)]
    {
        Ok(Box::new(windows::RunEntry::current_user()))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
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
    entry()?.set(on, &Command::current()?)?;
    // The user chose: the first-run default must never undo it.
    write_marker(&marker_path()?)
}

/// Whether this run was started by the sign-in entry, which passes [`AUTOSTART_ARG`]: the
/// window then starts hidden in the tray.
pub(crate) fn started_at_sign_in() -> bool {
    std::env::args_os().skip(1).any(|a| a == AUTOSTART_ARG)
}

/// Applies the default, on, the first time JControl runs for this user. Run once at start.
///
/// # Errors
/// When the entry or the marker can't be read or written.
pub(crate) fn apply_default() -> Result<(), AutostartError> {
    apply_default_with(&*entry()?, &Command::current()?, &marker_path()?)
}

/// [`apply_default`] for this entry, command and marker file.
fn apply_default_with(
    entry: &dyn Entry,
    command: &Command,
    marker: &Path,
) -> Result<(), AutostartError> {
    if marker.exists() {
        return Ok(());
    }
    entry.set(true, command)?;
    write_marker(marker)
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
        writes: RefCell<u32>,
    }

    impl Entry for Fake {
        fn is_on(&self) -> Result<bool, AutostartError> {
            Ok(*self.on.borrow())
        }
        fn set(&self, on: bool, _: &Command) -> Result<(), AutostartError> {
            *self.on.borrow_mut() = on;
            *self.writes.borrow_mut() += 1;
            Ok(())
        }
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
        apply_default_with(&entry, &command(), &marker).expect("default");
        assert!(entry.is_on().expect("read"));
        assert!(marker.exists());
    }

    #[test]
    fn a_later_run_leaves_the_users_choice_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join(MARKER);
        write_marker(&marker).expect("marker");
        let entry = Fake::default();
        apply_default_with(&entry, &command(), &marker).expect("default");
        assert!(!entry.is_on().expect("read"));
        assert_eq!(*entry.writes.borrow(), 0);
    }
}
