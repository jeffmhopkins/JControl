//! The drag reader against a real X server, with a small XDND source played by the test.
//! These start `Xvfb`, so they are ignored by default: run them with
//! `cargo test -p jc-platform-linux -- --ignored` where it is installed.

use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use jc_core::platform::DragDrop as _;
use x11rb::connection::Connection as _;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
    SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use super::{Atoms, LOOK_WAIT, X11DragDrop};
use crate::x11::clipboard::tests::Xvfb;

/// An app dragging files: owns `XdndSelection` and answers it with `list`.
struct Source {
    conn: RustConnection,
    root: Window,
    window: Window,
    atoms: Atoms,
}

impl Source {
    fn new(display: &str) -> Self {
        let (conn, screen) = RustConnection::connect(Some(display)).unwrap();
        let root = conn.setup().roots[screen].root;
        let atoms = Atoms::new(&conn).unwrap().reply().unwrap();
        let window = conn.generate_id().unwrap();
        conn.create_window(
            0,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new(),
        )
        .unwrap();
        conn.set_selection_owner(window, atoms.XdndSelection, CURRENT_TIME)
            .unwrap();
        conn.flush().unwrap();
        Self {
            conn,
            root,
            window,
            atoms,
        }
    }

    /// The XDND-aware window under the pointer, if any.
    fn target(&self) -> Option<Window> {
        let child = self.conn.query_pointer(self.root).ok()?.reply().ok()?.child;
        if child == NONE {
            return None;
        }
        let aware = self
            .conn
            .get_property(false, child, self.atoms.XdndAware, AtomEnum::ATOM, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        (aware.value_len > 0).then_some(child)
    }

    fn send(&self, to: Window, type_: u32, data: [u32; 5]) {
        let message = ClientMessageEvent::new(32, to, type_, data);
        self.conn
            .send_event(false, to, EventMask::NO_EVENT, message)
            .unwrap();
        self.conn.flush().unwrap();
    }

    /// Waits for a target to appear under the pointer, enters it offering `types`, and
    /// answers the conversions it asks for with `list` until `until`. Returns the messages
    /// it got.
    fn drag(&self, types: [u32; 3], list: &[u8], until: Instant) -> Vec<u32> {
        let target = loop {
            if let Some(target) = self.target() {
                break target;
            }
            assert!(Instant::now() < until, "no drop target appeared");
            thread::sleep(Duration::from_millis(5));
        };
        let version = 5 << 24;
        self.send(
            target,
            self.atoms.XdndEnter,
            [self.window, version, types[0], types[1], types[2]],
        );
        self.send(
            target,
            self.atoms.XdndPosition,
            [self.window, 0, 0, CURRENT_TIME, 0],
        );
        let mut got = Vec::new();
        while Instant::now() < until {
            let Some(event) = self.conn.poll_for_event().unwrap() else {
                thread::sleep(Duration::from_millis(5));
                continue;
            };
            match event {
                Event::ClientMessage(message) => got.push(message.type_),
                Event::SelectionRequest(request) => {
                    self.conn
                        .change_property8(
                            PropMode::REPLACE,
                            request.requestor,
                            request.property,
                            request.target,
                            list,
                        )
                        .unwrap();
                    let notify = SelectionNotifyEvent {
                        response_type: SELECTION_NOTIFY_EVENT,
                        sequence: 0,
                        time: request.time,
                        requestor: request.requestor,
                        selection: request.selection,
                        target: request.target,
                        property: request.property,
                    };
                    self.conn
                        .send_event(false, request.requestor, EventMask::NO_EVENT, notify)
                        .unwrap();
                    self.conn.flush().unwrap();
                }
                _ => {}
            }
        }
        got
    }
}

#[test]
#[ignore = "needs Xvfb"]
fn no_drag_is_answered_at_once() {
    let x = Xvfb::start();
    let mut drag = X11DragDrop::connect(Some(&x.display)).unwrap();
    let started = Instant::now();
    assert_eq!(drag.dragged_files().unwrap(), None);
    assert!(
        started.elapsed() < LOOK_WAIT,
        "no owner of XdndSelection, no wait"
    );
    drag.end_drag().unwrap();
}

#[test]
#[ignore = "needs Xvfb"]
fn a_drag_that_never_enters_counts_as_none_and_the_window_comes_down() {
    let x = Xvfb::start();
    let _source = Source::new(&x.display);
    let mut drag = X11DragDrop::connect(Some(&x.display)).unwrap();
    assert_eq!(drag.dragged_files().unwrap(), None);
    let attributes = drag
        .shared
        .conn
        .get_window_attributes(drag.shared.window)
        .unwrap()
        .reply()
        .unwrap();
    assert_eq!(
        attributes.map_state,
        x11rb::protocol::xproto::MapState::UNMAPPED
    );
}

#[test]
#[ignore = "needs Xvfb"]
fn the_files_of_a_drag_under_the_pointer_are_read_and_nothing_is_accepted() {
    let x = Xvfb::start();
    let source = Source::new(&x.display);
    let atoms = source.atoms;
    let mut drag = X11DragDrop::connect(Some(&x.display)).unwrap();
    let looking = thread::spawn(move || {
        let files = drag.dragged_files();
        (drag, files)
    });
    let got = source.drag(
        [atoms.URI_LIST, 0, 0],
        b"file:///home/ann/a%20b.txt\r\nfile:///tmp/c\r\n",
        Instant::now() + Duration::from_millis(800),
    );
    let (mut drag, files) = looking.join().unwrap();
    assert_eq!(
        files.unwrap(),
        Some(vec![
            PathBuf::from("/home/ann/a b.txt"),
            PathBuf::from("/tmp/c")
        ])
    );
    assert!(got.contains(&atoms.XdndStatus), "each position is answered");
    drag.end_drag().unwrap();

    // The release lands on the drop window, which takes nothing and comes down.
    source.send(
        drag.shared.window,
        atoms.XdndDrop,
        [source.window, 0, 0, 0, 0],
    );
    let got = source.drag_finished(Instant::now() + Duration::from_millis(500));
    assert!(got, "the drop is finished, with nothing accepted");
}

#[test]
#[ignore = "needs Xvfb"]
fn a_drag_of_no_files_counts_as_none() {
    let x = Xvfb::start();
    let source = Source::new(&x.display);
    let text = source
        .conn
        .intern_atom(false, b"text/plain")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    let mut drag = X11DragDrop::connect(Some(&x.display)).unwrap();
    let looking = thread::spawn(move || drag.dragged_files());
    source.drag(
        [text, 0, 0],
        b"",
        Instant::now() + Duration::from_millis(400),
    );
    assert_eq!(looking.join().unwrap().unwrap(), None);
}

impl Source {
    /// Waits for `XdndFinished` that accepted nothing.
    fn drag_finished(&self, until: Instant) -> bool {
        while Instant::now() < until {
            match self.conn.poll_for_event().unwrap() {
                Some(Event::ClientMessage(message)) if message.type_ == self.atoms.XdndFinished => {
                    return message.data.as_data32()[1] & 1 == 0;
                }
                Some(_) => {}
                None => thread::sleep(Duration::from_millis(5)),
            }
        }
        false
    }
}
