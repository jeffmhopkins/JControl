//! Input, clipboard and drag on Linux: portals and libei on Wayland, XInput2 and XTest on X11.
//!
//! Docs: CRATE-JC-PLATFORM-LINUX#overview, CRATE-JC-PLATFORM-LINUX#wayland-inject

#![cfg(target_os = "linux")]

/// GNOME Wayland: the portals, with libei for input.
pub mod wayland {
    pub mod inject;
}
