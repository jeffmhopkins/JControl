//! The display thread: a Wayland client that keeps the outputs up to date and answers
//! [`super::Request`]s.
//!
//! The thread waits on two things at once: the Wayland socket, and a socket of its own that
//! [`Requests::send`] writes a byte to after each request. When the [`Requests`] is dropped
//! that socket closes, and the thread ends.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::thread;

use jc_core::platform::{DisplaysChanged, PlatformError, Sink};
use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::retry_on_intr;
use wayland_client::protocol::{wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_plasma::output_order::v1::client::kde_output_order_v1;

use super::{Output, Request, os_error, read};

/// The newest `wl_output` this client speaks: version 4 brings the connector name and the
/// description.
const WL_OUTPUT_VERSION: u32 = 4;
/// The newest `zxdg_output_manager_v1` this client speaks.
const XDG_OUTPUT_VERSION: u32 = 3;

/// Hands requests to the display thread and wakes it.
#[derive(Debug)]
pub(super) struct Requests<T> {
    sender: mpsc::Sender<T>,
    wake: UnixStream,
}

impl<T> Requests<T> {
    pub(super) fn send(&self, request: T) -> Result<(), PlatformError> {
        self.sender
            .send(request)
            .map_err(|_| os_error("wl_output", "the display thread stopped"))?;
        // One byte waiting is enough to wake it, so a full buffer is no failure.
        match (&self.wake).write(&[0]) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(()),
            Err(e) => Err(os_error("wake the display thread", e)),
        }
    }
}

/// Opens the connection to the compositor; the display thread calls it as it starts.
pub(super) type Connect = fn() -> Result<Connection, PlatformError>;

/// Connects to the compositor that `WAYLAND_DISPLAY` names.
pub(super) fn from_env() -> Result<Connection, PlatformError> {
    Connection::connect_to_env().map_err(|e| os_error("Wayland connection", e))
}

/// Starts the display thread.
pub(super) fn spawn(connect: Connect) -> Result<Requests<Request>, PlatformError> {
    let (wake, woken) = UnixStream::pair().map_err(|e| os_error("socketpair", e))?;
    wake.set_nonblocking(true)
        .map_err(|e| os_error("socketpair", e))?;
    woken
        .set_nonblocking(true)
        .map_err(|e| os_error("socketpair", e))?;
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name(String::from("jc-plasma-displays"))
        .spawn(move || serve(connect, &receiver, woken))
        .map_err(|e| os_error("spawn display thread", e))?;
    Ok(Requests { sender, wake })
}

/// One output and its Wayland objects.
struct Tracked {
    /// The registry's name for its `wl_output` global.
    global: u32,
    output: wl_output::WlOutput,
    xdg: Option<zxdg_output_v1::ZxdgOutputV1>,
    /// What the compositor has said about it so far.
    pending: Output,
    /// What it said up to its last `done`, the state to report.
    current: Option<Output>,
}

/// What the Wayland events build up.
#[derive(Default)]
struct Outputs {
    tracked: Vec<Tracked>,
    manager: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    /// The display settings' order, by connector name, once KWin has sent one.
    order: Vec<String>,
    order_pending: Vec<String>,
    /// Something changed since the watcher was last told.
    changed: bool,
}

impl Outputs {
    fn find(&mut self, global: u32) -> Option<&mut Tracked> {
        self.tracked.iter_mut().find(|t| t.global == global)
    }

    fn current(&self) -> Vec<Output> {
        self.tracked
            .iter()
            .filter_map(|t| t.current.clone())
            .collect()
    }
}

/// The connection, once set up.
struct Client {
    queue: EventQueue<Outputs>,
    outputs: Outputs,
}

impl Client {
    fn connect(connect: Connect) -> Result<Self, PlatformError> {
        let connection = connect()?;
        let mut queue = connection.new_event_queue();
        let handle = queue.handle();
        connection.display().get_registry(&handle, ());
        let mut outputs = Outputs::default();
        // The globals, then each output's description, then the xdg outputs made late.
        for _ in 0..3 {
            queue
                .roundtrip(&mut outputs)
                .map_err(|e| os_error("Wayland roundtrip", e))?;
        }
        outputs.changed = false;
        Ok(Self { queue, outputs })
    }
}

/// The thread's body ([module docs](self)).
fn serve(connect: Connect, requests: &mpsc::Receiver<Request>, mut woken: UnixStream) {
    let mut client = Client::connect(connect);
    let mut watcher: Option<Sink<DisplaysChanged>> = None;
    loop {
        if let Ok(c) = client.as_mut() {
            if c.queue.dispatch_pending(&mut c.outputs).is_err() || c.queue.flush().is_err() {
                client = Err(os_error("Wayland connection", "the compositor closed it"));
                continue;
            }
            if c.outputs.changed {
                c.outputs.changed = false;
                if let Some(sink) = &watcher {
                    sink.push(DisplaysChanged);
                }
            }
        }
        let guard = match client.as_ref() {
            Ok(c) => match c.queue.prepare_read() {
                Some(guard) => Some(guard),
                // Events already queued: dispatch them first.
                None => continue,
            },
            Err(_) => None,
        };
        let (wayland_ready, wake_ready) = {
            let wake_fd = woken.as_fd();
            let wayland_fd = guard.as_ref().map(|guard| guard.connection_fd());
            let mut fds = vec![PollFd::new(&wake_fd, PollFlags::IN)];
            if let Some(fd) = &wayland_fd {
                fds.push(PollFd::new(fd, PollFlags::IN));
            }
            if retry_on_intr(|| poll(&mut fds, None)).is_err() {
                return;
            }
            let wake_ready = !fds[0].revents().is_empty();
            let wayland_ready = fds.get(1).is_some_and(|fd| !fd.revents().is_empty());
            (wayland_ready, wake_ready)
        };
        // A guard not read is dropped, which cancels the read.
        if let Some(guard) = guard
            && wayland_ready
        {
            match guard.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(e))
                    if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => client = Err(os_error("Wayland connection", e)),
            }
        }
        if wake_ready {
            if !drain(&mut woken) {
                return;
            }
            loop {
                match requests.try_recv() {
                    Ok(Request::Watch(sink)) => watcher = Some(sink),
                    Ok(Request::Monitors(reply)) => {
                        let _ = reply.send(answer(&client).map(|(monitors, _)| monitors));
                    }
                    Ok(Request::StageMap(reply)) => {
                        let _ = reply.send(answer(&client).map(|(_, map)| map));
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            }
        }
    }
}

/// Empties the wake socket. False once the other end has closed.
fn drain(woken: &mut UnixStream) -> bool {
    let mut buffer = [0_u8; 64];
    loop {
        match woken.read(&mut buffer) {
            Ok(0) => return false,
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => return true,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
    }
}

fn answer(
    client: &Result<Client, PlatformError>,
) -> Result<(jc_core::msg::Monitors, crate::wayland::displays::StageMap), PlatformError> {
    match client {
        Ok(c) => Ok(read(&c.outputs.current(), &c.outputs.order)),
        Err(e) => Err(e.clone()),
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for Outputs {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => match interface.as_str() {
                "wl_output" => {
                    let output = registry.bind::<wl_output::WlOutput, _, _>(
                        name,
                        version.min(WL_OUTPUT_VERSION),
                        handle,
                        name,
                    );
                    let xdg = state
                        .manager
                        .as_ref()
                        .map(|manager| manager.get_xdg_output(&output, handle, name));
                    state.tracked.push(Tracked {
                        global: name,
                        output,
                        xdg,
                        pending: Output::default(),
                        current: None,
                    });
                }
                "zxdg_output_manager_v1" => {
                    let manager = registry
                        .bind::<zxdg_output_manager_v1::ZxdgOutputManagerV1, _, _>(
                            name,
                            version.min(XDG_OUTPUT_VERSION),
                            handle,
                            (),
                        );
                    for tracked in &mut state.tracked {
                        if tracked.xdg.is_none() {
                            tracked.xdg = Some(manager.get_xdg_output(
                                &tracked.output,
                                handle,
                                tracked.global,
                            ));
                        }
                    }
                    state.manager = Some(manager);
                }
                "kde_output_order_v1" => {
                    registry.bind::<kde_output_order_v1::KdeOutputOrderV1, _, _>(
                        name,
                        1,
                        handle,
                        (),
                    );
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(index) = state.tracked.iter().position(|t| t.global == name) {
                    let gone = state.tracked.remove(index);
                    if let Some(xdg) = gone.xdg {
                        xdg.destroy();
                    }
                    if gone.output.version() >= 3 {
                        gone.output.release();
                    }
                    state.changed = true;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for Outputs {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        global: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(tracked) = state.find(*global) else {
            return;
        };
        match event {
            wl_output::Event::Geometry { transform, .. } => {
                tracked.pending.transform = match transform {
                    WEnum::Value(transform) => transform as u32,
                    WEnum::Unknown(raw) => raw,
                };
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                let current = match flags {
                    WEnum::Value(flags) => flags.contains(wl_output::Mode::Current),
                    WEnum::Unknown(raw) => raw & 1 != 0,
                };
                if current {
                    tracked.pending.mode = Some((width, height));
                }
            }
            wl_output::Event::Name { name } => tracked.pending.name = name,
            wl_output::Event::Description { description } => {
                tracked.pending.description = description;
            }
            wl_output::Event::Done => {
                tracked.current = Some(tracked.pending.clone());
                state.changed = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> for Outputs {
    fn event(
        state: &mut Self,
        xdg: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        global: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(tracked) = state.find(*global) else {
            return;
        };
        let logical = tracked.pending.logical.unwrap_or_default();
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                tracked.pending.logical = Some((x, y, logical.2, logical.3));
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                tracked.pending.logical = Some((logical.0, logical.1, width, height));
            }
            // Before `wl_output` version 4, the connector name comes from here.
            zxdg_output_v1::Event::Name { name } if tracked.pending.name.is_empty() => {
                tracked.pending.name = name;
            }
            // From version 3 on, `wl_output.done` ends each change instead.
            zxdg_output_v1::Event::Done if xdg.version() < 3 => {
                tracked.current = Some(tracked.pending.clone());
                state.changed = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_manager_v1::ZxdgOutputManagerV1, ()> for Outputs {
    fn event(
        _: &mut Self,
        _: &zxdg_output_manager_v1::ZxdgOutputManagerV1,
        _: zxdg_output_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // The manager has no events.
    }
}

impl Dispatch<kde_output_order_v1::KdeOutputOrderV1, ()> for Outputs {
    fn event(
        state: &mut Self,
        _: &kde_output_order_v1::KdeOutputOrderV1,
        event: kde_output_order_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            kde_output_order_v1::Event::Output { output_name } => {
                state.order_pending.push(output_name);
            }
            kde_output_order_v1::Event::Done => {
                state.order = std::mem::take(&mut state.order_pending);
                state.changed = true;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wake_socket_reports_its_other_end_closing() {
        let (wake, mut woken) = UnixStream::pair().expect("socketpair");
        woken.set_nonblocking(true).expect("nonblocking");
        (&wake).write_all(&[0, 0]).expect("write");
        assert!(drain(&mut woken));
        drop(wake);
        assert!(!drain(&mut woken));
    }

    /// A connection whose compositor has already gone.
    fn gone() -> Result<Connection, PlatformError> {
        let (ours, theirs) = UnixStream::pair().map_err(|e| os_error("socketpair", e))?;
        drop(theirs);
        Connection::from_socket(ours).map_err(|e| os_error("Wayland connection", e))
    }

    #[test]
    fn without_a_compositor_each_call_says_so() {
        let mut displays = super::super::PlasmaDisplays::with(gone).expect("the thread starts");
        use jc_core::platform::Displays;
        assert!(matches!(displays.monitors(), Err(PlatformError::Os { .. })));
        assert!(matches!(
            displays.stage_map(),
            Err(PlatformError::Os { .. })
        ));
    }

    #[test]
    fn dropping_the_requests_ends_the_thread() {
        let requests = spawn(gone).expect("the thread starts");
        let (reply, answer) = mpsc::channel();
        requests.send(Request::Monitors(reply)).expect("sent");
        assert!(answer.recv().expect("answered").is_err());
        let sender = requests.sender.clone();
        drop(requests);
        // The thread drops the receiver as it ends.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while sender
            .send(Request::Watch(jc_core::platform::sink(1).0))
            .is_ok()
        {
            assert!(
                std::time::Instant::now() < deadline,
                "the thread is still running"
            );
            thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}
