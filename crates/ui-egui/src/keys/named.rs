//! Several keys for one provider in the API keys panel (#1272): a key given a name is kept beside the
//! provider's own, with an address of its own if it needs one. The panel checks what was typed; saving
//! it in settings is the host's.
use nodecraft_engine::named_keys::{self, MAX_KEY_NAME, MAX_NAMED_KEYS, NamedKey};
use nodecraft_engine::provider_names::provider_name;
use nodecraft_engine::secrets::Secret;
use nodecraft_engine::settings::ProviderSettings;

use crate::controls::{self, Field};
use crate::icons::Icon;
use crate::theme::Tokens;

const MAX_URL_CHARS: usize = 2048;

/// What to do with a named key's entry in settings.
#[derive(Debug, Clone)]
pub enum NamedChange {
    Put(NamedKey),
    /// The entry and the key that belongs to it: there is no entry while the key is on its way, so that
    /// no key is sent to another's address ([`super::KeysPanel::save_named_key`]).
    WithKey(NamedKey, Secret),
    /// The key couldn't be saved: the entry before is set again, if there was one.
    Back(Option<NamedKey>),
}

/// An entry that waits for its key to be in the keychain.
struct Parked {
    entry: NamedKey,
    before: Option<NamedKey>,
    seq: u64,
}

#[derive(Default)]
pub(super) struct Named {
    /// The entries in settings; `None` until the host has said (no settings here).
    saved: Option<Vec<NamedKey>>,
    pub(super) name: String,
    url: String,
    /// The entry whose address the field shows.
    shown: Option<NamedKey>,
    change: Option<NamedChange>,
    parked: Option<Parked>,
    pub(super) notice: Option<String>,
}

impl Named {
    pub(super) fn sync(&mut self, settings: Option<&ProviderSettings>) {
        match settings {
            Some(settings) => self.saved = Some(named_keys::named_keys(settings).into_iter().cloned().collect()),
            None => self.saved = None,
        }
    }

    /// Forgets what was typed.
    pub(super) fn forget(&mut self) {
        *self = Self { saved: self.saved.take(), change: self.change.take(), parked: self.parked.take(), ..Self::default() };
    }

    pub(super) fn take_change(&mut self) -> Option<NamedChange> {
        self.change.take()
    }

    pub(super) fn park(&mut self, entry: NamedKey, before: Option<NamedKey>, seq: u64) {
        self.parked = Some(Parked { entry, before, seq });
    }

    /// Whether an entry for `account`'s provider waits for its key.
    pub(super) fn waits_for(&self, account: &str) -> bool {
        self.parked.as_ref().is_some_and(|parked| parked.entry.provider == account)
    }

    /// The address typed.
    pub(super) fn url(&self) -> &str {
        self.url.trim()
    }

    /// Request `seq` was answered: an entry that waited for it is used if its key was `saved`.
    pub(super) fn answered(&mut self, seq: u64, saved: bool) {
        if let Some(parked) = self.parked.take_if(|parked| parked.seq == seq) {
            self.change = Some(if saved { NamedChange::Put(parked.entry) } else { NamedChange::Back(parked.before) });
        }
    }

    /// Whether keys of `account` can be named here.
    fn offers(&self, account: &str) -> bool {
        self.saved.is_some() && named_keys::takes_names(account)
    }

    /// The name typed for a key of `account`, if it is to have one.
    pub(super) fn typed(&self, account: &str) -> Option<&str> {
        Some(self.name.trim()).filter(|name| !name.is_empty() && self.offers(account))
    }

    fn entry(&self, account: &str, name: &str) -> Option<&NamedKey> {
        self.saved.iter().flatten().find(|key| key.provider == account && key.name == name)
    }

    /// The address of the named key kept under `account`.
    pub(super) fn address_of(&self, account: &str) -> Option<&str> {
        let (own, name) = named_keys::split_account(account)?;
        self.entry(own, name)?.url.as_deref()
    }

    /// Why nothing can be saved, given whether a key is typed.
    pub(super) fn refuses(&self, account: &str, key: bool) -> Option<&'static str> {
        let known = self.entry(account, self.name.trim());
        if self.parked.is_some() {
            Some("Waiting for the keychain to save the key before")
        } else if key {
            None
        } else if known.is_none() {
            Some("Paste a key first")
        } else if known.and_then(|key| key.url.as_deref()).unwrap_or_default() == self.url.trim() {
            Some("Change the address or paste a key first")
        } else {
            None
        }
    }

    /// Hands the entry typed for `account` over to be saved, with `key` if one was typed; `false`, with
    /// the reason shown, when it can't be.
    pub(super) fn save(&mut self, account: &str, key: Option<Secret>) -> bool {
        let name = self.name.trim().to_owned();
        let full = || format!("NodeCraft keeps at most {MAX_NAMED_KEYS} named keys. Remove one you no longer use, then save again.");
        let checked = named_keys::check_name(&name).map_err(str::to_owned).and_then(|()| {
            if self.entry(account, &name).is_none() && self.saved.as_ref().is_some_and(|saved| saved.len() >= MAX_NAMED_KEYS) {
                return Err(full());
            }
            named_keys::check_address(account, &self.url).map_err(|error| error.message)
        });
        match checked {
            Ok(url) => {
                let entry = NamedKey { provider: account.to_owned(), name, url };
                self.change = Some(match key {
                    Some(key) => NamedChange::WithKey(entry, key),
                    None => NamedChange::Put(entry),
                });
                self.notice = None;
                true
            }
            Err(why) => {
                self.notice = Some(why);
                false
            }
        }
    }

    /// The name of the key, and for one that has a name, its address.
    pub(super) fn fields(&mut self, ui: &mut egui::Ui, account: &str, t: &Tokens) {
        if !self.offers(account) {
            return;
        }
        let provider = provider_name(account);
        let hint = format!("Leave blank for your main {provider} key. A key with a name is kept beside it, and a card picks it in its menu.");
        Field {
            label: "Key name",
            hint: Some(&hint),
            empty: Some("e.g. studio"),
            limit: Some(MAX_KEY_NAME),
            id: Some(egui::Id::new("nodecraft.keys.name")),
            ..Default::default()
        }
        .text(ui, t, &mut self.name);
        // The address of an entry that is there is shown, so that a new key for it doesn't go elsewhere.
        let known = self.entry(account, self.name.trim()).cloned();
        if known != self.shown {
            let untouched = self.url.trim() == self.shown.as_ref().and_then(|key| key.url.as_deref()).unwrap_or_default();
            if known.is_some() || untouched {
                self.url = known.as_ref().and_then(|key| key.url.clone()).unwrap_or_default();
            }
            self.shown = known;
        }
        if self.typed(account).is_none() {
            return;
        }
        if named_keys::takes_address(account) {
            let hint = match account {
                "litellm" | "azure-openai" => format!("Where this key is sent. Blank for the address of your main {provider} key."),
                _ => format!("Where this key is sent. Blank for {provider}'s own API."),
            };
            Field {
                label: "Key address",
                hint: Some(&hint),
                empty: Some("https://gateway.example.com/v1"),
                limit: Some(MAX_URL_CHARS),
                id: Some(egui::Id::new("nodecraft.keys.name.address")),
                ..Default::default()
            }
            .text(ui, t, &mut self.url);
        }
        if self.parked.is_some() {
            controls::standing(ui, t, Icon::Clock, t.text_muted, "Used once the keychain has saved the key");
        }
        if let Some(notice) = &self.notice {
            crate::feedback::inline_error(ui, t, notice);
        }
    }
}
