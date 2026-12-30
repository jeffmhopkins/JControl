//! The Win32 calls injection makes, each behind a safe function. This is the only place in
//! the module with `unsafe`.

use std::mem::size_of;

use jc_core::platform::PlatformError;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, GetLastError};
use windows_sys::Win32::UI::Accessibility::MOUSEKEYS;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, MOUSEINPUT, SendInput,
};
use windows_sys::Win32::UI::Input::{
    GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST, RIDI_DEVICENAME,
    RIM_TYPEMOUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSOR_SUPPRESSED, CURSORINFO, GetCursorInfo, GetSystemMetrics,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_MOUSEPRESENT, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SPI_GETMOUSEKEYS, SPI_SETMOUSEKEYS, SPIF_SENDCHANGE, SystemParametersInfoW,
};

use super::desktop::VirtualDesktop;
use super::pointer::{MouseKeys, PointerState, PointerSystem};
use super::record;
use super::translate::Injection;
use crate::devices;

/// The calling thread's last Win32 error as a [`PlatformError`]: `Denied` for access denied,
/// which is how `SendInput` reports the secure desktop (the sign-in screen, an elevation
/// prompt).
fn last_error(op: &'static str) -> PlatformError {
    // SAFETY: `GetLastError` takes nothing and only reads this thread's error slot.
    let code = unsafe { GetLastError() };
    if code == ERROR_ACCESS_DENIED {
        PlatformError::Denied("Windows refused injected input (secure desktop)")
    } else {
        PlatformError::Os {
            op,
            message: std::io::Error::from_raw_os_error(code.cast_signed()).to_string(),
        }
    }
}

/// Hands `injections` to Windows as one `SendInput` call, so no other input lands between
/// them.
pub(crate) fn send(injections: &[Injection]) -> Result<(), PlatformError> {
    let inputs: Vec<INPUT> = injections.iter().map(|i| to_input(*i)).collect();
    if inputs.is_empty() {
        return Ok(());
    }
    let count = u32::try_from(inputs.len()).map_err(|_| PlatformError::Os {
        op: "SendInput",
        message: "too many events in one call".into(),
    })?;
    // `INPUT` is a few dozen bytes; the cast can't truncate.
    let size = size_of::<INPUT>().cast_signed() as i32;
    // SAFETY: `inputs` holds `count` initialised `INPUT`s and outlives the call, which only
    // reads them, and `size` is the size of one, as `SendInput` requires.
    let sent = unsafe { SendInput(count, inputs.as_ptr(), size) };
    if sent == count {
        Ok(())
    } else {
        Err(last_error("SendInput"))
    }
}

fn to_input(injection: Injection) -> INPUT {
    match injection {
        Injection::Mouse {
            dx,
            dy,
            data,
            flags,
        } => INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: data,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
        Injection::Key { vk, scan, flags } => INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
    }
}

/// The virtual desktop's rectangle now, so a monitor added or moved since the last move is
/// counted.
pub(crate) fn virtual_desktop() -> VirtualDesktop {
    // SAFETY: `GetSystemMetrics` takes an index and returns a number; it touches no memory
    // of ours.
    let metric = |index| unsafe { GetSystemMetrics(index) };
    VirtualDesktop {
        left: metric(SM_XVIRTUALSCREEN),
        top: metric(SM_YVIRTUALSCREEN),
        width: metric(SM_CXVIRTUALSCREEN),
        height: metric(SM_CYVIRTUALSCREEN),
    }
}

/// The real [`PointerSystem`]: the cursor's state and the Mouse Keys settings.
#[derive(Debug, Default)]
pub(crate) struct Win32Pointer {
    /// The last count of real mice, and the device change it was read after.
    mice: Option<(u64, Option<usize>)>,
}

impl Win32Pointer {
    /// How many real mice are attached, listed again only when a device came or went:
    /// this is asked at every injected move.
    fn real_mice(&mut self) -> Option<usize> {
        // Read before listing, so a change during it makes this count out of date.
        let settled = devices::settled();
        if let (Some(now), Some((then, mice))) = (settled, self.mice)
            && now == then
        {
            return mice;
        }
        let mice = real_mice();
        self.mice = settled.map(|settled| (settled, mice));
        mice
    }
}

const MOUSE_KEYS_SIZE: u32 = size_of::<MOUSEKEYS>() as u32;

impl PointerSystem for Win32Pointer {
    fn pointer_state(&mut self) -> Result<PointerState, PlatformError> {
        // SAFETY: as in `virtual_desktop`.
        let mouse_reported = unsafe { GetSystemMetrics(SM_MOUSEPRESENT) } != 0;
        let mut info = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..CURSORINFO::default()
        };
        // SAFETY: `info` is a live, writable `CURSORINFO` whose `cbSize` is set, as
        // `GetCursorInfo` requires.
        if unsafe { GetCursorInfo(&raw mut info) } == 0 {
            return Err(last_error("GetCursorInfo"));
        }
        Ok(PointerState {
            showing: info.flags & CURSOR_SHOWING != 0,
            suppressed: info.flags & CURSOR_SUPPRESSED != 0,
            mouse_reported,
            real_mice: self.real_mice(),
        })
    }

    fn mouse_keys(&mut self) -> Result<MouseKeys, PlatformError> {
        let mut keys = MOUSEKEYS {
            cbSize: MOUSE_KEYS_SIZE,
            ..MOUSEKEYS::default()
        };
        // SAFETY: `keys` is a live, writable `MOUSEKEYS` and `uiParam` is its size, as
        // `SPI_GETMOUSEKEYS` requires; the call writes only into it.
        let ok = unsafe {
            SystemParametersInfoW(SPI_GETMOUSEKEYS, MOUSE_KEYS_SIZE, (&raw mut keys).cast(), 0)
        };
        if ok == 0 {
            return Err(last_error("SystemParametersInfoW(SPI_GETMOUSEKEYS)"));
        }
        Ok(MouseKeys {
            flags: keys.dwFlags,
            max_speed: keys.iMaxSpeed,
            time_to_max_speed: keys.iTimeToMaxSpeed,
            ctrl_speed: keys.iCtrlSpeed,
        })
    }

    fn set_mouse_keys(&mut self, keys: MouseKeys) -> Result<(), PlatformError> {
        let mut raw = MOUSEKEYS {
            cbSize: MOUSE_KEYS_SIZE,
            dwFlags: keys.flags,
            iMaxSpeed: keys.max_speed,
            iTimeToMaxSpeed: keys.time_to_max_speed,
            iCtrlSpeed: keys.ctrl_speed,
            dwReserved1: 0,
            dwReserved2: 0,
        };
        // SAFETY: `raw` is a live `MOUSEKEYS` with `cbSize` set and `uiParam` is its size, as
        // `SPI_SETMOUSEKEYS` requires; the call only reads it. `SPIF_SENDCHANGE` without
        // `SPIF_UPDATEINIFILE` keeps the change to this sign-in.
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_SETMOUSEKEYS,
                MOUSE_KEYS_SIZE,
                (&raw mut raw).cast(),
                SPIF_SENDCHANGE,
            )
        };
        if ok == 0 {
            return Err(last_error("SystemParametersInfoW(SPI_SETMOUSEKEYS)"));
        }
        Ok(())
    }

    fn recorded(&mut self) -> Option<MouseKeys> {
        record::read()
    }

    fn record(&mut self, saved: Option<MouseKeys>) -> Result<(), PlatformError> {
        record::write(saved)
    }
}

const DEVICE_LIST_SIZE: u32 = size_of::<RAWINPUTDEVICELIST>() as u32;

/// How many mice Raw Input lists, not counting the Remote Desktop virtual mouse
/// (`RDP_MOU` in its device name), which every PC has whether or not a mouse is attached.
/// `None` when they can't be listed.
fn real_mice() -> Option<usize> {
    let mut count = 0_u32;
    // SAFETY: a null list asks only for the count, written into `count`.
    if unsafe { GetRawInputDeviceList(std::ptr::null_mut(), &raw mut count, DEVICE_LIST_SIZE) }
        == u32::MAX
    {
        return None;
    }
    // Room for a device or two plugged in between the calls.
    let mut devices = vec![RAWINPUTDEVICELIST::default(); count as usize + 2];
    let mut room = u32::try_from(devices.len()).ok()?;
    // SAFETY: `devices` holds `room` writable entries of the size given, and outlives the
    // call, which writes at most that many.
    let listed =
        unsafe { GetRawInputDeviceList(devices.as_mut_ptr(), &raw mut room, DEVICE_LIST_SIZE) };
    if listed == u32::MAX {
        return None;
    }
    devices.truncate(listed as usize);
    Some(
        devices
            .iter()
            .filter(|device| device.dwType == RIM_TYPEMOUSE)
            .filter(|device| {
                !device_name(device)
                    .is_some_and(|name| name.to_ascii_uppercase().contains("RDP_MOU"))
            })
            .count(),
    )
}

/// A Raw Input device's name, such as `\\?\HID#VID_046D&PID_C52B...`.
fn device_name(device: &RAWINPUTDEVICELIST) -> Option<String> {
    let mut name = [0_u16; 512];
    let mut length = name.len() as u32;
    // SAFETY: `name` has room for `length` UTF-16 units, which is what `RIDI_DEVICENAME`
    // counts in, and outlives the call; the handle came from `GetRawInputDeviceList`, and a
    // device unplugged since only makes the call fail.
    let written = unsafe {
        GetRawInputDeviceInfoW(
            device.hDevice,
            RIDI_DEVICENAME,
            name.as_mut_ptr().cast(),
            &raw mut length,
        )
    };
    if written == u32::MAX || written == 0 {
        return None;
    }
    let units = name.get(..written as usize)?;
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    Some(String::from_utf16_lossy(units.get(..end)?))
}
