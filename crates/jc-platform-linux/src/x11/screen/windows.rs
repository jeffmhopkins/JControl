//! `list_windows` on X11 (ADR-0022): the window manager's client list, read from the root
//! window's EWMH properties each time an agent asks.
//!
//! `_NET_CLIENT_LIST_STACKING` lists the managed top-level windows bottom to top (falling
//! back to `_NET_CLIENT_LIST`, whose order is the mapping order). A window counts when it is
//! viewable and not hidden (`_NET_WM_STATE_HIDDEN`, as a minimized window is), and isn't
//! this process's own (`_NET_WM_PID`). Its title is `_NET_WM_NAME`, else `WM_NAME`; its
//! program the instance part of `WM_CLASS`; its rectangle the client area's place on the
//! root, grown by `_NET_FRAME_EXTENTS` to take in the window manager's frame. Any client of
//! the session can read these; nothing is kept between calls.
//!
//! A window's id is its client window's XID (ADR-0025). [`find`] tells the window tools
//! whether an id is one the list would give now, or one of those minimized, and [`focus`]
//! asks the window manager to bring it to the front with `_NET_ACTIVE_WINDOW`.

use jc_core::msg::Position;
use jc_core::platform::{DesktopWindow, PlatformError};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, MapState, Window,
};

use crate::x11::input::os_error;

/// The atoms the list reads, interned once per call.
struct Atoms {
    stacking: Atom,
    clients: Atom,
    active: Atom,
    state: Atom,
    hidden: Atom,
    name: Atom,
    utf8: Atom,
    pid: Atom,
    frame: Atom,
}

impl Atoms {
    fn intern(conn: &impl Connection) -> Result<Self, PlatformError> {
        let atom = |name: &[u8]| -> Result<Atom, PlatformError> {
            Ok(conn
                .intern_atom(false, name)
                .map_err(os_error("InternAtom"))?
                .reply()
                .map_err(os_error("InternAtom"))?
                .atom)
        };
        Ok(Self {
            stacking: atom(b"_NET_CLIENT_LIST_STACKING")?,
            clients: atom(b"_NET_CLIENT_LIST")?,
            active: atom(b"_NET_ACTIVE_WINDOW")?,
            state: atom(b"_NET_WM_STATE")?,
            hidden: atom(b"_NET_WM_STATE_HIDDEN")?,
            name: atom(b"_NET_WM_NAME")?,
            utf8: atom(b"UTF8_STRING")?,
            pid: atom(b"_NET_WM_PID")?,
            frame: atom(b"_NET_FRAME_EXTENTS")?,
        })
    }
}

/// The most windows read from the client list; a list longer than this is cut.
const MAX_CLIENTS: u32 = 4096;

/// The managed windows on screen on the X server `conn`, whose root is `root`, topmost
/// first, leaving out those of the process `own_pid`.
///
/// # Errors
/// - [`PlatformError::Unsupported`] when no window manager publishes a client list.
/// - [`PlatformError::Os`] when the X server refuses a request.
pub(crate) fn list(
    conn: &impl Connection,
    root: Window,
    own_pid: u32,
) -> Result<Vec<DesktopWindow>, PlatformError> {
    let atoms = Atoms::intern(conn)?;
    let clients = client_list(conn, root, &atoms)?;
    let active = cardinals(conn, root, atoms.active, AtomEnum::WINDOW.into())?
        .first()
        .copied();
    let mut windows = Vec::new();
    for &window in clients.iter().rev() {
        // A window that went away between the list and now is simply left out.
        if let Ok(Some(found)) = describe(conn, root, window, active, own_pid, &atoms) {
            windows.push(found);
        }
    }
    Ok(windows)
}

/// The window manager's client list, bottom to top.
///
/// # Errors
/// - [`PlatformError::Unsupported`] when no window manager publishes one.
/// - [`PlatformError::Os`] when the X server refuses a request.
fn client_list(
    conn: &impl Connection,
    root: Window,
    atoms: &Atoms,
) -> Result<Vec<Window>, PlatformError> {
    let mut clients = cardinals(conn, root, atoms.stacking, AtomEnum::WINDOW.into())?;
    if clients.is_empty() {
        clients = cardinals(conn, root, atoms.clients, AtomEnum::WINDOW.into())?;
        if clients.is_empty() {
            return Err(PlatformError::Unsupported(
                "listing windows: no window manager lists this desktop's windows",
            ));
        }
    }
    Ok(clients)
}

/// What a window id names, for the window tools (ADR-0025).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Found {
    /// A window [`list`] gives now.
    Shown,
    /// One of those, minimized (`_NET_WM_STATE_HIDDEN`).
    Minimized,
}

/// Whether `window` is a window [`list`] would give now, or one of those minimized.
///
/// # Errors
/// - [`PlatformError::NoSuchWindow`] when it is neither: not in the window manager's list,
///   gone, this process's own (`own_pid`), or unmapped without being minimized, as on
///   another workspace.
/// - [`PlatformError::Unsupported`] when no window manager publishes a client list.
/// - [`PlatformError::Os`] when the X server refuses a request.
pub(crate) fn find(
    conn: &impl Connection,
    root: Window,
    window: Window,
    own_pid: u32,
) -> Result<Found, PlatformError> {
    let atoms = Atoms::intern(conn)?;
    if !client_list(conn, root, &atoms)?.contains(&window) {
        return Err(PlatformError::NoSuchWindow);
    }
    // A window that went away since the list was read is no such window.
    let gone = |_| PlatformError::NoSuchWindow;
    let pid = cardinals(conn, window, atoms.pid, AtomEnum::CARDINAL.into()).map_err(gone)?;
    if pid.first() == Some(&own_pid) {
        return Err(PlatformError::NoSuchWindow);
    }
    let state = cardinals(conn, window, atoms.state, AtomEnum::ATOM.into()).map_err(gone)?;
    if state.contains(&atoms.hidden) {
        return Ok(Found::Minimized);
    }
    let attributes = conn
        .get_window_attributes(window)
        .map_err(os_error("GetWindowAttributes"))?
        .reply()
        .map_err(|_| PlatformError::NoSuchWindow)?;
    if attributes.map_state == MapState::VIEWABLE {
        Ok(Found::Shown)
    } else {
        Err(PlatformError::NoSuchWindow)
    }
}

/// Asks the window manager to bring `window` to the front with the keyboard focus, mapping
/// it again first when it is minimized (ICCCM: a client maps an iconic window to restore
/// it). The request says it comes from a pager, as a taskbar's does, so the window manager
/// doesn't hold it back as a stray program's focus steal.
///
/// # Errors
/// As for [`find`], and [`PlatformError::Os`] when the X server refuses the request.
pub(crate) fn focus(
    conn: &impl Connection,
    root: Window,
    window: Window,
    own_pid: u32,
) -> Result<(), PlatformError> {
    let found = find(conn, root, window, own_pid)?;
    if found == Found::Minimized {
        conn.map_window(window).map_err(os_error("MapWindow"))?;
    }
    let atoms = Atoms::intern(conn)?;
    // _NET_ACTIVE_WINDOW: source 2 (a pager), the current time, no window of ours active.
    let event = ClientMessageEvent::new(32, window, atoms.active, [2, 0, 0, 0, 0]);
    conn.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        event,
    )
    .map_err(os_error("SendEvent"))?
    .check()
    .map_err(os_error("SendEvent"))?;
    conn.flush().map_err(os_error("XFlush"))?;
    Ok(())
}

/// The top-level window that holds `window`: the window manager's frame around it, or the
/// window itself when it isn't reparented. Its pixels take in the frame.
///
/// # Errors
/// [`PlatformError::NoSuchWindow`] when the window went away.
pub(crate) fn frame_of(
    conn: &impl Connection,
    root: Window,
    window: Window,
) -> Result<Window, PlatformError> {
    let mut current = window;
    // Window managers nest a client a few windows deep at most.
    for _ in 0..16 {
        let tree = conn
            .query_tree(current)
            .map_err(os_error("QueryTree"))?
            .reply()
            .map_err(|_| PlatformError::NoSuchWindow)?;
        if tree.parent == root || tree.parent == x11rb::NONE {
            return Ok(current);
        }
        current = tree.parent;
    }
    Ok(current)
}

/// One client window as a [`DesktopWindow`], or `None` when it isn't on screen or is this
/// process's own.
fn describe(
    conn: &impl Connection,
    root: Window,
    window: Window,
    active: Option<Window>,
    own_pid: u32,
    atoms: &Atoms,
) -> Result<Option<DesktopWindow>, PlatformError> {
    let attributes = conn
        .get_window_attributes(window)
        .map_err(os_error("GetWindowAttributes"))?
        .reply()
        .map_err(os_error("GetWindowAttributes"))?;
    if attributes.map_state != MapState::VIEWABLE {
        return Ok(None);
    }
    let state = cardinals(conn, window, atoms.state, AtomEnum::ATOM.into())?;
    if state.contains(&atoms.hidden) {
        return Ok(None);
    }
    if cardinals(conn, window, atoms.pid, AtomEnum::CARDINAL.into())?.first() == Some(&own_pid) {
        return Ok(None);
    }
    let geometry = conn
        .get_geometry(window)
        .map_err(os_error("GetGeometry"))?
        .reply()
        .map_err(os_error("GetGeometry"))?;
    let at = conn
        .translate_coordinates(window, root, 0, 0)
        .map_err(os_error("TranslateCoordinates"))?
        .reply()
        .map_err(os_error("TranslateCoordinates"))?;
    let frame = cardinals(conn, window, atoms.frame, AtomEnum::CARDINAL.into())?;
    let (origin, width, height) = framed(
        Position {
            x: i32::from(at.dst_x),
            y: i32::from(at.dst_y),
        },
        u32::from(geometry.width),
        u32::from(geometry.height),
        &frame,
    );
    let mut title = text(conn, window, atoms.name, atoms.utf8)?;
    if title.is_empty() {
        title = text(
            conn,
            window,
            AtomEnum::WM_NAME.into(),
            AtomEnum::STRING.into(),
        )?;
    }
    let class = bytes(
        conn,
        window,
        AtomEnum::WM_CLASS.into(),
        AtomEnum::STRING.into(),
    )?;
    Ok(Some(DesktopWindow {
        title,
        program: instance(&class),
        focused: active == Some(window),
        origin,
        width,
        height,
        id: u64::from(window),
    }))
}

/// The client rectangle at `origin`, `width` by `height`, grown by `_NET_FRAME_EXTENTS`
/// (left, right, top, bottom) when the window manager gave four of them.
fn framed(origin: Position, width: u32, height: u32, extents: &[u32]) -> (Position, u32, u32) {
    let &[left, right, top, bottom] = extents else {
        return (origin, width, height);
    };
    let grow = |v: u32| i32::try_from(v).unwrap_or(0);
    (
        Position {
            x: origin.x.saturating_sub(grow(left)),
            y: origin.y.saturating_sub(grow(top)),
        },
        width.saturating_add(left).saturating_add(right),
        height.saturating_add(top).saturating_add(bottom),
    )
}

/// The instance name in a `WM_CLASS` value, the first of its two NUL-ended strings, such as
/// `firefox`; empty when there is none.
fn instance(class: &[u8]) -> String {
    let first = class.split(|&b| b == 0).next().unwrap_or_default();
    String::from_utf8_lossy(first).into_owned()
}

/// A property of 32-bit values, such as a window list; empty when it isn't set or has
/// another type.
fn cardinals(
    conn: &impl Connection,
    window: Window,
    property: Atom,
    kind: Atom,
) -> Result<Vec<u32>, PlatformError> {
    let reply = conn
        .get_property(false, window, property, kind, 0, MAX_CLIENTS)
        .map_err(os_error("GetProperty"))?
        .reply()
        .map_err(os_error("GetProperty"))?;
    Ok(reply.value32().map(Iterator::collect).unwrap_or_default())
}

/// A text property's bytes; empty when it isn't set or has another type.
fn bytes(
    conn: &impl Connection,
    window: Window,
    property: Atom,
    kind: Atom,
) -> Result<Vec<u8>, PlatformError> {
    // 1 KiB of text in 32-bit units: more than a title the agent is given.
    let reply = conn
        .get_property(false, window, property, kind, 0, 256)
        .map_err(os_error("GetProperty"))?
        .reply()
        .map_err(os_error("GetProperty"))?;
    Ok(if reply.format == 8 {
        reply.value
    } else {
        Vec::new()
    })
}

/// A text property as a string, invalid UTF-8 replaced.
fn text(
    conn: &impl Connection,
    window: Window,
    property: Atom,
    kind: Atom,
) -> Result<String, PlatformError> {
    Ok(String::from_utf8_lossy(&bytes(conn, window, property, kind)?).into_owned())
}

#[cfg(test)]
mod tests {
    use x11rb::COPY_DEPTH_FROM_PARENT;
    use x11rb::protocol::xproto::{CreateWindowAux, PropMode, WindowClass};
    use x11rb::wrapper::ConnectionExt as _;

    use super::*;
    use crate::x11::clipboard::tests::Xvfb;
    use crate::x11::input::open;

    #[test]
    fn frame_extents_grow_the_client_rectangle() {
        let at = Position { x: 100, y: 50 };
        assert_eq!(
            framed(at, 800, 600, &[2, 2, 30, 2]),
            (Position { x: 98, y: 20 }, 804, 632)
        );
        assert_eq!(framed(at, 800, 600, &[]), (at, 800, 600));
    }

    #[test]
    fn the_program_is_the_class_instance() {
        assert_eq!(instance(b"firefox\0Firefox\0"), "firefox");
        assert_eq!(instance(b""), "");
    }

    /// Makes a mapped top-level window at (`x`, `y`), titled `title` in `_NET_WM_NAME`.
    fn window(conn: &impl Connection, root: Window, x: i16, y: i16, title: &str) -> Window {
        let id = conn.generate_id().expect("id");
        conn.create_window(
            COPY_DEPTH_FROM_PARENT,
            id,
            root,
            x,
            y,
            300,
            200,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new(),
        )
        .expect("create");
        let atoms = Atoms::intern(conn).expect("atoms");
        conn.change_property8(
            PropMode::REPLACE,
            id,
            atoms.name,
            atoms.utf8,
            title.as_bytes(),
        )
        .expect("name");
        conn.change_property8(
            PropMode::REPLACE,
            id,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"editor\0Editor\0",
        )
        .expect("class");
        conn.map_window(id).expect("map");
        id
    }

    /// Lists `windows` bottom to top as the window manager would.
    fn stack(conn: &impl Connection, root: Window, windows: &[Window]) {
        let atoms = Atoms::intern(conn).expect("atoms");
        conn.change_property32(
            PropMode::REPLACE,
            root,
            atoms.stacking,
            AtomEnum::WINDOW,
            windows,
        )
        .expect("stacking");
        conn.sync().expect("sync");
    }

    #[test]
    fn a_window_id_is_found_shown_or_minimized_and_nothing_else_is() {
        let x = Xvfb::start();
        let (conn, root) = open(Some(&x.display)).expect("connects");
        let atoms = Atoms::intern(&conn).expect("atoms");
        let shown = window(&conn, root, 10, 20, "Shown");
        let minimized = window(&conn, root, 10, 20, "Minimized");
        conn.change_property32(
            PropMode::REPLACE,
            minimized,
            atoms.state,
            AtomEnum::ATOM,
            &[atoms.hidden],
        )
        .expect("state");
        let own = window(&conn, root, 0, 0, "JControl");
        conn.change_property32(
            PropMode::REPLACE,
            own,
            atoms.pid,
            AtomEnum::CARDINAL,
            &[4242],
        )
        .expect("pid");
        let unlisted = window(&conn, root, 0, 0, "Unlisted");
        stack(&conn, root, &[shown, minimized, own]);

        assert_eq!(find(&conn, root, shown, 4242), Ok(Found::Shown));
        assert_eq!(find(&conn, root, minimized, 4242), Ok(Found::Minimized));
        for other in [own, unlisted, 0x7fff_fff0] {
            assert_eq!(
                find(&conn, root, other, 4242),
                Err(PlatformError::NoSuchWindow)
            );
        }
        // The listed id is the one find takes.
        let listed = list(&conn, root, 4242).expect("listed");
        assert_eq!(
            listed.iter().map(|w| w.id).collect::<Vec<_>>(),
            [u64::from(shown)]
        );
        // An unreparented window is its own frame.
        assert_eq!(frame_of(&conn, root, shown), Ok(shown));
        // Focusing asks the window manager; with none here, the request still goes out.
        assert_eq!(focus(&conn, root, minimized, 4242), Ok(()));
        assert_eq!(
            focus(&conn, root, unlisted, 4242),
            Err(PlatformError::NoSuchWindow)
        );
    }

    #[test]
    fn without_a_window_manager_listing_is_unsupported() {
        let x = Xvfb::start();
        let (conn, root) = open(Some(&x.display)).expect("connects");
        assert!(matches!(
            list(&conn, root, 1),
            Err(PlatformError::Unsupported(_))
        ));
    }

    #[test]
    fn the_client_list_is_read_topmost_first_leaving_out_hidden_and_own_windows() {
        let x = Xvfb::start();
        let (conn, root) = open(Some(&x.display)).expect("connects");
        let atoms = Atoms::intern(&conn).expect("atoms");
        let bottom = window(&conn, root, 10, 20, "Bottom");
        let top = window(&conn, root, 400, 300, "Top — ünïcode");
        let hidden = window(&conn, root, 0, 0, "Minimized");
        conn.change_property32(
            PropMode::REPLACE,
            hidden,
            atoms.state,
            AtomEnum::ATOM,
            &[atoms.hidden],
        )
        .expect("state");
        let own = window(&conn, root, 0, 0, "JControl");
        conn.change_property32(
            PropMode::REPLACE,
            own,
            atoms.pid,
            AtomEnum::CARDINAL,
            &[4242],
        )
        .expect("pid");
        conn.change_property32(
            PropMode::REPLACE,
            top,
            atoms.frame,
            AtomEnum::CARDINAL,
            &[1, 1, 20, 1],
        )
        .expect("frame");
        conn.change_property32(
            PropMode::REPLACE,
            root,
            atoms.stacking,
            AtomEnum::WINDOW,
            &[bottom, hidden, own, top],
        )
        .expect("stacking");
        conn.change_property32(
            PropMode::REPLACE,
            root,
            atoms.active,
            AtomEnum::WINDOW,
            &[top],
        )
        .expect("active");
        conn.sync().expect("sync");

        let listed = list(&conn, root, 4242).expect("listed");
        let titles: Vec<&str> = listed.iter().map(|w| w.title.as_str()).collect();
        assert_eq!(titles, ["Top — ünïcode", "Bottom"]);
        assert_eq!(
            (listed[0].origin, listed[0].width, listed[0].height),
            (Position { x: 399, y: 280 }, 302, 221)
        );
        assert!(listed[0].focused);
        assert!(!listed[1].focused);
        assert_eq!(listed[1].program, "editor");
        assert_eq!(
            (listed[1].origin, listed[1].width, listed[1].height),
            (Position { x: 10, y: 20 }, 300, 200)
        );
    }
}
