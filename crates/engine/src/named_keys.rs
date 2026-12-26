//! Several keys for one provider (#1272): each has a name, its own place in the keychain and, if it
//! needs one, its own address. A card's model runs on the provider's own key unless
//! `provider.key.use` names another for it.
//!
//! Names and addresses are settings (`[[providers.keys]]`), keys are in the keychain under
//! `<provider's account>:key:<name>`. An adapter with a named key is kept under
//! `<adapter>@<name>` and runs as its own provider instance, as each ComfyUI server does (#864): it
//! is built from settings in which the provider has that address alone and from a keychain in which
//! it has that key alone, so no adapter knows of names, and a key goes nowhere but to its own address.
//! LiteLLM and Azure OpenAI have no API of their own: there a key without an address goes to the main one's.
use crate::commands::{CommandSpec, Context, Effect, invalid, params};
use crate::custom_endpoints::{self, BaseUrlEntry};
use crate::provider_setup::{comfy_slot_server, key_account};
use crate::secrets::{Account, Secret, SecretError, SecretStore};
use crate::settings::ProviderSettings;
use nodecraft_graph::{Change, Changeset, Node};
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId, ProviderInstanceId, Value};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::borrow::Cow;
use std::collections::BTreeSet;

/// The most named keys used; later entries are ignored.
pub const MAX_NAMED_KEYS: usize = 32;
/// The longest name, in characters.
pub const MAX_KEY_NAME: usize = 32;
pub use nodecraft_nodes::generation::KEY_CONFIG;

/// A key beside a provider's own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NamedKey {
    /// The keychain account of the provider's own key, such as `openai`.
    pub provider: String,
    pub name: String,
    /// Where its requests go; without one, the provider's own API, or for LiteLLM and Azure OpenAI,
    /// which have none, the address set for them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Whether the provider of keychain `account` can have several keys.
pub fn takes_names(account: &str) -> bool {
    matches!(account, "litellm" | "azure-openai" | "google-cloud")
        || custom_endpoints::PROVIDERS.iter().any(|entry| key_account(entry.provider) == Some(account))
}

/// Whether a key of `account` can have an address of its own.
pub fn takes_address(account: &str) -> bool {
    takes_names(account) && account != "google-cloud"
}

/// Why `name` can't name a key, or `Ok` when it can. It is part of a keychain entry's name.
pub fn check_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("the key needs a name");
    }
    if name.len() > MAX_KEY_NAME || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_') {
        return Err("a key's name is up to 32 lowercase letters, digits, - and _");
    }
    Ok(())
}

/// Checks an address for a key of `account`: `None` for blank. The message never quotes it.
pub fn check_address(account: &str, url: &str) -> Result<Option<String>, Error> {
    match account {
        "litellm" => crate::model_catalogs::server_root(url),
        _ => custom_endpoints::check(Some(url)),
    }
}

/// The keychain account of the key called `name` for the provider of `account`.
pub fn account_of(account: &str, name: &str) -> String {
    format!("{account}:key:{name}")
}

/// The provider's own account and the name in a named key's `account`.
pub fn split_account(account: &str) -> Option<(&str, &str)> {
    account.split_once(":key:").filter(|(own, name)| takes_names(own) && check_name(name).is_ok())
}

/// Reads `[[providers.keys]]` leniently: an entry that can't be read is left out rather than
/// resetting `[providers]`. A card that names it is refused, never run on another key.
pub(crate) fn lenient<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<NamedKey>, D::Error> {
    let read = <serde_json::Value as Deserialize>::deserialize(deserializer)?;
    let serde_json::Value::Array(entries) = read else { return Ok(Vec::new()) };
    Ok(entries.into_iter().take(MAX_NAMED_KEYS).filter_map(|entry| serde_json::from_value(entry).ok()).collect())
}

/// The named keys to use, in order: each with a provider that takes them and a good name; one named
/// twice keeps its first entry.
pub fn named_keys(settings: &ProviderSettings) -> Vec<&NamedKey> {
    let mut seen = BTreeSet::new();
    let good = settings.keys.iter().filter(|key| takes_names(&key.provider) && check_name(&key.name).is_ok());
    good.filter(|key| seen.insert((key.provider.as_str(), key.name.as_str()))).take(MAX_NAMED_KEYS).collect()
}

/// The key of `account` called `name`.
pub fn named_key<'a>(settings: &'a ProviderSettings, account: &str, name: &str) -> Option<&'a NamedKey> {
    named_keys(settings).into_iter().find(|key| key.provider == account && key.name == name)
}

/// The adapter and the key's name in a setup key such as `openai@studio`; `None` for any other.
pub fn split_slot(slot: &str) -> Option<(&str, &str)> {
    if comfy_slot_server(slot).is_some() {
        return None;
    }
    slot.split_once('@').filter(|(adapter, _)| key_account(adapter).is_some())
}

/// The setup key of `adapter` with the key called `name`.
pub fn slot(adapter: &str, name: &str) -> String {
    format!("{adapter}@{name}")
}

/// The name of the key `node` asks for, when its model runs on `adapter`. One that isn't in settings
/// is named all the same: the card is refused rather than run on another account.
pub fn asked(adapter: &str, node: &Node) -> Option<String> {
    asked_of(key_account(adapter)?, node)
}

/// The same for the provider whose own key is in keychain account `own`.
pub fn asked_of(own: &str, node: &Node) -> Option<String> {
    match node.config.get(KEY_CONFIG) {
        Some(Value::Text(key)) => key.split_once(':').filter(|(account, _)| *account == own).map(|(_, name)| name.to_owned()),
        _ => None,
    }
}

/// The provider instance that jobs with the key called `name` run as: a lane of its own, and a job
/// restored after a restart goes back to the account it was sent to.
pub fn instance(account: &str, name: &str) -> Option<ProviderInstanceId> {
    let mut hash = blake3::Hasher::new();
    hash.update(b"nodecraft.provider.key\0").update(account.as_bytes()).update(b"\0").update(name.as_bytes());
    hash.finalize().as_bytes().first_chunk::<16>().map(|bytes| ProviderInstanceId::from_bytes(*bytes))
}

/// The instance an adapter in `slot` runs as, when it has a named key.
pub fn slot_instance(slot: &str) -> Option<ProviderInstanceId> {
    let (adapter, name) = split_slot(slot)?;
    instance(key_account(adapter)?, name)
}

/// The setup key of the jobs that `adapter` runs as `id`; `None` when that key was removed.
pub fn slot_of_instance(adapter: &str, id: ProviderInstanceId, settings: &ProviderSettings) -> Option<String> {
    let own = key_account(adapter)?;
    let key = named_keys(settings).into_iter().find(|key| key.provider == own && instance(own, &key.name) == Some(id))?;
    Some(slot(adapter, &key.name))
}

/// Why a card's key can't be used here.
fn missing(name: &str, adapter: &str) -> String {
    format!(
        "this computer has no {} key called “{}”. Add it in API keys, or have the card use another",
        crate::provider_names::provider_name(adapter),
        name.chars().take(MAX_KEY_NAME).filter(|c| !c.is_control()).collect::<String>()
    )
}

/// `settings` as the adapter in `slot` sees them: unchanged without a named key, else with that key's
/// address in place of the one its provider's own key goes to.
pub fn settings_for<'a>(slot: &str, settings: &'a ProviderSettings) -> Result<Cow<'a, ProviderSettings>, String> {
    let Some((adapter, name)) = split_slot(slot) else { return Ok(Cow::Borrowed(settings)) };
    let own = key_account(adapter).unwrap_or(adapter);
    let key = named_key(settings, own, name).ok_or_else(|| missing(name, adapter))?;
    let mut seen = settings.clone();
    let url = key.url.as_deref().map(str::trim).filter(|url| !url.is_empty());
    match own {
        "litellm" => seen.litellm_url = url.map(str::to_owned).or(seen.litellm_url),
        "azure-openai" => seen.azure_openai_url = url.map(str::to_owned).or(seen.azure_openai_url),
        // The provider's own entries, however they are spelled, are its own key's.
        _ => {
            seen.base_urls.clear();
            if let Some(url) = url {
                for entry in custom_endpoints::PROVIDERS.iter().filter(|entry| key_account(entry.provider) == Some(own)) {
                    seen.base_urls.insert(entry.provider.to_owned(), BaseUrlEntry::Text(url.to_owned()));
                }
            }
        }
    }
    Ok(Cow::Owned(seen))
}

/// `settings` as the key in keychain `account` is used with; `None` when it is a named key that isn't
/// in them. With it, the account of the provider's own key, which checks and addresses go by.
pub(crate) fn view_of<'a, 's>(account: &'a str, settings: &'s ProviderSettings) -> Option<(&'a str, Cow<'s, ProviderSettings>)> {
    let Some((own, name)) = split_account(account) else { return Some((account, Cow::Borrowed(settings))) };
    let adapter = custom_endpoints::PROVIDERS.iter().map(|entry| entry.provider).find(|adapter| key_account(adapter) == Some(own)).unwrap_or(own);
    settings_for(&slot(adapter, name), settings).ok().map(|seen| (own, seen))
}

/// The keychain as the adapter in a slot sees it: its provider's account holds the named key.
pub(crate) struct Under<'a> {
    pub keys: &'a dyn SecretStore,
    pub own: &'a str,
    pub name: &'a str,
}

impl Under<'_> {
    fn account(&self, asked: &Account) -> Result<Account, SecretError> {
        if asked.as_str() == self.own { Account::new(&account_of(self.own, self.name)) } else { Ok(asked.clone()) }
    }
}

impl SecretStore for Under<'_> {
    fn get(&self, account: &Account) -> Result<Option<Secret>, SecretError> {
        self.keys.get(&self.account(account)?)
    }
    fn set(&self, account: &Account, secret: &Secret) -> Result<(), SecretError> {
        self.keys.set(&self.account(account)?, secret)
    }
    fn delete(&self, account: &Account) -> Result<bool, SecretError> {
        self.keys.delete(&self.account(account)?)
    }
}

/// The keychain account of the own key of the provider that `node`'s model runs on, when it can have
/// several.
pub fn account_of_card(catalog: &crate::generation_catalog::GenerationCatalog, node: &Node) -> Option<&'static str> {
    let Some(Value::Text(model)) = node.params.get(nodecraft_nodes::generation::MODEL) else { return None };
    let models = catalog.run_catalog();
    key_account(&models.catalog().get(model)?.provider).filter(|account| takes_names(account))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UseParams {
    canvas: CanvasId,
    id: NodeId,
    /// The key's name; `null` for the provider's own.
    key: Option<String>,
}

fn changed(c: &Context<'_>, value: &Json) -> Result<Option<(CanvasId, Node)>, Error> {
    let p: UseParams = params(value)?;
    if value.get("key").is_none() {
        return Err(invalid("key is required: a key's name, or null for the provider's own"));
    }
    if let Some(name) = &p.key {
        check_name(name).map_err(invalid)?;
    }
    let canvas = c.document.canvases().get(&p.canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist"))?;
    let node = canvas.nodes().get(&p.id).ok_or_else(|| Error::new(ErrorKind::NotFound, "document entity does not exist"))?;
    let catalog = crate::generation_catalog::GenerationCatalog::current(c.resources)?;
    let account = account_of_card(catalog, node).ok_or_else(|| invalid("only a card whose model's provider can have several keys picks one"))?;
    let mut card = node.clone();
    match p.key {
        Some(name) => card.config.insert(KEY_CONFIG.into(), Value::Text(format!("{account}:{name}"))),
        None => card.config.remove(KEY_CONFIG),
    };
    Ok((card != *node).then_some((p.canvas, card)))
}

fn enabled(c: &Context<'_>, value: &Json) -> Result<(), Error> {
    changed(c, value)?;
    c.editable()
}

fn run(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    enabled(c, value)?;
    Ok(match changed(c, value)? {
        Some((canvas, node)) => {
            Effect::Edit { changes: Changeset::new(vec![Change::SetNode { canvas, node }]), result: json!({"changed": true}), gesture: None }
        }
        None => Effect::None { result: json!({"changed": false}) },
    })
}

fn schema() -> Json {
    let uuid = json!({"type": "string", "format": "uuid"});
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false,
        "required": ["canvas", "id", "key"],
        "properties": {"canvas": uuid, "id": uuid,
            "key": {"type": ["string", "null"], "minLength": 1, "maxLength": MAX_KEY_NAME, "pattern": "^[a-z0-9_-]+$"}}})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "provider.key.use",
        label: "Use provider key",
        shortcut: None,
        alternate_shortcuts: &[],
        input_schema: schema,
        params_doc: "{canvas, id, key: string | null} -> {changed}; picks which of its provider's keys a card's model runs on, by the name it has in settings ([[providers.keys]]), or with null the provider's own. Giving a card a model that its LiteLLM key doesn't offer picks one that does by itself (models.catalog_refresh). The key itself never goes through here. A card naming a key this computer doesn't have is refused when it runs. One undo step.",
        enabled,
        run,
    }]
}

#[cfg(test)]
mod tests;
