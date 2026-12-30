//! Where each local mouse or keyboard event goes: to the local apps, to `jc-core`, or both.
//! Plain logic with no OS calls, so it is unit-tested on its own.

use jc_core::msg::{
    Button, ButtonEvent, KeyEvent, PointerMotion, Position, Press, ScanCode, Wheel,
};
use jc_core::platform::CapturedEvent;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_NUMLOCK, VK_PAUSE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN, WM_XBUTTONUP, XBUTTON1, XBUTTON2,
};

/// One event from a low-level hook, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Raw {
    /// The pointer would now be here.
    Move(Position),
    /// A button went down or up.
    Button(ButtonEvent),
    /// The wheel turned.
    Wheel(Wheel),
    /// A key went down or up.
    Key(KeyEvent),
}

/// Decodes a low-level mouse hook's message, its point and its `mouseData`.
pub(crate) fn mouse(message: u32, at: Position, data: u32) -> Option<Raw> {
    let high = (data >> 16) as u16;
    let button = |button, press| Some(Raw::Button(ButtonEvent { button, press }));
    let side = |press| match high {
        XBUTTON1 => button(Button::Back, press),
        XBUTTON2 => button(Button::Forward, press),
        _ => None,
    };
    // The wheel's delta is the high word, signed: positive is away from the user, or right.
    let delta = i32::from(high.cast_signed());
    match message {
        WM_MOUSEMOVE => Some(Raw::Move(at)),
        WM_LBUTTONDOWN => button(Button::Left, Press::Down),
        WM_LBUTTONUP => button(Button::Left, Press::Up),
        WM_RBUTTONDOWN => button(Button::Right, Press::Down),
        WM_RBUTTONUP => button(Button::Right, Press::Up),
        WM_MBUTTONDOWN => button(Button::Middle, Press::Down),
        WM_MBUTTONUP => button(Button::Middle, Press::Up),
        WM_XBUTTONDOWN => side(Press::Down),
        WM_XBUTTONUP => side(Press::Up),
        WM_MOUSEWHEEL => Some(Raw::Wheel(Wheel { dx: 0, dy: delta })),
        WM_MOUSEHWHEEL => Some(Raw::Wheel(Wheel { dx: delta, dy: 0 })),
        _ => None,
    }
}

/// Decodes a low-level keyboard hook's virtual key, scan code and flags into a key event.
/// `None` for a key with no scan code, which only software sends.
pub(crate) fn key(virtual_key: u32, scan: u32, extended: bool, up: bool) -> Option<Raw> {
    let press = if up { Press::Up } else { Press::Down };
    Some(Raw::Key(KeyEvent {
        key: scan_code(virtual_key, scan, extended)?,
        press,
    }))
}

/// The set-1 scan code of a key from what the low-level hook reports. Windows reports Pause
/// as `0x45` and Num Lock as `0x45` extended, the other way round from their real codes.
fn scan_code(virtual_key: u32, scan: u32, extended: bool) -> Option<ScanCode> {
    match virtual_key {
        vk if vk == u32::from(VK_PAUSE) => Some(ScanCode(0xE11D)),
        vk if vk == u32::from(VK_NUMLOCK) => Some(ScanCode(0x0045)),
        _ => {
            let code = u16::try_from(scan).ok().filter(|&c| c != 0 && c <= 0xFF)?;
            Some(ScanCode(if extended {
                ScanCode::EXTENDED | code
            } else {
                code
            }))
        }
    }
}

/// What to do with one event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Verdict {
    /// Whether the event reaches the local apps. When false, the hook swallows it.
    pub pass: bool,
    /// What to hand `jc-core`, if anything.
    pub report: Option<CapturedEvent>,
}

/// A key or button that is down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    Key(ScanCode),
    Button(Button),
}

/// Which kind of device went away, or that anything may have been missed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gone {
    /// A keyboard was unplugged.
    Keyboard,
    /// A mouse was unplugged.
    Mouse,
    /// The hooks were removed for a while, so any release may have been missed.
    Hooks,
}

impl Gone {
    /// Whether the release of `held` may never come.
    const fn takes(self, held: Held) -> bool {
        matches!(
            (self, held),
            (Self::Hooks, _) | (Self::Keyboard, Held::Key(_)) | (Self::Mouse, Held::Button(_))
        )
    }
}

/// How long after the last input the hooks saw Windows may count newer input before they are
/// taken for removed, in milliseconds.
const MISSED_AFTER: u32 = 500;

/// Notices input the hooks were never called for. Windows removes a low-level hook whose
/// thread was too slow, and tells no one; its own count of the last input keeps going.
#[derive(Debug)]
pub(crate) struct Watch {
    /// The tick count at the last hook call.
    seen: u32,
}

impl Watch {
    /// Hooks installed at the tick count `now`.
    pub(crate) const fn new(now: u32) -> Self {
        Self { seen: now }
    }

    /// A hook was called at the tick count `now`.
    pub(crate) const fn saw(&mut self, now: u32) {
        self.seen = now;
    }

    /// Whether Windows got input at the tick count `last` that the hooks weren't called
    /// for. Each such input answers `true` once. Tick counts wrap after 49 days.
    pub(crate) const fn missed(&mut self, last: u32) -> bool {
        let behind = last.wrapping_sub(self.seen);
        // Past half the range, `last` is the older of the two.
        let missed = behind > MISSED_AFTER && behind < u32::MAX / 2;
        if missed {
            self.seen = last;
        }
        missed
    }
}

/// Routes each event by whether input is swallowed, so that a key or button comes up where
/// it went down: one pressed locally and released while the pointer is away is released
/// locally, and one pressed while away and released after the pointer is back stays away.
/// No local app is ever left with a key or button held.
#[derive(Debug, Default)]
pub(crate) struct Router {
    /// Where the pointer is parked while swallowing; `None` while input is local.
    parked: Option<Position>,
    /// While swallowing, where the pointer is as far as the hook has seen: the park, until
    /// injected input moves it off. Real motion is measured from where the pointer is
    /// before each move, which the hook reads from Windows; this is the fallback when that
    /// read fails. Either way a pointer moved off the park by other software doesn't add
    /// that offset to every later move (#39, #48).
    anchor: Option<Position>,
    /// Right after the pointer was moved, the spot it left and the spot it is at now. A move
    /// Windows computed before the pointer was moved is still relative to the old spot; one
    /// nearer the old spot than the new is such a move. The first move nearer the new spot
    /// ends this.
    settling: Option<(Position, Position)>,
    /// Keys and buttons whose press reached the local apps and is not released yet.
    local: Vec<Held>,
    /// Keys and buttons whose press was swallowed and is not released yet.
    away: Vec<Held>,
}

/// The squared distance between two points, which can't overflow.
fn distance2(a: Position, b: Position) -> i64 {
    let dx = i64::from(a.x) - i64::from(b.x);
    let dy = i64::from(a.y) - i64::from(b.y);
    dx * dx + dy * dy
}

/// The motion from `from` to `to`.
const fn motion(from: Position, to: Position) -> PointerMotion {
    PointerMotion {
        dx: to.x.saturating_sub(from.x),
        dy: to.y.saturating_sub(from.y),
    }
}

impl Router {
    /// Swallows from now on, with the pointer moved from `from` to be parked at `park`.
    pub(crate) fn park(&mut self, park: Position, from: Option<Position>) {
        self.settling = from.filter(|&from| from != park).map(|from| (from, park));
        self.parked = Some(park);
        self.anchor = Some(park);
    }

    /// Stops swallowing, with the pointer moved back to `back`.
    pub(crate) fn unpark(&mut self, back: Option<Position>) {
        self.settling = self.parked.zip(back).filter(|(park, back)| park != back);
        self.parked = None;
        self.anchor = None;
    }

    /// Where the pointer is parked, while swallowing.
    pub(crate) const fn parked(&self) -> Option<Position> {
        self.parked
    }

    /// Forgets the keys and buttons whose release may never come, as `gone` says, and
    /// returns a release for each one the peer still holds (R-INPUT-001). One that is held
    /// on another device after all goes down again as it repeats, or at its next press.
    pub(crate) fn release_gone(&mut self, gone: Gone) -> Vec<CapturedEvent> {
        self.local.retain(|&held| !gone.takes(held));
        let mut released = Vec::new();
        self.away.retain(|&held| {
            if gone.takes(held) {
                released.push(held);
            }
            !gone.takes(held)
        });
        if self.parked.is_none() {
            // The peer was sent these releases when the pointer came back.
            return Vec::new();
        }
        let press = Press::Up;
        released
            .into_iter()
            .rev()
            .map(|held| match held {
                Held::Key(key) => CapturedEvent::Key(KeyEvent { key, press }),
                Held::Button(button) => CapturedEvent::Button(ButtonEvent { button, press }),
            })
            .collect()
    }

    /// Decides where `raw` goes, with no reading of where the pointer was before it.
    #[cfg(test)]
    pub(crate) fn route(&mut self, raw: Raw, injected: bool) -> Verdict {
        self.route_from(raw, injected, None)
    }

    /// Decides where `raw` goes. An event software injected, ours or another program's,
    /// always reaches the local apps, and only its pointer position is reported, as
    /// [`CapturedEvent::InjectedAt`], so it never crosses an edge.
    ///
    /// `before` is where the pointer is before a real move, as Windows reports it inside
    /// the hook, which counts every way the pointer got there, `SetCursorPos` by another
    /// program included: that raises no hook event, so the anchor alone would miss it and
    /// report its offset again on every move (#48). `None` falls back to the anchor.
    pub(crate) fn route_from(
        &mut self,
        raw: Raw,
        injected: bool,
        before: Option<Position>,
    ) -> Verdict {
        let pass = |report| Verdict { pass: true, report };
        if injected {
            return pass(match (raw, self.parked) {
                (Raw::Move(at), None) => Some(CapturedEvent::InjectedAt(at)),
                (Raw::Move(at), Some(_)) => {
                    // It passes, so the pointer is there now: later motion counts from it.
                    self.anchor = Some(at);
                    None
                }
                _ => None,
            });
        }
        let swallow = |report| Verdict {
            pass: false,
            report,
        };
        match (raw, self.parked) {
            (Raw::Move(at), parked) => {
                if let Some((old, new)) = self.settling {
                    if distance2(at, old) < distance2(at, new) {
                        // A move from before the pointer was moved. Swallowed either way, so
                        // it can't undo the move; while parked, it is the user's motion.
                        return swallow(parked.map(|_| CapturedEvent::Motion(motion(old, at))));
                    }
                    self.settling = None;
                }
                let Some(park) = parked else {
                    return pass(Some(CapturedEvent::PointerAt(at)));
                };
                // Our own move of the pointer onto the park, which puts the anchor back
                // there.
                if at == park {
                    self.anchor = Some(park);
                    return pass(None);
                }
                // A swallowed move leaves the pointer where it was, so that is where the
                // next one is measured from too.
                let from = before.or(self.anchor).unwrap_or(park);
                self.anchor = Some(from);
                if at == from {
                    // No movement at all.
                    pass(None)
                } else {
                    swallow(Some(CapturedEvent::Motion(motion(from, at))))
                }
            }
            (Raw::Wheel(wheel), None) => pass(Some(CapturedEvent::Wheel(wheel))),
            (Raw::Wheel(wheel), Some(_)) => swallow(Some(CapturedEvent::Wheel(wheel))),
            (Raw::Button(event), _) => self.press(
                Held::Button(event.button),
                event.press,
                CapturedEvent::Button(event),
            ),
            (Raw::Key(event), _) => {
                self.press(Held::Key(event.key), event.press, CapturedEvent::Key(event))
            }
        }
    }

    /// Routes a press or release. A key held down sends more presses as it repeats; they
    /// follow the first one.
    fn press(&mut self, held: Held, press: Press, report: CapturedEvent) -> Verdict {
        let away_now = self.parked.is_some();
        let was_local = self.local.contains(&held);
        let was_away = self.away.contains(&held);
        let to_local = match press {
            Press::Down if was_local => true,
            Press::Down if was_away => false,
            Press::Down => !away_now,
            Press::Up if was_local => true,
            Press::Up if was_away => false,
            Press::Up => !away_now,
        };
        let list = if to_local {
            &mut self.local
        } else {
            &mut self.away
        };
        match press {
            Press::Down if !list.contains(&held) => list.push(held),
            Press::Down => {}
            Press::Up => list.retain(|h| *h != held),
        }
        // Report what goes where the pointer is now. One more: a key or button that went
        // down here and comes up while away is reported too, though it is released here. The
        // crossing forwards no Up whose Down it never sent, so this is only news to the peer
        // when it was: a press made just as the pointer crossed, reported while the crossing
        // was already away but before this hook was told to swallow, went to the peer too,
        // and without its release the peer holds it down (a stuck Ctrl swallows every key
        // typed there). A button's release also drops a file drag carried to the peer
        // (jc-core's `FileDrag`).
        let release_here_while_away = away_now && to_local && press == Press::Up;
        let report = (to_local != away_now || release_here_while_away).then_some(report);
        Verdict {
            pass: to_local,
            report,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARK: Position = Position { x: 960, y: 540 };
    const SHIFT: ScanCode = ScanCode(0x002A);
    const CTRL: ScanCode = ScanCode(0x001D);
    const A: ScanCode = ScanCode(0x001E);

    fn key_event(key: ScanCode, press: Press) -> Raw {
        Raw::Key(KeyEvent { key, press })
    }

    fn left(press: Press) -> Raw {
        Raw::Button(ButtonEvent {
            button: Button::Left,
            press,
        })
    }

    fn passed(report: Option<CapturedEvent>) -> Verdict {
        Verdict { pass: true, report }
    }

    fn swallowed(report: Option<CapturedEvent>) -> Verdict {
        Verdict {
            pass: false,
            report,
        }
    }

    fn report(raw: Raw) -> Option<CapturedEvent> {
        Some(match raw {
            Raw::Move(at) => CapturedEvent::PointerAt(at),
            Raw::Button(event) => CapturedEvent::Button(event),
            Raw::Wheel(wheel) => CapturedEvent::Wheel(wheel),
            Raw::Key(event) => CapturedEvent::Key(event),
        })
    }

    #[test]
    fn local_input_reaches_local_apps_and_is_reported() {
        let mut router = Router::default();
        let at = Raw::Move(Position { x: -5, y: 7 });
        assert_eq!(router.route(at, false), passed(report(at)));
        let wheel = Raw::Wheel(Wheel { dx: 0, dy: 120 });
        assert_eq!(router.route(wheel, false), passed(report(wheel)));
        let down = key_event(A, Press::Down);
        assert_eq!(router.route(down, false), passed(report(down)));
        let up = key_event(A, Press::Up);
        assert_eq!(router.route(up, false), passed(report(up)));
    }

    #[test]
    fn swallowed_motion_is_reported_relative_to_the_park() {
        let mut router = Router::default();
        router.park(PARK, None);
        assert_eq!(
            router.route(Raw::Move(Position { x: 963, y: 530 }), false),
            swallowed(Some(CapturedEvent::Motion(PointerMotion {
                dx: 3,
                dy: -10
            })))
        );
        // Moving the pointer onto the park is let through, and isn't motion.
        assert_eq!(router.route(Raw::Move(PARK), false), passed(None));
        let wheel = Raw::Wheel(Wheel { dx: -120, dy: 0 });
        assert_eq!(router.route(wheel, false), swallowed(report(wheel)));
        let down = left(Press::Down);
        assert_eq!(router.route(down, false), swallowed(report(down)));
        let up = left(Press::Up);
        assert_eq!(router.route(up, false), swallowed(report(up)));
    }

    #[test]
    fn motion_after_an_injected_move_while_parked_counts_from_where_it_moved_the_pointer() {
        // #39: another program moves the pointer off the park while it is away.
        let mut router = Router::default();
        router.park(PARK, None);
        let moved = Position { x: 1200, y: 700 };
        assert_eq!(router.route(Raw::Move(moved), true), passed(None));
        // Each real move is swallowed, so the pointer stays where the injected move left
        // it, and each one reports only the user's own motion, not the offset again.
        for _ in 0..3 {
            assert_eq!(
                router.route(Raw::Move(Position { x: 1202, y: 699 }), false),
                swallowed(Some(CapturedEvent::Motion(PointerMotion { dx: 2, dy: -1 })))
            );
        }
        // Not moving is not motion.
        assert_eq!(router.route(Raw::Move(moved), false), passed(None));
        // Our own move back onto the park counts from the park again.
        assert_eq!(router.route(Raw::Move(PARK), false), passed(None));
        assert_eq!(
            router.route(Raw::Move(Position { x: 961, y: 540 }), false),
            swallowed(Some(CapturedEvent::Motion(PointerMotion { dx: 1, dy: 0 })))
        );
        // Unparking forgets it.
        router.unpark(None);
        router.park(PARK, None);
        assert_eq!(
            router.route(Raw::Move(Position { x: 1202, y: 699 }), false),
            swallowed(Some(CapturedEvent::Motion(PointerMotion {
                dx: 242,
                dy: 159
            })))
        );
    }

    #[test]
    fn motion_counts_from_where_windows_says_the_pointer_was_before_each_move() {
        // #48: another program's SetCursorPos moves the pointer off the park and raises no
        // hook event, so only the position read inside the hook knows about it.
        let mut router = Router::default();
        router.park(PARK, None);
        let moved = Position { x: 1200, y: 700 };
        for _ in 0..3 {
            assert_eq!(
                router.route_from(Raw::Move(Position { x: 1202, y: 699 }), false, Some(moved)),
                swallowed(Some(CapturedEvent::Motion(PointerMotion { dx: 2, dy: -1 })))
            );
        }
        // Not moving is not motion.
        assert_eq!(
            router.route_from(Raw::Move(moved), false, Some(moved)),
            passed(None)
        );
        // If a later read fails, motion counts from where the pointer was last seen, not
        // from the park.
        assert_eq!(
            router.route_from(Raw::Move(Position { x: 1199, y: 700 }), false, None),
            swallowed(Some(CapturedEvent::Motion(PointerMotion { dx: -1, dy: 0 })))
        );
        // Our own move back onto the park is not motion.
        assert_eq!(
            router.route_from(Raw::Move(PARK), false, Some(moved)),
            passed(None)
        );
        // Input that isn't swallowed is reported where it is, whatever came before.
        router.unpark(None);
        let at = Raw::Move(Position { x: 5, y: 5 });
        assert_eq!(
            router.route_from(at, false, Some(moved)),
            passed(report(at))
        );
    }

    #[test]
    fn huge_motion_saturates_instead_of_overflowing() {
        let mut router = Router::default();
        router.park(Position { x: i32::MIN, y: 0 }, None);
        assert_eq!(
            router.route(Raw::Move(Position { x: i32::MAX, y: 0 }), false),
            swallowed(Some(CapturedEvent::Motion(PointerMotion {
                dx: i32::MAX,
                dy: 0
            })))
        );
    }

    #[test]
    fn a_button_held_across_the_edge_is_released_locally() {
        let mut router = Router::default();
        let down = left(Press::Down);
        assert_eq!(router.route(down, false), passed(report(down)));
        router.park(PARK, None);
        // The local app that saw the press gets the release; the peer never saw either. The
        // release is reported, since it drops a file drag carried away, but goes to no peer.
        let up = left(Press::Up);
        assert_eq!(router.route(up, false), passed(report(up)));
        // The next click is the peer's.
        let again = left(Press::Down);
        assert_eq!(router.route(again, false), swallowed(report(again)));
    }

    #[test]
    fn a_key_held_across_the_edge_repeats_and_releases_locally() {
        let mut router = Router::default();
        let down = key_event(SHIFT, Press::Down);
        assert_eq!(router.route(down, false), passed(report(down)));
        router.park(PARK, None);
        assert_eq!(router.route(down, false), passed(None));
        // Reported, in case its press reached the peer too; the crossing drops it otherwise.
        let up = key_event(SHIFT, Press::Up);
        assert_eq!(router.route(up, false), passed(report(up)));
        assert_eq!(router.route(down, false), swallowed(report(down)));
    }

    #[test]
    fn a_key_pressed_as_the_pointer_crosses_is_released_on_the_peer_too() {
        // The crossing goes away on a move, and a key goes down before this hook is told to
        // swallow: it reaches the local apps, and it is reported, so the crossing, already
        // away, sends it to the peer as well.
        let mut router = Router::default();
        let down = key_event(CTRL, Press::Down);
        assert_eq!(router.route(down, false), passed(report(down)));
        router.park(PARK, None);
        // Its repeats stay here, but its release is reported, so the peer that got the press
        // gets the release too and isn't left holding Ctrl.
        assert_eq!(router.route(down, false), passed(None));
        let up = key_event(CTRL, Press::Up);
        assert_eq!(router.route(up, false), passed(report(up)));
    }

    #[test]
    fn a_key_held_while_away_stays_away_after_the_pointer_returns() {
        let mut router = Router::default();
        router.park(PARK, None);
        let down = key_event(A, Press::Down);
        assert_eq!(router.route(down, false), swallowed(report(down)));
        router.unpark(None);
        // The peer released it when control came back (R-INPUT-001); no local app saw the
        // press, so none gets the repeat or the release.
        assert_eq!(router.route(down, false), swallowed(None));
        assert_eq!(
            router.route(key_event(A, Press::Up), false),
            swallowed(None)
        );
        assert_eq!(router.route(down, false), passed(report(down)));
    }

    #[test]
    fn a_release_with_no_press_follows_the_pointer() {
        let mut router = Router::default();
        let up = key_event(A, Press::Up);
        assert_eq!(router.route(up, false), passed(report(up)));
        router.park(PARK, None);
        assert_eq!(router.route(up, false), swallowed(report(up)));
    }

    #[test]
    fn injected_input_always_reaches_local_apps() {
        let mut router = Router::default();
        let at = Raw::Move(Position { x: 1, y: 2 });
        // Reported as software's move, which never crosses an edge.
        assert_eq!(
            router.route(at, true),
            passed(Some(CapturedEvent::InjectedAt(Position { x: 1, y: 2 })))
        );
        assert_eq!(router.route(key_event(A, Press::Down), true), passed(None));
        router.park(PARK, None);
        assert_eq!(router.route(at, true), passed(None));
        assert_eq!(router.route(left(Press::Down), true), passed(None));
        // Injected presses are not tracked, so they never pin a real key to a side.
        let down = key_event(A, Press::Down);
        assert_eq!(router.route(down, false), swallowed(report(down)));
    }

    #[test]
    fn a_move_from_before_parking_counts_from_where_the_pointer_was() {
        let edge = Position { x: 1919, y: 300 };
        let mut router = Router::default();
        router.park(PARK, Some(edge));
        // Computed from the edge before the pointer was parked: swallowed, so the pointer
        // stays parked, and reported as the motion it was.
        assert_eq!(
            router.route(Raw::Move(Position { x: 1922, y: 301 }), false),
            swallowed(Some(CapturedEvent::Motion(PointerMotion { dx: 3, dy: 1 })))
        );
        // The first move near the park ends that.
        assert_eq!(router.route(Raw::Move(PARK), false), passed(None));
        assert_eq!(
            router.route(Raw::Move(Position { x: 1922, y: 301 }), false),
            swallowed(Some(CapturedEvent::Motion(PointerMotion {
                dx: 962,
                dy: -239
            })))
        );
    }

    #[test]
    fn a_move_near_the_park_ends_settling_even_without_our_own_move() {
        let edge = Position { x: 1919, y: 300 };
        let mut router = Router::default();
        router.park(PARK, Some(edge));
        let near = Position { x: 965, y: 540 };
        assert_eq!(
            router.route(Raw::Move(near), false),
            swallowed(Some(CapturedEvent::Motion(PointerMotion { dx: 5, dy: 0 })))
        );
        // Settled: a move by the edge now counts from the park.
        assert_eq!(
            router.route(Raw::Move(Position { x: 1900, y: 300 }), false),
            swallowed(Some(CapturedEvent::Motion(PointerMotion {
                dx: 940,
                dy: -240
            })))
        );
    }

    #[test]
    fn a_move_from_before_returning_cannot_drag_the_pointer_back_to_the_park() {
        let edge = Position { x: 1919, y: 300 };
        let mut router = Router::default();
        router.park(PARK, Some(edge));
        router.unpark(Some(edge));
        assert_eq!(router.parked(), None);
        // Computed from the park while the peer had the pointer: swallowed, not reported.
        assert_eq!(
            router.route(Raw::Move(Position { x: 962, y: 541 }), false),
            swallowed(None)
        );
        let at = Raw::Move(Position { x: 1918, y: 300 });
        assert_eq!(router.route(at, false), passed(report(at)));
    }

    #[test]
    fn mouse_messages_decode() {
        let at = Position { x: 10, y: -20 };
        assert_eq!(mouse(WM_MOUSEMOVE, at, 0), Some(Raw::Move(at)));
        assert_eq!(
            mouse(WM_RBUTTONDOWN, at, 0),
            Some(Raw::Button(ButtonEvent {
                button: Button::Right,
                press: Press::Down,
            }))
        );
        assert_eq!(
            mouse(WM_MBUTTONUP, at, 0),
            Some(Raw::Button(ButtonEvent {
                button: Button::Middle,
                press: Press::Up,
            }))
        );
        assert_eq!(
            mouse(WM_XBUTTONDOWN, at, u32::from(XBUTTON1) << 16),
            Some(Raw::Button(ButtonEvent {
                button: Button::Back,
                press: Press::Down,
            }))
        );
        assert_eq!(
            mouse(WM_XBUTTONUP, at, u32::from(XBUTTON2) << 16),
            Some(Raw::Button(ButtonEvent {
                button: Button::Forward,
                press: Press::Up,
            }))
        );
        assert_eq!(mouse(WM_XBUTTONUP, at, 7 << 16), None);
        // One notch toward the user is -120 in the high word.
        let toward = u32::from((-120_i16).cast_unsigned()) << 16;
        assert_eq!(
            mouse(WM_MOUSEWHEEL, at, toward),
            Some(Raw::Wheel(Wheel { dx: 0, dy: -120 }))
        );
        assert_eq!(
            mouse(WM_MOUSEHWHEEL, at, 30 << 16),
            Some(Raw::Wheel(Wheel { dx: 30, dy: 0 }))
        );
        assert_eq!(mouse(0x0000, at, 0), None);
    }

    #[test]
    fn keys_decode_to_set_one_scan_codes() {
        const VK_A: u32 = 0x41;
        const VK_RCONTROL: u32 = 0xA3;
        assert_eq!(
            key(VK_A, 0x1E, false, false),
            Some(key_event(ScanCode(0x001E), Press::Down))
        );
        assert_eq!(
            key(VK_RCONTROL, 0x1D, true, true),
            Some(key_event(ScanCode(0xE01D), Press::Up))
        );
        assert_eq!(
            key(u32::from(VK_PAUSE), 0x45, false, false),
            Some(key_event(ScanCode(0xE11D), Press::Down))
        );
        assert_eq!(
            key(u32::from(VK_NUMLOCK), 0x45, true, false),
            Some(key_event(ScanCode(0x0045), Press::Down))
        );
        assert_eq!(key(VK_A, 0, false, false), None);
        assert_eq!(key(VK_A, 0x1E5, false, false), None);
    }

    #[test]
    fn an_unplugged_keyboard_releases_its_keys_on_the_peer_and_nothing_else() {
        let mut router = Router::default();
        router.park(PARK, None);
        for held in [CTRL, A] {
            router.route(key_event(held, Press::Down), false);
        }
        router.route(left(Press::Down), false);
        let up = |key| {
            CapturedEvent::Key(KeyEvent {
                key,
                press: Press::Up,
            })
        };
        assert_eq!(router.release_gone(Gone::Keyboard), [up(A), up(CTRL)]);
        assert_eq!(router.release_gone(Gone::Keyboard), []);
        // The mouse is still there, with its button held.
        assert_eq!(
            router.release_gone(Gone::Mouse),
            [CapturedEvent::Button(ButtonEvent {
                button: Button::Left,
                press: Press::Up,
            })]
        );
    }

    #[test]
    fn a_key_held_as_its_keyboard_went_works_at_once_when_plugged_back_in() {
        // Pressed while away, unplugged, and pressed again at home: the first press must
        // reach the local apps, not be taken for a repeat of the one that went to the peer.
        let mut router = Router::default();
        router.park(PARK, None);
        router.route(key_event(A, Press::Down), false);
        router.unpark(None);
        assert_eq!(router.release_gone(Gone::Keyboard), []);
        let down = key_event(A, Press::Down);
        assert_eq!(router.route(down, false), passed(report(down)));

        // And the other way round: held at home, unplugged, pressed again while away.
        assert_eq!(router.release_gone(Gone::Hooks), []);
        router.park(PARK, None);
        assert_eq!(router.route(down, false), swallowed(report(down)));
    }

    #[test]
    fn input_the_hooks_were_not_called_for_is_noticed_once() {
        let mut watch = Watch::new(1_000);
        assert!(!watch.missed(900), "older input was seen");
        assert!(!watch.missed(1_000 + MISSED_AFTER));
        assert!(watch.missed(1_001 + MISSED_AFTER));
        assert!(!watch.missed(1_001 + MISSED_AFTER), "told once");
        watch.saw(9_000);
        assert!(!watch.missed(8_990));
        // Across the wrap of the tick count.
        watch.saw(u32::MAX - 10);
        assert!(!watch.missed(5));
        assert!(watch.missed(2_000));
    }
}
