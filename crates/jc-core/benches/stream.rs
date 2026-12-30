//! Whether a stream of fine mouse motion arrives whole, and how late, when the receiving PC
//! or the network falls behind.
//!
//! The `latency` bench sends one motion at a time and waits for it. A real mouse sends 125
//! to 8000 a second without waiting, and the receiving PC's own capture reports each move
//! JControl injects back to it ([`CapturedEvent::InjectedAt`]), a little later. This bench
//! plays that: two PCs in one process on loopback QUIC (R-NET-001 allows loopback), each
//! running the real forwarding task ([`spawn`]). A's mouse moves one pixel at a time at a
//! steady rate; B's injector takes a set time for each move, as an OS call does, and echoes
//! it into B's capture. Some runs also stall A's sends now and then, as a wireless link does.
//!
//! Each run prints how many pixels A's mouse moved, how many B's pointer did, how many moves
//! B injected, and how long each pixel took from A's capture to B's pointer. It exits with an
//! error if any run lost a pixel: B's pointer must end exactly where A's mouse put it.
//!
//! Run with `cargo bench -p jc-core --bench stream`.

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use jc_core::layout::Layout;
use jc_core::msg::{
    ButtonEvent, Input, KeyEvent, Message, Monitor, Monitors, Orientation, PointerMotion, Position,
    Wheel,
};
use jc_core::platform::{CapturedEvent, InputCapture, InputInject, PlatformError, Sink};
use jc_core::session::input::{InputForwarding, InputLink, spawn};
use jc_core::settings::Fingerprint;
use jc_net::identity::Identity;
use jc_net::transport::{Connection, Endpoint, PinSet};

/// How long A's mouse moves in each run.
const RUN: Duration = Duration::from_secs(2);
/// How long a run may take to settle after the mouse stops.
const SETTLE: Duration = Duration::from_secs(5);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A capture the bench drives: it keeps the sink it was started with, for the bench to push
/// into as the OS would.
#[derive(Clone, Default)]
struct Capture {
    sink: Arc<Mutex<Option<Sink<CapturedEvent>>>>,
    swallowing: Arc<AtomicBool>,
}

impl Capture {
    fn push(&self, event: CapturedEvent) {
        if let Some(sink) = lock(&self.sink).as_ref() {
            sink.push(event);
        }
    }

    fn dropped(&self) -> u64 {
        lock(&self.sink).as_ref().map_or(0, Sink::dropped)
    }
}

impl InputCapture for Capture {
    fn start(&mut self, sink: Sink<CapturedEvent>) -> Result<(), PlatformError> {
        *lock(&self.sink) = Some(sink);
        Ok(())
    }
    fn set_swallow(&mut self, swallow: bool) -> Result<(), PlatformError> {
        self.swallowing.store(swallow, Ordering::Release);
        Ok(())
    }
    fn set_pointer_hidden(&mut self, _hidden: bool) -> Result<(), PlatformError> {
        Ok(())
    }
    fn stop(&mut self) -> Result<(), PlatformError> {
        *lock(&self.sink) = None;
        Ok(())
    }
}

/// What B's injector saw.
#[derive(Default)]
struct Seen {
    /// Each move: when, and the pointer's x after it.
    moves: Vec<(Instant, i32)>,
}

/// B's injector: each move takes `cost`, moves the pointer, and is echoed into B's capture.
#[derive(Clone)]
struct Desk {
    cost: Duration,
    seen: Arc<Mutex<Seen>>,
    echo: Capture,
}

impl InputInject for Desk {
    fn move_to(&mut self, at: Position) -> Result<(), PlatformError> {
        let start = Instant::now();
        while start.elapsed() < self.cost {
            std::hint::spin_loop();
        }
        lock(&self.seen).moves.push((Instant::now(), at.x));
        self.echo.push(CapturedEvent::InjectedAt(at));
        Ok(())
    }
    fn motion(&mut self, _by: PointerMotion) -> Result<(), PlatformError> {
        Ok(())
    }
    fn button(&mut self, _event: ButtonEvent) -> Result<(), PlatformError> {
        Ok(())
    }
    fn wheel(&mut self, _wheel: Wheel) -> Result<(), PlatformError> {
        Ok(())
    }
    fn key(&mut self, _event: KeyEvent) -> Result<(), PlatformError> {
        Ok(())
    }
    fn set_pointer_shown(&mut self, _shown: bool) -> Result<(), PlatformError> {
        Ok(())
    }
}

/// An injector for A, which is never controlled here.
struct Idle;

impl InputInject for Idle {
    fn move_to(&mut self, _at: Position) -> Result<(), PlatformError> {
        Ok(())
    }
    fn motion(&mut self, _by: PointerMotion) -> Result<(), PlatformError> {
        Ok(())
    }
    fn button(&mut self, _event: ButtonEvent) -> Result<(), PlatformError> {
        Ok(())
    }
    fn wheel(&mut self, _wheel: Wheel) -> Result<(), PlatformError> {
        Ok(())
    }
    fn key(&mut self, _event: KeyEvent) -> Result<(), PlatformError> {
        Ok(())
    }
    fn set_pointer_shown(&mut self, _shown: bool) -> Result<(), PlatformError> {
        Ok(())
    }
}

/// A's link: the control stream, stalled for `stall` at the start of every `every`.
struct Link {
    connection: Connection,
    stall: Option<(Duration, Duration)>,
    next_stall: Mutex<Instant>,
}

impl InputLink for Link {
    async fn send(&self, _to: Fingerprint, input: Input) {
        if let Some((every, stall)) = self.stall {
            let due = {
                let mut next = lock(&self.next_stall);
                let due = Instant::now() >= *next;
                if due {
                    *next = Instant::now() + every;
                }
                due
            };
            if due {
                tokio::time::sleep(stall).await;
            }
        }
        let _ = self.connection.send(&Message::Input(input)).await;
    }
}

/// One run's settings.
#[derive(Clone, Copy)]
struct Scenario {
    name: &'static str,
    /// Motions a second from A's mouse.
    rate: u32,
    /// How long B's injector takes for each move.
    inject_cost: Duration,
    /// How often A's sends stall, and for how long.
    stall: Option<(Duration, Duration)>,
}

const SCENARIOS: [Scenario; 6] = [
    Scenario {
        name: "125 Hz mouse",
        rate: 125,
        inject_cost: Duration::ZERO,
        stall: None,
    },
    Scenario {
        name: "1000 Hz mouse",
        rate: 1000,
        inject_cost: Duration::ZERO,
        stall: None,
    },
    Scenario {
        name: "8000 Hz mouse",
        rate: 8000,
        inject_cost: Duration::ZERO,
        stall: None,
    },
    Scenario {
        name: "1000 Hz, 50 ms stall each 500 ms",
        rate: 1000,
        inject_cost: Duration::ZERO,
        stall: Some((Duration::from_millis(500), Duration::from_millis(50))),
    },
    Scenario {
        name: "1000 Hz, inject takes 1.5 ms",
        rate: 1000,
        inject_cost: Duration::from_micros(1500),
        stall: None,
    },
    Scenario {
        name: "8000 Hz, inject takes 300 us",
        rate: 8000,
        inject_cost: Duration::from_micros(300),
        stall: None,
    },
];

/// A beside B, whose one monitor is wide enough that the pointer never reaches its far edge.
fn layout(a: Fingerprint, b: Fingerprint) -> Layout {
    let monitor = |width| Monitor {
        name: String::from("main"),
        origin: Position { x: 0, y: 0 },
        width,
        height: 1080,
        orientation: Orientation::Landscape,
        primary: true,
        scale_percent: 100,
    };
    let mut layout = Layout::new();
    layout.set_monitors(&a, Monitors(vec![monitor(1920)]));
    layout.set_monitors(&b, Monitors(vec![monitor(1_000_000)]));
    layout
}

fn main() -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("no runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut pass = true;
    for scenario in SCENARIOS {
        match runtime.block_on(run(scenario)) {
            Ok(whole) => pass &= whole,
            Err(e) => {
                eprintln!("{}: bench failed: {e}", scenario.name);
                pass = false;
            }
        }
    }
    println!("{}", if pass { "PASS" } else { "FAIL" });
    if pass {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Waits until `done` holds, or `limit` passes; returns whether it held.
async fn until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > limit {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    true
}

/// Runs one scenario; returns whether B's pointer ended where A's mouse put it.
async fn run(scenario: Scenario) -> Result<bool, Box<dyn std::error::Error>> {
    let (a_id, b_id) = (Identity::generate()?, Identity::generate()?);
    let (a_pins, b_pins) = (PinSet::new(), PinSet::new());
    a_pins.pin(b_id.fingerprint());
    b_pins.pin(a_id.fingerprint());
    let loopback = "127.0.0.1:0".parse()?;
    let a_end = Endpoint::bind(loopback, &a_id, Arc::new(a_pins))?;
    let b_end = Endpoint::bind(loopback, &b_id, Arc::new(b_pins))?;
    let accepting = b_end.clone();
    let accepted = tokio::spawn(async move {
        match accepting.accept().await {
            Some(incoming) => incoming.handshake().await.ok(),
            None => None,
        }
    });
    let to_b = a_end
        .connect(b_end.local_addr()?, b_id.fingerprint())
        .await?;
    let at_b = accepted.await?.ok_or("B accepted no connection")?;
    let (a, b) = (a_id.fingerprint(), b_id.fingerprint());

    let (a_capture, b_capture) = (Capture::default(), Capture::default());
    let seen = Arc::new(Mutex::new(Seen::default()));
    let desk = Desk {
        cost: scenario.inject_cost,
        seen: Arc::clone(&seen),
        echo: b_capture.clone(),
    };
    let (a_handle, a_task) = spawn(
        InputForwarding::new(a, layout(a, b), a_capture.clone(), Idle),
        Link {
            connection: to_b.clone(),
            stall: scenario.stall,
            next_stall: Mutex::new(Instant::now() + Duration::from_millis(250)),
        },
    )?;
    let (b_handle, b_task) = spawn(
        InputForwarding::new(b, layout(a, b), b_capture.clone(), desk),
        Link {
            connection: at_b.clone(),
            stall: None,
            next_stall: Mutex::new(Instant::now()),
        },
    )?;
    a_handle.connected(b);
    b_handle.connected(a);
    for (connection, handle, from) in [
        (at_b.clone(), b_handle.clone(), a),
        (to_b.clone(), a_handle.clone(), b),
    ] {
        tokio::spawn(async move {
            while let Ok(message) = connection.recv().await {
                if let Message::Input(input) = message {
                    handle.received(from, input);
                }
            }
        });
    }

    // Cross onto B.
    a_capture.push(CapturedEvent::PointerAt(Position { x: 1900, y: 500 }));
    a_capture.push(CapturedEvent::PointerAt(Position { x: 1919, y: 500 }));
    let crossed = until(SETTLE, || {
        a_capture.swallowing.load(Ordering::Acquire) && !lock(&seen).moves.is_empty()
    })
    .await;
    if !crossed {
        return Err("the pointer never crossed onto B".into());
    }
    let start_x = lock(&seen).moves.last().map_or(0, |m| m.1);
    lock(&seen).moves.clear();

    // A's mouse: one pixel right at a steady rate, from a thread of its own, as a hook is.
    let feeder_capture = a_capture.clone();
    let rate = scenario.rate;
    let feeder = std::thread::spawn(move || {
        let period = Duration::from_secs(1) / rate;
        let begin = Instant::now();
        let mut sent = Vec::new();
        let mut due = begin;
        while begin.elapsed() < RUN {
            while Instant::now() < due {
                std::hint::spin_loop();
            }
            sent.push(Instant::now());
            feeder_capture.push(CapturedEvent::Motion(PointerMotion { dx: 1, dy: 0 }));
            due += period;
        }
        sent
    });
    let sent = tokio::task::spawn_blocking(move || feeder.join())
        .await?
        .map_err(|_| "the mouse thread panicked")?;
    let want = start_x + i32::try_from(sent.len())?;

    // Settled once the pointer is where the mouse put it, or nothing has moved for a while.
    let mut last = (0, Instant::now());
    until(SETTLE, || {
        let seen = lock(&seen);
        let count = seen.moves.len();
        if count != last.0 {
            last = (count, Instant::now());
        }
        seen.moves.last().is_some_and(|m| m.1 == want)
            && last.1.elapsed() > Duration::from_millis(200)
    })
    .await;

    let moves = std::mem::take(&mut lock(&seen).moves);
    let end_x = moves.last().map_or(start_x, |m| m.1);
    // Each pixel's delay: from A's capture to the first move that put B's pointer on or past
    // it.
    let mut delays = Vec::with_capacity(sent.len());
    let mut next = 0;
    let mut back = 0;
    let mut furthest = start_x;
    for (when, x) in &moves {
        if *x < furthest {
            back += 1;
        }
        furthest = furthest.max(*x);
        while next < sent.len() && start_x + i32::try_from(next + 1)? <= furthest {
            delays.push(when.saturating_duration_since(sent[next]));
            next += 1;
        }
    }
    delays.sort_unstable();
    let at = |q: usize| {
        delays
            .get((delays.len() * q / 100).min(delays.len().saturating_sub(1)))
            .copied()
            .unwrap_or_default()
    };
    println!(
        "{}: mouse moved {} px, pointer moved {} px (lost {}), {} moves injected, {} of them \
         backwards, delay median {:?} p99 {:?} max {:?}, dropped at capture: A {} B {}",
        scenario.name,
        sent.len(),
        end_x - start_x,
        want - end_x,
        moves.len(),
        back,
        at(50),
        at(99),
        delays.last().copied().unwrap_or_default(),
        a_capture.dropped(),
        b_capture.dropped(),
    );

    a_handle.stop();
    b_handle.stop();
    let _ = a_task.await;
    let _ = b_task.await;
    to_b.close();
    at_b.close();
    Ok(end_x == want)
}
