//! [`PlasmaIdle`]: how long since the last input of any kind on KDE Plasma, from KWin's
//! `ext_idle_notify_v1`, as GNOME's [`GnomeIdle`](crate::wayland::idle::GnomeIdle) reads
//! Mutter's.
//!
//! KWin's `org.freedesktop.ScreenSaver.GetSessionIdleTime` answers 0 on Wayland, so the
//! idle time comes from the Wayland protocol instead: a notification with a short timeout
//! ([`TIMEOUT`]) is told `idled` once no input came for that long, and `resumed` at the next
//! input. Idle, the last input was [`TIMEOUT`] before `idled`; active, it is taken as now,
//! which is never more than [`TIMEOUT`] early. Version 2's input notification ignores idle
//! inhibitors, such as a playing video, which would otherwise hold it active; with only
//! version 1 a video keeps it active, and the agent wiring then counts that as the user.
//!
//! A thread of its own holds the Wayland connection and lives as long as the
//! [`PlasmaIdle`]: it polls the socket with a timeout and ends once the reader has gone.

use std::io::ErrorKind;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use jc_core::platform::PlatformError;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::retry_on_intr;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, Proxy as _, QueueHandle};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1, ext_idle_notifier_v1,
};

/// How long without input before KWin says `idled`.
pub const TIMEOUT: Duration = Duration::from_millis(50);

/// How often the thread checks whether the reader has gone.
const POLL_EVERY: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 500_000_000,
};

/// What KWin last said.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Seen {
    /// When `idled` came, while no input has come since.
    pub idled_at: Option<Instant>,
}

impl Seen {
    /// The time since the last input, at `now`.
    #[must_use]
    pub fn idle(self, now: Instant) -> Duration {
        self.idled_at.map_or(Duration::ZERO, |at| {
            now.saturating_duration_since(at) + TIMEOUT
        })
    }
}

/// Reads KDE Plasma's idle time.
#[derive(Debug)]
pub struct PlasmaIdle {
    seen: Arc<Mutex<Seen>>,
    failed: Arc<Mutex<Option<PlatformError>>>,
}

impl PlasmaIdle {
    /// How long after an input the idle time may still count it as the latest: input sets it
    /// active until KWin's `idled` comes [`TIMEOUT`] later, and the event's trip adds a little.
    pub const ECHO: Duration = Duration::from_millis(90);

    /// Connects to the compositor `WAYLAND_DISPLAY` names and asks for idle notifications.
    ///
    /// # Errors
    /// - [`PlatformError::Unsupported`] when the compositor has no `ext_idle_notifier_v1` or
    ///   no seat.
    /// - [`PlatformError::Os`] when the compositor can't be reached or the thread could not
    ///   start.
    pub fn connect() -> Result<Self, PlatformError> {
        let connection = Connection::connect_to_env().map_err(|e| os_error(&e))?;
        let (globals, mut queue) =
            registry_queue_init::<Seen>(&connection).map_err(|e| os_error(&e))?;
        let handle = queue.handle();
        let unsupported =
            |_| PlatformError::Unsupported("watching the user's input without ext-idle-notify");
        let notifier: ext_idle_notifier_v1::ExtIdleNotifierV1 =
            globals.bind(&handle, 1..=2, ()).map_err(unsupported)?;
        let seat: wl_seat::WlSeat = globals.bind(&handle, 1..=1, ()).map_err(unsupported)?;
        let millis = u32::try_from(TIMEOUT.as_millis()).unwrap_or(u32::MAX);
        if notifier.version() >= 2 {
            notifier.get_input_idle_notification(millis, &seat, &handle, ());
        } else {
            notifier.get_idle_notification(millis, &seat, &handle, ());
        }
        let mut seen = Seen::default();
        queue.roundtrip(&mut seen).map_err(|e| os_error(&e))?;
        let shared = Arc::new(Mutex::new(seen));
        let failed = Arc::new(Mutex::new(None));
        let (thread_seen, thread_failed) = (Arc::clone(&shared), Arc::clone(&failed));
        thread::Builder::new()
            .name(String::from("jc-plasma-idle"))
            .spawn(move || {
                let error = serve(&connection, queue, &thread_seen);
                *thread_failed.lock().unwrap_or_else(PoisonError::into_inner) = error;
            })
            .map_err(|e| os_error(&e))?;
        Ok(Self {
            seen: shared,
            failed,
        })
    }

    /// How long since the last input of any kind, the agent's own included.
    ///
    /// # Errors
    /// [`PlatformError::Os`] once the compositor's connection has failed.
    pub fn idle(&mut self) -> Result<Duration, PlatformError> {
        if let Some(e) = self
            .failed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Err(e);
        }
        let seen = *self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(seen.idle(Instant::now()))
    }
}

/// The thread's body: dispatches KWin's events into `shared` until the reader has gone, or
/// returns the connection's failure.
fn serve(
    connection: &Connection,
    mut queue: wayland_client::EventQueue<Seen>,
    shared: &Arc<Mutex<Seen>>,
) -> Option<PlatformError> {
    loop {
        if Arc::strong_count(shared) == 1 {
            return None;
        }
        let mut seen = *shared.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(e) = queue.dispatch_pending(&mut seen) {
            return Some(os_error(&e));
        }
        *shared.lock().unwrap_or_else(PoisonError::into_inner) = seen;
        if let Err(e) = connection.flush() {
            return Some(os_error(&e));
        }
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let ready = {
            let fd = guard.connection_fd();
            let mut fds = [PollFd::new(&fd, PollFlags::IN)];
            match retry_on_intr(|| poll(&mut fds, Some(&POLL_EVERY))) {
                Ok(n) => n > 0,
                Err(e) => return Some(os_error(&e)),
            }
        };
        if ready {
            match guard.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(e))
                    if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => return Some(os_error(&e)),
            }
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Seen {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for Seen {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_idle_notifier_v1::ExtIdleNotifierV1, ()> for Seen {
    fn event(
        _: &mut Self,
        _: &ext_idle_notifier_v1::ExtIdleNotifierV1,
        _: ext_idle_notifier_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_idle_notification_v1::ExtIdleNotificationV1, ()> for Seen {
    fn event(
        seen: &mut Self,
        _: &ext_idle_notification_v1::ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_idle_notification_v1::Event::Idled => seen.idled_at = Some(Instant::now()),
            ext_idle_notification_v1::Event::Resumed => seen.idled_at = None,
            _ => {}
        }
    }
}

fn os_error(error: &dyn std::fmt::Display) -> PlatformError {
    PlatformError::Os {
        op: "KWin's idle notification",
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_reads_as_input_now_and_idle_counts_from_before_idled() {
        let now = Instant::now();
        assert_eq!(Seen::default().idle(now), Duration::ZERO);
        let idled = Seen {
            idled_at: Some(now),
        };
        assert_eq!(idled.idle(now), TIMEOUT);
        assert!(PlasmaIdle::ECHO > TIMEOUT);
        assert_eq!(
            idled.idle(now + Duration::from_secs(2)),
            Duration::from_secs(2) + TIMEOUT
        );
    }
}
