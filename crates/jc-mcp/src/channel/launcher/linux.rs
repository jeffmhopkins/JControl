//! The launcher lookup on Linux, from `/proc`.

use std::io;
use std::path::{Path, PathBuf};

use tokio::net::UnixStream;

use super::Processes;

/// The process id of the program on `stream`'s other end, from `SO_PEERCRED`.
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

/// `/proc`.
pub(super) struct Os;

/// What the walk reads of `/proc/<pid>/stat`: the parent's id and the start time, in clock
/// ticks since boot.
fn stat(pid: u32) -> io::Result<(u32, u64)> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    parse_stat(&text).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad stat"))
}

/// The parent and start time from a `stat` line. The command name, field 2, is in
/// parentheses and may hold spaces or `)`, so the fields are counted from its last `)`:
/// field 4 is the parent, field 22 the start time.
fn parse_stat(text: &str) -> Option<(u32, u64)> {
    let (_, rest) = text.rsplit_once(')')?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let parent = fields.get(1)?.parse().ok()?;
    let started = fields.get(19)?.parse().ok()?;
    Some((parent, started))
}

/// `path` without the ` (deleted)` the kernel adds once a running executable was replaced,
/// as a package update does.
fn undeleted(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|p| p.strip_suffix(" (deleted)")) {
        Some(kept) => PathBuf::from(kept),
        None => path,
    }
}

impl Processes for Os {
    fn parent(&self, pid: u32) -> io::Result<u32> {
        Ok(stat(pid)?.0)
    }

    fn exe(&self, pid: u32) -> io::Result<PathBuf> {
        std::fs::read_link(format!("/proc/{pid}/exe")).map(undeleted)
    }

    fn started(&self, pid: u32) -> io::Result<u64> {
        Ok(stat(pid)?.1)
    }

    fn publisher(&self, _: &Path) -> Option<String> {
        None
    }

    fn same_exe(&self, a: &Path, b: &Path) -> bool {
        undeleted(a.to_path_buf()) == undeleted(b.to_path_buf())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{LauncherError, walk};
    use super::*;

    #[test]
    fn a_stat_line_with_spaces_and_parentheses_in_its_name_parses() {
        let line = "4242 (my (odd) prog) S 17 4242 4242 0 -1 4194560 120 0 0 0 1 2 0 0 20 0 1 0 \
                    987654 1000000 200 18446744073709551615 0 0 0 0 0 0 0 0 0 0 0 0 17 3 0 0";
        assert_eq!(parse_stat(line), Some((17, 987_654)));
        assert_eq!(parse_stat("garbage"), None);
    }

    #[test]
    fn a_replaced_executable_is_still_itself() {
        assert_eq!(
            undeleted(PathBuf::from("/usr/bin/jcontrol (deleted)")),
            Path::new("/usr/bin/jcontrol")
        );
        assert!(Os.same_exe(
            Path::new("/usr/bin/jcontrol (deleted)"),
            Path::new("/usr/bin/jcontrol")
        ));
    }

    #[test]
    fn this_process_is_the_launcher_of_a_child_it_starts() {
        // The child runs `sleep`, so the walk is told `sleep` is jcontrol; its launcher is
        // this test process, whose executable /proc names.
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("sleep starts");
        let pid = child.id();
        let sleep = Os.exe(pid).expect("the child's executable");
        let found = walk(&Os, pid, &sleep);
        let _ = child.kill();
        let _ = child.wait();
        let me = std::env::current_exe().expect("this executable");
        let found = found.expect("found");
        assert_eq!(found.path.as_deref(), Some(me.to_str().expect("UTF-8")));
        assert_eq!(found.publisher, None);
        // And a peer that isn't the expected executable is refused.
        assert!(matches!(
            walk(&Os, std::process::id(), Path::new("/usr/bin/jcontrol")),
            Err(LauncherError::NotJControl(_))
        ));
    }

    #[tokio::test]
    async fn the_peer_of_a_socket_is_found() {
        let (a, _b) = UnixStream::pair().expect("pair");
        assert_eq!(peer_pid(&a).expect("pid"), std::process::id());
    }
}
