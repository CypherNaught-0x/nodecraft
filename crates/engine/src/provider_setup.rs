//! Building provider adapters from the catalog (#409): the one place catalog provider ids meet
//! adapter constructors.
//!
//! A [`ProviderSetup`] builds each adapter at most once, when it is first needed
//! ([`ProviderSetup::ensure`]; [`build`] ensures every adapter a catalog names), and remembers
//! why the ones it couldn't build can't run ([`Readiness`]). The host's maker is [`make`]: it reads
//! the provider's key from the keychain (never logged, never in an error) and constructs the
//! adapter over the shared HTTP client. Tests pass their own maker (mock providers), so they
//! exercise the same binding and selection as the app.
//!
//! For each run, [`ProviderSetup::routing`] mints a fresh `ProviderRouting` from the built
//! adapters, routing each generation node to its adapter. An adapter that isn't ready is refused
//! there, with what to do about it, so no request is ever sent for it. Hosts show that error: a
//! node left unrouted fails later, at admission, with a generic one.
//!
//! Reading keys can show a keychain prompt: hosts call [`ProviderSetup::ensure`] (and [`build`])
//! off the UI thread, and only for the adapters a run needs.
use crate::key_marks::Made;
use crate::provider_keys::Keyed;
use crate::provider_routing::{ProviderRouting, RegisteredProvider};
use crate::secrets::{Account, Secret, SecretError, SecretStore};
use crate::settings::ProviderSettings;
use nodecraft_catalog::Catalog;
use nodecraft_providers::Provider;
use nodecraft_providers::http::Http;
use nodecraft_providers::llm::{ApiKey, Endpoint, LlmClient};
use nodecraft_types::{Error, ErrorKind, NodeId};
use std::collections::BTreeMap;
use std::sync::Arc;

mod bedrock;
pub(crate) mod comfy_profile;

/// Why an adapter can't run, in words a person can act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    /// No key is stored for this keychain account.
    NeedsKey {
        account: String,
    },
    /// Something other than a key is missing (a server address), or this build has no such
    /// adapter.
    NotSetUp(String),
    /// The keychain or the adapter refused (the message never holds the key).
    Failed(String),
}

impl Readiness {
    /// What to tell the person about `adapter`, by the name people know it by, or `None` when it
    /// is ready.
    pub fn message(&self, adapter: &str) -> Option<String> {
        let adapter = crate::provider_names::provider_name(adapter);
        match self {
            Readiness::Ready => None,
            Readiness::NeedsKey { account } => Some(format!("{adapter} needs an API key: add one for “{account}” in API keys.")),
            Readiness::NotSetUp(why) => Some(format!("{adapter} isn't set up: {why}")),
            Readiness::Failed(why) => Some(format!("{adapter} can't be used: {why}")),
        }
    }
}

/// The keychain account holding the key for an adapter that needs one.
pub fn key_account(adapter: &str) -> Option<&'static str> {
    match adapter {
        "openai" | "openai-images" | "openai-audio" => Some("openai"),
        "anthropic" => Some("anthropic"),
        "deepseek" => Some("deepseek"),
        "mistral" => Some("mistral"),
        "groq" => Some("groq"),
        "xai" => Some("xai"),
        "together" => Some("together"),
        "moonshot" => Some("moonshot"),
        "zai" => Some("zai"),
        "minimax" => Some("minimax"),
        "perplexity" => Some("perplexity"),
        "hyperbolic" => Some("hyperbolic"),
        "mira" => Some("mira"),
        "cohere" => Some("cohere"),
        "deepgram" => Some("deepgram"),
        "stability" => Some("stability"),
        "azure-openai" => Some("azure-openai"),
        "bedrock" => Some("bedrock"),
        "huggingface" => Some("huggingface"),
        "litellm" | "litellm-images" => Some("litellm"),
        "replicate" => Some("replicate"),
        "runway" => Some("runway"),
        "seedream" => Some("seedream"),
        "bfl" => Some("bfl"),
        // Seedance runs on the same BytePlus ModelArk key (#18).
        "seedance" => Some("seedream"),
        "gemini-images" | "gemini-llm" => Some("gemini"),
        "gemini-video" => Some("gemini"),
        "google-veo" | "google-tts" | "google-gemini-images" | "google-gemini-llm" => Some(nodecraft_providers::google_cloud::ACCOUNT),
        "fal" => Some("fal"),
        "magnific" => Some("magnific"),
        "tripo" => Some("tripo"),
        "meshy" => Some("meshy"),
        "higgsfield" => Some("higgsfield"),
        "kling" => Some("kling"),
        "elevenlabs" => Some("elevenlabs"),
        "comfy-cloud" => Some("comfy-cloud"),
        _ => None,
    }
}

/// What the host's maker needs.
pub struct HostEnv<'a> {
    pub keys: &'a dyn SecretStore,
    pub http: Arc<dyn Http>,
    pub settings: &'a ProviderSettings,
    /// Milliseconds on a monotonic clock (ComfyUI's prompt bookkeeping).
    pub now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// Opens ComfyUI's progress socket; `None` where runs report progress by polling only (the
    /// browser, tests, hosts that never run).
    pub progress: Option<Arc<dyn nodecraft_providers::comfyui::progress::Feeds>>,
}

fn read_key_error(error: SecretError) -> Readiness {
    Readiness::Failed(match error {
        SecretError::Unavailable(why) | SecretError::Denied(why) | SecretError::Failed(why) | SecretError::Invalid(why) => {
            format!("the keychain refused: {why}")
        }
        _ => "the keychain refused".into(),
    })
}

fn read_key(keys: &dyn SecretStore, account: &Account) -> Result<Option<Secret>, Readiness> {
    keys.get(account).map_err(read_key_error)
}

pub(crate) fn needs_key(keys: &dyn SecretStore, name: &str) -> Result<Secret, Readiness> {
    let account = Account::new(name).map_err(|_| Readiness::Failed("its keychain account name is invalid".into()))?;
    read_key(keys, &account)?.ok_or(Readiness::NeedsKey { account: name.to_owned() })
}

fn adapter_error(error: nodecraft_providers::ProviderError) -> Readiness {
    Readiness::Failed(error.message)
}

/// Where adapters for one ComfyUI server are kept (#864): `comfyui@<name>`. A setup holds one
/// adapter per server under these keys; each is routed as its own provider instance.
pub fn comfy_slot(name: &str) -> String {
    format!("{COMFY_SLOT}{name}")
}

const COMFY_SLOT: &str = "comfyui@";

/// The server a [`comfy_slot`] key names, or `None` for any other key.
pub fn comfy_slot_server(slot: &str) -> Option<&str> {
    slot.strip_prefix(COMFY_SLOT)
}

/// The adapter a setup key builds: `comfyui` for a server's slot, the provider's for one with a named
/// key ([`crate::named_keys`]), else the key itself.
pub fn slot_adapter(slot: &str) -> &str {
    if comfy_slot_server(slot).is_some() { "comfyui" } else { crate::named_keys::split_slot(slot).map_or(slot, |(adapter, _)| adapter) }
}

/// The node config key naming the ComfyUI server a card runs on (#864); without it the card
/// follows the default server.
pub const COMFY_SERVER_CONFIG: &str = "comfyui.server";

/// The setup key a card whose model runs on `adapter` uses: for ComfyUI, the slot of the server
/// it names (when that server exists) or of the default server, else plain `comfyui`, whose
/// readiness says to add one; for a card that names one of its provider's keys, the adapter with that
/// key. Other adapters are their own key.
pub fn slot_for(adapter: &str, node: &nodecraft_graph::Node, settings: &crate::settings::ProviderSettings) -> String {
    if adapter != "comfyui" {
        return crate::named_keys::asked(adapter, node).map_or_else(|| adapter.to_owned(), |name| crate::named_keys::slot(adapter, &name));
    }
    let named = match node.config.get(COMFY_SERVER_CONFIG) {
        Some(nodecraft_types::Value::Text(name)) => settings.comfy_server(name),
        _ => None,
    };
    named.or_else(|| settings.default_comfy()).map_or_else(|| adapter.to_owned(), |server| comfy_slot(&server.name))
}

/// The provider instance a ComfyUI server's jobs run as (#864), from its name: each server gets
/// its own lane, and a job restored after a restart goes back to the server it was sent to.
pub fn comfy_instance(name: &str) -> Option<nodecraft_types::ProviderInstanceId> {
    let hash = blake3::Hasher::new().update(b"nodecraft.comfyui.server\0").update(name.as_bytes()).finalize();
    hash.as_bytes().first_chunk::<16>().map(|bytes| nodecraft_types::ProviderInstanceId::from_bytes(*bytes))
}

/// The ComfyUI adapter for the default server (`[[providers.comfyui]]`, #864), with the install
/// salt and the server's optional bearer token. Option fetches (#529) and the node list read it.
pub fn comfyui(env: &HostEnv<'_>) -> Result<nodecraft_providers::comfyui::ComfyProvider, Readiness> {
    let Some(server) = env.settings.default_comfy() else {
        let why = if cfg!(target_arch = "wasm32") {
            "open Providers and save the ComfyUI server address; allow this page's origin in the server's CORS settings"
        } else {
            "add a ComfyUI server with the toolbar's ComfyUI button, or in settings ([[providers.comfyui]])"
        };
        return Err(Readiness::NotSetUp(why.into()));
    };
    comfyui_server(env, server)
}

/// The ComfyUI adapter for the server called `name`; runs build theirs here.
pub fn comfyui_named(env: &HostEnv<'_>, name: &str) -> Result<nodecraft_providers::comfyui::ComfyProvider, Readiness> {
    let Some(server) = env.settings.comfy_server(name) else {
        return Err(Readiness::NotSetUp(format!("there's no ComfyUI server called “{name}”; add it with the toolbar's ComfyUI button, or pick another")));
    };
    comfyui_server(env, server)
}

/// Why a ComfyUI server with a token isn't used over plain HTTP outside the local network.
pub const INSECURE_TOKEN: &str = "its address starts with http://, so its token would cross the network unencrypted. Use an https:// address, \
     remove the token in API keys, or allow it for this server (ComfyUI servers panel, or allow_insecure_token = true in config.toml)";

fn comfyui_server(env: &HostEnv<'_>, server: &crate::settings::ComfyServer) -> Result<nodecraft_providers::comfyui::ComfyProvider, Readiness> {
    if server.is_cloud() {
        return Err(Readiness::NotSetUp("this profile uses the Comfy Cloud API; use its hosted workflow route".into()));
    }
    let url = server.url.trim();
    if url.is_empty() {
        return Err(Readiness::NotSetUp("the ComfyUI server has no address".into()));
    }
    if env.settings.install_salt.trim().is_empty() {
        return Err(Readiness::NotSetUp("the install salt isn't set ([providers] install_salt), and the settings can't be saved to make one".into()));
    }
    let authority = url.split_once("://").map_or(url, |(_, rest)| rest).split('/').next().unwrap_or("");
    if authority.contains('@') {
        return Err(Readiness::NotSetUp("remove the user name and password from the ComfyUI address; store a token in API keys instead".into()));
    }
    // A key stored for the server is its bearer token. It's optional (a local server needs
    // none), so a keychain that can't be opened or was refused means no token, not no
    // ComfyUI.
    let parsed =
        nodecraft_providers::base_url::ServerUrl::parse(url).map_err(|error| Readiness::NotSetUp(format!("its address can't be used: {}", error.message)))?;
    let account = Account::server("comfyui", url).map_err(|_| Readiness::NotSetUp("the ComfyUI address isn't a server URL".into()))?;
    let stored = match env.keys.get(&account) {
        Ok(key) => key,
        Err(SecretError::Unavailable(_) | SecretError::Denied(_)) => None,
        Err(error) => return Err(read_key_error(error)),
    };
    if stored.is_some() && !server.allow_insecure_token && !parsed.may_send_key() {
        return Err(Readiness::NotSetUp(INSECURE_TOKEN.into()));
    }
    let auth = stored.map(|key| ("Authorization".to_owned(), format!("Bearer {}", key.expose())));
    let provider =
        nodecraft_providers::comfyui::ComfyProvider::new(url, auth, &env.settings.install_salt, env.http.clone(), env.now_ms.clone()).map_err(adapter_error)?;
    let provider = provider.with_partner_nodes(partner_nodes(env, server, &parsed));
    Ok(match &env.progress {
        Some(feeds) => provider.with_progress(feeds.clone()),
        None => provider,
    })
}

/// Whether `server`'s partner nodes are paid for with the person's Comfy key. When that was turned
/// on but can't be done, only workflows that hold such a node are refused; the rest of the server
/// works.
fn partner_nodes(
    env: &HostEnv<'_>,
    server: &crate::settings::ComfyServer,
    address: &nodecraft_providers::base_url::ServerUrl,
) -> nodecraft_providers::comfyui::partner::PartnerNodes {
    use nodecraft_providers::comfyui::partner::PartnerNodes;
    if !server.send_comfy_key {
        return PartnerNodes::Off;
    }
    let unavailable = |why: &str| PartnerNodes::Unavailable(why.to_owned());
    if cfg!(target_arch = "wasm32") {
        return unavailable("the browser can't send your Comfy key to a ComfyUI server safely; run it in the desktop app");
    }
    // Never in the clear, whatever was allowed for the server's own token.
    if !address.may_send_key() {
        return unavailable("your Comfy key isn't sent over plain http:// outside your network. Use an https:// address for this server");
    }
    match needs_key(env.keys, "comfy-cloud") {
        Ok(key) => PartnerNodes::Key(key),
        Err(Readiness::NeedsKey { .. }) => unavailable("no Comfy key is stored. Add one for “comfy-cloud” in API keys"),
        Err(Readiness::Failed(why) | Readiness::NotSetUp(why)) => PartnerNodes::Unavailable(format!("your Comfy key can't be read: {why}")),
        Err(Readiness::Ready) => unavailable("your Comfy key can't be read"),
    }
}

/// The Higgsfield adapter from its stored key. Runs and the restyle preset fetch (#179) both
/// build it here.
pub fn higgsfield(env: &HostEnv<'_>) -> Result<nodecraft_providers::higgsfield::Higgsfield, Readiness> {
    Ok(nodecraft_providers::higgsfield::Higgsfield::new(needs_key(env.keys, "higgsfield")?, env.http.clone()))
}

/// ElevenLabs, from its stored key; runs and the voice list (#670) both build it here.
pub fn elevenlabs(env: &HostEnv<'_>) -> Result<nodecraft_providers::elevenlabs::ElevenLabs, Readiness> {
    Ok(nodecraft_providers::elevenlabs::ElevenLabs::new(needs_key(env.keys, "elevenlabs")?, env.http.clone()))
}

/// Veo on Vertex AI (#742), signed in as the stored Google Cloud service account.
fn google_veo(env: &HostEnv<'_>) -> Result<nodecraft_providers::google_cloud::veo::Veo, Readiness> {
    let secret = needs_key(env.keys, nodecraft_providers::google_cloud::ACCOUNT)?;
    nodecraft_providers::google_cloud::veo::Veo::new(&secret, env.http.clone(), nodecraft_providers::google_cloud::system_clock()).map_err(adapter_error)
}

fn google_tts(env: &HostEnv<'_>) -> Result<nodecraft_providers::google_cloud::tts::GoogleTts, Readiness> {
    let secret = needs_key(env.keys, nodecraft_providers::google_cloud::ACCOUNT)?;
    nodecraft_providers::google_cloud::tts::GoogleTts::new(&secret, env.http.clone(), nodecraft_providers::google_cloud::system_clock()).map_err(adapter_error)
}

/// Gemini image models on Vertex AI (#47), signed in as the same Google Cloud service account.
fn google_gemini_images(env: &HostEnv<'_>) -> Result<nodecraft_providers::google_cloud::gemini_images::GoogleGeminiImages, Readiness> {
    let secret = needs_key(env.keys, nodecraft_providers::google_cloud::ACCOUNT)?;
    nodecraft_providers::google_cloud::gemini_images::GoogleGeminiImages::new(&secret, env.http.clone(), nodecraft_providers::google_cloud::system_clock())
        .map_err(adapter_error)
}

/// Gemini chat on Vertex AI (#1151), signed in as the same Google Cloud service account, in the
/// set location (`global` unless one is set), checked before the key is read.
fn google_gemini_llm(env: &HostEnv<'_>) -> Result<LlmClient, Readiness> {
    let location = env.settings.google_cloud_location.as_deref().map(str::trim).filter(|l| !l.is_empty());
    let location = location.unwrap_or(nodecraft_providers::llm::VERTEX_DEFAULT_LOCATION);
    nodecraft_providers::llm::validate_vertex_location(location).map_err(|error| Readiness::NotSetUp(error.message))?;
    let secret = needs_key(env.keys, nodecraft_providers::google_cloud::ACCOUNT)?;
    LlmClient::vertex(&secret, location, env.http.clone(), nodecraft_providers::google_cloud::system_clock()).map_err(adapter_error)
}

fn llm(endpoint: Endpoint, env: &HostEnv<'_>) -> LlmClient {
    LlmClient::new(endpoint, env.http.clone())
}

/// The base URL set for `adapter` in place of its own API (#960), checked before any key is read.
/// A set but unusable one refuses the adapter: it never falls back to the default host.
fn custom_base(adapter: &str, env: &HostEnv<'_>) -> Result<Option<nodecraft_providers::base_url::BaseUrl>, Readiness> {
    crate::custom_endpoints::base_url(env.settings, adapter)
        .map_err(|error| Readiness::NotSetUp(format!("{} can't be used: {}", where_base_urls(adapter), error.message)))
}

/// Where the person edits `adapter`'s custom base URL, in this host's words.
fn where_base_urls(adapter: &str) -> String {
    if cfg!(target_arch = "wasm32") {
        let label = crate::custom_endpoints::endpoint(adapter).map_or(adapter, |entry| entry.label);
        format!("its custom base URL (Providers, Custom endpoints: {label})")
    } else {
        format!("its custom base URL in settings ([providers.base_urls] {adapter} in config.toml)")
    }
}

/// A catalog chat provider's client, at its custom base URL when one is set.
fn chat(adapter: &str, endpoint: impl FnOnce(ApiKey) -> Endpoint, env: &HostEnv<'_>) -> Result<LlmClient, Readiness> {
    let base = custom_base(adapter, env)?;
    let endpoint = endpoint(ApiKey::from(&needs_key(env.keys, adapter)?));
    Ok(match base {
        Some(base) => LlmClient::with_base_url(endpoint, &base, env.http.clone()),
        None => llm(endpoint, env),
    })
}

/// The host's maker: the adapter for setup key `slot` (an adapter id, or a ComfyUI server's
/// [`comfy_slot`]), built from its key and settings.
pub fn make(slot: &str, env: &HostEnv<'_>) -> Result<Arc<dyn Provider>, Readiness> {
    if let Some(name) = comfy_slot_server(slot) {
        let server = env.settings.comfy_server(name).ok_or_else(|| Readiness::NotSetUp(format!("there's no ComfyUI server called “{name}”")))?;
        return comfy_profile::make(server, env);
    }
    if slot == "comfyui"
        && let Some(server) = env.settings.default_comfy()
    {
        return comfy_profile::make(server, env);
    }
    if let Some((adapter, name)) = crate::named_keys::split_slot(slot) {
        let settings = crate::named_keys::settings_for(slot, env.settings).map_err(Readiness::NotSetUp)?;
        let own = key_account(adapter).unwrap_or(adapter);
        let keys = crate::named_keys::Under { keys: env.keys, own, name };
        let env = HostEnv { keys: &keys, http: env.http.clone(), settings: settings.as_ref(), now_ms: env.now_ms.clone(), progress: env.progress.clone() };
        // LiteLLM's own key is optional. A named one says who pays, so it isn't run without.
        let there = if own == "litellm" { needs_key(&keys, own).map(|_| ()) } else { Ok(()) };
        return there.and_then(|()| make(adapter, &env)).map_err(|why| match why {
            // It is this key that is missing, not the provider's own.
            Readiness::NeedsKey { account } if account == own => Readiness::NeedsKey { account: crate::named_keys::account_of(own, name) },
            why => why,
        });
    }
    let adapter = slot;
    let env = &at_address(adapter, env)?;
    let provider = built(adapter, env)?;
    if provider.id() != adapter {
        return Err(Readiness::Failed("the adapter reports a different id".into()));
    }
    Ok(match custom_base(adapter, env)? {
        Some(base) if nodecraft_providers::moved::own_bases(adapter).is_some() => Arc::new(nodecraft_providers::moved::Moved::new(provider, base)),
        _ => provider,
    })
}

/// `env` for whoever sends `adapter`'s requests: where a custom base URL is set for it and it can't
/// take one itself, its requests go there (#1271). An error when it must not be used at all.
pub fn at_address<'a>(adapter: &str, env: &HostEnv<'a>) -> Result<HostEnv<'a>, Readiness> {
    // A key set up for a custom endpoint never goes to another adapter's own API (#960).
    if let Some(error) = crate::custom_endpoints::shared_key_conflict(env.settings, adapter) {
        return Err(Readiness::NotSetUp(error.message));
    }
    let mut http = env.http.clone();
    if let (Some(bases), Some(base)) = (nodecraft_providers::moved::own_bases(adapter), custom_base(adapter, env)?) {
        http = Arc::new(nodecraft_providers::moved::MovedHttp::new(http, bases, base));
    }
    Ok(HostEnv { keys: env.keys, http, settings: env.settings, now_ms: env.now_ms.clone(), progress: env.progress.clone() })
}

/// The adapter called `adapter`, over `env` as it is.
fn built(adapter: &str, env: &HostEnv<'_>) -> Result<Arc<dyn Provider>, Readiness> {
    Ok(match adapter {
        // Chat models (#503): the LLM client, keyed by its endpoint id.
        "openai" => Arc::new(chat("openai", Endpoint::openai, env)?),
        "anthropic" => Arc::new(chat("anthropic", Endpoint::anthropic, env)?),
        "deepseek" => Arc::new(chat("deepseek", Endpoint::deepseek, env)?),
        "mistral" => Arc::new(chat("mistral", Endpoint::mistral, env)?),
        "groq" => Arc::new(chat("groq", Endpoint::groq, env)?),
        "xai" => Arc::new(chat("xai", Endpoint::xai, env)?),
        // More key-only chat providers (#1152).
        "together" => Arc::new(chat("together", Endpoint::together, env)?),
        "moonshot" => Arc::new(chat("moonshot", Endpoint::moonshot, env)?),
        "zai" => Arc::new(chat("zai", Endpoint::zai, env)?),
        "minimax" => Arc::new(chat("minimax", Endpoint::minimax, env)?),
        "perplexity" => Arc::new(chat("perplexity", Endpoint::perplexity, env)?),
        "hyperbolic" => Arc::new(chat("hyperbolic", Endpoint::hyperbolic, env)?),
        "mira" => Arc::new(chat("mira", Endpoint::mira, env)?),
        "cohere" => Arc::new(chat("cohere", Endpoint::cohere, env)?),
        "azure-openai" => {
            let url = env.settings.azure_openai_url.as_deref().filter(|url| !url.trim().is_empty()).ok_or_else(|| {
                let why = if cfg!(target_arch = "wasm32") {
                    "Azure OpenAI needs a custom browser host to supply its resource endpoint and routing; the built-in browser cannot configure it"
                } else {
                    "set azure_openai_url in provider settings to the Azure resource root or /openai/v1 address"
                };
                Readiness::NotSetUp(why.into())
            })?;
            let endpoint = Endpoint::azure_openai(url, ApiKey::from(&needs_key(env.keys, "azure-openai")?)).map_err(adapter_error)?;
            Arc::new(llm(endpoint, env))
        }
        // Bedrock's OpenAI-compatible route (#46): a Region code and, from the keychain, a
        // Bedrock API key or else AWS access keys signed with SigV4 (#1163). No AWS credential
        // discovery (environment, profiles, instance metadata).
        "bedrock" => {
            let region = env.settings.bedrock_region.as_deref().map(str::trim).filter(|region| !region.is_empty()).ok_or_else(|| {
                let why = if cfg!(target_arch = "wasm32") {
                    "Amazon Bedrock needs a custom browser host to supply its AWS Region; the built-in browser cannot configure it"
                } else {
                    "set bedrock_region in provider settings to an AWS Region code such as us-east-1"
                };
                Readiness::NotSetUp(why.into())
            })?;
            nodecraft_providers::llm::validate_bedrock_region(region).map_err(|error| Readiness::NotSetUp(error.message))?;
            let auth = bedrock::auth(env.keys, nodecraft_providers::aws::system_seconds())?;
            Arc::new(LlmClient::bedrock_chat(region, auth, env.http.clone()).map_err(adapter_error)?)
        }
        "huggingface" => Arc::new(nodecraft_providers::huggingface::HuggingFace::new(&needs_key(env.keys, "huggingface")?, env.http.clone())),
        "litellm-images" if cfg!(target_arch = "wasm32") => {
            return Err(Readiness::NotSetUp("images through LiteLLM need the desktop app's or the CLI's no-redirect HTTP transport".into()));
        }
        "litellm" | "litellm-images" => {
            let url = crate::browser_providers::server_url(env.settings.litellm_url.as_deref())
                .map_err(|_| Readiness::NotSetUp("set a valid LiteLLM server address without credentials; keep its virtual key in API keys".into()))?
                .ok_or_else(|| {
                    let why = if cfg!(target_arch = "wasm32") {
                        "open Providers and save the LiteLLM server address; allow this page's origin in the server's CORS settings"
                    } else if crate::model_catalogs::is_set_up(env.settings) {
                        "this card runs on the main key, which has no server. Choose one of your named LiteLLM keys in the card's menu, under API key"
                    } else {
                        "add the LiteLLM server's address in API keys"
                    };
                    Readiness::NotSetUp(why.into())
                })?;
            let account = Account::new("litellm").map_err(|_| Readiness::Failed("invalid LiteLLM key account".into()))?;
            let key = match env.keys.get(&account) {
                Ok(key) => key,
                Err(SecretError::Unavailable(_) | SecretError::Denied(_)) => None,
                Err(error) => return Err(read_key_error(error)),
            };
            // The same rule as a custom base URL, which always gets a key.
            if key.is_some() && nodecraft_providers::base_url::BaseUrl::parse(&url).is_err() {
                let why =
                    "its address starts with http://, so its virtual key would cross the network unencrypted; use an https:// address or a private IP address";
                return Err(Readiness::NotSetUp(why.into()));
            }
            if adapter == "litellm-images" {
                let server = nodecraft_providers::base_url::ServerUrl::parse(&url).map_err(adapter_error)?;
                Arc::new(nodecraft_providers::litellm_images::LiteLlmImages::new(server, key, env.http.clone()).map_err(adapter_error)?)
            } else {
                Arc::new(llm(Endpoint::litellm(&url, key.as_ref().map(ApiKey::from)), env))
            }
        }
        "openai-images" => {
            let base = custom_base("openai-images", env)?;
            let images = nodecraft_providers::openai_images::OpenAiImages::new(needs_key(env.keys, "openai")?, env.http.clone());
            Arc::new(match base {
                Some(base) => images.with_base_url(base),
                None => images,
            })
        }
        "deepgram" => Arc::new(nodecraft_providers::deepgram::Deepgram::new(needs_key(env.keys, "deepgram")?, env.http.clone())),
        "stability" => {
            if cfg!(target_arch = "wasm32") {
                return Err(Readiness::NotSetUp("Stability AI requires the desktop or CLI host's no-redirect HTTP transport".into()));
            }
            Arc::new(nodecraft_providers::stability::Stability::new(needs_key(env.keys, "stability")?, env.http.clone()))
        }
        "openai-audio" => {
            let audio = nodecraft_providers::openai_audio::OpenAiAudio::new(needs_key(env.keys, "openai")?, env.http.clone());
            // Its Realtime socket isn't one of the requests that `env.http` moves.
            Arc::new(match custom_base(adapter, env)? {
                Some(base) => audio.at(&base),
                None => audio,
            })
        }
        "replicate" => Arc::new(nodecraft_providers::replicate::Replicate::new(needs_key(env.keys, "replicate")?, env.http.clone())),
        "seedream" => Arc::new(nodecraft_providers::seedream::Seedream::new(needs_key(env.keys, "seedream")?, env.http.clone())),
        "bfl" => Arc::new(nodecraft_providers::bfl::Bfl::new(needs_key(env.keys, "bfl")?, env.http.clone())),
        "runway" => Arc::new(nodecraft_providers::runway::Runway::new(needs_key(env.keys, "runway")?, env.http.clone())),
        "seedance" => Arc::new(nodecraft_providers::seedance::Seedance::new(needs_key(env.keys, "seedream")?, env.http.clone())),
        "gemini-llm" => Arc::new(nodecraft_providers::gemini_llm::GeminiLlm::new(&needs_key(env.keys, "gemini")?, env.http.clone())),
        "gemini-images" => Arc::new(nodecraft_providers::gemini_images::GeminiImages::new(needs_key(env.keys, "gemini")?, env.http.clone())),
        "gemini-video" => Arc::new(nodecraft_providers::gemini_video::GeminiVideo::new(needs_key(env.keys, "gemini")?, env.http.clone())),
        "google-veo" => Arc::new(google_veo(env)?),
        "google-tts" => Arc::new(google_tts(env)?),
        "google-gemini-images" => Arc::new(google_gemini_images(env)?),
        "google-gemini-llm" => Arc::new(google_gemini_llm(env)?),
        "fal" => Arc::new(nodecraft_providers::fal::Fal::new(needs_key(env.keys, "fal")?, env.http.clone())),
        "magnific" => {
            if cfg!(target_arch = "wasm32") {
                return Err(Readiness::NotSetUp("Magnific Precision V2 needs the desktop or CLI host and native streamed project storage".into()));
            }
            Arc::new(nodecraft_providers::magnific::Magnific::new(needs_key(env.keys, "magnific")?, env.http.clone()))
        }
        "tripo" => Arc::new(nodecraft_providers::tripo::Tripo::new(needs_key(env.keys, "tripo")?, env.http.clone())),
        "meshy" => Arc::new(nodecraft_providers::meshy::Meshy::new(needs_key(env.keys, "meshy")?, env.http.clone())),
        "higgsfield" => Arc::new(higgsfield(env)?),
        "kling" => Arc::new(nodecraft_providers::kling::Kling::new(needs_key(env.keys, "kling")?, env.http.clone())),
        "elevenlabs" => Arc::new(elevenlabs(env)?),
        "comfy-cloud" => Arc::new(nodecraft_providers::comfy_cloud::ComfyCloud::new(needs_key(env.keys, "comfy-cloud")?, env.http.clone(), env.now_ms.clone())),
        "comfyui" => Arc::new(comfyui(env)?),
        _ => return Err(Readiness::NotSetUp("NodeCraft can't run this provider's models yet".into())),
    })
}

/// The adapters built so far, and why the others can't run.
#[derive(Default)]
pub struct ProviderSetup {
    adapters: BTreeMap<String, (Arc<dyn Provider>, Arc<Keyed>)>,
    readiness: BTreeMap<String, Readiness>,
}

/// A setup with every adapter `catalog` names built by `maker` (the host's is [`make`]). This
/// reads every key; hosts prefer [`ProviderSetup::ensure`] for the adapters a run uses.
pub fn build<M: Into<Made>>(catalog: &Catalog, mut maker: impl FnMut(&str) -> Result<M, Readiness>) -> ProviderSetup {
    let mut setup = ProviderSetup::default();
    let adapters: std::collections::BTreeSet<&str> = catalog.models().map(|m| m.provider.as_str()).collect();
    for adapter in adapters {
        setup.ensure(adapter, &mut maker);
    }
    setup
}

impl ProviderSetup {
    /// Builds `adapter` with `maker` unless it was tried before; how ready it is.
    pub fn ensure<M: Into<Made>>(&mut self, adapter: &str, maker: impl FnOnce(&str) -> Result<M, Readiness>) -> &Readiness {
        if !self.readiness.contains_key(adapter) {
            let ready = match maker(adapter).map(Into::into) {
                Ok(made) if made.provider.id() == slot_adapter(adapter) => {
                    let provider = Arc::clone(&made.provider);
                    self.adapters.insert(adapter.to_owned(), (provider, Keyed::new(made)));
                    Readiness::Ready
                }
                Ok(_) => Readiness::Failed("the adapter reports a different id".into()),
                Err(why) => why,
            };
            self.readiness.insert(adapter.to_owned(), ready);
        }
        self.readiness.get(adapter).unwrap_or(&Readiness::Ready)
    }

    /// Forgets `adapter`, so the next [`Self::ensure`] builds it again (after its key or server
    /// changed).
    pub fn forget(&mut self, adapter: &str) {
        self.adapters.remove(adapter);
        self.readiness.remove(adapter);
    }

    /// The built `adapter`, when it is ready.
    pub fn provider(&self, adapter: &str) -> Option<&Arc<dyn Provider>> {
        self.adapters.get(adapter).map(|(provider, _)| provider)
    }

    /// What every run routed to the built `adapter` takes its key from: whoever changes the key tells
    /// it, so what such a run sends later goes out with the new one (#1264).
    pub fn keys(&self, adapter: &str) -> Option<&Arc<Keyed>> {
        self.adapters.get(adapter).map(|(_, keys)| keys)
    }

    /// The built `adapter`, registered for the jobs of `instance`.
    pub fn registered(&self, adapter: &str, instance: Option<nodecraft_types::ProviderInstanceId>) -> Option<Result<RegisteredProvider, Error>> {
        let (provider, keys) = self.adapters.get(adapter)?;
        let provider = Arc::clone(provider);
        let registered = match instance {
            Some(instance) => RegisteredProvider::named(provider, instance),
            None => RegisteredProvider::default_instance(provider),
        };
        Some(registered.map(|registered| registered.with_keys(Arc::clone(keys))))
    }

    /// Whether `adapter` can run, and if not why; `None` before it was tried.
    pub fn readiness(&self, adapter: &str) -> Option<&Readiness> {
        self.readiness.get(adapter)
    }

    /// Every adapter tried, with its readiness.
    pub fn adapters(&self) -> impl Iterator<Item = (&str, &Readiness)> {
        self.readiness.iter().map(|(a, r)| (a.as_str(), r))
    }

    /// A fresh routing (to install with `Session::set_provider_routing`) sending each generation
    /// node to its adapter. An adapter that isn't ready refuses the whole routing, saying what to
    /// do, so no request is sent for it; one not tried yet is refused too (ensure it first).
    pub fn routing<'a>(&self, selections: impl IntoIterator<Item = (NodeId, &'a str)>) -> Result<ProviderRouting, Error> {
        self.routing_for(selections, &crate::settings::ProviderSettings::default())
    }

    /// [`Self::routing`], where a selection may be a ComfyUI server's [`comfy_slot`]: each server
    /// is its own provider instance, capped at the jobs at once `settings` gives it (#864).
    pub fn routing_for<'a>(
        &self,
        selections: impl IntoIterator<Item = (NodeId, &'a str)>,
        settings: &crate::settings::ProviderSettings,
    ) -> Result<ProviderRouting, Error> {
        let mut chosen: BTreeMap<NodeId, &str> = BTreeMap::new();
        for (node, slot) in selections {
            if chosen.insert(node, slot).is_some_and(|before| before != slot) {
                return Err(Error::new(ErrorKind::InvalidInput, "a node is routed to two providers"));
            }
        }
        let mut routing = ProviderRouting::new();
        let mut bound = BTreeMap::new();
        for (node, slot) in chosen {
            if !bound.contains_key(slot) {
                let (provider, keys) = match self.readiness.get(slot) {
                    Some(Readiness::Ready) => self.adapters.get(slot).ok_or_else(|| Error::new(ErrorKind::Internal, "a ready adapter is missing"))?,
                    Some(other) => return Err(Error::new(ErrorKind::Unsupported, other.message(slot_adapter(slot)).unwrap_or_default())),
                    None => {
                        return Err(Error::new(
                            ErrorKind::NotFound,
                            format!("{} hasn't been set up in this session", crate::provider_names::provider_name(slot_adapter(slot))),
                        ));
                    }
                };
                let binding = match comfy_slot_server(slot) {
                    Some(name) => {
                        let instance = comfy_instance(name).ok_or_else(|| Error::new(ErrorKind::Internal, "a server's instance id can't be made"))?;
                        let limit = settings.comfy_server(name).and_then(crate::settings::ComfyServer::max_jobs);
                        RegisteredProvider::named_with_limit(provider.clone(), instance, limit)?
                    }
                    None => match crate::named_keys::slot_instance(slot) {
                        Some(instance) => RegisteredProvider::named(provider.clone(), instance)?,
                        None => RegisteredProvider::default_instance(provider.clone())?,
                    },
                };
                let binding = routing.bind(binding.with_keys(Arc::clone(keys)))?;
                bound.insert(slot, binding);
            }
            if let Some(binding) = bound.get(slot) {
                routing.select(node, slot_adapter(slot), binding.target())?;
            }
        }
        Ok(routing)
    }
}

#[cfg(test)]
mod tests;
