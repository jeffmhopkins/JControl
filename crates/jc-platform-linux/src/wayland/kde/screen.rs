//! Screenshots on KDE Plasma: the same Screenshot portal as GNOME
//! ([`PortalScreen`](crate::wayland::screen::PortalScreen)), which `xdg-desktop-portal-kde`
//! answers with KWin's image of the whole workspace, cut down by KWin's own monitor list
//! ([`PlasmaDisplays`]), since KWin has no Mutter display settings to read.

use super::displays::PlasmaDisplays;
use crate::wayland::screen::PortalScreen;

/// [`ScreenCapture`](jc_core::platform::ScreenCapture) on KDE Plasma.
pub type PlasmaScreen = PortalScreen<PlasmaDisplays>;
