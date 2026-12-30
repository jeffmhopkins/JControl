//! [`WindowsDisplays`]: the monitor list from this PC's display settings, and a watch for
//! changes to it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::null_mut;

use jc_core::msg::{Monitor, Monitors, Orientation, Position};
use jc_core::platform::{Displays, DisplaysChanged, PlatformError, Sink};
use windows_sys::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    DEVMODEW, DMDO_90, DMDO_180, DMDO_270, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors,
    EnumDisplaySettingsW, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONULL, MONITORINFO,
    MONITORINFOEXW, MonitorFromRect,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, MONITORINFOF_PRIMARY, RegisterClassExW,
    WM_DISPLAYCHANGE, WNDCLASSEXW, WS_OVERLAPPED,
};

use crate::capture::thread::{MessageThread, PhysicalPixels, os_error};

/// The monitor a display reports, before it is placed in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    /// The GDI device name, such as `\\.\DISPLAY2`.
    device: String,
    /// The monitor's model, as the display settings name it; empty when unknown.
    friendly: String,
    /// Its rectangle on the desktop: left, top, right, bottom.
    rect: (i32, i32, i32, i32),
    /// Windows' `DMDO_*` orientation.
    orientation: u32,
    primary: bool,
    /// Its DPI as its display scale sets it, 96 at 100%; `None` when Windows can't say.
    dpi: Option<u32>,
}

/// A monitor's DPI as its display scale in percent: 96 is 100, 144 is 150. A monitor whose
/// DPI Windows can't say is at [`Monitor::NO_SCALE`].
fn scale_percent(dpi: Option<u32>) -> u16 {
    dpi.and_then(|dpi| u16::try_from((u64::from(dpi) * 100 + 48) / 96).ok())
        .unwrap_or(Monitor::NO_SCALE)
}

/// The number at the end of a GDI device name, `2` for `\\.\DISPLAY2`.
fn display_number(device: &str) -> Option<u32> {
    let digits = device.len() - device.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    device[device.len() - digits..].parse().ok()
}

/// Windows' `DMDO_*` orientation as a protocol [`Orientation`].
const fn orientation(dmdo: u32) -> Orientation {
    match dmdo {
        DMDO_90 => Orientation::Portrait,
        DMDO_180 => Orientation::LandscapeFlipped,
        DMDO_270 => Orientation::PortraitFlipped,
        _ => Orientation::Landscape,
    }
}

/// Puts what was found in the display settings' order, by display number, and turns each
/// into a [`Monitor`]. A monitor with no model name is named after its display number, as
/// the display settings number it.
fn monitors_from(mut found: Vec<Found>) -> Monitors {
    found.sort_by_key(|f| {
        (
            display_number(&f.device).unwrap_or(u32::MAX),
            f.device.clone(),
        )
    });
    Monitors(
        found
            .into_iter()
            .map(|f| {
                let (left, top, right, bottom) = f.rect;
                let name = if f.friendly.is_empty() {
                    display_number(&f.device)
                        .map_or_else(|| f.device.clone(), |n| format!("Display {n}"))
                } else {
                    f.friendly
                };
                Monitor {
                    name,
                    origin: Position { x: left, y: top },
                    width: right.saturating_sub(left).max(0).cast_unsigned(),
                    height: bottom.saturating_sub(top).max(0).cast_unsigned(),
                    orientation: orientation(f.orientation),
                    primary: f.primary,
                    scale_percent: scale_percent(f.dpi),
                }
            })
            .collect(),
    )
}

/// A NUL-terminated UTF-16 buffer as a string.
fn wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// The model name of each active display, by its GDI device name. Empty when Windows can't
/// say, in which case monitors are named by number.
fn friendly_names() -> HashMap<String, String> {
    let mut names = HashMap::new();
    let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = Vec::new();
    let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = Vec::new();
    // The configuration can change between asking its size and reading it; try again then.
    for _ in 0..3 {
        let (mut path_count, mut mode_count) = (0_u32, 0_u32);
        // SAFETY: both counts are valid u32s to write into.
        let sized = unsafe {
            GetDisplayConfigBufferSizes(
                QDC_ONLY_ACTIVE_PATHS,
                &raw mut path_count,
                &raw mut mode_count,
            )
        };
        if sized != ERROR_SUCCESS {
            return names;
        }
        paths.resize(path_count as usize, DISPLAYCONFIG_PATH_INFO::default());
        modes.resize(mode_count as usize, DISPLAYCONFIG_MODE_INFO::default());
        // SAFETY: each array holds as many elements as its count says; the topology is not
        // asked for with these flags, so it may be null.
        let read = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &raw mut path_count,
                paths.as_mut_ptr(),
                &raw mut mode_count,
                modes.as_mut_ptr(),
                null_mut(),
            )
        };
        if read == ERROR_SUCCESS {
            paths.truncate(path_count as usize);
            break;
        }
        paths.clear();
    }
    for path in &paths {
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: u32::try_from(size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>()).unwrap_or(0),
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            ..DISPLAYCONFIG_SOURCE_DEVICE_NAME::default()
        };
        let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size: u32::try_from(size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>()).unwrap_or(0),
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            },
            ..DISPLAYCONFIG_TARGET_DEVICE_NAME::default()
        };
        // SAFETY: each request is the full structure its header's type and size name.
        let got = unsafe {
            DisplayConfigGetDeviceInfo(&raw mut source.header) == 0
                && DisplayConfigGetDeviceInfo(&raw mut target.header) == 0
        };
        if got {
            names.insert(
                wide(&source.viewGdiDeviceName),
                wide(&target.monitorFriendlyDeviceName),
            );
        }
    }
    names
}

/// Collects each monitor handle [`EnumDisplayMonitors`] reports into the `Vec` in `data`.
unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _dc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> windows_sys::core::BOOL {
    // SAFETY: `data` is the `&mut Vec<HMONITOR>` that `found_monitors` passed, alive and not
    // otherwise borrowed for the length of the enumeration.
    let list = unsafe { &mut *(data as *mut Vec<HMONITOR>) };
    list.push(monitor);
    1
}

/// Every monitor on the desktop, as Windows reports it, in physical pixels.
fn found_monitors() -> Result<Vec<Found>, PlatformError> {
    let _pixels = PhysicalPixels::new();
    let mut handles: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only pushes onto `handles`, which outlives the call; a null DC
    // and clip rectangle enumerate the whole desktop.
    let listed = unsafe {
        EnumDisplayMonitors(
            null_mut(),
            std::ptr::null(),
            Some(collect_monitor),
            &raw mut handles as LPARAM,
        )
    };
    if listed == 0 {
        return Err(os_error("EnumDisplayMonitors"));
    }
    let names = friendly_names();
    let mut found = Vec::with_capacity(handles.len());
    for monitor in handles {
        let mut info = MONITORINFOEXW {
            monitorInfo: MONITORINFO {
                cbSize: u32::try_from(size_of::<MONITORINFOEXW>()).unwrap_or(0),
                ..MONITORINFO::default()
            },
            ..MONITORINFOEXW::default()
        };
        // SAFETY: `info` is a MONITORINFOEXW whose size field says so, which the call accepts
        // in place of a MONITORINFO.
        if unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) } == 0 {
            // The monitor went away since it was listed; the watch reports the change.
            continue;
        }
        let mut mode = DEVMODEW {
            dmSize: u16::try_from(size_of::<DEVMODEW>()).unwrap_or(0),
            ..DEVMODEW::default()
        };
        // SAFETY: `szDevice` is NUL-terminated by GetMonitorInfoW, and `mode` has its size set.
        let have_mode = unsafe {
            EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &raw mut mode)
        } != 0;
        let orientation = if have_mode {
            // SAFETY: for a display device, this union holds the display fields, which
            // EnumDisplaySettingsW filled in.
            unsafe { mode.Anonymous1.Anonymous2.dmDisplayOrientation }
        } else {
            0
        };
        let device = wide(&info.szDevice);
        let r = info.monitorInfo.rcMonitor;
        found.push(Found {
            friendly: names.get(&device).cloned().unwrap_or_default(),
            device,
            rect: (r.left, r.top, r.right, r.bottom),
            orientation,
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            dpi: effective_dpi(monitor),
        });
    }
    Ok(found)
}

/// The DPI of the monitor at `left`, `top`, `width` by `height` physical pixels on the
/// desktop, as its display scale sets it: 96 at 100%, 144 at 150%. `None` when no monitor
/// is there.
///
/// Monitors can each have their own scale, so a window placed on one in points must use that
/// monitor's factor, not that of the window that places it.
#[must_use]
pub fn monitor_dpi([left, top, width, height]: [i32; 4]) -> Option<u32> {
    let _pixels = PhysicalPixels::new();
    let rect = RECT {
        left,
        top,
        right: left.saturating_add(width),
        bottom: top.saturating_add(height),
    };
    // SAFETY: `rect` is a valid RECT that outlives the call, which only reads it.
    let monitor = unsafe { MonitorFromRect(&raw const rect, MONITOR_DEFAULTTONULL) };
    if monitor.is_null() {
        return None;
    }
    effective_dpi(monitor)
}

/// The DPI of `monitor` as its display scale sets it, or `None` when Windows can't say.
fn effective_dpi(monitor: HMONITOR) -> Option<u32> {
    let (mut x, mut y) = (0u32, 0u32);
    // SAFETY: `monitor` is a monitor handle Windows just gave, which the call only looks
    // up, and both out pointers are live locals.
    let hr = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut x, &raw mut y) };
    (hr >= 0 && x > 0).then_some(x)
}

thread_local! {
    /// Where the watch thread hands changes. Only that thread touches it.
    static CHANGES: RefCell<Option<Sink<DisplaysChanged>>> = const { RefCell::new(None) };
}

/// The watch window's procedure: reports each display change.
unsafe extern "system" fn watch_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_DISPLAYCHANGE {
        let _ = CHANGES.try_with(|cell| {
            if let Ok(sink) = cell.try_borrow()
                && let Some(sink) = sink.as_ref()
            {
                sink.push(DisplaysChanged);
            }
        });
    }
    // SAFETY: the default handling, with this message's own arguments.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// The hidden top-level window that receives `WM_DISPLAYCHANGE`, which Windows sends only to
/// top-level windows. Destroyed on drop, and by Windows when its thread ends.
struct WatchWindow(HWND);

impl WatchWindow {
    fn new(sink: Sink<DisplaysChanged>) -> Result<Self, PlatformError> {
        let class: Vec<u16> = "JControlDisplayWatch\0".encode_utf16().collect();
        // SAFETY: a null name asks for this process's own module.
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        let class_info = WNDCLASSEXW {
            cbSize: u32::try_from(size_of::<WNDCLASSEXW>()).unwrap_or(0),
            lpfnWndProc: Some(watch_proc),
            hInstance: module,
            lpszClassName: class.as_ptr(),
            ..WNDCLASSEXW::default()
        };
        // SAFETY: `class_info` is filled in and `class` outlives the call. When a later watch
        // finds the class registered already, creating the window below still works.
        unsafe { RegisterClassExW(&raw const class_info) };
        // SAFETY: `class` outlives the call; the window is never shown, and has no parent,
        // menu or creation data.
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                module,
                std::ptr::null(),
            )
        };
        if window.is_null() {
            return Err(os_error("CreateWindowExW"));
        }
        CHANGES.with(|cell| *cell.borrow_mut() = Some(sink));
        Ok(Self(window))
    }
}

impl Drop for WatchWindow {
    fn drop(&mut self) {
        let _ = CHANGES.try_with(|cell| cell.try_borrow_mut().map(|mut sink| *sink = None));
        // SAFETY: `self.0` is a window this thread made and nothing else destroys.
        unsafe { DestroyWindow(self.0) };
    }
}

/// [`Displays`] on Windows: the monitors as the display settings arrange them, in physical
/// pixels on the virtual desktop.
///
/// Watching runs a thread with a hidden window that hears about display changes; dropping
/// this stops it.
#[derive(Debug, Default)]
pub struct WindowsDisplays {
    watch: Option<MessageThread>,
}

impl WindowsDisplays {
    /// Displays not watched yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Displays for WindowsDisplays {
    fn monitors(&mut self) -> Result<Monitors, PlatformError> {
        found_monitors().map(monitors_from)
    }

    fn watch(&mut self, sink: Sink<DisplaysChanged>) -> Result<(), PlatformError> {
        if let Some(mut old) = self.watch.take() {
            old.stop();
        }
        self.watch = Some(MessageThread::spawn(
            "jc-displays",
            move || WatchWindow::new(sink),
            |_: &mut WatchWindow| {},
        )?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(device: &str, friendly: &str, rect: (i32, i32, i32, i32), dmdo: u32) -> Found {
        Found {
            device: device.to_owned(),
            friendly: friendly.to_owned(),
            rect,
            orientation: dmdo,
            primary: false,
            dpi: None,
        }
    }

    #[test]
    fn a_monitors_dpi_is_its_display_scale_in_percent() {
        for (dpi, percent) in [(96, 100), (120, 125), (144, 150), (168, 175), (192, 200)] {
            assert_eq!(scale_percent(Some(dpi)), percent);
        }
        assert_eq!(scale_percent(None), Monitor::NO_SCALE);
        assert_eq!(scale_percent(Some(u32::MAX)), Monitor::NO_SCALE);
    }

    #[test]
    fn display_numbers_come_from_the_device_name() {
        assert_eq!(display_number(r"\\.\DISPLAY1"), Some(1));
        assert_eq!(display_number(r"\\.\DISPLAY12"), Some(12));
        assert_eq!(display_number("odd"), None);
    }

    #[test]
    fn orientations_map_from_windows() {
        assert_eq!(orientation(0), Orientation::Landscape);
        assert_eq!(orientation(DMDO_90), Orientation::Portrait);
        assert_eq!(orientation(DMDO_180), Orientation::LandscapeFlipped);
        assert_eq!(orientation(DMDO_270), Orientation::PortraitFlipped);
    }

    #[test]
    fn monitors_are_listed_by_display_number_with_their_names() {
        let mut primary = found(r"\\.\DISPLAY1", "DELL U2720Q", (0, 0, 3840, 2160), 0);
        primary.primary = true;
        primary.dpi = Some(144);
        let monitors = monitors_from(vec![
            found(r"\\.\DISPLAY10", "", (3840, 0, 5760, 1080), 0),
            found(r"\\.\DISPLAY2", "", (-1080, -300, 0, 1620), DMDO_90),
            primary,
        ]);
        assert_eq!(
            monitors,
            Monitors(vec![
                Monitor {
                    name: String::from("DELL U2720Q"),
                    origin: Position { x: 0, y: 0 },
                    width: 3840,
                    height: 2160,
                    orientation: Orientation::Landscape,
                    primary: true,
                    scale_percent: 150,
                },
                Monitor {
                    name: String::from("Display 2"),
                    origin: Position { x: -1080, y: -300 },
                    width: 1080,
                    height: 1920,
                    orientation: Orientation::Portrait,
                    primary: false,
                    scale_percent: 100,
                },
                Monitor {
                    name: String::from("Display 10"),
                    origin: Position { x: 3840, y: 0 },
                    width: 1920,
                    height: 1080,
                    orientation: Orientation::Landscape,
                    primary: false,
                    scale_percent: 100,
                },
            ])
        );
    }

    #[test]
    fn a_degenerate_rectangle_has_no_size() {
        let monitors = monitors_from(vec![found("X", "", (10, 10, 5, 5), 0)]);
        assert_eq!(monitors.0[0].width, 0);
        assert_eq!(monitors.0[0].height, 0);
        assert_eq!(monitors.0[0].name, "X");
    }

    #[test]
    fn wide_strings_stop_at_the_nul() {
        let buffer: Vec<u16> = "DISPLAY1\0junk".encode_utf16().collect();
        assert_eq!(wide(&buffer), "DISPLAY1");
        assert_eq!(wide(&[]), "");
    }
}
