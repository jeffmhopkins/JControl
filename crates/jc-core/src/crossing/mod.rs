//! Edge crossing: which PC the pointer and keyboard are on, handing them to a peer at a
//! crossing edge, and taking them back.
//!
//! [`Crossing`] is the state machine, with no I/O: it takes what happened (the local mouse and
//! keyboard, a peer's input message, a session opening or closing, a new layout) and answers
//! with [`Effect`]s, which [`session::input`](crate::session::input) carries out on the
//! platform and the control stream. Each PC runs its own, and from it alone each PC knows who
//! holds the pointer ([`Holder`]):
//!
//! - **[`Holder::Here`]**: this PC's own mouse and keyboard work locally. When the local
//!   pointer pushes past an edge where the layout puts a connected peer's monitor
//!   ([`Layout::cross`]), every key and button the user holds is released here, local input
//!   is swallowed, and the peer gets [`Input::Enter`] with where the pointer lands on it.
//! - **[`Holder::Away`]**: this PC's mouse and keyboard drive a peer. Their events go to it
//!   as [`Input`] messages. When the peer sends [`Input::Leave`], the position is mapped
//!   through the layout: onto this PC the pointer comes home there, onto a third connected PC
//!   it enters that one, and anywhere else it comes home where it left. If the local capture
//!   stops swallowing by itself ([`CapturedEvent::CaptureLost`]), the pointer is already
//!   local again: the peer gets [`Input::Leave`] and the pointer comes home where it left.
//! - **[`Holder::Controlled`]**: a peer's mouse and keyboard drive this PC. The pointer's
//!   position is kept here and moved by the peer's motion, so this PC sees it reach its own
//!   edge: past an edge where the layout has another PC, it sends [`Input::Leave`] with the
//!   point past the edge and releases everything it injected (R-INPUT-001).
//!
//! **Pointer visibility** ([`Visibility`]) is each PC's own, worked out from its [`Holder`]
//! and nothing else: hidden while [`Holder::Away`], forced shown while
//! [`Holder::Controlled`], and left to the OS while [`Holder::Here`], with one exception.
//! When a peer's pointer leaves this PC, the pointer it leaves behind is hidden where it
//! stands, so only the PC the user is on shows one; it shows again as soon as this PC's own
//! mouse moves it, or anything else changes who holds it. No message hides or shows a
//! pointer, so no message lost or late can leave one hidden on the PC in control.
//!
//! **Leave both ways.** [`Input::Leave`] from the PC this one is away at hands the pointer
//! back; from the PC controlling this one, it means that PC took its pointer back without
//! crossing (it quit, lost a race, or was entered by someone else), and this PC stops being
//! controlled. Whichever applies is clear from the receiver's state, since no PC is both away
//! at a peer and controlled by it.
//!
//! **Home key.** While [`Holder::Away`], [`HOME_KEY`] (`Ctrl+Alt+Esc`) brings the pointer
//! home at once, as [`Crossing::come_home_now`] does, whatever the peer does: a PC that never
//! answers, or another program fighting over the pointer (such as Mouse Without Borders),
//! can't strand it there. The `Esc` press isn't forwarded; the `Ctrl` and `Alt` the
//! peer already got are released there by the [`Input::Leave`].
//!
//! **Pause.** While this PC is paused ([`Crossing::set_paused`]) its pointer stays home:
//! pausing takes it home from a peer, or sends a peer's pointer on this PC home, and the
//! local pointer pushing past an edge crosses nothing, though its position is still followed,
//! so nothing stale is left when sharing resumes. Every connected peer is told with
//! [`Input::Paused`], and so is a peer whose session opens while paused. A PC never hands
//! the pointer to a peer that said it is paused; an [`Input::Enter`] that reaches a paused PC
//! all the same, sent before the peer heard, is answered with [`Input::Leave`], which sends
//! that pointer home.
//!
//! **Command and Ctrl.** While this PC's keyboard drives a peer of the other kind, one a Mac
//! and the other not, Command and Ctrl swap on their way to it, unless that peer's switch is
//! off ([`swap`], ADR-0023).
//!
//! **Races.** An [`Input::Enter`] always wins: a PC away at a peer, or controlled by another
//! one, first tells that PC with [`Input::Leave`] and then takes the new controller. Two PCs
//! that cross into each other at once therefore both end up at home. A session that opens or
//! closes resets whatever this PC had with that peer: away, the pointer comes home where it
//! left; controlled, everything injected is released and the pointer is this PC's again.

pub mod swap;
#[cfg(test)]
mod tests;

use std::collections::{HashSet, VecDeque};

use jc_proto::msg::Platform;

use jc_proto::msg::{
    Button, ButtonEvent, Input, KeyEvent, Monitor, PointerMotion, Position, Press, ScanCode, Wheel,
};

use crate::layout::{Layout, Side};
use crate::platform::CapturedEvent;
use crate::settings::Fingerprint;
use swap::KeySwap;

/// How many of the pointer moves this PC injected are remembered, to recognise their echo
/// from the local capture. A capture reports injected motion as a position like any other
/// ([`CapturedEvent::PointerAt`]); an echo arriving after control came back must not look like
/// the user pushing at an edge.
const ECHOES: usize = 32;

/// The key that, with `Ctrl` and `Alt` held, brings the pointer home from a peer: `Esc`
/// ([module docs](self)).
pub const HOME_KEY: ScanCode = ScanCode(0x0001);

/// `Ctrl`, left then right.
const CTRL: [ScanCode; 2] = [ScanCode(0x001D), ScanCode(0xE01D)];

/// `Alt`, left then right (`AltGr`).
const ALT: [ScanCode; 2] = [ScanCode(0x0038), ScanCode(0xE038)];

/// Who holds the pointer and keyboard, as this PC sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Holder {
    /// This PC's own: its mouse and keyboard work locally, and no peer controls it.
    Here,
    /// This PC's mouse and keyboard drive `peer`.
    Away {
        /// The PC being driven.
        peer: Fingerprint,
        /// Where the pointer left this PC's desktop, where it comes home if nowhere better.
        from: Position,
    },
    /// `by`'s mouse and keyboard drive this PC.
    Controlled {
        /// The PC in control.
        by: Fingerprint,
        /// Where the pointer is on this PC's desktop.
        at: Position,
    },
}

impl Holder {
    /// The pointer visibility this PC needs while in this state.
    #[must_use]
    pub const fn visibility(&self) -> Visibility {
        match self {
            Self::Here => Visibility {
                swallow: false,
                hidden: false,
                shown: false,
            },
            Self::Away { .. } => Visibility {
                swallow: true,
                hidden: true,
                shown: false,
            },
            Self::Controlled { .. } => Visibility {
                swallow: false,
                hidden: false,
                shown: true,
            },
        }
    }
}

/// This PC's own pointer state, set from its [`Holder`] alone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Visibility {
    /// Local input reaches no local app ([`InputCapture::set_swallow`](crate::platform::InputCapture::set_swallow)).
    pub swallow: bool,
    /// The local pointer is hidden, since it is on another PC
    /// ([`InputCapture::set_pointer_hidden`](crate::platform::InputCapture::set_pointer_hidden)).
    pub hidden: bool,
    /// The pointer is kept shown, since a peer controls this PC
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
    /// The last local pointer position, while [`Holder::Here`].
    last_at: Option<Position>,
    /// While [`Holder::Here`], the keys and buttons the user holds that reached local apps;
    /// while [`Holder::Away`], the ones whose `Down` went to the peer.
    pressed: Pressed,
    /// Pointer moves this PC injected whose echo the capture hasn't reported yet.
    echoes: VecDeque<Position>,
    /// Whether this PC paused sharing.
    paused: bool,
    /// The connected peers that said they paused sharing.
    paused_peers: HashSet<Fingerprint>,
    /// While [`Holder::Here`], where a peer's pointer left this PC's pointer, hidden until
    /// it moves ([module docs](self)).
    left_behind: Option<Position>,
    /// Command and Ctrl for the keys going to peers.
    keys: KeySwap,
}

impl Crossing {
    /// The state machine of the PC `me`, with the pointer at home, in `layout`, which places
    /// this PC too. No peer is connected yet.
    #[must_use]
    pub fn new(me: Fingerprint, layout: Layout) -> Self {
        Self {
            me,
            layout,
            connected: HashSet::new(),
            holder: Holder::Here,
            last_at: None,
            pressed: Pressed::default(),
            echoes: VecDeque::new(),
            paused: false,
            paused_peers: HashSet::new(),
            left_behind: None,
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

    /// Who holds the pointer.
    #[must_use]
    pub const fn holder(&self) -> Holder {
        self.holder
    }

    /// The pointer visibility this PC needs now.
    #[must_use]
    pub const fn visibility(&self) -> Visibility {
        let mut visibility = self.holder.visibility();
        if self.left_behind.is_some() {
            visibility.hidden = true;
        }
        visibility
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
            (Holder::Here, CapturedEvent::Key(key)) => {
                self.pressed.key(key);
            }
            (Holder::Here, CapturedEvent::Button(button)) => {
                self.pressed.button(button);
            }
            (Holder::Away { peer, from }, CapturedEvent::CaptureLost) => {
                // The local pointer is already shown and local again: tell the peer and come
                // home where it left, so the crossing agrees with what the user sees.
                effects.push(Effect::Send {
                    to: peer,
                    input: Input::Leave(self.home_point()),
                });
                self.come_home(from, effects);
            }
            (Holder::Away { peer, .. }, event) => self.forward(peer, event, effects),
            (Holder::Controlled { .. }, CapturedEvent::PointerAt(at)) => {
                self.take_echo(at);
            }
            // Here, motion and the wheel do nothing to the crossing; while controlled, the
            // local devices still work locally and the crossing ignores them.
            (Holder::Here | Holder::Controlled { .. }, _) => {}
        }
    }

    /// While away: the event goes to the peer. An `Up` goes only for a `Down` that went.
    fn forward(&mut self, peer: Fingerprint, event: CapturedEvent, effects: &mut Vec<Effect>) {
        if let CapturedEvent::Key(key) = event
            && key.key == HOME_KEY
            && key.press == Press::Down
            && self.pressed.ctrl_alt()
        {
            self.come_home_now(effects);
            return;
        }
        let input = match event {
            CapturedEvent::Motion(motion) => Input::Motion(motion),
            CapturedEvent::Wheel(wheel) => Input::Wheel(wheel),
            CapturedEvent::Key(key) if self.pressed.key(key) => {
                Input::Key(self.keys.going_to(&peer, key))
            }
            CapturedEvent::Button(button) if self.pressed.button(button) => Input::Button(button),
            CapturedEvent::PointerAt(at) => {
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

    /// The local pointer is at `at`: cross if it pushed past an edge onto a connected peer.
    fn pointer_at(&mut self, at: Position, effects: &mut Vec<Effect>) {
        if self.take_echo(at) {
            self.last_at = Some(at);
            return;
        }
        if self.left_behind.is_some_and(|spot| spot != at) {
            // This PC's own mouse moved the pointer left behind: it shows again.
            self.left_behind = None;
            effects.push(Effect::ApplyVisibility);
        }
        let Some(before) = self.last_at.replace(at) else {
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
                self.go_away(hop.to.pc, hop.at, edge, effects);
                return;
            }
        }
    }

    /// Hands the pointer and keyboard to `peer`, landing at `at` on its desktop, having left
    /// this one at `from`.
    fn go_away(
        &mut self,
        peer: Fingerprint,
        at: Position,
        from: Position,
        effects: &mut Vec<Effect>,
    ) {
        // Released before local input is swallowed, so the local apps see each Up
        // (R-INPUT-001): once swallowing, the user's own Up would never reach them.
        self.pressed.release(effects);
        self.holder = Holder::Away { peer, from };
        self.left_behind = None;
        self.last_at = None;
        effects.push(Effect::ApplyVisibility);
        effects.push(Effect::Send {
            to: peer,
            input: Input::Enter(at),
        });
    }

    // ---- A peer's input -----------------------------------------------------------------

    /// `from` sent `input`. Anything from a PC that this one is neither away at nor
    /// controlled by is stale, and dropped, apart from [`Input::Enter`].
    pub fn received(&mut self, from: Fingerprint, input: Input, effects: &mut Vec<Effect>) {
        match (self.holder, input) {
            (_, Input::Paused(paused)) => self.peer_paused(from, paused),
            (_, Input::Enter(at)) => self.entered(from, at, effects),
            (Holder::Away { peer, from: left }, Input::Leave(at)) if peer == from => {
                self.handed_back(peer, at, left, effects);
            }
            (Holder::Controlled { by, .. }, Input::Leave(_)) if by == from => {
                self.stop_being_controlled(true, effects);
            }
            (Holder::Controlled { by, at }, Input::Motion(motion)) if by == from => {
                self.controlled_motion(by, at, motion, effects);
            }
            (Holder::Controlled { by, .. }, Input::Button(button)) if by == from => {
                effects.push(Effect::Button(button));
            }
            (Holder::Controlled { by, .. }, Input::Key(key)) if by == from => {
                effects.push(Effect::Key(key));
            }
            (Holder::Controlled { by, .. }, Input::Wheel(wheel)) if by == from => {
                effects.push(Effect::Wheel(wheel));
            }
            _ => {}
        }
    }

    /// `from` hands this PC its pointer and keyboard, at `at`.
    fn entered(&mut self, from: Fingerprint, at: Position, effects: &mut Vec<Effect>) {
        if from == self.me || !self.connected.contains(&from) {
            return;
        }
        if self.paused {
            // Sent before `from` heard this PC paused: a point on this PC, which `from` maps
            // back onto this PC and so takes its pointer home where it left.
            effects.push(Effect::Send {
                to: from,
                input: Input::Leave(self.home_point()),
            });
            return;
        }
        match self.holder {
            Holder::Here => {}
            Holder::Away { peer, .. } => {
                // This PC's pointer was on `peer`: take it back from there first.
                effects.push(Effect::Send {
                    to: peer,
                    input: Input::Leave(self.home_point()),
                });
                self.pressed.clear();
                self.keys.clear();
            }
            Holder::Controlled { by, at: here } => {
                effects.push(Effect::ReleaseInjected);
                if by != from {
                    // The old controller's pointer goes home: this point maps onto this PC,
                    // the one that sent it, which sends it home where it left.
                    effects.push(Effect::Send {
                        to: by,
                        input: Input::Leave(here),
                    });
                }
            }
        }
        let at = self.onto_own(at);
        self.holder = Holder::Controlled { by: from, at };
        self.left_behind = None;
        self.last_at = None;
        effects.push(Effect::ApplyVisibility);
        self.move_to(at, effects);
    }

    /// The PC this one is away at gave the pointer back, at `at` past its edge.
    fn handed_back(
        &mut self,
        peer: Fingerprint,
        at: Position,
        left: Position,
        effects: &mut Vec<Effect>,
    ) {
        self.pressed.clear();
        self.keys.clear();
        let landing = self.layout.pc(&peer).and_then(|pc| {
            let x = i64::from(at.x) + i64::from(pc.offset().x);
            let y = i64::from(at.y) + i64::from(pc.offset().y);
            let to = self.layout.locate(x, y)?;
            let target = self.layout.pc(&to.pc)?;
            let at = Position {
                x: i32::try_from(x - i64::from(target.offset().x)).ok()?,
                y: i32::try_from(y - i64::from(target.offset().y)).ok()?,
            };
            Some((to.pc, at))
        });
        match landing {
            Some((pc, at)) if pc == self.me => self.come_home(at, effects),
            Some((pc, at)) if pc != peer && self.can_enter(pc) => {
                self.holder = Holder::Away {
                    peer: pc,
                    from: left,
                };
                effects.push(Effect::Send {
                    to: pc,
                    input: Input::Enter(at),
                });
            }
            // Onto the PC that sent it, a PC not connected, or nowhere: the layouts disagree.
            _ => self.come_home(left, effects),
        }
    }

    /// The pointer is this PC's again, at `at`.
    fn come_home(&mut self, at: Position, effects: &mut Vec<Effect>) {
        let at = self.onto_own(at);
        self.holder = Holder::Here;
        self.left_behind = None;
        self.pressed.clear();
        self.keys.clear();
        effects.push(Effect::ApplyVisibility);
        self.move_to(at, effects);
        self.last_at = Some(at);
    }

    /// While controlled, the controller's mouse moved.
    fn controlled_motion(
        &mut self,
        by: Fingerprint,
        at: Position,
        motion: PointerMotion,
        effects: &mut Vec<Effect>,
    ) {
        let Some(pc) = self.layout.pc(&self.me) else {
            return;
        };
        let to = Position {
            x: at.x.saturating_add(motion.dx),
            y: at.y.saturating_add(motion.dy),
        };
        if on(pc.monitors(), to) {
            self.holder = Holder::Controlled { by, at: to };
            self.move_to(to, effects);
            return;
        }
        let x = i64::from(to.x) + i64::from(pc.offset().x);
        let y = i64::from(to.y) + i64::from(pc.offset().y);
        if self.layout.locate(x, y).is_some_and(|m| m.pc != self.me) {
            // Past this PC's edge onto another PC: the controller decides where it goes.
            effects.push(Effect::Send {
                to: by,
                input: Input::Leave(to),
            });
            self.stop_being_controlled(true, effects);
            return;
        }
        // Past an edge with nothing beyond: the pointer stops there.
        if let Some(stop) = clamp_into(pc.monitors(), at, to)
            && stop != at
        {
            self.holder = Holder::Controlled { by, at: stop };
            self.move_to(stop, effects);
        }
    }

    /// The peer's pointer leaves this PC; with `hide`, the pointer it leaves behind is
    /// hidden where it stands until it moves.
    fn stop_being_controlled(&mut self, hide: bool, effects: &mut Vec<Effect>) {
        effects.push(Effect::ReleaseInjected);
        self.left_behind = match self.holder {
            Holder::Controlled { at, .. } if hide => Some(at),
            _ => None,
        };
        self.holder = Holder::Here;
        self.last_at = None;
        effects.push(Effect::ApplyVisibility);
    }

    // ---- Sessions and the layout --------------------------------------------------------

    /// A session with `peer` opened. If one was already open, it was replaced and the peer
    /// starts afresh, so whatever this PC had with it is reset.
    pub fn connected(&mut self, peer: Fingerprint, effects: &mut Vec<Effect>) {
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
    }

    /// The session with `peer` closed. If this PC was away at it the pointer comes home where
    /// it left; if it controlled this PC, everything it pressed is released.
    pub fn disconnected(&mut self, peer: Fingerprint, effects: &mut Vec<Effect>) {
        self.connected.remove(&peer);
        self.paused_peers.remove(&peer);
        self.reset(peer, effects);
    }

    fn reset(&mut self, peer: Fingerprint, effects: &mut Vec<Effect>) {
        match self.holder {
            Holder::Away { peer: p, from } if p == peer => self.come_home(from, effects),
            Holder::Controlled { by, .. } if by == peer => {
                self.stop_being_controlled(true, effects);
            }
            _ => {}
        }
    }

    /// Follows `layout` from now on. If this PC is away at a PC the layout no longer has, the
    /// pointer comes home; if it is controlled and its pointer is off its monitors now, it
    /// moves onto the nearest one.
    pub fn set_layout(&mut self, layout: Layout, effects: &mut Vec<Effect>) {
        self.layout = layout;
        match self.holder {
            Holder::Away { peer, from } if self.layout.pc(&peer).is_none() => {
                effects.push(Effect::Send {
                    to: peer,
                    input: Input::Leave(self.home_point()),
                });
                self.come_home(from, effects);
            }
            Holder::Controlled { by, at } => {
                let onto = self.onto_own(at);
                if onto != at {
                    self.holder = Holder::Controlled { by, at: onto };
                    self.move_to(onto, effects);
                }
            }
            _ => {}
        }
    }

    /// Takes the pointer home without crossing, as when JControl stops: a peer this PC is
    /// away at, or controlled by, is told with [`Input::Leave`], and either way the pointer
    /// ends up this PC's own.
    pub fn come_home_now(&mut self, effects: &mut Vec<Effect>) {
        match self.holder {
            Holder::Here => {}
            Holder::Away { peer, from } => {
                effects.push(Effect::Send {
                    to: peer,
                    input: Input::Leave(self.home_point()),
                });
                self.come_home(from, effects);
            }
            Holder::Controlled { by, at } => {
                // The point maps onto this PC, the one that sent it, which sends the
                // controller's pointer home where it left.
                effects.push(Effect::Send {
                    to: by,
                    input: Input::Leave(at),
                });
                self.stop_being_controlled(false, effects);
            }
        }
    }

    /// Pauses sharing on this PC, or resumes it ([module docs](self)). Pausing takes the
    /// pointer home as [`Crossing::come_home_now`] does; either way every connected peer is
    /// told. Setting what already holds does nothing.
    pub fn set_paused(&mut self, paused: bool, effects: &mut Vec<Effect>) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        if paused {
            if self.left_behind.take().is_some() {
                effects.push(Effect::ApplyVisibility);
            }
            self.come_home_now(effects);
        }
        let mut peers: Vec<Fingerprint> = self.connected.iter().copied().collect();
        peers.sort_by_key(|p| p.0);
        for to in peers {
            effects.push(Effect::Send {
                to,
                input: Input::Paused(paused),
            });
        }
    }

    /// `from` paused sharing, or resumed it. Its own pause sends any pointer of this PC's
    /// home with an [`Input::Leave`], so only whether it may be entered changes here.
    fn peer_paused(&mut self, from: Fingerprint, paused: bool) {
        if !self.connected.contains(&from) {
            return;
        }
        if paused {
            self.paused_peers.insert(from);
        } else {
            self.paused_peers.remove(&from);
        }
    }

    // ---- Helpers ------------------------------------------------------------------------

    /// Whether this PC may hand its pointer to `peer`: a session is open and it hasn't paused.
    fn can_enter(&self, peer: Fingerprint) -> bool {
        self.connected.contains(&peer) && !self.paused_peers.contains(&peer)
    }

    fn move_to(&mut self, at: Position, effects: &mut Vec<Effect>) {
        if self.echoes.len() == ECHOES {
            self.echoes.pop_front();
        }
        self.echoes.push_back(at);
        effects.push(Effect::MoveTo(at));
    }

    /// Whether `at` is the echo of a move this PC injected; if so it is used up, with every
    /// older one, since echoes arrive in order.
    fn take_echo(&mut self, at: Position) -> bool {
        let Some(index) = self.echoes.iter().position(|e| *e == at) else {
            return false;
        };
        self.echoes.drain(..=index);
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

    /// A point on this PC's own desktop, for a [`Input::Leave`] whose position nobody uses
    /// but which, if mapped, lands on this PC, so it can only ever send a pointer home.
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
