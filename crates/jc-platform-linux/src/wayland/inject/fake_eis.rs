//! A fake GNOME for the tests: a libei server, built from `reis`'s EIS side, on one end of a
//! socket pair. It offers a relative pointer, an absolute pointer with the given regions and
//! a keyboard, as GNOME does, and reports every event it receives.

use std::{
    os::unix::net::UnixStream,
    sync::mpsc::{Receiver, Sender, channel},
    thread::JoinHandle,
    time::Duration,
};

use reis::{
    PendingRequestResult,
    eis::{self, connection::DisconnectReason, device::DeviceType},
    enumflags2::BitFlags,
    handshake::EisHandshaker,
    request::{Device, DeviceCapability, EisRequest, EisRequestConverter},
};
use rustix::event::{PollFd, PollFlags, Timespec, poll};

/// What the fake received, in order.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Seen {
    Motion(f32, f32),
    Absolute(f32, f32),
    Button(u32, bool),
    Scroll(i32, i32),
    Key(u32, bool),
    /// The client sent `ei_connection.disconnect`.
    Disconnect,
    /// A [`Command`] was carried out and flushed.
    Done,
}

/// Something for the fake to do.
#[derive(Debug, Clone, Copy)]
pub(super) enum Command {
    Pause,
    Resume,
    Disconnect,
}

pub(super) struct FakeEis {
    seen: Receiver<Seen>,
    commands: Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

/// A region as `(x, y, width, height)`.
pub(super) type Rect = (u32, u32, u32, u32);

impl FakeEis {
    /// Starts the fake, returning it and the client's end of the socket. With `devices`
    /// false it never adds a device.
    pub(super) fn start(regions: Vec<Rect>, devices: bool) -> (Self, UnixStream) {
        let (client, server) = UnixStream::pair().expect("socket pair");
        let (seen_tx, seen) = channel();
        let (commands, commands_rx) = channel();
        let thread =
            std::thread::spawn(move || serve(server, &regions, devices, &seen_tx, &commands_rx));
        let fake = Self {
            seen,
            commands,
            thread: Some(thread),
        };
        (fake, client)
    }

    /// The next thing the fake received.
    pub(super) fn next(&self) -> Seen {
        self.seen
            .recv_timeout(Duration::from_secs(5))
            .expect("the fake received something in time")
    }

    /// Nothing more arrives for a moment.
    pub(super) fn assert_quiet(&self) {
        assert_eq!(
            self.seen.recv_timeout(Duration::from_millis(100)).ok(),
            None
        );
    }

    /// Carries out `command`, and returns once it is on the socket.
    pub(super) fn command(&self, command: Command) {
        self.commands.send(command).expect("the fake is running");
        assert_eq!(self.next(), Seen::Done);
    }
}

impl Drop for FakeEis {
    fn drop(&mut self) {
        // Let the fake stop on its own once the client end closes.
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
    }
}

fn serve(
    socket: UnixStream,
    regions: &[Rect],
    add_devices: bool,
    seen: &Sender<Seen>,
    commands: &Receiver<Command>,
) {
    let context = eis::Context::new(socket).expect("eis context");
    let mut handshaker = EisHandshaker::new(&context, 1);
    let handshake = 'handshake: loop {
        if !wait(&context) {
            continue;
        }
        if context.read().is_err() {
            return;
        }
        while let Some(result) = context.pending_request() {
            if let PendingRequestResult::Request(request) = result {
                let done = handshaker
                    .handle_request(request)
                    .expect("a valid handshake");
                if let Some(done) = done {
                    break 'handshake done;
                }
            }
        }
    };
    let mut converter = EisRequestConverter::new(&context, handshake, 1);
    let all = DeviceCapability::Pointer
        | DeviceCapability::PointerAbsolute
        | DeviceCapability::Button
        | DeviceCapability::Scroll
        | DeviceCapability::Keyboard;
    let _seat = converter.handle().add_seat(Some("seat0"), all);
    converter.handle().flush().ok();
    let mut devices: Vec<Device> = Vec::new();
    loop {
        while let Ok(command) = commands.try_recv() {
            match command {
                Command::Pause => devices.iter().for_each(Device::paused),
                Command::Resume => devices.iter().for_each(Device::resumed),
                Command::Disconnect => {
                    converter
                        .handle()
                        .disconnected(DisconnectReason::Disconnected, None);
                    converter.handle().flush().ok();
                    drop(seen.send(Seen::Done));
                    return;
                }
            }
            converter.handle().flush().ok();
            drop(seen.send(Seen::Done));
        }
        if !wait(&context) {
            continue;
        }
        if context.read().is_err() {
            return;
        }
        while let Some(result) = context.pending_request() {
            if let PendingRequestResult::Request(request) = result {
                converter.handle_request(request).expect("a valid request");
            }
        }
        while let Some(request) = converter.next_request() {
            let report = match request {
                EisRequest::Bind(bind) if add_devices && devices.is_empty() => {
                    let add = |name, caps: BitFlags<DeviceCapability>, rects: &[Rect]| {
                        let device =
                            bind.seat
                                .add_device(Some(name), DeviceType::Virtual, caps, |d| {
                                    for &(x, y, width, height) in rects {
                                        d.device().region(x, y, width, height, 1.0);
                                    }
                                });
                        device.resumed();
                        device
                    };
                    let buttons = DeviceCapability::Button | DeviceCapability::Scroll;
                    devices.push(add("pointer", buttons | DeviceCapability::Pointer, &[]));
                    devices.push(add(
                        "absolute",
                        buttons | DeviceCapability::PointerAbsolute,
                        regions,
                    ));
                    devices.push(add("keyboard", DeviceCapability::Keyboard.into(), &[]));
                    None
                }
                EisRequest::PointerMotion(m) => Some(Seen::Motion(m.dx, m.dy)),
                EisRequest::PointerMotionAbsolute(m) => {
                    Some(Seen::Absolute(m.dx_absolute, m.dy_absolute))
                }
                EisRequest::Button(b) => Some(Seen::Button(
                    b.button,
                    b.state == eis::button::ButtonState::Press,
                )),
                EisRequest::ScrollDiscrete(s) => Some(Seen::Scroll(s.discrete_dx, s.discrete_dy)),
                EisRequest::KeyboardKey(k) => {
                    Some(Seen::Key(k.key, k.state == eis::keyboard::KeyState::Press))
                }
                EisRequest::Disconnect => Some(Seen::Disconnect),
                _ => None,
            };
            if let Some(report) = report {
                drop(seen.send(report));
            }
        }
        converter.handle().flush().ok();
    }
}

/// Waits a short while for the socket to be readable.
fn wait(context: &eis::Context) -> bool {
    let timeout = Timespec {
        tv_sec: 0,
        tv_nsec: 20_000_000,
    };
    let mut fds = [PollFd::new(context, PollFlags::IN)];
    poll(&mut fds, Some(&timeout)).unwrap_or(0) > 0
}
