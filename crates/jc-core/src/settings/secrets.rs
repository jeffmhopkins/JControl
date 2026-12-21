//! The per-pairing tag secret and the credential store that holds it.
//!
//! `jc-core` never calls an OS API, so the store is a trait: the binary hands in the one
//! backed by the OS credential store (Windows Credential Manager, the Secret Service on
//! Linux, or the login Keychain on macOS), and tests use [`MemorySecretStore`]. Secrets never go into the settings file, logs
//! or error messages (R-SEC-001).

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use jc_net::identity::FingerprintExt as _;

use super::Fingerprint;

/// The service name every JControl entry in the credential store is filed under.
pub const CREDENTIAL_SERVICE: &str = "jcontrol";

/// The secret two paired PCs share to make and recognise each other's hourly discovery tags:
/// `jc_proto`'s, the one type for it. Its `Debug` output never shows the bytes.
pub use jc_proto::{TAG_SECRET_LEN, TagSecret};

/// The credential store account that holds a pairing's tag secret.
#[must_use]
pub fn tag_secret_account(fingerprint: &Fingerprint) -> String {
    format!("pairing-tag:{}", fingerprint.hex())
}

/// A credential store failure. It never carries secret bytes.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SecretStoreError {
    /// The store can't be reached, such as no Secret Service running on Linux.
    #[error("the credential store is unavailable")]
    Unavailable(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The store refused or failed an operation on `account`.
    #[error("the credential store failed on account {account}")]
    Backend {
        /// The account, under [`CREDENTIAL_SERVICE`], the operation was on.
        account: String,
        /// The store's own error.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
}

/// A secret store: one secret per account, under [`CREDENTIAL_SERVICE`].
pub trait SecretStore {
    /// Reads the secret for `account`, or `None` when there is none.
    ///
    /// # Errors
    /// When the store can't be read.
    fn get(&self, account: &str) -> Result<Option<Vec<u8>>, SecretStoreError>;

    /// Writes the secret for `account`, replacing any earlier one.
    ///
    /// # Errors
    /// When the store can't be written.
    fn set(&self, account: &str, secret: &[u8]) -> Result<(), SecretStoreError>;

    /// Deletes the secret for `account`. Deleting one that isn't there succeeds.
    ///
    /// # Errors
    /// When the store can't be written.
    fn delete(&self, account: &str) -> Result<(), SecretStoreError>;
}

/// A secret store held in memory, for tests and for running without a credential store.
#[derive(Debug, Default)]
pub struct MemorySecretStore {
    entries: Mutex<HashMap<String, Vec<u8>>>,
}

impl MemorySecretStore {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// How many secrets the store holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Whether the store holds no secrets.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl SecretStore for MemorySecretStore {
    fn get(&self, account: &str) -> Result<Option<Vec<u8>>, SecretStoreError> {
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(entries.get(account).cloned())
    }

    fn set(&self, account: &str, secret: &[u8]) -> Result<(), SecretStoreError> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.insert(account.to_owned(), secret.to_vec());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), SecretStoreError> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.remove(account);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_names_the_pc_by_lowercase_hex() {
        let account = tag_secret_account(&Fingerprint([0xab; 32]));
        assert_eq!(account, format!("pairing-tag:{}", "ab".repeat(32)));
    }

    #[test]
    fn memory_store_round_trips_and_deletes() {
        let store = MemorySecretStore::new();
        assert_eq!(store.get("a").expect("reads"), None);
        store.set("a", b"one").expect("writes");
        store.set("a", b"two").expect("replaces");
        assert_eq!(store.get("a").expect("reads"), Some(b"two".to_vec()));
        store.delete("a").expect("deletes");
        store.delete("a").expect("deleting again succeeds");
        assert!(store.is_empty());
    }
}
