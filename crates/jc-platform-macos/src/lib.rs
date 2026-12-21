//! Input, displays, clipboard, screen and drag on macOS, and the permissions they need
//! (ADR-0023).
//!
//! The key map and the monitor geometry are plain functions, built and tested on every OS so
//! Linux CI checks them. The code that calls macOS compiles only there.
//!
//! Docs: CRATE-JC-PLATFORM-MACOS#overview

pub mod capture;
pub mod clipboard;
pub mod drag;
pub mod geometry;
pub mod inject;
pub mod keymap;
pub mod screen;

#[cfg(target_os = "macos")]
mod displays;

#[cfg(target_os = "macos")]
pub use displays::MacDisplays;

#[cfg(target_os = "macos")]
pub use capture::MacCapture;
#[cfg(target_os = "macos")]
pub use clipboard::MacClipboard;
#[cfg(target_os = "macos")]
pub use drag::MacDragDrop;
#[cfg(target_os = "macos")]
pub use inject::MacInject;
#[cfg(target_os = "macos")]
pub use screen::MacScreen;

/// The four macOS permissions JControl's Permissions page lists (M10-13), each with the
/// System Settings pane that grants it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Permission {
    /// Input Monitoring: the event tap listens to this Mac's keys and pointer.
    InputMonitoring,
    /// Accessibility: the tap swallows input while another PC has control, and posted
    /// events reach apps.
    Accessibility,
    /// Screen Recording: screenshots and window titles for agents.
    ScreenRecording,
    /// Local Network: discovery and connections to the other PCs.
    LocalNetwork,
}

impl Permission {
    /// Every permission, in the page's order.
    pub const ALL: [Permission; 4] = [
        Permission::InputMonitoring,
        Permission::Accessibility,
        Permission::ScreenRecording,
        Permission::LocalNetwork,
    ];

    /// The `x-apple.systempreferences` URL that opens this permission's pane in System
    /// Settings › Privacy & Security.
    #[must_use]
    pub const fn pane_url(self) -> &'static str {
        match self {
            Permission::InputMonitoring => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"
            }
            Permission::Accessibility => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            }
            Permission::ScreenRecording => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
            Permission::LocalNetwork => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork"
            }
        }
    }

    /// Whether this permission is granted now, from the preflight calls, which never show a
    /// prompt. `None` when macOS can't say: Local Network has no preflight call, so it is
    /// read from a probe ([`local_network_granted`]).
    #[cfg(target_os = "macos")]
    #[must_use]
    pub fn granted(self) -> Option<bool> {
        use objc2_core_graphics::{
            CGPreflightListenEventAccess, CGPreflightPostEventAccess,
            CGPreflightScreenCaptureAccess,
        };
        match self {
            Permission::InputMonitoring => Some(CGPreflightListenEventAccess()),
            Permission::Accessibility => Some(CGPreflightPostEventAccess()),
            Permission::ScreenRecording => Some(CGPreflightScreenCaptureAccess()),
            Permission::LocalNetwork => local_network_granted(),
        }
    }

    /// Opens this permission's pane in System Settings, first asking macOS for it through its
    /// request call where there is one: that adds JControl to the pane's list, so the user
    /// only turns it on, and shows macOS's own prompt the first time.
    ///
    /// # Errors
    ///
    /// When `open` can't be started.
    #[cfg(target_os = "macos")]
    pub fn open_pane(self) -> std::io::Result<()> {
        use objc2_core_graphics::{
            CGRequestListenEventAccess, CGRequestPostEventAccess, CGRequestScreenCaptureAccess,
        };
        let _ = match self {
            Permission::InputMonitoring => CGRequestListenEventAccess(),
            Permission::Accessibility => CGRequestPostEventAccess(),
            Permission::ScreenRecording => CGRequestScreenCaptureAccess(),
            Permission::LocalNetwork => false,
        };
        let mut open = std::process::Command::new("/usr/bin/open")
            .arg(self.pane_url())
            .spawn()?;
        // `open` returns at once; reaped off the caller's thread, so it leaves no zombie.
        std::thread::spawn(move || open.wait());
        Ok(())
    }
}

/// Whether macOS lets JControl reach the local network, by sending an empty mDNS query to
/// the mDNS group: without the Local Network permission macOS refuses the send with "no
/// route to host". `None` when the send fails for any other reason. The query asks nothing,
/// so no responder answers it.
#[cfg(target_os = "macos")]
#[must_use]
pub fn local_network_granted() -> Option<bool> {
    local_network_from(probe_mdns())
}

#[cfg(target_os = "macos")]
fn probe_mdns() -> std::io::Result<usize> {
    let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, 0))?;
    // A DNS header with no questions: id 0, flags 0, all counts 0.
    socket.send_to(&[0; 12], (std::net::Ipv4Addr::new(224, 0, 0, 251), 5353))
}

/// Reads the probe's result: a send that went out means granted, "no route to host" means
/// refused, anything else is unknown.
#[cfg_attr(
    not(any(test, target_os = "macos")),
    expect(dead_code, reason = "macOS only")
)]
fn local_network_from(sent: std::io::Result<usize>) -> Option<bool> {
    match sent {
        Ok(_) => Some(true),
        Err(e) if e.kind() == std::io::ErrorKind::HostUnreachable => Some(false),
        Err(_) => None,
    }
}

#[cfg(test)]
mod permission_tests {
    use super::*;

    #[test]
    fn each_permission_opens_its_own_privacy_pane() {
        let urls: Vec<&str> = Permission::ALL.iter().map(|p| p.pane_url()).collect();
        for url in &urls {
            assert!(
                url.starts_with("x-apple.systempreferences:com.apple.preference.security?Privacy_"),
                "{url}"
            );
        }
        let mut unique = urls.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), urls.len());
    }

    #[test]
    fn the_local_network_probe_reads_no_route_as_refused() {
        use std::io::{Error, ErrorKind};
        assert_eq!(local_network_from(Ok(12)), Some(true));
        assert_eq!(
            local_network_from(Err(Error::from(ErrorKind::HostUnreachable))),
            Some(false)
        );
        assert_eq!(
            local_network_from(Err(Error::from(ErrorKind::AddrNotAvailable))),
            None
        );
    }
}
