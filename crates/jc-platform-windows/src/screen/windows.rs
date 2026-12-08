//! `list_windows` on Windows (ADR-0022): the top-level windows `EnumWindows` gives, in its
//! order, topmost first, read each time an agent asks.
//!
//! A window counts when it is visible, not minimized, not cloaked (DWM hides windows on
//! other virtual desktops and suspended Store apps that way), not a tool window, has a
//! title, and isn't this process's own. Its rectangle is DWM's extended frame bounds, the
//! window as drawn without its invisible resize border, read in physical pixels like the
//! monitor list; its program is the file name of its process's image. Nothing is kept
//! between calls.

use core::ffi::c_void;

use jc_core::msg::Position;
use jc_core::platform::{DesktopWindow, PlatformError};
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, WS_EX_TOOLWINDOW,
};
use windows_sys::core::BOOL;

use crate::capture::thread::{PhysicalPixels, os_error};

/// The most top-level windows read; a desktop with more is cut.
const MAX_WINDOWS: usize = 4096;

/// The longest title read, in UTF-16 units: more than an agent is given.
const MAX_TITLE: usize = 512;

/// The windows on screen now, topmost first, leaving out this process's own.
///
/// # Errors
/// [`PlatformError::Os`] when `EnumWindows` fails.
pub(super) fn list() -> Result<Vec<DesktopWindow>, PlatformError> {
    let _pixels = PhysicalPixels::new();
    let mut handles: Vec<HWND> = Vec::new();
    // SAFETY: `collect` only pushes onto the `Vec` whose address it is given, which lives,
    // unaliased, until `EnumWindows` returns; EnumWindows calls it on this thread only.
    let ok = unsafe { EnumWindows(Some(collect), core::ptr::from_mut(&mut handles) as LPARAM) };
    // The callback stops the walk at MAX_WINDOWS, which EnumWindows reports as a failure.
    if ok == 0 && handles.len() < MAX_WINDOWS {
        return Err(os_error("EnumWindows"));
    }
    // SAFETY: GetForegroundWindow takes nothing and returns a handle or null.
    let foreground = unsafe { GetForegroundWindow() };
    let own = std::process::id();
    Ok(handles
        .into_iter()
        .filter_map(|hwnd| describe(hwnd, foreground, own))
        .collect())
}

/// `EnumWindows`' callback: adds `hwnd` to the `Vec<HWND>` that `list` points `lparam` at.
unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `list` passes the address of its own `Vec<HWND>`, alive and not otherwise
    // borrowed while `EnumWindows` runs.
    let handles = unsafe { &mut *(lparam as *mut Vec<HWND>) };
    handles.push(hwnd);
    BOOL::from(handles.len() < MAX_WINDOWS)
}

/// One top-level window as a [`DesktopWindow`], or `None` when it isn't one an agent should
/// see or it went away.
fn describe(hwnd: HWND, foreground: HWND, own_pid: u32) -> Option<DesktopWindow> {
    // SAFETY: each call takes a window handle, which may be stale: Windows then fails the
    // call or answers false, and nothing here dereferences the handle itself.
    let shown = unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 };
    if !shown {
        return None;
    }
    // SAFETY: as above; GWL_EXSTYLE is a valid index for every window.
    let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) }.cast_unsigned();
    if ex_style & WS_EX_TOOLWINDOW != 0 || cloaked(hwnd) {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: `pid` is a live u32 for the call to write.
    unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
    if pid == own_pid {
        return None;
    }
    let title = title(hwnd);
    if title.is_empty() {
        return None;
    }
    let rect = bounds(hwnd)?;
    let width = u32::try_from(rect.right.checked_sub(rect.left)?).ok()?;
    let height = u32::try_from(rect.bottom.checked_sub(rect.top)?).ok()?;
    if width == 0 || height == 0 {
        return None;
    }
    Some(DesktopWindow {
        title,
        program: program(pid).unwrap_or_default(),
        focused: hwnd == foreground,
        origin: Position {
            x: rect.left,
            y: rect.top,
        },
        width,
        height,
    })
}

/// Whether DWM cloaks the window, as on another virtual desktop.
fn cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: DWMWA_CLOAKED writes one u32 into `cloaked`, whose size is given.
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED.cast_unsigned(),
            (&raw mut cloaked).cast::<c_void>(),
            size_of::<u32>() as u32,
        )
    };
    hr >= 0 && cloaked != 0
}

/// The window as drawn: DWM's extended frame bounds, else its window rectangle.
fn bounds(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: DWMWA_EXTENDED_FRAME_BOUNDS writes one RECT into `rect`, whose size is given.
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS.cast_unsigned(),
            (&raw mut rect).cast::<c_void>(),
            size_of::<RECT>() as u32,
        )
    };
    if hr >= 0 {
        return Some(rect);
    }
    // SAFETY: GetWindowRect writes one RECT into `rect`.
    (unsafe { GetWindowRect(hwnd, &raw mut rect) } != 0).then_some(rect)
}

/// The window's title, at most [`MAX_TITLE`] UTF-16 units; empty when it has none.
fn title(hwnd: HWND) -> String {
    let mut buffer = [0u16; MAX_TITLE + 1];
    // SAFETY: the buffer holds MAX_TITLE + 1 units, the count given, so the call writes
    // within it; for another process's window it copies the stored caption and sends no
    // message, so a hung window can't block it.
    let len = unsafe { GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    let len = usize::try_from(len).unwrap_or(0).min(MAX_TITLE);
    String::from_utf16_lossy(&buffer[..len])
}

/// The file name of process `pid`'s image, such as `notepad.exe`, or `None` when it can't
/// be read, as for an elevated process.
fn program(pid: u32) -> Option<String> {
    // SAFETY: OpenProcess takes plain values and returns a handle or null, checked below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: `process` is the open handle; `path` holds `len` units, which the call
    // overwrites with the length it wrote.
    let ok = unsafe {
        QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path.as_mut_ptr(), &raw mut len)
    };
    // SAFETY: `process` is the handle OpenProcess returned, closed once.
    unsafe { CloseHandle(process) };
    if ok == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(path.get(..len as usize)?);
    Some(file_name(&path).to_owned())
}

/// The last component of a Windows path.
fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_the_images_file_name() {
        assert_eq!(file_name(r"C:\Windows\System32\notepad.exe"), "notepad.exe");
        assert_eq!(file_name("Code.exe"), "Code.exe");
    }

    #[test]
    fn this_desktops_windows_list_without_failing() {
        // The CI runner's desktop may have no windows; the call must still succeed, and
        // never list this test process's own.
        let listed = list().expect("EnumWindows works");
        assert!(listed.iter().all(|w| w.width > 0 && w.height > 0));
    }
}
