//! The agent audit log (ADR-0017): one line per agent request this PC acted on or refused.
//!
//! The log is an append-only text file in the user's data folder ([`audit_path`]). Each line
//! records the time, the agent, the PC the request came from, the action, its target and
//! the outcome. It never holds screenshot pixels or typed text: only an image's size and the
//! number of characters typed. [`AuditLog::prune`] deletes entries older than [`RETENTION`],
//! and [`AuditLog::latest`] reads the newest ones for the MCP page.

mod line;
mod paths;

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::settings::{AgentSwitch, Fingerprint};

pub use paths::{AUDIT_FILE, audit_path, data_dir};

/// How long an entry is kept: 30 days.
pub const RETENTION: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// The size of a screenshot handed to an agent, in pixels. The pixels themselves are never
/// logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageSize {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// What the agent asked for: one per MCP tool, carrying only sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditAction {
    /// `list_pcs`.
    ListPcs,
    /// `list_monitors`.
    ListMonitors,
    /// `screenshot`, with the image's size once one was taken.
    Screenshot {
        /// The image's size, or `None` when none was taken (refused or failed).
        size: Option<ImageSize>,
    },
    /// `mouse_move`.
    MouseMove,
    /// `mouse_click`.
    MouseClick,
    /// `mouse_drag`.
    MouseDrag,
    /// `scroll`.
    Scroll,
    /// `key_press`.
    KeyPress,
    /// `type_text`, with how many characters were asked for; never the text.
    TypeText {
        /// The number of characters.
        chars: u32,
    },
    /// A `jcontrol mcp` connecting as the agent: logged only when it is refused, for its
    /// launcher (ADR-0018).
    Connect,
    /// `set_clipboard`, with how many characters were asked for; never the text (ADR-0019).
    SetClipboard {
        /// The number of characters.
        chars: u32,
    },
    /// `set_clipboard` with an image, with its size once it arrived; never its pixels
    /// (ADR-0019).
    SetClipboardImage {
        /// The image's size, or `None` when none arrived or it was refused.
        size: Option<ImageSize>,
    },
    /// `send_file`, with the file's length; never its name or content (ADR-0019).
    SendFile {
        /// The file's length in bytes.
        bytes: u64,
    },
    /// `list_windows`, with how many windows were listed; never their titles or programs
    /// (ADR-0022).
    ListWindows {
        /// The number of windows, or `None` when none were listed (refused or failed).
        count: Option<u32>,
    },
    /// `screenshot_window`, with the image's size once one was taken; never the window's
    /// title, program or id (ADR-0025).
    ScreenshotWindow {
        /// The image's size, or `None` when none was taken (refused or failed).
        size: Option<ImageSize>,
    },
    /// `focus_window`; never the window's title, program or id (ADR-0025).
    FocusWindow,
}

/// Where the request was aimed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuditTarget {
    /// The PC acted on.
    pub pc: Fingerprint,
    /// The monitor, by its index in that PC's monitor list, when the action names one.
    pub monitor: Option<u32>,
}

/// What this PC did with the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditOutcome {
    /// Acted on it.
    Done,
    /// Refused by this switch.
    Refused(AgentSwitch),
    /// Refused because the agent isn't approved on this PC or a PC it is paired with.
    NotApproved,
    /// Allowed, but acting on it failed.
    Failed,
    /// Refused because the program that started the agent isn't the one it was paired from,
    /// or couldn't be identified (ADR-0018).
    WrongLauncher,
    /// Refused because a network agent's key came from another machine than the one it was
    /// paired from (ADR-0024).
    WrongMachine,
    /// A network agent's connection refused because it speaks another protocol version
    /// (ADR-0024). Its `agent` is the machine's fingerprint, since the agent's key never
    /// arrived.
    WrongVersion,
}

/// The machine a network agent's request came from (ADR-0024).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditMachine {
    /// Its name, as it gave it.
    pub name: String,
    /// The address it connected from, as last seen by the PC it paired with.
    pub address: String,
}

/// One logged agent request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    /// When it arrived. Kept to the millisecond.
    pub time: SystemTime,
    /// The agent's fingerprint.
    pub agent: Fingerprint,
    /// The agent's name, as paired.
    pub agent_name: String,
    /// The PC the request came from: the one the agent runs on.
    pub source_pc: Fingerprint,
    /// The action asked for.
    pub action: AuditAction,
    /// Its target.
    pub target: AuditTarget,
    /// What came of it.
    pub outcome: AuditOutcome,
    /// For a network agent, the machine it runs on (ADR-0024).
    pub machine: Option<AuditMachine>,
}

/// An audit log failure.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AuditError {
    /// The environment names no data folder (`LOCALAPPDATA` on Windows, `XDG_DATA_HOME` or
    /// `HOME` elsewhere).
    #[error("no data folder: the environment names none")]
    NoDataDir,
    /// The log couldn't be read.
    #[error("cannot read audit log {path}")]
    Read {
        /// The log file.
        path: PathBuf,
        /// The I/O error.
        #[source]
        source: io::Error,
    },
    /// The log couldn't be written.
    #[error("cannot write audit log {path}")]
    Write {
        /// The log file.
        path: PathBuf,
        /// The I/O error.
        #[source]
        source: io::Error,
    },
}

/// The audit log file at one path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditLog {
    path: PathBuf,
}

impl AuditLog {
    /// The log at `path`. Nothing is opened until it is used.
    #[must_use]
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// This user's log, in the data folder named by the running process's environment.
    ///
    /// # Errors
    /// [`AuditError::NoDataDir`] when the environment names no data folder.
    pub fn for_user() -> Result<Self, AuditError> {
        audit_path().map(Self::at)
    }

    /// The log file's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends `entry` as one line, creating the file and its folder if needed. On Unix a
    /// new file is readable by its owner only.
    ///
    /// # Errors
    /// When the file can't be opened or written.
    pub fn append(&self, entry: &AuditEntry) -> Result<(), AuditError> {
        let text = line::encode(entry);
        self.ensure_dir()?;
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        owner_only(&mut options);
        let mut file = options.open(&self.path).map_err(|e| self.write_err(e))?;
        file.write_all(text.as_bytes())
            .map_err(|e| self.write_err(e))
    }

    /// Every entry, oldest first. A line that can't be read, such as one cut short by a
    /// crash, is skipped. A log that doesn't exist yet is empty.
    ///
    /// # Errors
    /// When the file exists but can't be read.
    pub fn entries(&self) -> Result<Vec<AuditEntry>, AuditError> {
        Ok(self.read()?.lines().filter_map(line::decode).collect())
    }

    /// The newest `count` entries, newest first, for the MCP page.
    ///
    /// # Errors
    /// When the file exists but can't be read.
    pub fn latest(&self, count: usize) -> Result<Vec<AuditEntry>, AuditError> {
        let mut entries = self.entries()?;
        entries.reverse();
        entries.truncate(count);
        Ok(entries)
    }

    /// Deletes entries older than [`RETENTION`] at `now`, and lines that can't be read, which
    /// can't be dated. Returns how many lines were removed. The file is replaced whole, through
    /// a temporary file beside it, and only when something is removed.
    ///
    /// # Errors
    /// When the file can't be read or replaced.
    pub fn prune(&self, now: SystemTime) -> Result<usize, AuditError> {
        let text = self.read()?;
        let cutoff = now.checked_sub(RETENTION);
        let mut kept = String::with_capacity(text.len());
        let mut removed = 0;
        for raw in text.lines() {
            let keep = line::decode(raw)
                .is_some_and(|entry| cutoff.is_none_or(|cutoff| entry.time >= cutoff));
            if keep {
                kept.push_str(raw);
                kept.push('\n');
            } else {
                removed += 1;
            }
        }
        if removed > 0 {
            self.replace(&kept)?;
        }
        Ok(removed)
    }

    fn read(&self) -> Result<String, AuditError> {
        match fs::read_to_string(&self.path) {
            Ok(text) => Ok(text),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            Err(source) => Err(AuditError::Read {
                path: self.path.clone(),
                source,
            }),
        }
    }

    fn replace(&self, text: &str) -> Result<(), AuditError> {
        let mut tmp = self.path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let written = (|| {
            let mut options = OpenOptions::new();
            options.create(true).write(true).truncate(true);
            owner_only(&mut options);
            let mut file = options.open(&tmp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::rename(&tmp, &self.path)
        })();
        if let Err(source) = written {
            // Best effort: the temporary file is useless once the replace has failed.
            let _ = fs::remove_file(&tmp);
            return Err(self.write_err(source));
        }
        Ok(())
    }

    fn ensure_dir(&self) -> Result<(), AuditError> {
        match self.path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            Some(dir) => fs::create_dir_all(dir).map_err(|e| self.write_err(e)),
            None => Ok(()),
        }
    }

    fn write_err(&self, source: io::Error) -> AuditError {
        AuditError::Write {
            path: self.path.clone(),
            source,
        }
    }
}

/// Makes a file the options create readable and writable by its owner only, on Unix. On
/// Windows the user's data folder is already private to them.
fn owner_only(options: &mut OpenOptions) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = options;
}

#[cfg(test)]
mod tests;
