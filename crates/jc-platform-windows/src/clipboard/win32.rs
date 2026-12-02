//! Safe wrappers over the Win32 clipboard and global-memory calls this module makes
//! (R-RUST-007). Every handle is owned by a type that releases it on `Drop`, and no raw handle
//! leaves this file except the listener window's, which stays on its thread.

use std::time::Duration;

use jc_core::platform::PlatformError;
use windows_sys::Win32::Foundation::{GetLastError, GlobalFree, HGLOBAL, HWND};
use windows_sys::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, RemoveClipboardFormatListener, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG,
    PostThreadMessageW,
};

/// How many times [`Clipboard::open`] tries while another app holds the clipboard, and how
/// long it waits between tries.
const OPEN_TRIES: u32 = 20;
const OPEN_RETRY_DELAY: Duration = Duration::from_millis(10);

/// The last OS error, as a [`PlatformError::Os`] for `op`.
pub(super) fn last_error(op: &'static str) -> PlatformError {
    // SAFETY: GetLastError only reads the calling thread's last-error value.
    let code = unsafe { GetLastError() };
    PlatformError::Os {
        op,
        message: std::io::Error::from_raw_os_error(code.cast_signed()).to_string(),
    }
}

/// `text` as a NUL-terminated UTF-16 string.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(core::iter::once(0)).collect()
}

/// The id of a registered clipboard format, such as `"PNG"`, or `None` when it could not be
/// registered.
pub(super) fn register_format(name: &str) -> Option<u32> {
    let name = wide(name);
    // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call.
    let id = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
    (id != 0).then_some(id)
}

/// The clipboard's sequence number, which changes each time its content does, or `None`
/// when this process may not read it.
pub(super) fn sequence_number() -> Option<u32> {
    // SAFETY: takes no arguments and only reads the window station's counter.
    let number = unsafe { GetClipboardSequenceNumber() };
    (number != 0).then_some(number)
}

/// The calling thread's id, which [`post_thread_message`] takes.
pub(super) fn current_thread_id() -> u32 {
    // SAFETY: takes no arguments and only reads the calling thread's id.
    unsafe { GetCurrentThreadId() }
}

/// Wakes the thread `thread_id`'s message loop with `message`.
///
/// # Errors
/// [`PlatformError::Os`] when the message could not be posted, such as when the thread has
/// ended.
pub(super) fn post_thread_message(thread_id: u32, message: u32) -> Result<(), PlatformError> {
    // SAFETY: posting a message with no pointers in it to a thread id; an id that is no
    // longer valid makes the call fail, which is reported.
    if unsafe { PostThreadMessageW(thread_id, message, 0, 0) } == 0 {
        return Err(last_error("PostThreadMessageW"));
    }
    Ok(())
}

/// A hidden message-only window that owns what this module writes to the clipboard, and
/// receives `WM_CLIPBOARDUPDATE` once it [`listens`](Window::listen). It belongs to the
/// thread that created it; it is not `Send`, since `HWND` is a raw pointer.
pub(super) struct Window {
    hwnd: HWND,
    listening: bool,
}

impl Window {
    /// Creates the window on the calling thread, which must run [`Window::next_message`].
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the window could not be created.
    pub(super) fn new() -> Result<Self, PlatformError> {
        // The predefined STATIC class needs no registration; a message-only window never
        // shows, and WM_CLIPBOARDUPDATE is posted, so it is read from the loop, not the class.
        let class = wide("STATIC");
        // SAFETY: a null module name asks for this executable's handle, which needs no
        // release.
        let instance = unsafe { GetModuleHandleW(core::ptr::null()) };
        // SAFETY: `class` is a NUL-terminated UTF-16 string that outlives the call; the other
        // pointers are null, which CreateWindowExW accepts for a nameless message-only window.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                core::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                core::ptr::null_mut(),
                instance,
                core::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(last_error("CreateWindowExW"));
        }
        Ok(Self {
            hwnd,
            listening: false,
        })
    }

    /// From now on, the clipboard posts `WM_CLIPBOARDUPDATE` to this window when it changes.
    /// Listening again does nothing.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the listener could not be added.
    pub(super) fn listen(&mut self) -> Result<(), PlatformError> {
        if self.listening {
            return Ok(());
        }
        // SAFETY: `self.hwnd` is a live window this thread created.
        if unsafe { AddClipboardFormatListener(self.hwnd) } == 0 {
            return Err(last_error("AddClipboardFormatListener"));
        }
        self.listening = true;
        Ok(())
    }

    /// Waits for this thread's next message, dispatches it if it is for a window, and
    /// returns its id; `None` once the loop should end (`WM_QUIT` or an error).
    pub(super) fn next_message(&self) -> Option<u32> {
        let mut message = MSG::default();
        // SAFETY: `message` is a valid MSG to write into; a null window reads every message
        // of this thread, posted thread messages included.
        let got = unsafe { GetMessageW(&raw mut message, core::ptr::null_mut(), 0, 0) };
        if got == 0 || got == -1 {
            return None;
        }
        if !message.hwnd.is_null() {
            // SAFETY: `message` was just filled in by GetMessageW. A WM_CLIPBOARDUPDATE
            // reaches the STATIC class's procedure, which ignores it.
            unsafe { DispatchMessageW(&raw const message) };
        }
        Some(message.message)
    }

    /// Opens the clipboard with this window as its owner, trying again for a while when
    /// another app holds it.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when it is still held after every try.
    pub(super) fn open(&self) -> Result<Clipboard<'_>, PlatformError> {
        for _ in 1..OPEN_TRIES {
            // SAFETY: `self.hwnd` is a live window this thread created.
            if unsafe { OpenClipboard(self.hwnd) } != 0 {
                return Ok(Clipboard { _window: self });
            }
            std::thread::sleep(OPEN_RETRY_DELAY);
        }
        // SAFETY: as above.
        if unsafe { OpenClipboard(self.hwnd) } != 0 {
            return Ok(Clipboard { _window: self });
        }
        Err(last_error("OpenClipboard"))
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        if self.listening {
            // SAFETY: `self.hwnd` is still live, and was added as a listener.
            unsafe { RemoveClipboardFormatListener(self.hwnd) };
        }
        // SAFETY: `self.hwnd` is a window this thread created and has not destroyed.
        unsafe { DestroyWindow(self.hwnd) };
    }
}

/// The open clipboard, closed on `Drop`. Borrows the owner [`Window`], so it can't outlive it.
pub(super) struct Clipboard<'window> {
    _window: &'window Window,
}

impl Clipboard<'_> {
    /// Whether the clipboard offers `format`, as it holds it or can convert to it.
    pub(super) fn has(&self, format: u32) -> bool {
        // SAFETY: only reads the clipboard's format list.
        unsafe { IsClipboardFormatAvailable(format) != 0 }
    }

    /// A copy of the bytes the clipboard holds in `format`, or `None` when it has none.
    pub(super) fn get(&self, format: u32) -> Option<Vec<u8>> {
        // SAFETY: the clipboard is open (`self` exists); the handle returned belongs to the
        // clipboard and is only read below, never freed.
        let handle = unsafe { GetClipboardData(format) };
        if handle.is_null() {
            return None;
        }
        let locked = Locked::new(handle)?;
        Some(locked.bytes().to_vec())
    }

    /// Removes everything from the clipboard and makes the owner window its owner.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when it could not be emptied.
    pub(super) fn empty(&self) -> Result<(), PlatformError> {
        // SAFETY: the clipboard is open, with an owner window, as EmptyClipboard requires.
        if unsafe { EmptyClipboard() } == 0 {
            return Err(last_error("EmptyClipboard"));
        }
        Ok(())
    }

    /// Puts a copy of `bytes` on the clipboard as `format`.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the memory could not be allocated or the clipboard refused
    /// it.
    pub(super) fn set(&self, format: u32, bytes: &[u8]) -> Result<(), PlatformError> {
        let memory = Global::copy_of(bytes)?;
        // SAFETY: the clipboard is open and emptied by this owner; `memory` is a movable
        // global block, unlocked, as SetClipboardData requires.
        let placed = unsafe { SetClipboardData(format, memory.handle) };
        if placed.is_null() {
            return Err(last_error("SetClipboardData"));
        }
        // The clipboard owns the block now.
        memory.release();
        Ok(())
    }
}

impl Drop for Clipboard<'_> {
    fn drop(&mut self) {
        // SAFETY: this thread opened the clipboard when `self` was made, and closes it once.
        unsafe { CloseClipboard() };
    }
}

/// A movable global memory block this module allocated, freed on `Drop` unless released.
struct Global {
    handle: HGLOBAL,
}

impl Global {
    /// A new block holding a copy of `bytes`.
    fn copy_of(bytes: &[u8]) -> Result<Self, PlatformError> {
        // SAFETY: allocates a movable block; a null result is checked below. A zero-length
        // request still gets a valid block.
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) };
        if handle.is_null() {
            return Err(last_error("GlobalAlloc"));
        }
        let block = Self { handle };
        let mut locked = Locked::new(block.handle).ok_or_else(|| last_error("GlobalLock"))?;
        locked.bytes_mut()[..bytes.len()].copy_from_slice(bytes);
        drop(locked);
        Ok(block)
    }

    /// Gives the block away, as SetClipboardData took it.
    fn release(self) {
        core::mem::forget(self);
    }
}

impl Drop for Global {
    fn drop(&mut self) {
        // SAFETY: `self.handle` was allocated by GlobalAlloc, is unlocked, and was not given
        // away (`release` skips this).
        unsafe { GlobalFree(self.handle) };
    }
}

/// A locked global memory block, unlocked on `Drop`.
struct Locked {
    handle: HGLOBAL,
    data: *mut u8,
    len: usize,
}

impl Locked {
    /// Locks `handle`, or `None` when it could not be locked.
    fn new(handle: HGLOBAL) -> Option<Self> {
        // SAFETY: `handle` is a global memory block that stays alive while this lock lives:
        // the clipboard's, while the clipboard is open, or one this module owns.
        let data = unsafe { GlobalLock(handle) }.cast::<u8>();
        if data.is_null() {
            return None;
        }
        // SAFETY: as above.
        let len = unsafe { GlobalSize(handle) };
        Some(Self { handle, data, len })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the block is locked, so `data` points at `len` readable bytes until `Drop`.
        unsafe { core::slice::from_raw_parts(self.data, self.len) }
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: as in `bytes`; `&mut self` makes this the only view of the block.
        unsafe { core::slice::from_raw_parts_mut(self.data, self.len) }
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        // SAFETY: `self.handle` was locked once by `Locked::new`; this unlocks it once.
        unsafe { GlobalUnlock(self.handle) };
    }
}
