//! Which providers are set up, as the picker marks them and can list only their models (#1261). The
//! host reads it from its accounts and settings when the picker opens; no provider is asked.
use super::ModelPicker;
use nodecraft_catalog::Catalog;
use nodecraft_engine::provider_guide::Needs;
use std::collections::BTreeMap;

/// What each provider of the catalog still needs; empty where the host doesn't say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Setups(BTreeMap<String, Option<Needs>>);

impl Setups {
    /// Of every provider that has a model in `catalog`, by `needs`.
    pub fn of(catalog: &Catalog, needs: impl Fn(&str) -> Option<Needs>) -> Self {
        let mut all = BTreeMap::new();
        for model in catalog.card_models() {
            if !all.contains_key(&model.provider) {
                all.insert(model.provider.clone(), needs(&model.provider));
            }
        }
        Self(all)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn ready(&self, provider: &str) -> bool {
        self.0.get(provider).is_some_and(Option::is_none)
    }

    /// The mark beside a provider's name.
    pub(super) fn mark(&self, provider: &str) -> &'static str {
        match self.0.get(provider) {
            None => "",
            Some(None) => "Ready",
            Some(Some(Needs::Key)) => "No key yet",
            Some(Some(Needs::Server)) => "No server yet",
            Some(Some(Needs::Setup)) => "Not set up yet",
        }
    }
}

impl ModelPicker {
    /// Marks which providers are set up, and lists only the models of those if `ready_only`.
    pub fn with_setups(mut self, setups: Setups, ready_only: bool, catalog: &Catalog) -> Self {
        self.ready_only = ready_only && !setups.is_empty();
        self.setups = setups;
        self.refilter(catalog);
        self
    }

    /// Whether only models whose provider is set up are listed, for the host to remember.
    pub fn ready_only(&self) -> bool {
        self.ready_only
    }

    /// Lists what the note below the list says is left out: first what isn't set up, then also what
    /// doesn't fit.
    pub(super) fn show_more(&mut self, catalog: &Catalog) {
        if self.unready > 0 {
            self.ready_only = false;
            self.refilter(catalog);
        } else {
            self.set_selectable_only(false, catalog);
        }
        self.focus = true;
    }
}
