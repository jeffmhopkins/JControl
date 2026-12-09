//! The service (ADR-0030), run by the Service Control Manager as `SYSTEM` in session 0:
//! `jcontrol-secure.exe secure-service`.
//!
//! It keeps one [`super::helper`] running in the console session while a user is signed in
//! there, started with this process's own token moved to that session, and checks again on
//! every session change and every few seconds. It also calls `SendSAS`, which only a service
//! may, when the helper sets the Ctrl+Alt+Del event.

use std::ffi::c_void;
use std::io;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    ERROR_CALL_NOT_IMPLEMENTED, HANDLE, NO_ERROR, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authentication::Identity::SendSAS;
use windows_sys::Win32::Security::{
    DuplicateTokenEx, SecurityIdentification, SetTokenInformation, TOKEN_ADJUST_DEFAULT,
    TOKEN_ADJUST_SESSIONID, TOKEN_ALL_ACCESS, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY,
    TokenPrimary, TokenSessionId,
};
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_SESSIONCHANGE, SERVICE_ACCEPT_SHUTDOWN,
    SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SESSIONCHANGE,
    SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_STATUS,
    SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW,
    SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateEventW, CreateProcessAsUserW, GetCurrentProcess, INFINITE,
    OpenProcessToken, PROCESS_INFORMATION, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
};
use windows_sys::core::PWSTR;

use super::sys::{self, Handle, Security, check, wide};
use super::{HELPER_ARG, SAS_EVENT, SERVICE_NAME};

/// How often the service checks its helper is running in the right session, besides on
/// every session change.
const RECHECK: Duration = Duration::from_secs(5);

/// What the control handler tells the service's thread.
enum Event {
    Stop,
    Session,
}

/// The control handler's way to the service's thread.
static EVENTS: OnceLock<Mutex<Sender<Event>>> = OnceLock::new();

/// Hands this process to the Service Control Manager, and returns once the service stops.
///
/// # Errors
/// The OS error when this process wasn't started as a service.
pub fn run() -> io::Result<()> {
    let mut name = wide(SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: std::ptr::null_mut(),
            lpServiceProc: None,
        },
    ];
    // SAFETY: `table` ends with the null entry the call requires, and `name` outlives it:
    // the call returns only once the service has stopped.
    check(unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) })
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    let (sender, events) = mpsc::channel();
    let _ = EVENTS.set(Mutex::new(sender));
    let name = wide(SERVICE_NAME);
    // SAFETY: `name` is NUL-terminated; `handler` lives as long as the process.
    let status = unsafe {
        RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(handler), std::ptr::null_mut())
    };
    if status.is_null() {
        return;
    }
    report(status, SERVICE_RUNNING);
    // Without the event, Ctrl+Alt+Del isn't forwarded; everything else still works.
    let _ = forward_sas();
    let mut helper = None;
    loop {
        reconcile(&mut helper);
        match events.recv_timeout(RECHECK) {
            Ok(Event::Session) | Err(RecvTimeoutError::Timeout) => {}
            Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    if let Some(running) = helper.take() {
        running.end();
    }
    report(status, SERVICE_STOPPED);
}

fn report(status: SERVICE_STATUS_HANDLE, state: SERVICE_STATUS_CURRENT_STATE) {
    let accepted = if state == SERVICE_RUNNING {
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_SESSIONCHANGE
    } else {
        0
    };
    let value = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: accepted,
        dwWin32ExitCode: NO_ERROR,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: 0,
    };
    // SAFETY: `status` is this service's status handle and `value` a filled-in status.
    unsafe { SetServiceStatus(status, &raw const value) };
}

unsafe extern "system" fn handler(
    control: u32,
    _event_type: u32,
    _data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    let event = match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => Event::Stop,
        SERVICE_CONTROL_SESSIONCHANGE => Event::Session,
        SERVICE_CONTROL_INTERROGATE => return NO_ERROR,
        _ => return ERROR_CALL_NOT_IMPLEMENTED,
    };
    if let Some(events) = EVENTS.get()
        && let Ok(events) = events.lock()
    {
        let _ = events.send(event);
    }
    NO_ERROR
}

/// The helper the service started, and the session it runs in.
struct Running {
    process: Handle,
    session: u32,
}

impl Running {
    fn exited(&self) -> bool {
        // SAFETY: `process` is a live process handle; a zero wait only polls.
        (unsafe { WaitForSingleObject(self.process.0, 0) }) != WAIT_TIMEOUT
    }

    fn end(self) {
        // SAFETY: `process` is the helper this service started, opened with full access.
        unsafe { TerminateProcess(self.process.0, 0) };
    }
}

/// Keeps one helper running in the console session while a user is signed in there, and
/// none otherwise.
fn reconcile(helper: &mut Option<Running>) {
    let target = sys::console_session().filter(|&s| sys::user_token(s).is_ok());
    if let Some(running) = helper.take() {
        if Some(running.session) == target && !running.exited() {
            *helper = Some(running);
            return;
        }
        running.end();
    }
    if let Some(session) = target {
        *helper = start_helper(session).ok();
    }
}

/// Starts this program as the helper in `session`, with this process's `SYSTEM` token
/// moved to that session, on its normal desktop; the helper follows the input desktop
/// from there.
fn start_helper(session: u32) -> io::Result<Running> {
    let mut own: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo-handle for this process needs no closing; `own` receives a token
    // handle that `Handle` closes.
    check(unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_DUPLICATE
                | TOKEN_QUERY
                | TOKEN_ASSIGN_PRIMARY
                | TOKEN_ADJUST_DEFAULT
                | TOKEN_ADJUST_SESSIONID,
            &raw mut own,
        )
    })?;
    let own = Handle::checked(own)?;
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `own` is a live token opened for duplication; `token` receives the copy.
    check(unsafe {
        DuplicateTokenEx(
            own.0,
            TOKEN_ALL_ACCESS,
            std::ptr::null(),
            SecurityIdentification,
            TokenPrimary,
            &raw mut token,
        )
    })?;
    let token = Handle::checked(token)?;
    // SAFETY: `session` is a u32, the size passed; SYSTEM holds the privilege this needs.
    check(unsafe {
        SetTokenInformation(
            token.0,
            TokenSessionId,
            (&raw const session).cast::<c_void>(),
            4,
        )
    })?;
    let program = std::env::current_exe()?;
    let mut line = wide(&format!("\"{}\" {HELPER_ARG}", program.display()));
    let mut desktop = wide(r"winsta0\default");
    let startup = STARTUPINFOW {
        cb: u32::try_from(size_of::<STARTUPINFOW>()).unwrap_or(0),
        lpDesktop: desktop.as_mut_ptr(),
        ..STARTUPINFOW::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: `line` and `desktop` are writable, NUL-terminated and outlive the call;
    // `info` receives the new process's handles, which are closed or kept below.
    check(unsafe {
        CreateProcessAsUserW(
            token.0,
            std::ptr::null(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_NO_WINDOW,
            std::ptr::null(),
            std::ptr::null(),
            &raw const startup,
            &raw mut info,
        )
    })?;
    drop(Handle::checked(info.hThread));
    Ok(Running {
        process: Handle::checked(info.hProcess)?,
        session,
    })
}

/// Creates the Ctrl+Alt+Del event, which only `SYSTEM` can open, and a thread that calls
/// `SendSAS` each time the helper sets it.
fn forward_sas() -> io::Result<()> {
    let security = Security::from_sddl("D:P(A;;GA;;;SY)")?;
    let name = wide(SAS_EVENT);
    // SAFETY: `security` and `name` outlive the call; auto-reset, not set.
    let event =
        Handle::checked(unsafe { CreateEventW(security.attributes(), 0, 0, name.as_ptr()) })?;
    std::thread::Builder::new()
        .name("jcontrol-sas".into())
        .spawn(move || {
            // The whole handle moves here, so it lives, and closes, with this thread.
            let event = event;
            // SAFETY: `event` is a live event handle this thread owns.
            while unsafe { WaitForSingleObject(event.0, INFINITE) } == WAIT_OBJECT_0 {
                // SAFETY: FALSE: the caller is a service, not the signed-in user.
                unsafe { SendSAS(0) };
            }
        })?;
    Ok(())
}
