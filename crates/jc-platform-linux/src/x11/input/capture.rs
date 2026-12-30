//! [`X11Capture`]: the local mouse and keyboard, from XInput2 raw events.
//!
//! Raw events reach the root window whatever window has the focus, and even while a grab is
//! active. While input is local, each motion is answered with the pointer's position. While
//! input is swallowed, the pointer and keyboard are grabbed, so no local app sees them; the
//! pointer is parked at the centre of its monitor, each motion is reported as its distance
//! from there and the pointer is warped back by that much, so it never reaches an edge. Keys
//! come from the keyboard grab while swallowed, since the grab reports the key repeats that raw
//! events leave out.
//!
//! Input from an XTest device was injected, by JControl or another tool, so its keys and
//! buttons are not reported; its motion still moves the local pointer and is reported as
//! where it is.
//!
//! When a mouse or keyboard is unplugged, or turned off, the X server lets go of what it held
//! without a raw event. So the thread keeps what each device holds ([`Held`]) and reports the
//! releases itself, or a peer would be left with them down (R-INPUT-001).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use jc_core::msg::{
    ButtonEvent, KeyEvent, Monitor, PointerMotion, Position, Press, WHEEL_NOTCH, Wheel,
};
use jc_core::platform::{CapturedEvent, InputCapture, PlatformError, Sink};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xinput::{self, HierarchyMask, XIEventMask};
use x11rb::protocol::xproto::{ConnectionExt, EventMask, GrabMode, GrabStatus, Window};
use x11rb::rust_connection::RustConnection;
use x11rb::{CURRENT_TIME, NONE};

use super::keymap::{XButton, button_of, scan_code_of};
use super::thread::EventThread;
use super::{Shared, os_error};
use crate::x11::displays::read_monitors;

/// How many events wait for the runtime before the newest are dropped is the sink's to say;
/// this names the capture thread for debuggers and panics.
const THREAD_NAME: &str = "jc-x11-capture";

/// Captures the local mouse and keyboard on X11. Make one with [`X11Input::capture`](super::X11Input::capture).
#[derive(Debug)]
pub struct X11Capture {
    shared: Arc<Shared>,
    thread: Option<EventThread>,
    swallow: Arc<SwallowState>,
    /// Where the pointer was when swallowing began, to put it back there after.
    saved: Option<Position>,
}

/// What the capture thread reads about swallowing, without a lock (R-INPUT-002).
#[derive(Debug, Default)]
struct SwallowState {
    on: AtomicBool,
    /// The parked pointer's position, packed by [`pack`].
    park: AtomicU64,
}

const fn pack(at: Position) -> u64 {
    ((at.x as u32 as u64) << 32) | at.y as u32 as u64
}

const fn unpack(packed: u64) -> Position {
    Position {
        x: (packed >> 32) as u32 as i32,
        y: packed as u32 as i32,
    }
}

impl X11Capture {
    pub(super) fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            thread: None,
            swallow: Arc::new(SwallowState::default()),
            saved: None,
        }
    }

    fn capture_conn(&self) -> &RustConnection {
        &self.shared.capture_conn
    }

    fn select_raw_events(&self, on: bool) -> Result<(), PlatformError> {
        let mask = if on {
            XIEventMask::RAW_KEY_PRESS
                | XIEventMask::RAW_KEY_RELEASE
                | XIEventMask::RAW_BUTTON_PRESS
                | XIEventMask::RAW_BUTTON_RELEASE
                | XIEventMask::RAW_MOTION
        } else {
            XIEventMask::from(0_u32)
        };
        let devices = if on {
            XIEventMask::HIERARCHY
        } else {
            XIEventMask::from(0_u32)
        };
        xinput::ConnectionExt::xinput_xi_select_events(
            self.capture_conn(),
            self.shared.root,
            &[
                xinput::EventMask {
                    deviceid: xinput::Device::ALL_MASTER.into(),
                    mask: vec![mask],
                },
                // Devices coming and going, which the X server tells only of all devices.
                xinput::EventMask {
                    deviceid: xinput::Device::ALL.into(),
                    mask: vec![devices],
                },
            ],
        )
        .map_err(os_error("XISelectEvents"))?;
        self.capture_conn().flush().map_err(os_error("XFlush"))
    }

    fn pointer(&self) -> Result<Position, PlatformError> {
        let reply = self
            .capture_conn()
            .query_pointer(self.shared.root)
            .map_err(os_error("XQueryPointer"))?
            .reply()
            .map_err(os_error("XQueryPointer"))?;
        Ok(Position {
            x: reply.root_x.into(),
            y: reply.root_y.into(),
        })
    }

    fn warp_to(&self, at: Position) -> Result<(), PlatformError> {
        self.capture_conn()
            .warp_pointer(NONE, self.shared.root, 0, 0, 0, 0, clamp(at.x), clamp(at.y))
            .map_err(os_error("XWarpPointer"))?;
        Ok(())
    }

    fn grab(&self) -> Result<(), PlatformError> {
        let root = self.shared.root;
        let status = self
            .capture_conn()
            .grab_pointer(
                false,
                root,
                EventMask::NO_EVENT,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
                NONE,
                NONE,
                CURRENT_TIME,
            )
            .map_err(os_error("XGrabPointer"))?
            .reply()
            .map_err(os_error("XGrabPointer"))?
            .status;
        grabbed("XGrabPointer", status)?;
        let status = self
            .capture_conn()
            .grab_keyboard(false, root, CURRENT_TIME, GrabMode::ASYNC, GrabMode::ASYNC)
            .map_err(os_error("XGrabKeyboard"))
            .and_then(|cookie| cookie.reply().map_err(os_error("XGrabKeyboard")))
            .and_then(|reply| grabbed("XGrabKeyboard", reply.status));
        if status.is_err() {
            let _ = self.capture_conn().ungrab_pointer(CURRENT_TIME);
            let _ = self.capture_conn().flush();
        }
        status
    }

    fn ungrab(&self) -> Result<(), PlatformError> {
        self.capture_conn()
            .ungrab_keyboard(CURRENT_TIME)
            .map_err(os_error("XUngrabKeyboard"))?;
        self.capture_conn()
            .ungrab_pointer(CURRENT_TIME)
            .map_err(os_error("XUngrabPointer"))?;
        Ok(())
    }

    fn start_swallowing(&mut self) -> Result<(), PlatformError> {
        let pointer = self.pointer()?;
        let monitors = read_monitors(self.capture_conn(), self.shared.root)?;
        let park = park_point(&monitors.0, pointer);
        self.swallow.park.store(pack(park), Ordering::Release);
        self.grab()?;
        self.saved = Some(pointer);
        self.warp_to(park)?;
        self.capture_conn().flush().map_err(os_error("XFlush"))?;
        // Set only now: every pointer query the capture thread sends after this reaches the
        // X server after the warp, so it measures motion from the parked position.
        self.swallow.on.store(true, Ordering::Release);
        Ok(())
    }

    fn stop_swallowing(&mut self) -> Result<(), PlatformError> {
        if !self.swallow.on.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let warped = self.saved.take().map_or(Ok(()), |at| self.warp_to(at));
        let ungrabbed = self.ungrab();
        let flushed = self.capture_conn().flush().map_err(os_error("XFlush"));
        ungrabbed.and(warped).and(flushed)
    }
}

/// Clamps a desktop coordinate to X11's 16 bits.
fn clamp(value: i32) -> i16 {
    i16::try_from(value).unwrap_or(if value < 0 { i16::MIN } else { i16::MAX })
}

fn grabbed(op: &'static str, status: GrabStatus) -> Result<(), PlatformError> {
    if status == GrabStatus::SUCCESS {
        return Ok(());
    }
    Err(PlatformError::Os {
        op,
        message: format!("grab refused ({status:?}): another app holds a grab"),
    })
}

impl InputCapture for X11Capture {
    fn start(&mut self, sink: Sink<CapturedEvent>) -> Result<(), PlatformError> {
        self.stop()?;
        self.select_raw_events(true)?;
        let root = self.shared.root;
        let xtest = self.shared.xtest_devices.clone();
        let swallow = Arc::clone(&self.swallow);
        let mut held = Held::default();
        let thread = EventThread::spawn(
            &self.shared.capture_conn,
            root,
            THREAD_NAME,
            move |conn, event| {
                if let Event::XinputHierarchy(change) = &event {
                    for info in change.infos.iter().filter(|info| gone(info.flags)) {
                        for release in held.release(info.deviceid) {
                            sink.push(release);
                        }
                    }
                    return;
                }
                if let Some(seen) = seen(&event) {
                    held.saw(seen);
                }
                on_event(conn, root, &xtest, &swallow, &sink, &event);
            },
        );
        match thread {
            Ok(thread) => {
                self.thread = Some(thread);
                Ok(())
            }
            Err(error) => {
                let _ = self.select_raw_events(false);
                Err(error)
            }
        }
    }

    fn set_swallow(&mut self, swallow: bool) -> Result<(), PlatformError> {
        if self.thread.is_none() {
            return Err(PlatformError::NotRunning);
        }
        if swallow == self.swallow.on.load(Ordering::Acquire) {
            return Ok(());
        }
        if swallow {
            self.start_swallowing()
        } else {
            self.stop_swallowing()
        }
    }

    fn set_pointer_hidden(&mut self, hidden: bool) -> Result<(), PlatformError> {
        if self.thread.is_none() {
            return Err(PlatformError::NotRunning);
        }
        self.shared
            .update_visibility(|visibility| visibility.set_hidden_by_capture(hidden))
    }

    fn stop(&mut self) -> Result<(), PlatformError> {
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        let swallowing = self.stop_swallowing();
        let shown = self
            .shared
            .update_visibility(|visibility| visibility.set_hidden_by_capture(false));
        let deselected = self.select_raw_events(false);
        thread.stop();
        swallowing.and(shown).and(deselected)
    }
}

impl Drop for X11Capture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Runs on the capture thread for each event. It takes no lock of ours and touches no
/// network or disk (R-INPUT-002); the one wait is a `QueryPointer` round trip to the X server
/// per motion, on capture's own connection, which injection never uses.
fn on_event(
    conn: &RustConnection,
    root: Window,
    xtest: &[u16],
    swallow: &SwallowState,
    sink: &Sink<CapturedEvent>,
    event: &Event,
) {
    let Some(seen) = seen(event) else {
        return;
    };
    let swallowing = swallow.on.load(Ordering::Acquire);
    match step(seen, swallowing, xtest) {
        Step::Report(event) => {
            sink.push(event);
        }
        located @ (Step::Locate | Step::LocateInjected) => {
            let injected = located == Step::LocateInjected;
            let Ok(reply) = conn.query_pointer(root).map(|cookie| cookie.reply()) else {
                return;
            };
            let Ok(reply) = reply else {
                return;
            };
            let pointer = Position {
                x: reply.root_x.into(),
                y: reply.root_y.into(),
            };
            if !swallowing {
                sink.push(if injected {
                    CapturedEvent::InjectedAt(pointer)
                } else {
                    CapturedEvent::PointerAt(pointer)
                });
                return;
            }
            let park = unpack(swallow.park.load(Ordering::Acquire));
            if let Some(motion) = motion_from(park, pointer) {
                sink.push(CapturedEvent::Motion(motion));
                // Swallowing may have ended during the query; its warp back must stay put.
                if !swallow.on.load(Ordering::Acquire) {
                    return;
                }
                let _ =
                    conn.warp_pointer(NONE, NONE, 0, 0, 0, 0, clamp(-motion.dx), clamp(-motion.dy));
                let _ = conn.flush();
            }
        }
        Step::Ignore => {}
    }
}

/// An X11 event capture acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    /// A raw key event, from the device `source`.
    RawKey {
        keycode: u32,
        press: Press,
        source: u16,
    },
    /// A key event from the keyboard grab.
    GrabbedKey { keycode: u8, press: Press },
    /// A raw button event, from the device `source`.
    RawButton {
        number: u32,
        press: Press,
        source: u16,
    },
    /// A raw motion event, from the device `source`.
    RawMotion { source: u16 },
}

fn seen(event: &Event) -> Option<Seen> {
    Some(match event {
        Event::XinputRawKeyPress(raw) => Seen::RawKey {
            keycode: raw.detail,
            press: Press::Down,
            source: raw.sourceid,
        },
        Event::XinputRawKeyRelease(raw) => Seen::RawKey {
            keycode: raw.detail,
            press: Press::Up,
            source: raw.sourceid,
        },
        Event::XinputRawButtonPress(raw) => Seen::RawButton {
            number: raw.detail,
            press: Press::Down,
            source: raw.sourceid,
        },
        Event::XinputRawButtonRelease(raw) => Seen::RawButton {
            number: raw.detail,
            press: Press::Up,
            source: raw.sourceid,
        },
        Event::XinputRawMotion(raw) => Seen::RawMotion {
            source: raw.sourceid,
        },
        Event::KeyPress(key) => Seen::GrabbedKey {
            keycode: key.detail,
            press: Press::Down,
        },
        Event::KeyRelease(key) => Seen::GrabbedKey {
            keycode: key.detail,
            press: Press::Up,
        },
        _ => return None,
    })
}

/// Whether a device with these changes no longer sends anything.
fn gone(change: HierarchyMask) -> bool {
    change.intersects(HierarchyMask::SLAVE_REMOVED | HierarchyMask::DEVICE_DISABLED)
}

/// The keys and buttons each device holds down, from its raw events, oldest first. Raw
/// events come while input is swallowed too.
#[derive(Debug, Default)]
struct Held(Vec<(u16, HeldItem)>);

/// A key by its X11 keycode, or a button by its X11 number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeldItem {
    Key(u32),
    Button(u32),
}

impl Held {
    fn saw(&mut self, seen: Seen) {
        let (source, item, press) = match seen {
            Seen::RawKey {
                keycode,
                press,
                source,
            } => (source, HeldItem::Key(keycode), press),
            Seen::RawButton {
                number,
                press,
                source,
            } => (source, HeldItem::Button(number), press),
            Seen::GrabbedKey { .. } | Seen::RawMotion { .. } => return,
        };
        self.0.retain(|&held| held != (source, item));
        if press == Press::Down {
            self.0.push((source, item));
        }
    }

    /// The device `source` is gone: a release for each thing only it held, newest first.
    fn release(&mut self, source: u16) -> Vec<CapturedEvent> {
        let (mine, rest): (Vec<_>, Vec<_>) = self.0.drain(..).partition(|held| held.0 == source);
        self.0 = rest;
        let press = Press::Up;
        mine.into_iter()
            .rev()
            .filter(|(_, item)| !self.0.iter().any(|(_, other)| other == item))
            .filter_map(|(_, item)| match item {
                HeldItem::Key(keycode) => {
                    scan_code_of(keycode).map(|key| CapturedEvent::Key(KeyEvent { key, press }))
                }
                HeldItem::Button(number) => match button_of(number) {
                    Some(XButton::Button(button)) => {
                        Some(CapturedEvent::Button(ButtonEvent { button, press }))
                    }
                    Some(XButton::Notch(..)) | None => None,
                },
            })
            .collect()
    }
}

/// What to do with an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Hand this on.
    Report(CapturedEvent),
    /// The pointer moved: ask where it is.
    Locate,
    /// Software moved the pointer: ask where it is, and report it as its move.
    LocateInjected,
    /// Nothing.
    Ignore,
}

fn step(seen: Seen, swallowing: bool, xtest: &[u16]) -> Step {
    let key = |keycode: u32, press| {
        scan_code_of(keycode).map_or(Step::Ignore, |key| {
            Step::Report(CapturedEvent::Key(KeyEvent { key, press }))
        })
    };
    match seen {
        Seen::RawKey { source, .. } | Seen::RawButton { source, .. } if xtest.contains(&source) => {
            Step::Ignore
        }
        Seen::RawMotion { source } if xtest.contains(&source) => {
            if swallowing {
                Step::Ignore
            } else {
                Step::LocateInjected
            }
        }
        // While swallowed, keys come from the grab, which has the repeats.
        Seen::RawKey { .. } if swallowing => Step::Ignore,
        Seen::RawKey { keycode, press, .. } => key(keycode, press),
        Seen::GrabbedKey { keycode, press } if swallowing => key(keycode.into(), press),
        Seen::GrabbedKey { .. } => Step::Ignore,
        Seen::RawButton { number, press, .. } => match (button_of(number), press) {
            (Some(XButton::Button(button)), _) => {
                Step::Report(CapturedEvent::Button(ButtonEvent { button, press }))
            }
            (Some(XButton::Notch(dx, dy)), Press::Down) => {
                Step::Report(CapturedEvent::Wheel(Wheel {
                    dx: dx * WHEEL_NOTCH,
                    dy: dy * WHEEL_NOTCH,
                }))
            }
            (Some(XButton::Notch(..)), Press::Up) | (None, _) => Step::Ignore,
        },
        Seen::RawMotion { .. } => Step::Locate,
    }
}

/// How far the pointer moved from where it was parked, or `None` when it didn't.
fn motion_from(park: Position, pointer: Position) -> Option<PointerMotion> {
    let motion = PointerMotion {
        dx: pointer.x.saturating_sub(park.x),
        dy: pointer.y.saturating_sub(park.y),
    };
    (motion != PointerMotion { dx: 0, dy: 0 }).then_some(motion)
}

/// Where to park the pointer while input is swallowed: the centre of the monitor it is on,
/// so a motion of up to half that monitor in any direction stays on it. Off every monitor,
/// the centre of the first; with no monitors, where it is.
fn park_point(monitors: &[Monitor], pointer: Position) -> Position {
    monitors
        .iter()
        .find(|monitor| monitor.contains(pointer))
        .or_else(|| monitors.first())
        .map_or(pointer, |monitor| Position {
            x: monitor.origin.x.saturating_add(half(monitor.width)),
            y: monitor.origin.y.saturating_add(half(monitor.height)),
        })
}

fn half(length: u32) -> i32 {
    i32::try_from(length / 2).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jc_core::msg::{Button, Orientation, ScanCode};

    const MOUSE: u16 = 10;
    const XTEST: u16 = 4;

    fn run(seen: Seen, swallowing: bool) -> Step {
        step(seen, swallowing, &[XTEST, 5])
    }

    fn reported(event: CapturedEvent) -> Step {
        Step::Report(event)
    }

    #[test]
    fn keys_come_from_raw_events_while_local_and_from_the_grab_while_swallowed() {
        let a_down = reported(CapturedEvent::Key(KeyEvent {
            key: ScanCode(0x1E),
            press: Press::Down,
        }));
        let raw = Seen::RawKey {
            keycode: 38,
            press: Press::Down,
            source: MOUSE,
        };
        let grabbed = Seen::GrabbedKey {
            keycode: 38,
            press: Press::Down,
        };
        assert_eq!(run(raw, false), a_down);
        assert_eq!(run(grabbed, false), Step::Ignore);
        assert_eq!(run(raw, true), Step::Ignore);
        assert_eq!(run(grabbed, true), a_down);
    }

    #[test]
    fn injected_keys_and_buttons_are_not_reported() {
        for swallowing in [false, true] {
            let key = Seen::RawKey {
                keycode: 38,
                press: Press::Up,
                source: XTEST,
            };
            let button = Seen::RawButton {
                number: 1,
                press: Press::Down,
                source: XTEST,
            };
            assert_eq!(run(key, swallowing), Step::Ignore);
            assert_eq!(run(button, swallowing), Step::Ignore);
        }
    }

    #[test]
    fn injected_motion_is_located_only_while_local() {
        let motion = Seen::RawMotion { source: XTEST };
        assert_eq!(run(motion, false), Step::LocateInjected);
        assert_eq!(run(motion, true), Step::Ignore);
        let motion = Seen::RawMotion { source: MOUSE };
        assert_eq!(run(motion, false), Step::Locate);
        assert_eq!(run(motion, true), Step::Locate);
    }

    #[test]
    fn buttons_report_both_ways_and_wheel_clicks_once() {
        let button = |number, press| Seen::RawButton {
            number,
            press,
            source: MOUSE,
        };
        assert_eq!(
            run(button(3, Press::Down), true),
            reported(CapturedEvent::Button(ButtonEvent {
                button: Button::Right,
                press: Press::Down,
            }))
        );
        assert_eq!(
            run(button(9, Press::Up), false),
            reported(CapturedEvent::Button(ButtonEvent {
                button: Button::Forward,
                press: Press::Up,
            }))
        );
        assert_eq!(
            run(button(4, Press::Down), false),
            reported(CapturedEvent::Wheel(Wheel {
                dx: 0,
                dy: WHEEL_NOTCH,
            }))
        );
        assert_eq!(
            run(button(6, Press::Down), true),
            reported(CapturedEvent::Wheel(Wheel {
                dx: -WHEEL_NOTCH,
                dy: 0,
            }))
        );
        assert_eq!(run(button(4, Press::Up), false), Step::Ignore);
        assert_eq!(run(button(12, Press::Down), false), Step::Ignore);
    }

    #[test]
    fn an_unplugged_device_releases_what_only_it_held() {
        const KEYBOARD: u16 = 11;
        const OTHER: u16 = 12;
        let key = |keycode, press, source| Seen::RawKey {
            keycode,
            press,
            source,
        };
        let mut held = Held::default();
        held.saw(key(37, Press::Down, KEYBOARD)); // Ctrl
        held.saw(key(38, Press::Down, KEYBOARD)); // A
        held.saw(key(38, Press::Down, KEYBOARD)); // repeated
        held.saw(key(50, Press::Down, KEYBOARD)); // Shift, let go before
        held.saw(key(50, Press::Up, KEYBOARD));
        held.saw(key(39, Press::Down, KEYBOARD)); // S, held on both keyboards
        held.saw(key(39, Press::Down, OTHER));
        held.saw(Seen::RawButton {
            number: 1,
            press: Press::Down,
            source: MOUSE,
        });

        let up = |key| {
            CapturedEvent::Key(KeyEvent {
                key: ScanCode(key),
                press: Press::Up,
            })
        };
        assert_eq!(held.release(KEYBOARD), [up(0x1E), up(0x1D)]);
        assert_eq!(held.release(KEYBOARD), []);
        assert_eq!(
            held.release(MOUSE),
            [CapturedEvent::Button(ButtonEvent {
                button: Button::Left,
                press: Press::Up,
            })]
        );
        assert_eq!(held.release(OTHER), [up(0x1F)]);
    }

    #[test]
    fn only_a_device_removed_or_turned_off_is_gone() {
        assert!(gone(HierarchyMask::SLAVE_REMOVED));
        assert!(gone(HierarchyMask::DEVICE_DISABLED));
        assert!(!gone(HierarchyMask::SLAVE_ADDED));
        assert!(!gone(HierarchyMask::DEVICE_ENABLED));
    }

    #[test]
    fn unknown_keys_are_dropped() {
        let raw = Seen::RawKey {
            keycode: 3,
            press: Press::Down,
            source: MOUSE,
        };
        assert_eq!(run(raw, false), Step::Ignore);
    }

    #[test]
    fn motion_is_measured_from_the_parked_position() {
        let park = Position { x: 960, y: 540 };
        assert_eq!(motion_from(park, park), None);
        assert_eq!(
            motion_from(park, Position { x: 955, y: 548 }),
            Some(PointerMotion { dx: -5, dy: 8 })
        );
    }

    #[test]
    fn packed_positions_keep_their_sign() {
        for at in [
            Position { x: 0, y: 0 },
            Position { x: -1920, y: 1080 },
            Position { x: 3840, y: -2160 },
            Position {
                x: i32::MIN,
                y: i32::MAX,
            },
        ] {
            assert_eq!(unpack(pack(at)), at);
        }
    }

    fn monitor(x: i32, y: i32, width: u32, height: u32) -> Monitor {
        Monitor {
            name: String::from("test"),
            origin: Position { x, y },
            width,
            height,
            orientation: Orientation::Landscape,
            primary: false,
            scale_percent: 100,
        }
    }

    #[test]
    fn the_pointer_parks_at_the_centre_of_its_own_monitor() {
        let monitors = [monitor(0, 0, 1920, 1080), monitor(-1080, -300, 1080, 1920)];
        assert_eq!(
            park_point(&monitors, Position { x: 1919, y: 500 }),
            Position { x: 960, y: 540 }
        );
        assert_eq!(
            park_point(&monitors, Position { x: -1080, y: 0 }),
            Position { x: -540, y: 660 }
        );
        assert_eq!(
            park_point(&monitors, Position { x: 5000, y: 5000 }),
            Position { x: 960, y: 540 }
        );
        assert_eq!(
            park_point(&[], Position { x: 7, y: 8 }),
            Position { x: 7, y: 8 }
        );
    }

    #[test]
    fn coordinates_clamp_to_sixteen_bits() {
        assert_eq!(clamp(1234), 1234);
        assert_eq!(clamp(-40_000), i16::MIN);
        assert_eq!(clamp(40_000), i16::MAX);
    }
}
