//! The Windows channel: a named pipe only the signed-in user can open.
//!
//! Every instance of the pipe is created with the security descriptor `D:P(A;;GA;;;OW)`: a
//! protected DACL whose one entry grants access to the pipe's owner, which is the user
//! JControl runs as, and to no one else; the default DACL would let every user read it. The
//! pipe also refuses remote clients, and the first instance is created as the first, so a
//! pipe another user made first under the same name is never served.
//!
//! The client checks the other end too: before anything is sent, [`connect`] asks Windows
//! which process serves the pipe and refuses it unless that process runs as this user. On a
//! PC shared by several signed-in users, another user could create the pipe's name before
//! this user's JControl starts; the agent's calls, text it types included, then never reach
//! that process ([`ChannelError::NotThisUser`], #119).
//!
//! A JControl running as administrator makes its pipe with an administrator's owner and a high
//! integrity level, so a program at the user's normal level is refused it with access denied.
//! [`connect`] reports that as [`ChannelError::Elevated`] when this program isn't elevated
//! itself, rather than as a failed channel; an elevated program refused the pipe is
//! [`ChannelError::NotThisUser`].

use std::ffi::c_void;
use std::io;

use std::os::windows::io::AsRawHandle;
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, HANDLE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_ELEVATION,
    TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};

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

/// Connects to the JControl process, waiting briefly while every instance is busy, and
/// checks that the process serving the pipe runs as this user.
///
/// # Errors
///
/// [`ChannelError::NotRunning`] when there is no pipe, [`ChannelError::Elevated`] when it is
/// refused to this program, which isn't elevated, [`ChannelError::NotThisUser`] when the
/// pipe's server isn't this user's, or its user can't be read, otherwise [`ChannelError::Io`].
pub async fn connect(endpoint: &Endpoint) -> Result<Stream, ChannelError> {
    for _ in 0..50 {
        match ClientOptions::new().open(&endpoint.0) {
            Ok(client) => {
                if !served_by_this_user(&client) {
                    return Err(ChannelError::NotThisUser);
                }
                return Ok(client);
            }
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => {
                return Err(ChannelError::NotRunning);
            }
            Err(e) => return Err(open_failed(e, this_process_is_elevated())),
        }
    }
    Err(ChannelError::TimedOut)
}

/// What a failure to open the pipe means. Access denied is what a JControl running as
/// administrator gives a program that isn't; to one that is, the pipe is another user's.
fn open_failed(e: io::Error, elevated: bool) -> ChannelError {
    if e.raw_os_error() != Some(ERROR_ACCESS_DENIED as i32) {
        return ChannelError::Io(e);
    }
    if elevated {
        ChannelError::NotThisUser
    } else {
        ChannelError::Elevated
    }
}

/// Whether this process runs elevated, as administrator. `false` when it can't be read.
fn this_process_is_elevated() -> bool {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo-handle for this process is always valid; `token` is a valid place
    // for the out handle, which `Owned` closes.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
        return false;
    }
    let token = Owned(token);
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut size = 0_u32;
    // SAFETY: `elevation` is a TOKEN_ELEVATION, whose size is passed, and outlives the call.
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            (&raw mut elevation).cast(),
            u32::try_from(std::mem::size_of::<TOKEN_ELEVATION>()).unwrap_or(u32::MAX),
            &raw mut size,
        )
    };
    ok != 0 && elevation.TokenIsElevated != 0
}

/// A handle this module opened, closed on drop.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by this module, is valid, and is closed once, here.
        unsafe { CloseHandle(self.0) };
    }
}

/// The user SID in a process's access token, as the bytes of its `TOKEN_USER` buffer, or
/// `None` if it can't be read. `u64`s keep the buffer aligned for `TOKEN_USER`.
fn token_user(process: HANDLE) -> Option<Vec<u64>> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `process` is a valid process handle with query access; `token` is a valid
    // place for the out handle, which `Owned` closes.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) } == 0 {
        return None;
    }
    let token = Owned(token);
    let mut needed = 0_u32;
    // SAFETY: a null buffer of length 0 asks only for the size needed, written to `needed`.
    unsafe { GetTokenInformation(token.0, TokenUser, std::ptr::null_mut(), 0, &raw mut needed) };
    let words = usize::try_from(needed).ok()?.div_ceil(8);
    if words == 0 {
        return None;
    }
    let mut buffer = vec![0_u64; words];
    // SAFETY: `buffer` holds at least `needed` bytes, aligned for TOKEN_USER, and outlives
    // the call.
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            needed,
            &raw mut needed,
        )
    };
    (ok != 0).then_some(buffer)
}

/// Whether the process serving the pipe `client` is connected to runs as the same user as
/// this process. Anything that can't be read counts as another user's: a process of
/// another user can't be opened at all.
fn served_by_this_user(client: &NamedPipeClient) -> bool {
    let pipe: HANDLE = client.as_raw_handle();
    let mut pid = 0_u32;
    // SAFETY: `pipe` is the client end of a connected named pipe, valid for the call.
    if unsafe { GetNamedPipeServerProcessId(pipe, &raw mut pid) } == 0 {
        return false;
    }
    // SAFETY: plain values; the handle, if any, is closed by `Owned`.
    let server = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if server.is_null() {
        return false;
    }
    let server = Owned(server);
    // SAFETY: the pseudo-handle for this process needs no closing.
    let (Some(theirs), Some(ours)) = (
        token_user(server.0),
        token_user(unsafe { GetCurrentProcess() }),
    ) else {
        return false;
    };
    // SAFETY: each buffer holds a TOKEN_USER that GetTokenInformation filled in, whose SID
    // points inside that same buffer, which lives until the end of this function.
    unsafe {
        let theirs = &*theirs.as_ptr().cast::<TOKEN_USER>();
        let ours = &*ours.as_ptr().cast::<TOKEN_USER>();
        EqualSid(theirs.User.Sid, ours.User.Sid) != 0
    }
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
    fn access_denied_reads_as_an_elevated_jcontrol_unless_this_program_is_elevated() {
        let denied = || io::Error::from_raw_os_error(ERROR_ACCESS_DENIED as i32);
        assert!(matches!(
            open_failed(denied(), false),
            ChannelError::Elevated
        ));
        assert!(matches!(
            open_failed(denied(), true),
            ChannelError::NotThisUser
        ));
        let other = io::Error::from_raw_os_error(ERROR_PIPE_BUSY as i32 + 1000);
        assert!(matches!(open_failed(other, false), ChannelError::Io(_)));
        assert!(
            ChannelError::Elevated
                .to_string()
                .contains("not as administrator")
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
        let client = connected.expect("connected: the server is this user's own process");
        assert!(served_by_this_user(&client));
    }
}
