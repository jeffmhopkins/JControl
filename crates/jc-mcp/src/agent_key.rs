//! The agent's key pair: made on `jcontrol mcp`'s first start, kept in the OS credential
//! store (R-SEC-001), and used to prove to the JControl process that a connection comes from
//! the agent the user approved (ADR-0015 › Decision).
//!
//! It is ECDSA P-384, like a PC's identity (ARCHITECTURE › Data model). The agent's
//! fingerprint is the SHA-256 of its public key, the same 32 bytes a PC's is, so the pairing
//! prompt and `jcontrol mcp` show it in the same short form as a PC's.

use aws_lc_rs::rand::{SecureRandom as _, SystemRandom};
use aws_lc_rs::signature::{
    ECDSA_P384_SHA384_ASN1, ECDSA_P384_SHA384_ASN1_SIGNING, EcdsaKeyPair, KeyPair as _,
    UnparsedPublicKey,
};
use jc_core::settings::{SecretStore, SecretStoreError};
use jc_proto::msg::{FINGERPRINT_LEN, Fingerprint};
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

/// What every signature over a challenge starts with, so the key signs nothing else's
/// messages by mistake.
const CHALLENGE_DOMAIN: &[u8] = b"jcontrol-mcp-challenge-v1\0";

/// The credential store account for the key of the agent with this name.
///
/// Each agent name gets its own key, so two MCP clients on one PC, such as Claude Desktop
/// and Claude Code, pair and are removed separately.
#[must_use]
pub fn key_account(agent_name: &str) -> String {
    format!("mcp-agent:{agent_name}")
}

/// Why the agent's key couldn't be loaded or made.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum KeyError {
    /// The credential store failed.
    #[error(transparent)]
    Store(#[from] SecretStoreError),
    /// The stored key isn't a P-384 key this crate wrote.
    #[error("the agent key in the credential store is malformed")]
    Malformed,
    /// The crypto library couldn't make or use a key.
    #[error("the agent key couldn't be made or used")]
    Crypto,
}

/// The agent's key pair.
pub struct AgentKey {
    pair: EcdsaKeyPair,
}

impl std::fmt::Debug for AgentKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentKey")
            .field("fingerprint", &self.fingerprint().0)
            .finish_non_exhaustive()
    }
}

impl AgentKey {
    /// The key stored for `agent_name`, or a new one, saved before it is returned.
    ///
    /// # Errors
    ///
    /// [`KeyError`] if the store fails, holds a malformed key, or a key can't be made.
    pub fn load_or_create(store: &dyn SecretStore, agent_name: &str) -> Result<Self, KeyError> {
        let account = key_account(agent_name);
        if let Some(stored) = store.get(&account)? {
            let stored = Zeroizing::new(stored);
            return EcdsaKeyPair::from_pkcs8(&ECDSA_P384_SHA384_ASN1_SIGNING, &stored)
                .map(|pair| Self { pair })
                .map_err(|_| KeyError::Malformed);
        }
        let pair = EcdsaKeyPair::generate(&ECDSA_P384_SHA384_ASN1_SIGNING)
            .map_err(|_| KeyError::Crypto)?;
        let pkcs8 = pair.to_pkcs8v1().map_err(|_| KeyError::Crypto)?;
        store.set(&account, pkcs8.as_ref())?;
        Ok(Self { pair })
    }

    /// A new key that is never stored, for tests.
    ///
    /// # Errors
    ///
    /// [`KeyError::Crypto`] if no key can be made.
    pub fn generate() -> Result<Self, KeyError> {
        EcdsaKeyPair::generate(&ECDSA_P384_SHA384_ASN1_SIGNING)
            .map(|pair| Self { pair })
            .map_err(|_| KeyError::Crypto)
    }

    /// The public key: an uncompressed P-384 point, 97 bytes.
    #[must_use]
    pub fn public_key(&self) -> Vec<u8> {
        self.pair.public_key().as_ref().to_vec()
    }

    /// The agent's fingerprint: the SHA-256 of [`AgentKey::public_key`].
    #[must_use]
    pub fn fingerprint(&self) -> Fingerprint {
        fingerprint_of(self.pair.public_key().as_ref())
    }

    /// Signs a challenge from the JControl process.
    ///
    /// # Errors
    ///
    /// [`KeyError::Crypto`] if signing fails.
    pub fn sign_challenge(&self, nonce: &[u8; 32]) -> Result<Vec<u8>, KeyError> {
        let signature = self
            .pair
            .sign(&SystemRandom::new(), &challenge_message(nonce))
            .map_err(|_| KeyError::Crypto)?;
        Ok(signature.as_ref().to_vec())
    }
}

/// The fingerprint of an agent's public key.
#[must_use]
pub fn fingerprint_of(public_key: &[u8]) -> Fingerprint {
    let mut bytes = [0; FINGERPRINT_LEN];
    bytes.copy_from_slice(&Sha256::digest(public_key));
    Fingerprint(bytes)
}

/// The bytes an agent signs to answer `nonce`.
#[must_use]
pub fn challenge_message(nonce: &[u8; 32]) -> Vec<u8> {
    [CHALLENGE_DOMAIN, nonce.as_slice()].concat()
}

/// Whether `signature` is `public_key`'s signature over the challenge `nonce`.
#[must_use]
pub fn verify_challenge(public_key: &[u8], nonce: &[u8; 32], signature: &[u8]) -> bool {
    UnparsedPublicKey::new(&ECDSA_P384_SHA384_ASN1, public_key)
        .verify(&challenge_message(nonce), signature)
        .is_ok()
}

/// A fresh random challenge.
///
/// # Errors
///
/// [`KeyError::Crypto`] if the system's random source fails.
pub fn new_challenge() -> Result<[u8; 32], KeyError> {
    let mut nonce = [0; 32];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| KeyError::Crypto)?;
    Ok(nonce)
}

#[cfg(test)]
mod tests {
    use jc_core::settings::MemorySecretStore;

    use super::*;

    #[test]
    fn the_first_start_makes_and_stores_a_key_that_later_starts_load() {
        let store = MemorySecretStore::new();
        let first = AgentKey::load_or_create(&store, "Claude").expect("made");
        assert!(store.get(&key_account("Claude")).expect("read").is_some());
        let again = AgentKey::load_or_create(&store, "Claude").expect("loaded");
        assert_eq!(first.fingerprint(), again.fingerprint());
        assert_eq!(first.public_key(), again.public_key());
    }

    #[test]
    fn each_agent_name_has_its_own_key() {
        let store = MemorySecretStore::new();
        let desktop = AgentKey::load_or_create(&store, "Claude Desktop").expect("made");
        let code = AgentKey::load_or_create(&store, "Claude Code").expect("made");
        assert_ne!(desktop.fingerprint(), code.fingerprint());
    }

    #[test]
    fn a_malformed_stored_key_is_an_error_not_a_new_key() {
        let store = MemorySecretStore::new();
        store.set(&key_account("Claude"), b"junk").expect("written");
        assert!(matches!(
            AgentKey::load_or_create(&store, "Claude"),
            Err(KeyError::Malformed)
        ));
        assert_eq!(
            store.get(&key_account("Claude")).expect("read").as_deref(),
            Some(b"junk".as_slice()),
            "the stored entry is left for the user to see"
        );
    }

    #[test]
    fn a_signed_challenge_verifies_and_nothing_else_does() {
        let key = AgentKey::generate().expect("made");
        let other = AgentKey::generate().expect("made");
        let nonce = new_challenge().expect("random");
        let signature = key.sign_challenge(&nonce).expect("signed");
        assert!(verify_challenge(&key.public_key(), &nonce, &signature));
        assert!(!verify_challenge(&other.public_key(), &nonce, &signature));
        let mut moved = nonce;
        moved[0] ^= 1;
        assert!(!verify_challenge(&key.public_key(), &moved, &signature));
        assert!(!verify_challenge(b"not a key", &nonce, &signature));
    }

    #[test]
    fn the_fingerprint_is_the_public_keys_sha256() {
        let key = AgentKey::generate().expect("made");
        assert_eq!(key.public_key().len(), 97);
        assert_eq!(key.fingerprint(), fingerprint_of(&key.public_key()));
    }

    #[test]
    fn debug_never_shows_the_private_key() {
        let key = AgentKey::generate().expect("made");
        let shown = format!("{key:?}");
        assert!(shown.starts_with("AgentKey { fingerprint"));
    }
}
