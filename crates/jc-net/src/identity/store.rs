//! Where this PC's identity is kept: the OS credential store (R-SEC-001).
//!
//! Windows and macOS use `keyring-core`, with its Windows store and its Apple store's login
//! Keychain (ADR-0023). Linux talks to the Secret Service with
//! `secret-service` 6 directly: `keyring`'s own Linux store still pulls in `zbus` 5, whose
//! `zvariant` and `zbus_names` are unmaintained (RUSTSEC-2026-0370 and siblings), while
//! `secret-service` 6 is on `zbus` 6. Both keep the same service and user, so moving Linux back
//! to `keyring` once its store moves to `zbus` 6 finds the same entry.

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

/// A description of a credential store error that leaves out anything it carries.
#[cfg(all(
    any(windows, target_os = "linux", target_os = "macos"),
    feature = "os-store"
))]
fn describe(err: &impl std::fmt::Display) -> StoreError {
    StoreError::new(err.to_string())
}

/// The OS credential store: Windows Credential Manager, the login Keychain on macOS, or the
/// Secret Service on Linux.
///
/// Each keeps the entry under the service [`SERVICE`] and the user [`IDENTITY_USER`] (on Linux,
/// the `service` and `username` attributes `keyring` uses, so either can find it).
#[derive(Debug, Clone, Copy, Default)]
pub struct OsKeyStore;

impl KeyStore for OsKeyStore {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, StoreError> {
        os::load()
    }

    fn save(&self, secret: &[u8]) -> Result<(), StoreError> {
        os::save(secret)
    }
}

#[cfg(all(any(windows, target_os = "macos"), feature = "os-store"))]
mod os {
    //! Windows Credential Manager, or the macOS login Keychain, through `keyring-core`.

    use std::sync::Arc;

    use keyring_core::{CredentialStore, Entry, Error};
    use zeroize::Zeroizing;

    use super::{IDENTITY_USER, SERVICE, StoreError, describe};

    /// Credential Manager, the user's own store.
    #[cfg(windows)]
    fn store() -> keyring_core::Result<Arc<CredentialStore>> {
        Ok(windows_native_keyring_store::Store::new()?)
    }

    /// The login Keychain (the store's `User` domain), as ADR-0023 says. Its generic password
    /// item has `SERVICE` as its service and `IDENTITY_USER` as its account. macOS lets the
    /// app that wrote it read it back without a prompt while the app's signature stays the
    /// same.
    #[cfg(target_os = "macos")]
    fn store() -> keyring_core::Result<Arc<CredentialStore>> {
        Ok(apple_native_keyring_store::keychain::Store::new()?)
    }

    fn entry() -> Result<Entry, StoreError> {
        let store = store().map_err(|e| from_keyring(&e))?;
        Entry::new_in_store(&store, SERVICE, IDENTITY_USER).map_err(|e| from_keyring(&e))
    }

    /// `BadEncoding` and `BadDataFormat` carry the stored bytes: never copy them out.
    fn from_keyring(err: &Error) -> StoreError {
        match err {
            Error::BadEncoding(_) | Error::BadDataFormat(..) => {
                StoreError::new("the stored secret is malformed")
            }
            Error::Ambiguous(_) => StoreError::new("more than one entry matches"),
            other => describe(other),
        }
    }

    pub(super) fn load() -> Result<Option<Zeroizing<Vec<u8>>>, StoreError> {
        match entry()?.get_secret() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(Error::NoEntry) => Ok(None),
            Err(err) => Err(from_keyring(&err)),
        }
    }

    pub(super) fn save(secret: &[u8]) -> Result<(), StoreError> {
        entry()?.set_secret(secret).map_err(|e| from_keyring(&e))
    }
}

#[cfg(all(target_os = "linux", feature = "os-store"))]
mod os {
    //! The freedesktop Secret Service (GNOME Keyring, KWallet), over D-Bus.

    use std::collections::HashMap;

    use secret_service::EncryptionType;
    use secret_service::blocking::SecretService;
    use zeroize::Zeroizing;

    use super::{IDENTITY_USER, SERVICE, StoreError, describe};

    /// The label the Secret Service's own UI shows for the entry.
    const LABEL: &str = "JControl PC identity";

    fn attributes() -> HashMap<&'static str, &'static str> {
        HashMap::from([("service", SERVICE), ("username", IDENTITY_USER)])
    }

    fn connect() -> Result<SecretService<'static>, StoreError> {
        // Dh: the secret crosses D-Bus encrypted, not in the clear.
        SecretService::connect(EncryptionType::Dh).map_err(|e| describe(&e))
    }

    pub(super) fn load() -> Result<Option<Zeroizing<Vec<u8>>>, StoreError> {
        let ss = connect()?;
        let found = ss.search_items(attributes()).map_err(|e| describe(&e))?;
        let item = if let Some(item) = found.unlocked.first() {
            item
        } else if let Some(item) = found.locked.first() {
            ss.unlock_all(&[item]).map_err(|e| describe(&e))?;
            item
        } else {
            return Ok(None);
        };
        let secret = item.get_secret().map_err(|e| describe(&e))?;
        Ok(Some(Zeroizing::new(secret)))
    }

    pub(super) fn save(secret: &[u8]) -> Result<(), StoreError> {
        let ss = connect()?;
        let collection = ss.get_default_collection().map_err(|e| describe(&e))?;
        collection.ensure_unlocked().map_err(|e| describe(&e))?;
        collection
            .create_item(
                LABEL,
                attributes(),
                secret,
                true,
                "application/octet-stream",
            )
            .map_err(|e| describe(&e))?;
        Ok(())
    }
}

#[cfg(not(all(
    any(windows, target_os = "linux", target_os = "macos"),
    feature = "os-store"
)))]
mod os {
    //! JControl supports Windows, Linux and macOS only, and a build without the `os-store`
    //! feature (the headless `jcontrol mcp --remote`) uses no credential store.

    use zeroize::Zeroizing;

    use super::StoreError;

    fn unsupported() -> StoreError {
        StoreError::new("this OS or build has no credential store JControl supports")
    }

    pub(super) fn load() -> Result<Option<Zeroizing<Vec<u8>>>, StoreError> {
        Err(unsupported())
    }

    pub(super) fn save(_: &[u8]) -> Result<(), StoreError> {
        Err(unsupported())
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
    fn memory_store_debug_hides_the_secret() {
        let store = MemoryKeyStore::new();
        store.save(b"top-secret").unwrap();
        assert!(!format!("{store:?}").contains("top-secret"));
    }
}
