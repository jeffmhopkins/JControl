//! Installing and removing the service (ADR-0030). Both run elevated, as
//! `jcontrol secure install` and `jcontrol secure remove`, after Windows' own admin prompt;
//! [`installed`] runs as the user.
//!
//! Install copies the running program to `%ProgramFiles%\JControl\jcontrol-secure.exe`, which
//! only an admin can write, registers it as an automatic service running as `SYSTEM`, lets
//! services generate Ctrl+Alt+Del (`SoftwareSASGeneration`, keeping the earlier value), and
//! starts it. Installing again replaces the program, as an update does. Remove undoes each
//! step and puts the earlier policy value back.

use std::io;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SERVICE_DOES_NOT_EXIST};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, KEY_WRITE, REG_DWORD,
    REG_OPTION_NON_VOLATILE, RegCloseKey, RegCreateKeyExW, RegDeleteKeyExW, RegDeleteValueW,
    RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_HANDLE,
    SC_MANAGER_ALL_ACCESS, SC_MANAGER_CONNECT, SERVICE_ALL_ACCESS, SERVICE_AUTO_START,
    SERVICE_CONFIG_DESCRIPTION, SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW, SERVICE_ERROR_NORMAL,
    SERVICE_NO_CHANGE, SERVICE_QUERY_STATUS, SERVICE_STATUS, SERVICE_STOPPED,
    SERVICE_WIN32_OWN_PROCESS, StartServiceW,
};

use super::sys::{check, wide};
use super::{PROGRAM, SERVICE_ARG, SERVICE_NAME};

/// The policy key and value that let services generate Ctrl+Alt+Del.
const POLICY_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
const POLICY_VALUE: &str = "SoftwareSASGeneration";
/// Where install keeps the policy's earlier value, and the marker for "there was none".
const SAVED_KEY: &str = r"SOFTWARE\JControl";
const SAVED_VALUE: &str = "SoftwareSASGenerationBefore";
const WAS_ABSENT: u32 = u32::MAX;

/// How long install and remove wait for the service to stop, or its program to be free.
const WAIT: Duration = Duration::from_secs(15);

/// The folder the service's program lives in: `%ProgramFiles%\JControl`.
#[must_use]
pub fn folder() -> PathBuf {
    let base = std::env::var_os("ProgramW6432")
        .or_else(|| std::env::var_os("ProgramFiles"))
        .map_or_else(|| PathBuf::from(r"C:\Program Files"), PathBuf::from);
    base.join("JControl")
}

/// Whether the service is installed. Asks as the user; `false` when it can't tell.
#[must_use]
pub fn installed() -> bool {
    Scm::open(SC_MANAGER_CONNECT)
        .and_then(|scm| scm.service(SERVICE_QUERY_STATUS))
        .is_ok()
}

/// Installs or replaces the service with a copy of `source`, and starts it. Needs admin.
///
/// # Errors
/// The first step that failed, with the OS's error.
pub fn install(source: &Path) -> io::Result<()> {
    let scm = Scm::open(SC_MANAGER_ALL_ACCESS)?;
    let existing = scm.service(SERVICE_ALL_ACCESS).ok();
    if let Some(service) = &existing {
        service.stop()?;
    }
    let folder = folder();
    std::fs::create_dir_all(&folder)?;
    let program = folder.join(PROGRAM);
    retry(|| std::fs::copy(source, &program).map(drop))?;
    let line = wide(&format!("\"{}\" {SERVICE_ARG}", program.display()));
    let service = if let Some(service) = existing {
        // SAFETY: `service` is open with full access and `line` is NUL-terminated; null
        // arguments and SERVICE_NO_CHANGE leave everything else as it is.
        check(unsafe {
            ChangeServiceConfigW(
                service.0,
                SERVICE_NO_CHANGE,
                SERVICE_AUTO_START,
                SERVICE_NO_CHANGE,
                line.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            )
        })?;
        service
    } else {
        let name = wide(SERVICE_NAME);
        let display = wide("JControl secure-desktop helper");
        // SAFETY: every string is NUL-terminated and outlives the call; a null account runs
        // the service as LocalSystem.
        let raw = unsafe {
            CreateServiceW(
                scm.0,
                name.as_ptr(),
                display.as_ptr(),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                line.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        Service::checked(raw)?
    };
    service.describe();
    allow_software_sas()?;
    // SAFETY: `service` is open with full access; no arguments.
    check(unsafe { StartServiceW(service.0, 0, std::ptr::null()) })
}

/// Stops and removes the service, puts the Ctrl+Alt+Del policy back and deletes the program.
/// Removing a service that isn't installed only tidies what is left. Needs admin.
///
/// # Errors
/// The first step that failed, with the OS's error.
pub fn remove() -> io::Result<()> {
    let scm = Scm::open(SC_MANAGER_ALL_ACCESS)?;
    match scm.service(SERVICE_ALL_ACCESS) {
        Ok(service) => {
            service.stop()?;
            // SAFETY: `service` is open with full access; it goes once every handle closes.
            check(unsafe { DeleteService(service.0) })?;
        }
        Err(e) if e.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST.cast_signed()) => {}
        Err(e) => return Err(e),
    }
    restore_software_sas()?;
    let folder = folder();
    let program = folder.join(PROGRAM);
    if program.exists() {
        retry(|| std::fs::remove_file(&program))?;
    }
    // Only if empty: anything else in it isn't ours to delete.
    let _ = std::fs::remove_dir(&folder);
    Ok(())
}

/// Runs `step` until it succeeds or [`WAIT`] passes, for a file the stopping service still
/// holds.
fn retry(mut step: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let start = Instant::now();
    loop {
        match step() {
            Ok(()) => return Ok(()),
            Err(e) if start.elapsed() > WAIT => return Err(e),
            Err(_) => sleep(Duration::from_millis(250)),
        }
    }
}

/// An open Service Control Manager.
struct Scm(SC_HANDLE);

impl Scm {
    fn open(access: u32) -> io::Result<Self> {
        // SAFETY: null machine and database: this PC's active database.
        let raw = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), access) };
        if raw.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(raw))
        }
    }

    fn service(&self, access: u32) -> io::Result<Service> {
        let name = wide(SERVICE_NAME);
        // SAFETY: `self.0` is open and `name` NUL-terminated.
        Service::checked(unsafe { OpenServiceW(self.0, name.as_ptr(), access) })
    }
}

impl Drop for Scm {
    fn drop(&mut self) {
        // SAFETY: a handle this value opened.
        unsafe { CloseServiceHandle(self.0) };
    }
}

/// An open service.
struct Service(SC_HANDLE);

impl Service {
    fn checked(raw: SC_HANDLE) -> io::Result<Self> {
        if raw.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(raw))
        }
    }

    fn state(&self) -> io::Result<u32> {
        let mut status = SERVICE_STATUS::default();
        // SAFETY: `self.0` is open and `status` writable.
        check(unsafe { QueryServiceStatus(self.0, &raw mut status) })?;
        Ok(status.dwCurrentState)
    }

    /// Stops the service, if it runs, and waits until it has.
    fn stop(&self) -> io::Result<()> {
        if self.state()? == SERVICE_STOPPED {
            return Ok(());
        }
        let mut status = SERVICE_STATUS::default();
        // SAFETY: `self.0` is open with full access and `status` writable. A service that
        // is stopping already refuses this, and the wait below covers it.
        unsafe { ControlService(self.0, SERVICE_CONTROL_STOP, &raw mut status) };
        let start = Instant::now();
        while self.state()? != SERVICE_STOPPED {
            if start.elapsed() > WAIT {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the helper service didn't stop",
                ));
            }
            sleep(Duration::from_millis(200));
        }
        Ok(())
    }

    /// Sets the line Services shows under the name. Cosmetic: a failure is ignored.
    fn describe(&self) {
        let mut text = wide(
            "Lets JControl's paired PCs use this PC's lock screen, sign-in screen and admin \
             prompts. Turn it off on JControl's This PC page.",
        );
        let description = SERVICE_DESCRIPTIONW {
            lpDescription: text.as_mut_ptr(),
        };
        // SAFETY: `self.0` is open with full access; `description` points at `text`, which
        // outlives the call.
        unsafe {
            ChangeServiceConfig2W(
                self.0,
                SERVICE_CONFIG_DESCRIPTION,
                (&raw const description).cast(),
            )
        };
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: a handle this value opened.
        unsafe { CloseServiceHandle(self.0) };
    }
}

/// Lets services generate Ctrl+Alt+Del, keeping the earlier value to put back. A value of
/// 1 (services) or 3 (services and Ease of Access) already does.
fn allow_software_sas() -> io::Result<()> {
    let policy = Key::create(POLICY_KEY)?;
    let current = policy.get(POLICY_VALUE)?;
    let saved = Key::create(SAVED_KEY)?;
    if saved.get(SAVED_VALUE)?.is_none() {
        saved.set(SAVED_VALUE, current.unwrap_or(WAS_ABSENT))?;
    }
    if !matches!(current, Some(1 | 3)) {
        policy.set(POLICY_VALUE, 1)?;
    }
    Ok(())
}

/// Puts back the Ctrl+Alt+Del policy as it was before install.
fn restore_software_sas() -> io::Result<()> {
    let saved = Key::create(SAVED_KEY)?;
    let Some(before) = saved.get(SAVED_VALUE)? else {
        return Ok(());
    };
    let policy = Key::create(POLICY_KEY)?;
    if before == WAS_ABSENT {
        policy.delete(POLICY_VALUE)?;
    } else {
        policy.set(POLICY_VALUE, before)?;
    }
    saved.delete(SAVED_VALUE)?;
    drop(saved);
    let name = wide(SAVED_KEY);
    // SAFETY: `name` is NUL-terminated. Only an empty key is deleted; a failure leaves an
    // empty key, which is harmless.
    unsafe { RegDeleteKeyExW(HKEY_LOCAL_MACHINE, name.as_ptr(), KEY_WOW64_64KEY, 0) };
    Ok(())
}

/// An open key under `HKEY_LOCAL_MACHINE`, in the 64-bit view.
struct Key(HKEY);

impl Key {
    fn create(path: &str) -> io::Result<Self> {
        let path = wide(path);
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: `path` is NUL-terminated and `key` receives a handle `Drop` closes.
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                path.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE | KEY_WOW64_64KEY,
                std::ptr::null(),
                &raw mut key,
                std::ptr::null_mut(),
            )
        };
        os(status)?;
        Ok(Self(key))
    }

    /// A DWORD value, or `None` when it isn't set.
    fn get(&self, name: &str) -> io::Result<Option<u32>> {
        let name = wide(name);
        let mut value = 0_u32;
        let mut size = 4_u32;
        let mut kind = 0_u32;
        // SAFETY: `name` is NUL-terminated; `value` holds `size` bytes.
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                std::ptr::null(),
                &raw mut kind,
                (&raw mut value).cast(),
                &raw mut size,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        os(status)?;
        Ok((kind == REG_DWORD && size == 4).then_some(value))
    }

    fn set(&self, name: &str, value: u32) -> io::Result<()> {
        let name = wide(name);
        // SAFETY: `name` is NUL-terminated; the data is the 4 bytes of `value`.
        os(unsafe {
            RegSetValueExW(
                self.0,
                name.as_ptr(),
                0,
                REG_DWORD,
                (&raw const value).cast(),
                4,
            )
        })
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        let name = wide(name);
        // SAFETY: `name` is NUL-terminated.
        match unsafe { RegDeleteValueW(self.0, name.as_ptr()) } {
            ERROR_FILE_NOT_FOUND => Ok(()),
            status => os(status),
        }
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: a key this value opened.
        unsafe { RegCloseKey(self.0) };
    }
}

/// A registry call's status as a result.
fn os(status: u32) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status.cast_signed()))
    }
}

/// Runs this program elevated with `args`, through Windows' own admin prompt, and waits for
/// it: its exit code, or `None` when the user said no at the prompt.
///
/// # Errors
/// The OS's error when the program couldn't be started or waited for.
pub fn run_elevated(args: &str) -> io::Result<Option<u32>> {
    use windows_sys::Win32::Foundation::ERROR_CANCELLED;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, INFINITE, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let program = std::env::current_exe()?;
    let file = wide(&program.display().to_string());
    let verb = wide("runas");
    let params = wide(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: u32::try_from(size_of::<SHELLEXECUTEINFOW>()).unwrap_or(0),
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: params.as_ptr(),
        nShow: SW_HIDE,
        ..SHELLEXECUTEINFOW::default()
    };
    // SAFETY: `info` is filled in and its strings outlive the call; with
    // SEE_MASK_NOCLOSEPROCESS it receives a process handle, owned below.
    if unsafe { ShellExecuteExW(&raw mut info) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_CANCELLED.cast_signed()) {
            return Ok(None);
        }
        return Err(error);
    }
    let process = super::sys::Handle::checked(info.hProcess)?;
    // SAFETY: `process` is a live process handle.
    unsafe { WaitForSingleObject(process.0, INFINITE) };
    let mut code = 0_u32;
    // SAFETY: `process` has ended and `code` is writable.
    check(unsafe { GetExitCodeProcess(process.0, &raw mut code) })?;
    Ok(Some(code))
}
