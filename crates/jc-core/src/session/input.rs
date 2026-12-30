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

use jc_proto::msg::{Input, Message, Platform, PointerMotion};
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
        // What was read behind a run of motion while merging it, handled next.
        let mut next_command = None;
        let mut next_event = None;
        loop {
            tokio::select! {
                biased;
                command = next_or(&mut next_command, &mut commands_rx) => match command {
                    None | Some(Command::Stop) => break,
                    Some(Command::Received { from, input: Input::Motion(motion) }) => {
                        // A peer's moves that queued up while this task was busy, or that
                        // the network delivered together, land as one move: the pointer
                        // goes straight to where the mouse is now.
                        let (motion, behind) = merge_motion(motion, &mut commands_rx, |next| {
                            match next {
                                Command::Received { from: also, input: Input::Motion(more) }
                                    if *also == from => Some(*more),
                                _ => None,
                            }
                        });
                        next_command = behind;
                        forwarding.received(from, Input::Motion(motion), &mut out);
                    }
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
                Some(event) = next_or(&mut next_event, &mut local_rx) => match event {
                    CapturedEvent::Motion(motion) => {
                        // The same for this PC's own mouse while a send was waiting on the
                        // network: one message carries all of it.
                        let (motion, behind) = merge_motion(motion, &mut local_rx, |next| {
                            match next {
                                CapturedEvent::Motion(more) => Some(*more),
                                _ => None,
                            }
                        });
                        next_event = behind;
                        forwarding.captured(CapturedEvent::Motion(motion), &mut out);
                    }
                    event => forwarding.captured(event, &mut out),
                },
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

/// `held` if something is held, otherwise the next thing from `queue`, waiting for it.
async fn next_or<T>(held: &mut Option<T>, queue: &mut mpsc::UnboundedReceiver<T>) -> Option<T> {
    match held.take() {
        Some(item) => Some(item),
        None => queue.recv().await,
    }
}

/// `motion` plus every motion already waiting at the front of `queue`, without waiting for
/// more, and the first thing behind them if one was read. Only an unbroken run is merged, so
/// a button or key between two moves stays between them, and the sum drops no movement, only
/// the stops along the way. One case ends elsewhere than move by move would: a run that
/// pushes past an edge with nothing beyond and comes back. Move by move, the pointer stops at
/// the edge and comes back the whole way; merged, the push past the edge is taken off the
/// way back. `as_motion` says whether an item is a motion that belongs to the run.
fn merge_motion<T>(
    mut motion: PointerMotion,
    queue: &mut mpsc::UnboundedReceiver<T>,
    as_motion: impl Fn(&T) -> Option<PointerMotion>,
) -> (PointerMotion, Option<T>) {
    while let Ok(next) = queue.try_recv() {
        let Some(more) = as_motion(&next) else {
            return (motion, Some(next));
        };
        motion = PointerMotion {
            dx: motion.dx.saturating_add(more.dx),
            dy: motion.dy.saturating_add(more.dy),
        };
    }
    (motion, None)
}

#[cfg(test)]
mod tests {
    //! Two or three PCs' forwarding on the in-memory platform fakes, joined by an in-memory
    //! network whose delivery order, losses and session resets each test picks. They play
    //! the ways a user ends up with mice and keyboards on several PCs: plugged into one or
    //! both, unplugged and plugged in again, moved between them, used at once. After each
    //! scenario every PC agrees which one is active, the PC the pointer is on is the only one
    //! not swallowing its input, nothing is left held, and every mouse and keyboard still
    //! reaches every PC ([`Net::check`] and [`Net::probe`]).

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
                    scale_percent: 100,
                }]),
            );
        }
        layout
    }

    const SHIFT: ScanCode = ScanCode(0x002A);
    const LETTER: ScanCode = ScanCode(0x001E);
    const CTRL: ScanCode = ScanCode(0x001D);
    const ALT: ScanCode = ScanCode(0x0038);
    const ESC: ScanCode = ScanCode(0x0001);

    fn key(key: ScanCode, press: Press) -> CapturedEvent {
        CapturedEvent::Key(KeyEvent { key, press })
    }

    fn left(press: Press) -> CapturedEvent {
        CapturedEvent::Button(ButtonEvent {
            button: Button::Left,
            press,
        })
    }

    struct Pc {
        me: Fingerprint,
        forwarding: InputForwarding<FakeCapture, FakeInject>,
        capture: FakeCapture,
        inject: FakeInject,
        /// The last [`InputInject::set_pointer_shown`] the fake accepted.
        shown: bool,
        /// Keys and buttons the fake injector holds down, from what it recorded.
        held: Vec<Injected>,
        /// Every key a peer's keyboard typed here, from what the injector recorded.
        typed: Vec<ScanCode>,
        /// Where the local pointer is, as the user's mouse and the injector put it.
        pointer: Position,
        /// Whether a mouse is plugged in.
        mouse: bool,
        /// Whether a keyboard is plugged in.
        keyboard: bool,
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
                typed: Vec::new(),
                pointer: pos(960, 540),
                mouse: true,
                keyboard: true,
            };
            pc.observe();
            pc
        }

        /// Reads what the fake injector was asked since the last look.
        fn observe(&mut self) {
            for call in self.inject.take() {
                match call {
                    Injected::PointerShown(shown) => self.shown = shown,
                    Injected::MoveTo(at) => self.pointer = at,
                    Injected::Key(KeyEvent { key, press }) => {
                        let down = Injected::Key(KeyEvent {
                            key,
                            press: Press::Down,
                        });
                        match press {
                            Press::Down => {
                                self.typed.push(key);
                                if !self.held.contains(&down) {
                                    self.held.push(down);
                                }
                            }
                            Press::Up => self.held.retain(|k| *k != down),
                        }
                    }
                    Injected::Button(ButtonEvent { button, press }) => {
                        let down = Injected::Button(ButtonEvent {
                            button,
                            press: Press::Down,
                        });
                        match press {
                            Press::Down if !self.held.contains(&down) => self.held.push(down),
                            Press::Down => {}
                            Press::Up => self.held.retain(|b| *b != down),
                        }
                    }
                    _ => {}
                }
            }
        }

        fn holder(&self) -> Holder {
            self.forwarding.holder()
        }

        fn crossing(&self) -> &Crossing {
            self.forwarding.crossing()
        }
    }

    /// The PCs and the messages in flight between each ordered pair.
    struct Net {
        pcs: Vec<Pc>,
        flight: Vec<(usize, usize, VecDeque<Input>)>,
        /// Ordered pairs whose session is closed.
        down: Vec<(usize, usize)>,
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
                        pc.observe();
                    }
                }
            }
            Self {
                pcs,
                flight,
                down: Vec::new(),
            }
        }

        fn index(&self, who: Fingerprint) -> usize {
            self.pcs.iter().position(|p| p.me == who).expect("a PC")
        }

        fn post(&mut self, from: usize, out: Vec<Outgoing>) {
            for (to, input) in out {
                let to = self.index(to);
                if self.down.contains(&(from, to)) {
                    continue;
                }
                let lane = self
                    .flight
                    .iter_mut()
                    .find(|(f, t, _)| *f == from && *t == to)
                    .expect("a lane");
                lane.2.push_back(input);
            }
        }

        /// The local capture of `pc` reports `event`, whatever is plugged in.
        fn captured(&mut self, pc: usize, event: CapturedEvent) {
            let mut out = Vec::new();
            self.pcs[pc].forwarding.captured(event, &mut out);
            self.pcs[pc].observe();
            self.post(pc, out);
        }

        /// `pc`'s mouse moves by `dx, dy`, if one is plugged in: swallowed, it is motion;
        /// local, the pointer moves and the capture reports where, past the edge as the
        /// Windows hook does.
        fn mouse(&mut self, pc: usize, dx: i32, dy: i32) {
            if !self.pcs[pc].mouse {
                return;
            }
            if self.pcs[pc].capture.is_swallowing() {
                self.captured(pc, CapturedEvent::Motion(PointerMotion { dx, dy }));
            } else {
                let at = self.pcs[pc].pointer;
                let to = pos(at.x.saturating_add(dx), at.y.saturating_add(dy));
                self.pcs[pc].pointer = pos(to.x.clamp(0, 1919), to.y.clamp(0, 1079));
                self.captured(pc, CapturedEvent::PointerAt(to));
            }
        }

        /// `pc`'s keyboard presses and releases `code`, if one is plugged in.
        fn tap(&mut self, pc: usize, code: ScanCode) {
            if !self.pcs[pc].keyboard {
                return;
            }
            self.captured(pc, key(code, Press::Down));
            self.captured(pc, key(code, Press::Up));
        }

        /// `Ctrl+Alt+Esc` on `pc`'s keyboard.
        fn home_key(&mut self, pc: usize) {
            for code in [CTRL, ALT, ESC] {
                self.captured(pc, key(code, Press::Down));
            }
            for code in [ESC, ALT, CTRL] {
                self.captured(pc, key(code, Press::Up));
            }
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

        /// Delivers one message on a lane `seed` picks; returns whether there was one.
        fn step(&mut self, seed: &mut u64) -> bool {
            let busy: Vec<(usize, usize)> = self
                .flight
                .iter()
                .filter(|(_, _, q)| !q.is_empty())
                .map(|(f, t, _)| (*f, *t))
                .collect();
            if busy.is_empty() {
                return false;
            }
            let pick = usize::try_from(next(seed) >> 33).expect("fits") % busy.len();
            let (from, to) = busy[pick];
            self.deliver(from, to)
        }

        /// Delivers everything, each stream in order, the streams interleaved by `seed`.
        fn drain(&mut self, mut seed: u64) {
            while self.step(&mut seed) {}
        }

        /// Drops everything in flight between `a` and `b`, and tells each its session with
        /// the other ended, then, with `reconnect`, opened again.
        fn drop_session(&mut self, a: usize, b: usize, reconnect: bool) {
            for (f, t, q) in &mut self.flight {
                if (*f == a && *t == b) || (*f == b && *t == a) {
                    q.clear();
                }
            }
            self.down.retain(|pair| *pair != (a, b) && *pair != (b, a));
            if !reconnect {
                self.down.push((a, b));
                self.down.push((b, a));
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

        /// The PC `pc`'s input goes to: itself, or the active PC it is away at.
        fn input_of(&self, pc: usize) -> usize {
            match self.pcs[pc].holder() {
                Holder::Here => pc,
                Holder::Away { peer, .. } => self.index(peer),
            }
        }

        /// After everything is delivered: the PCs agree on the active PC, every PC whose
        /// input goes elsewhere sends it to that PC, which is active, each platform is as
        /// its crossing needs, and nothing is held anywhere.
        fn check(&self) {
            let holders: Vec<Holder> = self.pcs.iter().map(Pc::holder).collect();
            let stamps: Vec<_> = self.pcs.iter().map(|p| p.crossing().stamp()).collect();
            let all_up = self.down.is_empty();
            if all_up && stamps.iter().any(Option::is_some) {
                assert!(
                    stamps.windows(2).all(|w| w[0] == w[1]),
                    "every PC holds the same activation: {stamps:?}"
                );
            }
            for (i, pc) in self.pcs.iter().enumerate() {
                assert!(!pc.forwarding.needs_retry());
                let want = pc.crossing().visibility();
                assert_eq!(pc.capture.is_swallowing(), want.swallow, "PC {i}");
                assert_eq!(pc.capture.is_pointer_hidden(), want.hidden, "PC {i}");
                assert_eq!(pc.shown, want.shown, "PC {i}");
                if let Holder::Away { peer, .. } = pc.holder() {
                    let target = &self.pcs[self.index(peer)];
                    assert!(
                        target.crossing().is_active(),
                        "PC {i} sends its input to a PC that plays it: {holders:?}"
                    );
                    assert_eq!(Some(peer), pc.crossing().active());
                }
                assert!(
                    pc.held.is_empty(),
                    "nothing left held on PC {i}: {:?} {holders:?}",
                    pc.held
                );
            }
            let active: Vec<usize> = (0..self.pcs.len())
                .filter(|i| self.pcs[*i].crossing().is_active())
                .collect();
            assert!(
                active.len() <= 1 || !all_up,
                "at most one active PC: {holders:?}"
            );
        }

        /// Every keyboard types on the PC its input goes to, and every mouse reaches every
        /// PC: pushed right off the last PC's edge and then left off the first's, the
        /// pointer passes through every screen. Ends with everything delivered and checked.
        fn probe(&mut self, seed: u64) {
            let n = self.pcs.len();
            for pc in 0..n {
                if !self.pcs[pc].keyboard {
                    continue;
                }
                let lands = self.input_of(pc);
                let before = self.pcs[lands].typed.len();
                self.tap(pc, LETTER);
                self.drain(seed);
                if lands != pc {
                    assert_eq!(
                        self.pcs[lands].typed.len(),
                        before + 1,
                        "PC {pc}'s keyboard types on PC {lands}"
                    );
                }
            }
            for pc in 0..n {
                if !self.pcs[pc].mouse || self.pcs[pc].crossing().is_paused() {
                    continue;
                }
                let mut seen = vec![false; n];
                for dx in [600, -600] {
                    for _ in 0..(4 * n) {
                        self.mouse(pc, dx, 0);
                        self.drain(seed);
                        let on = self.input_of(pc);
                        seen[on] = true;
                    }
                }
                // Left and right of it, as far as each next PC can be entered.
                let up = |a: usize, b: usize| !self.down.contains(&(a, b));
                let open = |j: usize, from: usize| {
                    up(pc, j) && up(from, j) && !self.pcs[j].crossing().is_paused()
                };
                let mut reachable = vec![pc];
                let mut j = pc;
                while j + 1 < n && open(j + 1, j) {
                    j += 1;
                    reachable.push(j);
                }
                let mut j = pc;
                while j > 0 && open(j - 1, j) {
                    j -= 1;
                    reachable.push(j);
                }
                for other in reachable {
                    assert!(seen[other], "PC {pc}'s mouse reaches PC {other}");
                }
            }
            self.check();
        }
    }

    fn next(seed: &mut u64) -> u64 {
        *seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        *seed
    }

    const A: usize = 0;
    const B: usize = 1;
    const C: usize = 2;

    /// A's user pushes the pointer off A's right edge, onto B.
    fn a_crosses_to_b(net: &mut Net) {
        net.captured(A, CapturedEvent::PointerAt(pos(1900, 500)));
        net.captured(A, CapturedEvent::PointerAt(pos(1930, 500)));
    }

    #[test]
    fn a_crossing_makes_the_peer_active_and_swallows_here() {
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
        assert!(net.pcs[B].crossing().is_active());
        assert!(net.pcs[B].shown);
        assert_eq!(net.pcs[B].pointer, pos(0, 500));
        net.mouse(A, -40, 0);
        net.drain(2);
        assert_eq!(net.pcs[A].holder(), Holder::Here);
        assert!(net.pcs[A].crossing().is_active());
        net.check();
    }

    #[test]
    fn both_mice_drive_the_one_pointer_and_either_takes_it_anywhere() {
        // A mouse and keyboard on both PCs. Each mouse in turn moves the pointer, which
        // stays one pointer, and each keyboard types where it is.
        for seed in 0..10 {
            let mut net = Net::new(&['a', 'b']);
            net.probe(seed);
            for round in 0..20 {
                let pc = if (seed + round) % 2 == 0 { A } else { B };
                let dx = if round % 3 == 0 { 700 } else { -500 };
                net.mouse(pc, dx, 0);
                net.tap(1 - pc, LETTER);
                if round % 4 == 0 {
                    net.drain(seed * 31 + round);
                }
            }
            net.drain(seed);
            net.check();
            net.probe(seed);
        }
    }

    #[test]
    fn a_mouse_unplugged_while_its_pc_is_away_leaves_nothing_stuck() {
        // Jeff's case: the pointer is on B from A's mouse, then A's mouse is unplugged and
        // plugged into B. B's own mouse and A's keyboard still work, and the pointer still
        // comes back to A.
        for seed in 0..10 {
            let mut net = Net::new(&['a', 'b']);
            net.pcs[B].mouse = false;
            a_crosses_to_b(&mut net);
            net.drain(seed);
            net.pcs[A].mouse = false;
            net.pcs[B].mouse = true;
            // A's keyboard types on B, where the pointer is.
            let before = net.pcs[B].typed.len();
            net.tap(A, LETTER);
            net.drain(seed);
            assert_eq!(net.pcs[B].typed.len(), before + 1);
            // B's mouse takes the pointer back to A, and A's keyboard follows it.
            for _ in 0..4 {
                net.mouse(B, -700, 0);
                net.drain(seed);
            }
            assert!(net.pcs[A].crossing().is_active());
            assert!(matches!(net.pcs[B].holder(), Holder::Away { peer, .. } if peer == fp('a')));
            net.check();
            net.probe(seed);
        }
    }

    #[test]
    fn a_keyboard_moved_between_pcs_types_where_the_pointer_is() {
        for seed in 0..10 {
            let mut net = Net::new(&['a', 'b']);
            // The mouse on A, the keyboard on B.
            net.pcs[A].keyboard = false;
            net.pcs[B].mouse = false;
            a_crosses_to_b(&mut net);
            net.drain(seed);
            net.mouse(A, -800, 0);
            net.drain(seed);
            assert!(net.pcs[A].crossing().is_active());
            // B's keyboard types on A, where the pointer is now.
            let before = net.pcs[A].typed.len();
            net.tap(B, LETTER);
            net.drain(seed);
            assert_eq!(net.pcs[A].typed.len(), before + 1);
            // Then the keyboard moves to A and the mouse to B.
            net.pcs[A].keyboard = true;
            net.pcs[B].keyboard = false;
            net.pcs[A].mouse = false;
            net.pcs[B].mouse = true;
            net.probe(seed);
        }
    }

    #[test]
    fn the_pointer_moves_through_every_screen_from_any_mouse() {
        for seed in 0..10 {
            let mut net = Net::new(&['a', 'b', 'c']);
            for pc in [A, B, C] {
                for _ in 0..12 {
                    net.mouse(pc, 600, 0);
                    net.drain(seed);
                }
                assert!(
                    net.pcs[C].crossing().is_active(),
                    "PC {pc}'s mouse reaches C"
                );
                for _ in 0..12 {
                    net.mouse(pc, -600, 0);
                    net.drain(seed);
                }
                assert!(
                    net.pcs[A].crossing().is_active(),
                    "PC {pc}'s mouse reaches A"
                );
                net.check();
            }
            net.probe(seed);
        }
    }

    #[test]
    fn mice_on_two_pcs_crossing_at_once_still_agree() {
        // Both users cross onto each other's PC before either hears the other.
        for seed in 0..20 {
            let mut net = Net::new(&['a', 'b']);
            a_crosses_to_b(&mut net);
            net.drain(seed);
            net.mouse(A, -700, 0);
            net.drain(seed);
            // A is active. B's mouse moves A's pointer while A's own mouse also does, both
            // pushing off opposite edges.
            net.pcs[A].pointer = pos(1900, 500);
            net.mouse(A, 50, 0);
            net.mouse(B, -2000, 0);
            net.mouse(B, 3000, 0);
            net.drain(seed);
            net.check();
            net.probe(seed);
        }
    }

    #[test]
    fn a_three_pc_race_converges_on_the_latest_activation() {
        for seed in 0..30 {
            let mut net = Net::new(&['a', 'b', 'c']);
            a_crosses_to_b(&mut net);
            let mut s = seed;
            // Some of it delivered, then C's user takes the pointer with the home key while
            // A's mouse moves it on toward C.
            for _ in 0..(seed % 4) {
                net.step(&mut s);
            }
            net.home_key(C);
            net.mouse(A, 2500, 0);
            for _ in 0..(seed % 3) {
                net.step(&mut s);
            }
            net.mouse(B, -300, 0);
            net.drain(seed);
            net.check();
            net.probe(seed);
        }
    }

    #[test]
    fn the_home_key_on_any_keyboard_makes_its_pc_active() {
        for seed in 0..10 {
            let mut net = Net::new(&['a', 'b', 'c']);
            a_crosses_to_b(&mut net);
            net.drain(seed);
            net.home_key(C);
            net.drain(seed);
            assert!(net.pcs[C].crossing().is_active());
            for pc in [A, B] {
                assert!(
                    matches!(net.pcs[pc].holder(), Holder::Away { peer, .. } if peer == fp('c'))
                );
            }
            net.check();
            // The Esc wasn't typed anywhere, and Ctrl and Alt were let go.
            assert!(!net.pcs.iter().any(|p| p.typed.contains(&ESC)));
            net.home_key(A);
            net.drain(seed);
            assert!(net.pcs[A].crossing().is_active());
            net.check();
            net.probe(seed);
        }
    }

    #[test]
    fn keys_held_on_the_active_pc_are_released_when_it_stops_being_active() {
        let mut net = Net::new(&['a', 'b', 'c']);
        a_crosses_to_b(&mut net);
        net.drain(1);
        net.captured(A, key(SHIFT, Press::Down));
        net.captured(C, key(CTRL, Press::Down));
        net.captured(C, left(Press::Down));
        net.drain(1);
        assert_eq!(net.pcs[B].held.len(), 3);
        // A's mouse takes the pointer on to C: B lets go of everything (R-INPUT-001).
        net.mouse(A, 2500, 0);
        net.drain(1);
        assert!(net.pcs[C].crossing().is_active());
        assert!(net.pcs[B].held.is_empty());
        // The keys still physically down come up later, and nothing goes down anywhere.
        net.captured(A, key(SHIFT, Press::Up));
        net.captured(C, key(CTRL, Press::Up));
        net.captured(C, left(Press::Up));
        net.drain(1);
        net.check();
    }

    #[test]
    fn a_pc_that_drops_releases_what_it_pressed_on_the_active_pc() {
        let mut net = Net::new(&['a', 'b', 'c']);
        a_crosses_to_b(&mut net);
        net.drain(1);
        net.captured(A, key(SHIFT, Press::Down));
        net.captured(C, key(CTRL, Press::Down));
        net.drain(1);
        assert_eq!(net.pcs[B].held.len(), 2);
        // A's JControl goes away: only what A pressed comes up on B; C's Ctrl stays down
        // until C lets go of it.
        net.drop_session(A, B, false);
        net.drop_session(A, C, false);
        assert_eq!(
            net.pcs[B].held,
            [Injected::Key(KeyEvent {
                key: CTRL,
                press: Press::Down
            })]
        );
        assert_eq!(net.pcs[A].holder(), Holder::Here);
        assert!(!net.pcs[A].capture.is_swallowing());
        net.captured(C, key(CTRL, Press::Up));
        net.drain(1);
        net.check();
        // A and the others each still work: A on its own, B and C together.
        net.probe(1);
    }

    #[test]
    fn the_active_pc_dropping_brings_every_input_home() {
        for seed in 0..10 {
            let mut net = Net::new(&['a', 'b', 'c']);
            a_crosses_to_b(&mut net);
            net.drain(seed);
            net.captured(A, key(SHIFT, Press::Down));
            net.drain(seed);
            net.drop_session(A, B, false);
            net.drop_session(C, B, false);
            for pc in [A, C] {
                assert_eq!(net.pcs[pc].holder(), Holder::Here);
                assert!(!net.pcs[pc].capture.is_swallowing());
                assert!(!net.pcs[pc].capture.is_pointer_hidden());
            }
            assert!(net.pcs[B].held.is_empty());
            net.drain(seed);
            net.check();
            // A and C carry on together: A's mouse makes C active, past B's gap.
            net.probe(seed);
            // B comes back, and joins at the next crossing.
            net.drop_session(A, B, true);
            net.drop_session(C, B, true);
            net.drain(seed);
            net.probe(seed);
        }
    }

    #[test]
    fn a_reconnect_mid_crossing_starts_afresh_and_works_again() {
        for seed in 0..10 {
            let mut net = Net::new(&['a', 'b']);
            a_crosses_to_b(&mut net);
            net.mouse(A, 10, 0);
            if seed % 2 == 0 {
                net.deliver(A, B);
            }
            // The session is replaced with what was in flight lost.
            net.drop_session(A, B, true);
            net.drain(seed);
            net.check();
            net.probe(seed);
        }
    }

    #[test]
    fn a_lost_capture_works_locally_and_releases_what_it_pressed() {
        let mut net = Net::new(&['a', 'b']);
        a_crosses_to_b(&mut net);
        net.drain(1);
        net.captured(A, key(SHIFT, Press::Down));
        net.drain(1);
        assert_eq!(net.pcs[B].held.len(), 1);
        // The secure desktop, or the compositor, takes A's input back.
        // The fake's own sink is gone, so the report is played here.
        net.pcs[A].capture.lose();
        net.captured(A, CapturedEvent::CaptureLost);
        net.drain(1);
        assert_eq!(net.pcs[A].holder(), Holder::Here);
        assert!(net.pcs[B].held.is_empty());
        net.check();
        // A's mouse still crosses, and makes B active again.
        net.probe(1);
    }

    #[test]
    fn after_a_lost_capture_or_a_dropped_session_every_device_joins_again_at_a_click() {
        for dropped in [false, true] {
            for seed in 0..10 {
                let mut net = Net::new(&['a', 'b']);
                a_crosses_to_b(&mut net);
                net.drain(seed);
                if dropped {
                    net.drop_session(A, B, true);
                } else {
                    net.pcs[A].capture.lose();
                    net.captured(A, CapturedEvent::CaptureLost);
                }
                net.drain(seed);
                // The user works on A with A's mouse, and types on the keyboard plugged into
                // B: it must type on A, where they clicked, not on B.
                net.captured(A, left(Press::Down));
                net.captured(A, left(Press::Up));
                net.drain(seed);
                assert!(net.pcs[A].crossing().is_active());
                assert_eq!(net.input_of(B), A);
                net.tap(B, ScanCode(0x001E));
                net.drain(seed);
                net.check();
                net.probe(seed);
            }
        }
    }

    #[test]
    fn pausing_a_pc_lets_its_devices_work_locally_and_the_rest_carry_on() {
        for seed in 0..10 {
            let mut net = Net::new(&['a', 'b', 'c']);
            a_crosses_to_b(&mut net);
            net.drain(seed);
            let mut out = Vec::new();
            net.pcs[B].forwarding.set_paused(true, &mut out);
            net.pcs[B].observe();
            net.post(B, out);
            net.drain(seed);
            for pc in [A, C] {
                assert_eq!(net.pcs[pc].holder(), Holder::Here);
            }
            assert!(!net.pcs[B].crossing().is_active());
            net.check();
            net.probe(seed);
            let mut out = Vec::new();
            net.pcs[B].forwarding.set_paused(false, &mut out);
            net.pcs[B].observe();
            net.post(B, out);
            net.drain(seed);
            net.probe(seed);
        }
    }

    #[test]
    fn input_from_a_pc_that_missed_an_activation_catches_it_up() {
        let mut net = Net::new(&['a', 'b', 'c']);
        a_crosses_to_b(&mut net);
        net.drain(1);
        // C hears nothing of C's own home key's activation reaching A: the message to A is
        // lost, and B, which passes it on, hears it after A has typed.
        net.home_key(C);
        net.flight
            .iter_mut()
            .filter(|(f, t, _)| *f == C && *t == A)
            .for_each(|(_, _, q)| q.clear());
        net.deliver(C, B);
        net.flight
            .iter_mut()
            .filter(|(f, t, _)| *f == B && *t == A)
            .for_each(|(_, _, q)| q.clear());
        // A still sends to B, which tells A where things stand.
        net.tap(A, LETTER);
        net.drain(1);
        assert!(matches!(net.pcs[A].holder(), Holder::Away { peer, .. } if peer == fp('c')));
        net.check();
        net.probe(1);
    }

    #[test]
    fn random_use_of_every_device_never_sticks() {
        // Mice and keyboards on every PC, unplugged and plugged in, used at once, with the
        // home key, lost captures, pauses and session drops, every message delivered in a
        // random order: once it settles, everything agrees and everything still works.
        for seed in 0..60_u64 {
            let mut net = Net::new(&['a', 'b', 'c']);
            let mut s = seed.wrapping_add(17);
            for _ in 0..300 {
                let pc = usize::try_from(next(&mut s) >> 60).expect("fits") % 3;
                match next(&mut s) >> 59 {
                    0..=9 => {
                        let dx = i32::try_from(next(&mut s) >> 54).expect("fits") - 512;
                        net.mouse(pc, dx * 4, 0);
                    }
                    10..=14 => net.tap(pc, LETTER),
                    15..=16 => {
                        let press = if next(&mut s).is_multiple_of(2) {
                            Press::Down
                        } else {
                            Press::Up
                        };
                        if net.pcs[pc].keyboard {
                            net.captured(pc, key(SHIFT, press));
                        }
                    }
                    17..=18 => {
                        if net.pcs[pc].mouse {
                            let press = if next(&mut s).is_multiple_of(2) {
                                Press::Down
                            } else {
                                Press::Up
                            };
                            net.captured(pc, left(press));
                        }
                    }
                    19 => net.pcs[pc].mouse = !net.pcs[pc].mouse,
                    20 => net.pcs[pc].keyboard = !net.pcs[pc].keyboard,
                    21 => {
                        if net.pcs[pc].keyboard {
                            net.home_key(pc);
                        }
                    }
                    22 => {
                        if net.pcs[pc].capture.is_swallowing() {
                            net.pcs[pc].capture.lose();
                            net.captured(pc, CapturedEvent::CaptureLost);
                        }
                    }
                    23 => {
                        let other = (pc + 1) % 3;
                        net.drop_session(pc, other, true);
                    }
                    24 => {
                        let paused = !net.pcs[pc].crossing().is_paused();
                        let mut out = Vec::new();
                        net.pcs[pc].forwarding.set_paused(paused, &mut out);
                        net.pcs[pc].observe();
                        net.post(pc, out);
                    }
                    _ => {
                        for _ in 0..(next(&mut s) % 6) {
                            net.step(&mut s);
                        }
                    }
                }
            }
            // Everything settles: every key and button comes up, every device is plugged
            // in again, every pause ends.
            for pc in 0..3 {
                net.pcs[pc].mouse = true;
                net.pcs[pc].keyboard = true;
                net.captured(pc, key(SHIFT, Press::Up));
                net.captured(pc, left(Press::Up));
                if net.pcs[pc].crossing().is_paused() {
                    let mut out = Vec::new();
                    net.pcs[pc].forwarding.set_paused(false, &mut out);
                    net.pcs[pc].observe();
                    net.post(pc, out);
                }
            }
            net.drain(seed);
            net.check();
            net.probe(seed);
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
    fn stopping_takes_the_input_home_and_tells_the_active_pc() {
        let mut net = Net::new(&['a', 'b']);
        a_crosses_to_b(&mut net);
        net.captured(A, key(SHIFT, Press::Down));
        net.drain(1);
        assert_eq!(net.pcs[B].held.len(), 1);
        let mut out = Vec::new();
        net.pcs[A].forwarding.stop(&mut out);
        net.pcs[A].observe();
        assert!(!net.pcs[A].capture.is_running());
        assert!(!net.pcs[A].capture.is_pointer_hidden());
        net.post(A, out);
        net.drain(1);
        assert!(net.pcs[B].held.is_empty());
    }

    #[test]
    fn stopping_the_active_pc_sends_every_input_home() {
        let mut net = Net::new(&['a', 'b']);
        a_crosses_to_b(&mut net);
        net.drain(1);
        let mut out = Vec::new();
        net.pcs[B].forwarding.stop(&mut out);
        net.pcs[B].observe();
        net.post(B, out);
        net.drain(1);
        assert_eq!(net.pcs[A].holder(), Holder::Here);
        assert!(!net.pcs[A].capture.is_swallowing());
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
        net.captured(A, CapturedEvent::PointerAt(pos(1800, 500)));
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
    /// A on B's screen, 50 pixels in from the edge: B is the active PC, and where its pointer
    /// started.
    fn away_on_b() -> (Net, Position) {
        let mut net = Net::new(&['a', 'b']);
        net.mouse(A, 900, 0);
        net.mouse(A, 100, 0);
        net.drain(1);
        net.mouse(A, 50, 0);
        net.drain(1);
        assert_eq!(net.pcs[B].holder(), Holder::Here);
        assert!(net.pcs[A].capture.is_swallowing());
        let start = net.pcs[B].pointer;
        (net, start)
    }

    #[test]
    fn late_echoes_never_pull_the_pointer_back() {
        // A fast mouse, a slow injection or a burst from the network puts the active PC many
        // moves ahead of their echoes. Each echo used to be taken for another program's move
        // once more than 32 were waiting, which put the pointer back there: at 100 waiting,
        // half the motion was lost.
        for waiting in [1, 32, 33, 100, 1024, 1025, 1500] {
            let (mut net, start) = away_on_b();
            let mut moves = VecDeque::new();
            for _ in 0..waiting {
                net.mouse(A, 1, 0);
                net.drain(1);
                moves.push_back(net.pcs[B].pointer);
            }
            // The echoes come back one by one while the mouse keeps moving.
            let mut moved = waiting;
            while let Some(echo) = moves.pop_front() {
                net.captured(B, CapturedEvent::InjectedAt(echo));
                if moved < 1500 {
                    net.mouse(A, 1, 0);
                    net.drain(1);
                    moves.push_back(net.pcs[B].pointer);
                    moved += 1;
                }
                assert_eq!(
                    net.pcs[B].pointer,
                    pos(start.x + moved, start.y),
                    "{waiting} waiting"
                );
            }
            net.check();
        }
    }

    #[test]
    fn another_programs_move_counts_again_once_the_echoes_catch_up() {
        let (mut net, start) = away_on_b();
        // Far more moves than are remembered, none echoed: a helper on another desktop
        // injected them, so the capture never saw them.
        for _ in 0..1100 {
            net.mouse(A, 1, 0);
            net.drain(1);
        }
        let ahead = pos(start.x + 1100, start.y);
        assert_eq!(net.pcs[B].pointer, ahead);
        // A move not recognised may be one of the forgotten echoes: the pointer stays.
        net.captured(B, CapturedEvent::InjectedAt(pos(start.x + 3, start.y)));
        net.mouse(A, 1, 0);
        net.drain(1);
        assert_eq!(net.pcs[B].pointer, pos(ahead.x + 1, ahead.y));
        // An echo that reports only the latest position, as X11's does, is recognised, and
        // with it every older one is done with.
        net.captured(B, CapturedEvent::InjectedAt(pos(ahead.x + 1, ahead.y)));
        // So another program's move counts again: the next motion starts from it.
        net.captured(B, CapturedEvent::InjectedAt(pos(700, 300)));
        net.mouse(A, 1, 0);
        net.drain(1);
        assert_eq!(net.pcs[B].pointer, pos(701, 300));
        net.check();
    }

    #[test]
    fn echoes_that_never_come_are_given_up_when_the_pointer_leaves() {
        let (mut net, start) = away_on_b();
        // More moves than are remembered, and no echo ever: B stops trusting moves it
        // doesn't recognise.
        for _ in 0..1100 {
            net.mouse(A, 1, 0);
            net.drain(1);
        }
        net.captured(B, CapturedEvent::InjectedAt(pos(700, 300)));
        net.mouse(A, 1, 0);
        net.drain(1);
        assert_eq!(net.pcs[B].pointer, pos(start.x + 1101, start.y));
        // The pointer goes back to A and comes to B again.
        net.mouse(A, -3000, 0);
        net.drain(1);
        assert_eq!(net.pcs[A].holder(), Holder::Here);
        net.mouse(A, 3000, 0);
        net.drain(1);
        assert!(net.pcs[A].capture.is_swallowing());
        // Another program's move on B counts again: the next motion starts from it.
        net.captured(B, CapturedEvent::InjectedAt(pos(700, 300)));
        net.mouse(A, 1, 0);
        net.drain(1);
        assert_eq!(net.pcs[B].pointer, pos(701, 300));
        net.check();
    }

    #[test]
    fn the_active_pcs_own_mouse_counts_while_echoes_are_behind() {
        let (mut net, start) = away_on_b();
        for _ in 0..1100 {
            net.mouse(A, 1, 0);
            net.drain(1);
        }
        assert_eq!(net.pcs[B].pointer, pos(start.x + 1100, start.y));
        // B's own mouse moves its pointer: that is where it is, echoes behind or not.
        net.captured(B, CapturedEvent::PointerAt(pos(400, 200)));
        net.mouse(A, 2, 3);
        net.drain(1);
        assert_eq!(net.pcs[B].pointer, pos(402, 203));
        net.check();
    }

    fn motion(dx: i32, dy: i32) -> PointerMotion {
        PointerMotion { dx, dy }
    }

    #[test]
    fn merging_takes_only_the_run_of_motion_at_the_front() {
        let as_motion = |next: &CapturedEvent| match next {
            CapturedEvent::Motion(more) => Some(*more),
            _ => None,
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        // Nothing waiting: the motion as it came.
        assert_eq!(
            merge_motion(motion(1, -1), &mut rx, as_motion),
            (motion(1, -1), None)
        );
        for event in [
            CapturedEvent::Motion(motion(2, 0)),
            CapturedEvent::Motion(motion(-5, 4)),
            left(Press::Down),
            CapturedEvent::Motion(motion(7, 7)),
        ] {
            tx.send(event).expect("sends");
        }
        // The run up to the button, which is handed back to be handled next.
        assert_eq!(
            merge_motion(motion(1, -1), &mut rx, as_motion),
            (motion(-2, 3), Some(left(Press::Down)))
        );
        // The motion behind the button is still waiting, in its place.
        assert_eq!(rx.try_recv(), Ok(CapturedEvent::Motion(motion(7, 7))));
        // A sum past what fits stops at the limit instead of wrapping.
        tx.send(CapturedEvent::Motion(motion(i32::MAX, i32::MIN)))
            .expect("sends");
        assert_eq!(
            merge_motion(motion(5, -5), &mut rx, as_motion),
            (motion(i32::MAX, i32::MIN), None)
        );
    }

    #[tokio::test]
    async fn spawned_forwarding_merges_a_backlog_of_motion_and_loses_none() {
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
        handle(A).connected(fp('b'));
        handle(B).connected(fp('a'));
        let (a_capture, _) = &fakes[A];
        let (_, b_inject) = &fakes[B];
        a_capture.emit(CapturedEvent::PointerAt(pos(1900, 500)));
        a_capture.emit(CapturedEvent::PointerAt(pos(1919, 500)));
        let mut seen = Vec::new();
        eventually(|| {
            seen.extend(b_inject.take());
            seen.contains(&Injected::MoveTo(pos(0, 500)))
        })
        .await;

        // A backlog on the receiving side: everything is queued before B's task runs again,
        // since nothing here waits. Each run of motion lands as one move, and the button
        // stays between the two runs.
        let press = |press| {
            Input::Button(ButtonEvent {
                button: Button::Left,
                press,
            })
        };
        for _ in 0..50 {
            handle(B).received(fp('a'), Input::Motion(motion(1, 0)));
        }
        handle(B).received(fp('a'), press(Press::Down));
        for _ in 0..50 {
            handle(B).received(fp('a'), Input::Motion(motion(0, 1)));
        }
        handle(B).received(fp('a'), press(Press::Up));
        let mut seen = Vec::new();
        eventually(|| {
            seen.extend(b_inject.take());
            seen.len() >= 4
        })
        .await;
        assert_eq!(
            seen,
            [
                Injected::MoveTo(pos(50, 500)),
                Injected::Button(ButtonEvent {
                    button: Button::Left,
                    press: Press::Down,
                }),
                Injected::MoveTo(pos(50, 550)),
                Injected::Button(ButtonEvent {
                    button: Button::Left,
                    press: Press::Up,
                }),
            ]
        );

        // And on the sending side: however A's motion is merged on its way, B's pointer ends
        // where A's mouse put it.
        for _ in 0..300 {
            assert!(a_capture.emit(CapturedEvent::Motion(motion(1, -1))));
        }
        let mut moves = Vec::new();
        eventually(|| {
            moves.extend(b_inject.take());
            moves.last() == Some(&Injected::MoveTo(pos(350, 250)))
        })
        .await;
        assert!(moves.len() <= 300);

        for i in [A, B] {
            handle(i).stop();
        }
        for task in tasks {
            task.await.expect("the task ends");
        }
    }
}
