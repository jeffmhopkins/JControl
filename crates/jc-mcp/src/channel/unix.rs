//! The Unix channel: a socket, mode `0600`, in a folder only the user can enter.
//!
//! - **Linux:** under `$XDG_RUNTIME_DIR`, the user's own folder, mode `0700` (XDG Base
//!   Directory spec).
//! - **macOS:** in `~/Library/Application Support/JControl`, beside the settings
//!   (ADR-0023). The listener creates that folder if it is missing and makes it mode `0700`
//!   before binding. `$TMPDIR` is not used: an MCP client may start `jcontrol mcp` without
//!   it, and macOS deletes files there that go unread for days.
//!
//! So no other user can reach the socket even for the moment before its mode is set. The
//! listener also checks each caller's user id against the socket's owner.

use std::io;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use tokio::net::{UnixListener, UnixStream};

use super::ChannelError;

/// The socket's file name inside `$XDG_RUNTIME_DIR`.
const SOCKET_NAME: &str = "jcontrol-mcp.sock";

/// A connection on the channel.
pub type Stream = UnixStream;

/// Where the channel is: the socket's path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint(PathBuf);

impl Endpoint {
    /// This user's endpoint, from the environment of the running process.
    ///
    /// # Errors
    ///
    /// [`ChannelError::NoEndpoint`] when `XDG_RUNTIME_DIR` is unset or not absolute.
    #[cfg(not(target_os = "macos"))]
    pub fn for_this_user() -> Result<Self, ChannelError> {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .ok_or(ChannelError::NoEndpoint("XDG_RUNTIME_DIR isn't set"))?;
        Ok(Self::in_dir(&dir))
    }

    /// This user's endpoint: JControl's folder under `~/Library/Application Support`.
    ///
    /// # Errors
    ///
    /// [`ChannelError::NoEndpoint`] when `HOME` is unset or not absolute.
    #[cfg(target_os = "macos")]
    pub fn for_this_user() -> Result<Self, ChannelError> {
        let dir = jc_core::settings::config_dir()
            .map_err(|_| ChannelError::NoEndpoint("HOME isn't set"))?;
        Ok(Self::in_dir(&dir))
    }

    /// The endpoint in `dir`, for tests.
    #[must_use]
    pub fn in_dir(dir: &Path) -> Self {
        Self(dir.join(SOCKET_NAME))
    }

    /// The socket's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// Connects to the JControl process.
///
/// # Errors
///
/// [`ChannelError::NotRunning`] when nothing listens, otherwise [`ChannelError::Io`].
pub async fn connect(endpoint: &Endpoint) -> Result<Stream, ChannelError> {
    UnixStream::connect(&endpoint.0)
        .await
        .map_err(|e| match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => ChannelError::NotRunning,
            _ => ChannelError::Io(e),
        })
}

/// The JControl process's end: it accepts connections from this user only. Dropping it
/// removes the socket.
#[derive(Debug)]
pub struct Listener {
    inner: UnixListener,
    path: PathBuf,
    owner: u32,
}

impl Listener {
    /// Listens at `endpoint`. A socket left by a JControl that has exited is replaced; one a
    /// running JControl answers on is not.
    ///
    /// # Errors
    ///
    /// [`io::ErrorKind::AddrInUse`] when another JControl listens there, otherwise the OS's
    /// error.
    pub fn bind(endpoint: &Endpoint) -> io::Result<Self> {
        let path = endpoint.0.clone();
        #[cfg(target_os = "macos")]
        if let Some(dir) = path.parent() {
            private_dir(dir)?;
        }
        if path.exists() {
            if std::os::unix::net::UnixStream::connect(&path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "another JControl is listening for agents",
                ));
            }
            std::fs::remove_file(&path)?;
        }
        let inner = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        let owner = std::fs::metadata(&path)?.uid();
        Ok(Self { inner, path, owner })
    }

    /// The next connection from this user. Connections from any other user are closed
    /// unread.
    ///
    /// # Errors
    ///
    /// The OS's error, if accepting fails.
    pub async fn accept(&self) -> io::Result<Stream> {
        loop {
            let (stream, _) = self.inner.accept().await?;
            match stream.peer_cred() {
                Ok(cred) if cred.uid() == self.owner => return Ok(stream),
                _ => drop(stream),
            }
        }
    }
}

/// Creates `dir` if it is missing, and leaves it the user's alone: mode `0700`. A folder
/// another user owns can't be changed, and fails.
#[cfg(any(target_os = "macos", test))]
fn private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    if std::fs::metadata(dir)?.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

impl Drop for Listener {
    fn drop(&mut self) {
        // Best effort: a socket left behind is replaced at the next bind.
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_endpoint_is_under_the_runtime_dir() {
        let endpoint = Endpoint::in_dir(Path::new("/run/user/1000"));
        assert_eq!(
            endpoint.path(),
            Path::new("/run/user/1000/jcontrol-mcp.sock")
        );
    }

    #[tokio::test]
    async fn the_socket_is_the_users_alone_and_goes_when_the_listener_does() {
        let dir = tempfile::tempdir().expect("temp dir");
        let endpoint = Endpoint::in_dir(dir.path());
        let listener = Listener::bind(&endpoint).expect("bound");
        let mode = std::fs::metadata(endpoint.path()).expect("exists").mode();
        assert_eq!(mode & 0o777, 0o600);
        let (accepted, connected) = tokio::join!(listener.accept(), connect(&endpoint));
        accepted.expect("accepted");
        connected.expect("connected");
        drop(listener);
        assert!(!endpoint.path().exists());
    }

    #[test]
    fn the_socket_folder_is_made_the_users_alone() {
        let dir = tempfile::tempdir().expect("temp dir");
        let made = dir.path().join("Application Support").join("JControl");
        private_dir(&made).expect("made");
        let mode = |path: &Path| std::fs::metadata(path).expect("exists").mode() & 0o777;
        assert_eq!(mode(&made), 0o700);
        // A folder others could read, such as one made earlier with the usual mode, is
        // tightened.
        std::fs::set_permissions(&made, std::fs::Permissions::from_mode(0o755)).expect("set");
        private_dir(&made).expect("tightened");
        assert_eq!(mode(&made), 0o700);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_mac_endpoint_is_beside_the_settings() {
        let endpoint = Endpoint::for_this_user().expect("HOME is set");
        let settings = jc_core::settings::config_dir().expect("HOME is set");
        assert_eq!(endpoint.path(), settings.join(SOCKET_NAME));
        assert!(
            endpoint
                .path()
                .ends_with("Library/Application Support/JControl/jcontrol-mcp.sock")
        );
    }

    #[tokio::test]
    async fn nothing_listening_is_not_running() {
        let dir = tempfile::tempdir().expect("temp dir");
        let endpoint = Endpoint::in_dir(dir.path());
        assert!(matches!(
            connect(&endpoint).await,
            Err(ChannelError::NotRunning)
        ));
    }

    #[tokio::test]
    async fn a_stale_socket_is_replaced_but_a_live_one_is_not() {
        let dir = tempfile::tempdir().expect("temp dir");
        let endpoint = Endpoint::in_dir(dir.path());
        let live = Listener::bind(&endpoint).expect("bound");
        let err = Listener::bind(&endpoint).expect_err("a JControl is listening");
        assert_eq!(err.kind(), io::ErrorKind::AddrInUse);
        drop(live);
        // A crash leaves the file with nothing listening on it.
        drop(std::os::unix::net::UnixListener::bind(endpoint.path()).expect("bound"));
        assert!(endpoint.path().exists(), "left behind");
        Listener::bind(&endpoint).expect("replaced");
    }
}
