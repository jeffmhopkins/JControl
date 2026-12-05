//! [`RestoreToken`]: the RemoteDesktop portal's restore token, kept in the OS credential store
//! between runs so the portal asks the user once rather than at every start.
//!
//! The token lets whoever holds it restore a remote control session without the portal's
//! prompt, so it is a secret (R-SEC-001): it lives in the credential store the binary hands
//! in, under [`RESTORE_TOKEN_ACCOUNT`], and never in a file, a log or an error message.

use jc_core::{
    platform::PlatformError,
    settings::{SecretStore, SecretStoreError},
};

/// The credential store account that holds the token.
pub const RESTORE_TOKEN_ACCOUNT: &str = "remote-desktop-token";

/// The portal's restore token in a credential store: the Secret Service in the app, a
/// `MemorySecretStore` in tests.
#[derive(Clone, Copy)]
pub struct RestoreToken<'a> {
    store: &'a (dyn SecretStore + Sync),
}

impl std::fmt::Debug for RestoreToken<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RestoreToken")
    }
}

impl<'a> RestoreToken<'a> {
    /// The token kept in `store`.
    pub fn new(store: &'a (dyn SecretStore + Sync)) -> Self {
        Self { store }
    }

    /// The saved token, or `None` when there is none or it can't be read: the portal then
    /// asks again, which is the safe way to fail.
    #[must_use]
    pub fn load(&self) -> Option<String> {
        let bytes = self.store.get(RESTORE_TOKEN_ACCOUNT).ok()??;
        let token = String::from_utf8(bytes).ok()?;
        let token = token.trim();
        (!token.is_empty()).then(|| token.to_owned())
    }

    /// Saves `token` in place of any earlier one.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the store can't be written. The error never holds the token.
    pub fn save(&self, token: &str) -> Result<(), PlatformError> {
        self.store
            .set(RESTORE_TOKEN_ACCOUNT, token.as_bytes())
            .map_err(store_error("saving the remote desktop restore token"))
    }

    /// Forgets the token, so the portal asks again at the next start. Forgetting a token that
    /// isn't there succeeds.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the store can't be written.
    pub fn clear(&self) -> Result<(), PlatformError> {
        self.store
            .delete(RESTORE_TOKEN_ACCOUNT)
            .map_err(store_error("removing the remote desktop restore token"))
    }
}

/// The store's errors name the account and the store's failure, never the secret.
fn store_error(op: &'static str) -> impl Fn(SecretStoreError) -> PlatformError {
    move |error| PlatformError::Os {
        op,
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use jc_core::settings::MemorySecretStore;

    use super::*;

    #[test]
    fn a_saved_token_loads_back_from_the_credential_store() {
        let store = MemorySecretStore::new();
        let token = RestoreToken::new(&store);
        assert_eq!(token.load(), None);

        token.save("abc-123").expect("saves");
        assert_eq!(token.load().as_deref(), Some("abc-123"));
        assert_eq!(
            store.get(RESTORE_TOKEN_ACCOUNT).expect("reads"),
            Some(b"abc-123".to_vec())
        );

        token.save("def-456").expect("replaces");
        assert_eq!(token.load().as_deref(), Some("def-456"));
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn a_blank_or_garbled_entry_holds_no_token() {
        let store = MemorySecretStore::new();
        let token = RestoreToken::new(&store);
        store.set(RESTORE_TOKEN_ACCOUNT, b" \n").expect("writes");
        assert_eq!(token.load(), None);
        store
            .set(RESTORE_TOKEN_ACCOUNT, &[0xFF, 0xFE])
            .expect("writes");
        assert_eq!(token.load(), None);
    }

    #[test]
    fn clearing_forgets_the_token_and_is_fine_twice() {
        let store = MemorySecretStore::new();
        let token = RestoreToken::new(&store);
        token.save("abc").expect("saves");
        token.clear().expect("clears");
        assert_eq!(token.load(), None);
        token.clear().expect("nothing to clear");
    }
}
