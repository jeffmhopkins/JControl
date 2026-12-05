//! The pairings' secrets in the freedesktop Secret Service (GNOME Keyring, KWallet), the
//! Linux side of `jc-core`'s [`SecretStore`] (R-SEC-001).
//!
//! It uses `secret-service` 6 directly rather than `keyring`, for the reason jc-net's identity
//! store gives (issue #24), and files each entry under the `service` and `username`
//! attributes `keyring` writes, so a later move to `keyring` finds the same entries.

use std::collections::HashMap;

use jc_core::settings::{CREDENTIAL_SERVICE, SecretStore, SecretStoreError};
use secret_service::EncryptionType;
use secret_service::blocking::{Item, SecretService};

/// The Secret Service: one item per account, under [`CREDENTIAL_SERVICE`].
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SecretServiceStore;

/// The attributes that find `account`'s item.
fn attributes(account: &str) -> HashMap<&str, &str> {
    HashMap::from([("service", CREDENTIAL_SERVICE), ("username", account)])
}

/// The label the keyring's own UI shows for `account`'s item.
fn label(account: &str) -> String {
    format!("JControl {account}")
}

/// A Secret Service error, which carries D-Bus error text and never the secret.
fn backend(account: &str, err: secret_service::Error) -> SecretStoreError {
    SecretStoreError::Backend {
        account: account.to_owned(),
        source: Box::new(err),
    }
}

fn connect() -> Result<SecretService<'static>, SecretStoreError> {
    // Dh: the secret crosses D-Bus encrypted, not in the clear.
    SecretService::connect(EncryptionType::Dh)
        .map_err(|e| SecretStoreError::Unavailable(Box::new(e)))
}

/// Every item for `account`, unlocked; the keyring may ask the user to unlock it.
fn find<'a>(ss: &'a SecretService<'a>, account: &str) -> Result<Vec<Item<'a>>, SecretStoreError> {
    let found = ss
        .search_items(attributes(account))
        .map_err(|e| backend(account, e))?;
    if !found.locked.is_empty() {
        let locked: Vec<&Item<'_>> = found.locked.iter().collect();
        ss.unlock_all(&locked).map_err(|e| backend(account, e))?;
    }
    Ok(found.unlocked.into_iter().chain(found.locked).collect())
}

impl SecretStore for SecretServiceStore {
    fn get(&self, account: &str) -> Result<Option<Vec<u8>>, SecretStoreError> {
        let ss = connect()?;
        match find(&ss, account)?.first() {
            Some(item) => item.get_secret().map(Some).map_err(|e| backend(account, e)),
            None => Ok(None),
        }
    }

    fn set(&self, account: &str, secret: &[u8]) -> Result<(), SecretStoreError> {
        let ss = connect()?;
        let collection = ss
            .get_default_collection()
            .map_err(|e| backend(account, e))?;
        collection
            .ensure_unlocked()
            .map_err(|e| backend(account, e))?;
        // `replace`: an item with the same attributes is overwritten, not duplicated.
        collection
            .create_item(
                &label(account),
                attributes(account),
                secret,
                true,
                "application/octet-stream",
            )
            .map_err(|e| backend(account, e))?;
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), SecretStoreError> {
        let ss = connect()?;
        for item in find(&ss, account)? {
            item.delete().map_err(|e| backend(account, e))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    //! The store itself needs a running Secret Service, which CI doesn't have; the M5 hardware
    //! run covers it. These check what it files entries under.

    use super::*;

    #[test]
    fn entries_are_filed_as_keyring_files_them() {
        let attrs = attributes("pairing-tag:5B20E7D1");
        assert_eq!(attrs.get("service"), Some(&"jcontrol"));
        assert_eq!(attrs.get("username"), Some(&"pairing-tag:5B20E7D1"));
        assert_eq!(attrs.len(), 2);
        assert_eq!(
            label("pairing-tag:5B20E7D1"),
            "JControl pairing-tag:5B20E7D1"
        );
    }

    #[test]
    fn errors_name_the_account_only() {
        let err = backend("pairing-tag:AB", secret_service::Error::NoResult);
        assert_eq!(
            err.to_string(),
            "the credential store failed on account pairing-tag:AB"
        );
    }
}
