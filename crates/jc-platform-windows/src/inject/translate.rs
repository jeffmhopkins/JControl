//! Turning `jc-proto`'s input events into the records `SendInput` takes, as plain data so
//! the mapping is tested without calling the OS.

use jc_proto::msg::{Button, ButtonEvent, KeyEvent, PointerMotion, Press, ScanCode, Wheel};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE,
    MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
    MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, VIRTUAL_KEY, VK_NUMLOCK, VK_PAUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{XBUTTON1, XBUTTON2};

/// One record for `SendInput`: a `MOUSEINPUT` or a `KEYBDINPUT`, without the time and extra
/// info, which are always zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Injection {
    /// A `MOUSEINPUT`.
    Mouse {
        dx: i32,
        dy: i32,
        data: u32,
        flags: MOUSE_EVENT_FLAGS,
    },
    /// A `KEYBDINPUT`.
    Key {
        vk: VIRTUAL_KEY,
        scan: u16,
        flags: KEYBD_EVENT_FLAGS,
    },
}

/// An absolute move to `(x, y)`, already normalized across the virtual desktop.
pub(crate) const fn move_to(x: i32, y: i32) -> Injection {
    Injection::Mouse {
        dx: x,
        dy: y,
        data: 0,
        flags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
    }
}

/// A relative move. Windows applies the user's pointer speed and acceleration to it, as it
/// does to a real mouse's.
pub(crate) const fn motion(by: PointerMotion) -> Injection {
    Injection::Mouse {
        dx: by.dx,
        dy: by.dy,
        data: 0,
        flags: MOUSEEVENTF_MOVE,
    }
}

/// A button going down or up.
pub(crate) const fn button(event: ButtonEvent) -> Injection {
    let down = matches!(event.press, Press::Down);
    let (flags, data) = match (event.button, down) {
        (Button::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (Button::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
        (Button::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (Button::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (Button::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (Button::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (Button::Back, true) => (MOUSEEVENTF_XDOWN, XBUTTON1 as u32),
        (Button::Back, false) => (MOUSEEVENTF_XUP, XBUTTON1 as u32),
        (Button::Forward, true) => (MOUSEEVENTF_XDOWN, XBUTTON2 as u32),
        (Button::Forward, false) => (MOUSEEVENTF_XUP, XBUTTON2 as u32),
    };
    Injection::Mouse {
        dx: 0,
        dy: 0,
        data,
        flags,
    }
}

/// A scroll: up to two records, vertical first, leaving out an axis that didn't move.
/// `jc-proto`'s directions and units are Windows' own: positive `dy` scrolls up, positive
/// `dx` right, 120 to a notch.
pub(crate) fn wheel(wheel: Wheel) -> impl Iterator<Item = Injection> {
    let axis = |delta: i32, flags| {
        (delta != 0).then_some(Injection::Mouse {
            dx: 0,
            dy: 0,
            // `mouseData` is a DWORD that Windows reads as signed: the bits pass through.
            data: delta.cast_unsigned(),
            flags,
        })
    };
    axis(wheel.dy, MOUSEEVENTF_WHEEL)
        .into_iter()
        .chain(axis(wheel.dx, MOUSEEVENTF_HWHEEL))
}

/// NumLock's scan code, `45`. Windows reports it with the extended flag.
const NUM_LOCK: ScanCode = ScanCode(0x0045);
/// Pause's, `E1 1D 45`, which `jc-proto` writes as `E11D`.
const PAUSE: ScanCode = ScanCode(0xE11D);

/// A key going down or up, by scan code, so the receiving PC's keyboard layout decides
/// what it types.
///
/// NumLock and Pause share the scan code `45` inside Windows, told apart by the extended
/// flag the other way round from every other key, and Pause has no `E0` form at all. Those
/// two go by virtual key instead, which no layout changes.
pub(crate) const fn key(event: KeyEvent) -> Injection {
    let up = if matches!(event.press, Press::Up) {
        KEYEVENTF_KEYUP
    } else {
        0
    };
    match event.key {
        NUM_LOCK => Injection::Key {
            vk: VK_NUMLOCK,
            scan: 0x45,
            flags: KEYEVENTF_EXTENDEDKEY | up,
        },
        PAUSE => Injection::Key {
            vk: VK_PAUSE,
            scan: 0x45,
            flags: up,
        },
        code => {
            let extended = if code.is_extended() {
                KEYEVENTF_EXTENDEDKEY
            } else {
                0
            };
            Injection::Key {
                vk: 0,
                scan: code.0 & 0x00FF,
                flags: KEYEVENTF_SCANCODE | extended | up,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mouse_flags(injection: Injection) -> (MOUSE_EVENT_FLAGS, u32) {
        match injection {
            Injection::Mouse { flags, data, .. } => (flags, data),
            Injection::Key { .. } => panic!("a key, not the mouse"),
        }
    }

    #[test]
    fn an_absolute_move_spans_the_whole_virtual_desktop() {
        assert_eq!(
            move_to(100, 65_535),
            Injection::Mouse {
                dx: 100,
                dy: 65_535,
                data: 0,
                flags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            }
        );
        assert_eq!(
            motion(PointerMotion { dx: -3, dy: 4 }),
            Injection::Mouse {
                dx: -3,
                dy: 4,
                data: 0,
                flags: MOUSEEVENTF_MOVE,
            }
        );
    }

    #[test]
    fn each_button_has_its_own_down_and_up() {
        let cases = [
            (Button::Left, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
            (Button::Right, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
            (
                Button::Middle,
                MOUSEEVENTF_MIDDLEDOWN,
                MOUSEEVENTF_MIDDLEUP,
                0,
            ),
            (
                Button::Back,
                MOUSEEVENTF_XDOWN,
                MOUSEEVENTF_XUP,
                u32::from(XBUTTON1),
            ),
            (
                Button::Forward,
                MOUSEEVENTF_XDOWN,
                MOUSEEVENTF_XUP,
                u32::from(XBUTTON2),
            ),
        ];
        for (which, down, up, data) in cases {
            let press = |press| {
                mouse_flags(button(ButtonEvent {
                    button: which,
                    press,
                }))
            };
            assert_eq!(press(Press::Down), (down, data), "{which:?} down");
            assert_eq!(press(Press::Up), (up, data), "{which:?} up");
        }
    }

    #[test]
    fn a_scroll_sends_only_the_axes_that_moved_vertical_first() {
        let sent = |dx, dy| wheel(Wheel { dx, dy }).map(mouse_flags).collect::<Vec<_>>();
        assert_eq!(sent(0, 0), []);
        assert_eq!(sent(0, 120), [(MOUSEEVENTF_WHEEL, 120)]);
        assert_eq!(
            sent(0, -30),
            [(MOUSEEVENTF_WHEEL, (-30_i32).cast_unsigned())]
        );
        assert_eq!(
            sent(-240, 60),
            [
                (MOUSEEVENTF_WHEEL, 60),
                (MOUSEEVENTF_HWHEEL, (-240_i32).cast_unsigned())
            ]
        );
    }

    #[test]
    fn keys_go_by_scan_code_with_the_extended_flag_from_the_e0_prefix() {
        let a = KeyEvent {
            key: ScanCode(0x001E),
            press: Press::Down,
        };
        assert_eq!(
            key(a),
            Injection::Key {
                vk: 0,
                scan: 0x1E,
                flags: KEYEVENTF_SCANCODE,
            }
        );
        let right_ctrl_up = KeyEvent {
            key: ScanCode(0xE01D),
            press: Press::Up,
        };
        assert_eq!(
            key(right_ctrl_up),
            Injection::Key {
                vk: 0,
                scan: 0x1D,
                flags: KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP,
            }
        );
    }

    #[test]
    fn num_lock_and_pause_go_by_virtual_key() {
        let press = |code, press| {
            key(KeyEvent {
                key: ScanCode(code),
                press,
            })
        };
        assert_eq!(
            press(0x0045, Press::Down),
            Injection::Key {
                vk: VK_NUMLOCK,
                scan: 0x45,
                flags: KEYEVENTF_EXTENDEDKEY,
            }
        );
        assert_eq!(
            press(0xE11D, Press::Up),
            Injection::Key {
                vk: VK_PAUSE,
                scan: 0x45,
                flags: KEYEVENTF_KEYUP,
            }
        );
    }
}
