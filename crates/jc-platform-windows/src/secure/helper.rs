//! The helper (ADR-0030): one process in the console session, started by the service with a
//! `SYSTEM` token, serving the pipe that session's user's JControl hands input to.
//!
//! The pipe's access list admits `SYSTEM` and the user signed in to this session, at medium
//! integrity or above, and only from this machine; the helper also checks the client runs in
//! this session. It takes one client at a time. Before each injection it moves its thread to
//! whichever desktop has input, so the input reaches the normal desktop, the lock screen or a
//! UAC prompt alike. It reads nothing back but whether Windows took the input, and releases
//! every key and button it pressed when the client goes (R-INPUT-001).

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::os::windows::io::FromRawHandle as _;

use windows_sys::Win32::Foundation::{ERROR_PIPE_CONNECTED, GetLastError, HANDLE};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientSessionId,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, HDESK, OpenInputDesktop, SetThreadDesktop,
};
use windows_sys::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    KEYEVENTF_KEYUP, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP,
};

use super::sys::{self, Handle, Security, wide};
use super::wire::{self, Request, Status};
use super::{SAS_EVENT, VERSION, pipe_name};
use crate::inject::{Injection, send_raw};

/// `GENERIC_ALL`, for the input desktop: injecting needs journal-playback access.
const GENERIC_ALL: u32 = 0x1000_0000;

/// Serves the pipe until the service ends this process. Returns only on an error that leaves
/// it nothing to serve: no user signed in to this session, or the pipe's name taken.
///
/// # Errors
/// The OS error that stopped it.
pub fn run() -> io::Result<()> {
    let session = sys::own_session()?;
    let user = sys::token_sid(&sys::user_token(session)?)?;
    let security = Security::from_sddl(&pipe_sddl(&user))?;
    let name = wide(&pipe_name(session));
    // SAFETY: `name` is NUL-terminated and `security` outlives the call. The first-instance
    // flag fails the call if anything else holds the name. This one instance is kept for
    // the helper's life, disconnected and reconnected per client, so the name is never free.
    let raw = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            4096,
            4096,
            0,
            security.attributes(),
        )
    };
    let pipe = Handle::checked(raw)?;
    let mut desktop = InputDesktop(None);
    loop {
        // SAFETY: `pipe` is a live pipe handle; no OVERLAPPED, so the call waits.
        let connected = unsafe { ConnectNamedPipe(pipe.0, std::ptr::null_mut()) } != 0
            // SAFETY: reads this thread's last error.
            || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
        if connected && client_session(pipe.0) == Some(session) {
            // SAFETY: `pipe` is a live handle; the File borrows it only for this serve, and
            // `forget` below keeps it from closing what `pipe` owns.
            let file = unsafe { File::from_raw_handle(pipe.0) };
            let mut held = Held::default();
            let _ = serve(&file, &mut desktop, &mut held);
            let _ = inject(&mut desktop, &held.releases());
            std::mem::forget(file);
        }
        // SAFETY: `pipe` is a live server end; disconnecting a client that left is harmless.
        unsafe { DisconnectNamedPipe(pipe.0) };
    }
}

/// The pipe's security descriptor for the user whose SID is `user`. Owned by `SYSTEM`, which
/// the client checks, since no user's program can make an object `SYSTEM` owns. `SYSTEM` may
/// do anything; the user may read and write data (`0x12008B`: `FILE_GENERIC_READ` and
/// `FILE_WRITE_DATA`) but not create an instance of the pipe (`FILE_APPEND_DATA`). Medium
/// integrity and above.
fn pipe_sddl(user: &str) -> String {
    format!("O:SYD:P(A;;GA;;;SY)(A;;0x12008b;;;{user})S:(ML;;NW;;;ME)")
}

/// The session the pipe's client runs in.
fn client_session(pipe: HANDLE) -> Option<u32> {
    let mut session = 0_u32;
    // SAFETY: `pipe` is a connected server end and `session` a valid u32 to write into.
    (unsafe { GetNamedPipeClientSessionId(pipe, &raw mut session) } != 0).then_some(session)
}

/// Answers requests until the client goes or sends what the helper doesn't take.
fn serve(file: &File, desktop: &mut InputDesktop, held: &mut Held) -> io::Result<()> {
    let mut io = file;
    // Nothing is injected until the client has said hello at this build's version.
    let mut greeted = false;
    loop {
        let mut len = [0_u8; 2];
        io.read_exact(&mut len)?;
        let len = usize::from(u16::from_le_bytes(len));
        if len == 0 || len > wire::MAX_BODY {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut body = vec![0_u8; len];
        io.read_exact(&mut body)?;
        let answer = match wire::decode(&body) {
            Some(Request::Hello(version)) => {
                // A hello is answered with a hello; each side refuses another version.
                io.write_all(&wire::frame(&wire::hello(VERSION)))?;
                greeted = version == VERSION;
                if !greeted {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                continue;
            }
            Some(Request::Inject(_) | Request::Sas) if !greeted => {
                io.write_all(&wire::frame(&[Status::Malformed as u8]))?;
                return Err(io::ErrorKind::InvalidData.into());
            }
            Some(Request::Inject(records)) => {
                held.note(&records);
                if inject(desktop, &records) {
                    Status::Done
                } else {
                    Status::Refused
                }
            }
            Some(Request::Sas) => {
                if ask_for_sas() {
                    Status::Done
                } else {
                    Status::Refused
                }
            }
            None => {
                io.write_all(&wire::frame(&[Status::Malformed as u8]))?;
                return Err(io::ErrorKind::InvalidData.into());
            }
        };
        io.write_all(&wire::frame(&[answer as u8]))?;
    }
}

/// Moves this thread to the input desktop, then sends `records` there. `false` when Windows
/// refused them.
fn inject(desktop: &mut InputDesktop, records: &[Injection]) -> bool {
    if records.is_empty() {
        return true;
    }
    desktop.follow();
    send_raw(records).is_ok()
}

/// Sets the service's Ctrl+Alt+Del event. `false` when it couldn't.
fn ask_for_sas() -> bool {
    let name = wide(SAS_EVENT);
    // SAFETY: `name` is NUL-terminated; the handle is owned and closed below.
    let Ok(event) = Handle::checked(unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) })
    else {
        return false;
    };
    // SAFETY: `event` is a live event handle opened with modify access.
    unsafe { SetEvent(event.0) != 0 }
}

/// The desktop this thread is on, once it has moved to one.
struct InputDesktop(Option<HDESK>);

impl InputDesktop {
    /// Moves this thread to the desktop that has input now, if it isn't there already. Fails
    /// quietly: the injection then reports the refusal.
    fn follow(&mut self) {
        // SAFETY: plain flags; a null return means no access, handled below.
        let input = unsafe { OpenInputDesktop(0, 0, GENERIC_ALL) };
        if input.is_null() {
            return;
        }
        // SAFETY: `input` is a live desktop handle and this thread has no windows or hooks,
        // so it may change desktop.
        if unsafe { SetThreadDesktop(input) } == 0 {
            // SAFETY: `input` was opened above and is closed once.
            unsafe { CloseDesktop(input) };
            return;
        }
        if let Some(old) = self.0.replace(input) {
            // SAFETY: `old` was this thread's desktop, which it has just left.
            unsafe { CloseDesktop(old) };
        }
    }
}

impl Drop for InputDesktop {
    fn drop(&mut self) {
        if let Some(desk) = self.0.take() {
            // SAFETY: a desktop handle this value opened; closing the thread's current
            // desktop fails harmlessly.
            unsafe { CloseDesktop(desk) };
        }
    }
}

/// The keys and buttons the client has pressed and not released through the helper.
#[derive(Debug, Default)]
struct Held {
    /// Keys, by scan code and their key flags with the up flag cleared.
    keys: BTreeSet<(u16, u16, u32)>,
    /// Mouse buttons, by their up flag and mouse data.
    buttons: BTreeSet<(u32, u32)>,
}

impl Held {
    fn note(&mut self, records: &[Injection]) {
        for record in records {
            match *record {
                Injection::Key { vk, scan, flags } => {
                    let key = (vk, scan, flags & !KEYEVENTF_KEYUP);
                    if flags & KEYEVENTF_KEYUP == 0 {
                        self.keys.insert(key);
                    } else {
                        self.keys.remove(&key);
                    }
                }
                Injection::Mouse { data, flags, .. } => {
                    for (down, up) in [
                        (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
                        (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
                        (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
                        (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP),
                    ] {
                        let x = if down == MOUSEEVENTF_XDOWN { data } else { 0 };
                        if flags & down != 0 {
                            self.buttons.insert((up, x));
                        }
                        if flags & up != 0 {
                            self.buttons.remove(&(up, x));
                        }
                    }
                }
            }
        }
    }

    /// The records that release everything still held.
    fn releases(&self) -> Vec<Injection> {
        let keys = self.keys.iter().map(|&(vk, scan, flags)| Injection::Key {
            vk,
            scan,
            flags: flags | KEYEVENTF_KEYUP,
        });
        let buttons = self.buttons.iter().map(|&(up, data)| Injection::Mouse {
            dx: 0,
            dy: 0,
            data,
            flags: up,
        });
        keys.chain(buttons).collect()
    }
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::KEYEVENTF_SCANCODE;
    use windows_sys::Win32::UI::WindowsAndMessaging::XBUTTON1;

    use super::*;

    #[test]
    fn a_client_that_goes_leaves_nothing_held() {
        let ctrl = |up: u32| Injection::Key {
            vk: 0,
            scan: 0x1d,
            flags: KEYEVENTF_SCANCODE | up,
        };
        let back = |flags| Injection::Mouse {
            dx: 0,
            dy: 0,
            data: XBUTTON1 as u32,
            flags,
        };
        let mut held = Held::default();
        held.note(&[
            ctrl(0),
            back(MOUSEEVENTF_XDOWN),
            Injection::Mouse {
                dx: 0,
                dy: 0,
                data: 0,
                flags: MOUSEEVENTF_LEFTDOWN,
            },
        ]);
        held.note(&[Injection::Mouse {
            dx: 0,
            dy: 0,
            data: 0,
            flags: MOUSEEVENTF_LEFTUP,
        }]);
        assert_eq!(
            held.releases(),
            vec![ctrl(KEYEVENTF_KEYUP), back(MOUSEEVENTF_XUP)]
        );
        held.note(&held.releases());
        assert!(held.releases().is_empty());
    }
}

#[cfg(test)]
mod sddl_tests {
    use super::super::sys::Security;
    use super::pipe_sddl;

    #[test]
    fn the_pipes_security_descriptor_parses() {
        assert!(Security::from_sddl(&pipe_sddl("S-1-5-21-1-2-3-1001")).is_ok());
    }
}
