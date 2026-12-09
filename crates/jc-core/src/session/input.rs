//! Input forwarding: runs this PC's [`Crossing`] on its platform and its sessions.
//!
//! [`InputForwarding`] owns the crossing state machine, the local [`InputCapture`] and the
//! local [`InputInject`] (wrapped in [`HeldInput`], so whatever a peer pressed is released
//! when it stops controlling this PC, R-INPUT-001). It carries out each [`Effect`] on the
//! platform, and hands back the messages to send. It keeps the pointer visibility the
//! platform last accepted, apart from the one the crossing needs: a call that failed is tried
//! again at the next step, or at [`InputForwarding::reconcile`], so a lost hide or show never
//! sticks.
//!
//! [`spawn`] runs one on the tokio runtime: the local capture's events arrive from their
//! [`Sink`](crate::platform::Sink) through a thread of their own (the capture thread itself
//! never waits, R-INPUT-002), the sessions' events through an [`InputHandle`], and every
//! message goes out on the peer's control stream through an [`InputLink`], such as [`Peers`].
//!
//! Given a [`DragDrop`] ([`InputForwarding::with_drag`]), it also runs this PC's [`FileDrag`]
//! beside the crossing: each local event goes to the drag after the crossing has worked out
//! its effects and before they are carried out, so a drag leaving this PC ends before the
//! crossing releases its button, and files dropped on a peer go out on a channel of their own.

use std::future::Future;
use std::time::Duration;

use jc_proto::msg::{Input, Message, Platform};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::{Event, Peers};
use crate::crossing::{Crossing, Effect, Holder, Visibility};
use crate::drag::{Dropped, FileDrag};
use crate::layout::Layout;
use crate::platform::{
    CapturedEvent, DragDrop, HeldInput, InputCapture, InputInject, PlatformError, sink,
};
use crate::settings::Fingerprint;

/// How many local input events may wait for the forwarding task before the capture drops
/// them ([`Sink`](crate::platform::Sink)).
pub const CAPTURE_CAPACITY: usize = 1024;

/// How often a pointer visibility the platform refused is tried again.
pub const RETRY_VISIBILITY: Duration = Duration::from_millis(200);

/// A message to send: to whom, and what.
pub type Outgoing = (Fingerprint, Input);

/// The pointer visibility the platform last accepted; `None` where it is not known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Applied {
    swallow: Option<bool>,
    hidden: Option<bool>,
    shown: Option<bool>,
}

/// This PC's crossing, run on its platform. See the [module docs](self).
#[derive(Debug)]
pub struct InputForwarding<C, I> {
    crossing: Crossing,
    capture: C,
    inject: HeldInput<I>,
    applied: Applied,
    effects: Vec<Effect>,
    last_error: Option<PlatformError>,
    drag: Option<Drag>,
}

/// The file drag beside the crossing, and where the files it drops go.
#[derive(Debug)]
struct Drag {
    files: FileDrag<DynDrag>,
    drops: mpsc::UnboundedSender<Dropped>,
}

/// The platform's drag reader, whichever it is.
struct DynDrag(Box<dyn DragDrop>);

impl core::fmt::Debug for DynDrag {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("DynDrag")
    }
}

impl DragDrop for DynDrag {
    fn dragged_files(&mut self) -> Result<Option<Vec<std::path::PathBuf>>, PlatformError> {
        self.0.dragged_files()
    }

    fn end_drag(&mut self) -> Result<(), PlatformError> {
        self.0.end_drag()
    }
}

impl<C: InputCapture, I: InputInject> InputForwarding<C, I> {
    /// Forwarding for the PC `me` in `layout`, on this capture and injector. Capture starts
    /// with [`InputForwarding::start`].
    pub fn new(me: Fingerprint, layout: Layout, capture: C, inject: I) -> Self {
        Self {
            crossing: Crossing::new(me, layout),
            capture,
            inject: HeldInput::new(inject),
            applied: Applied::default(),
            effects: Vec::new(),
            last_error: None,
            drag: None,
        }
    }

    /// Runs a file drag beside the crossing, reading the local drag through `platform`, and
    /// sends the files dropped on a peer to `drops`. The platform is called within the
    /// forwarding's step, which waits for it: a reader that blocks (on Windows a look takes
    /// up to 150 ms) should be wrapped so it doesn't hold up the runtime's other tasks.
    #[must_use]
    pub fn with_drag(
        mut self,
        platform: Box<dyn DragDrop>,
        drops: mpsc::UnboundedSender<Dropped>,
    ) -> Self {
        self.drag = Some(Drag {
            files: FileDrag::new(DynDrag(platform)),
            drops,
        });
        self
    }

    /// Starts the local capture, handing its events to `sink`, and puts the pointer
    /// visibility in place.
    ///
    /// # Errors
    /// As [`InputCapture::start`].
    pub fn start(
        &mut self,
        sink: crate::platform::Sink<CapturedEvent>,
    ) -> Result<(), PlatformError> {
        self.capture.start(sink)?;
        // A fresh capture swallows nothing and hides nothing.
        self.applied.swallow = Some(false);
        self.applied.hidden = Some(false);
        self.reconcile();
        Ok(())
    }

    /// Who holds the pointer.
    #[must_use]
    pub const fn holder(&self) -> Holder {
        self.crossing.holder()
    }

    /// The crossing state machine.
    #[must_use]
    pub const fn crossing(&self) -> &Crossing {
        &self.crossing
    }

    /// Whether the platform's pointer visibility is not yet what the crossing needs, because
    /// a call failed: [`InputForwarding::reconcile`] tries again.
    #[must_use]
    pub fn needs_retry(&self) -> bool {
        let want = self.crossing.visibility();
        self.applied.swallow != Some(want.swallow)
            || self.applied.hidden != Some(want.hidden)
            || self.applied.shown != Some(want.shown)
    }

    /// The last platform call that failed, taken.
    pub fn take_error(&mut self) -> Option<PlatformError> {
        self.last_error.take()
    }

    /// The local mouse or keyboard did something.
    pub fn captured(&mut self, event: CapturedEvent, out: &mut Vec<Outgoing>) {
        let mut effects = std::mem::take(&mut self.effects);
        let before = self.crossing.holder();
        self.crossing.captured(event, &mut effects);
        if let Some(drag) = &mut self.drag {
            // Before the effects: a drag leaving ends here before its button is released.
            if let Some(dropped) = drag.files.captured(event, before, self.crossing.holder()) {
                // A wiring that stopped listening has nothing left to send it with.
                let _ = drag.drops.send(dropped);
            }
            if let Some(error) = drag.files.take_error() {
                self.last_error = Some(error);
            }
        }
        self.carry_out(&mut effects, out);
        self.effects = effects;
    }

    /// The paired PC `from` sent `input`.
    pub fn received(&mut self, from: Fingerprint, input: Input, out: &mut Vec<Outgoing>) {
        let mut effects = std::mem::take(&mut self.effects);
        self.crossing.received(from, input, &mut effects);
        self.carry_out(&mut effects, out);
        self.effects = effects;
    }

    /// A session with `peer` opened, or replaced an older one.
    pub fn connected(&mut self, peer: Fingerprint, out: &mut Vec<Outgoing>) {
        let mut effects = std::mem::take(&mut self.effects);
        self.crossing.connected(peer, &mut effects);
        self.carry_out(&mut effects, out);
        self.effects = effects;
    }

    /// The session with `peer` closed.
    pub fn disconnected(&mut self, peer: Fingerprint, out: &mut Vec<Outgoing>) {
        let mut effects = std::mem::take(&mut self.effects);
        self.crossing.disconnected(peer, &mut effects);
        self.carry_out(&mut effects, out);
        self.effects = effects;
    }

    /// The layout changed.
    pub fn set_layout(&mut self, layout: Layout, out: &mut Vec<Outgoing>) {
        let mut effects = std::mem::take(&mut self.effects);
        self.crossing.set_layout(layout, &mut effects);
        self.carry_out(&mut effects, out);
        self.effects = effects;
    }

    /// Takes the pointer home without crossing ([`Crossing::come_home_now`]).
    pub fn come_home_now(&mut self, out: &mut Vec<Outgoing>) {
        let mut effects = std::mem::take(&mut self.effects);
        self.crossing.come_home_now(&mut effects);
        self.carry_out(&mut effects, out);
        self.effects = effects;
    }

    /// Pauses sharing, or resumes it ([`Crossing::set_paused`]).
    pub fn set_paused(&mut self, paused: bool, out: &mut Vec<Outgoing>) {
        let mut effects = std::mem::take(&mut self.effects);
        self.crossing.set_paused(paused, &mut effects);
        self.carry_out(&mut effects, out);
        self.effects = effects;
    }

    /// Takes the pointer home, then stops the local capture, which shows the local pointer.
    /// Returns the messages that tell peers; send them before closing the sessions.
    pub fn stop(&mut self, out: &mut Vec<Outgoing>) {
        self.come_home_now(out);
        if let Err(error) = self.inject.release_all() {
            self.last_error = Some(error);
        }
        self.reconcile();
        if let Err(error) = self.capture.stop() {
            self.last_error = Some(error);
        }
        self.applied.swallow = None;
        self.applied.hidden = None;
    }

    /// Brings the platform's pointer visibility to what the crossing needs, retrying any call
    /// that failed before. Returns whether it is there now.
    ///
    /// Going away, input is swallowed before the pointer hides; coming back, the pointer
    /// shows before input is given back, so the PC the pointer is on never has it hidden.
    pub fn reconcile(&mut self) -> bool {
        let want: Visibility = self.crossing.visibility();
        if want.swallow {
            self.apply_swallow(true);
            self.apply_hidden(want.hidden);
        } else {
            self.apply_hidden(want.hidden);
            self.apply_swallow(false);
        }
        if self.applied.shown != Some(want.shown) {
            match self.inject.set_pointer_shown(want.shown) {
                Ok(()) => self.applied.shown = Some(want.shown),
                Err(error) => {
                    self.applied.shown = None;
                    self.last_error = Some(error);
                }
            }
        }
        !self.needs_retry()
    }

    fn apply_swallow(&mut self, on: bool) {
        if self.applied.swallow == Some(on) {
            return;
        }
        match self.capture.set_swallow(on) {
            Ok(()) => self.applied.swallow = Some(on),
            Err(error) => {
                self.applied.swallow = None;
                self.last_error = Some(error);
            }
        }
    }

    fn apply_hidden(&mut self, hidden: bool) {
        if self.applied.hidden == Some(hidden) {
            return;
        }
        match self.capture.set_pointer_hidden(hidden) {
            Ok(()) => self.applied.hidden = Some(hidden),
            Err(error) => {
                self.applied.hidden = None;
                self.last_error = Some(error);
            }
        }
    }

    /// Carries out `effects` in order, on the platform or into `out`, then tries again any
    /// visibility still not in place.
    fn carry_out(&mut self, effects: &mut Vec<Effect>, out: &mut Vec<Outgoing>) {
        // Every step ends here: a drag carried away ends once the pointer isn't away.
        if let Some(drag) = &mut self.drag {
            drag.files.moved(self.crossing.holder());
        }
        for effect in effects.drain(..) {
            let result = match effect {
                Effect::Send { to, input } => {
                    out.push((to, input));
                    Ok(())
                }
                Effect::ApplyVisibility => {
                    self.reconcile();
                    Ok(())
                }
                Effect::MoveTo(at) => self.inject.move_to(at),
                Effect::Button(button) => self.inject.button(button),
                Effect::Wheel(wheel) => self.inject.wheel(wheel),
                Effect::Key(key) => self.inject.key(key),
                Effect::ReleaseInjected => self.inject.release_all(),
            };
            if let Err(error) = result {
                self.last_error = Some(error);
            }
        }
        if self.needs_retry() {
            self.reconcile();
        }
    }
}

/// Where [`spawn`]'s messages go: the control stream of a peer's session.
pub trait InputLink: Send + Sync + 'static {
    /// Sends `input` to `to`. A peer without a session, or one whose stream fails, drops it:
    /// its session's end resets the crossing.
    fn send(&self, to: Fingerprint, input: Input) -> impl Future<Output = ()> + Send;
}

impl InputLink for Peers {
    async fn send(&self, to: Fingerprint, input: Input) {
        if let Some(connection) = self.connection(&to) {
            // A failed send is a session ending; its Disconnected event follows.
            let _ = connection.send(&Message::Input(input)).await;
        }
    }
}

/// What the forwarding task is told, through an [`InputHandle`].
#[derive(Debug)]
enum Command {
    Received { from: Fingerprint, input: Input },
    Connected(Fingerprint),
    PeerPlatform(Fingerprint, Platform),
    SwapKeys { peer: Fingerprint, on: bool },
    Disconnected(Fingerprint),
    Layout(Box<Layout>),
    ComeHome,
    Paused(bool),
    Stop,
}

/// Tells a [`spawn`]ed forwarding task what happened. Clones share the task; once every
/// clone is dropped, the task stops as if told [`InputHandle::stop`].
#[derive(Debug, Clone)]
pub struct InputHandle {
    commands: mpsc::UnboundedSender<Command>,
}

impl InputHandle {
    fn tell(&self, command: Command) {
        // A stopped task has nothing left to do with it.
        let _ = self.commands.send(command);
    }

    /// Passes on a sessions [`Event`] that concerns input: a session opening or closing, or
    /// an [`Input`] message. Returns whether it did.
    pub fn event(&self, event: &Event) -> bool {
        match event {
            Event::Connected { peer, platform, .. } => {
                self.peer_platform(*peer, *platform);
                self.connected(*peer);
            }
            Event::Disconnected(peer) | Event::Unpaired(peer) => self.disconnected(*peer),
            Event::Received {
                from,
                message: Message::Input(input),
            } => self.received(*from, *input),
            _ => return false,
        }
        true
    }

    /// The paired PC `from` sent `input`.
    pub fn received(&self, from: Fingerprint, input: Input) {
        self.tell(Command::Received { from, input });
    }

    /// A session with `peer` opened.
    pub fn connected(&self, peer: Fingerprint) {
        self.tell(Command::Connected(peer));
    }

    /// The session with `peer` closed.
    pub fn disconnected(&self, peer: Fingerprint) {
        self.tell(Command::Disconnected(peer));
    }

    /// `peer` runs `platform` ([`Crossing::set_peer_platform`]).
    pub fn peer_platform(&self, peer: Fingerprint, platform: Platform) {
        self.tell(Command::PeerPlatform(peer, platform));
    }

    /// Turns `peer`'s Command and Ctrl switch on or off
    /// ([`Crossing::set_command_ctrl_swap`]).
    pub fn set_command_ctrl_swap(&self, peer: Fingerprint, on: bool) {
        self.tell(Command::SwapKeys { peer, on });
    }

    /// The layout changed.
    pub fn set_layout(&self, layout: Layout) {
        self.tell(Command::Layout(Box::new(layout)));
    }

    /// Takes the pointer home without crossing.
    pub fn come_home_now(&self) {
        self.tell(Command::ComeHome);
    }

    /// Pauses sharing, or resumes it ([`InputForwarding::set_paused`]).
    pub fn set_paused(&self, paused: bool) {
        self.tell(Command::Paused(paused));
    }

    /// Takes the pointer home, tells the peers, stops the local capture and ends the task.
    pub fn stop(&self) {
        self.tell(Command::Stop);
    }
}

/// Starts `forwarding`'s capture and runs it on the tokio runtime, sending through `link`.
/// The task ends on [`InputHandle::stop`], or once every handle is dropped, and returns the
/// forwarding, its capture stopped.
///
/// # Errors
/// As [`InputCapture::start`].
pub fn spawn<C, I, L>(
    mut forwarding: InputForwarding<C, I>,
    link: L,
) -> Result<(InputHandle, JoinHandle<InputForwarding<C, I>>), PlatformError>
where
    C: InputCapture + 'static,
    I: InputInject + 'static,
    L: InputLink,
{
    let (events, captured) = sink(CAPTURE_CAPACITY);
    forwarding.start(events)?;
    let (local, mut local_rx) = mpsc::unbounded_channel();
    // The capture's channel is a std one that only a blocking receive can wait on, so it gets
    // a thread of its own. It ends once the capture drops its sink or the task ends.
    std::thread::Builder::new()
        .name(String::from("jc-input-capture"))
        .spawn(move || {
            while let Ok(event) = captured.recv() {
                if local.send(event).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| PlatformError::Os {
            op: "spawn the capture thread",
            message: e.to_string(),
        })?;
    let (commands, mut commands_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        let mut out = Vec::new();
        loop {
            tokio::select! {
                biased;
                command = commands_rx.recv() => match command {
                    None | Some(Command::Stop) => break,
                    Some(Command::Received { from, input }) => forwarding.received(from, input, &mut out),
                    Some(Command::Connected(peer)) => forwarding.connected(peer, &mut out),
                    Some(Command::Disconnected(peer)) => forwarding.disconnected(peer, &mut out),
                    Some(Command::PeerPlatform(peer, platform)) => {
                        forwarding.crossing.set_peer_platform(peer, platform);
                    }
                    Some(Command::SwapKeys { peer, on }) => {
                        forwarding.crossing.set_command_ctrl_swap(peer, on);
                    }
                    Some(Command::Layout(layout)) => forwarding.set_layout(*layout, &mut out),
                    Some(Command::ComeHome) => forwarding.come_home_now(&mut out),
                    Some(Command::Paused(paused)) => forwarding.set_paused(paused, &mut out),
                },
                Some(event) = local_rx.recv() => forwarding.captured(event, &mut out),
                () = tokio::time::sleep(RETRY_VISIBILITY), if forwarding.needs_retry() => {
                    forwarding.reconcile();
                }
            }
            for (to, input) in out.drain(..) {
                link.send(to, input).await;
            }
        }
        forwarding.stop(&mut out);
        for (to, input) in out.drain(..) {
            link.send(to, input).await;
        }
        forwarding
    });
    Ok((InputHandle { commands }, task))
}

#[cfg(test)]
mod tests {
    //! Two or three PCs' forwarding on the in-memory platform fakes, joined by an in-memory
    //! network whose delivery order, losses and session resets each test picks. After each
    //! scenario, exactly one PC shows each pointer, and each PC's platform state is the one
    //! its own crossing needs.

    use std::collections::VecDeque;

    use jc_proto::msg::{
        Button, ButtonEvent, KeyEvent, Monitor, Monitors, Orientation, PointerMotion, Position,
        Press, ScanCode,
    };

    use super::*;
    use crate::platform::fake::{FakeCapture, FakeInject, Injected};

    fn fp(digit: char) -> Fingerprint {
        let nibble = u8::try_from(digit.to_digit(16).expect("a hex digit")).expect("small");
        Fingerprint([nibble << 4 | nibble; 32])
    }

    fn pos(x: i32, y: i32) -> Position {
        Position { x, y }
    }

    /// A, B and C side by side, each one 1920x1080 monitor.
    fn layout() -> Layout {
        let mut layout = Layout::new();
        for pc in ['a', 'b', 'c'] {
            layout.set_monitors(
                &fp(pc),
                Monitors(vec![Monitor {
                    name: String::from("main"),
                    origin: pos(0, 0),
                    width: 1920,
                    height: 1080,
                    orientation: Orientation::Landscape,
                    primary: true,
                }]),
            );
        }
        layout
    }

    const SHIFT: ScanCode = ScanCode(0x002A);

    struct Pc {
        me: Fingerprint,
        forwarding: InputForwarding<FakeCapture, FakeInject>,
        capture: FakeCapture,
        inject: FakeInject,
        /// The last [`InputInject::set_pointer_shown`] the fake accepted.
        shown: bool,
        /// Keys the fake injector holds down, from what it recorded.
        held: Vec<ScanCode>,
    }

    impl Pc {
        fn new(me: char) -> Self {
            let (capture, inject) = (FakeCapture::default(), FakeInject::default());
            let mut forwarding =
                InputForwarding::new(fp(me), layout(), capture.clone(), inject.clone());
            let (events, _received) = sink(16);
            forwarding.start(events).expect("starts");
            let mut pc = Self {
                me: fp(me),
                forwarding,
                capture,
                inject,
                shown: false,
                held: Vec::new(),
            };
            pc.observe();
            pc
        }

        /// Reads what the fake injector was asked since the last look.
        fn observe(&mut self) {
            for call in self.inject.take() {
                match call {
                    Injected::PointerShown(shown) => self.shown = shown,
                    Injected::Key(KeyEvent { key, press }) => match press {
                        Press::Down if !self.held.contains(&key) => self.held.push(key),
                        Press::Down => {}
                        Press::Up => self.held.retain(|k| *k != key),
                    },
                    _ => {}
                }
            }
        }

        /// Whether this PC shows the pointer of the PC `owner`'s mouse: its owner shows it
        /// while not hidden there, any other PC while it is kept shown there.
        fn shows_pointer_of(&self, owner: Fingerprint) -> bool {
            if self.me == owner {
                // A pointer left behind at home is hidden only until its own mouse moves it,
                // so it is in reach there: it counts as shown.
                !self.capture.is_pointer_hidden()
                    || matches!(self.forwarding.holder(), Holder::Here)
            } else {
                self.shown
                    && matches!(self.forwarding.holder(), Holder::Controlled { by, .. } if by == owner)
            }
        }
    }

    /// The PCs and the messages in flight between each ordered pair.
    struct Net {
        pcs: Vec<Pc>,
        flight: Vec<(usize, usize, VecDeque<Input>)>,
    }

    impl Net {
        /// `names` connected to each other.
        fn new(names: &[char]) -> Self {
            let mut pcs: Vec<Pc> = names.iter().map(|n| Pc::new(*n)).collect();
            let mut flight = Vec::new();
            for i in 0..pcs.len() {
                for j in 0..pcs.len() {
                    if i != j {
                        flight.push((i, j, VecDeque::new()));
                    }
                }
            }
            let fps: Vec<Fingerprint> = pcs.iter().map(|p| p.me).collect();
            for pc in &mut pcs {
                for peer in &fps {
                    if *peer != pc.me {
                        let mut out = Vec::new();
                        pc.forwarding.connected(*peer, &mut out);
                        assert!(out.is_empty());
                    }
                }
            }
            Self { pcs, flight }
        }

        fn index(&self, who: Fingerprint) -> usize {
            self.pcs.iter().position(|p| p.me == who).expect("a PC")
        }

        fn post(&mut self, from: usize, out: Vec<Outgoing>) {
            for (to, input) in out {
                let to = self.index(to);
                let lane = self
                    .flight
                    .iter_mut()
                    .find(|(f, t, _)| *f == from && *t == to)
                    .expect("a lane");
                lane.2.push_back(input);
            }
        }

        fn captured(&mut self, pc: usize, event: CapturedEvent) {
            let mut out = Vec::new();
            self.pcs[pc].forwarding.captured(event, &mut out);
            self.pcs[pc].observe();
            self.post(pc, out);
        }

        /// Delivers the oldest message from `from` to `to`; returns whether there was one.
        fn deliver(&mut self, from: usize, to: usize) -> bool {
            let lane = self
                .flight
                .iter_mut()
                .find(|(f, t, _)| *f == from && *t == to)
                .expect("a lane");
            let Some(input) = lane.2.pop_front() else {
                return false;
            };
            let sender = self.pcs[from].me;
            let mut out = Vec::new();
            self.pcs[to].forwarding.received(sender, input, &mut out);
            self.pcs[to].observe();
            self.post(to, out);
            true
        }

        /// Delivers everything, each stream in order, the streams interleaved by `seed`.
        fn drain(&mut self, mut seed: u64) {
            loop {
                let busy: Vec<(usize, usize)> = self
                    .flight
                    .iter()
                    .filter(|(_, _, q)| !q.is_empty())
                    .map(|(f, t, _)| (*f, *t))
                    .collect();
                if busy.is_empty() {
                    return;
                }
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let pick = usize::try_from(seed >> 33).expect("fits") % busy.len();
                let (from, to) = busy[pick];
                self.deliver(from, to);
            }
        }

        /// Drops everything in flight between `a` and `b`, and tells each its session with
        /// the other ended, then, with `reconnect`, opened again.
        fn drop_session(&mut self, a: usize, b: usize, reconnect: bool) {
            for (f, t, q) in &mut self.flight {
                if (*f == a && *t == b) || (*f == b && *t == a) {
                    q.clear();
                }
            }
            for (me, other) in [(a, b), (b, a)] {
                let peer = self.pcs[other].me;
                let mut out = Vec::new();
                if reconnect {
                    self.pcs[me].forwarding.connected(peer, &mut out);
                } else {
                    self.pcs[me].forwarding.disconnected(peer, &mut out);
                }
                self.pcs[me].observe();
                self.post(me, out);
            }
        }

        /// After everything is delivered: exactly one PC shows each PC's pointer, each PC's
        /// platform is as its crossing needs, and the PCs agree on who controls whom.
        fn check(&self) {
            for owner in &self.pcs {
                let showing: Vec<usize> = (0..self.pcs.len())
                    .filter(|i| self.pcs[*i].shows_pointer_of(owner.me))
                    .collect();
                assert_eq!(
                    showing.len(),
                    1,
                    "exactly one PC shows the pointer; holders: {:?}",
                    self.pcs
                        .iter()
                        .map(|p| p.forwarding.holder())
                        .collect::<Vec<_>>()
                );
            }
            for pc in &self.pcs {
                assert!(!pc.forwarding.needs_retry());
                let want = pc.forwarding.crossing().visibility();
                assert_eq!(pc.capture.is_swallowing(), want.swallow);
                assert_eq!(pc.capture.is_pointer_hidden(), want.hidden);
                assert_eq!(pc.shown, want.shown);
                match pc.forwarding.holder() {
                    Holder::Away { peer, .. } => {
                        let other = &self.pcs[self.index(peer)];
                        assert!(
                            matches!(other.forwarding.holder(), Holder::Controlled { by, .. } if by == pc.me)
                        );
                    }
                    Holder::Controlled { by, .. } => {
                        let other = &self.pcs[self.index(by)];
                        assert!(
                            matches!(other.forwarding.holder(), Holder::Away { peer, .. } if peer == pc.me)
                        );
                    }
                    Holder::Here => assert!(pc.held.is_empty(), "nothing left held"),
                }
            }
        }
    }

    const A: usize = 0;
    const B: usize = 1;
    const C: usize = 2;

    /// A's user pushes the pointer off A's right edge, onto B.
    fn a_crosses_to_b(net: &mut Net) {
        net.captured(A, CapturedEvent::PointerAt(pos(1900, 500)));
        net.captured(A, CapturedEvent::PointerAt(pos(1930, 500)));
    }

    /// A's user, away at B, moves the pointer left by `dx`.
    fn a_moves(net: &mut Net, dx: i32) {
        net.captured(A, CapturedEvent::Motion(PointerMotion { dx, dy: 0 }));
    }

    #[test]
    fn a_crossing_shows_the_pointer_only_where_it_is() {
        let mut net = Net::new(&['a', 'b']);
        net.check();
        a_crosses_to_b(&mut net);
        assert!(net.pcs[A].capture.is_swallowing());
        assert!(net.pcs[A].capture.is_pointer_hidden());
        assert_eq!(
            net.pcs[A].capture.take_hide_calls(),
            [true],
            "hidden once it swallows"
        );
        net.drain(1);
        net.check();
        assert!(net.pcs[B].shown);
        a_moves(&mut net, -40);
        net.drain(2);
        assert_eq!(net.pcs[A].forwarding.holder(), Holder::Here);
        net.check();
    }

    #[test]
    fn repeated_fast_crossings_end_with_one_pointer_shown() {
        for seed in 0..20 {
            let mut net = Net::new(&['a', 'b']);
            for round in 0..25 {
                // Cross, wiggle, and come back before anything is delivered, sometimes
                // delivering part of it in between.
                a_crosses_to_b(&mut net);
                a_moves(&mut net, 5);
                if round % 3 == 0 {
                    net.deliver(A, B);
                }
                a_moves(&mut net, -400);
                if round % 2 == 0 {
                    net.drain(seed * 100 + round);
                }
                // A's capture reports where its pointer is once it is home.
                if net.pcs[A].forwarding.holder() == Holder::Here {
                    net.captured(A, CapturedEvent::PointerAt(pos(1900, 500)));
                }
            }
            net.drain(seed);
            net.check();
        }
    }

    #[test]
    fn enters_crossing_in_flight_leave_both_pointers_at_home() {
        // Both users cross onto each other at once: each Enter arrives while its receiver is
        // away, so the hide on one side and the show on the other arrive out of order.
        for seed in 0..10 {
            let mut net = Net::new(&['a', 'b']);
            a_crosses_to_b(&mut net);
            net.captured(B, CapturedEvent::PointerAt(pos(20, 300)));
            net.captured(B, CapturedEvent::PointerAt(pos(-6, 300)));
            assert!(matches!(
                net.pcs[B].forwarding.holder(),
                Holder::Away { .. }
            ));
            net.drain(seed);
            assert_eq!(net.pcs[A].forwarding.holder(), Holder::Here);
            assert_eq!(net.pcs[B].forwarding.holder(), Holder::Here);
            net.check();
        }
    }

    #[test]
    fn a_new_controller_arriving_out_of_order_still_leaves_one_pointer_each() {
        for seed in 0..20 {
            let mut net = Net::new(&['a', 'b', 'c']);
            a_crosses_to_b(&mut net);
            net.drain(seed);
            // A keeps typing on B while C's user crosses onto B from the right.
            net.captured(
                A,
                CapturedEvent::Key(KeyEvent {
                    key: SHIFT,
                    press: Press::Down,
                }),
            );
            a_moves(&mut net, 3);
            net.captured(C, CapturedEvent::PointerAt(pos(30, 200)));
            net.captured(C, CapturedEvent::PointerAt(pos(-2, 200)));
            a_moves(&mut net, 3);
            net.drain(seed);
            net.check();
            assert_eq!(net.pcs[A].forwarding.holder(), Holder::Here);
            assert!(
                matches!(net.pcs[B].forwarding.holder(), Holder::Controlled { by, .. } if by == fp('c'))
            );
        }
    }

    #[test]
    fn a_lost_show_is_shown_on_the_next_try() {
        let mut net = Net::new(&['a', 'b']);
        a_crosses_to_b(&mut net);
        // B's platform refuses the show, the move, and the retry straight after.
        net.pcs[B].inject.fail_next(3);
        net.drain(1);
        assert!(net.pcs[B].forwarding.needs_retry());
        assert!(net.pcs[B].forwarding.take_error().is_some());
        assert!(!net.pcs[B].shown);
        assert!(net.pcs[B].forwarding.reconcile());
        net.pcs[B].observe();
        net.check();
    }

    #[test]
    fn a_lost_leave_and_a_dropped_session_bring_the_pointer_home() {
        let mut net = Net::new(&['a', 'b']);
        a_crosses_to_b(&mut net);
        net.drain(1);
        // B sends the pointer back, but the Leave is lost with the session.
        a_moves(&mut net, -1000);
        net.deliver(A, B);
        assert_eq!(net.pcs[B].forwarding.holder(), Holder::Here);
        net.drop_session(A, B, false);
        assert_eq!(net.pcs[A].forwarding.holder(), Holder::Here);
        net.check();
    }

    #[test]
    fn a_peer_dropping_while_it_holds_the_pointer_shows_it_at_home() {
        let mut net = Net::new(&['a', 'b']);
        a_crosses_to_b(&mut net);
        net.captured(
            A,
            CapturedEvent::Key(KeyEvent {
                key: SHIFT,
                press: Press::Down,
            }),
        );
        net.captured(
            A,
            CapturedEvent::Button(ButtonEvent {
                button: Button::Left,
                press: Press::Down,
            }),
        );
        net.drain(1);
        assert_eq!(net.pcs[B].held, [SHIFT]);
        // B goes away: A takes its pointer back and shows it, B lets go of what A pressed
        // (R-INPUT-001).
        net.drop_session(A, B, false);
        assert_eq!(net.pcs[A].forwarding.holder(), Holder::Here);
        assert!(!net.pcs[A].capture.is_pointer_hidden());
        assert!(!net.pcs[A].capture.is_swallowing());
        assert!(net.pcs[B].held.is_empty());
        net.check();
    }

    #[test]
    fn the_hand_over_releases_what_the_controller_pressed() {
        let mut net = Net::new(&['a', 'b']);
        a_crosses_to_b(&mut net);
        net.captured(
            A,
            CapturedEvent::Key(KeyEvent {
                key: SHIFT,
                press: Press::Down,
            }),
        );
        net.drain(1);
        assert_eq!(net.pcs[B].held, [SHIFT]);
        a_moves(&mut net, -100);
        net.drain(1);
        assert!(net.pcs[B].held.is_empty());
        assert_eq!(net.pcs[A].forwarding.holder(), Holder::Here);
        net.check();
    }

    #[test]
    fn a_reconnect_mid_crossing_starts_both_sides_afresh() {
        for seed in 0..10 {
            let mut net = Net::new(&['a', 'b']);
            a_crosses_to_b(&mut net);
            a_moves(&mut net, 10);
            if seed % 2 == 0 {
                net.deliver(A, B);
            }
            // The session is replaced with what was in flight lost.
            net.drop_session(A, B, true);
            net.drain(seed);
            net.check();
            // And crossing works again on the new session.
            net.captured(A, CapturedEvent::PointerAt(pos(1919, 500)));
            a_crosses_to_b(&mut net);
            net.drain(seed);
            net.check();
            assert!(matches!(
                net.pcs[A].forwarding.holder(),
                Holder::Away { .. }
            ));
        }
    }

    #[test]
    fn stopping_takes_the_pointer_home_and_tells_the_peer() {
        let mut net = Net::new(&['a', 'b']);
        a_crosses_to_b(&mut net);
        net.drain(1);
        let mut out = Vec::new();
        net.pcs[A].forwarding.stop(&mut out);
        net.pcs[A].observe();
        assert!(!net.pcs[A].capture.is_running());
        assert!(!net.pcs[A].capture.is_pointer_hidden());
        net.post(A, out);
        net.drain(1);
        assert_eq!(net.pcs[B].forwarding.holder(), Holder::Here);
        assert!(!net.pcs[B].shown);
    }

    #[test]
    fn a_drag_carried_across_drops_its_files_on_the_peer_at_the_release() {
        use crate::platform::fake::FakeDragDrop;

        let mut net = Net::new(&['a', 'b']);
        let fake = FakeDragDrop::default();
        let (drops, mut dropped) = mpsc::unbounded_channel();
        let forwarding = std::mem::replace(
            &mut net.pcs[A].forwarding,
            InputForwarding::new(
                fp('a'),
                layout(),
                FakeCapture::default(),
                FakeInject::default(),
            ),
        );
        net.pcs[A].forwarding = forwarding.with_drag(Box::new(fake.clone()), drops);
        let left = |press| {
            CapturedEvent::Button(ButtonEvent {
                button: Button::Left,
                press,
            })
        };

        net.captured(A, left(Press::Down));
        let files = vec![std::path::PathBuf::from("C:/Users/me/report.pdf")];
        fake.user_drags(Some(files.clone()));
        a_crosses_to_b(&mut net);
        net.drain(1);
        assert_eq!(fake.ended(), 1, "the drag ended on A as it left");
        assert!(
            dropped.try_recv().is_err(),
            "nothing sent before the release"
        );

        net.captured(A, left(Press::Up));
        assert_eq!(
            dropped.try_recv().ok(),
            Some(Dropped {
                to: fp('b'),
                files: files.clone(),
            })
        );

        // A drag carried away and brought home without a release drops nothing.
        net.pcs[A].forwarding.come_home_now(&mut Vec::new());
        net.drain(1);
        net.captured(A, left(Press::Down));
        fake.user_drags(Some(files));
        a_crosses_to_b(&mut net);
        net.drain(1);
        assert_eq!(fake.ended(), 2);
        net.pcs[A].forwarding.come_home_now(&mut Vec::new());
        net.captured(A, left(Press::Up));
        assert!(dropped.try_recv().is_err());
    }

    /// The in-memory link [`spawn`] sends through: each message goes to the receiving PC's
    /// handle, as the sessions' events would bring it.
    #[derive(Clone)]
    struct Loopback {
        me: Fingerprint,
        handles: std::sync::Arc<std::sync::Mutex<Vec<(Fingerprint, InputHandle)>>>,
    }

    impl InputLink for Loopback {
        async fn send(&self, to: Fingerprint, input: Input) {
            let handles = self.handles.lock().expect("lock");
            if let Some((_, handle)) = handles.iter().find(|(f, _)| *f == to) {
                handle.event(&Event::Received {
                    from: self.me,
                    message: Message::Input(input),
                });
            }
        }
    }

    /// Waits until `done`, checking every millisecond; a hang becomes a failure.
    async fn eventually(mut done: impl FnMut() -> bool) {
        let guard = tokio::time::timeout(Duration::from_secs(10), async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        });
        guard.await.expect("happens in time");
    }

    #[tokio::test]
    async fn spawned_forwarding_crosses_and_comes_back() {
        let handles = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut fakes = Vec::new();
        let mut tasks = Vec::new();
        for me in ['a', 'b'] {
            let (capture, inject) = (FakeCapture::default(), FakeInject::default());
            let forwarding =
                InputForwarding::new(fp(me), layout(), capture.clone(), inject.clone());
            let link = Loopback {
                me: fp(me),
                handles: handles.clone(),
            };
            let (handle, task) = spawn(forwarding, link).expect("spawns");
            handles.lock().expect("lock").push((fp(me), handle));
            fakes.push((capture, inject));
            tasks.push(task);
        }
        let handle = |i: usize| handles.lock().expect("lock")[i].1.clone();
        // B says it runs the other kind of platform, so A's Ctrl reaches it as Command.
        let other = if Platform::ours().is_mac() {
            Platform::Windows
        } else {
            Platform::Mac
        };
        assert!(handle(A).event(&Event::Connected {
            peer: fp('b'),
            address: "127.0.0.1:1".parse().expect("address"),
            platform: other,
        }));
        handle(B).connected(fp('a'));
        assert!(!handle(A).event(&Event::Discoverable(true)));
        let (a_capture, _) = &fakes[A];
        let (_, b_inject) = &fakes[B];
        assert_eq!(
            b_inject.take(),
            [Injected::PointerShown(false)],
            "set at start"
        );
        a_capture.emit(CapturedEvent::PointerAt(pos(1900, 500)));
        a_capture.emit(CapturedEvent::PointerAt(pos(1919, 500)));
        eventually(|| a_capture.is_swallowing() && a_capture.is_pointer_hidden()).await;
        a_capture.emit(CapturedEvent::Motion(PointerMotion { dx: 7, dy: 0 }));
        let mut seen = Vec::new();
        eventually(|| {
            seen.extend(b_inject.take());
            seen.len() >= 3
        })
        .await;
        assert_eq!(
            seen,
            [
                Injected::PointerShown(true),
                Injected::MoveTo(pos(0, 500)),
                Injected::MoveTo(pos(7, 500)),
            ]
        );
        let ctrl = KeyEvent {
            key: ScanCode(0x001D),
            press: Press::Down,
        };
        a_capture.emit(CapturedEvent::Key(ctrl));
        let command = Injected::Key(KeyEvent {
            key: ScanCode(0xE05B),
            press: Press::Down,
        });
        eventually(|| b_inject.take() == [command]).await;
        a_capture.emit(CapturedEvent::Key(KeyEvent {
            press: Press::Up,
            ..ctrl
        }));
        let up = Injected::Key(KeyEvent {
            key: ScanCode(0xE05B),
            press: Press::Up,
        });
        eventually(|| b_inject.take() == [up]).await;
        a_capture.emit(CapturedEvent::Motion(PointerMotion { dx: -20, dy: 0 }));
        eventually(|| !a_capture.is_swallowing() && !a_capture.is_pointer_hidden()).await;
        eventually(|| b_inject.take() == [Injected::PointerShown(false)]).await;
        // Stopping ends each task with its capture stopped.
        for i in [A, B] {
            handle(i).stop();
        }
        for task in tasks {
            let forwarding = task.await.expect("the task ends");
            assert_eq!(forwarding.holder(), Holder::Here);
        }
        assert!(!a_capture.is_running());
    }
}
