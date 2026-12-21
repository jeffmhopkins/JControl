//! The launcher lookup on macOS, from `libproc`: `proc_pidinfo` for a process's parent and
//! start time, `proc_pidpath` for its executable.

#![expect(
    unsafe_code,
    reason = "libproc's proc_pidinfo and proc_pidpath fill a caller's buffer"
)]

use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};

use libc::{PROC_PIDPATHINFO_MAXSIZE, PROC_PIDTBSDINFO, c_int, proc_bsdinfo};
use tokio::net::UnixStream;

use super::Processes;

/// `launchd`'s process id. A process whose parent has exited is handed to it.
const LAUNCHD: u32 = 1;

/// The process id of the program on `stream`'s other end, from `LOCAL_PEEREPID`.
///
/// # Errors
///
/// The OS's error, or [`io::ErrorKind::NotFound`] when it gives no process id.
pub fn peer_pid(stream: &UnixStream) -> io::Result<u32> {
    let pid = stream
        .peer_cred()?
        .pid()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no peer process id"))?;
    u32::try_from(pid).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad process id"))
}

/// `libproc`.
pub(super) struct Os;

/// A process id as `libproc` takes it.
fn c_pid(pid: u32) -> io::Result<c_int> {
    c_int::try_from(pid).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "bad process id"))
}

/// The OS's last error, with "no such process" as [`io::ErrorKind::NotFound`], which the walk
/// reads as an exited process.
fn last_error() -> io::Error {
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        io::Error::new(io::ErrorKind::NotFound, error)
    } else {
        error
    }
}

/// The process's BSD info: its parent and when it started.
fn bsd_info(pid: u32) -> io::Result<proc_bsdinfo> {
    let pid = c_pid(pid)?;
    // SAFETY: `proc_bsdinfo` is a C struct of integers and byte arrays, for which all zero
    // bytes are a valid value.
    let mut info: proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = c_int::try_from(size_of::<proc_bsdinfo>())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "proc_bsdinfo's size"))?;
    // SAFETY: `info` is a valid, writable `proc_bsdinfo` of `size` bytes, the most
    // `PROC_PIDTBSDINFO` writes.
    let written =
        unsafe { libc::proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    if written <= 0 {
        return Err(last_error());
    }
    if written != size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a short proc_bsdinfo",
        ));
    }
    Ok(info)
}

/// The parent the walk is given: `launchd`, which adopts a process whose parent exited and
/// never starts an MCP client's `jcontrol mcp`, reads as no parent at all.
fn parent_of(ppid: u32) -> u32 {
    if ppid == LAUNCHD { 0 } else { ppid }
}

/// A start time in microseconds since the epoch.
fn microseconds(seconds: u64, micros: u64) -> u64 {
    seconds.saturating_mul(1_000_000).saturating_add(micros)
}

impl Processes for Os {
    fn parent(&self, pid: u32) -> io::Result<u32> {
        Ok(parent_of(bsd_info(pid)?.pbi_ppid))
    }

    fn exe(&self, pid: u32) -> io::Result<PathBuf> {
        let pid = c_pid(pid)?;
        let mut path = vec![0_u8; PROC_PIDPATHINFO_MAXSIZE as usize];
        let len = u32::try_from(path.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "path buffer's size"))?;
        // SAFETY: `path` is a writable buffer of `len` bytes, and `proc_pidpath` writes at
        // most that many.
        let written = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), len) };
        let written = usize::try_from(written).unwrap_or(0);
        if written == 0 {
            return Err(last_error());
        }
        path.truncate(written);
        Ok(PathBuf::from(OsString::from_vec(path)))
    }

    fn started(&self, pid: u32) -> io::Result<u64> {
        let info = bsd_info(pid)?;
        Ok(microseconds(info.pbi_start_tvsec, info.pbi_start_tvusec))
    }

    fn publisher(&self, _: &Path) -> Option<String> {
        None
    }

    /// The same file once symbolic links are followed: `proc_pidpath` gives the real path,
    /// and `current_exe` may not.
    fn same_exe(&self, a: &Path, b: &Path) -> bool {
        match (a.canonicalize(), b.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => a == b,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{LauncherError, walk};
    use super::*;

    #[test]
    fn launchd_is_no_parent_and_start_times_order() {
        assert_eq!(parent_of(LAUNCHD), 0);
        assert_eq!(parent_of(4242), 4242);
        assert!(microseconds(10, 999_999) < microseconds(11, 0));
    }

    #[test]
    fn this_process_is_the_launcher_of_a_child_it_starts() {
        // The child runs `sleep`, so the walk is told `sleep` is jcontrol; its launcher is
        // this test process, whose executable libproc names.
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("sleep starts");
        let pid = child.id();
        let sleep = Os.exe(pid).expect("the child's executable");
        let found = walk(&Os, pid, &sleep);
        let _ = child.kill();
        let _ = child.wait();
        let me = std::env::current_exe()
            .expect("this executable")
            .canonicalize()
            .expect("a real path");
        let found = found.expect("found");
        assert_eq!(
            found
                .path
                .map(|path| Path::new(&path).canonicalize().expect("real")),
            Some(me)
        );
        assert_eq!(found.publisher, None);
        // And a peer that isn't the expected executable is refused.
        assert!(matches!(
            walk(
                &Os,
                std::process::id(),
                Path::new("/usr/local/bin/jcontrol")
            ),
            Err(LauncherError::NotJControl(_))
        ));
    }

    #[test]
    fn a_process_that_exited_is_not_found() {
        let mut child = std::process::Command::new("true")
            .spawn()
            .expect("true starts");
        let pid = child.id();
        child.wait().expect("true ends");
        let err = Os.started(pid).expect_err("no such process");
        assert_eq!(err.kind(), io::ErrorKind::NotFound, "{err}");
    }

    #[tokio::test]
    async fn the_peer_of_a_socket_is_found() {
        let (a, _b) = UnixStream::pair().expect("pair");
        assert_eq!(peer_pid(&a).expect("pid"), std::process::id());
    }
}
