//! Per-origin provider addresses (#721). Keys stay in OriginStore; this record contains only
//! validated server addresses and the installation salt. The host's synchronous storage keeps
//! command dispatch immediate without introducing a second document mutation path.
//!
//! The browser keeps one ComfyUI server: `comfyui_url` is stored as the only, default entry of
//! the settings' server list (`[[providers.comfyui]]`, #864), named by its host and port. A
//! record saved before the list existed still holds `comfyui_url`, which reading turns into it.
//!
//! Custom base URLs (#960) are kept here too, by provider ([`crate::custom_endpoints::PROVIDERS`]).
use crate::commands::{CommandSpec, Context, Effect, Services, params};
use crate::secrets::OriginStorage;
use crate::settings::{ComfyServer, ProviderSettings, server_name_for};
use nodecraft_types::{Error, ErrorKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

const STORAGE_KEY: &str = "nodecraft.provider-settings.v1";
const MAX_SETTINGS_BYTES: usize = 16 * 1024;
const MAX_URL_BYTES: usize = nodecraft_providers::base_url::MAX_BASE_URL_BYTES;
pub const SERVICE: &str = "providers.settings";

fn invalid() -> Error {
    Error::new(ErrorKind::InvalidInput, nodecraft_providers::base_url::INVALID_SERVER_URL)
}

/// Validate before persistence or adapter construction, without echoing credentials in errors.
pub fn server_url(value: Option<&str>) -> Result<Option<String>, Error> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else { return Ok(None) };
    nodecraft_providers::base_url::ServerUrl::parse(value).map(|url| Some(url.as_str().to_owned())).map_err(|_| invalid())
}

/// The ComfyUI address the browser shows and saves: the default server's.
pub fn comfyui_url(settings: &ProviderSettings) -> Option<String> {
    settings.default_comfy().map(|server| server.url.clone())
}

/// Whether the browser's ComfyUI server gets its token over an unencrypted connection.
fn comfyui_insecure(settings: &ProviderSettings) -> bool {
    settings.default_comfy().is_some_and(|server| server.allow_insecure_token)
}

/// Makes `url` the only ComfyUI server and the default, or clears the servers for `None`.
fn set_comfyui_url(settings: &mut ProviderSettings, url: Option<String>, allow_insecure_token: bool) {
    match url {
        Some(url) => {
            let name = server_name_for(&url);
            settings.comfyui = vec![ComfyServer { allow_insecure_token, ..ComfyServer::new(&name, &url) }];
            settings.comfyui_default = Some(name);
        }
        None => {
            settings.comfyui.clear();
            settings.comfyui_default = None;
        }
    }
}

#[derive(Clone)]
pub struct OriginProviders {
    storage: Arc<dyn OriginStorage>,
    settings: Arc<Mutex<ProviderSettings>>,
}

impl OriginProviders {
    /// Damaged/unavailable storage leaves an editable default configuration and a value-free
    /// notice. It is replaced only after an explicit successful Save.
    pub fn load(storage: Arc<dyn OriginStorage>) -> (Self, Option<String>) {
        let read = storage.get(STORAGE_KEY).map_err(|_| "This browser couldn't read provider settings; allow site data, then save the server addresses again.");
        let loaded = read.and_then(|stored| match stored {
            None => Ok(ProviderSettings::default()),
            Some(bytes) => {
                if bytes.len() > MAX_SETTINGS_BYTES {
                    return Err("Provider settings in this site's storage are damaged. Set the server addresses again.");
                }
                let mut settings: ProviderSettings =
                    serde_json::from_str(&bytes).map_err(|_| "Provider settings in this site's storage are damaged. Set the server addresses again.")?;
                let comfyui = server_url(comfyui_url(&settings).as_deref())
                    .map_err(|_| "Provider settings in this site's storage contain an unusable address. Set the server addresses again.")?;
                let insecure = comfyui_insecure(&settings);
                set_comfyui_url(&mut settings, comfyui, insecure);
                settings.litellm_url = server_url(settings.litellm_url.as_deref())
                    .map_err(|_| "Provider settings in this site's storage contain an unusable address. Set the server addresses again.")?;
                // Base URLs are kept as stored: an unusable one refuses its provider when the
                // adapter is built, rather than this whole record falling back to defaults.
                if settings.install_salt.len() > 128 {
                    return Err("Provider settings in this site's storage are damaged. Set the server addresses again.");
                }
                Ok(settings)
            }
        });
        let (settings, notice) = match loaded {
            Ok(settings) => (settings, None),
            Err(notice) => {
                // A damaged record that may have held custom base URLs (#960) refuses every
                // provider that takes one until the person saves again: a key set up for a
                // custom endpoint never silently goes to the provider's own API.
                let mut defaults = ProviderSettings::default();
                let held = storage.get(STORAGE_KEY).ok().flatten().is_none_or(|bytes| bytes.contains("base_urls"));
                if held {
                    defaults
                        .base_urls
                        .insert(crate::custom_endpoints::UNREADABLE_TABLE.to_owned(), crate::custom_endpoints::BaseUrlEntry::Unreadable(Value::Bool(false)));
                }
                (defaults, Some(notice.to_owned()))
            }
        };
        (Self { storage, settings: Arc::new(Mutex::new(settings)) }, notice)
    }

    pub fn settings(&self) -> Result<ProviderSettings, Error> {
        self.settings.lock().map(|settings| settings.clone()).map_err(|_| Error::new(ErrorKind::Internal, "provider settings are busy; reload this page"))
    }

    fn save(&self, request: Addresses) -> Result<ProviderSettings, Error> {
        let comfyui_url = server_url(request.comfyui_url.as_deref())?;
        let litellm_url = server_url(request.litellm_url.as_deref())?;
        let base_urls = crate::custom_endpoints::check_all(&request.base_urls.unwrap_or_default())?;
        let mut current = self.settings.lock().map_err(|_| Error::new(ErrorKind::Internal, "provider settings are busy; reload this page"))?;
        let mut next = current.clone();
        set_comfyui_url(&mut next, comfyui_url, request.comfyui_allow_insecure_token);
        next.litellm_url = litellm_url;
        next.base_urls = base_urls;
        next.ensure_install_salt()?;
        let bytes = serde_json::to_string(&next).map_err(|_| Error::new(ErrorKind::Internal, "provider settings could not be encoded"))?;
        if bytes.len() > MAX_SETTINGS_BYTES {
            return Err(invalid());
        }
        self.storage.set(STORAGE_KEY, &bytes).map_err(|_| {
            Error::new(ErrorKind::Unsupported, "This browser couldn't save provider settings. Allow site data or free storage, then try Save again.")
        })?;
        *current = next.clone();
        Ok(next)
    }

    pub fn register(&self, services: &mut Services) -> Result<(), Error> {
        let store = self.clone();
        services.register(SERVICE, move |request| {
            let request: Request = params(request)?;
            let settings = match request {
                Request::Get => store.settings()?,
                Request::Set(addresses) => store.save(addresses)?,
            };
            Ok(json!({"comfyui_url": comfyui_url(&settings), "comfyui_allow_insecure_token": comfyui_insecure(&settings), "litellm_url": settings.litellm_url, "base_urls": settings.base_urls}))
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Addresses {
    comfyui_url: Option<String>,
    /// Send ComfyUI's token over plain HTTP to a server that isn't local.
    #[serde(default)]
    comfyui_allow_insecure_token: bool,
    litellm_url: Option<String>,
    /// Custom base URLs by provider (#960); omitted, none are kept.
    #[serde(default)]
    base_urls: Option<BTreeMap<String, Option<String>>>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Request {
    Get,
    Set(Addresses),
}

fn enabled(c: &Context<'_>) -> Result<(), Error> {
    if !c.services.contains(SERVICE) {
        return Err(Error::new(ErrorKind::Unsupported, "this host doesn't keep per-site provider settings"));
    }
    Ok(())
}

fn enabled_get(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    let _: Empty = params(value)?;
    enabled(c)
}

fn get(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    enabled_get(c, value)?;
    Ok(Effect::Service { capability: SERVICE, request: json!(Request::Get) })
}

fn enabled_set(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    let addresses: Addresses = params(value)?;
    server_url(addresses.comfyui_url.as_deref())?;
    server_url(addresses.litellm_url.as_deref())?;
    crate::custom_endpoints::check_all(addresses.base_urls.as_ref().unwrap_or(&BTreeMap::new()))?;
    enabled(c)
}

fn set(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    enabled_set(c, value)?;
    let addresses: Addresses = params(value)?;
    Ok(Effect::Service { capability: SERVICE, request: json!(Request::Set(addresses)) })
}

fn get_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object", "additionalProperties": false, "required": [], "properties": {}})
}

fn set_schema() -> Value {
    // One property per provider that takes a custom base URL: the list is the data (#960).
    let base_urls: serde_json::Map<String, Value> = crate::custom_endpoints::available()
        .map(|entry| {
            let about = format!("{} base URL, including its version path; blank or null uses {}", entry.label, entry.default);
            (entry.provider.to_owned(), json!({"type": ["string", "null"], "maxLength": MAX_URL_BYTES, "description": about}))
        })
        .collect();
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object", "additionalProperties": false, "required": [], "properties": {
        "comfyui_url": {"type": ["string", "null"], "maxLength": MAX_URL_BYTES},
        "comfyui_allow_insecure_token": {"type": "boolean"},
        "litellm_url": {"type": ["string", "null"], "maxLength": MAX_URL_BYTES},
        "base_urls": {"type": ["object", "null"], "additionalProperties": false, "properties": base_urls}
    }})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "providers.settings_get",
            label: "Provider server settings",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: get_schema,
            params_doc: "{} -> {comfyui_url, comfyui_allow_insecure_token, litellm_url, base_urls}; read the browser site's saved provider server addresses and custom base URLs by provider. No keys or installation salt are returned.",
            enabled: enabled_get,
            run: get,
        },
        CommandSpec {
            id: "providers.settings_set",
            label: "Save provider servers",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: set_schema,
            params_doc: "{comfyui_url?: string|null, comfyui_allow_insecure_token?: bool, litellm_url?: string|null, base_urls?: {openai?, anthropic?, openai-images?: string|null}} (the browser takes openai only) -> {comfyui_url, comfyui_allow_insecure_token, litellm_url, base_urls}; replace the server addresses and custom base URLs in this browser site's storage. Omitted, null or blank values clear an address; a provider without a base URL uses its own API. HTTP(S) only, and a base URL takes plain HTTP only for a local or private IP address or localhost; credentials, queries and fragments refuse. comfyui_allow_insecure_token (off when omitted) lets a stored ComfyUI token go over plain HTTP to a server that isn't local; without it such a server is refused while it has a token. Keys belong in keys.set. Failed persistence preserves the prior settings.",
            enabled: enabled_set,
            run: set,
        },
    ]
}

#[cfg(test)]
mod tests;
