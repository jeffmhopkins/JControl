//! Which program started `jcontrol mcp`: the agent's MCP client, which each paired agent is
//! bound to (ADR-0018 › Decision).
//!
//! The JControl process asks the OS for the process on the local channel's other end
//! (`SO_PEERCRED` on Linux, `LOCAL_PEEREPID` on macOS, `GetNamedPipeClientProcessId` on
//! Windows), checks that it runs
//! this JControl's own executable, then walks up to its parent: the program that started it.
//! A shell or `env` in between is passed over, so a client that starts `jcontrol mcp`
//! through `cmd /c` or `sh -c` is still the one found, and a script run by any shell is not.
//! Each parent must have started before its child, or its process id was reused and the
//! launcher has exited.
//!
//! The launcher is recorded as an [`AgentLauncher`]: on Windows its executable's name and the
//! publisher of its verified Authenticode signature (or its path, when it has none); on Linux
//! and macOS its name and path. A launcher that can't be found is never trusted.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::io;
use std::path::{Path, PathBuf};

pub use jc_core::settings::AgentLauncher;

#[cfg(target_os = "linux")]
pub use linux::peer_pid;
#[cfg(target_os = "macos")]
pub use macos::peer_pid;
#[cfg(windows)]
pub use windows::peer_pid;

/// The process id of the program on `stream`'s other end. This OS has no launcher lookup,
/// so the peer is never identified and the agent is refused.
///
/// # Errors
///
/// Always [`io::ErrorKind::Unsupported`].
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn peer_pid<S>(stream: &S) -> io::Result<u32> {
    let _ = stream;
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "this OS can't identify the local channel's other end",
    ))
}

/// The most shells passed over between `jcontrol mcp` and its launcher.
const MAX_SHELLS: usize = 4;

/// Programs that only start another, passed over on the way up: shells and `env`.
const SHELLS: &[&str] = &[
    "sh",
    "bash",
    "dash",
    "zsh",
    "fish",
    "ksh",
    "env",
    "cmd",
    "powershell",
    "pwsh",
];

/// Why the launcher wasn't found. The agent is then refused, never trusted.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LauncherError {
    /// The OS wouldn't say which process is on the channel's other end.
    #[error("the local channel's other end couldn't be identified: {0}")]
    Peer(io::Error),
    /// The other end runs another program than this JControl's executable.
    #[error("the local channel's other end is {0}, not this JControl's jcontrol")]
    NotJControl(String),
    /// A process on the way up couldn't be read.
    #[error("the program that started jcontrol mcp couldn't be read: {0}")]
    Lookup(io::Error),
    /// The launcher has exited: no parent, or its process id now names a younger process.
    #[error("the program that started jcontrol mcp has exited")]
    Gone,
    /// More than [`MAX_SHELLS`] shells in a row.
    #[error("jcontrol mcp was started through too many shells")]
    TooManyShells,
    /// This OS has no launcher lookup.
    #[error("this OS can't tell which program started jcontrol mcp")]
    Unsupported,
}

/// What the walk asks of the OS about a process.
trait Processes {
    /// The process's parent's id: the process that started it, which may have exited since.
    fn parent(&self, pid: u32) -> io::Result<u32>;
    /// The process's executable.
    fn exe(&self, pid: u32) -> io::Result<PathBuf>;
    /// When the process started, in a unit that only orders processes.
    fn started(&self, pid: u32) -> io::Result<u64>;
    /// The publisher a verified code signature on `exe` names, if it has one.
    fn publisher(&self, exe: &Path) -> Option<String>;
    /// Whether `a` and `b` name the same executable.
    fn same_exe(&self, a: &Path, b: &Path) -> bool;
}

/// The launcher of the `jcontrol mcp` whose process id is `peer`, checking that it runs this
/// process's own executable. Blocks on the OS, and on Windows on checking a signature: call
/// it off the async runtime.
///
/// # Errors
///
/// [`LauncherError`] when the launcher can't be found, or the peer isn't `jcontrol`.
pub fn find(peer: u32) -> Result<AgentLauncher, LauncherError> {
    #[cfg(target_os = "linux")]
    let processes = linux::Os;
    #[cfg(target_os = "macos")]
    let processes = macos::Os;
    #[cfg(windows)]
    let processes = windows::Os;
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let processes = Unsupported;
    let me = std::env::current_exe().map_err(LauncherError::Lookup)?;
    walk(&processes, peer, &me)
}

/// An OS with no process lookup: every question fails, so the walk refuses the agent at its
/// first step.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
struct Unsupported;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
impl Processes for Unsupported {
    fn parent(&self, _pid: u32) -> io::Result<u32> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn exe(&self, _pid: u32) -> io::Result<PathBuf> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn started(&self, _pid: u32) -> io::Result<u64> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn publisher(&self, _exe: &Path) -> Option<String> {
        None
    }
    fn same_exe(&self, _a: &Path, _b: &Path) -> bool {
        false
    }
}

/// [`find`], on `processes`, with `jcontrol` the executable the peer must run.
fn walk(
    processes: &impl Processes,
    peer: u32,
    jcontrol: &Path,
) -> Result<AgentLauncher, LauncherError> {
    let peer_exe = processes.exe(peer).map_err(LauncherError::Peer)?;
    if !processes.same_exe(&peer_exe, jcontrol) {
        return Err(LauncherError::NotJControl(peer_exe.display().to_string()));
    }
    let mut child = peer;
    let mut child_started = processes.started(peer).map_err(LauncherError::Peer)?;
    for _ in 0..=MAX_SHELLS {
        let parent = processes.parent(child).map_err(LauncherError::Lookup)?;
        if parent == 0 || parent == child {
            return Err(LauncherError::Gone);
        }
        let started = processes.started(parent).map_err(gone_or_lookup)?;
        if started > child_started {
            return Err(LauncherError::Gone);
        }
        let exe = processes.exe(parent).map_err(gone_or_lookup)?;
        if !is_shell(&exe) {
            return Ok(launcher(processes, &exe));
        }
        child = parent;
        child_started = started;
    }
    Err(LauncherError::TooManyShells)
}

/// A process that can't be found has exited; anything else is a failed lookup.
fn gone_or_lookup(e: io::Error) -> LauncherError {
    if e.kind() == io::ErrorKind::NotFound {
        LauncherError::Gone
    } else {
        LauncherError::Lookup(e)
    }
}

/// Whether `exe` is a shell or `env`, by its file name without `.exe`, in any case.
fn is_shell(exe: &Path) -> bool {
    exe.file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| SHELLS.iter().any(|s| s.eq_ignore_ascii_case(stem)))
}

/// The launcher record for `exe`: its publisher when it is signed, its path when not.
fn launcher(processes: &impl Processes, exe: &Path) -> AgentLauncher {
    let name = exe.file_name().map_or_else(
        || exe.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    match processes.publisher(exe) {
        Some(publisher) => AgentLauncher {
            name,
            publisher: Some(publisher),
            path: None,
        },
        None => AgentLauncher {
            name,
            publisher: None,
            path: Some(exe.display().to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// A process table: id → (parent, executable, start).
    #[derive(Default)]
    struct Table {
        processes: HashMap<u32, (u32, &'static str, u64)>,
        signed: HashMap<&'static str, &'static str>,
    }

    impl Table {
        fn with(mut self, pid: u32, parent: u32, exe: &'static str, started: u64) -> Self {
            self.processes.insert(pid, (parent, exe, started));
            self
        }

        fn signed(mut self, exe: &'static str, publisher: &'static str) -> Self {
            self.signed.insert(exe, publisher);
            self
        }

        fn get(&self, pid: u32) -> io::Result<(u32, &'static str, u64)> {
            self.processes
                .get(&pid)
                .copied()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        }
    }

    impl Processes for Table {
        fn parent(&self, pid: u32) -> io::Result<u32> {
            Ok(self.get(pid)?.0)
        }

        fn exe(&self, pid: u32) -> io::Result<PathBuf> {
            Ok(PathBuf::from(self.get(pid)?.1))
        }

        fn started(&self, pid: u32) -> io::Result<u64> {
            Ok(self.get(pid)?.2)
        }

        fn publisher(&self, exe: &Path) -> Option<String> {
            self.signed
                .iter()
                .find(|(path, _)| Path::new(path) == exe)
                .map(|(_, publisher)| (*publisher).to_owned())
        }

        fn same_exe(&self, a: &Path, b: &Path) -> bool {
            a == b
        }
    }

    const JCONTROL: &str = "/opt/jcontrol/jcontrol";

    #[test]
    fn the_launcher_is_the_parent_of_jcontrol_mcp() {
        let table = Table::default()
            .with(10, 1, "/usr/bin/node", 100)
            .with(20, 10, JCONTROL, 200);
        let found = walk(&table, 20, Path::new(JCONTROL)).expect("found");
        assert_eq!(
            found,
            AgentLauncher {
                name: "node".into(),
                publisher: None,
                path: Some("/usr/bin/node".into()),
            }
        );
    }

    #[test]
    fn a_signed_launcher_is_recorded_by_its_publisher_not_its_path() {
        // A forward-slash path, so the test reads the same on every OS.
        let claude = "/Users/u/AppData/Local/AnthropicClaude/app-1.2.3/Claude.exe";
        let table = Table::default()
            .with(10, 1, claude, 100)
            .with(20, 10, JCONTROL, 200)
            .signed(claude, "Anthropic, PBC");
        let found = walk(&table, 20, Path::new(JCONTROL)).expect("found");
        assert_eq!(found.publisher.as_deref(), Some("Anthropic, PBC"));
        assert_eq!(found.path, None);
        assert_eq!(found.to_string(), "Claude.exe, signed by Anthropic, PBC");
    }

    #[test]
    fn shells_in_between_are_passed_over() {
        let table = Table::default()
            .with(10, 1, "/usr/bin/node", 100)
            .with(11, 10, "/bin/sh", 110)
            .with(12, 11, "/usr/bin/env", 120)
            .with(20, 12, JCONTROL, 200);
        let found = walk(&table, 20, Path::new(JCONTROL)).expect("found");
        assert_eq!(found.path.as_deref(), Some("/usr/bin/node"));
        let table = Table::default()
            .with(10, 1, "/Windows/System32/CMD.EXE", 100)
            .with(20, 10, JCONTROL, 200);
        // Only shells, all the way up, never stand for the launcher.
        assert!(walk(&table, 20, Path::new(JCONTROL)).is_err());
    }

    #[test]
    fn a_mac_client_through_zsh_is_found_by_its_bundle_path() {
        // An MCP client in an app bundle starts `jcontrol mcp` through the user's zsh.
        let client = "/Applications/Claude.app/Contents/MacOS/Claude";
        let jcontrol = "/Applications/JControl.app/Contents/MacOS/jcontrol";
        let table = Table::default()
            .with(500, 1, client, 1_000)
            .with(600, 500, "/bin/zsh", 2_000)
            .with(700, 600, jcontrol, 3_000);
        let found = walk(&table, 700, Path::new(jcontrol)).expect("found");
        assert_eq!(found.name, "Claude");
        assert_eq!(found.path.as_deref(), Some(client));
        // Once the client exits, the shell is handed to launchd, which reads as no parent.
        let table = Table::default()
            .with(600, 0, "/bin/zsh", 2_000)
            .with(700, 600, jcontrol, 3_000);
        assert!(matches!(
            walk(&table, 700, Path::new(jcontrol)),
            Err(LauncherError::Gone)
        ));
    }

    #[test]
    fn too_many_shells_are_refused() {
        let mut table = Table::default().with(1, 0, "/usr/bin/node", 1);
        for pid in 2..=(2 + u32::try_from(MAX_SHELLS).expect("small")) {
            table = table.with(pid, pid - 1, "/bin/bash", u64::from(pid));
        }
        let peer = 100;
        table = table.with(
            peer,
            2 + u32::try_from(MAX_SHELLS).expect("small"),
            JCONTROL,
            1000,
        );
        assert!(matches!(
            walk(&table, peer, Path::new(JCONTROL)),
            Err(LauncherError::TooManyShells)
        ));
    }

    #[test]
    fn a_peer_that_isnt_jcontrol_is_refused() {
        // A program that opens the channel itself, with a stolen key, is not jcontrol mcp.
        let table =
            Table::default()
                .with(10, 1, "/usr/bin/node", 100)
                .with(20, 10, "/home/u/steal", 200);
        assert!(matches!(
            walk(&table, 20, Path::new(JCONTROL)),
            Err(LauncherError::NotJControl(_))
        ));
    }

    #[test]
    fn a_launcher_that_exited_is_never_a_younger_process_with_its_id() {
        // The launcher exited and its id went to a process started after jcontrol mcp.
        let table = Table::default()
            .with(10, 1, "/usr/bin/node", 300)
            .with(20, 10, JCONTROL, 200);
        assert!(matches!(
            walk(&table, 20, Path::new(JCONTROL)),
            Err(LauncherError::Gone)
        ));
        // Or nothing has its id now.
        let table = Table::default().with(20, 10, JCONTROL, 200);
        assert!(matches!(
            walk(&table, 20, Path::new(JCONTROL)),
            Err(LauncherError::Gone)
        ));
    }
}
