//! Where this PC's identity is kept: the OS credential store (R-SEC-001).

use std::sync::Mutex;

use zeroize::Zeroizing;

/// The credential store's service name for JControl's entries.
pub const SERVICE: &str = "JControl";

/// The credential store's user name for this PC's identity entry.
pub const IDENTITY_USER: &str = "pc-identity";

/// A credential store that holds one secret: this PC's encoded identity.
///
/// [`OsKeyStore`] is the real one. [`MemoryKeyStore`] keeps the secret in memory, for tests.
pub trait KeyStore {
    /// The stored secret, or `None` if nothing is stored yet.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if the store can't be read.
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, StoreError>;

    /// Stores the secret, replacing any earlier one.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if the store can't be written.
    fn save(&self, secret: &[u8]) -> Result<(), StoreError>;
}

/// The credential store couldn't be read or written.
///
/// It carries the store's own description of what failed, and never the secret's bytes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the OS credential store failed: {reason}")]
pub struct StoreError {
    reason: String,
}

impl StoreError {
    /// An error with the given description, which must not contain any secret.
    #[must_use]
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

impl From<keyring::Error> for StoreError {
    fn from(err: keyring::Error) -> Self {
        // `BadEncoding` and `BadDataFormat` carry the stored bytes: never copy them out.
        let reason = match err {
            keyring::Error::BadEncoding(_) | keyring::Error::BadDataFormat(..) => {
                "the stored secret is malformed".to_owned()
            }
            keyring::Error::Ambiguous(_) => "more than one entry matches".to_owned(),
            other => other.to_string(),
        };
        Self { reason }
    }
}

/// The OS credential store: Windows Credential Manager, or the Secret Service on Linux.
#[derive(Debug, Clone, Copy, Default)]
pub struct OsKeyStore;

impl OsKeyStore {
    fn entry() -> Result<keyring::Entry, StoreError> {
        Ok(keyring::Entry::new(SERVICE, IDENTITY_USER)?)
    }
}

impl KeyStore for OsKeyStore {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, StoreError> {
        match Self::entry()?.get_secret() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    fn save(&self, secret: &[u8]) -> Result<(), StoreError> {
        Ok(Self::entry()?.set_secret(secret)?)
    }
}

/// A store that keeps the secret in memory only, for tests.
#[derive(Default)]
pub struct MemoryKeyStore {
    secret: Mutex<Option<Zeroizing<Vec<u8>>>>,
}

impl MemoryKeyStore {
    /// An empty store, as on first run.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Option<Zeroizing<Vec<u8>>>>, StoreError> {
        self.secret
            .lock()
            .map_err(|_| StoreError::new("the in-memory store's lock is poisoned"))
    }
}

impl std::fmt::Debug for MemoryKeyStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryKeyStore").finish_non_exhaustive()
    }
}

impl KeyStore for MemoryKeyStore {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, StoreError> {
        Ok(self.lock()?.clone())
    }

    fn save(&self, secret: &[u8]) -> Result<(), StoreError> {
        *self.lock()? = Some(Zeroizing::new(secret.to_vec()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_starts_empty_and_keeps_the_last_save() {
        let store = MemoryKeyStore::new();
        assert_eq!(store.load().unwrap(), None);
        store.save(b"one").unwrap();
        store.save(b"two").unwrap();
        assert_eq!(
            store.load().unwrap().as_deref().map(Vec::as_slice),
            Some(&b"two"[..])
        );
    }

    #[test]
    fn keyring_errors_never_carry_the_secret() {
        let secret = b"top-secret-bytes".to_vec();
        let err = StoreError::from(keyring::Error::BadEncoding(secret));
        assert!(!format!("{err} {err:?}").contains("top-secret"));
        assert!(!format!("{err:?}").contains("116, 111, 112"));
    }

    #[test]
    fn memory_store_debug_hides_the_secret() {
        let store = MemoryKeyStore::new();
        store.save(b"top-secret").unwrap();
        assert!(!format!("{store:?}").contains("top-secret"));
    }
}
