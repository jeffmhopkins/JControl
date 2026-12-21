//! Input, displays, clipboard, drag and screenshots on Linux: portals and libei on Wayland,
//! XInput2 and XTest on X11.
//!
//! Docs: CRATE-JC-PLATFORM-LINUX#overview, CRATE-JC-PLATFORM-LINUX#wayland-inject, CRATE-JC-PLATFORM-LINUX#wayland-clipboard, CRATE-JC-PLATFORM-LINUX#x11-clipboard, CRATE-JC-PLATFORM-LINUX#x11-drag

#![cfg(target_os = "linux")]

/// GNOME on Wayland: the portals and libei.
pub mod wayland {
    pub mod capture;
    pub mod clipboard;
    pub mod displays;
    pub mod drag;
    pub mod idle;
    pub mod inject;
    pub mod kde;
    pub mod screen;
}

/// X11: XInput2 capture, XTest injection, RandR monitors, `GetImage` screenshots, the
/// `CLIPBOARD` selection and XDND drags, through `x11rb`.
pub mod x11 {
    pub mod clipboard;
    pub mod displays;
    pub mod drag;
    pub mod input;
    pub mod screen;
}
