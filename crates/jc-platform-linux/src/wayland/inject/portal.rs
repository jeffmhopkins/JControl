//! [`RemoteDesktopPortal`]: the RemoteDesktop portal session that lets JControl send input
//! on GNOME Wayland, and the libei socket it hands over.

use std::os::{fd::OwnedFd, unix::net::UnixStream};

use ashpd::desktop::{
    PersistMode, ResponseError, Session,
    remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions},
};
use jc_core::platform::PlatformError;

use super::RestoreToken;

/// The portal version that has `ConnectToEIS`, the libei socket.
const EIS_VERSION: u32 = 2;

/// A started RemoteDesktop session.
///
/// The session lasts as long as this value: dropping it closes the D-Bus connection, and the
/// portal then ends the session.
#[derive(Debug)]
pub struct RemoteDesktopPortal {
    // Held for the session's life, never read.
    _proxy: RemoteDesktop,
    _session: Session<RemoteDesktop>,
    socket: Option<UnixStream>,
    token_error: Option<PlatformError>,
}

impl RemoteDesktopPortal {
    /// Starts a session for the keyboard and the pointer, and connects to its libei socket.
    ///
    /// With a token saved in `token`'s credential store, the portal starts without asking; otherwise it asks the
    /// user once, and the new token it returns is saved for next time. The token is kept until
    /// the user revokes it, so the portal asks again only then. Runs on the caller's tokio
    /// runtime.
    ///
    /// # Errors
    /// - [`PlatformError::Denied`] when the user declines, or allows less than both devices.
    /// - [`PlatformError::Unsupported`] when there is no RemoteDesktop portal, or it is too old
    ///   to hand over libei.
    /// - [`PlatformError::Os`] on any other portal or D-Bus failure.
    pub async fn start(token: RestoreToken<'_>) -> Result<Self, PlatformError> {
        let proxy = RemoteDesktop::new().await.map_err(portal_error)?;
        if proxy.version() < EIS_VERSION {
            return Err(PlatformError::Unsupported(
                "the RemoteDesktop portal is too old to hand over libei",
            ));
        }
        let session = proxy
            .create_session(ashpd::desktop::CreateSessionOptions::default())
            .await
            .map_err(portal_error)?;
        let saved = token.load();
        let wanted = DeviceType::KEYBOARD | DeviceType::POINTER;
        proxy
            .select_devices(
                &session,
                SelectDevicesOptions::default()
                    .set_devices(wanted)
                    .set_persist_mode(PersistMode::ExplicitlyRevoked)
                    .set_restore_token(saved.as_deref()),
            )
            .await
            .map_err(portal_error)?
            .response()
            .map_err(portal_error)?;
        let started = proxy
            .start(
                &session,
                None,
                ashpd::desktop::remote_desktop::StartOptions::default(),
            )
            .await
            .map_err(portal_error)?
            .response()
            .map_err(portal_error)?;
        if !started.devices().contains(wanted) {
            return Err(PlatformError::Denied(
                "remote control needs both the keyboard and the pointer",
            ));
        }
        let token_error = match started.restore_token() {
            Some(new) if Some(new) != saved.as_deref() => token.save(new).err(),
            _ => None,
        };
        let socket: OwnedFd = proxy
            .connect_to_eis(
                &session,
                ashpd::desktop::remote_desktop::ConnectToEISOptions::default(),
            )
            .await
            .map_err(portal_error)?;
        Ok(Self {
            _proxy: proxy,
            _session: session,
            socket: Some(UnixStream::from(socket)),
            token_error,
        })
    }

    /// Why the new restore token could not be saved, if it couldn't: the session works, but
    /// the portal will ask again at the next start.
    #[must_use]
    pub const fn token_error(&self) -> Option<&PlatformError> {
        self.token_error.as_ref()
    }

    /// The libei socket, once.
    pub(super) const fn take_socket(&mut self) -> Option<UnixStream> {
        self.socket.take()
    }
}

fn portal_error(error: ashpd::Error) -> PlatformError {
    match error {
        ashpd::Error::Response(ResponseError::Cancelled) => {
            PlatformError::Denied("the user declined remote control")
        }
        ashpd::Error::PortalNotFound(_) => {
            PlatformError::Unsupported("this desktop has no RemoteDesktop portal")
        }
        ashpd::Error::RequiresVersion(..) => {
            PlatformError::Unsupported("the RemoteDesktop portal is too old to hand over libei")
        }
        error => PlatformError::Os {
            op: "the RemoteDesktop portal",
            message: error.to_string(),
        },
    }
}
