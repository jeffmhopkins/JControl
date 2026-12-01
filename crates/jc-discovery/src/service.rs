//! The mDNS-SD daemon: advertising this PC and browsing for others.
//!
//! [`Discovery`] owns one `mdns-sd` daemon, which runs on its own thread and needs no async
//! runtime. It advertises at most one [`Advert`] at a time, each under a fresh random
//! [`Identity`]. The caller re-advertises when the discoverable window opens or closes, when
//! a pairing is added or deleted, and at each [`Hour::end`](crate::tag::Hour::end), so the
//! tags follow the hour. Discovery never connects to anything; `jc-net` does.

use std::time::Duration;

use mdns_sd::{ServiceDaemon, ServiceEvent};

use crate::advert::{Advert, Found, Identity, SERVICE_TYPE};
use crate::error::{Error, Result};

/// A change on the network, as a browser sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A JControl service resolved, or its record changed.
    Found(Found),
    /// A service went away.
    Lost {
        /// The full name [`Event::Found`] gave it.
        fullname: String,
    },
}

impl Event {
    /// Reads one daemon event. `None` for events a browser doesn't act on, and for
    /// services this crate can't read.
    #[must_use]
    pub fn from_mdns(event: ServiceEvent) -> Option<Self> {
        match event {
            ServiceEvent::ServiceResolved(service) => {
                Found::from_resolved(&service).map(Self::Found)
            }
            ServiceEvent::ServiceRemoved(ty, fullname) if ty.eq_ignore_ascii_case(SERVICE_TYPE) => {
                Some(Self::Lost { fullname })
            }
            _ => None,
        }
    }
}

/// This PC's discovery: one advertisement at a time, and any number of browsers.
///
/// Dropping it withdraws the advertisement and stops the daemon.
pub struct Discovery {
    daemon: ServiceDaemon,
    current: Option<Identity>,
}

impl Discovery {
    /// Starts the mDNS daemon on this PC's interfaces.
    ///
    /// # Errors
    /// [`Error::Mdns`] when the daemon can't start, such as when no socket can bind.
    pub fn new() -> Result<Self> {
        let daemon = ServiceDaemon::new().map_err(|source| Error::Mdns {
            op: "start daemon",
            source,
        })?;
        Ok(Self {
            daemon,
            current: None,
        })
    }

    /// Replaces this PC's advertisement with `advert`, under a fresh random identity.
    ///
    /// # Errors
    /// As [`Advert::service_info`] and [`Identity::random`], or [`Error::Mdns`] when the
    /// daemon refuses. On an error, nothing is advertised.
    pub fn advertise(&mut self, advert: &Advert) -> Result<()> {
        let identity = Identity::random()?;
        let info = advert.service_info(&identity)?;
        self.withdraw()?;
        self.daemon.register(info).map_err(|source| Error::Mdns {
            op: "register",
            source,
        })?;
        self.current = Some(identity);
        Ok(())
    }

    /// Stops advertising. Does nothing when nothing is advertised.
    ///
    /// # Errors
    /// [`Error::Mdns`] when the daemon refuses.
    pub fn withdraw(&mut self) -> Result<()> {
        if let Some(identity) = self.current.take() {
            // The returned channel reports when the goodbye packets went out; nothing here
            // waits for that.
            self.daemon
                .unregister(&identity.fullname())
                .map_err(|source| Error::Mdns {
                    op: "unregister",
                    source,
                })?;
        }
        Ok(())
    }

    /// The full name of this PC's own advertisement, so a browser can skip it.
    #[must_use]
    pub fn own_fullname(&self) -> Option<String> {
        self.current.as_ref().map(Identity::fullname)
    }

    /// Starts browsing for JControl services.
    ///
    /// # Errors
    /// [`Error::Mdns`] when the daemon refuses.
    pub fn browse(&self) -> Result<Browser> {
        let events = self
            .daemon
            .browse(SERVICE_TYPE)
            .map_err(|source| Error::Mdns {
                op: "browse",
                source,
            })?;
        Ok(Browser { events })
    }
}

impl std::fmt::Debug for Discovery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Discovery")
            .field("current", &self.current)
            .finish_non_exhaustive()
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        // Best effort: a daemon that already stopped has nothing left to withdraw.
        let _ = self.withdraw();
        let _ = self.daemon.shutdown();
    }
}

/// A stream of [`Event`]s for `_jcontrol._udp`. It ends when the daemon stops.
#[derive(Debug)]
pub struct Browser {
    events: mdns_sd::Receiver<ServiceEvent>,
}

impl Browser {
    /// The next event, waiting for it. `None` once the daemon stops.
    pub async fn next(&self) -> Option<Event> {
        loop {
            let event = self.events.recv_async().await.ok()?;
            if let Some(event) = Event::from_mdns(event) {
                return Some(event);
            }
        }
    }

    /// The next event, waiting at most `timeout`. `None` on timeout or once the daemon
    /// stops.
    #[must_use]
    pub fn next_timeout(&self, timeout: Duration) -> Option<Event> {
        let deadline = std::time::Instant::now().checked_add(timeout)?;
        loop {
            let event = self.events.recv_deadline(deadline).ok()?;
            if let Some(event) = Event::from_mdns(event) {
                return Some(event);
            }
        }
    }

    /// The next event already received, without waiting.
    #[must_use]
    pub fn try_next(&self) -> Option<Event> {
        loop {
            let event = self.events.try_recv().ok()?;
            if let Some(event) = Event::from_mdns(event) {
                return Some(event);
            }
        }
    }
}
