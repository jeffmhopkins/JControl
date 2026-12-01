//! Input, clipboard and drag on Linux: portals and libei on Wayland, XInput2 and XTest on X11.
//!
//! Docs: CRATE-JC-PLATFORM-LINUX#overview

#![cfg(target_os = "linux")]

pub mod x11 {
    //! X11: XInput2 capture, XTest injection and RandR monitors, through `x11rb`.

    pub mod displays;
    pub mod input;
}
