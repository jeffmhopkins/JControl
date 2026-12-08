//! The TLS verifiers: each side accepts the other's certificate only by its pinned
//! fingerprint, never through a CA (R-NET-003, ADR-0012).
//!
//! - The **server** side, [`PinnedClients`], accepts a client whose fingerprint is pinned. It
//!   accepts an unpinned one only while this PC takes pairing requests
//!   ([`Endpoint::set_accepting_pairing`](super::Endpoint::set_accepting_pairing)); that
//!   connection may then carry nothing but pairing messages ([`Connection`](super::Connection)).
//! - The **client** side, [`ExpectedServer`], accepts only the certificate whose fingerprint it
//!   was told to expect: a pinned one, or for a pairing request the one the discoverable PC
//!   advertised.
//!
//! Both check the handshake signature against the certificate's key, so the peer proves it
//! holds the key behind the fingerprint. Only ECDSA P-384 signatures are accepted, and only
//! over a SHA-384 transcript, the AES-256-GCM suite's ([`suite`](super::suite)).

use std::collections::HashSet;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{CertificateError, DigitallySignedStruct, DistinguishedName, Error, SignatureScheme};

use super::suite::{SIGNATURE_SCHEME, TRANSCRIPT_HASH_LEN};
use crate::identity::{Fingerprint, fingerprint_of};

/// The fingerprints this PC trusts: its paired PCs, and the machines its network agents run
/// on (ADR-0024).
///
/// jc-core implements it over its pairing store. The transport asks at every handshake and
/// again before acting on anything a connection carries, so a pin removed by Unpair takes
/// effect on open connections too.
pub trait Pins: Send + Sync + fmt::Debug {
    /// Whether `fingerprint` belongs to a paired PC.
    fn is_pinned(&self, fingerprint: &Fingerprint) -> bool;

    /// Whether `fingerprint` belongs to a machine that a network agent approved on `here`
    /// (this PC) runs on, while this PC allows network agents (ADR-0024). Such a machine may
    /// open an agent connection, and nothing else.
    fn is_agent_machine(&self, fingerprint: &Fingerprint, here: &Fingerprint) -> bool {
        let _ = (fingerprint, here);
        false
    }
}

/// A [`Pins`] held in memory. Clones share the same set.
#[derive(Debug, Clone, Default)]
pub struct PinSet {
    inner: Arc<RwLock<HashSet<Fingerprint>>>,
    machines: Arc<RwLock<HashSet<Fingerprint>>>,
}

impl PinSet {
    /// An empty set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Pins `fingerprint`. Returns whether it was new.
    pub fn pin(&self, fingerprint: Fingerprint) -> bool {
        self.inner
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(fingerprint)
    }

    /// Removes `fingerprint`. Returns whether it was pinned.
    pub fn unpin(&self, fingerprint: &Fingerprint) -> bool {
        self.inner
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(fingerprint)
    }

    /// Sets the machines network agents approved here run on, replacing the last set.
    pub fn set_agent_machines(&self, machines: impl IntoIterator<Item = Fingerprint>) {
        *self
            .machines
            .write()
            .unwrap_or_else(PoisonError::into_inner) = machines.into_iter().collect();
    }
}

impl Pins for PinSet {
    fn is_pinned(&self, fingerprint: &Fingerprint) -> bool {
        self.inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(fingerprint)
    }

    fn is_agent_machine(&self, fingerprint: &Fingerprint, _here: &Fingerprint) -> bool {
        self.machines
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(fingerprint)
    }
}

/// The error both verifiers give for a certificate they don't accept.
fn not_accepted() -> Error {
    Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure)
}

/// The server side's client verifier.
pub(crate) struct PinnedClients {
    pub(crate) pins: Arc<dyn Pins>,
    pub(crate) accepting_pairing: Arc<AtomicBool>,
    pub(crate) accepting_agent_pairing: Arc<AtomicBool>,
    /// This PC's own fingerprint, for [`Pins::is_agent_machine`].
    pub(crate) here: Fingerprint,
    pub(crate) provider: Arc<CryptoProvider>,
}

impl fmt::Debug for PinnedClients {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PinnedClients")
            .field("accepting_pairing", &self.accepting_pairing)
            .finish_non_exhaustive()
    }
}

impl ClientCertVerifier for PinnedClients {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        let fingerprint = fingerprint_of(end_entity);
        // Which kind of peer it may be is checked again after the handshake, by ALPN
        // (`Incoming::handshake_any`): a PC's pin never opens an agent connection, nor a
        // machine's a PC connection.
        if self.pins.is_pinned(&fingerprint)
            || self.pins.is_agent_machine(&fingerprint, &self.here)
            || self.accepting_pairing.load(Ordering::SeqCst)
            || self.accepting_agent_pairing.load(Ordering::SeqCst)
        {
            Ok(ClientCertVerified::assertion())
        } else {
            Err(not_accepted())
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        only_our_scheme(dss)?;
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        only_our_scheme(dss)?;
        only_the_traffic_suite(message)?;
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SIGNATURE_SCHEME]
    }
}

/// The client side's server verifier: accepts only `expected`, and only while it is pinned
/// when `require_pinned` is set.
pub(crate) struct ExpectedServer {
    pub(crate) expected: Fingerprint,
    pub(crate) require_pinned: bool,
    pub(crate) pins: Arc<dyn Pins>,
    pub(crate) provider: Arc<CryptoProvider>,
}

impl fmt::Debug for ExpectedServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExpectedServer")
            .field("expected", &self.expected)
            .field("require_pinned", &self.require_pinned)
            .finish_non_exhaustive()
    }
}

impl ServerCertVerifier for ExpectedServer {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let fingerprint = fingerprint_of(end_entity);
        let pinned_if_needed = !self.require_pinned || self.pins.is_pinned(&fingerprint);
        if fingerprint == self.expected && pinned_if_needed {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(not_accepted())
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        only_our_scheme(dss)?;
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        only_our_scheme(dss)?;
        only_the_traffic_suite(message)?;
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SIGNATURE_SCHEME]
    }
}

/// Refuses a handshake signature in any scheme but [`SIGNATURE_SCHEME`], so a peer with an
/// older P-256 identity can't connect.
fn only_our_scheme(dss: &DigitallySignedStruct) -> Result<(), Error> {
    if dss.scheme == SIGNATURE_SCHEME {
        Ok(())
    } else {
        Err(Error::PeerIncompatible(
            rustls::PeerIncompatible::NoSignatureSchemesInCommon,
        ))
    }
}

/// The length of what a TLS 1.3 CertificateVerify signs (RFC 8446 § 4.4.3): 64 spaces, the
/// 33-byte context string and a zero byte, then the transcript hash.
const SIGNED_LEN: usize = 64 + 34 + TRANSCRIPT_HASH_LEN;

/// Refuses a handshake whose transcript hash isn't SHA-384, the hash of the one traffic suite.
/// The provider also lists AES-128-GCM, for QUIC's Initial packets only
/// ([`suite`](super::suite)); a peer that chose it for the connection fails here, before its
/// signature is checked or the handshake finishes.
fn only_the_traffic_suite(message: &[u8]) -> Result<(), Error> {
    if message.len() == SIGNED_LEN {
        Ok(())
    } else {
        Err(Error::PeerIncompatible(
            rustls::PeerIncompatible::NoCipherSuitesInCommon,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> Arc<CryptoProvider> {
        crate::transport::suite::shared_provider()
    }

    fn cert(byte: u8) -> CertificateDer<'static> {
        CertificateDer::from(vec![byte; 16])
    }

    #[test]
    fn pin_set_pins_and_unpins() {
        let pins = PinSet::new();
        let fp = fingerprint_of(&cert(1));
        assert!(!pins.is_pinned(&fp));
        assert!(pins.pin(fp));
        assert!(!pins.pin(fp));
        assert!(pins.clone().is_pinned(&fp));
        assert!(pins.unpin(&fp));
        assert!(!pins.is_pinned(&fp));
    }

    #[test]
    fn the_server_accepts_pinned_clients_and_unpinned_ones_only_while_pairing() {
        let pins = PinSet::new();
        pins.pin(fingerprint_of(&cert(1)));
        let verifier = PinnedClients {
            pins: Arc::new(pins),
            accepting_pairing: Arc::new(AtomicBool::new(false)),
            accepting_agent_pairing: Arc::new(AtomicBool::new(false)),
            here: fingerprint_of(&cert(9)),
            provider: provider(),
        };
        let now = UnixTime::now();
        assert!(verifier.verify_client_cert(&cert(1), &[], now).is_ok());
        assert!(verifier.verify_client_cert(&cert(2), &[], now).is_err());
        verifier.accepting_pairing.store(true, Ordering::SeqCst);
        assert!(verifier.verify_client_cert(&cert(2), &[], now).is_ok());
    }

    #[test]
    fn the_server_accepts_pinned_agent_machines_and_others_only_while_agent_pairing() {
        let pins = PinSet::new();
        pins.set_agent_machines([fingerprint_of(&cert(3))]);
        let verifier = PinnedClients {
            pins: Arc::new(pins.clone()),
            accepting_pairing: Arc::new(AtomicBool::new(false)),
            accepting_agent_pairing: Arc::new(AtomicBool::new(false)),
            here: fingerprint_of(&cert(9)),
            provider: provider(),
        };
        let now = UnixTime::now();
        assert!(verifier.verify_client_cert(&cert(3), &[], now).is_ok());
        assert!(verifier.verify_client_cert(&cert(4), &[], now).is_err());
        verifier
            .accepting_agent_pairing
            .store(true, Ordering::SeqCst);
        assert!(verifier.verify_client_cert(&cert(4), &[], now).is_ok());
        // A machine is not a PC.
        assert!(pins.is_agent_machine(&fingerprint_of(&cert(3)), &fingerprint_of(&cert(9))));
        assert!(!pins.is_pinned(&fingerprint_of(&cert(3))));
        pins.set_agent_machines([]);
        assert!(!pins.is_agent_machine(&fingerprint_of(&cert(3)), &fingerprint_of(&cert(9))));
    }

    #[test]
    fn the_client_accepts_only_the_expected_server() {
        let pins = PinSet::new();
        let name = ServerName::try_from(crate::identity::CERT_NAME).unwrap();
        let now = UnixTime::now();
        let check = |verifier: &ExpectedServer, byte| {
            verifier
                .verify_server_cert(&cert(byte), &[], &name, &[], now)
                .is_ok()
        };
        let pairing = ExpectedServer {
            expected: fingerprint_of(&cert(1)),
            require_pinned: false,
            pins: Arc::new(pins.clone()),
            provider: provider(),
        };
        assert!(check(&pairing, 1));
        assert!(!check(&pairing, 2));
        let paired = ExpectedServer {
            require_pinned: true,
            ..pairing
        };
        assert!(!check(&paired, 1), "expected but not pinned");
        pins.pin(fingerprint_of(&cert(1)));
        assert!(check(&paired, 1));
        pins.pin(fingerprint_of(&cert(2)));
        assert!(!check(&paired, 2), "pinned but not the one expected");
    }

    /// What a CertificateVerify signs, with a transcript hash of `hash_len` bytes.
    fn signed(hash_len: usize) -> Vec<u8> {
        let mut message = vec![0x20; 64];
        message.extend_from_slice(b"TLS 1.3, server CertificateVerify\0");
        message.extend(std::iter::repeat_n(7, hash_len));
        message
    }

    #[test]
    fn only_a_transcript_hashed_with_sha_384_is_accepted() {
        let refused = Err(Error::PeerIncompatible(
            rustls::PeerIncompatible::NoCipherSuitesInCommon,
        ));
        // SHA-256, the AES-128-GCM suite's hash.
        assert_eq!(only_the_traffic_suite(&signed(32)), refused);
        assert_eq!(only_the_traffic_suite(&signed(TRANSCRIPT_HASH_LEN)), Ok(()));
    }
}
