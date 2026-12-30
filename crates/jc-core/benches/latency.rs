//! The latency JControl adds to input, from capture to injection, against the bar in
//! PRODUCT › Performance bars: under 5 ms median and under 15 ms at the 99th percentile.
//!
//! Two PCs in one process on loopback QUIC (R-NET-001 allows loopback), each running its
//! [`InputForwarding`] on platform stand-ins that do nothing but note the time. The pointer
//! crosses from A onto B, then each of `MOTIONS` motions goes, one at a time, from A's
//! capture through A's crossing, the control stream and B's crossing to B's injector. Real
//! capture and injection, and a real network, add their own time: the two-PC run measures
//! those (M2-7).
//!
//! Run with `cargo bench -p jc-core --bench latency`. It prints the median and the 99th
//! percentile, for the crossing alone and end to end, and exits with an error if end to end
//! misses the bar.

use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use jc_core::layout::Layout;
use jc_core::msg::{
    ButtonEvent, KeyEvent, Message, Monitor, Monitors, Orientation, PointerMotion, Position, Wheel,
};
use jc_core::platform::{CapturedEvent, InputCapture, InputInject, PlatformError, Sink};
use jc_core::session::input::{InputForwarding, Outgoing};
use jc_core::settings::Fingerprint;
use jc_net::identity::Identity;
use jc_net::transport::{Endpoint, PinSet};

const MOTIONS: usize = 20_000;
const WARM_UP: usize = 1_000;
const MEDIAN_BAR: Duration = Duration::from_millis(5);
const P99_BAR: Duration = Duration::from_millis(15);

/// A capture that captures nothing: the bench plays the events itself.
struct NoCapture;

impl InputCapture for NoCapture {
    fn start(&mut self, _sink: Sink<CapturedEvent>) -> Result<(), PlatformError> {
        Ok(())
    }
    fn set_swallow(&mut self, _swallow: bool) -> Result<(), PlatformError> {
        Ok(())
    }
    fn set_pointer_hidden(&mut self, _hidden: bool) -> Result<(), PlatformError> {
        Ok(())
    }
    fn stop(&mut self) -> Result<(), PlatformError> {
        Ok(())
    }
}

/// An injector that notes when the last pointer move reached it.
#[derive(Clone, Default)]
struct Stamp(Arc<Mutex<Option<Instant>>>);

impl Stamp {
    fn take(&self) -> Option<Instant> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

impl InputInject for Stamp {
    fn move_to(&mut self, _at: Position) -> Result<(), PlatformError> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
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

fn layout(a: Fingerprint, b: Fingerprint) -> Layout {
    let monitor = Monitor {
        name: String::from("main"),
        origin: Position { x: 0, y: 0 },
        width: 1920,
        height: 1080,
        orientation: Orientation::Landscape,
        primary: true,
        scale_percent: 100,
    };
    let mut layout = Layout::new();
    layout.set_monitors(&a, Monitors(vec![monitor.clone()]));
    layout.set_monitors(&b, Monitors(vec![monitor]));
    layout
}

/// The median and the 99th percentile.
fn percentiles(mut samples: Vec<Duration>) -> (Duration, Duration) {
    samples.sort_unstable();
    let at = |q: usize| samples[(samples.len() * q / 100).min(samples.len() - 1)];
    (at(50), at(99))
}

fn motion(i: usize) -> CapturedEvent {
    // Back and forth, so the pointer stays on B.
    let dx = if i.is_multiple_of(2) { 1 } else { -1 };
    CapturedEvent::Motion(PointerMotion { dx, dy: 0 })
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
    match runtime.block_on(run()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("bench failed: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<bool, Box<dyn std::error::Error>> {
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
    let stamp = Stamp::default();
    let mut pc_a = InputForwarding::new(a, layout(a, b), NoCapture, Stamp::default());
    let mut pc_b = InputForwarding::new(b, layout(a, b), NoCapture, stamp.clone());
    let mut out: Vec<Outgoing> = Vec::new();
    pc_a.connected(b, &mut out);
    pc_b.connected(a, &mut out);

    // Cross onto B.
    pc_a.captured(
        CapturedEvent::PointerAt(Position { x: 1900, y: 500 }),
        &mut out,
    );
    pc_a.captured(
        CapturedEvent::PointerAt(Position { x: 1919, y: 500 }),
        &mut out,
    );
    for (_, input) in out.drain(..) {
        to_b.send(&Message::Input(input)).await?;
        if let Message::Input(input) = at_b.recv().await? {
            pc_b.received(a, input, &mut Vec::new());
        }
    }

    // The crossing alone: A's step and B's step, with no network between.
    let mut alone = Vec::with_capacity(MOTIONS);
    let mut b_out = Vec::new();
    for i in 0..WARM_UP + MOTIONS {
        let start = Instant::now();
        pc_a.captured(motion(i), &mut out);
        for (_, input) in out.drain(..) {
            pc_b.received(a, input, &mut b_out);
        }
        let done = stamp.take().ok_or("B injected nothing")?;
        if i >= WARM_UP {
            alone.push(done - start);
        }
    }

    // End to end, one motion at a time over the control stream.
    let mut end_to_end = Vec::with_capacity(MOTIONS);
    for i in 0..WARM_UP + MOTIONS {
        let start = Instant::now();
        pc_a.captured(motion(i), &mut out);
        for (_, input) in out.drain(..) {
            to_b.send(&Message::Input(input)).await?;
            match at_b.recv().await? {
                Message::Input(input) => pc_b.received(a, input, &mut b_out),
                other => return Err(format!("B got {other:?}").into()),
            }
        }
        let done = stamp.take().ok_or("B injected nothing")?;
        if i >= WARM_UP {
            end_to_end.push(done - start);
        }
    }
    if !b_out.is_empty() {
        return Err("B answered a motion: the pointer left B".into());
    }
    to_b.close();

    let (median, p99) = percentiles(alone);
    println!("crossing alone:   median {median:?}, p99 {p99:?} ({MOTIONS} motions)");
    let (median, p99) = percentiles(end_to_end);
    println!("end to end (QUIC loopback): median {median:?}, p99 {p99:?} ({MOTIONS} motions)");
    println!("bar: median under {MEDIAN_BAR:?}, p99 under {P99_BAR:?}");
    let pass = median < MEDIAN_BAR && p99 < P99_BAR;
    println!("{}", if pass { "PASS" } else { "FAIL" });
    Ok(pass)
}
