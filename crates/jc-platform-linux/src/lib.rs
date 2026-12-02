//! Input, clipboard and drag on Linux: portals and libei on Wayland, XInput2 and XTest on X11.
//!
//! Docs: CRATE-JC-PLATFORM-LINUX#overview

#![cfg(target_os = "linux")]

/// GNOME on Wayland: the portals and libei.
pub mod wayland {
    pub mod capture;
    pub mod displays;
}
