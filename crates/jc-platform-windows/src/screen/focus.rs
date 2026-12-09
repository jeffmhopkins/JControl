//! `focus_window` on Windows (ADR-0025): restore a window if it is minimized and bring it to
//! the front with the keyboard focus.
//!
//! Windows lets a process move another program's window to the foreground only in narrow
//! cases (the foreground lock): among them, when the process received the last input event,
//! or its thread shares input state with the foreground window's. So the usual workaround
//! runs here: attach this thread's input to the foreground window's thread
//! (`AttachThreadInput`), tap Alt as an injected key, then `SetForegroundWindow`, and
//! detach. The Alt tap holds F22 between its press and release, so if Windows still refuses,
//! the old window isn't left in menu mode by a bare Alt. JControl's own input watch ignores injected keys, so the tap doesn't count as
//! the user taking control back. The window counts as focused only once Windows says it is
//! the foreground window; otherwise the call fails rather than leave the taskbar flashing
//! and report success.

use std::thread::sleep;
use std::time::Duration;

use jc_core::platform::PlatformError;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_F22, VK_MENU,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, SW_RESTORE,
    SetForegroundWindow, ShowWindow,
};

use super::windows::find;

/// How long Windows has to make the window the foreground one, checked every [`POLL`].
const SETTLE: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(20);

/// Restores `hwnd` if it is minimized and makes it the foreground window.
///
/// # Errors
/// - [`PlatformError::NoSuchWindow`] when it isn't a window `list_windows` would give, nor
///   one of those minimized.
/// - [`PlatformError::Os`] when Windows keeps another window in front.
pub(super) fn focus(hwnd: HWND) -> Result<(), PlatformError> {
    find(hwnd)?;
    // SAFETY: IsIconic and ShowWindow take a handle that may be stale; Windows then fails
    // the call, and nothing here dereferences it.
    if unsafe { IsIconic(hwnd) } != 0 {
        // SAFETY: as above. The return value is the window's earlier visibility, not an
        // error.
        unsafe { ShowWindow(hwnd, SW_RESTORE) };
    }
    if is_foreground(hwnd) {
        return Ok(());
    }
    {
        let _attached = Attached::to_foreground();
        tap_alt();
        // SAFETY: both take a handle that may be stale; a refusal is seen below.
        unsafe {
            SetForegroundWindow(hwnd);
            BringWindowToTop(hwnd);
        }
    }
    let mut waited = Duration::ZERO;
    while waited < SETTLE {
        if is_foreground(hwnd) {
            return Ok(());
        }
        sleep(POLL);
        waited += POLL;
    }
    Err(PlatformError::Os {
        op: "SetForegroundWindow",
        message: String::from("Windows kept another window in front"),
    })
}

fn is_foreground(hwnd: HWND) -> bool {
    // SAFETY: GetForegroundWindow takes nothing and returns a handle or null.
    unsafe { GetForegroundWindow() == hwnd }
}

/// This thread's input attached to the foreground window's thread, detached on drop.
struct Attached {
    me: u32,
    other: u32,
}

impl Attached {
    /// Attaches, or does nothing when there is no foreground window, it is this thread's,
    /// or Windows refuses: `SetForegroundWindow` may still succeed after the Alt tap.
    fn to_foreground() -> Option<Self> {
        // SAFETY: GetForegroundWindow takes nothing; GetWindowThreadProcessId takes a handle
        // that may be null or stale, answering 0 then, and a null process-id pointer.
        let other =
            unsafe { GetWindowThreadProcessId(GetForegroundWindow(), core::ptr::null_mut()) };
        // SAFETY: takes nothing.
        let me = unsafe { GetCurrentThreadId() };
        if other == 0 || other == me {
            return None;
        }
        // SAFETY: both are thread ids; Windows refuses ones it can't attach with 0.
        (unsafe { AttachThreadInput(me, other, 1) } != 0).then_some(Self { me, other })
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        // SAFETY: undoes the attachment `to_foreground` made, once.
        unsafe { AttachThreadInput(self.me, self.other, 0) };
    }
}

/// Presses and releases Alt as injected input, so this process received the last input
/// event and Windows lets it set the foreground window. F22, which no program gives a
/// meaning, is tapped while Alt is down, so the release isn't a bare Alt that opens the
/// foreground window's menu.
fn tap_alt() {
    let key = |vk, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let inputs = [
        key(VK_MENU, 0),
        key(VK_F22, 0),
        key(VK_F22, KEYEVENTF_KEYUP),
        key(VK_MENU, KEYEVENTF_KEYUP),
    ];
    // SAFETY: `inputs` holds four INPUT values whose size is given; SendInput only reads them.
    // A refusal (such as UIPI against an elevated foreground window) leaves the lock to
    // decide, and the caller checks the outcome.
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            i32::try_from(size_of::<INPUT>()).unwrap_or(i32::MAX),
        )
    };
}
