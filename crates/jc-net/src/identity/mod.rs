//! This PC's identity: its key pair, its self-signed certificate and the fingerprint that is
//! its id.
//!
//! On first run [`Identity::load_or_create`] makes an ECDSA P-384 key pair and a self-signed
//! certificate (`rcgen`) and keeps both in the OS credential store (R-SEC-001). Every later
//! run loads them, so the PC's id, its certificate's [`Fingerprint`] (`jc_proto`'s, the one
//! type for it), stays the same. Peers pin that fingerprint after Approve; the certificate is
//! never checked against a CA.
//!
//! Builds before P-384 stored a P-256 identity, encoding version 1. The transport no longer
//! accepts P-256, so such an identity is replaced by a new one on load. This changes the PC's
//! id, and its pairings have to be made again.

mod fingerprint;
mod store;

pub use fingerprint::{
    FINGERPRINT_LEN, Fingerprint, FingerprintExt, FingerprintHex, ParseFingerprintError,
    ShortFingerprint, Swatch, fingerprint_of, parse_fingerprint,
};
pub use store::{IDENTITY_USER, KeyStore, MemoryKeyStore, OsKeyStore, SERVICE, StoreError};

use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, PKCS_ECDSA_P384_SHA384};
use zeroize::Zeroizing;

/// The certificate's subject common name and only subject alternative name.
///
/// Peers don't check it: they pin the fingerprint. It gives a QUIC client a server name to
/// send.
pub const CERT_NAME: &str = "jcontrol";

/// The version byte that starts the stored encoding: 2 for a P-384 identity.
const ENCODING_VERSION: u8 = 2;

/// The version byte of an older P-256 identity, which [`Identity::load_or_create`] replaces.
const ENCODING_VERSION_P256: u8 = 1;

/// This PC's key pair and self-signed certificate.
///
/// Its [`Debug`](std::fmt::Debug) form shows only the fingerprint, and the private key is
/// zeroed when the identity is dropped.
pub struct Identity {
    cert_der: Vec<u8>,
    key_der: Zeroizing<Vec<u8>>,
    fingerprint: Fingerprint,
}

/// Why this PC's identity couldn't be loaded or created.
#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    /// The key pair or certificate couldn't be generated.
    #[error("could not generate this PC's key pair or certificate")]
    Generate(#[source] rcgen::Error),
    /// The credential store couldn't be read or written.
    #[error("could not reach this PC's identity in the credential store")]
    Store(#[from] StoreError),
    /// The credential store holds an identity this version can't read. It is left as it is,
    /// since replacing it would change the PC's id and break every pairing. (An older P-256
    /// identity is the exception: it is replaced.)
    #[error("the stored identity is malformed: {0}")]
    Malformed(&'static str),
}

/// Where [`Identity::open`] got this PC's identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// It was in the credential store.
    Loaded,
    /// The store held none, so one was made: the first run.
    Created,
    /// The store held an older P-256 identity, which a new one replaced. This PC's id
    /// changed, so every pairing it had, and every peer's pin for it, no longer works (#95).
    Replaced,
}

impl Identity {
    /// Loads this PC's identity from `store`, or creates and stores one on first run, or
    /// when the store holds an older P-256 identity.
    ///
    /// # Errors
    ///
    /// As [`Identity::open`].
    pub fn load_or_create(store: &impl KeyStore) -> Result<Self, IdentityError> {
        Self::open(store).map(|(identity, _)| identity)
    }

    /// As [`Identity::load_or_create`], and says where the identity came from, so the
    /// caller can tell when this PC's id changed.
    ///
    /// # Errors
    ///
    /// [`IdentityError::Store`] if the store can't be read or written,
    /// [`IdentityError::Malformed`] if it holds something that isn't an identity, and
    /// [`IdentityError::Generate`] if a new one can't be made.
    pub fn open(store: &impl KeyStore) -> Result<(Self, Origin), IdentityError> {
        let origin = match store.load()? {
            Some(encoded) if encoded.first() != Some(&ENCODING_VERSION_P256) => {
                return Ok((Self::decode(&encoded)?, Origin::Loaded));
            }
            Some(_) => Origin::Replaced,
            None => Origin::Created,
        };
        let identity = Self::generate()?;
        store.save(&identity.encode()?)?;
        Ok((identity, origin))
    }

    /// Makes a new key pair and self-signed certificate, without storing them.
    ///
    /// # Errors
    ///
    /// [`IdentityError::Generate`] if the key pair or certificate can't be made.
    pub fn generate() -> Result<Self, IdentityError> {
        let key =
            KeyPair::generate_for(&PKCS_ECDSA_P384_SHA384).map_err(IdentityError::Generate)?;
        let mut params =
            CertificateParams::new(vec![CERT_NAME.to_owned()]).map_err(IdentityError::Generate)?;
        let mut name = DistinguishedName::new();
        name.push(DnType::CommonName, CERT_NAME);
        params.distinguished_name = name;
        let cert = params.self_signed(&key).map_err(IdentityError::Generate)?;
        let cert_der = cert.der().to_vec();
        Ok(Self {
            fingerprint: fingerprint_of(&cert_der),
            cert_der,
            key_der: Zeroizing::new(key.serialize_der()),
        })
    }

    /// This PC's id: the SHA-256 fingerprint of its certificate.
    #[must_use]
    pub const fn fingerprint(&self) -> Fingerprint {
        self.fingerprint
    }

    /// The certificate's DER encoding, which peers see and pin.
    #[must_use]
    pub fn cert_der(&self) -> &[u8] {
        &self.cert_der
    }

    /// The private key's PKCS#8 DER encoding, for the TLS stack only. Never log or store it
    /// anywhere but the credential store.
    #[must_use]
    pub fn private_key_der(&self) -> &[u8] {
        &self.key_der
    }

    /// The stored form: a version byte, the certificate's length as a big-endian `u16`, the
    /// certificate, then the private key.
    fn encode(&self) -> Result<Zeroizing<Vec<u8>>, IdentityError> {
        // A certificate rcgen makes from a P-384 key is a few hundred bytes.
        let len = u16::try_from(self.cert_der.len())
            .map_err(|_| IdentityError::Malformed("the certificate is too long to store"))?;
        let mut out = Zeroizing::new(Vec::with_capacity(
            3 + self.cert_der.len() + self.key_der.len(),
        ));
        out.push(ENCODING_VERSION);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&self.cert_der);
        out.extend_from_slice(&self.key_der);
        Ok(out)
    }

    fn decode(encoded: &[u8]) -> Result<Self, IdentityError> {
        let [version, hi, lo, rest @ ..] = encoded else {
            return Err(IdentityError::Malformed("too short"));
        };
        if *version != ENCODING_VERSION {
            return Err(IdentityError::Malformed("unknown version"));
        }
        let cert_len = usize::from(u16::from_be_bytes([*hi, *lo]));
        let (cert_der, key_der) = rest
            .split_at_checked(cert_len)
            .ok_or(IdentityError::Malformed("certificate cut short"))?;
        if cert_der.is_empty() {
            return Err(IdentityError::Malformed("no certificate"));
        }
        let key = KeyPair::try_from(key_der)
            .map_err(|_| IdentityError::Malformed("the private key can't be read"))?;
        if !key.is_compatible(&PKCS_ECDSA_P384_SHA384) {
            return Err(IdentityError::Malformed(
                "the private key isn't ECDSA P-384",
            ));
        }
        let public = key.public_key_raw();
        if !cert_der.windows(public.len()).any(|w| w == public) {
            return Err(IdentityError::Malformed(
                "the certificate doesn't hold the private key's public key",
            ));
        }
        Ok(Self {
            fingerprint: fingerprint_of(cert_der),
            cert_der: cert_der.to_vec(),
            key_der: Zeroizing::new(key_der.to_vec()),
        })
    }
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_run_creates_and_stores_an_identity() {
        let store = MemoryKeyStore::new();
        let identity = Identity::load_or_create(&store).unwrap();
        assert!(store.load().unwrap().is_some());
        assert_eq!(identity.fingerprint(), fingerprint_of(identity.cert_der()));
    }

    #[test]
    fn later_runs_load_the_same_identity() {
        let store = MemoryKeyStore::new();
        let first = Identity::load_or_create(&store).unwrap();
        let second = Identity::load_or_create(&store).unwrap();
        assert_eq!(first.fingerprint(), second.fingerprint());
        assert_eq!(first.cert_der(), second.cert_der());
        assert_eq!(first.private_key_der(), second.private_key_der());
    }

    #[test]
    fn two_pcs_get_different_ids() {
        let a = Identity::generate().unwrap();
        let b = Identity::generate().unwrap();
        assert_ne!(a.fingerprint(), b.fingerprint());
    }

    #[test]
    fn the_certificate_names_jcontrol_and_holds_the_public_key() {
        let identity = Identity::generate().unwrap();
        let der = identity.cert_der();
        let name = CERT_NAME.as_bytes();
        // Once as the subject's common name and once as the subject alternative name. The
        // issuer is the subject, since the certificate is self-signed, so three in all.
        assert_eq!(der.windows(name.len()).filter(|w| *w == name).count(), 3);
        let key = KeyPair::try_from(identity.private_key_der()).unwrap();
        let public = key.public_key_raw();
        assert!(der.windows(public.len()).any(|w| w == public));
    }

    #[test]
    fn a_malformed_entry_is_an_error_and_is_left_alone() {
        for bad in [
            &b""[..],
            &[9, 0, 1, 0][..],
            &[2, 0, 200, 1, 2][..],
            &[2, 0, 1, 7, 8, 9][..],
        ] {
            let store = MemoryKeyStore::new();
            store.save(bad).unwrap();
            assert!(matches!(
                Identity::load_or_create(&store),
                Err(IdentityError::Malformed(_))
            ));
            assert_eq!(
                store.load().unwrap().as_deref().map(Vec::as_slice),
                Some(bad)
            );
        }
    }

    #[test]
    fn a_key_that_doesnt_match_the_certificate_is_refused() {
        let a = Identity::generate().unwrap();
        let b = Identity::generate().unwrap();
        let mixed = Identity {
            cert_der: a.cert_der().to_vec(),
            key_der: Zeroizing::new(b.private_key_der().to_vec()),
            fingerprint: a.fingerprint(),
        };
        assert!(matches!(
            Identity::decode(&mixed.encode().unwrap()),
            Err(IdentityError::Malformed(_))
        ));
    }

    /// An identity as builds before P-384 stored it: a P-256 key, encoding version 1.
    fn p256_entry() -> Zeroizing<Vec<u8>> {
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let params = CertificateParams::new(vec![CERT_NAME.to_owned()]).unwrap();
        let cert = params.self_signed(&key).unwrap();
        let old = Identity {
            fingerprint: fingerprint_of(cert.der()),
            cert_der: cert.der().to_vec(),
            key_der: Zeroizing::new(key.serialize_der()),
        };
        let mut encoded = old.encode().unwrap();
        if let Some(version) = encoded.first_mut() {
            *version = ENCODING_VERSION_P256;
        }
        encoded
    }

    #[test]
    fn a_new_identity_is_ecdsa_p384() {
        let identity = Identity::generate().unwrap();
        let key = KeyPair::try_from(identity.private_key_der()).unwrap();
        assert!(key.is_compatible(&PKCS_ECDSA_P384_SHA384));
    }

    #[test]
    fn an_older_p256_identity_is_replaced_with_a_p384_one() {
        let store = MemoryKeyStore::new();
        let old = p256_entry();
        store.save(&old).unwrap();
        let (identity, origin) = Identity::open(&store).unwrap();
        assert_eq!(
            origin,
            Origin::Replaced,
            "the caller hears this PC's id changed"
        );
        let key = KeyPair::try_from(identity.private_key_der()).unwrap();
        assert!(key.is_compatible(&PKCS_ECDSA_P384_SHA384));
        let stored = store.load().unwrap().unwrap();
        assert_ne!(stored.as_slice(), old.as_slice());
        assert_eq!(stored.first(), Some(&ENCODING_VERSION));
        let (again, origin) = Identity::open(&store).unwrap();
        assert_eq!(again.fingerprint(), identity.fingerprint());
        assert_eq!(origin, Origin::Loaded);
    }

    #[test]
    fn a_p256_key_under_the_current_version_is_refused() {
        let mut entry = p256_entry();
        if let Some(version) = entry.first_mut() {
            *version = ENCODING_VERSION;
        }
        assert!(matches!(
            Identity::decode(&entry),
            Err(IdentityError::Malformed(_))
        ));
    }

    #[test]
    fn a_store_failure_is_reported() {
        struct Broken;
        impl KeyStore for Broken {
            fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, StoreError> {
                Err(StoreError::new("locked"))
            }
            fn save(&self, _: &[u8]) -> Result<(), StoreError> {
                Err(StoreError::new("locked"))
            }
        }
        assert!(matches!(
            Identity::load_or_create(&Broken),
            Err(IdentityError::Store(_))
        ));
    }

    #[test]
    fn debug_never_shows_the_private_key() {
        let identity = Identity::generate().unwrap();
        let debug = format!("{identity:?}");
        assert!(debug.contains(&identity.fingerprint().hex().to_string()));
        let key_hex: String = identity
            .private_key_der()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert!(!debug.contains(&key_hex[key_hex.len() - 16..]));
        assert!(!debug.contains("key"));
    }
}
