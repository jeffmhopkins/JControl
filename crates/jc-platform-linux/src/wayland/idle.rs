//! [`GnomeIdle`]: how long since the last input of any kind on GNOME, from Mutter's idle
//! monitor (`org.gnome.Mutter.IdleMonitor`).
//!
//! On Wayland the InputCapture portal reports the user's input only while the pointer is
//! away on another PC, so while an agent acts here nothing else tells JControl that the user
//! moved the mouse or pressed a key. Mutter's idle time does: it counts every input device,
//! and the agent wiring compares when the last input came with when the agent's own last
//! did, so input after the agent's is the user's and ends its control (ADR-0018).
//!
//! The D-Bus calls run on a thread of their own, as [`GnomeDisplays`](super::displays::GnomeDisplays)'
//! do, so a read works from any thread, inside an async runtime or not.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use jc_core::platform::PlatformError;

const DESTINATION: &str = "org.gnome.Mutter.IdleMonitor";
const PATH: &str = "/org/gnome/Mutter/IdleMonitor/Core";
const INTERFACE: &str = "org.gnome.Mutter.IdleMonitor";

/// How long one read may take.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(1);

/// How long [`GnomeIdle::connect`] waits for the bus and its first read.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

type Answer = mpsc::Sender<Result<Duration, PlatformError>>;

/// Reads GNOME's idle time.
#[derive(Debug)]
pub struct GnomeIdle {
    requests: tokio::sync::mpsc::UnboundedSender<Answer>,
}

impl GnomeIdle {
    /// How long after an input Mutter's idle time may still count it as the latest: Mutter
    /// takes a libei event in a few milliseconds, and the read's own trip adds as much.
    pub const ECHO: Duration = Duration::from_millis(40);

    /// Connects to Mutter's idle monitor and reads it once, so a desktop without one fails
    /// here rather than later.
    ///
    /// # Errors
    /// - [`PlatformError::Unsupported`] when the session bus has no Mutter idle monitor, as
    ///   off GNOME.
    /// - [`PlatformError::Os`] when the thread could not start.
    pub fn connect() -> Result<Self, PlatformError> {
        let (requests, receiver) = tokio::sync::mpsc::unbounded_channel();
        thread::Builder::new()
            .name(String::from("jc-gnome-idle"))
            .spawn(move || serve(receiver))
            .map_err(|e| os_error(&e))?;
        let mut idle = Self { requests };
        idle.read(CONNECT_TIMEOUT).map_err(|_| {
            PlatformError::Unsupported("watching the user's input without GNOME's idle monitor")
        })?;
        Ok(idle)
    }

    /// How long since the last input of any kind, the agent's own included.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when Mutter doesn't answer in time or answers with an error.
    pub fn idle(&mut self) -> Result<Duration, PlatformError> {
        self.read(ANSWER_TIMEOUT)
    }

    fn read(&mut self, wait: Duration) -> Result<Duration, PlatformError> {
        let (reply, answer) = mpsc::channel();
        self.requests
            .send(reply)
            .map_err(|_| os_error(&"the idle thread stopped"))?;
        answer
            .recv_timeout(wait)
            .map_err(|_| os_error(&"no answer in time"))?
    }
}

/// The idle thread: answers each read until the [`GnomeIdle`] is dropped.
fn serve(mut requests: tokio::sync::mpsc::UnboundedReceiver<Answer>) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    runtime.block_on(async move {
        let proxy = async {
            let connection = zbus::Connection::session()
                .await
                .map_err(|e| os_error(&e))?;
            zbus::Proxy::new(&connection, DESTINATION, PATH, INTERFACE)
                .await
                .map_err(|e| os_error(&e))
        }
        .await;
        while let Some(reply) = requests.recv().await {
            let result = match &proxy {
                Ok(proxy) => proxy
                    .call::<_, _, u64>("GetIdletime", &())
                    .await
                    .map(Duration::from_millis)
                    .map_err(|e| os_error(&e)),
                Err(e) => Err(e.clone()),
            };
            // The reader may have timed out and gone; nothing to do then.
            let _ = reply.send(result);
        }
    });
}

fn os_error(error: &dyn std::fmt::Display) -> PlatformError {
    PlatformError::Os {
        op: "GNOME's idle monitor",
        message: error.to_string(),
    }
}
