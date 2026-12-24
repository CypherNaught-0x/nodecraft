//! A key replaced while runs go on (#1264): what they send from then on goes out with the new one, as
//! a new run does. The adapter is built again on the provider thread, and until it is there nothing is
//! sent with it ([`Keyed`]); jobs that were sent before are followed all the same.
use super::{Board, For, PluginGrant, ProviderSettings, Runs, is_plugin};
use nodecraft_engine::Session;
use nodecraft_engine::provider_keys::{self, Keyed};
use nodecraft_engine::provider_setup::{Readiness, slot_adapter};
use nodecraft_providers::Provider;
use nodecraft_types::ErrorKind;
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

/// An adapter that was built, and what it was built from. Runs may hold it after it is forgotten.
struct Built {
    slot: String,
    settings: ProviderSettings,
    /// The grant a plugin's was built under.
    grant: Option<PluginGrant>,
    keys: Weak<Keyed>,
}

/// One to be built again, for change number `change` of its key.
struct Renewal {
    slot: String,
    settings: ProviderSettings,
    grant: Option<PluginGrant>,
    keys: Weak<Keyed>,
    change: u64,
}

#[derive(Default)]
pub(super) struct NewKeys {
    built: Vec<Built>,
    /// Still to be asked for: the provider thread takes only so many at once.
    unasked: Vec<Renewal>,
    asked: BTreeMap<u64, Renewal>,
    next: u64,
}

fn grant_of(plugins: &Board, slot: &str) -> Option<PluginGrant> {
    let board = plugins.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    board.provider(slot).map(|provider| PluginGrant::of(&provider.stamp))
}

impl Runs {
    /// `slot` was built with `settings`.
    pub(super) fn built(&mut self, slot: &str, settings: ProviderSettings) {
        let Some(keys) = self.setup.keys(slot) else { return };
        self.new_keys.built.retain(|built| built.keys.strong_count() > 0);
        self.new_keys.built.push(Built { slot: slot.to_owned(), settings, grant: grant_of(&self.plugins, slot), keys: Arc::downgrade(keys) });
    }

    /// Whether `built` has a key of one of `accounts`; `None` when it isn't known whose key changed.
    fn has_key_of(&self, built: &Built, accounts: Option<&[String]>) -> bool {
        let Some(accounts) = accounts else { return true };
        if is_plugin(&built.slot) {
            let board = self.plugins.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            // One whose grant is gone sends nothing any more, whatever its key.
            return board
                .provider(&built.slot)
                .filter(|provider| built.grant.as_ref() == Some(&PluginGrant::of(&provider.stamp)))
                .and_then(|provider| provider.key_account())
                .is_some_and(|own| accounts.contains(&own));
        }
        accounts.iter().any(|account| provider_keys::uses_account(&built.slot, &built.settings, account))
    }

    /// The keys of `accounts` were replaced or removed, or some key was (`None`): runs that go on get
    /// adapters with the keys that hold now.
    pub(in crate::app) fn keys_changed(&mut self, session: &mut Session, accounts: Option<&[String]>) {
        self.host.keys_replaced(session, accounts);
        let built = std::mem::take(&mut self.new_keys.built);
        for built in built {
            // Kept when a run holds it, or the setup does for one to come.
            let Some(keys) = built.keys.upgrade() else { continue };
            if self.has_key_of(&built, accounts) {
                let (slot, settings, grant) = (built.slot.clone(), built.settings.clone(), built.grant.clone());
                self.new_keys.unasked.push(Renewal { slot, settings, grant, keys: built.keys.clone(), change: keys.replaced() });
            }
            self.new_keys.built.push(built);
        }
        self.ask_for_keys();
    }

    /// Asks the provider thread for as many as it takes; once a frame while some are left.
    pub(super) fn ask_for_keys(&mut self) {
        for renewal in std::mem::take(&mut self.new_keys.unasked) {
            // Its runs ended meanwhile.
            let Some(keys) = renewal.keys.upgrade() else { continue };
            let id = self.new_keys.next;
            match self.maker.ask((For::Going(id), renewal.slot.clone(), renewal.settings.clone())) {
                Ok(()) => {
                    self.new_keys.next = id.wrapping_add(1);
                    self.new_keys.asked.insert(id, renewal);
                }
                Err(error) if error.kind == ErrorKind::Busy => self.new_keys.unasked.push(renewal),
                Err(error) => keys.renewed(renewal.change, Err(error.message)),
            }
        }
    }

    /// The provider thread's answer to the one asked for as `id`.
    pub(super) fn key_made(&mut self, id: u64, result: Result<Arc<dyn Provider>, Readiness>) {
        let Some(renewal) = self.new_keys.asked.remove(&id) else { return };
        let Some(keys) = renewal.keys.upgrade() else { return };
        let adapter = slot_adapter(&renewal.slot);
        let made = match result {
            // Never one built under another grant than its jobs were agreed to under.
            Ok(_) if is_plugin(&renewal.slot) && grant_of(&self.plugins, &renewal.slot) != renewal.grant => Err("its plugin changed while it ran".to_owned()),
            Ok(provider) if provider.id() == adapter => Ok(provider),
            Ok(_) => Err("the adapter reports a different id".to_owned()),
            Err(why) => Err(why.message(adapter).unwrap_or_default()),
        };
        keys.renewed(renewal.change, made);
    }
}
