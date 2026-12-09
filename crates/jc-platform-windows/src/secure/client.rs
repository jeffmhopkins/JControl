//! The user's JControl's end of the helper's pipe (ADR-0030).
//!
//! [`Client::needed`] says whether input has to go through the helper now: while the desktop
//! that has input isn't the normal one (the lock screen, the sign-in screen, a UAC prompt), or
//! while the foreground window runs elevated, which Windows keeps a normal process from typing
//! into. Otherwise JControl injects as it always has. Without the service there is no pipe, and
//! the client tries again only every few seconds. The client talks only to a pipe that
//! `SYSTEM` owns, so a program of the user's that takes the pipe's name first gets nothing.

use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::time::{Duration, Instant};

use jc_core::platform::PlatformError;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;

use windows_sys::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::Security::{
    IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, WinLocalSystemSid,
};
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_READOBJECTS, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::sys::{self, Handle};
use super::wire::{self, Status};
use super::{VERSION, pipe_name};
use crate::elevation;
use crate::inject::Injection;

/// How long a reading of where input goes is trusted.
const ROUTE_FRESH: Duration = Duration::from_millis(50);

/// How long after a failed connect the client tries again.
const RETRY: Duration = Duration::from_secs(3);

/// The client: a connection to the helper when there is one, and the last reading of
/// whether input needs it.
#[derive(Debug)]
pub struct Client {
    /// Whether this client may use the helper at all; never for agents.
    enabled: bool,
    pipe: Option<File>,
    retry_at: Option<Instant>,
    route: Option<(Instant, bool)>,
}

/// What [`Client::probe`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    /// The helper answered, at this build's version.
    Ready,
    /// The helper answered with another version, which this build refuses.
    OtherVersion(String),
    /// No helper answered: the service isn't installed, or isn't running in this session.
    Absent,
}

impl Client {
    /// A client with no connection yet.
    #[must_use]
    pub fn new() -> Self {
        Self {
            enabled: true,
            pipe: None,
            retry_at: None,
            route: None,
        }
    }

    /// A client that never uses the helper, for agents' input (ADR-0030).
    #[must_use]
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::new()
        }
    }

    /// Whether input has to go through the helper now; read at most every 50 ms. Never for
    /// a disabled client.
    pub(crate) fn needed(&mut self) -> bool {
        if !self.enabled {
            return false;
        }
        let now = Instant::now();
        if let Some((at, needed)) = self.route
            && now.duration_since(at) < ROUTE_FRESH
        {
            return needed;
        }
        let needed = !input_on_default_desktop() || foreground_elevated();
        self.route = Some((now, needed));
        needed
    }

    /// Hands `records` to the helper, connecting first if need be.
    ///
    /// # Errors
    /// [`PlatformError::NotRunning`] with no helper to connect to, [`PlatformError::Denied`]
    /// when the helper is another version or Windows refused the input.
    pub(crate) fn send(&mut self, records: &[Injection]) -> Result<(), PlatformError> {
        if !self.enabled {
            return Err(PlatformError::NotRunning);
        }
        for chunk in records.chunks(wire::MAX_RECORDS) {
            self.request(&wire::inject(chunk))?;
        }
        Ok(())
    }

    /// Asks the helper for Ctrl+Alt+Del.
    ///
    /// # Errors
    /// As [`Client::send`].
    pub(crate) fn sas(&mut self) -> Result<(), PlatformError> {
        if !self.enabled {
            return Err(PlatformError::NotRunning);
        }
        self.request(&wire::sas())
    }

    /// Whether a helper answers now, and at which version. Connects if it can.
    pub fn probe(&mut self) -> Probe {
        self.retry_at = None;
        match self.connect() {
            Ok(()) => Probe::Ready,
            Err(Refusal::Version(v)) => Probe::OtherVersion(v),
            Err(Refusal::Absent) => Probe::Absent,
        }
    }

    fn request(&mut self, body: &[u8]) -> Result<(), PlatformError> {
        self.connect().map_err(Refusal::into_error)?;
        let Some(pipe) = self.pipe.as_mut() else {
            return Err(PlatformError::NotRunning);
        };
        match exchange(pipe, body)
            .ok()
            .and_then(|answer| answer.first().copied())
            .and_then(Status::from_byte)
        {
            Some(Status::Done) => Ok(()),
            Some(Status::Refused) => {
                Err(PlatformError::Denied("Windows refused the helper's input"))
            }
            Some(Status::Malformed) | None => {
                // The helper ends a connection it can't use; start afresh next time.
                self.pipe = None;
                Err(PlatformError::NotRunning)
            }
        }
    }

    fn connect(&mut self) -> Result<(), Refusal> {
        if self.pipe.is_some() {
            return Ok(());
        }
        let now = Instant::now();
        if self.retry_at.is_some_and(|at| now < at) {
            return Err(Refusal::Absent);
        }
        self.retry_at = Some(now + RETRY);
        let session = sys::own_session().map_err(|_| Refusal::Absent)?;
        // Read and write data only: the helper's access list grants no more.
        let mut pipe = OpenOptions::new()
            .access_mode(PIPE_CLIENT_ACCESS)
            .open(pipe_name(session))
            .map_err(|_| Refusal::Absent)?;
        // Anything running as the user could make a pipe of that name while the helper
        // isn't holding it, and read what it is sent. Only SYSTEM can own the real one.
        if !owned_by_system(pipe.as_raw_handle()) {
            return Err(Refusal::Absent);
        }
        let answer = exchange(&mut pipe, &wire::hello(VERSION)).map_err(|_| Refusal::Absent)?;
        match wire::hello_answer(&answer) {
            Some(version) if version == VERSION => {
                self.pipe = Some(pipe);
                self.retry_at = None;
                Ok(())
            }
            Some(version) => Err(Refusal::Version(version)),
            None => Err(Refusal::Absent),
        }
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

/// Why the client has no connection.
enum Refusal {
    Absent,
    Version(String),
}

impl Refusal {
    fn into_error(self) -> PlatformError {
        match self {
            Self::Absent => PlatformError::NotRunning,
            Self::Version(_) => {
                PlatformError::Denied("the secure-desktop helper is another version of JControl")
            }
        }
    }
}

/// `FILE_GENERIC_READ | FILE_WRITE_DATA`: what the helper's pipe grants its user.
const PIPE_CLIENT_ACCESS: u32 = 0x0012_008B;

/// Whether the kernel object behind `handle` is owned by `SYSTEM`.
fn owned_by_system(handle: std::os::windows::io::RawHandle) -> bool {
    let mut owner: PSID = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `handle` is a live handle opened with READ_CONTROL; `owner` points into
    // `descriptor`, which the call allocates and is freed below.
    let status = unsafe {
        GetSecurityInfo(
            handle.cast(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &raw mut owner,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    if status != 0 {
        return false;
    }
    // SAFETY: `owner` is a valid SID inside `descriptor`, which is still allocated.
    let system = !owner.is_null() && unsafe { IsWellKnownSid(owner, WinLocalSystemSid) } != 0;
    // SAFETY: `descriptor` was LocalAlloc'd by GetSecurityInfo and is freed once.
    unsafe { LocalFree(descriptor as HLOCAL) };
    system
}

/// Sends one request and reads its answer.
fn exchange(pipe: &mut File, body: &[u8]) -> io::Result<Vec<u8>> {
    pipe.write_all(&wire::frame(body))?;
    let mut len = [0_u8; 2];
    pipe.read_exact(&mut len)?;
    let len = usize::from(u16::from_le_bytes(len));
    if len > wire::MAX_BODY {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut answer = vec![0_u8; len];
    pipe.read_exact(&mut answer)?;
    Ok(answer)
}

/// Whether the desktop that has input is the normal one, `Default`. A normal process can't
/// open the secure desktop at all, which answers `false` too.
pub(crate) fn input_on_default_desktop() -> bool {
    // SAFETY: plain flags; a null return means the input desktop can't be opened.
    let desk = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
    if desk.is_null() {
        return false;
    }
    let mut name = [0_u16; 64];
    let mut needed = 0_u32;
    // SAFETY: `desk` is live and `name` writable for the size passed.
    let ok = unsafe {
        GetUserObjectInformationW(
            desk,
            UOI_NAME,
            name.as_mut_ptr().cast(),
            u32::try_from(size_of_val(&name)).unwrap_or(0),
            &raw mut needed,
        )
    } != 0;
    // SAFETY: `desk` was opened above and is closed once.
    unsafe { CloseDesktop(desk) };
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    !ok || String::from_utf16_lossy(&name[..len]).eq_ignore_ascii_case("Default")
}

/// Whether the foreground window belongs to a process this one can't type into because it
/// runs elevated (or as someone else). Never, while this process runs elevated itself.
fn foreground_elevated() -> bool {
    if elevation::is_elevated() {
        return false;
    }
    // SAFETY: takes nothing; may return null.
    let window = unsafe { GetForegroundWindow() };
    if window.is_null() {
        return false;
    }
    let mut pid = 0_u32;
    // SAFETY: `window` is a window handle (possibly gone, which returns 0) and `pid` writable.
    unsafe { GetWindowThreadProcessId(window, &raw mut pid) };
    if pid == 0 {
        return false;
    }
    // SAFETY: plain flags; the handle is owned below.
    let Ok(process) =
        Handle::checked(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })
    else {
        return false;
    };
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `process` is live; `token` receives a handle owned below.
    if unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &raw mut token) } == 0 {
        // An elevated process's token doesn't let a normal one read it.
        return true;
    }
    let Ok(token) = Handle::checked(token) else {
        return true;
    };
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut size = 0_u32;
    // SAFETY: `elevation` is a TOKEN_ELEVATION, whose size is passed.
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            (&raw mut elevation).cast(),
            u32::try_from(size_of::<TOKEN_ELEVATION>()).unwrap_or(0),
            &raw mut size,
        )
    } != 0;
    ok && elevation.TokenIsElevated != 0
}

#[cfg(test)]
mod tests {
    use std::os::windows::io::FromRawHandle as _;

    use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT};

    use super::super::sys::wide;
    use super::*;

    #[test]
    fn a_pipe_this_user_made_is_not_the_helpers() {
        let name = wide(&format!(
            r"\\.\pipe\JControlSecureTest-{}",
            std::process::id()
        ));
        // SAFETY: `name` is NUL-terminated; default security, owned below.
        let raw = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_WAIT,
                1,
                64,
                64,
                0,
                std::ptr::null(),
            )
        };
        let pipe = Handle::checked(raw).expect("a test pipe");
        assert!(!owned_by_system(pipe.0.cast()));
        // SAFETY: hands the handle to a File, which closes it; `pipe` is forgotten.
        drop(unsafe { File::from_raw_handle(pipe.0.cast()) });
        std::mem::forget(pipe);
    }

    #[test]
    fn a_disabled_client_never_routes_or_sends() {
        let mut client = Client::disabled();
        assert!(!client.needed());
        assert!(client.send(&[]).is_err());
        assert!(client.sas().is_err());
    }
}
