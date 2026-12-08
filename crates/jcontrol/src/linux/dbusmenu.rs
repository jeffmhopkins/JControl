//! The tray menu over `com.canonical.dbusmenu`, the menu protocol StatusNotifierItem hosts
//! (GNOME's AppIndicator extension, KDE) read. The items come from the same
//! [`TrayMenu`](crate::tray::menu::TrayMenu) as the Windows menu, so the two read the same.

use std::collections::HashMap;
use std::sync::{Arc, PoisonError};

use serde::Serialize;
use zbus::{OwnedVariant, Type, Variant, fdo, interface};

use super::png;
use super::sni::Shared;
use crate::tray::icon::square;
use crate::tray::menu::{
    ID_DISCOVERABLE, ID_PAUSE, ID_QUIT, ID_SETTINGS, ID_STOP_AGENT, ID_UPDATE, TITLE, TrayAction,
    TrayMenu, action_for,
};

/// The object path the menu is served at.
pub(crate) const PATH: &str = "/MenuBar";
/// The menu's interface name.
pub(crate) const INTERFACE: &str = "com.canonical.dbusmenu";

/// A PC's colour square, in pixels.
const SQUARE_PX: u32 = 16;

// The items' numeric ids. 0 is the root, as dbusmenu requires; a PC's line is
// `PC_BASE + its position`.
const ROOT: i32 = 0;
const TITLE_ID: i32 = 1;
const STATUS_ID: i32 = 2;
const SEP_TOP: i32 = 3;
const SEP_PCS: i32 = 4;
const PAUSE_ID: i32 = 5;
const DISCOVERABLE_ID: i32 = 6;
const SETTINGS_ID: i32 = 7;
const SEP_QUIT: i32 = 8;
const QUIT_ID: i32 = 9;
const STOP_AGENT_ID: i32 = 10;
const SEP_AGENT: i32 = 11;
const NOTICE_ID: i32 = 12;
const UPDATE_ID: i32 = 13;
const PC_BASE: i32 = 100;

/// One line of the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Item {
    /// Its dbusmenu id.
    pub id: i32,
    /// Its text; empty for a separator.
    pub label: String,
    /// Whether it can be clicked.
    pub enabled: bool,
    /// Whether it is a separator.
    pub separator: bool,
    /// A check mark's state, for an item that has one.
    pub check: Option<bool>,
    /// A PC's colour, drawn as a square beside its name.
    pub colour: Option<[u8; 3]>,
}

impl Item {
    fn text(id: i32, label: impl Into<String>, enabled: bool) -> Self {
        Item {
            id,
            label: label.into(),
            enabled,
            separator: false,
            check: None,
            colour: None,
        }
    }

    fn separator(id: i32) -> Self {
        Item {
            id,
            label: String::new(),
            enabled: true,
            separator: true,
            check: None,
            colour: None,
        }
    }

    /// The item's dbusmenu properties. Only what differs from dbusmenu's defaults is sent.
    fn properties(&self) -> HashMap<String, OwnedVariant> {
        let mut props: Vec<(&str, Variant<'_>)> = Vec::new();
        if self.separator {
            props.push(("type", Variant::from("separator")));
        } else {
            props.push(("label", Variant::from(mnemonic_safe(&self.label))));
        }
        if !self.enabled {
            props.push(("enabled", Variant::from(false)));
        }
        if let Some(on) = self.check {
            props.push(("toggle-type", Variant::from("checkmark")));
            props.push(("toggle-state", Variant::from(i32::from(on))));
        }
        if let Some(colour) = self.colour {
            props.push((
                "icon-data",
                Variant::from(png::encode(&square(SQUARE_PX, colour))),
            ));
        }
        props
            .into_iter()
            .filter_map(|(k, v)| Some((k.to_owned(), OwnedVariant::try_from(v).ok()?)))
            .collect()
    }
}

/// dbusmenu reads `_` as a mnemonic marker, so a literal one is doubled.
fn mnemonic_safe(label: &str) -> String {
    label.replace('_', "__")
}

/// The menu's lines, top to bottom: the title and status, each PC in its colour, then the
/// actions. The same lines as the Windows menu.
pub(crate) fn items(menu: &TrayMenu) -> Vec<Item> {
    let mut out = vec![
        Item::text(TITLE_ID, TITLE, false),
        Item::text(STATUS_ID, menu.status(), false),
    ];
    if let Some(notice) = menu.notice() {
        out.push(Item::text(NOTICE_ID, notice, false));
    }
    out.push(Item::separator(SEP_TOP));
    // While an agent is in control, Stop is the first thing offered: on Wayland the banner
    // can't stay on top, so the menu is where Stop always is (M9-7).
    if menu.agent {
        out.extend([
            Item::text(STOP_AGENT_ID, "Stop agent", true),
            Item::separator(SEP_AGENT),
        ]);
    }
    for (i, pc) in menu.pcs.iter().enumerate() {
        let id = PC_BASE.saturating_add(i32::try_from(i).unwrap_or(i32::MAX - PC_BASE));
        let mut line = Item::text(id, pc.label(), true);
        line.colour = Some(pc.colour);
        out.push(line);
    }
    if !menu.pcs.is_empty() {
        out.push(Item::separator(SEP_PCS));
    }
    let mut pause = Item::text(PAUSE_ID, "Pause sharing", true);
    pause.check = Some(menu.paused);
    out.extend([
        pause,
        Item::text(DISCOVERABLE_ID, "Make discoverable", true),
        Item::text(SETTINGS_ID, "Settings…", true),
        Item::text(UPDATE_ID, menu.update.label(), menu.update.enabled()),
        Item::separator(SEP_QUIT),
        Item::text(QUIT_ID, "Quit JControl", true),
    ]);
    out
}

/// The action of the item with dbusmenu id `id`, through the menu's shared item ids.
pub(crate) fn action_of(id: i32) -> Option<TrayAction> {
    let key = match id {
        PAUSE_ID => ID_PAUSE,
        DISCOVERABLE_ID => ID_DISCOVERABLE,
        SETTINGS_ID => ID_SETTINGS,
        QUIT_ID => ID_QUIT,
        STOP_AGENT_ID => ID_STOP_AGENT,
        UPDATE_ID => ID_UPDATE,
        _ => return None,
    };
    action_for(key)
}

/// A node of the layout `GetLayout` returns: `(ia{sv}av)`, each child a variant holding
/// another node.
#[derive(Debug, Serialize, Type)]
pub(crate) struct Layout {
    id: i32,
    properties: HashMap<String, OwnedVariant>,
    children: Vec<OwnedVariant>,
}

/// The root with every item as its child; the menu is one level deep.
fn layout(items: &[Item], depth: i32) -> Layout {
    let children = if depth == 0 {
        Vec::new()
    } else {
        items.iter().filter_map(child).collect()
    };
    let mut properties = HashMap::new();
    if let Ok(v) = OwnedVariant::try_from(Variant::from("submenu")) {
        properties.insert("children-display".to_owned(), v);
    }
    Layout {
        id: ROOT,
        properties,
        children,
    }
}

fn child(item: &Item) -> Option<OwnedVariant> {
    let props: HashMap<String, OwnedVariant> = item.properties();
    let node = zbus::wire::StructureBuilder::new()
        .add_field(item.id)
        .add_field(props)
        .add_field(Vec::<OwnedVariant>::new())
        .build()
        .ok()?;
    OwnedVariant::try_from(Variant::from(node)).ok()
}

/// The menu as served on D-Bus.
pub(crate) struct DbusMenu {
    pub(crate) shared: Arc<Shared>,
}

impl DbusMenu {
    fn snapshot(&self) -> (u32, Vec<Item>) {
        let state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (state.revision, items(&state.menu))
    }

    fn clicked(&self, id: i32, event: &str) {
        if event == "clicked"
            && let Some(action) = action_of(id)
        {
            (self.shared.on_action)(action);
        }
    }
}

#[interface(name = "com.canonical.dbusmenu")]
impl DbusMenu {
    /// The layout under `parent_id`: the whole menu for the root, nothing under an item.
    fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> fdo::Result<(u32, Layout)> {
        let (revision, items) = self.snapshot();
        if parent_id == ROOT {
            return Ok((revision, layout(&items, recursion_depth)));
        }
        let item = items
            .iter()
            .find(|i| i.id == parent_id)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("no menu item {parent_id}")))?;
        Ok((
            revision,
            Layout {
                id: item.id,
                properties: item.properties(),
                children: Vec::new(),
            },
        ))
    }

    /// The properties of each item in `ids` that exists; all of them when `ids` is empty.
    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        _property_names: Vec<String>,
    ) -> Vec<(i32, HashMap<String, OwnedVariant>)> {
        let (_, items) = self.snapshot();
        items
            .iter()
            .filter(|i| ids.is_empty() || ids.contains(&i.id))
            .map(|i| (i.id, i.properties()))
            .collect()
    }

    /// One property of one item.
    fn get_property(&self, id: i32, name: String) -> fdo::Result<OwnedVariant> {
        let (_, items) = self.snapshot();
        items
            .iter()
            .find(|i| i.id == id)
            .and_then(|i| i.properties().remove(&name))
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("no property {name} on item {id}")))
    }

    /// A click, or another event, on an item.
    fn event(&self, id: i32, event_id: String, _data: OwnedVariant, _timestamp: u32) {
        self.clicked(id, &event_id);
    }

    /// Several events at once; returns the ids that don't exist.
    fn event_group(&self, events: Vec<(i32, String, OwnedVariant, u32)>) -> Vec<i32> {
        let (_, items) = self.snapshot();
        let mut unknown = Vec::new();
        for (id, event_id, _, _) in events {
            if items.iter().any(|i| i.id == id) {
                self.clicked(id, &event_id);
            } else {
                unknown.push(id);
            }
        }
        unknown
    }

    /// The menu is always current, so no update is needed before it opens.
    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    /// As [`Self::about_to_show`], for several items.
    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    /// The dbusmenu protocol version.
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    /// Left to right.
    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    /// Normal, not asking for attention.
    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    /// No icon theme of its own.
    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray::menu::TrayPc;

    fn menu(pcs: usize, paused: bool) -> TrayMenu {
        TrayMenu {
            pcs: (0..pcs)
                .map(|i| TrayPc {
                    name: format!("PC_{i}"),
                    colour: [10, 20, 30],
                    connected: i == 0,
                })
                .collect(),
            paused,
            files_too_large: false,
            update: crate::tray::menu::UpdateLine::Check,
            agent: false,
        }
    }

    #[test]
    fn files_too_large_show_as_a_greyed_line_under_the_status() {
        let mut m = menu(1, false);
        m.files_too_large = true;
        let lines = items(&m);
        assert_eq!(lines[2].label, crate::tray::menu::FILES_TOO_LARGE);
        assert!(!lines[2].enabled);
        assert!(lines[3].separator);
        assert_eq!(action_of(NOTICE_ID), None);
    }

    #[test]
    fn the_lines_match_the_windows_menu() {
        let labels: Vec<_> = items(&menu(2, false))
            .into_iter()
            .map(|i| if i.separator { "-".to_owned() } else { i.label })
            .collect();
        assert_eq!(
            labels,
            [
                "JControl",
                "Sharing with 1 PC",
                "-",
                "PC_0: Connected",
                "PC_1: Offline",
                "-",
                "Pause sharing",
                "Make discoverable",
                "Settings…",
                "Check for updates…",
                "-",
                "Quit JControl"
            ]
        );
    }

    #[test]
    fn stop_agent_comes_first_while_an_agent_is_in_control() {
        let mut m = menu(1, false);
        m.agent = true;
        let lines = items(&m);
        assert_eq!(lines[3].label, "Stop agent");
        assert!(lines[3].enabled);
        assert!(lines[4].separator);
        assert_eq!(action_of(STOP_AGENT_ID), Some(TrayAction::StopAgent));
        assert_eq!(action_of(SEP_AGENT), None);
        assert!(items(&menu(1, false)).iter().all(|i| i.id != STOP_AGENT_ID));
    }

    #[test]
    fn without_pcs_there_is_no_empty_section() {
        let lines = items(&menu(0, true));
        assert_eq!(lines.iter().filter(|i| i.separator).count(), 2);
        assert_eq!(lines[1].label, "Sharing paused");
        assert!(!lines[0].enabled && !lines[1].enabled);
    }

    #[test]
    fn ids_are_unique_and_never_the_root() {
        let lines = items(&menu(3, false));
        let mut ids: Vec<_> = lines.iter().map(|i| i.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), lines.len());
        assert!(!ids.contains(&ROOT));
    }

    #[test]
    fn items_map_to_their_actions() {
        assert_eq!(action_of(SETTINGS_ID), Some(TrayAction::OpenSettings));
        assert_eq!(action_of(PAUSE_ID), Some(TrayAction::TogglePause));
        assert_eq!(
            action_of(DISCOVERABLE_ID),
            Some(TrayAction::MakeDiscoverable)
        );
        assert_eq!(action_of(QUIT_ID), Some(TrayAction::Quit));
        assert_eq!(action_of(UPDATE_ID), Some(TrayAction::Update));
        for id in [
            ROOT, TITLE_ID, STATUS_ID, SEP_TOP, SEP_PCS, SEP_QUIT, PC_BASE,
        ] {
            assert_eq!(action_of(id), None, "{id}");
        }
    }

    #[test]
    fn properties_carry_only_what_differs_from_the_defaults() {
        let lines = items(&menu(1, true));
        let title = lines[0].properties();
        assert!(title.contains_key("label") && title.contains_key("enabled"));
        assert_eq!(lines[2].properties().len(), 1); // a separator: its type only
        let pc = lines[3].properties();
        assert!(pc.contains_key("icon-data"));
        assert_eq!(
            pc.get("label").map(|v| v.to_string()),
            Some("\"PC__0: Connected\"".to_owned())
        );
        let pause = lines
            .iter()
            .find(|i| i.id == PAUSE_ID)
            .map(Item::properties);
        let pause = pause.unwrap_or_default();
        assert!(pause.contains_key("toggle-type"));
        assert_eq!(
            pause.get("toggle-state").map(|v| v.to_string()),
            Some("1".to_owned())
        );
    }

    #[test]
    fn the_layout_nests_one_level() {
        let lines = items(&menu(1, false));
        assert_eq!(layout(&lines, -1).children.len(), lines.len());
        assert!(layout(&lines, 0).children.is_empty());
        assert_eq!(<Layout as Type>::SIGNATURE.to_string(), "(ia{sv}av)");
    }
}
