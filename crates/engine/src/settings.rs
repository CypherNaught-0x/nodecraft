//! App settings: `config.toml` through `craft-settings`.
//!
//! The folder is chosen by `craft-settings` (first match wins): an explicit override, the
//! `NODECRAFT_CONFIG_DIR` variable (empty means in-memory only), a `portable.txt` next to the
//! executable (settings go in `config/` beside it; the Windows portable zip ships one), then the
//! platform folder (`~/.config/nodecraft`, `~/Library/Application Support/nodecraft`,
//! `%APPDATA%\nodecraft`). A dev channel build has `nodecraft-dev` there and `config-dev` in
//! portable mode, with the same variable and marker.
//! Opening never fails: a damaged file is moved aside and defaults are used, a bad section falls
//! back to its defaults, and the [`LoadReport`] says what happened.
//! Hand edits, comments and unknown keys survive saves, and so does what another open window
//! changed ([`SettingsStore`]). What the Settings panel and the `settings.*` commands offer of
//! them is in [`schema`].
//!
//! Values read from the file are hostile like any other input: use the accessor methods (such as
//! [`CanvasSettings::zoom_speed`]), which clamp them, rather than the raw fields.
//!
//! This store is native only. Browser provider addresses and their salt use per-origin storage
//! through `browser_providers`, and the interface keeps the settings that work there the same way.

use serde::{Deserialize, Serialize};

mod agent;
mod budgets;
mod interface;
mod projects;
mod runs;
pub mod schema;
#[cfg(not(target_arch = "wasm32"))]
mod store;
pub use agent::{AgentEndpoint, AgentMode, AgentSettings};
pub use budgets::BudgetSettings;
pub use interface::InterfaceSize;
pub use projects::ProjectSettings;
pub use runs::RunSettings;

pub use craft_settings::{DocumentMut, LoadReport, MigrateError, SaveStatus, SettingsError, TickResult};
#[cfg(not(target_arch = "wasm32"))]
pub use craft_settings::{Location, OpenOptions};

#[cfg(not(target_arch = "wasm32"))]
pub use store::{KEYS, SettingsStore};

/// Everything in `config.toml`. Every struct has `#[serde(default)]`, so missing keys fall back to
/// their defaults and a newer file still loads in an older build.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeCraftSettings {
    pub appearance: AppearanceSettings,
    pub canvas: CanvasSettings,
    pub keys: KeySettings,
    pub providers: ProviderSettings,
    pub projects: ProjectSettings,
    pub updates: UpdateSettings,
    pub media: MediaSettings,
    pub agent: AgentSettings,
    pub share: ShareSettings,
    pub budgets: BudgetSettings,
    pub automation: AutomationSettings,
    pub export: ExportSettings,
    pub notices: NoticeSettings,
    pub runs: RunSettings,
}

/// When NodeCraft speaks up by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NoticeSettings {
    /// Ask for the person at the dock or taskbar when a run ends, fails or needs a decision while
    /// the window isn't in front.
    pub runs: bool,
}

impl Default for NoticeSettings {
    fn default() -> Self {
        Self { runs: true }
    }
}

/// What exported images hold besides the picture.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportSettings {
    /// Store how an image was made with it ([`crate::recipe`]). Off unless the person turns it on;
    /// agents can't.
    pub include_recipe: bool,
}

/// Settings › Automation (#116): the desktop app's built-in MCP server. Its bearer token lives in
/// the keychain ([`MCP_TOKEN_ACCOUNT`]), never here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutomationSettings {
    /// Start the server with the app. Off unless the person turns it on.
    pub mcp_server: bool,
    /// The loopback port it listens on. Read through [`Self::mcp_port`].
    pub mcp_port: u16,
}

/// The port the built-in MCP server listens on unless settings name another. A dev build has its
/// own, so that it and the release can both listen (41117 is `nodecraft-cli mcp --listen`'s).
pub const DEFAULT_MCP_PORT: u16 = if crate::build_info::CHANNEL.is_dev() { 41118 } else { 41116 };
/// The keychain account holding the built-in MCP server's bearer token.
pub const MCP_TOKEN_ACCOUNT: &str = "nodecraft-mcp-server";

impl Default for AutomationSettings {
    fn default() -> Self {
        Self { mcp_server: false, mcp_port: DEFAULT_MCP_PORT }
    }
}

impl AutomationSettings {
    /// The port, or [`DEFAULT_MCP_PORT`] for one that needs special rights or picks at random
    /// (below 1024, or 0).
    pub fn mcp_port(&self) -> u16 {
        if self.mcp_port >= 1024 { self.mcp_port } else { DEFAULT_MCP_PORT }
    }
}

/// External tools for video (#105). NodeCraft never downloads or bundles them, and never takes
/// their paths from a project: only this file names them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MediaSettings {
    /// The installed `ffmpeg`, as an absolute path. Read through [`MediaSettings::tools`].
    pub ffmpeg: Option<std::path::PathBuf>,
    /// The installed `ffprobe`, as an absolute path.
    pub ffprobe: Option<std::path::PathBuf>,
}

impl MediaSettings {
    /// Both tools when both are set to absolute paths; video playback needs the pair.
    pub fn tools(&self) -> Option<(&std::path::Path, &std::path::Path)> {
        let ffmpeg = self.ffmpeg.as_deref().filter(|p| p.is_absolute())?;
        let ffprobe = self.ffprobe.as_deref().filter(|p| p.is_absolute())?;
        Some((ffmpeg, ffprobe))
    }
}

/// Checking for a newer release (#123). Only notifies: nothing is downloaded or installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    /// Check once when the app starts. `app.check_updates` checks whenever it's asked.
    pub check: bool,
    pub channel: crate::update_check::UpdateChannel,
    /// The release the person dismissed; it isn't offered again, a newer one is.
    pub dismissed: Option<String>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self { check: true, channel: crate::update_check::UpdateChannel::Stable, dismissed: None }
    }
}

/// How to reach the providers that need more than a key (#409). Keys stay in the keychain.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, from = "ReadProviderSettings")]
pub struct ProviderSettings {
    /// The ComfyUI servers (`[[providers.comfyui]]`, #864); none, ComfyUI models aren't set up.
    /// Read them through [`Self::comfy_servers`], which skips bad and repeated entries. A key
    /// stored for a server's account (`comfyui:<host>:<port>`) is sent to it as a bearer token.
    pub comfyui: Vec<ComfyServer>,
    /// The server cards run on unless they pick one, by name; unset or unknown, the first.
    pub comfyui_default: Option<String>,
    /// The LiteLLM proxy root, without `/v1`; its optional virtual key uses account `litellm`.
    pub litellm_url: Option<String>,
    /// Azure OpenAI resource root or `/openai/v1` base; the key uses account `azure-openai`.
    pub azure_openai_url: Option<String>,
    /// Amazon Bedrock AWS Region code (such as `us-east-1`) for its `bedrock-runtime` OpenAI
    /// route; the Bedrock API key uses account `bedrock`, or else AWS access keys the
    /// `bedrock:aws-*` accounts, signed with SigV4 (#1163). No AWS credentials are read from the
    /// environment or profiles.
    pub bedrock_region: Option<String>,
    /// Google Cloud location for Gemini chat on Vertex AI (#1151): `global` (the default when
    /// unset, and recommended) or a region that serves the model, such as `northamerica-northeast1`. The project is the stored service account's
    /// (keychain account `google-cloud`).
    pub google_cloud_location: Option<String>,
    /// Base URLs set in place of a provider's own API (`[providers.base_urls]`, #960), by catalog
    /// provider id, such as `openai = "http://127.0.0.1:4000/v1"` for a LiteLLM proxy. Only the
    /// providers [`crate::custom_endpoints::PROVIDERS`] lists take one; the URL is checked when the
    /// adapter is built. An entry that isn't text, or a key spelled like a provider's with other
    /// case or separators, is kept as written and refuses that provider. Other keys are kept and
    /// ignored. The key stays in the provider's keychain account.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub base_urls: std::collections::BTreeMap<String, crate::custom_endpoints::BaseUrlEntry>,
    /// Keys beside a provider's own (`[[providers.keys]]`, #1272): their names and addresses, never
    /// the keys. Read them through [`crate::named_keys::named_keys`], which skips bad and repeated
    /// entries.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<crate::named_keys::NamedKey>,
    /// A random value made once per install; it keeps prompt ids of different installs apart on
    /// a shared ComfyUI server. Empty until the host first creates it.
    pub install_salt: String,
}

/// [`ProviderSettings`] as read. A file with no `schema_version` counts as current and isn't
/// migrated, so a hand-written one may still hold the old single `comfyui_url`: with no servers
/// listed, it becomes the one server and the default.
#[derive(Default, Deserialize)]
#[serde(default)]
struct ReadProviderSettings {
    comfyui: Vec<ComfyServer>,
    comfyui_default: Option<String>,
    install_salt: String,
    comfyui_url: Option<String>,
    litellm_url: Option<String>,
    azure_openai_url: Option<String>,
    bedrock_region: Option<String>,
    google_cloud_location: Option<String>,
    #[serde(deserialize_with = "crate::custom_endpoints::lenient_base_urls")]
    base_urls: std::collections::BTreeMap<String, crate::custom_endpoints::BaseUrlEntry>,
    #[serde(deserialize_with = "crate::named_keys::lenient")]
    keys: Vec<crate::named_keys::NamedKey>,
}

impl From<ReadProviderSettings> for ProviderSettings {
    fn from(read: ReadProviderSettings) -> Self {
        let ReadProviderSettings {
            comfyui,
            comfyui_default,
            install_salt,
            comfyui_url,
            litellm_url,
            azure_openai_url,
            bedrock_region,
            google_cloud_location,
            base_urls,
            keys,
        } = read;
        match comfyui_url.as_deref().map(str::trim).filter(|url| !url.is_empty()) {
            Some(url) if comfyui.is_empty() => {
                Self { litellm_url, azure_openai_url, bedrock_region, google_cloud_location, base_urls, keys, ..Self::with_comfyui(url, &install_salt) }
            }
            _ => Self { comfyui, comfyui_default, litellm_url, azure_openai_url, bedrock_region, google_cloud_location, base_urls, keys, install_salt },
        }
    }
}

/// One ComfyUI server (#864).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ComfyBackend {
    #[default]
    Local,
    Cloud,
    /// An unrecognized future backend is never treated as an unauthenticated local server.
    #[serde(other)]
    Unsupported,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ComfyServer {
    /// What the panel and cards call it; unique among the servers.
    pub name: String,
    /// Such as `http://127.0.0.1:8188`.
    pub url: String,
    /// Local ComfyUI or the fixed, account-authenticated Comfy Cloud API.
    pub backend: ComfyBackend,
    /// How many jobs it takes at once, over every run; unset, the scheduler's usual 4 for each
    /// run. Read through [`Self::max_jobs`].
    #[serde(deserialize_with = "lenient_jobs")]
    pub max_jobs: Option<u32>,
    /// Send this server's token although its address is plain HTTP on a host that isn't local,
    /// where others on the network could read it. Off, such a server with a token isn't used.
    #[serde(deserialize_with = "lenient_bool", skip_serializing_if = "std::ops::Not::not")]
    pub allow_insecure_token: bool,
    /// Send the Comfy account key (`comfy-cloud` in API keys) along with workflows that hold
    /// partner nodes, which spend that account's credits. Whoever runs the server can read it.
    #[serde(deserialize_with = "lenient_bool", skip_serializing_if = "std::ops::Not::not")]
    pub send_comfy_key: bool,
}

/// Anything but `true` is `false`, rather than resetting the whole `[providers]` section.
fn lenient_bool<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Ok(<serde_json::Value as Deserialize>::deserialize(deserializer)? == serde_json::Value::Bool(true))
}

/// A hand-edited `max_jobs` that isn't a whole number in range drops the cap (or is clamped),
/// rather than resetting the whole `[providers]` section.
fn lenient_jobs<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<u32>, D::Error> {
    let jobs = match <Option<serde_json::Value> as Deserialize>::deserialize(deserializer)? {
        Some(serde_json::Value::Number(n)) => n.as_i64(),
        Some(serde_json::Value::String(text)) => text.trim().parse::<i64>().ok(),
        _ => None,
    };
    Ok(jobs.map(|n| u32::try_from(n.clamp(1, i64::from(MAX_SERVER_JOBS))).unwrap_or(1)))
}

/// At most this many ComfyUI servers are used; later entries are ignored.
pub const MAX_COMFY_SERVERS: usize = 32;
/// The longest server name, in characters.
pub const MAX_SERVER_NAME: usize = 64;
/// The most jobs at once a server can be set to: a run has at most 16 going in all.
pub const MAX_SERVER_JOBS: u32 = 16;

impl ComfyServer {
    pub fn new(name: &str, url: &str) -> Self {
        Self { name: name.to_owned(), url: url.to_owned(), backend: ComfyBackend::Local, max_jobs: None, allow_insecure_token: false, send_comfy_key: false }
    }

    pub fn cloud(name: &str) -> Self {
        Self { backend: ComfyBackend::Cloud, ..Self::new(name, nodecraft_providers::comfy_cloud::ORIGIN) }
    }

    pub fn is_cloud(&self) -> bool {
        self.backend == ComfyBackend::Cloud
    }

    fn supported(&self) -> bool {
        match self.backend {
            ComfyBackend::Local => !self.url.trim().is_empty(),
            ComfyBackend::Cloud => self.url.trim() == nodecraft_providers::comfy_cloud::ORIGIN,
            ComfyBackend::Unsupported => false,
        }
    }

    /// The jobs one run may send at once, within 1..=[`MAX_SERVER_JOBS`]; `None` for the usual.
    pub fn max_jobs(&self) -> Option<usize> {
        self.max_jobs.map(|n| usize::try_from(n.clamp(1, MAX_SERVER_JOBS)).unwrap_or(1))
    }
}

#[cfg(test)]
#[path = "settings/hosted_profile_tests.rs"]
mod hosted_profile_tests;

/// Why `name` can't name a ComfyUI server, or `Ok` when it can: 1 to [`MAX_SERVER_NAME`]
/// characters, no control characters, no space at either end.
pub fn check_server_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("a ComfyUI server needs a name");
    }
    if name.chars().count() > MAX_SERVER_NAME {
        return Err("a ComfyUI server's name is at most 64 characters");
    }
    if name.chars().any(char::is_control) || name.trim() != name {
        return Err("a ComfyUI server's name can't hold control characters or start or end with a space");
    }
    Ok(())
}

/// A name for the server at `url`: its host and port, such as `127.0.0.1:8188`.
pub fn server_name_for(url: &str) -> String {
    let rest = url.trim().split_once("://").map_or(url.trim(), |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // Never a user name or password, which belong in the keychain.
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let name: String = host.chars().filter(|c| !c.is_control() && !c.is_whitespace()).take(MAX_SERVER_NAME).collect();
    if name.is_empty() { "ComfyUI".to_owned() } else { name }
}

impl ProviderSettings {
    /// One ComfyUI server at `url`, named by [`server_name_for`] and the default.
    pub fn with_comfyui(url: &str, install_salt: &str) -> Self {
        let name = server_name_for(url);
        Self { comfyui: vec![ComfyServer::new(&name, url)], comfyui_default: Some(name), install_salt: install_salt.to_owned(), ..Self::default() }
    }

    /// The ComfyUI servers to use, in order: at most [`MAX_COMFY_SERVERS`], each with a good name
    /// and an address; a name used twice keeps its first entry.
    pub fn comfy_servers(&self) -> Vec<&ComfyServer> {
        let mut seen = std::collections::BTreeSet::new();
        self.comfyui
            .iter()
            .filter(|server| check_server_name(&server.name).is_ok() && server.supported())
            .filter(|server| seen.insert(server.name.as_str()))
            .take(MAX_COMFY_SERVERS)
            .collect()
    }

    /// The ComfyUI server called `name`.
    pub fn comfy_server(&self, name: &str) -> Option<&ComfyServer> {
        self.comfy_servers().into_iter().find(|server| server.name == name)
    }

    /// The server cards follow: the one `comfyui_default` names, or else the first.
    pub fn default_comfy(&self) -> Option<&ComfyServer> {
        let servers = self.comfy_servers();
        let named = self.comfyui_default.as_deref().and_then(|name| servers.iter().copied().find(|server| server.name == name));
        named.or_else(|| servers.first().copied())
    }

    /// Creates the install salt if there isn't one yet (32 random bytes as hex). `Ok(true)` when
    /// it was created, so the host saves the settings.
    pub fn ensure_install_salt(&mut self) -> Result<bool, nodecraft_types::Error> {
        if !self.install_salt.trim().is_empty() {
            return Ok(false);
        }
        self.install_salt = crate::execution_identity::nonce()?.iter().map(|b| format!("{b:02x}")).collect();
        Ok(true)
    }
}

/// Sharing a project live (#698).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShareSettings {
    /// The relay `share.start` shares through when it isn't given one, such as
    /// `wss://relay.example`; `nodecraft-cli relay` runs one.
    pub relay: Option<String>,
    /// What this person is called to the others in a room they own ([`crate::live_cmds`]).
    pub name: Option<String>,
}

impl craft_settings::Settings for NodeCraftSettings {
    const APP_ID: &'static str = crate::build_info::CHANNEL.settings_name();
    const SCHEMA_VERSION: u32 = 2;
    const PORTABLE_MARKERS: &'static [&'static str] = &["portable.txt"];
    const PORTABLE_DIR: &'static str = crate::build_info::CHANNEL.portable_dir();

    fn migrate(from: u32, doc: &mut DocumentMut) -> Result<(), MigrateError> {
        // Add a step for each version, with a test reading a file of the version before.
        if from == 1 {
            migrate_comfy_servers(doc).map_err(|message| MigrateError::new(from, message))?;
        }
        Ok(())
    }
}

/// Version 1 → 2 (#864): `[providers] comfyui_url` becomes the one `[[providers.comfyui]]`
/// server, named by its host and port, and the default.
fn migrate_comfy_servers(doc: &mut DocumentMut) -> Result<(), String> {
    let Some(providers) = doc.get_mut("providers").and_then(|item| item.as_table_like_mut()) else {
        return Ok(());
    };
    // The comment above the old key stays above the new ones.
    let comment = providers.key_mut("comfyui_url").map(|key| key.leaf_decor().clone());
    let Some(url) = providers.remove("comfyui_url") else {
        return Ok(());
    };
    let Some(address) = url.as_str().map(str::trim).filter(|address| !address.is_empty()) else {
        return Ok(());
    };
    // The entry is parsed from text, the only way to build TOML here; the name holds no quote or
    // backslash, and the address moves over as it was written.
    let name: String = server_name_for(address).chars().filter(|c| !matches!(c, '"' | '\\')).collect();
    let name = if name.is_empty() { "ComfyUI".to_owned() } else { name };
    let mut made: DocumentMut = format!("comfyui_default = \"{name}\"\n[[comfyui]]\nname = \"{name}\"\n")
        .parse()
        .map_err(|_| "the ComfyUI server's name can't be written".to_owned())?;
    let server = made.get_mut("comfyui").and_then(|servers| servers.get_mut(0)).and_then(|server| server.as_table_like_mut());
    let Some(server) = server else {
        return Err("the ComfyUI server can't be written".into());
    };
    server.insert("url", url);
    for key in ["comfyui_default", "comfyui"] {
        if let Some(item) = made.remove(key) {
            providers.insert(key, item);
        }
    }
    if let (Some(comment), Some(mut key)) = (comment, providers.key_mut("comfyui_default")) {
        *key.leaf_decor_mut() = comment;
    }
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    pub theme: Theme,
    /// How much moves; a value that is neither reads as full motion.
    #[serde(deserialize_with = "lenient_motion")]
    pub motion: Motion,
    /// How large panels, menus and dialogs are drawn (#1107), in percent; a damaged value reads
    /// as 100 % and says so.
    pub interface_size: InterfaceSize,
}

/// Colour theme of the whole app.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

/// How much the interface moves: fades, things opening and settling, the light along a wire.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Motion {
    #[default]
    Full,
    /// Everything appears at once, and nothing moves by itself.
    Less,
}

/// Anything but a known motion is full motion, rather than resetting the whole `[appearance]`
/// section.
fn lenient_motion<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Motion, D::Error> {
    let value = <serde_json::Value as Deserialize>::deserialize(deserializer)?;
    Ok(Motion::deserialize(value).unwrap_or_default())
}

/// What a plain scroll (mouse wheel, two-finger trackpad swipe) does on the canvas.
/// Pinch and ⌘/Ctrl-scroll always zoom.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScrollAction {
    /// Scroll pans the canvas (trackpad-first, the default).
    #[default]
    Pan,
    /// Vertical scroll zooms around the pointer (mouse-wheel users); horizontal scroll still pans.
    Zoom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CanvasSettings {
    pub scroll: ScrollAction,
    /// Multiplier on pinch, ⌘-scroll and scroll-to-zoom speed. Read it through
    /// [`CanvasSettings::zoom_speed`], which clamps it.
    pub zoom_speed: f32,
    /// The map of the canvas is open.
    pub minimap: bool,
}

impl Default for CanvasSettings {
    fn default() -> Self {
        Self { scroll: ScrollAction::default(), zoom_speed: 1.0, minimap: false }
    }
}

impl CanvasSettings {
    pub const MIN_ZOOM_SPEED: f32 = 0.25;
    pub const MAX_ZOOM_SPEED: f32 = 4.0;

    /// The zoom speed from the file, clamped to a usable range; 1.0 if it is not a number.
    pub fn zoom_speed(&self) -> f32 {
        if self.zoom_speed.is_finite() { self.zoom_speed.clamp(Self::MIN_ZOOM_SPEED, Self::MAX_ZOOM_SPEED) } else { 1.0 }
    }
}

/// Which provider accounts have a key in the keychain: names only, never keys. Kept here so the
/// keys panel can list them without reading every key at startup (each read can show an unlock
/// prompt).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeySettings {
    /// Read through [`KeySettings::accounts`], which drops invalid and duplicate names.
    pub accounts: Vec<String>,
    /// When an app window last saved or removed the key of an account, in milliseconds since 1970, so that
    /// the other windows read it again. It says nothing about the key.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub changed: std::collections::BTreeMap<String, u64>,
}

impl KeySettings {
    /// Most accounts listed.
    pub const MAX_ACCOUNTS: usize = 64;

    /// The valid account names from the file, without duplicates, in order, at most
    /// [`Self::MAX_ACCOUNTS`].
    pub fn accounts(&self) -> Vec<crate::secrets::Account> {
        let mut out: Vec<crate::secrets::Account> = Vec::new();
        for name in &self.accounts {
            if out.len() >= Self::MAX_ACCOUNTS {
                break;
            }
            if let Ok(account) = crate::secrets::Account::new(name)
                && !out.contains(&account)
            {
                out.push(account);
            }
        }
        out
    }

    /// Adds `account` to the list and says whether it is listed now: `false` when the list was
    /// already full, so the caller can say so (check [`Self::admits`] before writing a key). Like
    /// [`Self::forget`], adding rewrites the list from [`Self::accounts`], so invalid, duplicate
    /// and surplus names from a hand-edited file are dropped.
    pub fn remember(&mut self, account: &crate::secrets::Account) -> bool {
        let known = self.accounts();
        if known.contains(account) {
            return true;
        }
        if known.len() >= Self::MAX_ACCOUNTS {
            return false;
        }
        self.accounts = known.iter().map(|a| a.as_str().to_owned()).chain([account.as_str().to_owned()]).collect();
        true
    }

    /// Whether `account` would fit in the list, counting `reserved` (new accounts whose key is
    /// still being written) as listed already, so every write admitted this way can be remembered
    /// when it succeeds. A listed or reserved account always fits: replacing its key adds nothing.
    pub fn admits(&self, account: &crate::secrets::Account, reserved: &[crate::secrets::Account]) -> bool {
        let mut taken = self.accounts();
        if taken.contains(account) || reserved.contains(account) {
            return true;
        }
        for other in reserved {
            if !taken.contains(other) {
                taken.push(other.clone());
            }
        }
        taken.len() < Self::MAX_ACCOUNTS
    }

    /// Notes that the key of `account` was saved or removed at `now_ms`.
    pub fn note_changed(&mut self, account: &str, now_ms: u64) {
        let known: Vec<String> = self.accounts().iter().map(|a| a.as_str().to_owned()).collect();
        self.changed.retain(|name, _| name == account || known.contains(name));
        let at = self.changed.entry(account.to_owned()).or_default();
        // Told apart from the last one, whatever the clock says.
        *at = now_ms.max(at.saturating_add(1));
    }

    /// The accounts whose key is another one than it was with `before`, or may be.
    pub fn changed_since(&self, before: &Self) -> Vec<String> {
        let (old, new) = (before.accounts(), self.accounts());
        let listed = old.iter().filter(|account| !new.contains(account)).chain(new.iter().filter(|account| !old.contains(account)));
        let noted = self.changed.iter().filter(|(name, at)| before.changed.get(*name) != Some(*at)).map(|(name, _)| name.clone());
        let changed: std::collections::BTreeSet<String> = listed.map(|account| account.as_str().to_owned()).chain(noted).collect();
        changed.into_iter().collect()
    }

    /// Removes `account` from the list.
    pub fn forget(&mut self, account: &crate::secrets::Account) {
        self.accounts = self.accounts().into_iter().filter(|a| a != account).map(|a| a.as_str().to_owned()).collect();
    }
}

/// The settings folder the app uses, resolved without opening, creating or touching anything (other
/// tools, such as the CLI, use it to find files the app writes there). `None` when settings are in
/// memory only. Portable mode is judged by this executable's folder.
#[cfg(not(target_arch = "wasm32"))]
pub fn settings_dir() -> Option<std::path::PathBuf> {
    resolve(crate::build_info::CHANNEL, craft_settings::Probe::default()).dir
}

/// The variable that names the settings folder, whichever channel this is.
#[cfg(not(target_arch = "wasm32"))]
const CONFIG_DIR_VAR: &str = "NODECRAFT_CONFIG_DIR";

/// Where a build of `channel` keeps its settings.
#[cfg(not(target_arch = "wasm32"))]
fn resolve(channel: crate::build_info::Channel, probe: craft_settings::Probe) -> craft_settings::Resolved {
    use craft_settings::Settings;
    let portable = craft_settings::Portable { markers: NodeCraftSettings::PORTABLE_MARKERS, dir: channel.portable_dir() };
    let name = channel.settings_name();
    craft_settings::paths::resolve(name, &portable, &Location::Auto, &with_config_dir_var(name, probe))
}

/// `probe`, answering for the variable `craft-settings` makes from the folder's name with
/// [`CONFIG_DIR_VAR`]. Otherwise a dev build would look at `NODECRAFT_DEV_CONFIG_DIR` only, and
/// someone who isolates it as every other build would reach a real profile.
#[cfg(not(target_arch = "wasm32"))]
fn with_config_dir_var(name: &str, probe: craft_settings::Probe) -> craft_settings::Probe {
    let derived = craft_settings::paths::env_var_name(name);
    let craft_settings::Probe { env, exe_dir, platform_config_dir } = probe;
    craft_settings::Probe { env: Box::new(move |asked| env(if asked == derived { CONFIG_DIR_VAR } else { asked })), exe_dir, platform_config_dir }
}

/// The largest `config.toml` [`peek`] reads; a bigger one is ignored (defaults are used).
#[cfg(not(target_arch = "wasm32"))]
const PEEK_LIMIT: u64 = 4 << 20;

/// The app's settings as saved, read without opening a store: nothing is created, locked,
/// migrated on disk or moved aside, so other tools (the CLI) can read them while the app runs.
/// Defaults when settings are in memory only, or the file is missing, too big or unreadable; a bad
/// section falls back to its defaults, as it does in the app.
#[cfg(not(target_arch = "wasm32"))]
pub fn peek() -> NodeCraftSettings {
    settings_dir().map_or_else(NodeCraftSettings::default, |dir| peek_at(&dir))
}

/// [`peek`] in `dir`.
#[cfg(not(target_arch = "wasm32"))]
pub fn peek_at(dir: &std::path::Path) -> NodeCraftSettings {
    read_at(dir).map(|(settings, _)| settings).unwrap_or_default()
}

/// The settings saved in `dir`, and whether all of the file could be used: not when a section was
/// invalid (its defaults are given), a newer build wrote it, or nothing is in it, as when an editor or
/// a full disk cut it off. `None` without a readable file.
#[cfg(not(target_arch = "wasm32"))]
fn read_at(dir: &std::path::Path) -> Option<(NodeCraftSettings, bool)> {
    use craft_settings::migrate::Upgrade;
    let mut doc = craft_settings::document::parse(&read_text(dir)?).ok()?;
    let empty = doc.is_empty();
    // Upgraded in memory only; a failed step leaves a half-upgraded document, so use defaults.
    let upgrade = craft_settings::migrate::upgrade::<NodeCraftSettings>(&mut doc).ok()?;
    let (settings, errors) = craft_settings::document::deserialize_sections::<NodeCraftSettings>(&doc);
    Some((settings, !empty && errors.is_empty() && !matches!(upgrade, Upgrade::Newer { .. })))
}

/// The text of the settings file in `dir`, unless there is none or it is far too long to be one.
#[cfg(not(target_arch = "wasm32"))]
fn read_text(dir: &std::path::Path) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(dir.join(craft_settings::store::CONFIG_FILE)).ok()?;
    let mut text = String::new();
    file.take(PEEK_LIMIT.saturating_add(1)).read_to_string(&mut text).ok()?;
    u64::try_from(text.len()).is_ok_and(|n| n <= PEEK_LIMIT).then_some(text)
}

/// The caps on spending saved in `dir`, for a program that spends without the app (#1239). Unlike
/// [`peek_at`] it never takes what it can't read for "no cap": only a file that isn't there has none, and
/// not when a damaged one was moved out of its place and none was saved since. The error says what is wrong with which file.
#[cfg(not(target_arch = "wasm32"))]
pub fn budgets_at(dir: &std::path::Path) -> Result<BudgetSettings, nodecraft_types::Error> {
    // The app replaces the file in one step, but on Windows a reader can meet that step.
    const TRIES: u32 = 5;
    let mut tries = 1;
    loop {
        match read_budgets(dir) {
            Ok(caps) => return Ok(caps),
            Err(why) if tries >= TRIES => {
                let file = craft_settings::store::CONFIG_FILE;
                let message = format!("the saved spending caps can't be read: {file} in NodeCraft's settings folder {why}");
                return Err(nodecraft_types::Error::new(nodecraft_types::ErrorKind::Budget, message));
            }
            Err(_) => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
}

/// Whether a damaged settings file was moved aside in `dir`, or that can't be told.
#[cfg(not(target_arch = "wasm32"))]
fn moved_aside(dir: &std::path::Path) -> bool {
    let (stem, extension) = craft_settings::store::CONFIG_FILE.split_once('.').unwrap_or((craft_settings::store::CONFIG_FILE, ""));
    let start = format!("{stem}.broken-");
    match std::fs::read_dir(dir) {
        // An entry that can't be read may be one.
        Ok(mut entries) => entries.any(|entry| {
            entry.map_or(true, |entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.starts_with(&start) && name.ends_with(extension)
            })
        }),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn read_budgets(dir: &std::path::Path) -> Result<BudgetSettings, String> {
    use craft_settings::migrate::Upgrade;
    use std::io::Read;
    let file = match std::fs::File::open(dir.join(craft_settings::store::CONFIG_FILE)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return if moved_aside(dir) { Err("was damaged and moved aside, and no other was saved yet".into()) } else { Ok(BudgetSettings::default()) };
        }
        Err(error) => return Err(format!("couldn't be opened ({error})")),
    };
    let mut text = String::new();
    file.take(PEEK_LIMIT.saturating_add(1)).read_to_string(&mut text).map_err(|error| format!("couldn't be read ({error})"))?;
    if u64::try_from(text.len()).map_or(true, |n| n > PEEK_LIMIT) {
        return Err("is too large to be a settings file".into());
    }
    // One an editor or a full disk cut off, which may have held caps.
    if text.trim().is_empty() {
        return Err("is empty".into());
    }
    let mut doc = craft_settings::document::parse(&text).map_err(|_| "is damaged".to_owned())?;
    match craft_settings::migrate::upgrade::<NodeCraftSettings>(&mut doc) {
        Ok(Upgrade::Newer { .. }) => return Err("was written by a newer NodeCraft".into()),
        Ok(_) => {}
        Err(_) => return Err("couldn't be brought up to date".into()),
    }
    let (settings, errors) = craft_settings::document::deserialize_sections::<NodeCraftSettings>(&doc);
    if errors.iter().any(|error| error.section == "budgets" || error.section.starts_with("budgets.")) {
        return Err("has a [budgets] section that isn't valid".into());
    }
    Ok(settings.budgets)
}

/// Makes the install salt if `store` has none, saving it at once: ComfyUI prompt ids must stay
/// the same across restarts, so a salt is never made unless it is saved. On a read-only store
/// none is made (and ComfyUI reports itself not set up).
#[cfg(not(target_arch = "wasm32"))]
pub fn ensure_install_salt(store: &mut SettingsStore) -> Result<(), nodecraft_types::Error> {
    use nodecraft_types::{Error, ErrorKind};
    if !store.get().providers.install_salt.trim().is_empty() {
        return Ok(());
    }
    if store.is_read_only() {
        return Err(Error::new(ErrorKind::Unsupported, "settings can't be saved, so no install salt was made; ComfyUI stays off"));
    }
    let mut providers = store.get().providers.clone();
    providers.ensure_install_salt()?;
    store.update(|settings| settings.providers = providers);
    if store.flush().is_err() {
        store.update(|settings| settings.providers.install_salt.clear());
        return Err(Error::new(ErrorKind::Internal, "the install salt couldn't be saved; ComfyUI stays off"));
    }
    Ok(())
}

/// Opens the settings for `location`. Never fails; problems are in the report.
#[cfg(not(target_arch = "wasm32"))]
pub fn open(location: Location) -> (SettingsStore, LoadReport) {
    SettingsStore::open(location)
}

/// The folder of project locks all of this person's windows share, a dev build's and the
/// release's alike, or `None` when
/// `NODECRAFT_CONFIG_DIR` names the settings folder: such a profile is on its own and writes
/// nothing elsewhere, so its locks stay in it.
#[cfg(not(target_arch = "wasm32"))]
pub fn shared_project_locks() -> Option<std::path::PathBuf> {
    shared_project_locks_for(&craft_settings::Probe::default())
}
#[cfg(not(target_arch = "wasm32"))]
fn shared_project_locks_for(probe: &craft_settings::Probe) -> Option<std::path::PathBuf> {
    let own = (probe.env)(CONFIG_DIR_VAR).is_some();
    if own { None } else { nodecraft_format::project_locks::shared_folder() }
}

/// What the person is told after [`block_lost_caps`].
pub const CAPS_LOST: &str =
    "NodeCraft couldn't read its settings, so your spending caps are unknown. Nothing that costs money runs until you save them again in Budgets.";

/// Keeps a cap that can't be read from counting as no cap (#1239): when `report` says that the file or
/// its caps were lost, now or by a launch that couldn't save them again, the total cap becomes 0, which
/// blocks paid runs until a person sets the caps again. It is saved at once, for the next launch and for
/// other programs; where it can't be, they still find the damaged file moved aside. Returns whether it
/// did.
#[cfg(not(target_arch = "wasm32"))]
pub fn block_lost_caps(store: &mut SettingsStore, report: &LoadReport) -> bool {
    let unread = report.read_only.is_some() && store.get().budgets == BudgetSettings::default();
    // Cut off by a full disk or an editor, as `budgets_at` sees it too.
    let empty = store.path().and_then(|path| std::fs::metadata(path).ok()).is_some_and(|file| file.len() == 0);
    let left = store.path().is_some_and(|path| !path.exists()) && store.dir().is_some_and(moved_aside);
    let lost = unread || empty || left || report.broken_moved_to.is_some() || report.section_errors.iter().any(|error| error.section == "budgets");
    if lost {
        store.update(|settings| settings.budgets.total_usd_cents = Some(0));
        if !store.is_read_only()
            && let Err(error) = store.flush()
        {
            log::warn!("the blocked spending caps couldn't be saved yet: {error}");
        }
    }
    lost
}

/// One line per problem in `report`, for the log and a notice to the user. Empty when all is well.
pub fn describe_problems(report: &LoadReport) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(moved) = &report.broken_moved_to {
        out.push(format!("settings file was damaged and moved to {}; using defaults", moved.display()));
    }
    for e in &report.section_errors {
        let message = e.message.split_whitespace().collect::<Vec<_>>().join(" ");
        out.push(format!("settings section [{}] was invalid and reset to defaults: {message}", e.section));
    }
    if let Some(why) = &report.read_only {
        out.push(format!("settings will not be saved: {why}"));
    }
    out
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use super::*;
    use craft_settings::Source;
    use std::path::Path;

    fn open_in(dir: &Path) -> (SettingsStore, LoadReport) {
        open(Location::Dir(dir.to_path_buf()))
    }

    fn write_config(dir: &Path, text: &str) {
        std::fs::write(dir.join("config.toml"), text).unwrap();
    }

    #[test]
    fn a_mistyped_budget_cap_in_the_file_blocks_rather_than_lifting_every_cap() {
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "[budgets]\nper_call_usd_cents = 50.0\nsession_usd_cents = 700\nproject_usd_cents = 12\ntotal_usd_cents = \"9\"\n");
        let (store, _) = open_in(dir.path());
        let caps = &store.get().budgets;
        assert_eq!((caps.per_call_usd_cents, caps.session_usd_cents, caps.project_usd_cents, caps.total_usd_cents), (Some(0), Some(700), Some(12), Some(0)));
    }

    #[test]
    fn the_mcp_server_is_off_unless_turned_on_and_its_port_is_checked() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = open_in(dir.path());
        assert!(!store.get().automation.mcp_server, "off by default");
        assert_eq!(store.get().automation.mcp_port(), DEFAULT_MCP_PORT);
        drop(store);
        write_config(dir.path(), "[automation]\nmcp_server = true\nmcp_port = 5000\n");
        let (store, _) = open_in(dir.path());
        assert!(store.get().automation.mcp_server);
        assert_eq!(store.get().automation.mcp_port(), 5000);
        drop(store);
        for bad in ["mcp_port = 80", "mcp_port = 0", "mcp_port = 70000", "mcp_port = \"x\""] {
            write_config(dir.path(), &format!("[automation]\nmcp_server = true\n{bad}\n"));
            let (store, _) = open_in(dir.path());
            assert_eq!(store.get().automation.mcp_port(), DEFAULT_MCP_PORT, "{bad}");
        }
    }

    #[test]
    fn peek_reads_without_touching_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("absent");
        assert_eq!(peek_at(&missing), NodeCraftSettings::default());
        assert!(!missing.exists(), "peeking must not create the folder");
        write_config(dir.path(), "[providers]\ncomfyui_url = \"http://127.0.0.1:8188\"\n[canvas]\nzoom = \"not a table\"\n");
        let before = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
        let peeked = peek_at(dir.path());
        assert_eq!(peeked.providers.default_comfy().map(|server| server.url.as_str()), Some("http://127.0.0.1:8188"));
        let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, vec![std::ffi::OsString::from("config.toml")], "nothing is moved aside, backed up or locked");
        assert_eq!(std::fs::read_to_string(dir.path().join("config.toml")).unwrap(), before);
        write_config(dir.path(), "this is [not toml");
        assert_eq!(peek_at(dir.path()), NodeCraftSettings::default());
        assert!(dir.path().join("config.toml").exists(), "a damaged file stays where it is");
    }

    #[test]
    fn caps_that_cant_be_read_are_never_no_caps() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(budgets_at(&dir.path().join("absent")).unwrap(), BudgetSettings::default());
        assert_eq!(budgets_at(dir.path()).unwrap(), BudgetSettings::default(), "nothing was ever saved");
        write_config(dir.path(), "schema_version = 2\n[canvas]\nscroll = 3\n[budgets]\ntotal_usd_cents = 500\n");
        assert_eq!(budgets_at(dir.path()).unwrap().total_usd_cents, Some(500), "another section's fault doesn't matter");
        for (text, why) in [
            ("", "is empty"),
            (" \n", "is empty"),
            ("[budgets\ntotal", "is damaged"),
            ("schema_version = 2\nbudgets = 3\n", "[budgets] section"),
            ("schema_version = 999\n[budgets]\ntotal_usd_cents = 500\n", "newer NodeCraft"),
        ] {
            write_config(dir.path(), text);
            let error = budgets_at(dir.path()).unwrap_err();
            assert!(error.message.contains(why) && error.message.contains("config.toml"), "{text:?}: {}", error.message);
        }
        write_config(dir.path(), "schema_version = 2\n[budgets]\ntotal_usd_cents = \"5\"\n");
        assert_eq!(budgets_at(dir.path()).unwrap().total_usd_cents, Some(0), "a cap that isn't a number blocks");
        std::fs::remove_file(dir.path().join("config.toml")).unwrap();
        std::fs::create_dir(dir.path().join("config.toml")).unwrap();
        assert!(budgets_at(dir.path()).is_err());
    }

    #[test]
    fn first_run_uses_defaults_and_writes_the_file_on_flush() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, report) = open_in(dir.path());
        assert_eq!(report.source, Source::Defaults);
        assert!(describe_problems(&report).is_empty());
        assert_eq!(store.get(), &NodeCraftSettings::default());
        store.flush().unwrap();
        let text = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("schema_version = 2"), "{text}");
        assert!(text.contains("theme = \"dark\""), "{text}");
        assert!(text.contains("scroll = \"pan\""), "{text}");
    }

    #[test]
    fn changes_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, _) = open_in(dir.path());
        assert!(store.update(|s| {
            s.appearance.theme = Theme::Light;
            s.canvas.scroll = ScrollAction::Zoom;
            s.canvas.zoom_speed = 2.0;
        }));
        store.flush().unwrap();
        let (again, report) = open_in(dir.path());
        assert_eq!(report.source, Source::File);
        assert_eq!(again.get().appearance.theme, Theme::Light);
        assert_eq!(again.get().canvas.scroll, ScrollAction::Zoom);
        assert_eq!(again.get().canvas.zoom_speed(), 2.0);
    }

    #[test]
    fn video_tools_need_two_absolute_paths() {
        let dir = tempfile::tempdir().unwrap();
        let ffmpeg = dir.path().join("ffmpeg");
        let ffprobe = dir.path().join("ffprobe");
        write_config(dir.path(), &format!("schema_version = 1\n[media]\nffmpeg = '{}'\nffprobe = '{}'\n", ffmpeg.display(), ffprobe.display()));
        let (store, report) = open_in(dir.path());
        assert!(describe_problems(&report).is_empty(), "{report:?}");
        assert_eq!(store.get().media.tools(), Some((ffmpeg.as_path(), ffprobe.as_path())));
        let relative = MediaSettings { ffmpeg: Some("ffmpeg".into()), ffprobe: Some(ffprobe.clone()) };
        assert_eq!(relative.tools(), None);
        assert_eq!(MediaSettings { ffmpeg: Some(ffmpeg), ffprobe: None }.tools(), None);
    }

    #[test]
    fn hand_edits_and_unknown_keys_survive_a_save() {
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "schema_version = 1\n# my comment\n[appearance]\ntheme = \"light\"\nfuture_key = 3\n\n[plugins]\nx = true\n");
        let (mut store, report) = open_in(dir.path());
        assert!(describe_problems(&report).is_empty(), "{report:?}");
        assert_eq!(store.get().appearance.theme, Theme::Light);
        store.update(|s| s.canvas.scroll = ScrollAction::Zoom);
        store.flush().unwrap();
        let text = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
        for kept in ["# my comment", "future_key = 3", "[plugins]", "scroll = \"zoom\""] {
            assert!(text.contains(kept), "{kept} missing from:\n{text}");
        }
    }

    #[test]
    fn a_damaged_file_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "this is [[[ not toml");
        let (store, report) = open_in(dir.path());
        assert_eq!(store.get(), &NodeCraftSettings::default());
        let moved = report.broken_moved_to.clone().expect("damaged file moved aside");
        assert!(moved.exists());
        let problems = describe_problems(&report);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("damaged"), "{problems:?}");
    }

    #[test]
    fn caps_lost_with_a_damaged_or_newer_file_block_paid_runs_until_they_are_set_again() {
        let capped = "[budgets]\ntotal_usd_cents = 500\n";
        for (text, blocks) in [
            ("".to_owned(), true),
            (format!("schema_version = 2\n{capped}"), false),
            (format!("schema_version = 2\n[canvas]\nscroll = 3\n{capped}"), false),
            (format!("this is [[[ not toml\n{capped}"), true),
            ("schema_version = 2\nbudgets = 3\n".to_owned(), true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            write_config(dir.path(), &text);
            let (mut store, report) = open_in(dir.path());
            assert_eq!(block_lost_caps(&mut store, &report), blocks, "{text:?}: {report:?}");
            let total = store.get().budgets.total_usd_cents;
            assert_eq!(total == Some(0), blocks, "{text:?}: {total:?}");
            store.flush().unwrap();
            assert_eq!(budgets_at(dir.path()).unwrap().total_usd_cents, total, "the other programs are held to it too: {text:?}");
        }
        let dir = tempfile::tempdir().unwrap();
        let (mut store, report) = open_in(dir.path());
        assert!(!block_lost_caps(&mut store, &report), "a first start has no caps to lose");
        write_config(dir.path(), &format!("schema_version = 999\n{capped}"));
        let (mut store, report) = open_in(dir.path());
        block_lost_caps(&mut store, &report);
        assert!(store.get().budgets.total_usd_cents.is_some(), "{report:?}");
    }

    /// The app may be stopped, or the disk full, before the blocked caps are saved: the damaged file is
    /// out of its place then, and no file is in it.
    #[test]
    fn caps_moved_aside_with_a_damaged_file_stay_lost_until_a_file_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "schema_version = 2\n[budgets\ntotal_usd_cents = 500\n");
        let (store, report) = open_in(dir.path());
        assert!(report.broken_moved_to.is_some());
        drop(store);
        assert!(!dir.path().join("config.toml").exists(), "nothing took its place");
        let error = budgets_at(dir.path()).unwrap_err();
        assert!(error.message.contains("moved aside"), "{}", error.message);
        // The next launch finds no file at all, and blocks as the first one did; that is saved at once.
        let (mut store, report) = open_in(dir.path());
        assert!(report.broken_moved_to.is_none());
        assert!(block_lost_caps(&mut store, &report));
        drop(store);
        assert_eq!(budgets_at(dir.path()).unwrap().total_usd_cents, Some(0));
        // The person saves caps: the copy that lies there still says nothing about them.
        let (mut store, report) = open_in(dir.path());
        assert!(!block_lost_caps(&mut store, &report));
        store.update(|settings| settings.budgets.total_usd_cents = Some(700));
        store.flush().unwrap();
        assert_eq!(budgets_at(dir.path()).unwrap().total_usd_cents, Some(700));
        let (mut store, report) = open_in(dir.path());
        assert!(!block_lost_caps(&mut store, &report));
        assert_eq!(store.get().budgets.total_usd_cents, Some(700));
    }

    #[test]
    fn a_bad_section_falls_back_without_losing_the_others() {
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "schema_version = 1\n[appearance]\ntheme = \"purple\"\n[canvas]\nscroll = \"zoom\"\n");
        let (store, report) = open_in(dir.path());
        assert_eq!(store.get().appearance.theme, Theme::Dark);
        assert_eq!(store.get().canvas.scroll, ScrollAction::Zoom);
        assert_eq!(report.section_errors.len(), 1);
        let problems = describe_problems(&report);
        assert!(problems[0].contains("[appearance]"));
        assert!(!problems[0].contains('\n'), "one line per problem: {problems:?}");
    }

    #[test]
    fn motion_is_kept_and_a_bad_value_costs_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "schema_version = 1\n[appearance]\ntheme = \"light\"\nmotion = \"less\"\n");
        let (mut store, report) = open_in(dir.path());
        assert_eq!(store.get().appearance.motion, Motion::Less);
        assert!(report.section_errors.is_empty());
        store.update(|settings| settings.appearance.motion = Motion::Full);
        store.flush().unwrap();
        assert_eq!(open_in(dir.path()).0.get().appearance.motion, Motion::Full);
        for bad in ["\"none\"", "3", "true", "[]"] {
            write_config(dir.path(), &format!("schema_version = 1\n[appearance]\ntheme = \"light\"\nmotion = {bad}\ninterface_size = 150\n"));
            let (store, report) = open_in(dir.path());
            let appearance = &store.get().appearance;
            assert_eq!((appearance.motion, appearance.theme, appearance.interface_size.percent()), (Motion::Full, Theme::Light, 150), "{bad}");
            assert!(report.section_errors.is_empty(), "{bad}");
        }
    }

    #[test]
    fn hostile_zoom_speed_is_clamped() {
        let speed = |v: f32| CanvasSettings { zoom_speed: v, ..CanvasSettings::default() }.zoom_speed();
        assert_eq!(speed(1.5), 1.5);
        assert_eq!(speed(1e9), CanvasSettings::MAX_ZOOM_SPEED);
        assert_eq!(speed(-3.0), CanvasSettings::MIN_ZOOM_SPEED);
        assert_eq!(speed(0.0), CanvasSettings::MIN_ZOOM_SPEED);
        assert_eq!(speed(f32::NAN), 1.0);
        assert_eq!(speed(f32::INFINITY), 1.0);

        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "schema_version = 1\n[canvas]\nzoom_speed = nan\n");
        let (store, _) = open_in(dir.path());
        assert_eq!(store.get().canvas.zoom_speed(), 1.0);
    }

    #[test]
    fn a_newer_schema_is_read_but_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "schema_version = 99\n[appearance]\ntheme = \"light\"\n");
        let (mut store, report) = open_in(dir.path());
        assert_eq!(store.get().appearance.theme, Theme::Light);
        assert!(report.read_only.is_some(), "a file from a newer build is not overwritten: {report:?}");
        assert!(store.flush().is_err());
        let text = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.starts_with("schema_version = 99"));
    }

    #[test]
    fn portable_marker_puts_settings_beside_the_executable() {
        let exe = tempfile::tempdir().unwrap();
        std::fs::write(exe.path().join("portable.txt"), "").unwrap();
        let probe =
            craft_settings::Probe { env: Box::new(|_| None), exe_dir: Some(exe.path().to_path_buf()), platform_config_dir: Some(exe.path().join("platform")) };
        let shared = nodecraft_format::project_locks::shared_folder();
        assert_eq!(shared_project_locks_for(&probe), shared, "a portable copy may open the same projects");
        let (store, report) = SettingsStore::open_with(OpenOptions::new(Location::Auto).probe(probe));
        assert_eq!(store.dir(), Some(exe.path().join("config").as_path()), "{report:?}");
    }

    #[test]
    fn config_dir_variable_and_isolation() {
        let target = tempfile::tempdir().unwrap();
        let t = target.path().to_path_buf();
        let probe = craft_settings::Probe {
            env: Box::new(move |name| (name == "NODECRAFT_CONFIG_DIR").then(|| t.clone().into_os_string())),
            exe_dir: None,
            platform_config_dir: None,
        };
        assert_eq!(shared_project_locks_for(&probe), None, "a profile of its own writes nothing elsewhere");
        let (store, _) = SettingsStore::open_with(OpenOptions::new(Location::Auto).probe(probe));
        assert_eq!(store.dir(), Some(target.path()));

        let probe =
            craft_settings::Probe { env: Box::new(|name| (name == "NODECRAFT_CONFIG_DIR").then(Default::default)), exe_dir: None, platform_config_dir: None };
        let (store, _) = SettingsStore::open_with(OpenOptions::new(Location::Auto).probe(probe));
        assert!(!store.is_persistent(), "an empty NODECRAFT_CONFIG_DIR keeps settings in memory");
    }

    #[test]
    fn each_channel_has_its_own_folder_and_the_same_variable() {
        use crate::build_info::Channel;
        let base = tempfile::tempdir().unwrap();
        let probe = |value: Option<&str>| {
            let value = value.map(std::ffi::OsString::from);
            craft_settings::Probe {
                env: Box::new(move |name| value.clone().filter(|_| name == "NODECRAFT_CONFIG_DIR")),
                exe_dir: Some(base.path().join("bin")),
                platform_config_dir: Some(base.path().to_path_buf()),
            }
        };
        for (channel, folder) in [(Channel::Release, "nodecraft"), (Channel::Dev, "nodecraft-dev")] {
            assert_eq!(resolve(channel, probe(None)).dir, Some(base.path().join(folder)));
            assert_eq!(resolve(channel, probe(Some("/isolated"))).dir, Some("/isolated".into()), "{channel:?} honours the variable");
            assert_eq!(resolve(channel, probe(Some(""))).dir, None, "{channel:?} keeps settings in memory");
        }
        std::fs::create_dir(base.path().join("bin")).unwrap();
        std::fs::write(base.path().join("bin").join("portable.txt"), "").unwrap();
        // Both apps beside one marker, as in ~/Applications: portable, and still apart.
        for (channel, folder) in [(Channel::Release, "config"), (Channel::Dev, "config-dev")] {
            assert_eq!(resolve(channel, probe(None)).dir, Some(base.path().join("bin").join(folder)));
        }
        assert_eq!(<NodeCraftSettings as craft_settings::Settings>::PORTABLE_DIR, crate::build_info::CHANNEL.portable_dir(), "the store's is the same");
        assert_eq!(std::fs::read_dir(base.path()).unwrap().count(), 1, "the platform folder isn't touched");
    }

    #[test]
    fn key_accounts_are_names_only_and_bounded() {
        let mut keys = KeySettings {
            accounts: vec!["openai".into(), "OpenAI".into(), "openai".into(), "comfyui:gpu:8188".into(), "has space".into()],
            ..Default::default()
        };
        let names: Vec<String> = keys.accounts().iter().map(|a| a.as_str().to_owned()).collect();
        assert_eq!(names, ["openai", "comfyui:gpu:8188"], "invalid and duplicate names are dropped");
        let anthropic = crate::secrets::Account::new("anthropic").unwrap();
        keys.remember(&anthropic);
        keys.remember(&anthropic);
        assert_eq!(keys.accounts().len(), 3);
        keys.forget(&anthropic);
        assert_eq!(keys.accounts().len(), 2);
        let mut many = KeySettings { accounts: (0..100).map(|i| format!("p{i}")).collect(), ..Default::default() };
        assert_eq!(many.accounts().len(), KeySettings::MAX_ACCOUNTS);
        assert!(!many.remember(&anthropic));
        assert!(!many.accounts().contains(&anthropic), "the list is full");
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "schema_version = 1\n[keys]\naccounts = [\"openai\"]\n");
        let (store, _) = open_in(dir.path());
        assert_eq!(store.get().keys.accounts().len(), 1);
    }

    #[test]
    fn key_capacity_counts_writes_in_flight_and_allows_replacements() {
        let account = |name: &str| crate::secrets::Account::new(name).unwrap();
        let names = |n: usize| KeySettings { accounts: (0..n).map(|i| format!("p{i}")).collect(), ..Default::default() };
        let max = KeySettings::MAX_ACCOUNTS;
        // One short of full: exactly one new account fits, and is then remembered.
        let mut keys = names(max - 1);
        assert!(keys.admits(&account("openai"), &[]));
        assert!(!keys.admits(&account("openai"), &[account("fal")]), "a save in flight holds the last place");
        assert!(keys.admits(&account("fal"), &[account("fal")]), "the reserved account itself still fits");
        assert!(keys.admits(&account("p0"), &[account("fal")]), "replacing a listed key adds nothing");
        assert!(keys.admits(&account("openai"), &[account("p3")]), "a listed account reserves nothing extra");
        assert!(keys.remember(&account("openai")));
        assert_eq!(keys.accounts().len(), max);
        // Full: only replacements.
        assert!(!keys.admits(&account("fal"), &[]));
        assert!(keys.admits(&account("p1"), &[]));
        assert!(keys.remember(&account("openai")), "already listed");
        assert!(!keys.remember(&account("fal")));
        // One over (a hand-edited file): the surplus is not listed and nothing new fits.
        let over = names(max + 1);
        assert!(!over.admits(&account("fal"), &[]));
        assert!(!over.admits(&account(&format!("p{max}")), &[]), "the surplus name isn't listed");
        assert!(over.admits(&account("p0"), &[]));
    }

    #[test]
    fn the_install_salt_is_made_once_and_kept() {
        let mut providers = ProviderSettings::default();
        assert!(providers.ensure_install_salt().unwrap());
        let salt = providers.install_salt.clone();
        assert_eq!(salt.len(), 64);
        assert!(!providers.ensure_install_salt().unwrap());
        assert_eq!(providers.install_salt, salt);
        let dir = tempfile::tempdir().unwrap();
        let (mut store, _) = open_in(dir.path());
        assert!(store.update(|s| s.providers = providers.clone()));
        store.flush().unwrap();
        assert_eq!(open_in(dir.path()).0.get().providers, providers);
        let old = tempfile::tempdir().unwrap();
        write_config(old.path(), "schema_version = 1\n[keys]\naccounts = [\"openai\"]\n");
        assert_eq!(open_in(old.path()).0.get().providers, ProviderSettings::default(), "a file without [providers] still loads");
        // The store-level helper saves at once (no deferred write to lose in a crash).
        let fresh = tempfile::tempdir().unwrap();
        let (mut store, _) = open_in(fresh.path());
        ensure_install_salt(&mut store).unwrap();
        let salt = store.get().providers.install_salt.clone();
        assert_eq!(salt.len(), 64);
        let on_disk = std::fs::read_to_string(fresh.path().join("config.toml")).unwrap();
        assert!(on_disk.contains(&salt), "saved before returning");
        ensure_install_salt(&mut store).unwrap();
        assert_eq!(store.get().providers.install_salt, salt);
    }

    /// #864: a version-1 file's one ComfyUI address becomes the default of a list of servers.
    #[test]
    fn the_comfyui_address_becomes_the_default_server() {
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "schema_version = 1\n[providers]\n# mine\ncomfyui_url = 'http://gpu-box:8188/'\ninstall_salt = \"s\"\n");
        let (mut store, report) = open_in(dir.path());
        assert_eq!(report.migrated_from, Some(1), "{report:?}");
        let providers = store.get().providers.clone();
        assert_eq!(providers.comfyui, [ComfyServer::new("gpu-box:8188", "http://gpu-box:8188/")]);
        assert_eq!(providers.default_comfy().map(|server| server.name.as_str()), Some("gpu-box:8188"));
        assert_eq!(providers.install_salt, "s");
        store.flush().unwrap();
        let text = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
        // Arrays are rewritten whole on saving, so the list comes back inline.
        assert!(!text.contains("comfyui_url") && text.contains("comfyui = [") && text.contains("# mine\ncomfyui_default"), "{text}");
        let (store, _) = open_in(dir.path());
        assert_eq!(store.get().providers, providers, "reads back the same");

        // No address, or a blank one, leaves no server.
        for file in ["schema_version = 1\n[providers]\ninstall_salt = \"s\"\n", "schema_version = 1\n[providers]\ncomfyui_url = ' '\n"] {
            let dir = tempfile::tempdir().unwrap();
            write_config(dir.path(), file);
            let (store, report) = open_in(dir.path());
            assert!(report.section_errors.is_empty(), "{report:?}");
            assert!(store.get().providers.comfyui.is_empty());
        }
    }

    /// Custom base URLs (#960) are read by provider. A hand-edited entry that isn't text, a key
    /// spelled like a provider's, or a value that isn't a table is kept as written and refuses
    /// its provider rather than leaving it at its default host; `[providers]` isn't reset, and
    /// saving writes them back unchanged.
    #[test]
    fn custom_base_urls_are_read_leniently_refuse_when_unreadable_and_are_saved() {
        use crate::custom_endpoints::{BaseUrlEntry, base_url};
        let dir = tempfile::tempdir().unwrap();
        write_config(
            dir.path(),
            "schema_version = 2\n[providers]\ninstall_salt = \"s\"\nlitellm_url = \"http://127.0.0.1:4000\"\n[providers.base_urls]\nopenai = \"http://127.0.0.1:4000/v1\"\nanthropic = 3\nOpenAI_Images = \"https://x.example/v1\"\nbedrock = \"https://x.example\"\n",
        );
        let (mut store, report) = open_in(dir.path());
        assert!(report.section_errors.is_empty(), "{report:?}");
        let providers = store.get().providers.clone();
        assert_eq!(providers.base_urls.get("openai").and_then(BaseUrlEntry::text), Some("http://127.0.0.1:4000/v1"));
        assert_eq!(providers.base_urls.get("anthropic"), Some(&BaseUrlEntry::Unreadable(serde_json::json!(3))));
        assert_eq!(providers.litellm_url.as_deref(), Some("http://127.0.0.1:4000"), "the rest of the section is kept");
        assert!(base_url(&providers, "openai").unwrap().is_some());
        assert!(base_url(&providers, "anthropic").is_err(), "a number refuses Anthropic, never its default host");
        assert!(base_url(&providers, "openai-images").is_err(), "a misspelled key refuses the provider it reads as");
        store.update(|settings| {
            settings.providers.base_urls.insert("openai".into(), "https://proxy.example/v1".into());
        });
        store.flush().unwrap();
        let (store, _) = open_in(dir.path());
        let saved = &store.get().providers;
        assert_eq!(saved.base_urls.get("openai").and_then(BaseUrlEntry::text), Some("https://proxy.example/v1"));
        assert_eq!(saved.base_urls.get("anthropic"), Some(&BaseUrlEntry::Unreadable(serde_json::json!(3))), "kept as written");
        assert_eq!(saved.base_urls.get("bedrock").and_then(BaseUrlEntry::text), Some("https://x.example"), "unknown keys are kept");
        // TOML `nan` and `inf` read as unreadable, never as unset, and are saved back readable.
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "schema_version = 2\n[providers]\ninstall_salt = \"s\"\n[providers.base_urls]\nopenai = nan\nanthropic = inf\n");
        let (mut store, report) = open_in(dir.path());
        assert!(report.section_errors.is_empty(), "{report:?}");
        for provider in ["openai", "anthropic"] {
            assert!(base_url(&store.get().providers, provider).is_err(), "{provider}");
        }
        store.update(|settings| settings.providers.install_salt = "t".into());
        store.flush().unwrap();
        let (store, report) = open_in(dir.path());
        assert!(report.section_errors.is_empty(), "{report:?}");
        assert_eq!(store.get().providers.install_salt, "t");
        assert!(base_url(&store.get().providers, "openai").is_err(), "still refused after a save");
        // More entries than are read refuse every provider, whichever were cut.
        let dir = tempfile::tempdir().unwrap();
        let many: String = (0..70).map(|n| format!("zz{n:02} = \"https://x.example\"\n")).collect();
        write_config(dir.path(), &format!("schema_version = 2\n[providers]\ninstall_salt = \"s\"\n[providers.base_urls]\n{many}"));
        let (store, report) = open_in(dir.path());
        assert!(report.section_errors.is_empty(), "{report:?}");
        for entry in crate::custom_endpoints::PROVIDERS {
            assert!(base_url(&store.get().providers, entry.provider).is_err(), "{}", entry.provider);
        }
        // A value that isn't a table refuses every provider.
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "schema_version = 2\n[providers]\ninstall_salt = \"s\"\nbase_urls = \"https://x.example\"\n");
        let (store, report) = open_in(dir.path());
        assert!(report.section_errors.is_empty(), "{report:?}");
        assert_eq!(store.get().providers.install_salt, "s");
        for entry in crate::custom_endpoints::PROVIDERS {
            assert!(base_url(&store.get().providers, entry.provider).is_err(), "{}", entry.provider);
        }
    }

    /// A hand-edited job cap that's out of range or not a number never resets `[providers]`.
    #[test]
    fn a_bad_job_cap_is_clamped_or_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let servers = [("a", "-1"), ("b", "\"3\""), ("c", "999"), ("d", "true"), ("e", "99999999999")]
            .map(|(name, jobs)| format!("[[providers.comfyui]]\nname = \"{name}\"\nurl = \"http://{name}:1\"\nmax_jobs = {jobs}\n"));
        write_config(dir.path(), &format!("schema_version = 2\n[providers]\ninstall_salt = \"s\"\n{}", servers.concat()));
        let (store, report) = open_in(dir.path());
        assert!(report.section_errors.is_empty(), "{report:?}");
        let caps: Vec<_> = store.get().providers.comfyui.iter().map(|server| server.max_jobs).collect();
        assert_eq!(caps, [Some(1), Some(3), Some(MAX_SERVER_JOBS), None, Some(MAX_SERVER_JOBS)]);
        assert_eq!(store.get().providers.install_salt, "s");
    }

    #[test]
    fn bad_or_repeated_servers_are_skipped_and_the_first_is_the_default() {
        let mut settings = ProviderSettings {
            comfyui: vec![
                ComfyServer::new("", "http://a:1"),
                ComfyServer::new("local", "http://127.0.0.1:8188"),
                ComfyServer::new("gpu", " "),
                ComfyServer::new("local", "http://other:8188"),
                ComfyServer { max_jobs: Some(0), ..ComfyServer::new("gpu", "http://gpu:8188") },
                ComfyServer::new(" padded", "http://p:1"),
            ],
            ..ProviderSettings::default()
        };
        let names: Vec<&str> = settings.comfy_servers().iter().map(|server| server.name.as_str()).collect();
        assert_eq!(names, ["local", "gpu"]);
        assert_eq!(settings.comfy_server("local").map(|server| server.url.as_str()), Some("http://127.0.0.1:8188"));
        assert_eq!(settings.comfy_server("gpu").and_then(ComfyServer::max_jobs), Some(1), "at least one job");
        assert_eq!(settings.default_comfy().map(|server| server.name.as_str()), Some("local"));
        settings.comfyui_default = Some("gpu".into());
        assert_eq!(settings.default_comfy().map(|server| server.name.as_str()), Some("gpu"));
        settings.comfyui_default = Some("gone".into());
        assert_eq!(settings.default_comfy().map(|server| server.name.as_str()), Some("local"));
        assert_eq!(server_name_for("https://me:pw@box.example:443/comfy"), "box.example:443", "no credentials in a name");
        assert_eq!(server_name_for("::"), "::");
        assert_eq!(server_name_for(""), "ComfyUI");
    }

    #[test]
    fn azure_endpoint_survives_settings_roundtrip_and_legacy_comfy_migration() {
        for legacy in ["", "comfyui_url = 'http://localhost:8188'\n"] {
            let dir = tempfile::tempdir().unwrap();
            write_config(dir.path(), &format!("[providers]\n{legacy}azure_openai_url = 'https://demo.openai.azure.com/openai/v1'\n"));
            let (store, report) = open_in(dir.path());
            assert!(report.section_errors.is_empty(), "{report:?}");
            let settings = store.get().providers.clone();
            assert_eq!(settings.azure_openai_url.as_deref(), Some("https://demo.openai.azure.com/openai/v1"));
            let restored: ProviderSettings = serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
            assert_eq!(restored, settings);
        }
    }

    #[test]
    fn bedrock_region_and_google_cloud_location_survive_settings_roundtrip_and_legacy_comfy_migration() {
        for legacy in ["", "comfyui_url = 'http://localhost:8188'\n"] {
            let dir = tempfile::tempdir().unwrap();
            write_config(dir.path(), &format!("[providers]\n{legacy}bedrock_region = 'us-west-2'\ngoogle_cloud_location = 'europe-west4'\n"));
            let (store, report) = open_in(dir.path());
            assert!(report.section_errors.is_empty(), "{report:?}");
            let settings = store.get().providers.clone();
            assert_eq!(settings.bedrock_region.as_deref(), Some("us-west-2"));
            assert_eq!(settings.google_cloud_location.as_deref(), Some("europe-west4"));
            let restored: ProviderSettings = serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
            assert_eq!(restored, settings);
        }
    }
}
