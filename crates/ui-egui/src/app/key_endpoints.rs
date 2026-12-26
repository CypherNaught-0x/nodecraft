//! The keys panel's custom endpoints (#962): the panel shows each provider's address and checks
//! a new one; the app saves it in settings (`[providers.base_urls]`, #960) and drops the adapters
//! and quotes that used the old one, so runs and `keys.test` follow at once.
use super::NodeCraftApp;
use crate::theme::Tokens;

impl NodeCraftApp {
    /// The API keys panel, with the endpoint rows where settings can be saved.
    pub(super) fn keys_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.keys.open {
            let settings = self.store.is_some().then(|| self.provider_settings());
            self.keys.sync_endpoints(settings.as_ref());
            let lists = self.model_lists.as_ref();
            let waiting = lists.is_some_and(super::model_lists::ListFetcher::is_waiting);
            let reading = lists.map(super::model_lists::ListFetcher::reading).unwrap_or_default();
            self.keys.sync_litellm(settings.as_ref().filter(|_| lists.is_some()), waiting, reading);
        }
        self.keys.waiting = self.waits_for_keys();
        let changes = self.keys.show(ctx, &mut self.session, &self.key_accounts, t);
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.take_litellm_change();
            self.take_named_change();
        }
        self.save_accounts(changes);
        #[cfg(not(target_arch = "wasm32"))]
        for change in self.keys.take_endpoint_changes() {
            let notice = self.save_endpoint(&change).err().map(|error| error.message);
            self.keys.endpoint_notice(notice);
        }
    }

    /// Changes where a provider is reached and writes the settings file now, so a check reads what was
    /// shown. Adapters and quotes at the old address go.
    #[cfg(not(target_arch = "wasm32"))]
    fn save_address(&mut self, change: impl FnOnce(&mut nodecraft_engine::settings::ProviderSettings)) -> Result<(), nodecraft_types::Error> {
        use nodecraft_types::{Error, ErrorKind};
        let Some(store) = &mut self.store else {
            return Err(Error::new(ErrorKind::Unsupported, "settings can't be saved here, so the address can't be changed"));
        };
        if store.is_read_only() {
            return Err(Error::new(ErrorKind::Unsupported, "the settings file is read-only, so the address can't be changed"));
        }
        store.update(|saved| change(&mut saved.providers));
        let written = store
            .flush()
            .map_err(|error| Error::new(ErrorKind::Internal, format!("the address is in use but couldn't be written to the settings file: {error}")));
        self.use_merged();
        let settings = self.provider_settings();
        nodecraft_engine::option_fetch::invalidate(&mut self.session);
        let changed = match &mut self.runs {
            Some(runs) => runs.settings_changed(&mut self.session, &settings),
            None => Ok(()),
        };
        // The file's failure says more: it is why a check now answers "unverifiable".
        written.and(changed)
    }

    /// Saves what the panel says of the LiteLLM server's address. Its models are read (or go) on the
    /// next frame, as after a change in another window. Called before the accounts of saved keys are
    /// dealt with, so that no run takes a new key to the address before.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn take_litellm_change(&mut self) {
        use crate::keys::LitellmChange;
        // A key refused at once leaves a second change: the address before is set again.
        for _ in 0..2 {
            let Some(change) = self.keys.take_litellm_change() else { return };
            let saved = match change {
                LitellmChange::Address(address) => self.save_address(|providers| providers.litellm_url = Some(address)),
                LitellmChange::Removed => self.save_address(|providers| providers.litellm_url = None),
                LitellmChange::Back(before) => self.put_litellm_back(before),
                LitellmChange::WithKey(address, key) => self.save_litellm_with_key(address, &key),
            };
            self.keys.litellm_notice(saved.err().map(|error| error.message));
        }
    }

    /// Clears the address, then has the key saved; the new address follows once the keychain has it. So
    /// neither the key before goes to the new server nor the new key to the server before, whatever
    /// fails and wherever NodeCraft stops.
    #[cfg(not(target_arch = "wasm32"))]
    fn save_litellm_with_key(&mut self, address: String, key: &nodecraft_engine::secrets::Secret) -> Result<(), nodecraft_types::Error> {
        let before = self.provider_settings().litellm_url.unwrap_or_default();
        if let Err(error) = self.save_address(|providers| providers.litellm_url = None) {
            let _ = self.save_address(|providers| providers.litellm_url = Some(before).filter(|url| !url.is_empty()));
            return Err(nodecraft_types::Error::new(error.kind, format!("nothing was saved: {}", error.message)));
        }
        let change = self.keys.save_litellm_key(&mut self.session, &self.key_accounts, address.clone(), before, key);
        if let Some(change) = change {
            // Answered at once: the address first, as when the answer comes later.
            let saved = self.save_address(|providers| providers.litellm_url = Some(address));
            let _ = self.keys.take_litellm_change();
            self.save_accounts(vec![change]);
            return saved;
        }
        Ok(())
    }

    /// The key for a new address wasn't saved: the address before is set again, unless another was
    /// set meanwhile.
    #[cfg(not(target_arch = "wasm32"))]
    fn put_litellm_back(&mut self, before: String) -> Result<(), nodecraft_types::Error> {
        if !before.is_empty() && self.provider_settings().litellm_url.is_none_or(|url| url.trim().is_empty()) {
            self.save_address(|providers| providers.litellm_url = Some(before))?;
        }
        Err(nodecraft_types::Error::new(nodecraft_types::ErrorKind::Unsupported, "the key couldn't be saved, so the address stays as it was"))
    }

    /// Saves what the panel says of a named key's entry, under the same rules as LiteLLM's address
    /// ([`Self::take_litellm_change`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn take_named_change(&mut self) {
        use crate::keys::NamedChange;
        // A key refused at once leaves a second change: the entry before is set again.
        for _ in 0..2 {
            let Some(change) = self.keys.take_named_change() else { return };
            let saved = match change {
                NamedChange::Put(entry) => self.put_named(entry),
                NamedChange::Back(before) => before.map_or(Ok(()), |entry| self.put_named(entry)).and_then(|()| {
                    Err(nodecraft_types::Error::new(nodecraft_types::ErrorKind::Unsupported, "the key couldn't be saved, so nothing was changed"))
                }),
                NamedChange::WithKey(entry, key) => self.save_named(entry, &key),
            };
            self.keys.named_notice(saved.err().map(|error| error.message));
        }
    }

    /// Sets `entry` in place of the one with its name.
    #[cfg(not(target_arch = "wasm32"))]
    fn put_named(&mut self, entry: nodecraft_engine::named_keys::NamedKey) -> Result<(), nodecraft_types::Error> {
        self.save_address(|providers| {
            match providers.keys.iter_mut().find(|key| key.provider == entry.provider && key.name == entry.name) {
                Some(there) => *there = entry,
                None => providers.keys.push(entry),
            };
        })
    }

    /// Takes a named key's entry out of settings; what it was.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn drop_named(&mut self, provider: &str, name: &str) -> (Option<nodecraft_engine::named_keys::NamedKey>, Result<(), nodecraft_types::Error>) {
        let before = nodecraft_engine::named_keys::named_key(&self.provider_settings(), provider, name).cloned();
        (before, self.save_address(|providers| providers.keys.retain(|key| key.provider != provider || key.name != name)))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn save_named(&mut self, entry: nodecraft_engine::named_keys::NamedKey, key: &nodecraft_engine::secrets::Secret) -> Result<(), nodecraft_types::Error> {
        let (before, dropped) = self.drop_named(&entry.provider, &entry.name);
        if let Err(error) = dropped {
            if let Some(before) = before {
                let _ = self.put_named(before);
            }
            return Err(nodecraft_types::Error::new(error.kind, format!("nothing was saved: {}", error.message)));
        }
        let change = self.keys.save_named_key(&mut self.session, &self.key_accounts, entry.clone(), before, key);
        if let Some(change) = change {
            // Answered at once: the entry first, as when the answer comes later.
            let saved = self.put_named(entry);
            let _ = self.keys.take_named_change();
            self.save_accounts(vec![change]);
            return saved;
        }
        Ok(())
    }

    /// Saves `change` in settings.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn save_endpoint(&mut self, change: &crate::keys::EndpointChange) -> Result<(), nodecraft_types::Error> {
        use nodecraft_types::{Error, ErrorKind};
        // Checked again here: the panel's check is the one the person sees, this one is the gate.
        let url = nodecraft_engine::custom_endpoints::check(change.url.as_deref())?;
        // A reset writes a blank entry, which means the provider's own API: settings keep keys
        // they don't know as written, so removing it could leave the old address in the file.
        self.save_address(|providers| {
            providers.base_urls.insert(change.provider.to_owned(), url.clone().unwrap_or_default().into());
        })?;
        let settings = self.provider_settings();
        // An entry spelled differently (`OpenAI`, `openai_images`) or a `[providers.base_urls]`
        // that isn't a table still refuses the provider's runs, and settings keep keys they
        // don't model, so only the file can be fixed.
        match nodecraft_engine::custom_endpoints::base_url(&settings, change.provider) {
            Ok(_) => Ok(()),
            Err(error) => Err(Error::new(
                ErrorKind::InvalidInput,
                format!("saved, but config.toml still has another entry for this provider: {} (under [providers.base_urls])", error.message),
            )),
        }
    }
}

#[cfg(test)]
#[path = "key_endpoints_tests.rs"]
mod tests;
