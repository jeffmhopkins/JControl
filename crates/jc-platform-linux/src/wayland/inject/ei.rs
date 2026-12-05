//! [`EiSender`]: a libei sender client on the socket the RemoteDesktop portal hands over.
//!
//! It speaks the protocol through `reis`'s low-level bindings, without a runtime: every call
//! first reads what GNOME sent (pings, devices added, paused or resumed), then writes its
//! events and a frame, and flushes. Nothing waits on GNOME after the connection is up.

use std::{
    io,
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

use jc_core::msg::{ButtonEvent, KeyEvent, PointerMotion, Position, Press, Wheel};
use jc_core::platform::{InputInject, PlatformError};
use reis::{
    PendingRequestResult,
    ei::{self, button::ButtonState, handshake::ContextType, keyboard::KeyState},
    handshake::EiHandshaker,
};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::retry_on_intr,
    time::{ClockId, clock_gettime},
};

use super::{
    keys::{evdev_button, evdev_key},
    pointer::{Notches, Region, to_stage},
};

/// evdev's `KEY_ESC`.
const KEY_ESC: u32 = 1;

/// The client name GNOME shows for the connection.
const CLIENT_NAME: &str = "JControl";

/// The seat capabilities bound: everything a mouse and a keyboard do.
const WANTED: [&str; 5] = [
    "ei_pointer",
    "ei_pointer_absolute",
    "ei_button",
    "ei_scroll",
    "ei_keyboard",
];

/// What an event needs from a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Need {
    Pointer,
    Absolute,
    Button,
    Scroll,
    Keyboard,
}

/// One device GNOME added, with the interfaces it offers.
#[derive(Debug, Default)]
struct DeviceState {
    pointer: Option<ei::Pointer>,
    absolute: Option<ei::PointerAbsolute>,
    button: Option<ei::Button>,
    scroll: Option<ei::Scroll>,
    keyboard: Option<ei::Keyboard>,
    regions: Vec<Region>,
    /// Between `ei_device.resumed` and `ei_device.paused`: events may be sent.
    emulating: bool,
}

impl DeviceState {
    const fn has(&self, need: Need) -> bool {
        match need {
            Need::Pointer => self.pointer.is_some(),
            Need::Absolute => self.absolute.is_some(),
            Need::Button => self.button.is_some(),
            Need::Scroll => self.scroll.is_some(),
            Need::Keyboard => self.keyboard.is_some(),
        }
    }
}

/// A connected libei sender.
///
/// Dropping it releases every key and button it still holds, then disconnects
/// (R-INPUT-001); GNOME also releases what a vanished client held.
#[derive(Debug)]
pub(super) struct EiSender {
    context: ei::Context,
    connection: ei::Connection,
    /// The last serial GNOME sent, which every frame repeats.
    serial: u32,
    /// The next `ei_device.start_emulating` sequence number.
    sequence: u32,
    seats: Vec<(ei::Seat, u64)>,
    devices: Vec<(ei::Device, DeviceState)>,
    /// GNOME disconnected us, or the socket closed.
    ended: bool,
    notches: Notches,
    factor: f64,
    held_keys: Vec<u32>,
    held_buttons: Vec<u32>,
}

impl EiSender {
    /// Shakes hands on `socket` as a sender, binds the seat's pointer and keyboard
    /// capabilities, and waits until GNOME has resumed a pointer and a keyboard device, for at
    /// most `timeout`.
    ///
    /// # Errors
    /// [`PlatformError::Denied`] when GNOME disconnects, or [`PlatformError::Os`] on a socket
    /// or protocol error, or when the devices don't come in time.
    pub(super) fn connect(socket: UnixStream, timeout: Duration) -> Result<Self, PlatformError> {
        let deadline = Instant::now() + timeout;
        let context = ei::Context::new(socket).map_err(os("opening the libei socket"))?;
        let mut handshaker = EiHandshaker::new(CLIENT_NAME, ContextType::Sender);
        let handshake = 'handshake: loop {
            wait_readable(&context, deadline)?;
            read(&context)?;
            while let Some(result) = context.pending_event() {
                let Some(event) = parsed(result)? else {
                    continue;
                };
                let done = handshaker
                    .handle_event(event)
                    .map_err(|error| PlatformError::Os {
                        op: "the libei handshake",
                        message: error.to_string(),
                    })?;
                if let Some(done) = done {
                    break 'handshake done;
                }
            }
        };
        let mut sender = Self {
            context,
            connection: handshake.connection,
            serial: handshake.serial,
            sequence: 0,
            seats: Vec::new(),
            devices: Vec::new(),
            ended: false,
            notches: Notches::default(),
            factor: 1.0,
            held_keys: Vec::new(),
            held_buttons: Vec::new(),
        };
        loop {
            sender.dispatch()?;
            sender.flush()?;
            if sender.ended {
                return Err(ended());
            }
            let ready = |need| {
                sender
                    .devices
                    .iter()
                    .any(|(_, d)| d.emulating && d.has(need))
            };
            if ready(Need::Keyboard) && (ready(Need::Pointer) || ready(Need::Absolute)) {
                return Ok(sender);
            }
            wait_readable(&sender.context, deadline)?;
            if read(&sender.context).is_err() {
                return Err(ended());
            }
        }
    }

    /// Sets the desktop's scale: desktop pixels per stage pixel, for absolute moves. A value
    /// that is not a positive number is ignored, keeping the last good one.
    pub(super) fn set_factor(&mut self, factor: f64) {
        if factor.is_finite() && factor > 0.0 {
            self.factor = factor;
        }
    }

    /// Moves the pointer to the desktop point `at`, through the absolute device whose region
    /// holds it, or the nearest region.
    fn absolute(&mut self, at: Position) -> Result<(), PlatformError> {
        self.pump()?;
        let usable: Vec<(usize, Region)> = self
            .devices
            .iter()
            .enumerate()
            .filter(|(_, (_, d))| d.emulating && d.absolute.is_some())
            .flat_map(|(index, (_, d))| d.regions.iter().map(move |r| (index, *r)))
            .collect();
        let regions: Vec<Region> = usable.iter().map(|(_, r)| *r).collect();
        let Some((region, x, y)) = to_stage(&regions, self.factor, at) else {
            return Err(self.missing(Need::Absolute));
        };
        let index = usable[region].0;
        if let Some(absolute) = &self.devices[index].1.absolute {
            // libei carries f32; stage pixels are far inside its exact range.
            absolute.motion_absolute(x as f32, y as f32);
        }
        self.frame(index)
    }

    /// Moves the pointer by `dx`, `dy`.
    fn relative(&mut self, dx: f32, dy: f32) -> Result<(), PlatformError> {
        self.send(Need::Pointer, |d| {
            if let Some(pointer) = &d.pointer {
                pointer.motion_relative(dx, dy);
            }
        })
    }

    /// Presses or releases the evdev button `code`.
    fn button_code(&mut self, code: u32, down: bool) -> Result<(), PlatformError> {
        let state = if down {
            ButtonState::Press
        } else {
            ButtonState::Released
        };
        self.send(Need::Button, |d| {
            if let Some(button) = &d.button {
                button.button(code, state);
            }
        })?;
        track(&mut self.held_buttons, code, down);
        Ok(())
    }

    /// Turns the wheel, sending only whole notches ([`Notches`]).
    fn scroll(&mut self, wheel: Wheel) -> Result<(), PlatformError> {
        let mut notches = self.notches;
        let (x, y) = notches.add(wheel);
        if (x, y) != (0, 0) {
            self.send(Need::Scroll, |d| {
                if let Some(scroll) = &d.scroll {
                    scroll.scroll_discrete(x, y);
                }
            })?;
        }
        self.notches = notches;
        Ok(())
    }

    /// Presses or releases the evdev key `code`.
    fn key_code(&mut self, code: u32, down: bool) -> Result<(), PlatformError> {
        let state = if down {
            KeyState::Press
        } else {
            KeyState::Released
        };
        self.send(Need::Keyboard, |d| {
            if let Some(keyboard) = &d.keyboard {
                keyboard.key(code, state);
            }
        })?;
        track(&mut self.held_keys, code, down);
        Ok(())
    }

    /// Sends `event` through the first usable device that offers `need`, preferring the
    /// relative pointer for buttons and the wheel, then frames and flushes it.
    fn send(&mut self, need: Need, event: impl FnOnce(&DeviceState)) -> Result<(), PlatformError> {
        self.pump()?;
        let usable = |d: &DeviceState| d.emulating && d.has(need);
        let index = self
            .devices
            .iter()
            .position(|(_, d)| usable(d) && d.pointer.is_some())
            .or_else(|| self.devices.iter().position(|(_, d)| usable(d)))
            .ok_or_else(|| self.missing(need))?;
        event(&self.devices[index].1);
        self.frame(index)
    }

    fn frame(&mut self, index: usize) -> Result<(), PlatformError> {
        self.devices[index].0.frame(self.serial, now_micros());
        self.flush()
    }

    /// Why no device can take an event that needs `need`.
    fn missing(&self, need: Need) -> PlatformError {
        if self.devices.iter().any(|(_, d)| d.has(need)) {
            PlatformError::Denied("GNOME paused remote input")
        } else {
            PlatformError::Unsupported("GNOME offered no device for this input")
        }
    }

    /// Reads and handles whatever GNOME sent since the last call, without waiting.
    fn pump(&mut self) -> Result<(), PlatformError> {
        if !self.ended {
            match self.context.read() {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => self.ended = true,
                Err(error) => return Err(os("reading the libei socket")(error)),
            }
        }
        self.dispatch()?;
        self.flush()?;
        if self.ended { Err(ended()) } else { Ok(()) }
    }

    fn flush(&self) -> Result<(), PlatformError> {
        self.context
            .flush()
            .map_err(|errno| os("writing the libei socket")(io::Error::from(errno)))
    }

    /// Handles every event already read.
    fn dispatch(&mut self) -> Result<(), PlatformError> {
        while let Some(result) = self.context.pending_event() {
            if let Some(event) = parsed(result)? {
                self.handle(event);
            }
        }
        Ok(())
    }

    fn handle(&mut self, event: ei::Event) {
        match event {
            ei::Event::Connection(_, event) => match event {
                ei::connection::Event::Seat { seat } => self.seats.push((seat, 0)),
                ei::connection::Event::Ping { ping } => ping.done(0),
                ei::connection::Event::Disconnected { .. } => self.ended = true,
                _ => {}
            },
            ei::Event::Seat(seat, event) => self.handle_seat(&seat, event),
            ei::Event::Device(device, event) => self.handle_device(&device, event),
            ei::Event::Keyboard(_, ei::keyboard::Event::Modifiers { serial, .. }) => {
                self.serial = serial;
            }
            _ => {}
        }
    }

    fn handle_seat(&mut self, seat: &ei::Seat, event: ei::seat::Event) {
        let mask = self
            .seats
            .iter_mut()
            .find(|(s, _)| s == seat)
            .map(|(_, m)| m);
        match event {
            ei::seat::Event::Capability {
                mask: bit,
                interface,
            } => {
                if let Some(mask) = mask
                    && WANTED.contains(&interface.as_str())
                {
                    *mask |= bit;
                }
            }
            ei::seat::Event::Done => seat.bind(mask.map_or(0, |m| *m)),
            ei::seat::Event::Device { device } => {
                self.devices.push((device, DeviceState::default()));
            }
            ei::seat::Event::Destroyed { serial } => {
                self.serial = serial;
                self.seats.retain(|(s, _)| s != seat);
            }
            _ => {}
        }
    }

    fn handle_device(&mut self, device: &ei::Device, event: ei::device::Event) {
        let Some(index) = self.devices.iter().position(|(d, _)| d == device) else {
            return;
        };
        let state = &mut self.devices[index].1;
        match event {
            ei::device::Event::Region {
                offset_x,
                offset_y,
                width,
                hight,
                ..
            } => state.regions.push(Region {
                x: offset_x,
                y: offset_y,
                width,
                height: hight,
            }),
            ei::device::Event::Interface { object } => match object.interface() {
                "ei_pointer" => state.pointer = object.downcast(),
                "ei_pointer_absolute" => state.absolute = object.downcast(),
                "ei_button" => state.button = object.downcast(),
                "ei_scroll" => state.scroll = object.downcast(),
                "ei_keyboard" => state.keyboard = object.downcast(),
                _ => {}
            },
            ei::device::Event::Resumed { serial } => {
                state.emulating = true;
                self.serial = serial;
                device.start_emulating(serial, self.sequence);
                self.sequence = self.sequence.wrapping_add(1);
            }
            ei::device::Event::Paused { serial } => {
                state.emulating = false;
                self.serial = serial;
            }
            ei::device::Event::Destroyed { serial } => {
                self.serial = serial;
                self.devices.remove(index);
            }
            _ => {}
        }
    }

    /// Presses and releases Escape, which cancels a drag in progress.
    pub(super) fn tap_escape(&mut self) -> Result<(), PlatformError> {
        self.key_code(KEY_ESC, true)?;
        self.key_code(KEY_ESC, false)
    }

    /// Releases every key, then every button, still held, each newest first.
    fn release_held(&mut self) {
        for code in std::mem::take(&mut self.held_keys).into_iter().rev() {
            if self.key_code(code, false).is_err() {
                return;
            }
        }
        for code in std::mem::take(&mut self.held_buttons).into_iter().rev() {
            if self.button_code(code, false).is_err() {
                return;
            }
        }
    }
}

impl InputInject for EiSender {
    fn move_to(&mut self, at: Position) -> Result<(), PlatformError> {
        self.absolute(at)
    }

    fn motion(&mut self, by: PointerMotion) -> Result<(), PlatformError> {
        // A pointer movement is far inside f32's exact integer range.
        self.relative(by.dx as f32, by.dy as f32)
    }

    fn button(&mut self, event: ButtonEvent) -> Result<(), PlatformError> {
        self.button_code(evdev_button(event.button), event.press == Press::Down)
    }

    fn wheel(&mut self, wheel: Wheel) -> Result<(), PlatformError> {
        self.scroll(wheel)
    }

    fn key(&mut self, event: KeyEvent) -> Result<(), PlatformError> {
        let code = evdev_key(event.key)
            .ok_or(PlatformError::Unsupported("a key Linux has no code for"))?;
        self.key_code(code, event.press == Press::Down)
    }

    /// GNOME shows the pointer on any motion from a pointer device, so a motion of nothing
    /// shows it at once. When `shown` is false, GNOME's own rule (hide it on touch) applies
    /// again by itself, so there is nothing to send.
    fn set_pointer_shown(&mut self, shown: bool) -> Result<(), PlatformError> {
        if shown {
            self.relative(0.0, 0.0)
        } else {
            Ok(())
        }
    }
}

impl Drop for EiSender {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        self.release_held();
        self.connection.disconnect();
        // Nothing to do on failure: GNOME also releases what a vanished client held.
        let _flushed = self.context.flush();
    }
}

/// Records `code` as held after a press and as released after a release.
fn track(held: &mut Vec<u32>, code: u32, down: bool) {
    if down {
        if !held.contains(&code) {
            held.push(code);
        }
    } else {
        held.retain(|&c| c != code);
    }
}

fn parsed(result: PendingRequestResult<ei::Event>) -> Result<Option<ei::Event>, PlatformError> {
    match result {
        PendingRequestResult::Request(event) => Ok(Some(event)),
        PendingRequestResult::ParseError(error) => Err(PlatformError::Os {
            op: "reading a libei message",
            message: error.to_string(),
        }),
        // An event for an object already gone, such as a device removed meanwhile.
        PendingRequestResult::InvalidObject(_) => Ok(None),
    }
}

fn read(context: &ei::Context) -> Result<(), PlatformError> {
    match context.read() {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Err(ended()),
        Err(error) => Err(os("reading the libei socket")(error)),
        Ok(_) => Ok(()),
    }
}

/// Waits until the socket is readable or `deadline` passes.
fn wait_readable(context: &ei::Context, deadline: Instant) -> Result<(), PlatformError> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(PlatformError::Os {
            op: "connecting to libei",
            message: "GNOME offered no pointer and keyboard in time".to_owned(),
        });
    }
    let timeout = Timespec {
        tv_sec: i64::try_from(left.as_secs()).unwrap_or(i64::MAX),
        tv_nsec: i64::from(left.subsec_nanos()),
    };
    let mut fds = [PollFd::new(context, PollFlags::IN)];
    retry_on_intr(|| poll(&mut fds, Some(&timeout)))
        .map_err(|errno| os("waiting on the libei socket")(io::Error::from(errno)))?;
    Ok(())
}

/// Microseconds on the monotonic clock, the time base of libei frames.
fn now_micros() -> u64 {
    let now = clock_gettime(ClockId::Monotonic);
    let seconds = u64::try_from(now.tv_sec).unwrap_or(0);
    let micros = u64::try_from(now.tv_nsec).unwrap_or(0) / 1_000;
    seconds.saturating_mul(1_000_000).saturating_add(micros)
}

const fn ended() -> PlatformError {
    PlatformError::Denied("the remote desktop session ended")
}

fn os(op: &'static str) -> impl Fn(io::Error) -> PlatformError {
    move |error| PlatformError::Os {
        op,
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use jc_core::msg::{Button, ScanCode};
    use jc_core::platform::HeldInput;

    use super::super::fake_eis::{Command, FakeEis, Seen};
    use super::*;

    const SCREENS: [(u32, u32, u32, u32); 2] = [(0, 0, 1920, 1080), (1920, 0, 1280, 1024)];
    const SHIFT: ScanCode = ScanCode(0x002A);
    const A: ScanCode = ScanCode(0x001E);
    const RIGHT_CTRL: ScanCode = ScanCode(0xE01D);

    fn connected() -> (FakeEis, EiSender) {
        let (fake, socket) = FakeEis::start(SCREENS.to_vec(), true);
        let sender = EiSender::connect(socket, Duration::from_secs(5)).expect("connects");
        (fake, sender)
    }

    fn key(key: ScanCode, press: Press) -> KeyEvent {
        KeyEvent { key, press }
    }

    fn button(button: Button, press: Press) -> ButtonEvent {
        ButtonEvent { button, press }
    }

    #[test]
    fn every_kind_of_input_reaches_gnome_as_libei_events() {
        let (fake, mut sender) = connected();

        sender
            .motion(PointerMotion { dx: 3, dy: -4 })
            .expect("moves");
        assert_eq!(fake.next(), Seen::Motion(3.0, -4.0));

        sender
            .move_to(Position { x: 2000, y: 100 })
            .expect("moves to");
        assert_eq!(fake.next(), Seen::Absolute(2000.0, 100.0));

        sender
            .button(button(Button::Right, Press::Down))
            .expect("presses");
        sender
            .button(button(Button::Right, Press::Up))
            .expect("releases");
        assert_eq!(fake.next(), Seen::Button(0x111, true));
        assert_eq!(fake.next(), Seen::Button(0x111, false));

        sender.wheel(Wheel { dx: 0, dy: 60 }).expect("half a notch");
        sender
            .wheel(Wheel { dx: 0, dy: 60 })
            .expect("the other half");
        assert_eq!(fake.next(), Seen::Scroll(0, -120));

        sender.key(key(RIGHT_CTRL, Press::Down)).expect("presses");
        sender.key(key(RIGHT_CTRL, Press::Up)).expect("releases");
        assert_eq!(fake.next(), Seen::Key(97, true));
        assert_eq!(fake.next(), Seen::Key(97, false));

        sender.set_pointer_shown(true).expect("shows");
        assert_eq!(fake.next(), Seen::Motion(0.0, 0.0));
        sender.set_pointer_shown(false).expect("hands back");
        fake.assert_quiet();
    }

    #[test]
    fn cancelling_a_drag_taps_escape_and_holds_nothing() {
        let (fake, mut sender) = connected();
        sender.tap_escape().expect("taps");
        assert_eq!(fake.next(), Seen::Key(1, true));
        assert_eq!(fake.next(), Seen::Key(1, false));
        drop(sender);
        assert_eq!(fake.next(), Seen::Disconnect);
    }

    #[test]
    fn a_point_off_the_desktop_lands_on_its_nearest_edge_and_the_factor_applies() {
        let (fake, mut sender) = connected();
        sender
            .move_to(Position { x: 2500, y: 1060 })
            .expect("moves to");
        assert_eq!(fake.next(), Seen::Absolute(2500.0, 1023.0));
        sender.set_factor(2.0);
        sender
            .move_to(Position { x: 3000, y: 400 })
            .expect("moves to");
        assert_eq!(fake.next(), Seen::Absolute(1500.0, 200.0));
    }

    #[test]
    fn a_key_linux_has_no_code_for_is_refused_and_not_held() {
        let (fake, mut sender) = connected();
        assert_eq!(
            sender.key(key(ScanCode(0x0055), Press::Down)),
            Err(PlatformError::Unsupported("a key Linux has no code for"))
        );
        drop(sender);
        assert_eq!(fake.next(), Seen::Disconnect);
    }

    #[test]
    fn dropping_the_sender_releases_what_it_holds_newest_first_then_disconnects() {
        let (fake, mut sender) = connected();
        sender.key(key(SHIFT, Press::Down)).expect("presses");
        sender.key(key(A, Press::Down)).expect("presses");
        sender.key(key(A, Press::Down)).expect("auto-repeats");
        sender.key(key(A, Press::Up)).expect("releases");
        sender.key(key(RIGHT_CTRL, Press::Down)).expect("presses");
        sender
            .button(button(Button::Left, Press::Down))
            .expect("presses");
        for expected in [
            Seen::Key(42, true),
            Seen::Key(30, true),
            Seen::Key(30, true),
            Seen::Key(30, false),
            Seen::Key(97, true),
            Seen::Button(0x110, true),
        ] {
            assert_eq!(fake.next(), expected);
        }

        drop(sender);

        assert_eq!(fake.next(), Seen::Key(97, false));
        assert_eq!(fake.next(), Seen::Key(42, false));
        assert_eq!(fake.next(), Seen::Button(0x110, false));
        assert_eq!(fake.next(), Seen::Disconnect);
    }

    #[test]
    fn handing_control_back_releases_everything_through_held_input() {
        let (fake, sender) = connected();
        let mut held = HeldInput::new(sender);
        held.key(key(SHIFT, Press::Down)).expect("presses");
        held.button(button(Button::Back, Press::Down))
            .expect("presses");
        assert_eq!(fake.next(), Seen::Key(42, true));
        assert_eq!(fake.next(), Seen::Button(0x113, true));

        held.release_all().expect("releases");

        assert_eq!(fake.next(), Seen::Key(42, false));
        assert_eq!(fake.next(), Seen::Button(0x113, false));
        // Nothing is left for the drop to release.
        drop(held);
        assert_eq!(fake.next(), Seen::Disconnect);
    }

    #[test]
    fn while_gnome_pauses_the_devices_input_is_refused_and_resumes_after() {
        let (fake, mut sender) = connected();
        fake.command(Command::Pause);
        assert_eq!(
            sender.motion(PointerMotion { dx: 1, dy: 1 }),
            Err(PlatformError::Denied("GNOME paused remote input"))
        );
        fake.command(Command::Resume);
        sender
            .motion(PointerMotion { dx: 1, dy: 1 })
            .expect("moves");
        assert_eq!(fake.next(), Seen::Motion(1.0, 1.0));
    }

    #[test]
    fn when_gnome_ends_the_session_every_call_says_so_and_drop_sends_nothing() {
        let (fake, mut sender) = connected();
        sender.key(key(A, Press::Down)).expect("presses");
        assert_eq!(fake.next(), Seen::Key(30, true));
        fake.command(Command::Disconnect);
        let ended = Err(PlatformError::Denied("the remote desktop session ended"));
        assert_eq!(sender.key(key(A, Press::Up)), ended);
        assert_eq!(sender.motion(PointerMotion { dx: 1, dy: 0 }), ended);
        drop(sender);
        fake.assert_quiet();
    }

    #[test]
    fn connecting_gives_up_when_gnome_offers_no_devices() {
        let (_fake, socket) = FakeEis::start(Vec::new(), false);
        let started = Instant::now();
        let error = EiSender::connect(socket, Duration::from_millis(300)).expect_err("times out");
        assert!(matches!(
            error,
            PlatformError::Os {
                op: "connecting to libei",
                ..
            }
        ));
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
