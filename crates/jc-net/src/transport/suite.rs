//! The one cryptographic suite every JControl connection uses. Both ends are JControl, so
//! nothing older is offered or accepted:
//!
//! - **Key exchange:** X25519MLKEM768 only, the hybrid of X25519 and the post-quantum ML-KEM-768.
//!   Recorded traffic stays secret unless both halves are broken.
//! - **Traffic cipher:** AES-256-GCM only (`TLS13_AES_256_GCM_SHA384`). QUIC's Initial packets
//!   still use AES-128-GCM, as RFC 9001 requires. Their keys come from the connection id,
//!   so they protect nothing secret.
//!
//!   rustls (from 0.23.48) takes the Initial suite from the provider's own list, so
//!   `TLS13_AES_128_GCM_SHA256` has to be in it and is offered in the handshake too. It is
//!   never used for traffic: a server prefers AES-256-GCM over the client's order, and both
//!   verifiers refuse a handshake whose transcript hash isn't SHA-384
//!   ([`TRANSCRIPT_HASH_LEN`]), which only the AES-256-GCM suite uses. TLS 1.3 signs that
//!   transcript, so nobody between the two PCs can change the choice.
//! - **Handshake signatures:** ECDSA P-384 with SHA-384 only, the key type
//!   [`Identity`](crate::Identity) makes.
//!
//! The provider is `aws-lc-rs`, rustls's provider with ML-KEM.

use std::sync::Arc;

use rustls::SignatureScheme;
use rustls::crypto::CryptoProvider;
use rustls::crypto::aws_lc_rs::{self, cipher_suite, kx_group};
use rustls::quic::Suite;

/// The only signature scheme either side accepts in the handshake.
pub(crate) const SIGNATURE_SCHEME: SignatureScheme = SignatureScheme::ECDSA_NISTP384_SHA384;

/// The length of the handshake's transcript hash under the traffic suite: SHA-384's output.
/// `TLS13_AES_128_GCM_SHA256`, the provider's only other suite, hashes with SHA-256.
pub(crate) const TRANSCRIPT_HASH_LEN: usize = 48;

/// The rustls provider, narrowed to the suite above. AES-256-GCM comes first, as the
/// preference; AES-128-GCM is there only for QUIC's Initial packets (see the module doc).
pub(crate) fn provider() -> CryptoProvider {
    CryptoProvider {
        cipher_suites: vec![
            cipher_suite::TLS13_AES_256_GCM_SHA384,
            cipher_suite::TLS13_AES_128_GCM_SHA256,
        ],
        kx_groups: vec![kx_group::X25519MLKEM768],
        ..aws_lc_rs::default_provider()
    }
}

/// The suite for QUIC's Initial packets, which RFC 9001 fixes as AES-128-GCM. It is never
/// used for the connection's own keys. Always `Some` with aws-lc-rs; a test holds that.
pub(crate) fn initial_suite() -> Option<Suite> {
    cipher_suite::TLS13_AES_128_GCM_SHA256
        .tls13()
        .and_then(|suite| suite.quic_suite())
}

/// [`provider`], shared.
pub(crate) fn shared_provider() -> Arc<CryptoProvider> {
    Arc::new(provider())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_only_the_hybrid_group_and_aes_256_then_the_initial_suite() {
        let p = provider();
        assert_eq!(p.kx_groups.len(), 1);
        assert_eq!(
            p.kx_groups.first().map(|g| g.name()),
            Some(rustls::NamedGroup::X25519MLKEM768)
        );
        assert_eq!(
            p.cipher_suites
                .iter()
                .map(|s| s.suite())
                .collect::<Vec<_>>(),
            vec![
                rustls::CipherSuite::TLS13_AES_256_GCM_SHA384,
                rustls::CipherSuite::TLS13_AES_128_GCM_SHA256
            ]
        );
    }

    #[test]
    fn only_the_traffic_suite_hashes_to_the_transcript_hash_len() {
        let hash_len = |suite: rustls::SupportedCipherSuite| {
            suite.tls13().map(|s| s.common.hash_provider.output_len())
        };
        assert_eq!(
            hash_len(cipher_suite::TLS13_AES_256_GCM_SHA384),
            Some(TRANSCRIPT_HASH_LEN)
        );
        for other in provider().cipher_suites.into_iter().skip(1) {
            assert_ne!(hash_len(other), Some(TRANSCRIPT_HASH_LEN), "{other:?}");
        }
    }

    #[test]
    fn rustls_finds_the_initial_suite_in_the_provider() {
        let tls = rustls::ClientConfig::builder_with_provider(shared_provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth();
        assert_eq!(
            tls.check_quic().ok().map(|s| s.suite.common.suite),
            Some(rustls::CipherSuite::TLS13_AES_128_GCM_SHA256)
        );
    }

    #[test]
    fn the_initial_suite_is_aes_128_gcm() {
        assert_eq!(
            initial_suite().map(|s| s.suite.common.suite),
            Some(rustls::CipherSuite::TLS13_AES_128_GCM_SHA256)
        );
    }
}
