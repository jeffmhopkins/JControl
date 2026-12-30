//! Edge crossing: which PC is active, the one the shared pointer is on, handing it to a peer
//! at a crossing edge, and taking it back.
//!
//! [`Crossing`] is the state machine, with no I/O: it takes what happened (the local mouse and
//! keyboard, a peer's input message, a session opening or closing, a new layout) and answers
//! with [`Effect`]s, which [`session::input`](crate::session::input) carries out on the
//! platform and the control stream. Each PC runs its own.
//!
//! **One shared pointer.** Every connected PC keeps the same view of which PC is *active*:
//! the one the pointer is on. Every other PC's mouse and keyboard drive the active PC, so a
//! mouse or keyboard on any PC, plugged in, unplugged or moved between them, works wherever
//! the pointer is, and none is left driving a PC the others think is idle. From that view
//! alone each PC knows what to do with its own input ([`Holder`]):
//!
//! - **[`Holder::Here`]**: this PC's own mouse and keyboard work locally. Either this PC is
//!   the active one, and the input every other PC sends it is played here too, or it is on
//!   its own for now (paused, its session with the active PC closed, or its capture lost):
//!   then a peer's input is not played here, and its own pointer is the only one here.
//!   When the pointer pushes past an edge where the layout puts a connected peer's monitor
//!   ([`Layout::cross`]), whether this PC's own mouse moved it or a peer's, every key and
//!   button held here is released, and that peer becomes the active one.
//! - **[`Holder::Away`]**: a peer is active, and this PC's mouse and keyboard drive it: local
//!   input is swallowed and sent to it as [`Input`] messages.
//!
//! **Agreeing.** A PC that makes a peer active, or itself, sends [`Input::Active`] to every
//! PC it is connected to, with a [`Stamp`]: one more than the highest it has seen, with
//! itself as the tie-break. A PC that hears a stamp later than its own takes it and passes it
//! on to its other peers, and ignores any other, so every PC ends with the same, latest
//! activation, however the messages crossed, and two PCs that both act at once still agree.
//! A PC that hears input while it is not active answers the sender, once per activation,
//! with the activation it holds, so a PC that missed one catches up at its next keystroke.
//!
//! **Taking the pointer back.** [`HOME_KEY`] (`Ctrl+Alt+Esc`) on any PC's keyboard makes
//! that PC the active one at once, whatever the peers do: a PC that never answers, or another
//! program fighting over the pointer (such as Mouse Without Borders), can't strand it there.
//! The `Esc` press isn't forwarded; the `Ctrl` and `Alt` the active PC already got are
//! released there when it stops being active. A local capture that stops swallowing by
//! itself ([`CapturedEvent::CaptureLost`]) leaves this PC on its own: its input is local
//! again, and every key and button it pressed on the active PC comes up there. Whenever a
//! PC's input stops going to a peer, for any reason, it sends that peer the `Up` of each
//! `Down` it sent, so nothing stays held there even if that peer stays active
//! (R-INPUT-001).
//!
//! **Joining again.** A PC whose input came home although nobody chose it, because its
//! capture was lost (the lock screen, an admin prompt) or its session with the active PC
//! dropped, works on its own only until its user acts there. The first key or button pressed
//! on it once the active PC is connected makes it the active PC, as the home key would, so a
//! mouse on one PC and a keyboard on another don't keep driving different PCs. Moving the
//! mouse alone doesn't: a bumped desk must not take the pointer from where it is in use.
//!
//! **Pointer visibility** ([`Visibility`]) is each PC's own, worked out from its [`Holder`]:
//! hidden while [`Holder::Away`], and while [`Holder::Here`] left to the OS, but kept shown
//! on the active PC while a peer is connected, so a PC with no mouse of its own still shows
//! the pointer peers move. No message hides or shows a pointer, so no message lost or late
//! can leave one hidden on the PC in use.
//!
//! **Software moves.** Only the local mouse crosses edges ([`CapturedEvent::PointerAt`]). A
//! move software made ([`CapturedEvent::InjectedAt`]), JControl's own or another program's,
//! only tells the active PC where its pointer is now.
//!
//! **Pause.** While this PC is paused ([`Crossing::set_paused`]) it is on its own, and no
//! peer makes it active: pausing takes its pointer home if it was away, and every connected
//! peer is told with [`Input::Paused`], and so is a peer whose session opens while paused. A
//! PC whose input went to a PC that paused works on its own again.
//!
//! **Sessions.** A session that opens or closes resets whatever this PC had with that peer:
//! a PC away at it comes home where its pointer left, and what it pressed here is released
//! (R-INPUT-001). A new session doesn't take a PC's input: each side sends the activation it
//! holds ([`Input::Current`]), which a PC that is active, or whose input goes to a peer, acts
//! on like any later activation, and a PC on its own only keeps, joining when the pointer next
//! crosses.
//!
//! **Command and Ctrl.** While this PC's keyboard drives a peer of the other kind, one a Mac
//! and the other not, Command and Ctrl swap on their way to it, unless that peer's switch is
//! off ([`swap`], ADR-0023).

pub mod swap;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet, VecDeque};

use jc_proto::msg::Platform;

use jc_proto::msg::{
    Activation, Button, ButtonEvent, Input, KeyEvent, Monitor, PointerMotion, Position, Press,
    ScanCode, Stamp, Wheel,
};

use crate::layout::{Layout, Side};
use crate::platform::CapturedEvent;
use crate::settings::Fingerprint;
use swap::KeySwap;

/// How many of the pointer moves this PC injected are remembered, to recognise their echo
/// from the local capture ([`CapturedEvent::InjectedAt`]): an echo arriving late must not
/// move the pointer back to where it was. A fast mouse sends thousands of moves a second and
/// their echoes come back through the capture's queue, so this PC can be hundreds of moves
/// ahead of them for a moment. Past this many, [`Crossing::take_echo`] stops trusting a move
/// it doesn't recognise until one it does comes back.
const ECHOES: usize = 1024;

/// How far past this PC's clock a peer's activation may be counted and still be taken. One
/// is counted per crossing, so honest PCs never come near it.
const MAX_STAMP_STEP: u64 = 1 << 32;

/// What is left over from a peer's motion scaled down onto a monitor at a lower display
/// scale ([`Crossing::slowed`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Slowed {
    /// Whose mouse, this PC's monitor's scale and that PC's, both in percent. The rest is
    /// only good for the same three.
    ratio: (Fingerprint, i64, i64),
    /// The motion not yet played, across and down, in pixels times that PC's scale.
    rest: (i64, i64),
}

/// The key that, with `Ctrl` and `Alt` held, makes this PC the active one: `Esc`
/// ([module docs](self)).
pub const HOME_KEY: ScanCode = ScanCode(0x0001);

/// `Ctrl`, left then right.
const CTRL: [ScanCode; 2] = [ScanCode(0x001D), ScanCode(0xE01D)];

/// `Alt`, left then right (`AltGr`).
const ALT: [ScanCode; 2] = [ScanCode(0x0038), ScanCode(0xE038)];

/// Where this PC's own mouse and keyboard go, as this PC sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Holder {
    /// They work on this PC: it is the active one, or it is on its own for now.
    Here,
    /// They drive `peer`, the active PC.
    Away {
        /// The active PC.
        peer: Fingerprint,
        /// Where this PC's pointer left its desktop, where it comes back if nowhere better.
        from: Position,
    },
}

/// This PC's own pointer state, set from its [`Holder`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Visibility {
    /// Local input reaches no local app ([`InputCapture::set_swallow`](crate::platform::InputCapture::set_swallow)).
    pub swallow: bool,
    /// The local pointer is hidden, since it is on another PC
    /// ([`InputCapture::set_pointer_hidden`](crate::platform::InputCapture::set_pointer_hidden)).
    pub hidden: bool,
    /// The pointer is kept shown, since peers may move it here
    /// ([`InputInject::set_pointer_shown`](crate::platform::InputInject::set_pointer_shown)).
    pub shown: bool,
}

/// What the state machine asks for, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Effect {
    /// Send `input` to `to` on the control stream.
    Send {
        /// The peer.
        to: Fingerprint,
        /// The message.
        input: Input,
    },
    /// Bring the platform to [`Crossing::visibility`] now, before the effects after this one.
    ApplyVisibility,
    /// Move this PC's pointer here.
    MoveTo(Position),
    /// Press or release a button on this PC.
    Button(ButtonEvent),
    /// Turn the wheel on this PC.
    Wheel(Wheel),
    /// Press or release a key on this PC.
    Key(KeyEvent),
    /// Release every key and button a peer pressed on this PC
    /// ([`HeldInput::release_all`](crate::platform::HeldInput::release_all)).
    ReleaseInjected,
}

/// Keys and buttons held down, in the order they were pressed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Pressed {
    keys: Vec<ScanCode>,
    buttons: Vec<Button>,
}

impl Pressed {
    /// Records a key; returns whether an `Up` matched one held.
    fn key(&mut self, event: KeyEvent) -> bool {
        track(&mut self.keys, event.key, event.press)
    }

    /// Records a button; returns whether an `Up` matched one held.
    fn button(&mut self, event: ButtonEvent) -> bool {
        track(&mut self.buttons, event.button, event.press)
    }

    /// An `Up` for each one held, keys then buttons, each in reverse order, so modifiers come
    /// up last; afterwards nothing is held.
    fn release(&mut self, effects: &mut Vec<Effect>) {
        for key in self.keys.drain(..).rev() {
            effects.push(Effect::Key(KeyEvent {
                key,
                press: Press::Up,
            }));
        }
        for button in self.buttons.drain(..).rev() {
            effects.push(Effect::Button(ButtonEvent {
                button,
                press: Press::Up,
            }));
        }
    }

    /// Whether `Ctrl` and `Alt` are both held.
    fn ctrl_alt(&self) -> bool {
        let held = |keys: [ScanCode; 2]| self.keys.iter().any(|k| keys.contains(k));
        held(CTRL) && held(ALT)
    }

    fn clear(&mut self) {
        self.keys.clear();
        self.buttons.clear();
    }
}

/// Holds `item` on `Down`, lets go of it on `Up`. Returns whether it should be passed on:
/// every `Down` (a held key's auto-repeat included), and an `Up` only for one held.
fn track<T: PartialEq>(held: &mut Vec<T>, item: T, press: Press) -> bool {
    match press {
        Press::Down => {
            if !held.contains(&item) {
                held.push(item);
            }
            true
        }
        Press::Up => {
            let before = held.len();
            held.retain(|h| *h != item);
            held.len() != before
        }
    }
}

/// The crossing state machine of one PC. See the [module docs](self).
#[derive(Debug, Clone)]
pub struct Crossing {
    me: Fingerprint,
    layout: Layout,
    connected: HashSet<Fingerprint>,
    holder: Holder,
    /// The active PC, from the latest activation this PC holds; `None` before any.
    active: Option<Fingerprint>,
    /// The latest activation's stamp; `None` before any.
    stamp: Option<Stamp>,
    /// The highest stamp count seen, from any activation.
    clock: u64,
    /// The peers told the activation this PC holds since it last changed, after sending
    /// input here while this PC wasn't active ([module docs](self)).
    told: HashSet<Fingerprint>,
    /// Where the pointer is on this PC's desktop, while [`Holder::Here`].
    last_at: Option<Position>,
    /// While [`Holder::Here`], the keys and buttons the user holds that reached local apps;
    /// while [`Holder::Away`], the ones whose `Down` went to the active PC.
    pressed: Pressed,
    /// While [`Holder::Here`], the keys and buttons each peer pressed on this PC.
    injected: HashMap<Fingerprint, Pressed>,
    /// The part of a pixel left over from a peer's motion that was scaled down
    /// ([`Crossing::slowed`]).
    slowed: Option<Slowed>,
    /// Pointer moves this PC injected whose echo the capture hasn't reported yet.
    echoes: VecDeque<Position>,
    /// A move was dropped from `echoes` before its echo came back, and no echo has been
    /// recognised since: a move this PC doesn't recognise may be that echo, so it is not
    /// taken for another program's.
    echo_forgotten: bool,
    /// This PC's input came home by itself, from a lost capture or a dropped session, so the
    /// next key or button pressed here makes this PC the active one ([module docs](self)).
    rejoin: bool,
    /// Whether this PC paused sharing.
    paused: bool,
    /// The connected peers that said they paused sharing.
    paused_peers: HashSet<Fingerprint>,
    /// Command and Ctrl for the keys going to peers.
    keys: KeySwap,
}

impl Crossing {
    /// The state machine of the PC `me`, with its input local, in `layout`, which places
    /// this PC too. No peer is connected yet.
    #[must_use]
    pub fn new(me: Fingerprint, layout: Layout) -> Self {
        Self {
            me,
            layout,
            connected: HashSet::new(),
            holder: Holder::Here,
            active: None,
            stamp: None,
            clock: 0,
            told: HashSet::new(),
            last_at: None,
            pressed: Pressed::default(),
            injected: HashMap::new(),
            slowed: None,
            echoes: VecDeque::new(),
            echo_forgotten: false,
            rejoin: false,
            paused: false,
            paused_peers: HashSet::new(),
            keys: KeySwap::new(Platform::ours()),
        }
    }

    /// The same state machine on a PC running `platform`, rather than this build's own.
    #[must_use]
    pub fn on_platform(mut self, platform: Platform) -> Self {
        self.keys = KeySwap::new(platform);
        self
    }

    /// The platform this PC runs.
    #[must_use]
    pub const fn platform(&self) -> Platform {
        self.keys.mine()
    }

    /// `peer` runs `platform`, as it said behind its hello. Call it as its session opens.
    pub fn set_peer_platform(&mut self, peer: Fingerprint, platform: Platform) {
        self.keys.set_platform(peer, platform);
    }

    /// Turns `peer`'s Command and Ctrl switch on or off. It is on until turned off.
    pub fn set_command_ctrl_swap(&mut self, peer: Fingerprint, on: bool) {
        self.keys.set_on(peer, on);
    }

    /// Whether Command and Ctrl swap on their way to `peer` now.
    #[must_use]
    pub fn swaps_command_ctrl(&self, peer: &Fingerprint) -> bool {
        self.keys.swaps(peer)
    }

    /// Whether this PC paused sharing.
    #[must_use]
    pub const fn is_paused(&self) -> bool {
        self.paused
    }

    /// The connected peers that said they paused sharing.
    #[must_use]
    pub const fn paused_peers(&self) -> &HashSet<Fingerprint> {
        &self.paused_peers
    }

    /// Where this PC's own mouse and keyboard go.
    #[must_use]
    pub const fn holder(&self) -> Holder {
        self.holder
    }

    /// The active PC, as this PC last heard; `None` before any PC was made active.
    #[must_use]
    pub const fn active(&self) -> Option<Fingerprint> {
        self.active
    }

    /// The stamp of the activation this PC holds; `None` before any.
    #[must_use]
    pub const fn stamp(&self) -> Option<Stamp> {
        self.stamp
    }

    /// Whether this PC is the active one, so peers' input is played here.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.holder == Holder::Here && self.active == Some(self.me) && !self.paused
    }

    /// The pointer visibility this PC needs now.
    #[must_use]
    pub fn visibility(&self) -> Visibility {
        match self.holder {
            Holder::Here => Visibility {
                swallow: false,
                hidden: false,
                shown: self.is_active() && !self.connected.is_empty(),
            },
            Holder::Away { .. } => Visibility {
                swallow: true,
                hidden: true,
                shown: false,
            },
        }
    }

    /// The layout crossings follow.
    #[must_use]
    pub const fn layout(&self) -> &Layout {
        &self.layout
    }

    /// The peers a session is open with.
    #[must_use]
    pub const fn connected_peers(&self) -> &HashSet<Fingerprint> {
        &self.connected
    }

    // ---- The local mouse and keyboard ---------------------------------------------------

    /// The local mouse or keyboard did something.
    pub fn captured(&mut self, event: CapturedEvent, effects: &mut Vec<Effect>) {
        match (self.holder, event) {
            (Holder::Here, CapturedEvent::PointerAt(at)) => self.pointer_at(at, effects),
            (Holder::Here, CapturedEvent::InjectedAt(at)) => {
                // An echo of this PC's own move is older than where the pointer is now; any
                // other move is another program's, and the pointer is there now.
                if !self.take_echo(at) {
                    self.last_at = Some(at);
                }
            }
            (Holder::Here, CapturedEvent::Key(key)) => {
                if key.key == HOME_KEY && key.press == Press::Down && self.pressed.ctrl_alt() {
                    // The home key makes this PC the active one, afresh even if it already
                    // is, so every peer hears it.
                    self.take_over(effects);
                } else {
                    self.join_on(key.press, effects);
                }
                self.pressed.key(key);
            }
            (Holder::Here, CapturedEvent::Button(button)) => {
                self.join_on(button.press, effects);
                self.pressed.button(button);
            }
            (Holder::Away { from, .. }, CapturedEvent::CaptureLost) => {
                // The local pointer is already shown and local again: this PC is on its own,
                // and what it pressed on the active PC comes up there.
                self.come_home(from, effects);
                self.rejoin = true;
            }
            (Holder::Away { peer, .. }, event) => self.forward(peer, event, effects),
            // Here, the wheel does nothing to the crossing, and the capture is local already.
            (Holder::Here, _) => {}
        }
    }

    /// While away: the event goes to the active PC. An `Up` goes only for a `Down` that went.
    fn forward(&mut self, peer: Fingerprint, event: CapturedEvent, effects: &mut Vec<Effect>) {
        if let CapturedEvent::Key(key) = event
            && key.key == HOME_KEY
            && key.press == Press::Down
            && self.pressed.ctrl_alt()
        {
            self.take_over(effects);
            return;
        }
        let input = match event {
            CapturedEvent::Motion(motion) => Input::Motion(motion),
            CapturedEvent::Wheel(wheel) => Input::Wheel(wheel),
            CapturedEvent::Key(key) if self.pressed.key(key) => {
                Input::Key(self.keys.going_to(&peer, key))
            }
            CapturedEvent::Button(button) if self.pressed.button(button) => Input::Button(button),
            CapturedEvent::PointerAt(at) | CapturedEvent::InjectedAt(at) => {
                self.take_echo(at);
                return;
            }
            // A lost capture is handled before forwarding ([`Crossing::captured`]).
            CapturedEvent::Key(_) | CapturedEvent::Button(_) | CapturedEvent::CaptureLost => {
                return;
            }
        };
        effects.push(Effect::Send { to: peer, input });
    }

    /// The local mouse moved the pointer to `at`: cross if it pushed past an edge onto a
    /// connected peer.
    fn pointer_at(&mut self, at: Position, effects: &mut Vec<Effect>) {
        // A capture may report a point past the desktop's edge; the pointer itself is on it.
        let Some(before) = self.last_at.replace(self.onto_own(at)) else {
            return;
        };
        if self.paused {
            return;
        }
        let Some(pc) = self.layout.pc(&self.me) else {
            return;
        };
        let monitors = pc.monitors();
        // A capture that reports where the pointer would go, past the desktop's edge, pushes
        // from the pixel it was clamped to; one that reports the clamped pixel pushes the way
        // it was moving.
        let (edge, sides) = if on(monitors, at) {
            (
                at,
                toward(
                    i64::from(at.x) - i64::from(before.x),
                    i64::from(at.y) - i64::from(before.y),
                ),
            )
        } else {
            let Some(edge) = clamp_into(monitors, before, at) else {
                return;
            };
            (
                edge,
                toward(
                    i64::from(at.x) - i64::from(edge.x),
                    i64::from(at.y) - i64::from(edge.y),
                ),
            )
        };
        for side in sides.into_iter().flatten() {
            if let Some(hop) = self.layout.cross(&self.me, edge, side)
                && hop.to.pc != self.me
                && self.can_enter(hop.to.pc)
            {
                self.last_at = Some(edge);
                self.make_active(hop.to.pc, Some(hop.at), effects);
                return;
            }
        }
    }

    // ---- Activations --------------------------------------------------------------------

    /// This PC makes `pc` the active one, with the pointer landing at `at` on it: a new
    /// stamp, sent to every connected peer, and taken here.
    fn make_active(&mut self, pc: Fingerprint, at: Option<Position>, effects: &mut Vec<Effect>) {
        self.clock = self.clock.saturating_add(1);
        let activation = Activation {
            pc,
            at,
            stamp: Stamp {
                seq: self.clock,
                by: self.me,
            },
        };
        for to in self.peers_sorted() {
            effects.push(Effect::Send {
                to,
                input: Input::Active(activation),
            });
        }
        self.adopt(activation, effects);
    }

    /// This PC takes the pointer: it becomes the active one where its own pointer is.
    fn take_over(&mut self, effects: &mut Vec<Effect>) {
        if self.paused {
            return;
        }
        self.make_active(self.me, None, effects);
    }

    /// The user pressed or released a key or button here: a press takes the pointer if this
    /// PC's input came home by itself and the active PC can hear it.
    fn join_on(&mut self, press: Press, effects: &mut Vec<Effect>) {
        if self.rejoin
            && press == Press::Down
            && self.active.is_some_and(|active| self.can_enter(active))
        {
            self.take_over(effects);
        }
    }

    /// `from` sent `activation`: a later one than this PC holds is taken and passed on.
    fn activation_from(
        &mut self,
        from: Fingerprint,
        activation: Activation,
        effects: &mut Vec<Effect>,
    ) {
        if self.implausible(activation) {
            return;
        }
        self.clock = self.clock.max(activation.stamp.seq);
        if self.stamp.is_some_and(|held| held >= activation.stamp) {
            return;
        }
        for to in self.peers_sorted() {
            if to != from && to != activation.stamp.by {
                effects.push(Effect::Send {
                    to,
                    input: Input::Active(activation),
                });
            }
        }
        if self.paused && activation.pc == self.me {
            // Made before its maker heard this PC paused: tell it again, so its input
            // stops coming here.
            effects.push(Effect::Send {
                to: from,
                input: Input::Paused(true),
            });
        }
        self.adopt(activation, effects);
    }

    /// `from`'s session opened and it holds `activation`. A later one than this PC holds is
    /// taken, but only a PC that is active, or whose input goes to a peer, acts on it: one
    /// whose input works locally on its own keeps it local ([`Input::Current`]).
    fn current_from(
        &mut self,
        from: Fingerprint,
        activation: Activation,
        effects: &mut Vec<Effect>,
    ) {
        if self.implausible(activation) {
            return;
        }
        if self.holder == Holder::Here && !self.is_active() {
            self.clock = self.clock.max(activation.stamp.seq);
            if self.stamp.is_none_or(|held| held < activation.stamp) {
                self.stamp = Some(activation.stamp);
                self.active = Some(activation.pc);
                self.told.clear();
            }
            return;
        }
        self.activation_from(from, activation, effects);
    }

    /// An activation counted so far past this PC's clock that no run of crossings reached it:
    /// taking it would push every clock toward `u64::MAX`, where a new activation wins only
    /// on the fingerprint tie-break.
    fn implausible(&self, activation: Activation) -> bool {
        activation.stamp.seq > self.clock.saturating_add(MAX_STAMP_STEP)
    }

    /// Takes `activation` as the latest: this PC's input goes where it says.
    fn adopt(&mut self, activation: Activation, effects: &mut Vec<Effect>) {
        self.stamp = Some(activation.stamp);
        self.active = Some(activation.pc);
        self.told.clear();
        self.rejoin = false;
        if self.paused {
            return;
        }
        if activation.pc == self.me {
            self.become_active(activation.at, effects);
        } else if self.can_enter(activation.pc) {
            self.follow(activation.pc, effects);
        } else {
            // Active somewhere this PC can't send to: it works on its own.
            self.stand_alone(effects);
        }
    }

    /// This PC is the active one now, with the pointer landing at `at` if it crossed here.
    fn become_active(&mut self, at: Option<Position>, effects: &mut Vec<Effect>) {
        match self.holder {
            Holder::Away { peer, from } => {
                self.release_forwarded(peer, effects);
                self.holder = Holder::Here;
                effects.push(Effect::ApplyVisibility);
                let to = self.onto_own(at.unwrap_or(from));
                self.move_to(to, effects);
                self.last_at = Some(to);
            }
            Holder::Here => {
                effects.push(Effect::ApplyVisibility);
                if let Some(at) = at {
                    let to = self.onto_own(at);
                    self.move_to(to, effects);
                    self.last_at = Some(to);
                }
            }
        }
    }

    /// `pc`, a connected peer, is the active one now: this PC's input goes to it.
    fn follow(&mut self, pc: Fingerprint, effects: &mut Vec<Effect>) {
        match self.holder {
            Holder::Here => {
                // Released before local input is swallowed, so the local apps see each Up
                // (R-INPUT-001): once swallowing, the user's own Up would never reach them.
                self.pressed.release(effects);
                self.release_injected(effects);
                let from = self
                    .last_at
                    .take()
                    .unwrap_or_else(|| self.onto_own(self.home_point()));
                self.holder = Holder::Away { peer: pc, from };
                // No move is injected here until this PC is active again, so echoes still
                // owed are given up: one that never comes (a move the capture couldn't
                // see, or reported a pixel off) must not keep another program's moves
                // from counting for good.
                self.echoes.clear();
                self.echo_forgotten = false;
                effects.push(Effect::ApplyVisibility);
            }
            Holder::Away { peer, from } if peer != pc => {
                self.release_forwarded(peer, effects);
                self.holder = Holder::Away { peer: pc, from };
            }
            Holder::Away { .. } => {}
        }
    }

    /// This PC works on its own: its input comes home, and nothing a peer pressed here
    /// stays held.
    fn stand_alone(&mut self, effects: &mut Vec<Effect>) {
        match self.holder {
            Holder::Away { from, .. } => self.come_home(from, effects),
            Holder::Here => {
                self.release_injected(effects);
                effects.push(Effect::ApplyVisibility);
            }
        }
    }

    /// The pointer is this PC's own again, at `at`.
    fn come_home(&mut self, at: Position, effects: &mut Vec<Effect>) {
        if let Holder::Away { peer, .. } = self.holder {
            self.release_forwarded(peer, effects);
        }
        let at = self.onto_own(at);
        self.holder = Holder::Here;
        self.rejoin = false;
        self.pressed.clear();
        self.keys.clear();
        effects.push(Effect::ApplyVisibility);
        self.move_to(at, effects);
        self.last_at = Some(at);
    }

    /// This PC's input stops going to `peer`: every key and button whose `Down` went there
    /// gets its `Up` there now, so nothing stays held on it (R-INPUT-001), even if `peer`
    /// stays active. A `peer` that stops being active releases them anyway.
    fn release_forwarded(&mut self, peer: Fingerprint, effects: &mut Vec<Effect>) {
        for key in self.pressed.keys.drain(..).rev() {
            let up = self.keys.going_to(
                &peer,
                KeyEvent {
                    key,
                    press: Press::Up,
                },
            );
            effects.push(Effect::Send {
                to: peer,
                input: Input::Key(up),
            });
        }
        for button in self.pressed.buttons.drain(..).rev() {
            effects.push(Effect::Send {
                to: peer,
                input: Input::Button(ButtonEvent {
                    button,
                    press: Press::Up,
                }),
            });
        }
        self.keys.clear();
    }

    /// Releases everything peers pressed on this PC.
    fn release_injected(&mut self, effects: &mut Vec<Effect>) {
        if self.injected.drain().count() > 0 {
            effects.push(Effect::ReleaseInjected);
        }
    }

    /// Releases what `peer` pressed on this PC.
    fn release_from(&mut self, peer: Fingerprint, effects: &mut Vec<Effect>) {
        if let Some(mut pressed) = self.injected.remove(&peer) {
            pressed.release(effects);
        }
    }

    // ---- A peer's input -----------------------------------------------------------------

    /// `from` sent `input`. Input from a connected peer is played here only while this PC
    /// is the active one.
    pub fn received(&mut self, from: Fingerprint, input: Input, effects: &mut Vec<Effect>) {
        if from == self.me || !self.connected.contains(&from) {
            return;
        }
        match input {
            Input::Paused(paused) => self.peer_paused(from, paused, effects),
            Input::Active(activation) => self.activation_from(from, activation, effects),
            Input::Current(activation) => self.current_from(from, activation, effects),
            Input::Leave => self.left(from, effects),
            Input::Motion(_) | Input::Button(_) | Input::Wheel(_) | Input::Key(_)
                if !self.is_active() =>
            {
                self.not_active(from, effects);
            }
            Input::Motion(motion) => self.peer_motion(from, motion, effects),
            Input::Button(button) => {
                if self.injected.entry(from).or_default().button(button) {
                    effects.push(Effect::Button(button));
                }
            }
            Input::Key(key) => {
                if self.injected.entry(from).or_default().key(key) {
                    effects.push(Effect::Key(key));
                }
            }
            Input::Wheel(wheel) => effects.push(Effect::Wheel(wheel)),
        }
    }

    /// `from` sent input though this PC isn't active: it is behind. Once per activation,
    /// tell it what this PC holds, or that this PC is paused.
    fn not_active(&mut self, from: Fingerprint, effects: &mut Vec<Effect>) {
        if !self.told.insert(from) {
            return;
        }
        if self.paused {
            effects.push(Effect::Send {
                to: from,
                input: Input::Paused(true),
            });
            return;
        }
        match (self.active, self.stamp) {
            (Some(pc), Some(stamp)) => effects.push(Effect::Send {
                to: from,
                input: Input::Active(Activation {
                    pc,
                    at: None,
                    stamp,
                }),
            }),
            // This PC never heard of an activation, so the sender's isn't one it missed: it
            // came here before this PC's session with it opened again. It stops.
            _ => effects.push(Effect::Send {
                to: from,
                input: Input::Leave,
            }),
        }
    }

    /// `from`, the active PC, stops being active; from any other PC, it stops sending input
    /// here. Either way nothing it pressed here stays held.
    fn left(&mut self, from: Fingerprint, effects: &mut Vec<Effect>) {
        match self.holder {
            Holder::Away { peer, from: home } if peer == from => self.come_home(home, effects),
            _ => self.release_from(from, effects),
        }
    }

    /// While active, the mouse of `from` moved the pointer.
    fn peer_motion(&mut self, from: Fingerprint, motion: PointerMotion, effects: &mut Vec<Effect>) {
        let at = self
            .last_at
            .unwrap_or_else(|| self.onto_own(self.home_point()));
        let motion = self.slowed(from, at, motion);
        if motion == (PointerMotion { dx: 0, dy: 0 }) {
            // Less than a pixel here so far: kept until more makes one.
            return;
        }
        let Some(pc) = self.layout.pc(&self.me) else {
            return;
        };
        let to = Position {
            x: at.x.saturating_add(motion.dx),
            y: at.y.saturating_add(motion.dy),
        };
        if on(pc.monitors(), to) {
            self.last_at = Some(to);
            self.move_to(to, effects);
            return;
        }
        // Past this PC's edge: onto another PC there, that one is active now.
        let x = i64::from(to.x) + i64::from(pc.offset().x);
        let y = i64::from(to.y) + i64::from(pc.offset().y);
        let stop = clamp_into(pc.monitors(), at, to);
        if let Some(found) = self.layout.locate(x, y)
            && found.pc != self.me
            && self.can_enter(found.pc)
            && let Some(target) = self.layout.pc(&found.pc)
            && let (Ok(tx), Ok(ty)) = (
                i32::try_from(x - i64::from(target.offset().x)),
                i32::try_from(y - i64::from(target.offset().y)),
            )
        {
            if let Some(stop) = stop {
                self.last_at = Some(stop);
            }
            self.make_active(found.pc, Some(Position { x: tx, y: ty }), effects);
            return;
        }
        // Past an edge with nothing beyond: the pointer stops there.
        if let Some(stop) = stop
            && stop != at
        {
            self.last_at = Some(stop);
            self.move_to(stop, effects);
        }
    }

    /// `motion` from the mouse of `from`, as far as it moves the pointer at `at` on this PC.
    ///
    /// A mouse's motion arrives in the pixels of the PC it is plugged into, already scaled
    /// by that PC's pointer speed, which its user set for that PC's screen. Onto a monitor
    /// at a lower display scale, where each pixel is larger, a pixel for a pixel would carry
    /// the pointer further across the screen for the same movement of the hand, and make
    /// small movements coarse. There the motion is scaled down by the two scales' ratio, so
    /// the pointer covers the same share of what is on screen; the part of a pixel left over
    /// is kept for the next motion ([`Slowed`]), so slow movement still arrives and no pixel
    /// is skipped. Onto a monitor at the same or a higher scale it is a pixel for a pixel:
    /// scaling up would skip pixels.
    ///
    /// The scale of `from` is its primary monitor's, where a capture parks the pointer.
    fn slowed(&mut self, from: Fingerprint, at: Position, motion: PointerMotion) -> PointerMotion {
        let scale_of = |pc: &Fingerprint, pick: &dyn Fn(&Monitor) -> bool| {
            let monitors = self.layout.pc(pc)?.monitors();
            let monitor = monitors.iter().find(|m| pick(m)).or(monitors.first())?;
            Some(i64::from(monitor.scale()))
        };
        let (Some(theirs), Some(ours)) = (
            scale_of(&from, &|m| m.primary),
            scale_of(&self.me, &|m| m.contains(at)),
        ) else {
            return motion;
        };
        if ours >= theirs {
            self.slowed = None;
            return motion;
        }
        let ratio = (from, ours, theirs);
        let rest = match self.slowed {
            Some(Slowed { ratio: kept, rest }) if kept == ratio => rest,
            _ => (0, 0),
        };
        // Whole pixels toward zero, and the rest in `theirs`-ths of a pixel: `ours` and
        // `theirs` are at most 1000, so none of this can overflow.
        let x = rest.0 + i64::from(motion.dx) * ours;
        let y = rest.1 + i64::from(motion.dy) * ours;
        let (dx, dy) = (x / theirs, y / theirs);
        self.slowed = Some(Slowed {
            ratio,
            rest: (x - dx * theirs, y - dy * theirs),
        });
        PointerMotion {
            dx: i32::try_from(dx).unwrap_or(motion.dx),
            dy: i32::try_from(dy).unwrap_or(motion.dy),
        }
    }

    // ---- Sessions and the layout --------------------------------------------------------

    /// A session with `peer` opened. If one was already open, it was replaced and the peer
    /// starts afresh, so whatever this PC had with it is reset.
    pub fn connected(&mut self, peer: Fingerprint, effects: &mut Vec<Effect>) {
        if peer == self.me {
            return;
        }
        let was_empty = self.connected.is_empty();
        self.reset(peer, effects);
        self.connected.insert(peer);
        // A new session starts unpaused on both sides.
        self.paused_peers.remove(&peer);
        if self.paused {
            effects.push(Effect::Send {
                to: peer,
                input: Input::Paused(true),
            });
        }
        if let (Some(pc), Some(stamp)) = (self.active, self.stamp) {
            effects.push(Effect::Send {
                to: peer,
                input: Input::Current(Activation {
                    pc,
                    at: None,
                    stamp,
                }),
            });
        }
        if was_empty && self.is_active() {
            effects.push(Effect::ApplyVisibility);
        }
    }

    /// The session with `peer` closed. If this PC's input went to it, it comes home where
    /// it left; whatever `peer` pressed here is released.
    pub fn disconnected(&mut self, peer: Fingerprint, effects: &mut Vec<Effect>) {
        self.connected.remove(&peer);
        self.paused_peers.remove(&peer);
        self.told.remove(&peer);
        self.reset(peer, effects);
        if self.connected.is_empty() && self.is_active() {
            effects.push(Effect::ApplyVisibility);
        }
    }

    fn reset(&mut self, peer: Fingerprint, effects: &mut Vec<Effect>) {
        match self.holder {
            Holder::Away { peer: p, from } if p == peer => {
                self.come_home(from, effects);
                self.rejoin = true;
            }
            _ => self.release_from(peer, effects),
        }
    }

    /// Follows `layout` from now on. If this PC's input goes to a PC the layout no longer
    /// has, it comes home; if this PC is active and its pointer is off its monitors now, it
    /// moves onto the nearest one.
    pub fn set_layout(&mut self, layout: Layout, effects: &mut Vec<Effect>) {
        self.layout = layout;
        match self.holder {
            Holder::Away { peer, from } if self.layout.pc(&peer).is_none() => {
                self.come_home(from, effects);
            }
            Holder::Here => {
                if let Some(at) = self.last_at {
                    let onto = self.onto_own(at);
                    if onto != at {
                        self.last_at = Some(onto);
                        self.move_to(onto, effects);
                    }
                }
            }
            Holder::Away { .. } => {}
        }
    }

    /// Takes this PC's mouse and keyboard back to work on their own, as when JControl stops
    /// or pauses: whatever this PC pressed on the active PC comes up there, and if this PC
    /// was the active one, every connected peer is told with [`Input::Leave`], so each works
    /// on its own.
    pub fn come_home_now(&mut self, effects: &mut Vec<Effect>) {
        match self.holder {
            Holder::Away { from, .. } => self.come_home(from, effects),
            Holder::Here if self.active == Some(self.me) => {
                for to in self.peers_sorted() {
                    effects.push(Effect::Send {
                        to,
                        input: Input::Leave,
                    });
                }
                self.release_injected(effects);
                effects.push(Effect::ApplyVisibility);
            }
            Holder::Here => {}
        }
    }

    /// Pauses sharing on this PC, or resumes it ([module docs](self)). Pausing takes the
    /// input home as [`Crossing::come_home_now`] does; either way every connected peer is
    /// told. Setting what already holds does nothing.
    pub fn set_paused(&mut self, paused: bool, effects: &mut Vec<Effect>) {
        if self.paused == paused {
            return;
        }
        if paused {
            self.come_home_now(effects);
        }
        self.paused = paused;
        // Pausing is the user's choice to work here on their own.
        self.rejoin = false;
        effects.push(Effect::ApplyVisibility);
        for to in self.peers_sorted() {
            effects.push(Effect::Send {
                to,
                input: Input::Paused(paused),
            });
        }
    }

    /// `from` paused sharing, or resumed it. If this PC's input went to it, it comes home.
    fn peer_paused(&mut self, from: Fingerprint, paused: bool, effects: &mut Vec<Effect>) {
        if paused {
            self.paused_peers.insert(from);
            if let Holder::Away { peer, from: home } = self.holder
                && peer == from
            {
                self.come_home(home, effects);
            }
            self.release_from(from, effects);
        } else {
            self.paused_peers.remove(&from);
        }
    }

    // ---- Helpers ------------------------------------------------------------------------

    /// Whether this PC may send its input to `peer`: a session is open and it hasn't paused.
    fn can_enter(&self, peer: Fingerprint) -> bool {
        self.connected.contains(&peer) && !self.paused_peers.contains(&peer)
    }

    /// The connected peers, in a fixed order.
    fn peers_sorted(&self) -> Vec<Fingerprint> {
        let mut peers: Vec<Fingerprint> = self.connected.iter().copied().collect();
        peers.sort_by_key(|p| p.0);
        peers
    }

    fn move_to(&mut self, at: Position, effects: &mut Vec<Effect>) {
        if self.echoes.len() == ECHOES {
            self.echoes.pop_front();
            self.echo_forgotten = true;
        }
        self.echoes.push_back(at);
        effects.push(Effect::MoveTo(at));
    }

    /// Whether `at` is the echo of a move this PC injected; if so it is used up, with every
    /// older one, since echoes arrive in order. That order also means a recognised echo
    /// proves every forgotten move's echo has already come. Until one is recognised after a
    /// move was forgotten, a move not recognised counts as an echo too: taking a late echo
    /// for another program's move would put the pointer back where it was.
    fn take_echo(&mut self, at: Position) -> bool {
        let Some(index) = self.echoes.iter().position(|e| *e == at) else {
            return self.echo_forgotten;
        };
        self.echoes.drain(..=index);
        self.echo_forgotten = false;
        true
    }

    /// `at` if it is on one of this PC's monitors, otherwise the nearest point on one.
    fn onto_own(&self, at: Position) -> Position {
        let Some(pc) = self.layout.pc(&self.me) else {
            return at;
        };
        let monitors = pc.monitors();
        if on(monitors, at) {
            return at;
        }
        monitors
            .iter()
            .map(|m| clamp(m, at))
            .min_by_key(|c| distance2(*c, at))
            .unwrap_or(at)
    }

    /// A point on this PC's own desktop, for when nothing says where its pointer is.
    fn home_point(&self) -> Position {
        self.layout
            .pc(&self.me)
            .and_then(|pc| pc.monitors().first())
            .map_or(Position { x: 0, y: 0 }, |m| m.origin)
    }
}

/// The sides the motion `(dx, dy)` pushes toward, horizontal first.
fn toward(dx: i64, dy: i64) -> [Option<Side>; 2] {
    let horizontal = match dx {
        d if d > 0 => Some(Side::Right),
        d if d < 0 => Some(Side::Left),
        _ => None,
    };
    let vertical = match dy {
        d if d > 0 => Some(Side::Bottom),
        d if d < 0 => Some(Side::Top),
        _ => None,
    };
    [horizontal, vertical]
}

/// Whether `at` is on one of `monitors`.
fn on(monitors: &[Monitor], at: Position) -> bool {
    monitors.iter().any(|m| m.contains(at))
}

/// `at` clamped into the monitor that holds `from`, or into the nearest monitor if none does.
fn clamp_into(monitors: &[Monitor], from: Position, at: Position) -> Option<Position> {
    monitors
        .iter()
        .find(|m| m.contains(from))
        .map(|m| clamp(m, at))
        .or_else(|| {
            monitors
                .iter()
                .map(|m| clamp(m, at))
                .min_by_key(|c| distance2(*c, at))
        })
}

/// The point of `monitor` nearest `at`.
fn clamp(monitor: &Monitor, at: Position) -> Position {
    let last = |origin: i32, size: u32| {
        i32::try_from(i64::from(origin) + i64::from(size.max(1)) - 1).unwrap_or(i32::MAX)
    };
    Position {
        x: at.x.clamp(
            monitor.origin.x,
            last(monitor.origin.x, monitor.width).max(monitor.origin.x),
        ),
        y: at.y.clamp(
            monitor.origin.y,
            last(monitor.origin.y, monitor.height).max(monitor.origin.y),
        ),
    }
}

fn distance2(a: Position, b: Position) -> i128 {
    let dx = i128::from(a.x) - i128::from(b.x);
    let dy = i128::from(a.y) - i128::from(b.y);
    dx * dx + dy * dy
}
