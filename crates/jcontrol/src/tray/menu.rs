//! The tray menu as data: its lines, the ids of its items and the action each one takes.
//! Every OS's tray builds its native menu from a [`TrayMenu`], so the menu reads the same on
//! Windows and Ubuntu.

use crate::update::UpdateStatus;

/// A paired PC as a line of the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrayPc {
    /// Its name.
    pub name: String,
    /// Its colour, as RGB.
    pub colour: [u8; 3],
    /// Whether it is connected.
    pub connected: bool,
}

/// What the menu shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct TrayMenu {
    /// The paired PCs, in the window's order.
    pub pcs: Vec<TrayPc>,
    /// Whether sharing is paused.
    pub paused: bool,
    /// Whether the last copy of files wasn't shared because it is over the clipboard's
    /// limits: the menu and tooltip say so until the next copy (#148).
    pub files_too_large: bool,
    /// The update line (ADR-0021).
    pub update: UpdateLine,
    /// Whether an agent is in control of this PC: the Linux menu then offers "Stop agent",
    /// since a Wayland desktop can't keep the banner's Stop on top (M9-7).
    #[cfg(any(target_os = "linux", test))]
    pub agent: bool,
}

/// The tray's update line, as the maintainer picked (docs/design/gui-decisions.md, decision 15).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum UpdateLine {
    /// "Check for updates…": nothing found yet.
    #[default]
    Check,
    /// "Update to <version>": a check found it.
    Available(String),
    /// A greyed line while a check or an update runs.
    Busy(&'static str),
}

impl UpdateLine {
    /// The line for where an update stands.
    pub(crate) fn of(status: &UpdateStatus) -> Self {
        match status {
            UpdateStatus::Idle
            | UpdateStatus::UpToDate
            | UpdateStatus::Failed { offer: None, .. } => UpdateLine::Check,
            UpdateStatus::Available(o) | UpdateStatus::Failed { offer: Some(o), .. } => {
                UpdateLine::Available(o.version.clone())
            }
            UpdateStatus::Checking => UpdateLine::Busy("Checking for updates…"),
            UpdateStatus::Downloading { .. }
            | UpdateStatus::Installing(_)
            | UpdateStatus::Restarting => UpdateLine::Busy("Updating…"),
        }
    }

    /// Its text.
    #[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
    pub(crate) fn label(&self) -> String {
        match self {
            UpdateLine::Check => "Check for updates…".to_owned(),
            UpdateLine::Available(v) => format!("Update to {v}"),
            UpdateLine::Busy(text) => (*text).to_owned(),
        }
    }

    /// Whether it can be clicked.
    #[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
    pub(crate) const fn enabled(&self) -> bool {
        !matches!(self, UpdateLine::Busy(_))
    }
}

/// What a click on the tray asks for.
#[cfg_attr(
    not(any(windows, target_os = "linux", target_os = "macos", test)),
    expect(dead_code, reason = "no tray on this OS")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrayAction {
    /// Open the settings window: a left click on the icon, or "Settings…".
    OpenSettings,
    /// "Pause sharing".
    TogglePause,
    /// "Make discoverable".
    MakeDiscoverable,
    /// "Quit JControl".
    Quit,
    /// "Stop agent", while an agent is in control.
    StopAgent,
    /// "Check for updates…" or "Update to <version>" (ADR-0021).
    Update,
}

/// The menu's title line.
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub(crate) const TITLE: &str = "JControl";
/// The id of "Pause sharing".
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub(crate) const ID_PAUSE: &str = "jcontrol.pause";
/// The id of "Make discoverable".
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub(crate) const ID_DISCOVERABLE: &str = "jcontrol.discoverable";
/// The id of "Settings…".
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub(crate) const ID_SETTINGS: &str = "jcontrol.settings";
/// The id of "Quit JControl".
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub(crate) const ID_QUIT: &str = "jcontrol.quit";
/// The id of "Stop agent".
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub(crate) const ID_STOP_AGENT: &str = "jcontrol.stop-agent";
/// The id of the update line.
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub(crate) const ID_UPDATE: &str = "jcontrol.update";
/// The line under the status while the last copy of files was too large to share, as the
/// maintainer picked for #148 (docs/design/gui-decisions.md, decision 13).
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub(crate) const FILES_TOO_LARGE: &str = "Copied files over 2 GiB weren't sent. Drag them instead.";
/// The prefix of a paired PC's line; the rest is its position.
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) const ID_PC_PREFIX: &str = "jcontrol.pc.";

#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
impl TrayMenu {
    /// The line under the title: who sharing reaches.
    pub(crate) fn status(&self) -> String {
        if self.paused {
            return "Sharing paused".to_owned();
        }
        let n = self.pcs.iter().filter(|p| p.connected).count();
        format!("Sharing with {n} PC{}", if n == 1 { "" } else { "s" })
    }

    /// The line under the status, if there is something to say: copied files that weren't
    /// shared.
    pub(crate) const fn notice(&self) -> Option<&'static str> {
        if self.files_too_large {
            Some(FILES_TOO_LARGE)
        } else {
            None
        }
    }

    /// The tooltip on the icon.
    pub(crate) fn tooltip(&self) -> String {
        match self.notice() {
            Some(notice) => format!("{TITLE}: {}\n{notice}", self.status()),
            None => format!("{TITLE}: {}", self.status()),
        }
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
impl TrayPc {
    /// The PC's menu line.
    pub(crate) fn label(&self) -> String {
        let state = if self.connected {
            "Connected"
        } else {
            "Offline"
        };
        format!("{}: {state}", self.name)
    }
}

/// The action of a menu item, by its id. A PC's line and the title take none.
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub(crate) fn action_for(id: &str) -> Option<TrayAction> {
    match id {
        ID_PAUSE => Some(TrayAction::TogglePause),
        ID_DISCOVERABLE => Some(TrayAction::MakeDiscoverable),
        ID_SETTINGS => Some(TrayAction::OpenSettings),
        ID_QUIT => Some(TrayAction::Quit),
        ID_STOP_AGENT => Some(TrayAction::StopAgent),
        ID_UPDATE => Some(TrayAction::Update),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pc(name: &str, connected: bool) -> TrayPc {
        TrayPc {
            name: name.to_owned(),
            colour: [0, 0, 0],
            connected,
        }
    }

    #[test]
    fn status_counts_connected_pcs() {
        let mut m = TrayMenu::default();
        assert_eq!(m.status(), "Sharing with 0 PCs");
        m.pcs = vec![pc("Office-PC", true), pc("Ubuntu-Box", false)];
        assert_eq!(m.status(), "Sharing with 1 PC");
        m.pcs.push(pc("Den-Laptop", true));
        assert_eq!(m.status(), "Sharing with 2 PCs");
        m.paused = true;
        assert_eq!(m.status(), "Sharing paused");
        assert_eq!(m.tooltip(), "JControl: Sharing paused");
    }

    #[test]
    fn files_too_large_add_a_line_and_go_in_the_tooltip() {
        let mut m = TrayMenu::default();
        assert_eq!(m.notice(), None);
        m.files_too_large = true;
        assert_eq!(m.notice(), Some(FILES_TOO_LARGE));
        assert_eq!(
            m.tooltip(),
            format!("JControl: Sharing with 0 PCs\n{FILES_TOO_LARGE}")
        );
    }

    #[test]
    fn pc_lines_say_whether_they_are_connected() {
        assert_eq!(pc("Office-PC", true).label(), "Office-PC: Connected");
        assert_eq!(pc("Ubuntu-Box", false).label(), "Ubuntu-Box: Offline");
    }

    #[test]
    fn ids_map_to_actions() {
        assert_eq!(action_for(ID_SETTINGS), Some(TrayAction::OpenSettings));
        assert_eq!(action_for(ID_PAUSE), Some(TrayAction::TogglePause));
        assert_eq!(
            action_for(ID_DISCOVERABLE),
            Some(TrayAction::MakeDiscoverable)
        );
        assert_eq!(action_for(ID_QUIT), Some(TrayAction::Quit));
        assert_eq!(action_for(ID_STOP_AGENT), Some(TrayAction::StopAgent));
        assert_eq!(action_for(ID_UPDATE), Some(TrayAction::Update));
        assert_eq!(action_for(&format!("{ID_PC_PREFIX}0")), None);
        assert_eq!(action_for("something else"), None);
    }

    #[test]
    fn the_update_line_follows_the_update() {
        use crate::update::Offer;
        let offer = Offer {
            version: "0.1.3".into(),
            page: String::new(),
            file: String::new(),
            url: String::new(),
            size: 1,
            sha256: [0; 32],
        };
        let line = UpdateLine::of(&UpdateStatus::Idle);
        assert_eq!(line.label(), "Check for updates…");
        assert!(line.enabled());
        let line = UpdateLine::of(&UpdateStatus::Available(offer.clone()));
        assert_eq!(line.label(), "Update to 0.1.3");
        assert!(line.enabled());
        let failed = UpdateStatus::Failed {
            why: String::new(),
            offer: Some(offer),
        };
        assert_eq!(UpdateLine::of(&failed).label(), "Update to 0.1.3");
        let line = UpdateLine::of(&UpdateStatus::Installing("0.1.3".into()));
        assert_eq!(line.label(), "Updating…");
        assert!(!line.enabled());
        assert!(!UpdateLine::of(&UpdateStatus::Checking).enabled());
    }
}
