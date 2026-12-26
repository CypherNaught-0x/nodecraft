//! The API keys panel's endpoint rows (#962): for each provider that takes a custom base URL
//! (#960), the address its requests and key go to, which the person can set, change or reset
//! next to the key. Saving is the host's: the panel checks an address and hands it over.
use std::collections::BTreeMap;

use nodecraft_engine::custom_endpoints::{self, CustomEndpoint};
use nodecraft_engine::settings::ProviderSettings;

use crate::controls::{self, Field, Look, Size};
use crate::theme::Tokens;
use crate::type_roles::Role;

/// The longest address a field takes.
const MAX_URL_CHARS: usize = 2048;

/// The endpoints shown whatever is chosen or set.
const ALWAYS: [&str; 3] = ["openai", "anthropic", "openai-images"];

/// A base URL to save for `provider`: `None` resets it to the provider's own API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointChange {
    pub provider: &'static str,
    pub url: Option<String>,
}

/// What a provider's saved entry says.
#[derive(Debug, Clone, PartialEq, Eq)]
enum InUse {
    Default,
    Set(String),
    /// Set, but not text NodeCraft can use: its runs are refused until it is fixed or reset.
    Unusable,
}

#[derive(Default)]
pub(super) struct Endpoints {
    /// What settings say, by provider; `None` until the host has said (no settings here).
    in_use: Option<BTreeMap<&'static str, InUse>>,
    /// The fields being edited, by provider.
    edits: BTreeMap<&'static str, String>,
    changes: Vec<EndpointChange>,
    pub(super) notice: Option<String>,
}

impl Endpoints {
    /// Takes what settings say now. A field the person hasn't touched follows it.
    pub(super) fn sync(&mut self, settings: &ProviderSettings) {
        let in_use: BTreeMap<&'static str, InUse> = custom_endpoints::available()
            .map(|entry| {
                // As runs read it: a misspelled or unreadable entry refuses them, so it shows.
                let state = match custom_endpoints::base_url(settings, entry.provider) {
                    Ok(None) => InUse::Default,
                    Ok(Some(url)) => InUse::Set(url.as_str().to_owned()),
                    Err(_) => InUse::Unusable,
                };
                (entry.provider, state)
            })
            .collect();
        if self.in_use.as_ref() == Some(&in_use) {
            return;
        }
        for (provider, state) in &in_use {
            let before = self.in_use.as_ref().and_then(|seen| seen.get(provider));
            let field = self.edits.entry(provider).or_default();
            if before.is_none_or(|before| *field == shown(before)) {
                *field = shown(state);
            }
        }
        self.in_use = Some(in_use);
    }

    /// Forgets what was typed, when the panel closes.
    pub(super) fn forget(&mut self) {
        self.in_use = None;
        self.edits.clear();
        self.notice = None;
    }

    pub(super) fn take_changes(&mut self) -> Vec<EndpointChange> {
        std::mem::take(&mut self.changes)
    }

    /// Draws the rows; nothing when the host has given no settings. There are too many providers to
    /// list: those of `account`, chosen in the form above, come first, then the ones that have an
    /// address and the most used.
    pub(super) fn show(&mut self, ui: &mut egui::Ui, account: &str, t: &Tokens) {
        let Some(in_use) = self.in_use.clone() else { return };
        controls::section_head(ui, t, "Endpoints", "");
        super::explain(
            ui,
            t,
            "Send a provider's requests and its key to another server that speaks its API, such as vLLM or a gateway. \
             Choose any provider above to set its address here; blank means its own API. For a LiteLLM server, choose LiteLLM instead. \
             Test checks the key at the address in use.",
        );
        ui.add_space(t.space_xs);
        if let Some(why) = custom_endpoints::fixed(account) {
            super::explain(ui, t, why);
            ui.add_space(t.space_xs);
        }
        let of_account = |entry: &CustomEndpoint| nodecraft_engine::provider_setup::key_account(entry.provider) == Some(account);
        let state = |entry: &CustomEndpoint| in_use.get(entry.provider).cloned().unwrap_or(InUse::Default);
        let chosen = custom_endpoints::available().filter(|entry| of_account(entry));
        let others = custom_endpoints::available().filter(|entry| !of_account(entry) && (ALWAYS.contains(&entry.provider) || state(entry) != InUse::Default));
        for entry in chosen.chain(others) {
            self.row(ui, entry, &state(entry), t);
        }
        if let Some(notice) = &self.notice {
            crate::feedback::inline_error(ui, t, notice);
        }
    }

    /// An address to type, and under it the one in use with what can be done.
    fn row(&mut self, ui: &mut egui::Ui, entry: &'static CustomEndpoint, state: &InUse, t: &Tokens) {
        let account = nodecraft_engine::provider_setup::key_account(entry.provider).unwrap_or(entry.provider);
        let field = Field {
            label: entry.label,
            empty: Some(entry.default),
            limit: Some(MAX_URL_CHARS),
            id: Some(egui::Id::new(("nodecraft.keys.endpoint", entry.provider))),
            ..Default::default()
        };
        ui.spacing_mut().item_spacing.y = t.space_xs;
        let typed = {
            let address = self.edits.entry(entry.provider).or_default();
            field.text(ui, t, address);
            address.clone()
        };
        let (mut save, mut reset) = (false, false);
        let line = egui::vec2(ui.available_width(), t.card_row_height);
        ui.allocate_ui_with_layout(line, egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = t.space_xs;
            let button = |text| controls::button(text).size(Size::Card);
            save = button("Save address").show(ui, t).on_hover_text(format!("Save the address for {}", entry.label)).clicked();
            let own = format!("{} already uses its own API", entry.label);
            let why_not = (*state == InUse::Default).then_some(own.as_str());
            reset = button("Reset").look(Look::Quiet).enabled(why_not).show(ui, t).on_hover_text(format!("Use {}'s own API again", entry.label)).clicked();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let (text, color) = match state {
                    InUse::Default => (format!("{} (default)", entry.default), t.text_muted),
                    InUse::Set(url) => (url.clone(), t.text),
                    InUse::Unusable => ("Saved address can't be used".to_owned(), t.text),
                };
                if *state == InUse::Unusable {
                    ui.spacing_mut().item_spacing.x = t.space_xs;
                    controls::mark(ui, t, crate::icons::Icon::Error, t.danger, Role::Hint.line_height());
                }
                let shown = ui.add(egui::Label::new(Role::Hint.text(text, color)).truncate());
                if *state == InUse::Unusable {
                    shown.on_hover_text("Its runs are refused until you set or reset it here, or fix [providers.base_urls] in config.toml");
                } else {
                    shown.on_hover_text(format!("The address in use, with the {account} key"));
                }
            });
        });
        ui.add_space(t.space_s);
        if save {
            // Checked before anything is saved; the message never quotes the address.
            match custom_endpoints::check(Some(&typed)) {
                Ok(url) => {
                    self.notice = None;
                    if let Some(url) = &url {
                        self.edits.insert(entry.provider, url.clone());
                    }
                    self.changes.push(EndpointChange { provider: entry.provider, url });
                }
                Err(error) => self.notice = Some(format!("{}: {}", entry.label, error.message)),
            }
        }
        if reset {
            self.notice = None;
            self.edits.insert(entry.provider, String::new());
            self.changes.push(EndpointChange { provider: entry.provider, url: None });
        }
    }
}

/// What a field shows for a saved state: the address, or blank for the default.
fn shown(state: &InUse) -> String {
    match state {
        InUse::Set(url) => url.clone(),
        InUse::Default | InUse::Unusable => String::new(),
    }
}
