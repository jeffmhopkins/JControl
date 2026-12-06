//! The Windows entry: the value `JControl` under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, through `windows-registry`, whose
//! safe API keeps this crate free of `unsafe`.
//!
//! Task Manager's Startup apps page turns an entry off without removing it, by writing a
//! value of the same name under `...\Explorer\StartupApproved\Run` whose first byte is odd.
//! Reading honours that, and turning the entry on removes it, so the switch and Task
//! Manager agree.

use std::path::PathBuf;

use windows_registry::{CURRENT_USER, Key};
use windows_result::HRESULT;

use super::{AUTOSTART_ARG, AutostartError, Command, Entry};

/// The value's name.
const VALUE: &str = "JControl";
/// The Run key, under `HKEY_CURRENT_USER`.
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Task Manager's on/off record for the Run key's values, under `HKEY_CURRENT_USER`.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
/// `ERROR_FILE_NOT_FOUND`: the key or the value isn't there.
const ERROR_FILE_NOT_FOUND: u32 = 2;

/// The entry under two keys of `HKEY_CURRENT_USER`: the Run key and its StartupApproved key.
pub(super) struct RunEntry {
    run: String,
    approved: String,
}

impl RunEntry {
    /// The user's real entry.
    pub(super) fn current_user() -> Self {
        RunEntry {
            run: RUN.to_owned(),
            approved: APPROVED.to_owned(),
        }
    }

    /// An entry under other keys, for the tests.
    #[cfg(test)]
    fn under(root: &str) -> Self {
        RunEntry {
            run: format!(r"{root}\Run"),
            approved: format!(r"{root}\StartupApproved\Run"),
        }
    }
}

impl Entry for RunEntry {
    fn is_on(&self) -> Result<bool, AutostartError> {
        let Some(run) = open(&self.run)? else {
            return Ok(false);
        };
        if absent(run.get_string(VALUE))?.is_none() {
            return Ok(false);
        }
        let Some(approved) = open(&self.approved)? else {
            return Ok(true);
        };
        // An odd first byte is Task Manager's "Disabled".
        let off = absent(approved.get_value(VALUE))?
            .and_then(|value| value.first().copied())
            .is_some_and(|first| first & 1 == 1);
        Ok(!off)
    }

    fn set(&self, on: bool, command: &Command) -> Result<(), AutostartError> {
        let run = CURRENT_USER.create(&self.run)?;
        if on {
            run.set_string(VALUE, command_line(command))?;
            // Clear a Task Manager "Disabled", so the entry really runs.
            if let Some(approved) = open_writable(&self.approved)? {
                absent(approved.remove_value(VALUE))?;
            }
        } else {
            absent(run.remove_value(VALUE))?;
        }
        Ok(())
    }

    fn program(&self) -> Result<Option<PathBuf>, AutostartError> {
        let Some(run) = open(&self.run)? else {
            return Ok(None);
        };
        Ok(absent(run.get_string(VALUE))?.and_then(|line| program(&line)))
    }
}

/// The program a command line runs: the text inside its leading quotes, or up to the first
/// space when it isn't quoted. The reverse of [`command_line`].
fn program(line: &str) -> Option<PathBuf> {
    let line = line.trim_start();
    let program = match line.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"')?.0,
        None => line.split_whitespace().next()?,
    };
    (!program.is_empty()).then(|| PathBuf::from(program))
}

/// The value's data: the program's path in quotes, then [`AUTOSTART_ARG`].
fn command_line(command: &Command) -> String {
    format!("\"{}\" {AUTOSTART_ARG}", command.exe.display())
}

/// Opens a key of `HKEY_CURRENT_USER` to read, or `None` when it isn't there.
fn open(path: &str) -> Result<Option<Key>, AutostartError> {
    absent(CURRENT_USER.open(path))
}

/// Opens a key of `HKEY_CURRENT_USER` to read and write, or `None` when it isn't there.
fn open_writable(path: &str) -> Result<Option<Key>, AutostartError> {
    absent(CURRENT_USER.options().read().write().open(path))
}

/// `Ok(None)` for a key or value that isn't there; any other error stays an error.
fn absent<T>(result: windows_registry::Result<T>) -> Result<Option<T>, AutostartError> {
    match result {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch key under `HKEY_CURRENT_USER\Software`, removed when dropped.
    struct Scratch(String);

    impl Scratch {
        fn new(test: &str) -> Self {
            Scratch(format!(
                r"Software\JControl-test-{}-{test}",
                std::process::id()
            ))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = CURRENT_USER.remove_tree(&self.0);
        }
    }

    fn command() -> Command {
        Command {
            exe: PathBuf::from(r"C:\Users\me\AppData\Local\JControl\jcontrol.exe"),
        }
    }

    #[test]
    fn on_off_and_on_again() {
        let scratch = Scratch::new("toggle");
        let entry = RunEntry::under(&scratch.0);
        assert!(!entry.is_on().expect("no key yet"));
        entry.set(true, &command()).expect("on");
        assert!(entry.is_on().expect("read"));
        let run = CURRENT_USER.open(&entry.run).expect("run key");
        assert_eq!(
            run.get_string(VALUE).expect("value"),
            r#""C:\Users\me\AppData\Local\JControl\jcontrol.exe" --autostart"#
        );
        assert_eq!(entry.program().expect("read"), Some(command().exe));
        entry.set(false, &command()).expect("off");
        assert!(!entry.is_on().expect("read"));
        assert_eq!(entry.program().expect("read"), None);
        // Off twice is still fine.
        entry.set(false, &command()).expect("off again");
    }

    #[test]
    fn task_managers_disabled_reads_off_until_turned_on() {
        let scratch = Scratch::new("approved");
        let entry = RunEntry::under(&scratch.0);
        entry.set(true, &command()).expect("on");
        let approved = CURRENT_USER.create(&entry.approved).expect("approved key");
        approved
            .set_bytes(VALUE, windows_registry::Type::Bytes, &[3, 0, 0, 0])
            .expect("disable");
        assert!(!entry.is_on().expect("read"));
        entry.set(true, &command()).expect("on");
        assert!(entry.is_on().expect("read"));
    }

    #[test]
    fn the_program_is_read_back_from_the_command_line() {
        assert_eq!(program(&command_line(&command())), Some(command().exe));
        assert_eq!(
            program(r"C:\Tools\jcontrol.exe --autostart"),
            Some(PathBuf::from(r"C:\Tools\jcontrol.exe"))
        );
        assert_eq!(program(r#""C:\unclosed"#), None);
        assert_eq!(program("  "), None);
    }
}
