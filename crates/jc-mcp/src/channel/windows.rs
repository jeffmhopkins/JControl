//! The Windows channel: a named pipe only the signed-in user can open.
//!
//! Every instance of the pipe is created with the security descriptor `D:P(A;;GA;;;OW)`: a
//! protected DACL whose one entry grants access to the pipe's owner, which is the user
//! JControl runs as, and to no one else; the default DACL would let every user read it. The
//! pipe also refuses remote clients, and the first instance is created as the first, so a
//! pipe another user made first under the same name is never served.

use std::ffi::c_void;
use std::io;

use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};

use super::ChannelError;

/// The security descriptor every instance gets: access for the owner only.
const OWNER_ONLY: &str = "D:P(A;;GA;;;OW)";

/// A connection on the channel, from `jcontrol mcp`'s side.
pub type Stream = NamedPipeClient;

/// Where the channel is: the pipe's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint(String);

impl Endpoint {
    /// This user's endpoint, named after the signed-in user so two users' JControls don't
    /// meet.
    ///
    /// # Errors
    ///
    /// [`ChannelError::NoEndpoint`] when `USERNAME` is unset.
    pub fn for_this_user() -> Result<Self, ChannelError> {
        let user = std::env::var("USERNAME")
            .map_err(|_| ChannelError::NoEndpoint("USERNAME isn't set"))?;
        Ok(Self::for_user(&user))
    }

    /// The endpoint for `user`: characters a pipe name can't hold become `_`.
    #[must_use]
    pub fn for_user(user: &str) -> Self {
        let user: String = user
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '-' || c == '.' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        Self(format!(r"\\.\pipe\jcontrol-mcp-{user}"))
    }

    /// The pipe's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.0
    }
}

/// Connects to the JControl process, waiting briefly while every instance is busy.
///
/// # Errors
///
/// [`ChannelError::NotRunning`] when there is no pipe, otherwise [`ChannelError::Io`].
pub async fn connect(endpoint: &Endpoint) -> Result<Stream, ChannelError> {
    for _ in 0..50 {
        match ClientOptions::new().open(&endpoint.0) {
            Ok(client) => return Ok(client),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => {
                return Err(ChannelError::NotRunning);
            }
            Err(e) => return Err(ChannelError::Io(e)),
        }
    }
    Err(ChannelError::TimedOut)
}

/// A security descriptor made from SDDL, freed on drop.
struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

// SAFETY: the descriptor is a plain block of memory LocalAlloc'd by
// ConvertStringSecurityDescriptorToSecurityDescriptorW; nothing in it is tied to a thread.
unsafe impl Send for SecurityDescriptor {}
// SAFETY: as above; it is only ever read after it is made.
unsafe impl Sync for SecurityDescriptor {}

impl SecurityDescriptor {
    fn from_sddl(sddl: &str) -> io::Result<Self> {
        let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call;
        // `descriptor` is a valid place for the out pointer, and the size out pointer may be
        // null. On success the OS LocalAlloc's the descriptor, which `Drop` frees.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                SDDL_REVISION_1,
                &raw mut descriptor,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || descriptor.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(descriptor))
    }
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        // SAFETY: the pointer came from ConvertStringSecurityDescriptorToSecurityDescriptorW,
        // which LocalAlloc'd it, and is freed once, here.
        unsafe {
            LocalFree(self.0);
        }
    }
}

/// The JControl process's end: one pipe instance waits for the next client.
pub struct Listener {
    name: String,
    descriptor: SecurityDescriptor,
    next: tokio::sync::Mutex<NamedPipeServer>,
}

impl std::fmt::Debug for Listener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listener")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Listener {
    /// Creates the pipe's first instance.
    ///
    /// # Errors
    ///
    /// The OS's error; access denied when another process already made a pipe with this
    /// name.
    pub fn bind(endpoint: &Endpoint) -> io::Result<Self> {
        let descriptor = SecurityDescriptor::from_sddl(OWNER_ONLY)?;
        let first = create(&endpoint.0, &descriptor, true)?;
        Ok(Self {
            name: endpoint.0.clone(),
            descriptor,
            next: tokio::sync::Mutex::new(first),
        })
    }

    /// The next connection. Only the pipe's owner can open it.
    ///
    /// # Errors
    ///
    /// The OS's error, if waiting or making the next instance fails.
    pub async fn accept(&self) -> io::Result<NamedPipeServer> {
        let mut next = self.next.lock().await;
        next.connect().await?;
        let fresh = create(&self.name, &self.descriptor, false)?;
        Ok(std::mem::replace(&mut *next, fresh))
    }
}

/// One instance of the pipe, with the owner-only descriptor.
fn create(name: &str, descriptor: &SecurityDescriptor, first: bool) -> io::Result<NamedPipeServer> {
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(std::mem::size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(u32::MAX),
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    let mut options = ServerOptions::new();
    options
        .first_pipe_instance(first)
        .reject_remote_clients(true);
    // SAFETY: `attributes` is a valid SECURITY_ATTRIBUTES whose descriptor `descriptor` keeps
    // alive for the whole call; the OS copies it into the pipe.
    unsafe {
        options.create_with_security_attributes_raw(name, (&raw mut attributes).cast::<c_void>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pipe_is_named_after_the_user_with_unsafe_characters_replaced() {
        assert_eq!(
            Endpoint::for_user("jeff").name(),
            r"\\.\pipe\jcontrol-mcp-jeff"
        );
        assert_eq!(
            Endpoint::for_user(r"a\b c").name(),
            r"\\.\pipe\jcontrol-mcp-a_b_c"
        );
    }

    #[test]
    fn the_owner_only_descriptor_parses() {
        SecurityDescriptor::from_sddl(OWNER_ONLY).expect("valid SDDL");
    }

    #[tokio::test]
    async fn the_owner_connects_and_a_second_jcontrol_cant_take_the_name() {
        let endpoint = Endpoint::for_user(&format!("test-{}", std::process::id()));
        let listener = Listener::bind(&endpoint).expect("bound");
        assert!(
            Listener::bind(&endpoint).is_err(),
            "the first instance is taken"
        );
        let (accepted, connected) = tokio::join!(listener.accept(), connect(&endpoint));
        accepted.expect("accepted");
        connected.expect("connected");
    }
}
