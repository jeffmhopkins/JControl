//! The input wiring (M2-7): runs `jc-core`'s input forwarding on this OS's backend
//! ([`crate::platform`]) and the peer sessions, and keeps every PC's monitors in the layout.
//!
//! - **Forwarding.** [`start`] hands the capture and injector to
//!   [`jc_core::session::input::spawn`], which sends input on each peer's control stream.
//!   [`InputWire::event`] passes it every session event that concerns input: a session
//!   opening or closing, a pairing deleted, an input message.
//! - **File drag.** Given this OS's drag reader, the forwarding runs `jc-core`'s file drag
//!   beside the crossing, and hands the files dropped on a peer to the transfer wiring
//!   ([`crate::wire::transfer`], M4-4).
//! - **Monitors.** This PC's monitor list goes to each peer when its session opens, and to
//!   every connected peer when the display settings change. A peer's list replaces its last
//!   one, once it is [checked](crate::wire::layout::checked). A deleted pairing takes its PC
//!   out of the layout; a session that closes keeps its monitors, so the layout doesn't shift
//!   while it reconnects.
//! - **Layout.** The monitor task keeps the [`LayoutBook`] (M2-9,
//!   [`crate::wire::layout`]): it sends this PC's arrangement to each peer when its session
//!   opens, takes a newer one from a peer and passes it on, and takes the user's drops from
//!   the Layout page ([`InputWire::edit_layout`]). Each new layout goes to the forwarding,
//!   the settings file and the page. Every PC builds it the same way from the same
//!   arrangement and lists, so the edge one PC crosses at is the one the other comes back
//!   across.
//! - **Command and Ctrl** (M10-6). Each paired PC's switch is read from the settings as the
//!   forwarding starts: a PC whose switch is off gets this PC's keys as typed, even when one
//!   of the two is a Mac ([`jc_core::crossing::swap`]).
//! - **Pause** (M7-9, M7-10). [`InputWire::set_paused`] pauses the crossing
//!   ([`jc_core::crossing::Crossing::set_paused`]): the pointer comes home from a peer, or a
//!   peer's pointer here goes home, with every key and button held released (R-INPUT-001);
//!   nothing crosses out at an edge; and every peer is told, so none hands this PC its
//!   pointer until it resumes.

use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use jc_core::drag::Dropped;
use jc_core::layout::Layout;
use jc_core::msg::{Arrangement, Message, Monitors};
use jc_core::platform::{
    CapturedEvent, Displays, DisplaysChanged, DragDrop, InputCapture, InputInject, PlatformError,
    Sink, sink,
};
use jc_core::session::input::{self, CAPTURE_CAPACITY, InputForwarding, InputHandle, InputLink};
use jc_core::session::{Event, Peers};
use jc_core::settings::Fingerprint;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;

use crate::wire::layout::{ArrangementLink, LayoutBook, LayoutStore, LayoutView, LayoutWiring};

/// How many display changes may wait before more are dropped; one is enough to re-read.
const DISPLAY_CHANGES: usize = 8;

/// How long stopping waits for the forwarding to tell the peers the pointer came home.
const STOP_WAIT: Duration = Duration::from_secs(2);

/// Where the monitor lists go: the control stream of a peer's session.
pub(crate) trait MonitorLink: Send + Sync + 'static {
    /// Sends this PC's `monitors` to `to`. A peer without a session drops them: it gets them
    /// again when its session opens.
    fn send_monitors(&self, to: Fingerprint, monitors: Monitors)
    -> impl Future<Output = ()> + Send;
}

impl MonitorLink for Peers {
    async fn send_monitors(&self, to: Fingerprint, monitors: Monitors) {
        if let Some(connection) = self.connection(&to) {
            // A failed send is a session ending; its Disconnected event follows.
            let _ = connection.send(&Message::Monitors(monitors)).await;
        }
    }
}

/// What the monitor task is told.
#[derive(Debug)]
enum Note {
    Connected(Fingerprint),
    Disconnected(Fingerprint),
    Unpaired(Fingerprint),
    Monitors {
        from: Fingerprint,
        monitors: Monitors,
    },
    Arrangement {
        from: Fingerprint,
        arrangement: Arrangement,
    },
    Edited(Layout),
}

/// The running input wiring. Dropping it without [`InputWire::stop`] stops the forwarding
/// without waiting for the peers to be told.
#[derive(Debug)]
pub(crate) struct InputWire {
    handle: InputHandle,
    notes: UnboundedSender<Note>,
    forwarding: JoinHandle<()>,
    monitors: JoinHandle<()>,
}

impl InputWire {
    /// Passes on a session event. Input, sessions opening and closing and deleted pairings
    /// go to the forwarding; monitor lists and sessions to the monitor task.
    pub(crate) fn event(&self, event: &Event) {
        self.handle.event(event);
        let note = match event {
            Event::Connected { peer, .. } => Note::Connected(*peer),
            Event::Disconnected(peer) => Note::Disconnected(*peer),
            Event::Unpaired(peer) => Note::Unpaired(*peer),
            Event::Received {
                from,
                message: Message::Monitors(monitors),
            } => Note::Monitors {
                from: *from,
                monitors: monitors.clone(),
            },
            Event::Received {
                from,
                message: Message::Arrangement(arrangement),
            } => Note::Arrangement {
                from: *from,
                arrangement: arrangement.clone(),
            },
            _ => return,
        };
        // A stopped task has nothing left to do with it.
        let _ = self.notes.send(note);
    }

    /// Turns `peer`'s Command and Ctrl switch on or off in the forwarding (M10-13).
    pub(crate) fn set_command_ctrl_swap(&self, peer: Fingerprint, on: bool) {
        self.handle.set_command_ctrl_swap(peer, on);
    }

    /// Takes the layout the user changed on the Layout page: it is saved and shared with the
    /// paired PCs.
    pub(crate) fn edit_layout(&self, layout: Layout) {
        // A stopped task has nothing left to do with it.
        let _ = self.notes.send(Note::Edited(layout));
    }

    /// Pauses sharing, or resumes it ([module docs](self)). Pausing a paused wiring, or
    /// resuming a running one, does nothing.
    pub(crate) fn set_paused(&self, paused: bool) {
        self.handle.set_paused(paused);
    }

    /// Takes the pointer home, tells the peers, stops the capture and waits, for at most
    /// [`STOP_WAIT`], until that is done. Call it before closing the sessions.
    pub(crate) async fn stop(self) {
        self.handle.stop();
        self.monitors.abort();
        let mut forwarding = self.forwarding;
        if tokio::time::timeout(STOP_WAIT, &mut forwarding)
            .await
            .is_err()
        {
            forwarding.abort();
        }
    }
}

/// The file drag the forwarding runs: this OS's drag reader, and where the dropped files go.
pub(crate) type DragWire = (Box<dyn DragDrop>, UnboundedSender<Dropped>);

/// Starts input sharing on this OS's backend and `peers`, sending through `link` (the
/// peers' sessions, as the clipboard wiring watches them), with `drag` if this desktop can
/// read one, and the layout shown through `view`, or says why it is off. Pairing runs either
/// way.
pub(crate) fn start_os<L>(
    peers: &Peers,
    link: L,
    drag: Option<DragWire>,
    view: LayoutView,
) -> Option<InputWire>
where
    L: InputLink + MonitorLink + Clone,
{
    let backend = match crate::platform::input() {
        Ok(backend) => backend,
        Err(e) => {
            eprintln!("jcontrol: input sharing is off: {e}");
            return None;
        }
    };
    match start(
        peers.fingerprint(),
        backend.capture,
        backend.inject,
        backend.displays,
        link,
        drag,
        LayoutWiring {
            link: peers.clone(),
            store: Arc::clone(peers.store()),
            view,
        },
    ) {
        Ok(wire) => {
            // Before any session event reaches the forwarding, so no key goes out swapped to
            // a PC whose switch is off.
            for pc in jc_core::pairing::PairingStore::paired(peers.store()) {
                if !pc.swap_command_ctrl {
                    wire.handle.set_command_ctrl_swap(pc.fingerprint, false);
                }
            }
            Some(wire)
        }
        Err(e) => {
            eprintln!("jcontrol: input sharing is off: {e}");
            None
        }
    }
}

/// Starts the forwarding of the PC `me` on `capture` and `inject`, with the file `drag` if
/// given, and the monitor task on `displays`, sending through `link`, with the `layout`
/// wiring. Must be called inside a tokio runtime.
///
/// # Errors
///
/// When the monitors can't be watched or capture can't start: [`InputCapture::start`],
/// [`Displays::watch`].
pub(crate) fn start<C, I, D, L, A, S>(
    me: Fingerprint,
    capture: C,
    inject: I,
    mut displays: D,
    link: L,
    drag: Option<DragWire>,
    layout: LayoutWiring<A, S>,
) -> Result<InputWire, PlatformError>
where
    C: InputCapture + 'static,
    I: InputInject + 'static,
    D: Displays + 'static,
    L: InputLink + MonitorLink + Clone,
    A: ArrangementLink,
    S: LayoutStore,
{
    let (changes, changed) = sink(DISPLAY_CHANGES);
    displays.watch(changes)?;
    let local = displays.monitors().unwrap_or_else(|e| {
        eprintln!("jcontrol: this PC's monitors couldn't be read: {e}");
        Monitors(Vec::new())
    });
    let book = LayoutBook::new(me, local, &layout.store.layout());
    let capture = UserWatched { inner: capture };
    let mut forwarding = InputForwarding::new(me, book.layout().clone(), capture, inject);
    if let Some((platform, drops)) = drag {
        forwarding = forwarding.with_drag(platform, drops);
    }
    let (handle, task) = input::spawn(forwarding, link.clone())?;
    // The capture's own state, returned when it stops, is dropped on the runtime: on Windows
    // that puts back any Mouse Keys change the injector made.
    let forwarding = tokio::spawn(async move {
        let _ = task.await;
    });
    let (notes, notes_rx) = mpsc::unbounded_channel();
    let (local_tx, local_rx) = mpsc::unbounded_channel();
    // The display watcher hands changes on a std channel, which only a blocking receive can
    // wait on, so it gets a thread. It ends once the watcher or the monitor task is gone.
    std::thread::Builder::new()
        .name(String::from("jc-displays-relay"))
        .spawn(move || {
            while let Ok(DisplaysChanged) = changed.recv() {
                if local_tx.send(()).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| PlatformError::Os {
            op: "spawn the display relay thread",
            message: e.to_string(),
        })?;
    let task = MonitorTask {
        me,
        book,
        displays,
        handle: handle.clone(),
        link,
        arrangements: layout.link,
        store: layout.store,
        view: layout.view,
        connected: HashSet::new(),
    };
    // The layout as it starts: saved, since the monitors may have changed while JControl was
    // off, and shown.
    task.store.save_layout(task.book.layout());
    crate::platform::layout_changed(&task.me, task.book.layout());
    task.show();
    let monitors = tokio::spawn(task.run(notes_rx, local_rx));
    Ok(InputWire {
        handle,
        notes,
        forwarding,
        monitors,
    })
}

/// A capture whose every event is first shown to the agent wiring, so the user's own input
/// ends an agent's control (M9-6), then passed on to the crossing unchanged.
struct UserWatched<C> {
    inner: C,
}

impl<C: InputCapture> InputCapture for UserWatched<C> {
    fn start(&mut self, to: Sink<CapturedEvent>) -> Result<(), PlatformError> {
        // The capture thread hands its events to a sink of its own, which never waits
        // (R-INPUT-002); this relay thread passes them on. It ends once the capture drops its
        // sink.
        let (relay, events) = sink(CAPTURE_CAPACITY);
        std::thread::Builder::new()
            .name(String::from("jc-capture-relay"))
            .spawn(move || {
                while let Ok(event) = events.recv() {
                    // M9-6: the user's own input ends an agent's control; this never waits.
                    crate::wire::agents::user_input(&event);
                    // A full forwarding queue drops it, as the capture's own sink would.
                    to.push(event);
                }
            })
            .map_err(|e| PlatformError::Os {
                op: "spawn the capture relay thread",
                message: e.to_string(),
            })?;
        self.inner.start(relay)
    }

    fn set_swallow(&mut self, swallow: bool) -> Result<(), PlatformError> {
        self.inner.set_swallow(swallow)
    }

    fn set_pointer_hidden(&mut self, hidden: bool) -> Result<(), PlatformError> {
        self.inner.set_pointer_hidden(hidden)
    }

    fn stop(&mut self) -> Result<(), PlatformError> {
        self.inner.stop()
    }
}

/// Keeps the monitor lists and the arrangement: sends this PC's, takes the peers', and hands
/// each new layout to the forwarding, the settings file and the Layout page.
struct MonitorTask<D, L, A, S> {
    me: Fingerprint,
    book: LayoutBook,
    displays: D,
    handle: InputHandle,
    link: L,
    arrangements: A,
    store: S,
    view: LayoutView,
    connected: HashSet<Fingerprint>,
}

impl<D: Displays, L: MonitorLink, A: ArrangementLink, S: LayoutStore> MonitorTask<D, L, A, S> {
    async fn run(mut self, mut notes: UnboundedReceiver<Note>, mut local: UnboundedReceiver<()>) {
        loop {
            tokio::select! {
                note = notes.recv() => match note {
                    None => break,
                    Some(note) => self.note(note).await,
                },
                Some(()) = local.recv() => self.displays_changed().await,
            }
        }
    }

    async fn note(&mut self, note: Note) {
        match note {
            Note::Connected(peer) => {
                self.connected.insert(peer);
                self.link.send_monitors(peer, self.book.local()).await;
                if let Some(arrangement) = self.book.arrangement() {
                    self.arrangements.send_arrangement(peer, arrangement).await;
                }
                self.show();
            }
            Note::Disconnected(peer) => {
                self.connected.remove(&peer);
                self.show();
            }
            Note::Unpaired(peer) => {
                self.connected.remove(&peer);
                if self.book.forget(&peer) {
                    self.changed();
                } else {
                    self.show();
                }
            }
            Note::Monitors { from, monitors } => {
                // Only a paired PC's session carries a message here (R-NET-003); this PC's
                // own fingerprint never comes from one.
                if from != self.me && self.book.set(from, monitors) {
                    self.changed();
                }
            }
            Note::Arrangement { from, arrangement } => {
                if from == self.me {
                    return;
                }
                let paired = self.store.paired();
                if !self
                    .book
                    .adopt(arrangement, |pc: &Fingerprint| paired.contains_key(pc))
                {
                    return;
                }
                self.changed();
                // Passed on, so a PC that this one's peer isn't connected to gets it too.
                self.share(Some(from)).await;
            }
            Note::Edited(layout) => {
                if self.book.edit(&layout).is_some() {
                    self.changed();
                    self.share(None).await;
                } else {
                    // The page keeps the drop it drew; put it back to the layout as it is.
                    self.show();
                }
            }
        }
    }

    /// Hands the new layout to the forwarding and the backend, saves it and shows it.
    fn changed(&self) {
        self.handle.set_layout(self.book.layout().clone());
        crate::platform::layout_changed(&self.me, self.book.layout());
        self.store.save_layout(self.book.layout());
        self.show();
    }

    /// Shows the layout on the Layout page.
    fn show(&self) {
        let pcs = self
            .book
            .view(&self.store.name(), &self.store.paired(), &self.connected);
        (self.view)(self.book.layout().clone(), pcs);
    }

    /// Sends the arrangement to every connected peer but `except`.
    async fn share(&mut self, except: Option<Fingerprint>) {
        let Some(arrangement) = self.book.arrangement() else {
            return;
        };
        for peer in &self.connected {
            if Some(*peer) != except {
                self.arrangements
                    .send_arrangement(*peer, arrangement.clone())
                    .await;
            }
        }
    }

    async fn displays_changed(&mut self) {
        let monitors = match self.displays.monitors() {
            Ok(monitors) => monitors,
            Err(e) => {
                eprintln!("jcontrol: this PC's monitors couldn't be read: {e}");
                return;
            }
        };
        if !self.book.set(self.me, monitors) {
            return;
        }
        self.changed();
        let local = self.book.local();
        for peer in self.connected.clone() {
            self.link.send_monitors(peer, local.clone()).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::net::{Ipv4Addr, SocketAddr};
    use std::sync::Mutex;

    use jc_core::layout::Offset;
    use jc_core::msg::{Input, KeyEvent, Monitor, Orientation, Position, Press, ScanCode};
    use jc_core::platform::CapturedEvent;
    use jc_core::platform::fake::{FakeCapture, FakeDisplays, FakeInject, Injected};

    use super::*;

    /// Turns a hang into a failure; nothing waits this long when the code is right.
    const GUARD: Duration = Duration::from_secs(20);

    fn fp(byte: u8) -> Fingerprint {
        Fingerprint([byte; 32])
    }

    fn monitor(name: &str, x: i32, y: i32, width: u32, height: u32) -> Monitor {
        Monitor {
            name: name.to_owned(),
            origin: Position { x, y },
            width,
            height,
            orientation: if height > width {
                Orientation::Portrait
            } else {
                Orientation::Landscape
            },
            primary: x == 0 && y == 0,
            scale_percent: 100,
        }
    }

    fn one(width: u32, height: u32) -> Monitors {
        Monitors(vec![monitor("main", 0, 0, width, height)])
    }

    /// An in-memory network: every message sent, with who sent it and to whom.
    #[derive(Clone)]
    struct Wire {
        from: Fingerprint,
        sent: UnboundedSender<(Fingerprint, Fingerprint, Message)>,
    }

    impl InputLink for Wire {
        async fn send(&self, to: Fingerprint, input: Input) {
            let _ = self.sent.send((self.from, to, Message::Input(input)));
        }
    }

    impl MonitorLink for Wire {
        async fn send_monitors(&self, to: Fingerprint, monitors: Monitors) {
            let _ = self.sent.send((self.from, to, Message::Monitors(monitors)));
        }
    }

    impl ArrangementLink for Wire {
        async fn send_arrangement(&self, to: Fingerprint, arrangement: Arrangement) {
            let _ = self
                .sent
                .send((self.from, to, Message::Arrangement(arrangement)));
        }
    }

    /// The settings in memory: the saved layout, and every other test PC paired.
    #[derive(Clone)]
    struct Shelf {
        me: Fingerprint,
        saved: Arc<Mutex<Layout>>,
    }

    impl LayoutStore for Shelf {
        fn layout(&self) -> Layout {
            self.saved.lock().expect("unpoisoned").clone()
        }

        fn save_layout(&self, layout: &Layout) {
            *self.saved.lock().expect("unpoisoned") = layout.clone();
        }

        fn name(&self) -> String {
            format!("PC {}", self.me.0[0])
        }

        fn paired(&self) -> HashMap<Fingerprint, String> {
            (1..=9)
                .map(fp)
                .filter(|pc| *pc != self.me)
                .map(|pc| (pc, format!("PC {}", pc.0[0])))
                .collect()
        }
    }

    struct Pc {
        me: Fingerprint,
        wire: InputWire,
        capture: FakeCapture,
        inject: FakeInject,
        displays: FakeDisplays,
        saved: Arc<Mutex<Layout>>,
        shown: Arc<Mutex<Option<Layout>>>,
    }

    impl Pc {
        fn saved(&self) -> Layout {
            self.saved.lock().expect("unpoisoned").clone()
        }

        fn shown(&self) -> Option<Layout> {
            self.shown.lock().expect("unpoisoned").clone()
        }
    }

    fn pc(
        me: Fingerprint,
        monitors: Monitors,
        net: &UnboundedSender<(Fingerprint, Fingerprint, Message)>,
    ) -> Pc {
        pc_with(me, monitors, net, Layout::new())
    }

    fn pc_with(
        me: Fingerprint,
        monitors: Monitors,
        net: &UnboundedSender<(Fingerprint, Fingerprint, Message)>,
        saved: Layout,
    ) -> Pc {
        let saved = Arc::new(Mutex::new(saved));
        let shown = Arc::new(Mutex::new(None));
        let view: LayoutView = {
            let shown = Arc::clone(&shown);
            Box::new(move |layout, _pcs| {
                *shown.lock().expect("unpoisoned") = Some(layout);
            })
        };
        let (capture, inject, displays) = (
            FakeCapture::default(),
            FakeInject::default(),
            FakeDisplays::default(),
        );
        displays.set_monitors(monitors);
        let wire = start(
            me,
            capture.clone(),
            inject.clone(),
            displays.clone(),
            Wire {
                from: me,
                sent: net.clone(),
            },
            None,
            LayoutWiring {
                link: Wire {
                    from: me,
                    sent: net.clone(),
                },
                store: Shelf {
                    me,
                    saved: Arc::clone(&saved),
                },
                view,
            },
        )
        .expect("starts");
        Pc {
            me,
            wire,
            capture,
            inject,
            displays,
            saved,
            shown,
        }
    }

    fn connected(peer: Fingerprint) -> Event {
        Event::Connected {
            peer,
            address: SocketAddr::from((Ipv4Addr::LOCALHOST, 1)),
            platform: jc_core::msg::Platform::ours(),
        }
    }

    /// Delivers what is sent, as each PC's sessions would, until `done` holds.
    async fn deliver_until(
        pcs: &[&Pc],
        net: &mut UnboundedReceiver<(Fingerprint, Fingerprint, Message)>,
        log: &mut Vec<(Fingerprint, Message)>,
        mut done: impl FnMut(&[(Fingerprint, Message)]) -> bool,
    ) {
        tokio::time::timeout(GUARD, async {
            while !done(log) {
                // Nothing in flight may still be a step under way: look again shortly.
                let Ok(next) = tokio::time::timeout(Duration::from_millis(10), net.recv()).await
                else {
                    continue;
                };
                let (from, to, message) = next.expect("the network stays up");
                log.push((to, message.clone()));
                if let Some(target) = pcs.iter().find(|p| p.me == to) {
                    target.wire.event(&Event::Received { from, message });
                }
            }
        })
        .await
        .expect("delivered in time");
    }

    /// Whether `to` was made active.
    fn entered(log: &[(Fingerprint, Message)], to: Fingerprint) -> usize {
        log.iter()
            .filter(|(t, m)| {
                *t == to && matches!(m, Message::Input(Input::Active(a)) if a.pc == to)
            })
            .count()
    }

    fn crossed(log: &[(Fingerprint, Message)], to: Fingerprint) -> bool {
        entered(log, to) > 0
    }

    fn monitors_to(log: &[(Fingerprint, Message)], to: Fingerprint) -> usize {
        log.iter()
            .filter(|(t, m)| *t == to && matches!(m, Message::Monitors(_)))
            .count()
    }

    #[tokio::test]
    async fn monitors_are_swapped_and_the_pointer_crosses_live() {
        let (sent, mut net) = mpsc::unbounded_channel();
        let (low, high) = (fp(1), fp(2));
        let a = pc(low, one(1920, 1080), &sent);
        let b = pc(high, one(2560, 1440), &sent);
        let mut log = Vec::new();

        // The sessions open: each sends the other its monitors.
        a.wire.event(&connected(high));
        b.wire.event(&connected(low));
        deliver_until(&[&a, &b], &mut net, &mut log, |log| {
            monitors_to(log, low) == 1 && monitors_to(log, high) == 1
        })
        .await;

        // A sits left of B, as on both PCs: its pointer pushed off its right edge enters B.
        // The layout reaches the forwarding through its own queue, so push until it has.
        deliver_until(&[&a, &b], &mut net, &mut log, |log| {
            if !crossed(log, high) {
                a.capture
                    .emit(CapturedEvent::PointerAt(Position { x: 1900, y: 500 }));
                a.capture
                    .emit(CapturedEvent::PointerAt(Position { x: 1930, y: 500 }));
            }
            crossed(log, high)
        })
        .await;
        // B keeps the pointer shown while A controls it, wherever A's mouse is plugged in.
        tokio::time::timeout(GUARD, async {
            while !b.inject.take().contains(&Injected::PointerShown(true)) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("B shows the pointer");
        assert!(a.capture.is_swallowing());

        a.wire.stop().await;
        b.wire.stop().await;
    }

    #[tokio::test]
    async fn a_display_change_reaches_every_connected_peer() {
        let (sent, mut net) = mpsc::unbounded_channel();
        let (me, peer) = (fp(1), fp(2));
        let a = pc(me, one(1920, 1080), &sent);
        let mut log = Vec::new();
        a.wire.event(&connected(peer));
        deliver_until(&[&a], &mut net, &mut log, |log| monitors_to(log, peer) == 1).await;

        let turned = one(1080, 1920);
        a.displays.set_monitors(turned.clone());
        deliver_until(&[&a], &mut net, &mut log, |log| monitors_to(log, peer) == 2).await;
        assert_eq!(log.last().map(|(_, m)| m), Some(&Message::Monitors(turned)));

        // A change while the session is closed reaches the peer once it opens again, as the
        // list it gets last, whichever of the two the task sees first.
        a.wire.event(&Event::Disconnected(peer));
        a.displays.set_monitors(one(1920, 1080));
        a.wire.event(&connected(peer));
        let back = Message::Monitors(one(1920, 1080));
        deliver_until(&[&a], &mut net, &mut log, |log| {
            log.last().map(|(_, m)| m) == Some(&back)
        })
        .await;
        a.wire.stop().await;
    }

    #[tokio::test]
    async fn stopping_takes_the_pointer_home_and_tells_the_peer() {
        let (sent, mut net) = mpsc::unbounded_channel();
        let (low, high) = (fp(1), fp(2));
        let a = pc(low, one(1920, 1080), &sent);
        let b = pc(high, one(1920, 1080), &sent);
        let mut log = Vec::new();
        a.wire.event(&connected(high));
        b.wire.event(&connected(low));
        deliver_until(&[&a, &b], &mut net, &mut log, |log| {
            if monitors_to(log, low) == 1 && monitors_to(log, high) == 1 && !crossed(log, high) {
                a.capture
                    .emit(CapturedEvent::PointerAt(Position { x: 1900, y: 500 }));
                a.capture
                    .emit(CapturedEvent::PointerAt(Position { x: 1930, y: 500 }));
            }
            crossed(log, high)
        })
        .await;

        // A key held on A is down on B.
        let down = KeyEvent {
            key: ScanCode(0x2A),
            press: Press::Down,
        };
        a.capture.emit(CapturedEvent::Key(down));
        deliver_until(&[&a, &b], &mut net, &mut log, |log| {
            log.iter()
                .any(|(t, m)| *t == high && *m == Message::Input(Input::Key(down)))
        })
        .await;

        let capture = a.capture.clone();
        a.wire.stop().await;
        assert!(!capture.is_running(), "capture stopped");
        assert!(
            !capture.is_pointer_hidden(),
            "the local pointer shows again"
        );
        // B is told to let it go.
        let up = Message::Input(Input::Key(KeyEvent {
            press: Press::Up,
            ..down
        }));
        deliver_until(&[&b], &mut net, &mut log, |log| {
            log.iter().any(|(t, m)| *t == high && *m == up)
        })
        .await;
        b.wire.stop().await;
    }

    /// M7-9: pausing while the pointer is on the peer brings it home, shown, with the peer
    /// told and everything it held released; while paused, pushing at the edge crosses
    /// nothing; resuming crosses again.
    #[tokio::test]
    async fn pausing_while_away_brings_the_pointer_home_and_keeps_it() {
        let (sent, mut net) = mpsc::unbounded_channel();
        let (low, high) = (fp(1), fp(2));
        let a = pc(low, one(1920, 1080), &sent);
        let b = pc(high, one(1920, 1080), &sent);
        let mut log = Vec::new();
        a.wire.event(&connected(high));
        b.wire.event(&connected(low));
        deliver_until(&[&a, &b], &mut net, &mut log, |log| {
            monitors_to(log, low) == 1 && monitors_to(log, high) == 1
        })
        .await;
        let (edge, past) = (Position { x: 1900, y: 500 }, Position { x: 1930, y: 500 });
        cross_until_entered(&[&a, &b], &mut net, &mut log, (&a, high), (edge, past)).await;
        assert!(a.capture.is_pointer_hidden(), "hidden on A while away");

        // A key held on A goes down on B.
        let down = KeyEvent {
            key: ScanCode(0x1E),
            press: Press::Down,
        };
        a.capture.emit(CapturedEvent::Key(down));
        tokio::time::timeout(GUARD, async {
            loop {
                if b.inject.take().contains(&Injected::Key(down)) {
                    break;
                }
                let Ok(Some((from, to, message))) =
                    tokio::time::timeout(Duration::from_millis(10), net.recv()).await
                else {
                    continue;
                };
                log.push((to, message.clone()));
                if to == high {
                    b.wire.event(&Event::Received { from, message });
                }
            }
        })
        .await
        .expect("B presses the key");

        a.wire.set_paused(true);
        let told = |log: &[(Fingerprint, Message)]| {
            log.iter()
                .any(|(t, m)| *t == high && *m == Message::Input(Input::Paused(true)))
        };
        deliver_until(&[&a, &b], &mut net, &mut log, told).await;
        tokio::time::timeout(GUARD, async {
            while a.capture.is_pointer_hidden() || a.capture.is_swallowing() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("A shows its pointer and gives input back");
        // B released the key A held there (R-INPUT-001).
        tokio::time::timeout(GUARD, async {
            let up = Injected::Key(KeyEvent {
                press: Press::Up,
                ..down
            });
            while !b.inject.take().contains(&up) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("B releases what A held");

        // Paused, pushing at the edge goes nowhere.
        let entered = |log: &[(Fingerprint, Message)]| entered(log, high);
        for _ in 0..20 {
            a.capture.emit(CapturedEvent::PointerAt(edge));
            a.capture.emit(CapturedEvent::PointerAt(past));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        while let Ok((_, to, message)) = net.try_recv() {
            log.push((to, message));
        }
        assert_eq!(entered(&log), 1, "no crossing while paused");
        assert!(!a.capture.is_pointer_hidden());
        assert!(!a.capture.is_swallowing());

        // Resumed, it crosses again.
        a.wire.set_paused(false);
        deliver_until(&[&a, &b], &mut net, &mut log, |log| {
            if entered(log) < 2 {
                a.capture.emit(CapturedEvent::PointerAt(edge));
                a.capture.emit(CapturedEvent::PointerAt(past));
            }
            entered(log) == 2
        })
        .await;
        a.wire.stop().await;
        b.wire.stop().await;
    }

    /// M7-9: pausing A while B's pointer is on A, as when the user reaches A's tray with B's
    /// mouse, sends B's pointer home, shown on B.
    #[tokio::test]
    async fn pausing_while_controlled_sends_the_peers_pointer_home() {
        let (sent, mut net) = mpsc::unbounded_channel();
        let (low, high) = (fp(1), fp(2));
        let a = pc(low, one(1920, 1080), &sent);
        let b = pc(high, one(1920, 1080), &sent);
        let mut log = Vec::new();
        a.wire.event(&connected(high));
        b.wire.event(&connected(low));
        deliver_until(&[&a, &b], &mut net, &mut log, |log| {
            monitors_to(log, low) == 1 && monitors_to(log, high) == 1
        })
        .await;
        // B sits right of A: B's pointer pushed off its left edge enters A.
        cross_until_entered(
            &[&a, &b],
            &mut net,
            &mut log,
            (&b, low),
            (Position { x: 20, y: 500 }, Position { x: -10, y: 500 }),
        )
        .await;
        assert!(b.capture.is_pointer_hidden(), "hidden on B while on A");

        a.wire.set_paused(true);
        deliver_until(&[&a, &b], &mut net, &mut log, |log| {
            log.iter()
                .any(|(t, m)| *t == high && *m == Message::Input(Input::Leave))
        })
        .await;
        tokio::time::timeout(GUARD, async {
            while b.capture.is_pointer_hidden() || b.capture.is_swallowing() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("B's pointer is home and shown");
        assert!(!a.capture.is_pointer_hidden());
        a.wire.stop().await;
        b.wire.stop().await;
    }

    /// M7-10: B pausing tells A, whose pointer then stops at the edge it shares with B,
    /// shown, until B resumes.
    #[tokio::test]
    async fn a_peers_pause_closes_its_edge_until_it_resumes() {
        let (sent, mut net) = mpsc::unbounded_channel();
        let (low, high) = (fp(1), fp(2));
        let a = pc(low, one(1920, 1080), &sent);
        let b = pc(high, one(1920, 1080), &sent);
        let mut log = Vec::new();
        a.wire.event(&connected(high));
        b.wire.event(&connected(low));
        deliver_until(&[&a, &b], &mut net, &mut log, |log| {
            monitors_to(log, low) == 1 && monitors_to(log, high) == 1
        })
        .await;
        b.wire.set_paused(true);
        deliver_until(&[&a, &b], &mut net, &mut log, |log| {
            log.iter()
                .any(|(t, m)| *t == low && *m == Message::Input(Input::Paused(true)))
        })
        .await;
        let (edge, past) = (Position { x: 1900, y: 500 }, Position { x: 1930, y: 500 });
        for _ in 0..20 {
            a.capture.emit(CapturedEvent::PointerAt(edge));
            a.capture.emit(CapturedEvent::PointerAt(past));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        while let Ok((_, to, message)) = net.try_recv() {
            log.push((to, message));
        }
        assert!(!crossed(&log, high), "nothing crosses onto a paused PC");
        assert!(!a.capture.is_pointer_hidden());
        assert!(!a.capture.is_swallowing());

        b.wire.set_paused(false);
        cross_until_entered(&[&a, &b], &mut net, &mut log, (&a, high), (edge, past)).await;
        a.wire.stop().await;
        b.wire.stop().await;
    }

    /// Pushes A's pointer off `toward` from `at` until it enters B.
    async fn cross_until_entered(
        pcs: &[&Pc],
        net: &mut UnboundedReceiver<(Fingerprint, Fingerprint, Message)>,
        log: &mut Vec<(Fingerprint, Message)>,
        (from, to): (&Pc, Fingerprint),
        (at, past): (Position, Position),
    ) {
        deliver_until(pcs, net, log, |log| {
            if !crossed(log, to) {
                from.capture.emit(CapturedEvent::PointerAt(at));
                from.capture.emit(CapturedEvent::PointerAt(past));
            }
            crossed(log, to)
        })
        .await;
    }

    #[tokio::test]
    async fn an_edit_on_one_pc_is_saved_shared_and_crossed_on_both() {
        let (sent, mut net) = mpsc::unbounded_channel();
        let (low, high) = (fp(1), fp(2));
        let a = pc(low, one(1920, 1080), &sent);
        let b = pc(high, one(1920, 1080), &sent);
        let mut log = Vec::new();
        a.wire.event(&connected(high));
        b.wire.event(&connected(low));
        deliver_until(&[&a, &b], &mut net, &mut log, |log| {
            monitors_to(log, low) == 1 && monitors_to(log, high) == 1
        })
        .await;
        // Shown on the page, by fingerprint until the user moves a PC.
        tokio::time::timeout(GUARD, async {
            while a.shown().is_none_or(|l| l.pcs().len() < 2) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("A shows both PCs");

        // On A, the user drags B above A.
        let mut edited = a.shown().expect("shown");
        edited
            .move_pc(&high, Offset { x: 0, y: -1080 })
            .expect("moves");
        a.wire.edit_layout(edited);
        deliver_until(&[&a, &b], &mut net, &mut log, |_| {
            b.saved().revision().is_some()
        })
        .await;
        let on_a = a.saved();
        assert_eq!(
            on_a.pc(&high).map(|p| p.offset()),
            Some(Offset { x: 0, y: -1080 })
        );
        assert_eq!(b.saved(), on_a, "both PCs keep the same layout");
        assert_eq!(b.shown(), Some(on_a));

        // A's pointer pushed off its top edge enters B.
        cross_until_entered(
            &[&a, &b],
            &mut net,
            &mut log,
            (&a, high),
            (Position { x: 500, y: 20 }, Position { x: 500, y: -10 }),
        )
        .await;
        a.wire.stop().await;
        b.wire.stop().await;
    }

    #[tokio::test]
    async fn a_saved_arrangement_reaches_a_peer_when_they_meet() {
        let (sent, mut net) = mpsc::unbounded_channel();
        let (low, high) = (fp(1), fp(2));
        // A was arranged with B on its left before a restart; B lost its settings.
        let saved = Layout::arranged(
            Some(jc_core::msg::Revision {
                number: 3,
                editor: low.0,
            }),
            &[(low, Offset::default()), (high, Offset { x: -1920, y: 0 })],
            [(low, one(1920, 1080)), (high, one(1920, 1080))],
        );
        let a = pc_with(low, one(1920, 1080), &sent, saved.clone());
        let b = pc(high, one(1920, 1080), &sent);
        assert_eq!(a.saved(), saved, "the restart kept it");
        let mut log = Vec::new();
        a.wire.event(&connected(high));
        b.wire.event(&connected(low));
        deliver_until(&[&a, &b], &mut net, &mut log, |_| b.saved() == saved).await;
        cross_until_entered(
            &[&a, &b],
            &mut net,
            &mut log,
            (&a, high),
            (Position { x: 20, y: 500 }, Position { x: -10, y: 500 }),
        )
        .await;
        a.wire.stop().await;
        b.wire.stop().await;
    }
}
