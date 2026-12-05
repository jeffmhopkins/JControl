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
//!   one, once it is [checked](checked): at most [`MAX_MONITORS`], each with a usable size
//!   and position and a short name. A deleted pairing takes its PC out of the layout; a
//!   session that closes keeps its monitors, so the layout doesn't shift while it reconnects.
//! - **Layout.** Every PC builds the layout the same way from the same lists: the PCs are
//!   placed in fingerprint order, each right of the ones before it and snapped
//!   ([`Layout::set_monitors`]). So two PCs agree on where each other is with nothing more
//!   sent, and the edge one PC crosses at is the one the other comes back across.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::time::Duration;

use jc_core::drag::Dropped;
use jc_core::layout::Layout;
use jc_core::msg::{Message, Monitor, Monitors};
use jc_core::platform::{
    Displays, DisplaysChanged, DragDrop, InputCapture, InputInject, PlatformError, sink,
};
use jc_core::session::input::{self, InputForwarding, InputHandle, InputLink};
use jc_core::session::{Event, Peers};
use jc_core::settings::Fingerprint;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;

/// The most monitors taken from one peer's list; the rest are dropped.
pub(crate) const MAX_MONITORS: usize = 16;

/// The longest side, in pixels, a monitor may have: past any panel sold (16K is 15 360).
pub(crate) const MAX_SIDE: u32 = 32_768;

/// How far from its desktop's origin a monitor may sit, in pixels, either way.
pub(crate) const MAX_ORIGIN: i32 = 1 << 20;

/// The longest monitor name kept, in bytes; a longer one is cut at a character boundary.
pub(crate) const MAX_MONITOR_NAME: usize = 64;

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

/// A peer's monitor list as it may enter the layout: monitors with no size, too large or too
/// far out are dropped, at most [`MAX_MONITORS`] are kept, and long names are cut.
pub(crate) fn checked(monitors: Monitors) -> Monitors {
    let usable = |m: &Monitor| {
        (1..=MAX_SIDE).contains(&m.width)
            && (1..=MAX_SIDE).contains(&m.height)
            && (-MAX_ORIGIN..=MAX_ORIGIN).contains(&m.origin.x)
            && (-MAX_ORIGIN..=MAX_ORIGIN).contains(&m.origin.y)
    };
    Monitors(
        monitors
            .0
            .into_iter()
            .filter(usable)
            .take(MAX_MONITORS)
            .map(|mut m| {
                let mut end = m.name.len().min(MAX_MONITOR_NAME);
                while !m.name.is_char_boundary(end) {
                    end -= 1;
                }
                m.name.truncate(end);
                m
            })
            .collect(),
    )
}

/// Every PC's last monitor list, this PC's included, and the layout built from them.
#[derive(Debug)]
pub(crate) struct MonitorBook {
    me: Fingerprint,
    lists: HashMap<Fingerprint, Monitors>,
}

impl MonitorBook {
    /// The book of the PC `me`, whose own monitors are `local`.
    pub(crate) fn new(me: Fingerprint, local: Monitors) -> Self {
        let mut lists = HashMap::new();
        lists.insert(me, checked(local));
        Self { me, lists }
    }

    /// This PC's own monitors.
    pub(crate) fn local(&self) -> Monitors {
        self.lists
            .get(&self.me)
            .cloned()
            .unwrap_or_else(|| Monitors(Vec::new()))
    }

    /// Records `pc`'s monitors, checked. Returns whether the list changed.
    pub(crate) fn set(&mut self, pc: Fingerprint, monitors: Monitors) -> bool {
        let monitors = checked(monitors);
        if self.lists.get(&pc) == Some(&monitors) {
            return false;
        }
        self.lists.insert(pc, monitors);
        true
    }

    /// Forgets a peer, when its pairing is deleted. Returns whether it was known.
    pub(crate) fn forget(&mut self, pc: &Fingerprint) -> bool {
        *pc != self.me && self.lists.remove(pc).is_some()
    }

    /// The layout: every PC with a monitor, placed in fingerprint order, so every PC that
    /// holds the same lists builds the same layout.
    pub(crate) fn layout(&self) -> Layout {
        let mut pcs: Vec<(&Fingerprint, &Monitors)> = self
            .lists
            .iter()
            .filter(|(_, monitors)| !monitors.0.is_empty())
            .collect();
        pcs.sort_by_key(|pc| pc.0.0);
        let mut layout = Layout::new();
        for (pc, monitors) in pcs {
            layout.set_monitors(pc, monitors.clone());
        }
        layout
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
            _ => return,
        };
        // A stopped task has nothing left to do with it.
        let _ = self.notes.send(note);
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
/// read one, or says why it is off. Pairing runs either way.
pub(crate) fn start_os<L>(peers: &Peers, link: L, drag: Option<DragWire>) -> Option<InputWire>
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
    ) {
        Ok(wire) => Some(wire),
        Err(e) => {
            eprintln!("jcontrol: input sharing is off: {e}");
            None
        }
    }
}

/// Starts the forwarding of the PC `me` on `capture` and `inject`, with the file `drag` if
/// given, and the monitor task on `displays`, sending through `link`. Must be called inside a
/// tokio runtime.
///
/// # Errors
///
/// When the monitors can't be watched or capture can't start: [`InputCapture::start`],
/// [`Displays::watch`].
pub(crate) fn start<C, I, D, L>(
    me: Fingerprint,
    capture: C,
    inject: I,
    mut displays: D,
    link: L,
    drag: Option<DragWire>,
) -> Result<InputWire, PlatformError>
where
    C: InputCapture + 'static,
    I: InputInject + 'static,
    D: Displays + 'static,
    L: InputLink + MonitorLink + Clone,
{
    let (changes, changed) = sink(DISPLAY_CHANGES);
    displays.watch(changes)?;
    let local = displays.monitors().unwrap_or_else(|e| {
        eprintln!("jcontrol: this PC's monitors couldn't be read: {e}");
        Monitors(Vec::new())
    });
    let book = MonitorBook::new(me, local);
    let mut forwarding = InputForwarding::new(me, book.layout(), capture, inject);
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
    let monitors = tokio::spawn(
        MonitorTask {
            book,
            displays,
            handle: handle.clone(),
            link,
            connected: HashSet::new(),
        }
        .run(notes_rx, local_rx),
    );
    Ok(InputWire {
        handle,
        notes,
        forwarding,
        monitors,
    })
}

/// Keeps the monitor lists: sends this PC's, takes the peers', and hands the forwarding each
/// new layout.
struct MonitorTask<D, L> {
    book: MonitorBook,
    displays: D,
    handle: InputHandle,
    link: L,
    connected: HashSet<Fingerprint>,
}

impl<D: Displays, L: MonitorLink> MonitorTask<D, L> {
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
            }
            Note::Disconnected(peer) => {
                self.connected.remove(&peer);
            }
            Note::Unpaired(peer) => {
                self.connected.remove(&peer);
                if self.book.forget(&peer) {
                    self.handle.set_layout(self.book.layout());
                }
            }
            Note::Monitors { from, monitors } => {
                // Only a paired PC's session carries a message here (R-NET-003); this PC's
                // own fingerprint never comes from one.
                if from != self.book.me && self.book.set(from, monitors) {
                    self.handle.set_layout(self.book.layout());
                }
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
        if !self.book.set(self.book.me, monitors) {
            return;
        }
        self.handle.set_layout(self.book.layout());
        let local = self.book.local();
        for peer in self.connected.clone() {
            self.link.send_monitors(peer, local.clone()).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, SocketAddr};

    use jc_core::layout::Offset;
    use jc_core::msg::{Input, Orientation, Position};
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
        }
    }

    fn one(width: u32, height: u32) -> Monitors {
        Monitors(vec![monitor("main", 0, 0, width, height)])
    }

    #[test]
    fn a_peers_list_is_checked_before_it_enters_the_layout() {
        let mut list = vec![
            monitor("ok", 0, 0, 1920, 1080),
            monitor("no width", 1920, 0, 0, 1080),
            monitor("too tall", 1920, 0, 1080, MAX_SIDE + 1),
            monitor("far out", MAX_ORIGIN + 1, 0, 1920, 1080),
            monitor(&"é".repeat(MAX_MONITOR_NAME), -1920, 0, 1920, 1080),
        ];
        list.extend((0..MAX_MONITORS).map(|i| {
            let x = i32::try_from(i).expect("small") * 100 + 4000;
            monitor("extra", x, 0, 100, 100)
        }));
        let checked = checked(Monitors(list));
        assert_eq!(checked.0.len(), MAX_MONITORS);
        assert_eq!(checked.0[0].name, "ok");
        // The two-byte name is cut on a character boundary, at or under the limit.
        assert_eq!(checked.0[1].name, "é".repeat(MAX_MONITOR_NAME / 2));
        assert!(
            checked
                .0
                .iter()
                .all(|m| m.width > 0 && m.height <= MAX_SIDE)
        );
        assert!(checked.0.iter().all(|m| m.origin.x <= MAX_ORIGIN));
    }

    #[test]
    fn both_pcs_build_the_same_layout_whichever_learns_first() {
        // A and B know the same lists; each learned its own first, and the PCs differ in
        // which fingerprint is lower.
        for (a, b) in [(fp(1), fp(2)), (fp(9), fp(3))] {
            let mut on_a = MonitorBook::new(a, one(1920, 1080));
            assert!(on_a.set(b, one(2560, 1440)));
            let mut on_b = MonitorBook::new(b, one(2560, 1440));
            assert!(on_b.set(a, one(1920, 1080)));
            assert_eq!(on_a.layout(), on_b.layout());
            let first = if a.0 < b.0 { a } else { b };
            let placed = on_a.layout();
            assert_eq!(
                placed.pc(&first).map(|p| p.offset()),
                Some(Offset::default())
            );
            assert_eq!(placed.edges().len(), 1, "they meet at one edge");
        }
    }

    #[test]
    fn the_same_list_again_changes_nothing_and_a_deleted_pairing_leaves() {
        let mut book = MonitorBook::new(fp(1), one(1920, 1080));
        assert!(book.set(fp(2), one(1920, 1080)));
        assert!(!book.set(fp(2), one(1920, 1080)));
        assert_eq!(book.layout().pcs().len(), 2);
        assert!(book.forget(&fp(2)));
        assert!(!book.forget(&fp(2)));
        assert!(!book.forget(&fp(1)), "this PC never leaves its own layout");
        assert_eq!(book.layout().pcs().len(), 1);
        // A PC with no monitor isn't placed.
        assert!(book.set(fp(3), Monitors(Vec::new())));
        assert_eq!(book.layout().pcs().len(), 1);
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

    struct Pc {
        me: Fingerprint,
        wire: InputWire,
        capture: FakeCapture,
        inject: FakeInject,
        displays: FakeDisplays,
    }

    fn pc(
        me: Fingerprint,
        monitors: Monitors,
        net: &UnboundedSender<(Fingerprint, Fingerprint, Message)>,
    ) -> Pc {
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
        )
        .expect("starts");
        Pc {
            me,
            wire,
            capture,
            inject,
            displays,
        }
    }

    fn connected(peer: Fingerprint) -> Event {
        Event::Connected {
            peer,
            address: SocketAddr::from((Ipv4Addr::LOCALHOST, 1)),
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

    fn crossed(log: &[(Fingerprint, Message)], to: Fingerprint) -> bool {
        log.iter()
            .any(|(t, m)| *t == to && matches!(m, Message::Input(Input::Enter(_))))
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

        let capture = a.capture.clone();
        a.wire.stop().await;
        assert!(!capture.is_running(), "capture stopped");
        assert!(
            !capture.is_pointer_hidden(),
            "the local pointer shows again"
        );
        deliver_until(&[&b], &mut net, &mut log, |log| {
            log.iter()
                .any(|(t, m)| *t == high && matches!(m, Message::Input(Input::Leave(_))))
        })
        .await;
        b.wire.stop().await;
    }
}
