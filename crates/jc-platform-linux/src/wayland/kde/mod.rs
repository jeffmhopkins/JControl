//! KDE Plasma on Wayland: what KWin needs beyond GNOME's backends.
//!
//! Injection, the clipboard and capture use the same portals and libei as on GNOME
//! ([`crate::wayland`]); KWin implements them in `xdg-desktop-portal-kde` from Plasma 6.1.
//! Two things differ, and this module covers them:
//!
//! - **Barriers** ([`barriers`]): KWin's InputCapture portal takes a barrier only along a
//!   whole screen edge that no other screen touches, where GNOME takes any stretch of an
//!   outside edge.
//! - **Monitors** ([`displays`]): KWin has no `org.gnome.Mutter.DisplayConfig`, so the
//!   monitor list and the stage factor come from the compositor's Wayland outputs.
//! - **Agents** (M9-8): screenshots go through the same Screenshot portal, cut by KWin's
//!   monitor list ([`screen`]), and the user's own input is seen through KWin's
//!   `ext_idle_notify_v1` ([`idle`]), since there is no Mutter idle monitor.
//!
//! The rest needs nothing new, and is checked on hardware: KWin hides the pointer while a
//! capture runs and shows it again when the capture ends or the session closes, as GNOME
//! does; the RemoteDesktop portal keeps a restore token; and the Clipboard portal works on
//! a RemoteDesktop session from `xdg-desktop-portal-kde` 6.5.3 (earlier releases started the
//! session with the clipboard off, which `RemoteDesktopPortal` already treats as a session
//! without one).

pub mod barriers;
pub mod displays;
pub mod idle;
pub mod screen;

/// Whether `XDG_CURRENT_DESKTOP`, a colon-separated list, names KDE.
#[must_use]
pub fn is_plasma(current_desktop: Option<&str>) -> bool {
    current_desktop.is_some_and(|desktops| {
        desktops
            .split(':')
            .any(|desktop| desktop.trim().eq_ignore_ascii_case("KDE"))
    })
}

/// Whether this process runs on KDE Plasma, from `XDG_CURRENT_DESKTOP`.
#[must_use]
pub fn running_plasma() -> bool {
    is_plasma(std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kde_is_found_in_the_desktop_list() {
        assert!(is_plasma(Some("KDE")));
        assert!(is_plasma(Some("kde")));
        assert!(is_plasma(Some("ubuntu:KDE")));
        assert!(!is_plasma(Some("ubuntu:GNOME")));
        assert!(!is_plasma(Some("")));
        assert!(!is_plasma(Some("KDEish")));
        assert!(!is_plasma(None));
    }
}
