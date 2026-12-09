//! Safe wrappers over the GDI calls a screenshot makes (R-RUST-007). Every device context and
//! bitmap is owned by a type that releases it on `Drop`, and no raw handle leaves this file.

use std::ptr::null_mut;

use jc_core::platform::PlatformError;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, GetMonitorInfoW, HBITMAP, HDC,
    HGDIOBJ, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect, ReleaseDC, SRCCOPY, SelectObject,
};

use windows_sys::Win32::Storage::Xps::PrintWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::PW_RENDERFULLCONTENT;

use crate::capture::thread::{PhysicalPixels, os_error};

/// The whole desktop's device context, from `GetDC(NULL)`, released on drop.
struct ScreenDc(HDC);

impl ScreenDc {
    fn new() -> Result<Self, PlatformError> {
        // SAFETY: a null window asks for the whole screen's DC; a null return is an error.
        let dc = unsafe { GetDC(null_mut()) };
        if dc.is_null() {
            return Err(os_error("GetDC"));
        }
        Ok(Self(dc))
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        // SAFETY: `self.0` came from GetDC(NULL) and is released once, here.
        unsafe { ReleaseDC(null_mut(), self.0) };
    }
}

/// A memory device context compatible with the screen, deleted on drop.
struct MemoryDc(HDC);

impl MemoryDc {
    fn new(screen: &ScreenDc) -> Result<Self, PlatformError> {
        // SAFETY: `screen.0` is a live DC for as long as `screen` is borrowed.
        let dc = unsafe { CreateCompatibleDC(screen.0) };
        if dc.is_null() {
            return Err(os_error("CreateCompatibleDC"));
        }
        Ok(Self(dc))
    }
}

impl Drop for MemoryDc {
    fn drop(&mut self) {
        // SAFETY: `self.0` came from CreateCompatibleDC and is deleted once, here, after any
        // bitmap selected into it was swapped back out (`Selected` borrows it).
        unsafe { DeleteDC(self.0) };
    }
}

/// A top-down 32-bit DIB section and its pixels, deleted on drop.
struct Dib {
    bitmap: HBITMAP,
    bits: *const u8,
    len: usize,
}

impl Dib {
    fn new(dc: &MemoryDc, width: i32, height: i32, len: usize) -> Result<Self, PlatformError> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or(0),
                biWidth: width,
                // Negative: rows run top to bottom, as PNG wants them.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        let mut bits = null_mut();
        // SAFETY: `info` describes a plain 32-bit RGB DIB and outlives the call; `bits` is a
        // valid pointer to write the pixels' address into. No file mapping is used.
        let bitmap = unsafe {
            CreateDIBSection(
                dc.0,
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut bits,
                null_mut(),
                0,
            )
        };
        if bitmap.is_null() || bits.is_null() {
            return Err(os_error("CreateDIBSection"));
        }
        Ok(Self {
            bitmap,
            bits: bits.cast_const().cast(),
            len,
        })
    }

    /// The pixels, 4 bytes each in blue, green, red, unused order, top row first.
    fn pixels(&self) -> &[u8] {
        // SAFETY: GDI allocated `len` (= width × height × 4, 32-bit rows need no padding)
        // bytes at `bits` for this DIB, which lives as long as `self`.
        unsafe { std::slice::from_raw_parts(self.bits, self.len) }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: `self.bitmap` came from CreateDIBSection, is no longer selected into a DC
        // (`Selected` borrows `self`, so it was dropped first) and is deleted once, here.
        unsafe { DeleteObject(self.bitmap) };
    }
}

/// A bitmap selected into a memory DC; dropping it selects back what was there before, so
/// both can then be deleted.
struct Selected<'a> {
    dc: &'a MemoryDc,
    previous: HGDIOBJ,
}

impl<'a> Selected<'a> {
    fn new(dc: &'a MemoryDc, dib: &'a Dib) -> Result<Self, PlatformError> {
        // SAFETY: both handles are live for `'a`.
        let previous = unsafe { SelectObject(dc.0, dib.bitmap) };
        if previous.is_null() {
            return Err(os_error("SelectObject"));
        }
        Ok(Self { dc, previous })
    }
}

impl Drop for Selected<'_> {
    fn drop(&mut self) {
        // SAFETY: puts back the object SelectObject returned into the DC it came from.
        unsafe { SelectObject(self.dc.0, self.previous) };
    }
}

/// Whether a monitor of this PC covers exactly the rectangle at (`x`, `y`), `width` by
/// `height` physical pixels, now. False once that monitor was unplugged, moved or resized.
fn is_a_monitor(x: i32, y: i32, width: i32, height: i32) -> bool {
    let rect = RECT {
        left: x,
        top: y,
        right: x.saturating_add(width),
        bottom: y.saturating_add(height),
    };
    // SAFETY: `rect` outlives the call; with MONITOR_DEFAULTTONULL a rectangle no monitor
    // touches returns null.
    let monitor = unsafe { MonitorFromRect(&raw const rect, MONITOR_DEFAULTTONULL) };
    if monitor.is_null() {
        return false;
    }
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(0),
        ..MONITORINFO::default()
    };
    // SAFETY: `info` is a MONITORINFO whose size field says so; a monitor that went away
    // since makes the call fail, which counts as none.
    if unsafe { GetMonitorInfoW(monitor, &raw mut info) } == 0 {
        return false;
    }
    let found = info.rcMonitor;
    (found.left, found.top, found.right, found.bottom)
        == (rect.left, rect.top, rect.right, rect.bottom)
}

/// The desktop's pixels in the rectangle at (`x`, `y`), `width` by `height` physical pixels,
/// 4 bytes each (blue, green, red, unused), top row first.
///
/// The caller checked that the sizes are positive and that `width × height × 4` fits.
///
/// # Errors
/// [`PlatformError::Os`] when no monitor covers exactly that rectangle any more, or a GDI
/// call fails, such as while the secure desktop (the lock screen or an elevation prompt) is
/// showing, which no unelevated process can read.
pub(super) fn grab(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    len: usize,
) -> Result<Vec<u8>, PlatformError> {
    let _pixels = PhysicalPixels::new();
    if !is_a_monitor(x, y, width, height) {
        return Err(PlatformError::Os {
            op: "MonitorFromRect",
            message: String::from("no monitor covers that area any more"),
        });
    }
    let screen = ScreenDc::new()?;
    let memory = MemoryDc::new(&screen)?;
    let dib = Dib::new(&memory, width, height, len)?;
    {
        let _selected = Selected::new(&memory, &dib)?;
        // SAFETY: both DCs are live; the destination's bitmap is `width` by `height`, and a
        // source rectangle is a whole monitor, just checked.
        // CAPTUREBLT includes layered windows, as the user sees them.
        let copied = unsafe {
            BitBlt(
                memory.0,
                0,
                0,
                width,
                height,
                screen.0,
                x,
                y,
                SRCCOPY | CAPTUREBLT,
            )
        };
        if copied == 0 {
            return Err(os_error("BitBlt"));
        }
        // SAFETY: takes no arguments; it finishes GDI's queued drawing on this thread so the
        // DIB's memory holds the copied pixels before it is read.
        unsafe { GdiFlush() };
    }
    Ok(dib.pixels().to_vec())
}

/// Window `hwnd`'s own pixels, as it draws itself with `PrintWindow` and
/// `PW_RENDERFULLCONTENT` (so DirectX and browser content shows too), into a bitmap the size
/// of its window rectangle, `width` by `height`, 4 bytes a pixel (blue, green, red, unused),
/// top row first (ADR-0025). Other windows covering it don't show.
///
/// The caller checked that the sizes are positive and that `width × height × 4` fits.
///
/// # Errors
/// [`PlatformError::Os`] when a GDI call fails, or the window doesn't draw itself, as a hung
/// or elevated program's may not.
pub(super) fn print_window(
    hwnd: HWND,
    width: i32,
    height: i32,
    len: usize,
) -> Result<Vec<u8>, PlatformError> {
    let screen = ScreenDc::new()?;
    let memory = MemoryDc::new(&screen)?;
    let dib = Dib::new(&memory, width, height, len)?;
    {
        let _selected = Selected::new(&memory, &dib)?;
        // SAFETY: the DC is live and holds a bitmap of the window rectangle's size; the
        // handle may be stale, which makes the call fail.
        if unsafe { PrintWindow(hwnd, memory.0, PW_RENDERFULLCONTENT) } == 0 {
            return Err(os_error("PrintWindow"));
        }
        // SAFETY: takes no arguments; finishes GDI's queued drawing before the read.
        unsafe { GdiFlush() };
    }
    Ok(dib.pixels().to_vec())
}
