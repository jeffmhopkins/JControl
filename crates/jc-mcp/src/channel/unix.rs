//! The Linux channel: a Unix socket under `$XDG_RUNTIME_DIR`, mode `0600`.
//!
//! `$XDG_RUNTIME_DIR` is the user's own folder, mode `0700` (XDG Base Directory spec), so
//! no other user can reach the socket even for the moment before its mode is set. The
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
    pub fn for_this_user() -> Result<Self, ChannelError> {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .ok_or(ChannelError::NoEndpoint("XDG_RUNTIME_DIR isn't set"))?;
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
