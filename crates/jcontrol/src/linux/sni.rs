//! The tray icon as an `org.kde.StatusNotifierItem`: what GNOME's AppIndicator extension
//! (on by default on Ubuntu) and KDE's panel show. A left click calls `Activate`, which
//! opens the settings window; a right click opens the [dbusmenu](super::dbusmenu) menu
//! (docs/design/gui-decisions.md, decision 6).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use zbus::{OwnedObjectPath, interface};

use super::dbusmenu;
use crate::tray::icon::mark;
use crate::tray::menu::{TITLE, TrayAction, TrayMenu};
use crate::tray::{agent, progress};

/// The object path the item is served at.
pub(crate) const PATH: &str = "/StatusNotifierItem";
/// The item's interface name.
pub(crate) const INTERFACE: &str = "org.kde.StatusNotifierItem";

/// The pixel sizes of the icon the item offers; the host picks the closest.
const ICON_SIZES: [u32; 4] = [16, 22, 32, 48];
/// The ink of the mark. GNOME's top bar is dark in both the light and dark styles, so the
/// mark is white whatever the window's theme.
const INK: [u8; 3] = [0xff, 0xff, 0xff];

/// An icon as StatusNotifierItem sends it: width, height and ARGB32 pixels in network byte
/// order.
pub(crate) type Pixmap = (i32, i32, Vec<u8>);

/// What the item and its menu share with the window.
pub(crate) struct Shared {
    /// The menu being shown, and its revision.
    pub state: Mutex<MenuState>,
    /// Called with each click's action.
    pub on_action: Box<dyn Fn(TrayAction) + Send + Sync>,
    /// The transfer ring's step on the icon, or [`NO_RING`].
    ring: AtomicU32,
    /// Whether the agent dot is on the icon.
    dot: AtomicBool,
}

/// No transfer ring on the icon.
const NO_RING: u32 = u32::MAX;

/// The menu being shown, and how many times it has changed.
#[derive(Debug, Default)]
pub(crate) struct MenuState {
    /// The menu.
    pub menu: TrayMenu,
    /// dbusmenu's layout revision, raised at each change.
    pub revision: u32,
}

impl Shared {
    /// Shares `menu`, calling `on_action` for each click.
    pub(crate) fn new(
        menu: &TrayMenu,
        on_action: impl Fn(TrayAction) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Shared {
            state: Mutex::new(MenuState {
                menu: menu.clone(),
                revision: 1,
            }),
            on_action: Box::new(on_action),
            ring: AtomicU32::new(NO_RING),
            dot: AtomicBool::new(false),
        })
    }

    /// Replaces the menu. Returns the new revision, or `None` when nothing changed.
    pub(crate) fn replace(&self, menu: &TrayMenu) -> Option<u32> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.menu == *menu {
            return None;
        }
        state.menu = menu.clone();
        state.revision = state.revision.wrapping_add(1);
        Some(state.revision)
    }

    /// Puts the transfer ring's `step` on the icon, or takes it off. Returns whether the
    /// icon changed, so the host is told only then.
    pub(crate) fn set_ring(&self, step: Option<u16>) -> bool {
        let next = step.map_or(NO_RING, u32::from);
        self.ring.swap(next, Ordering::Relaxed) != next
    }

    /// Puts the agent dot on the icon, or takes it off. Returns whether the icon changed.
    pub(crate) fn set_dot(&self, dot: bool) -> bool {
        self.dot.swap(dot, Ordering::Relaxed) != dot
    }

    fn ring(&self) -> Option<u16> {
        u16::try_from(self.ring.load(Ordering::Relaxed)).ok()
    }

    fn tooltip(&self) -> String {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.menu.tooltip()
    }
}

/// The mark at `size` pixels, as ARGB32 in network byte order.
pub(crate) fn pixmap(size: u32) -> Pixmap {
    argb(&mark(size, INK))
}

/// The mark inside the transfer ring at `step`, at `size` pixels. The top bar is dark, so
/// the arc takes the dark theme's accent.
fn ring_pixmap(size: u32, step: u16) -> Pixmap {
    argb(&progress::icon(
        size,
        INK,
        progress::accent(true),
        Some(step),
    ))
}

/// The icon in every size, with the transfer ring at `ring` and the agent dot if `dot`.
fn icon_pixmaps(ring: Option<u16>, dot: bool) -> Vec<Pixmap> {
    if !dot {
        return match ring {
            Some(step) => ICON_SIZES
                .into_iter()
                .map(|size| ring_pixmap(size, step))
                .collect(),
            None => pixmaps().to_vec(),
        };
    }
    ICON_SIZES
        .into_iter()
        .map(|size| {
            let icon = match ring {
                Some(step) => progress::icon(size, INK, progress::accent(true), Some(step)),
                None => mark(size, INK),
            };
            argb(&agent::with_dot(icon, progress::accent(true)))
        })
        .collect()
}

/// An image as ARGB32 in network byte order.
fn argb(img: &crate::tray::icon::Rgba) -> Pixmap {
    let size = img.size;
    let argb = img
        .pixels
        .chunks_exact(4)
        .flat_map(|p| [p[3], p[0], p[1], p[2]])
        .collect();
    let side = i32::try_from(size).unwrap_or(i32::MAX);
    (side, side, argb)
}

/// The icon in every size, drawn once.
fn pixmaps() -> &'static [Pixmap] {
    static PIXMAPS: OnceLock<Vec<Pixmap>> = OnceLock::new();
    PIXMAPS.get_or_init(|| ICON_SIZES.into_iter().map(pixmap).collect())
}

/// The item as served on D-Bus.
pub(crate) struct StatusNotifierItem {
    pub(crate) shared: Arc<Shared>,
}

#[interface(name = "org.kde.StatusNotifierItem")]
impl StatusNotifierItem {
    /// A left click: open the settings window.
    fn activate(&self, _x: i32, _y: i32) {
        (self.shared.on_action)(TrayAction::OpenSettings);
    }

    /// A middle click: nothing.
    fn secondary_activate(&self, _x: i32, _y: i32) {}

    /// The host shows the menu itself, from [`Self::menu`].
    fn context_menu(&self, _x: i32, _y: i32) {}

    /// Scrolling over the icon: nothing.
    fn scroll(&self, _delta: i32, _orientation: String) {}

    /// What kind of item this is.
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    /// A stable id for the item.
    #[zbus(property)]
    fn id(&self) -> &str {
        "jcontrol"
    }

    /// The item's name.
    #[zbus(property)]
    fn title(&self) -> &str {
        TITLE
    }

    /// Always shown.
    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    /// No X11 window to point at.
    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    /// No themed icon: the mark is sent as pixels.
    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }

    /// The mark in each size, inside the transfer ring while a transfer runs, with the dot
    /// while an agent is in control.
    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        icon_pixmaps(self.shared.ring(), self.shared.dot.load(Ordering::Relaxed))
    }

    /// No overlay.
    #[zbus(property)]
    fn overlay_icon_name(&self) -> &str {
        ""
    }

    /// No overlay.
    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    /// No attention state.
    #[zbus(property)]
    fn attention_icon_name(&self) -> &str {
        ""
    }

    /// No attention state.
    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    /// No attention state.
    #[zbus(property)]
    fn attention_movie_name(&self) -> &str {
        ""
    }

    /// The tooltip: icon name, icon, title, text.
    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<Pixmap>, String, String) {
        (
            String::new(),
            Vec::new(),
            self.shared.tooltip(),
            String::new(),
        )
    }

    /// A left click activates rather than opening the menu.
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    /// Where the menu is served.
    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from(dbusmenu::PATH).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixmaps_are_argb_in_network_order() {
        let (w, h, px) = pixmap(22);
        assert_eq!((w, h), (22, 22));
        assert_eq!(px.len(), 22 * 22 * 4);
        let rgba = mark(22, INK);
        // Alpha moves first; the colour follows.
        for (argb, rgba) in px.chunks(4).zip(rgba.pixels.chunks(4)) {
            assert_eq!(argb, [rgba[3], rgba[0], rgba[1], rgba[2]]);
        }
        assert!(px.chunks(4).any(|p| p[0] == 255));
    }

    #[test]
    fn every_size_is_offered() {
        let sizes: Vec<_> = pixmaps().iter().map(|p| p.0).collect();
        assert_eq!(sizes, [16, 22, 32, 48]);
    }

    #[test]
    fn the_ring_is_set_once_per_step() {
        let shared = Shared::new(&TrayMenu::default(), |_| {});
        assert_eq!(shared.ring(), None);
        assert!(shared.set_ring(Some(40)));
        assert!(!shared.set_ring(Some(40)));
        assert_eq!(shared.ring(), Some(40));
        assert!(shared.set_ring(None));
        assert_eq!(shared.ring(), None);
        let (w, _, px) = ring_pixmap(22, 40);
        assert_eq!((w, px.len()), (22, 22 * 22 * 4));
        assert_ne!(ring_pixmap(22, 40), pixmap(22));
    }

    #[test]
    fn the_agent_dot_is_set_once_and_drawn_on_every_size() {
        let shared = Shared::new(&TrayMenu::default(), |_| {});
        assert!(shared.set_dot(true));
        assert!(!shared.set_dot(true));
        let dotted = icon_pixmaps(None, true);
        assert_eq!(
            dotted.iter().map(|p| p.0).collect::<Vec<_>>(),
            [16, 22, 32, 48]
        );
        assert_ne!(dotted, pixmaps().to_vec());
        assert_ne!(icon_pixmaps(Some(40), true), icon_pixmaps(Some(40), false));
        assert_eq!(icon_pixmaps(None, false), pixmaps().to_vec());
        assert!(shared.set_dot(false));
    }

    #[test]
    fn replacing_the_menu_raises_the_revision_only_on_change() {
        let shared = Shared::new(&TrayMenu::default(), |_| {});
        assert_eq!(shared.replace(&TrayMenu::default()), None);
        let paused = TrayMenu {
            paused: true,
            ..TrayMenu::default()
        };
        assert_eq!(shared.replace(&paused), Some(2));
        assert_eq!(shared.tooltip(), "JControl: Sharing paused");
    }
}
