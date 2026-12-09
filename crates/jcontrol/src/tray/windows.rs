//! The tray icon on Windows, and the menu bar icon on macOS, with `tray-icon`.

use std::sync::mpsc::Sender;

use eframe::egui::Context;
use tray_icon::menu::{
    CheckMenuItem, Icon as MenuIcon, IconMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem,
};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::icon::square;
use super::menu::{
    ID_DISCOVERABLE, ID_PAUSE, ID_PC_PREFIX, ID_QUIT, ID_SETTINGS, ID_UPDATE, TITLE, TrayAction,
    TrayMenu, action_for,
};
use super::{Tray, agent, mark_ink, progress};

/// The tray icon's size in pixels; Windows scales it to the taskbar, macOS to the menu bar.
const ICON_PX: u32 = 32;
/// A PC's colour square in the menu.
const SQUARE_PX: u32 = 16;

pub(super) struct WindowsTray {
    icon: TrayIcon,
    shown: TrayMenu,
    dark: bool,
    /// The transfer ring's step on the icon, if one runs.
    ring: Option<u16>,
    /// Whether the agent dot is on the icon (M9-6).
    dot: bool,
}

/// Why the tray couldn't start.
#[derive(Debug)]
pub(super) enum StartError {
    Icon(tray_icon::BadIcon),
    Menu(tray_icon::menu::Error),
    Tray(tray_icon::Error),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartError::Icon(e) => write!(f, "icon: {e}"),
            StartError::Menu(e) => write!(f, "menu: {e}"),
            StartError::Tray(e) => write!(f, "tray: {e}"),
        }
    }
}

impl WindowsTray {
    pub(super) fn start(
        ctx: &Context,
        actions: Sender<TrayAction>,
        menu: &TrayMenu,
        dark: bool,
    ) -> Result<Self, StartError> {
        let clicks = actions.clone();
        let wake = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = clicks.send(TrayAction::OpenSettings);
                wake.request_repaint();
            }
        }));
        let wake = ctx.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            if let Some(action) = action_for(event.id().0.as_str()) {
                let _ = actions.send(action);
                wake.request_repaint();
            }
        })));
        let icon = TrayIconBuilder::new()
            .with_icon(tray_mark(dark, None, false)?)
            .with_tooltip(menu.tooltip())
            .with_menu(Box::new(native_menu(menu)?))
            .with_menu_on_left_click(false)
            .build()
            .map_err(StartError::Tray)?;
        Ok(WindowsTray {
            icon,
            shown: menu.clone(),
            dark,
            ring: None,
            dot: false,
        })
    }
}

impl Tray for WindowsTray {
    fn show(&mut self, menu: &TrayMenu) {
        let ring = progress::current();
        let dot = agent::current();
        if ring != self.ring || dot != self.dot {
            self.ring = ring;
            self.dot = dot;
            self.redraw();
        }
        if *menu == self.shown {
            return;
        }
        match native_menu(menu) {
            Ok(native) => self.icon.set_menu(Some(Box::new(native))),
            Err(e) => eprintln!("jcontrol: tray menu: {e}"),
        }
        let _ = self.icon.set_tooltip(Some(menu.tooltip()));
        self.shown = menu.clone();
    }

    fn set_dark(&mut self, dark: bool) {
        if dark == self.dark {
            return;
        }
        self.dark = dark;
        self.redraw();
    }
}

impl WindowsTray {
    /// Sets the icon for the taskbar's shade, the transfer ring and the agent dot.
    fn redraw(&mut self) {
        match tray_mark(self.dark, self.ring, self.dot) {
            Ok(icon) => {
                let _ = self.icon.set_icon(Some(icon));
            }
            Err(e) => eprintln!("jcontrol: tray icon: {e}"),
        }
    }
}

/// The mark for a dark or light taskbar, inside the transfer ring at `ring` while one runs,
/// with the agent dot while an agent is in control.
fn tray_mark(dark: bool, ring: Option<u16>, dot: bool) -> Result<Icon, StartError> {
    let accent = progress::accent(dark);
    let mut img = progress::icon(ICON_PX, mark_ink(dark), accent, ring);
    if dot {
        img = agent::with_dot(img, accent);
    }
    Icon::from_rgba(img.pixels, img.size, img.size).map_err(StartError::Icon)
}

/// The native menu: the title and status, each PC in its colour, then the actions.
fn native_menu(model: &TrayMenu) -> Result<Menu, StartError> {
    let menu = Menu::new();
    let add = |item: &dyn tray_icon::menu::IsMenuItem| menu.append(item).map_err(StartError::Menu);
    add(&MenuItem::new(TITLE, false, None))?;
    add(&MenuItem::new(model.status(), false, None))?;
    if let Some(notice) = model.notice() {
        add(&MenuItem::new(notice, false, None))?;
    }
    add(&PredefinedMenuItem::separator())?;
    for (i, pc) in model.pcs.iter().enumerate() {
        let sq = square(SQUARE_PX, pc.colour);
        let icon = MenuIcon::from_rgba(sq.pixels, sq.size, sq.size).ok();
        add(&IconMenuItem::with_id(
            format!("{ID_PC_PREFIX}{i}"),
            pc.label(),
            true,
            icon,
            None,
        ))?;
    }
    if !model.pcs.is_empty() {
        add(&PredefinedMenuItem::separator())?;
    }
    add(&CheckMenuItem::with_id(
        ID_PAUSE,
        "Pause sharing",
        true,
        model.paused,
        None,
    ))?;
    add(&MenuItem::with_id(
        ID_DISCOVERABLE,
        "Make discoverable",
        true,
        None,
    ))?;
    add(&MenuItem::with_id(ID_SETTINGS, "Settings…", true, None))?;
    add(&MenuItem::with_id(
        ID_UPDATE,
        model.update.label(),
        model.update.enabled(),
        None,
    ))?;
    add(&PredefinedMenuItem::separator())?;
    add(&MenuItem::with_id(ID_QUIT, "Quit JControl", true, None))?;
    Ok(menu)
}
