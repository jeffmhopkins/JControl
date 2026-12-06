//! The launcher lookup on Windows: the pipe's client process, the process snapshot for its
//! parent, and WinTrust for the publisher of a program's Authenticode signature.
//!
//! The signature is verified with no network access (cached revocation data only, no
//! revocation check), so finding a launcher never leaves the PC. A signature that doesn't
//! verify counts as none: the program is then held to its path.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};

use tokio::net::windows::named_pipe::NamedPipeServer;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Cryptography::{
    CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW,
};
use windows_sys::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_FILE_INFO,
    WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_NONE, WTD_REVOKE_NONE,
    WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvCertFromChain,
    WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};

use super::Processes;

/// The longest path `QueryFullProcessImageNameW` is given room for, in UTF-16 units.
const MAX_PATH_UNITS: usize = 32 * 1024;

/// The process id of the program on the pipe's other end.
///
/// # Errors
///
/// The OS's error.
pub fn peer_pid(stream: &NamedPipeServer) -> io::Result<u32> {
    let mut pid = 0;
    // SAFETY: the handle is the pipe's, kept open by `stream` for the whole call, and `pid` is
    // a valid place for the id.
    let ok = unsafe { GetNamedPipeClientProcessId(stream.as_raw_handle(), &raw mut pid) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pid)
}

/// The Win32 calls.
pub(super) struct Os;

/// A handle closed on drop.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle came from OpenProcess or CreateToolhelp32Snapshot, is valid, and
        // is closed once, here.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// Opens `pid` to read its name and times. A process that has exited is `NotFound`.
fn open(pid: u32) -> io::Result<Owned> {
    // SAFETY: OpenProcess takes plain values and returns a handle or null.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        let e = io::Error::last_os_error();
        // An id no process has is an invalid parameter to OpenProcess.
        if e.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        return Err(e);
    }
    Ok(Owned(handle))
}

/// `path` as a NUL-terminated UTF-16 string.
fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

impl Processes for Os {
    fn parent(&self, pid: u32) -> io::Result<u32> {
        // SAFETY: CreateToolhelp32Snapshot takes plain values and returns a handle, or
        // INVALID_HANDLE_VALUE, which is checked.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let snapshot = Owned(snapshot);
        let mut entry = PROCESSENTRY32W {
            dwSize: u32::try_from(std::mem::size_of::<PROCESSENTRY32W>()).unwrap_or(u32::MAX),
            ..PROCESSENTRY32W::default()
        };
        // SAFETY: the snapshot is open, and `entry` is a PROCESSENTRY32W whose dwSize is set,
        // as the call requires.
        let mut more = unsafe { Process32FirstW(snapshot.0, &raw mut entry) } != 0;
        while more {
            if entry.th32ProcessID == pid {
                return Ok(entry.th32ParentProcessID);
            }
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot.0, &raw mut entry) } != 0;
        }
        Err(io::Error::from(io::ErrorKind::NotFound))
    }

    fn exe(&self, pid: u32) -> io::Result<PathBuf> {
        let process = open(pid)?;
        let mut buffer = vec![0u16; MAX_PATH_UNITS];
        let mut len = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        // SAFETY: the process handle is open; `buffer` holds `len` UTF-16 units, and the call
        // writes at most that many and sets `len` to the number written.
        let ok =
            unsafe { QueryFullProcessImageNameW(process.0, 0, buffer.as_mut_ptr(), &raw mut len) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        buffer.truncate(usize::try_from(len).unwrap_or(0));
        Ok(PathBuf::from(OsString::from_wide(&buffer)))
    }

    fn started(&self, pid: u32) -> io::Result<u64> {
        let process = open(pid)?;
        let mut created = FILETIME::default();
        let mut exited = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        // SAFETY: the process handle is open, and each out pointer is a valid FILETIME.
        let ok = unsafe {
            GetProcessTimes(
                process.0,
                &raw mut created,
                &raw mut exited,
                &raw mut kernel,
                &raw mut user,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
    }

    fn publisher(&self, exe: &Path) -> Option<String> {
        publisher(exe)
    }

    fn same_exe(&self, a: &Path, b: &Path) -> bool {
        // Both come from the OS, but one may be a long and one a `\\?\` path: compare them
        // canonical, in any case, as Windows does.
        let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let (a, b) = (canonical(a), canonical(b));
        a.as_os_str().to_string_lossy().to_lowercase()
            == b.as_os_str().to_string_lossy().to_lowercase()
    }
}

/// The publisher named by `exe`'s embedded Authenticode signature, if it verifies.
fn publisher(exe: &Path) -> Option<String> {
    let path = wide(exe);
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: u32::try_from(std::mem::size_of::<WINTRUST_FILE_INFO>()).unwrap_or(u32::MAX),
        pcwszFilePath: path.as_ptr(),
        ..WINTRUST_FILE_INFO::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: u32::try_from(std::mem::size_of::<WINTRUST_DATA>()).unwrap_or(u32::MAX),
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_NONE,
        ..WINTRUST_DATA::default()
    };
    data.Anonymous.pFile = &raw mut file;
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: `data` is a WINTRUST_DATA for one file, whose path `path` keeps alive, with no
    // UI (so no window handle is needed) and a state the CLOSE call below frees.
    let status = unsafe {
        WinVerifyTrust(
            INVALID_HANDLE_VALUE,
            &raw mut action,
            (&raw mut data).cast(),
        )
    };
    let name = if status == 0 {
        signer_name(data.hWVTStateData)
    } else {
        None
    };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    // SAFETY: closes the state the VERIFY call opened, with the same `data`.
    unsafe {
        WinVerifyTrust(
            INVALID_HANDLE_VALUE,
            &raw mut action,
            (&raw mut data).cast(),
        );
    }
    name
}

/// The signer's name, from a verified signature's state.
fn signer_name(state: HANDLE) -> Option<String> {
    // SAFETY: `state` is the state of a verification that succeeded and is still open; each
    // helper returns null when what it looks for is absent, which is checked before use.
    let cert = unsafe {
        let provider = WTHelperProvDataFromStateData(state);
        if provider.is_null() {
            return None;
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
        if signer.is_null() {
            return None;
        }
        let cert = WTHelperGetProvCertFromChain(signer, 0);
        if cert.is_null() || (*cert).pCert.is_null() {
            return None;
        }
        (*cert).pCert
    };
    let mut buffer = vec![0u16; 512];
    // SAFETY: `cert` is a certificate context the open state owns; `buffer` holds its length
    // in UTF-16 units, and the call writes at most that many, NUL included.
    let len = unsafe {
        CertGetNameStringW(
            cert,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            std::ptr::null(),
            buffer.as_mut_ptr(),
            u32::try_from(buffer.len()).unwrap_or(u32::MAX),
        )
    };
    // The length counts the NUL; 1 is an empty name.
    let len = usize::try_from(len).ok().filter(|len| *len > 1)?;
    buffer.truncate(len - 1);
    let name = String::from_utf16_lossy(&buffer);
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::super::walk;
    use super::*;

    #[test]
    fn this_process_is_the_launcher_of_a_child_it_starts() {
        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("ping starts");
        let pid = child.id();
        let ping = Os.exe(pid).expect("the child's executable");
        let found = walk(&Os, pid, &ping);
        let _ = child.kill();
        let _ = child.wait();
        let me = std::env::current_exe().expect("this executable");
        let found = found.expect("found");
        assert!(
            found
                .name
                .eq_ignore_ascii_case(&me.file_name().expect("a name").to_string_lossy())
        );
        // A test build is unsigned, so it is held to its path.
        assert_eq!(found.publisher, None);
        assert!(found.path.is_some());
    }

    #[test]
    fn an_unsigned_program_has_no_publisher() {
        let me = std::env::current_exe().expect("this executable");
        assert_eq!(publisher(&me), None);
    }

    #[test]
    fn the_same_executable_matches_in_any_case() {
        let me = std::env::current_exe().expect("this executable");
        let upper = PathBuf::from(me.to_string_lossy().to_uppercase());
        assert!(Os.same_exe(&me, &upper));
        assert!(!Os.same_exe(&me, Path::new(r"C:\Windows\System32\cmd.exe")));
    }
}
