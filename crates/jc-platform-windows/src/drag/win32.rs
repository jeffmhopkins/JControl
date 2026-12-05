//! The Win32 calls the drag thread makes, each behind a safe function (R-RUST-007): OLE's
//! set-up, the drop window, the cursor, a short message pump and the Escape key.

use std::ptr::null_mut;
use std::time::Instant;

use jc_core::platform::PlatformError;
use windows_sys::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_ESCAPE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, HWND_TOPMOST,
    KillTimer, LWA_ALPHA, MA_NOACTIVATE, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW,
    PostThreadMessageW, QS_ALLINPUT, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, ShowWindow, WM_MOUSEACTIVATE, WM_TIMER,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::capture::thread::os_error;

/// The drop window's timer, which hides it if no drag ends on it in time.
const HIDE_TIMER: usize = 1;

/// OLE, initialized on this thread until dropped. Not `Send`: it belongs to the thread.
pub(super) struct Ole(core::marker::PhantomData<*mut ()>);

impl Ole {
    /// Initializes OLE on this thread, as a single-threaded apartment, which drop targets
    /// need.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the thread is already in another apartment, or OLE fails.
    pub(super) fn new() -> Result<Self, PlatformError> {
        // SAFETY: the reserved argument must be null; `Drop` balances a success.
        let result = unsafe { OleInitialize(core::ptr::null()) };
        if result < 0 {
            return Err(PlatformError::Os {
                op: "OleInitialize",
                message: format!("HRESULT {result:#010x}"),
            });
        }
        Ok(Self(core::marker::PhantomData))
    }
}

impl Drop for Ole {
    fn drop(&mut self) {
        // SAFETY: balances the successful OleInitialize of `new`, on the same thread.
        unsafe { OleUninitialize() };
    }
}

/// The window class's name, NUL-terminated.
fn class_name() -> Vec<u16> {
    "JControlDropTarget\0".encode_utf16().collect()
}

/// The drop window's procedure: it never activates, and hides on its timer.
unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_TIMER if wparam == HIDE_TIMER => {
            hide_window(window);
            0
        }
        // SAFETY: the default handling, with this message's own arguments.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// Hides the drop window `window` and stops its timer. Hiding it twice does nothing.
pub(super) fn hide_window(window: HWND) {
    // SAFETY: `window` is the drag thread's own live drop window: the drop target and the
    // window procedure, the only callers, run on that thread while it lives. Killing a timer
    // that isn't set fails harmlessly.
    unsafe {
        KillTimer(window, HIDE_TIMER);
        ShowWindow(window, SW_HIDE);
    }
}

/// The nearly transparent, topmost window put under the pointer for a moment, so a drag
/// under way there enters it and shows its files. Destroyed on drop, and by Windows when its
/// thread ends.
pub(super) struct DropWindow(HWND);

impl DropWindow {
    /// Creates the window, hidden, on this thread.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when it could not be created.
    pub(super) fn new() -> Result<Self, PlatformError> {
        let class = class_name();
        // SAFETY: a null name asks for this process's own module.
        let module = unsafe { GetModuleHandleW(core::ptr::null()) };
        let class_info = WNDCLASSEXW {
            cbSize: u32::try_from(size_of::<WNDCLASSEXW>()).unwrap_or(0),
            lpfnWndProc: Some(window_proc),
            hInstance: module,
            lpszClassName: class.as_ptr(),
            ..WNDCLASSEXW::default()
        };
        // SAFETY: `class_info` is filled in and `class` outlives the call. A second start in
        // this process finds the class registered already, which is fine.
        if unsafe { RegisterClassExW(&raw const class_info) } == 0
            // SAFETY: reads this thread's last-error value.
            && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS
        {
            return Err(os_error("RegisterClassExW"));
        }
        // SAFETY: the class is registered and `class` outlives the call; the window is a
        // hidden popup with no parent, menu or creation data.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                class.as_ptr(),
                core::ptr::null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                module,
                core::ptr::null(),
            )
        };
        if window.is_null() {
            return Err(os_error("CreateWindowExW"));
        }
        let window = Self(window);
        // An alpha of 1 can't be seen, but still takes the pointer, so a drag finds it.
        // SAFETY: `window.0` is the layered window just created.
        if unsafe { SetLayeredWindowAttributes(window.0, 0, 1, LWA_ALPHA) } == 0 {
            return Err(os_error("SetLayeredWindowAttributes"));
        }
        Ok(window)
    }

    /// The window's handle, for the drop target. It stays on this thread.
    pub(super) const fn handle(&self) -> HWND {
        self.0
    }

    /// Shows the window centred on `at`, `size` pixels square, above every window and
    /// without activating it, for at most `for_ms` milliseconds.
    pub(super) fn show_around(&self, at: POINT, size: i32, for_ms: u32) {
        // SAFETY: `self.0` is this thread's own live window. Showing a window under the
        // pointer makes Windows send a mouse move, so a drag there notices it.
        unsafe {
            SetWindowPos(
                self.0,
                HWND_TOPMOST,
                at.x.saturating_sub(size / 2),
                at.y.saturating_sub(size / 2),
                size,
                size,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            SetTimer(self.0, HIDE_TIMER, for_ms, None);
        }
    }

    /// Hides the window.
    pub(super) fn hide(&self) {
        hide_window(self.0);
    }
}

impl Drop for DropWindow {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a window this thread created and has not destroyed.
        unsafe { DestroyWindow(self.0) };
    }
}

/// Where the pointer is, in physical pixels on the drag thread.
pub(super) fn cursor() -> Result<POINT, PlatformError> {
    let mut at = POINT { x: 0, y: 0 };
    // SAFETY: `at` is a valid POINT to write into.
    if unsafe { GetCursorPos(&raw mut at) } == 0 {
        return Err(os_error("GetCursorPos"));
    }
    Ok(at)
}

/// Runs this thread's window messages, COM's calls from other processes among them, until
/// `done` says so or `deadline` passes. Thread messages meant for the thread's own loop are
/// kept and posted again afterwards, in order.
pub(super) fn pump_until(deadline: Instant, mut done: impl FnMut() -> bool) {
    let mut kept = Vec::new();
    let mut msg = MSG::default();
    while !done() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let wait = u32::try_from(left.as_millis()).unwrap_or(u32::MAX).max(1);
        // SAFETY: waits on no handles, only for input or messages, for at most `wait`.
        unsafe { MsgWaitForMultipleObjects(0, core::ptr::null(), 0, wait, QS_ALLINPUT) };
        // SAFETY: `msg` is a valid MSG to write into; a null window takes every message of
        // this thread.
        while unsafe { PeekMessageW(&raw mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {
            if msg.hwnd.is_null() {
                kept.push((msg.message, msg.wParam, msg.lParam));
            } else {
                // SAFETY: `msg` came from PeekMessageW on this thread.
                unsafe { DispatchMessageW(&raw const msg) };
            }
        }
    }
    // SAFETY: takes no arguments and only reads the calling thread's id.
    let me = unsafe { GetCurrentThreadId() };
    for (message, wparam, lparam) in kept {
        // SAFETY: posts back to this thread a message it posted to itself before; a failure
        // can only mean the thread is ending.
        unsafe { PostThreadMessageW(me, message, wparam, lparam) };
    }
}

/// Presses and releases Escape, as one `SendInput` call, which ends a drag under way on this
/// PC without dropping it.
///
/// # Errors
/// [`PlatformError::Os`] when Windows refused the input.
pub(super) fn tap_escape() -> Result<(), PlatformError> {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_ESCAPE,
                wScan: 0x01,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let inputs = [key(0), key(KEYEVENTF_KEYUP)];
    // Two inputs of a few dozen bytes each: neither cast can truncate.
    let size = size_of::<INPUT>().cast_signed() as i32;
    // SAFETY: `inputs` holds two initialised INPUTs and outlives the call, which only reads
    // them, and `size` is the size of one.
    let sent = unsafe { SendInput(2, inputs.as_ptr(), size) };
    if sent == 2 {
        Ok(())
    } else {
        Err(os_error("SendInput"))
    }
}
