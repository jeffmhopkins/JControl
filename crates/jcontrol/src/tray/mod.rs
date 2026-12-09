//! The tray icon: a left click opens the settings window, a right click shows the menu
//! (docs/design/gui-decisions.md, decision 6).
//!
//! The menu is built from a [`menu::TrayMenu`] so it reads the same on every OS. Windows
//! and macOS use `tray-icon` (ADR-0014), an `NSStatusItem` in the menu bar on a Mac; Linux
//! serves a StatusNotifierItem itself
//! ([`crate::linux::tray`]). Where there is no tray area, [`start`] returns `None` and
//! closing the window quits.

pub(crate) mod agent;
pub(crate) mod icon;
pub(crate) mod menu;
pub(crate) mod progress;
#[cfg(any(windows, target_os = "macos"))]
mod windows;

use std::sync::mpsc::Sender;

use eframe::egui::Context;

use menu::{TrayAction, TrayMenu};

/// A running tray icon.
pub(crate) trait Tray {
    /// Shows `menu`, rebuilding the native menu only when it changed.
    fn show(&mut self, menu: &TrayMenu);
    /// Redraws the icon for a dark or light taskbar.
    fn set_dark(&mut self, dark: bool);
}

/// Starts the tray icon, if this OS has one yet. Its clicks arrive on `actions`, and each one
/// wakes `ctx` so the window acts on it even while hidden.
pub(crate) fn start(
    ctx: &Context,
    actions: Sender<TrayAction>,
    menu: &TrayMenu,
    dark: bool,
) -> Option<Box<dyn Tray>> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        match windows::WindowsTray::start(ctx, actions, menu, dark) {
            Ok(tray) => Some(Box::new(tray)),
            Err(e) => {
                eprintln!("jcontrol: no tray icon: {e}");
                None
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        let _ = dark;
        match crate::linux::tray::LinuxTray::start(ctx, actions, menu) {
            Ok(tray) => Some(Box::new(tray)),
            Err(e) => {
                eprintln!("jcontrol: no tray icon: {e}");
                None
            }
        }
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = (ctx, actions, menu, dark);
        None
    }
}

/// The ink of the tray mark for a dark or light taskbar.
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn mark_ink(dark: bool) -> [u8; 3] {
    if dark {
        [0xff, 0xff, 0xff]
    } else {
        [0x0e, 0x11, 0x16]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_contrasts_with_the_taskbar() {
        assert_eq!(mark_ink(true), [0xff, 0xff, 0xff]);
        assert_eq!(mark_ink(false), [0x0e, 0x11, 0x16]);
    }

    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    #[test]
    fn no_tray_on_other_oses() {
        let (tx, _rx) = std::sync::mpsc::channel();
        assert!(start(&Context::default(), tx, &TrayMenu::default(), false).is_none());
    }
}
