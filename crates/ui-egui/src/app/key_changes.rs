//! Browser key-service writes answer synchronously, including requests outside the keys panel.
//! The host observes successful writes, and whose key it was, without copying or recording the secret.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nodecraft_engine::secrets::{Account, Secret, SecretError, SecretStore};

/// The accounts whose key was stored or removed and that nobody has dealt with yet.
#[derive(Default)]
pub(super) struct KeyChanges(Mutex<BTreeSet<String>>);

impl KeyChanges {
    fn accounts(&self) -> MutexGuard<'_, BTreeSet<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.accounts()).into_iter().collect()
    }

    /// Those of `accounts` were dealt with.
    pub(super) fn done(&self, accounts: &[String]) {
        self.accounts().retain(|account| !accounts.contains(account));
    }

    fn note(&self, account: &Account) {
        self.accounts().insert(account.as_str().to_owned());
    }
}

pub(super) struct ObservedStore {
    inner: Arc<dyn SecretStore>,
    changed: Arc<KeyChanges>,
}

impl ObservedStore {
    pub(super) fn new(inner: Arc<dyn SecretStore>, changed: Arc<KeyChanges>) -> Self {
        Self { inner, changed }
    }
}

impl SecretStore for ObservedStore {
    fn get(&self, account: &Account) -> Result<Option<Secret>, SecretError> {
        self.inner.get(account)
    }

    fn set(&self, account: &Account, secret: &Secret) -> Result<(), SecretError> {
        self.inner.set(account, secret)?;
        self.changed.note(account);
        Ok(())
    }

    fn delete(&self, account: &Account) -> Result<bool, SecretError> {
        let removed = self.inner.delete(account)?;
        self.changed.note(account);
        Ok(removed)
    }
}
