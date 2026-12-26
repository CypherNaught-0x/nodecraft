//! The "API key" submenu of a card whose model's provider has several keys (#1272).
use super::NodeCraftApp;
use crate::{controls::MenuRow, icons::Icon, stock::StockUi as _, theme::Tokens};
use nodecraft_engine::generation_catalog::GenerationCatalog;
use nodecraft_engine::named_keys::{self, NamedKey};
use nodecraft_engine::settings::ProviderSettings;
use nodecraft_types::Error;
use serde_json::json;

/// The named keys a card menu offers.
pub(super) struct KeyChoices(Vec<NamedKey>);

impl KeyChoices {
    pub(super) fn of(settings: &ProviderSettings) -> Self {
        Self(named_keys::named_keys(settings).into_iter().cloned().collect())
    }
}

/// Returns the choice clicked: a key's name, or `None` for the provider's own. A key that this computer
/// doesn't have is shown as the card's, since the card isn't run on another.
pub(super) fn card_menu(
    ui: &mut egui::Ui,
    node: &nodecraft_graph::Node,
    catalog: Option<&GenerationCatalog>,
    choices: &KeyChoices,
    t: &Tokens,
) -> Option<Option<String>> {
    let account = named_keys::account_of_card(catalog?, node)?;
    let mut names: Vec<&str> = choices.0.iter().filter(|key| key.provider == account).map(|key| key.name.as_str()).collect();
    let picked = named_keys::asked_of(account, node);
    let gone = picked.as_deref().filter(|name| !names.contains(name));
    names.extend(gone);
    if names.is_empty() {
        return None;
    }
    let mut chosen = None;
    ui.submenu(Icon::Lock, "API key", t.file_menu_width, |ui| {
        let row = |name, chosen| MenuRow { name, chosen: Some(chosen), ..Default::default() };
        if row("Main key", picked.is_none()).show(ui, t).on_hover_text("Run on the provider's own key").clicked() {
            chosen = Some(None);
        }
        for name in &names {
            let shown = row(name, picked.as_deref() == Some(*name)).show(ui, t);
            let shown = if gone == Some(*name) { shown.on_hover_text("This computer has no key with this name; add it in API keys") } else { shown };
            if shown.clicked() {
                chosen = Some(Some((*name).to_owned()));
            }
        }
        if chosen.is_some() {
            ui.close();
        }
    });
    chosen
}

impl NodeCraftApp {
    /// Runs the card `id` on its provider's key called `key`, or on the provider's own with `None`.
    pub(super) fn use_provider_key(&mut self, id: nodecraft_types::NodeId, key: Option<String>) -> Result<(), Error> {
        self.session.dispatch("provider.key.use", &json!({"canvas": self.canvas, "id": id, "key": key})).map(|_| ())
    }
}

#[cfg(test)]
#[path = "named_keys_tests.rs"]
mod tests;
