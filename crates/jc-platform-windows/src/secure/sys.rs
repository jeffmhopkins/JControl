//! Win32 pieces the service, the helper and the client share: owned handles, security
//! descriptors from SDDL, and who is signed in to which session.

use std::ffi::c_void;
use std::io;

use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTSGetActiveConsoleSessionId, WTSQueryUserToken,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;

/// A kernel handle, closed on drop.
#[derive(Debug)]
pub(super) struct Handle(pub(super) HANDLE);

impl Handle {
    /// Takes `raw`, or the last OS error when it is null or invalid.
    pub(super) fn checked(raw: HANDLE) -> io::Result<Self> {
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a live handle this value owns and nothing else closes.
        unsafe { CloseHandle(self.0) };
    }
}

// SAFETY: a kernel handle is a process-wide value any thread may use.
unsafe impl Send for Handle {}

/// `s` as a NUL-terminated UTF-16 string.
pub(super) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `0` as an OS error when it is zero (a failed `BOOL`).
pub(super) fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// A security descriptor made from SDDL, freed on drop, with the attributes that point at it.
pub(super) struct Security {
    descriptor: PSECURITY_DESCRIPTOR,
    attributes: SECURITY_ATTRIBUTES,
}

impl Security {
    pub(super) fn from_sddl(sddl: &str) -> io::Result<Self> {
        let text = wide(sddl);
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `text` is NUL-terminated and outlives the call; `descriptor` receives a
        // LocalAlloc'd descriptor that `Drop` frees.
        check(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &raw mut descriptor,
                std::ptr::null_mut(),
            )
        })?;
        Ok(Self {
            descriptor,
            attributes: SECURITY_ATTRIBUTES {
                nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(0),
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            },
        })
    }

    /// The attributes to pass to a create call; valid while `self` lives.
    pub(super) fn attributes(&self) -> *const SECURITY_ATTRIBUTES {
        &raw const self.attributes
    }
}

impl Drop for Security {
    fn drop(&mut self) {
        // SAFETY: `descriptor` was LocalAlloc'd by the SDDL conversion and is freed once.
        unsafe { LocalFree(self.descriptor as HLOCAL) };
    }
}

/// The session this process runs in.
pub(super) fn own_session() -> io::Result<u32> {
    let mut session = 0_u32;
    // SAFETY: `session` is a valid u32 to write into.
    check(unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &raw mut session) })?;
    Ok(session)
}

/// The session attached to the physical console, or `None` while none is (a switch between
/// sessions is under way).
pub(super) fn console_session() -> Option<u32> {
    // SAFETY: takes nothing; 0xFFFFFFFF means no session is attached.
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    (session != u32::MAX).then_some(session)
}

/// The primary token of the user signed in to `session`, or the OS error, which is
/// `ERROR_NO_TOKEN` while nobody is. Only a `SYSTEM` process may ask.
pub(super) fn user_token(session: u32) -> io::Result<Handle> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `token` is a valid HANDLE to write into; the caller owns what it receives.
    check(unsafe { WTSQueryUserToken(session, &raw mut token) })?;
    Handle::checked(token)
}

/// The SID of the user `token` belongs to, as SDDL text (`S-1-5-21-…`).
pub(super) fn token_sid(token: &Handle) -> io::Result<String> {
    // Aligned for TOKEN_USER; a SID is at most 68 bytes.
    let mut buffer = [0_u64; 16];
    let mut size = 0_u32;
    // SAFETY: `buffer` is writable for its whole size, which is passed.
    check(unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast::<c_void>(),
            u32::try_from(size_of_val(&buffer)).unwrap_or(0),
            &raw mut size,
        )
    })?;
    // SAFETY: GetTokenInformation filled `buffer` with a TOKEN_USER whose SID points into it.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut text: *mut u16 = std::ptr::null_mut();
    // SAFETY: `sid` is valid while `buffer` lives; `text` receives a LocalAlloc'd string.
    check(unsafe { ConvertSidToStringSidW(sid, &raw mut text) })?;
    // SAFETY: `text` is a NUL-terminated string the call allocated, read and then freed.
    let out = unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text as HLOCAL);
        s
    };
    Ok(out)
}
