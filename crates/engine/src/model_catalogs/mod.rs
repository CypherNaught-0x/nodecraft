//! The models a LiteLLM server lists, read at run time and added to the generation catalog next to
//! the curated ones (#1270).
//!
//! - **Where from.** `GET /v1/models` on the server set as `[providers] litellm_url`, with the
//!   optional `litellm` key: the names that key may use. Names only, so `GET /model/info` and, where
//!   the key may not read that or it leaves a kind out, `GET /model_group/info` say what each model
//!   makes. A model whose kind neither says is told by its name ([`listing`]).
//! - **Flow.** `models.catalog_refresh` asks the host's [`SERVICE`], which runs [`fetch`] off the
//!   UI thread; [`finish`] publishes a new catalog snapshot, as plugins do. A server that can't be
//!   read keeps the models read from it before; those of another server go.
//! - **Untrusted.** Replies are bounded, never redirected, and each entry is checked on its own. The
//!   server's name for a model is sent back to it unchanged; its catalog id is `litellm.<name>`.
//! - **What runs them.** Chat on the `litellm` adapter, images on `litellm-images`. Both go to the
//!   LiteLLM server with its key, never to OpenAI.
//! - **Cost.** Priced by usage: a run needs the unknown-price consent and is charged what the server
//!   reports. A price it lists is shown in the model's description and never quoted.
//!
//! Nothing here is saved: listed models last as long as the session and are read again at start.
mod listing;
mod price;
#[cfg(test)]
mod tests;

use crate::commands::{CommandSpec, Context, Effect, Phase, params};
use crate::provider_setup::HostEnv;
use crate::session::Session;
pub use listing::Models;
use nodecraft_catalog::ModelDescriptor;
use nodecraft_providers::base_url::ServerUrl;
use nodecraft_providers::secrets::{Account, Secret};
use nodecraft_providers::{HttpRequest, litellm_images};
use nodecraft_types::{Error, ErrorKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The host service that reads the list.
pub const SERVICE: &str = "models.catalog_fetch";
/// The adapters whose models only come from a list.
pub const LISTED_PROVIDERS: [&str; 2] = ["litellm", litellm_images::ID];
/// Most listed models offered at once, whatever the catalog would hold.
const MAX_LISTED: usize = 640;
/// The largest list read.
const MAX_REPLY_BYTES: usize = 16 * 1024 * 1024;
const TIMEOUT_MS: u64 = 20_000;

/// The LiteLLM server's root as it is kept: people paste the address with `/v1` too, which the
/// adapters add themselves. `Ok(None)` for blank text.
pub fn server_root(text: &str) -> Result<Option<String>, Error> {
    let trimmed = text.trim().trim_end_matches('/');
    let root = trimmed.strip_suffix("/v1").unwrap_or(trimmed).trim_end_matches('/');
    if root.is_empty() {
        return if trimmed.is_empty() { Ok(None) } else { Err(bad_address()) };
    }
    ServerUrl::parse(root).map(|url| Some(url.as_str().to_owned())).map_err(|_| bad_address())
}

fn bad_address() -> Error {
    Error::new(
        ErrorKind::InvalidInput,
        "enter the LiteLLM server's address, such as https://litellm.example.com, without a user name, password, query or fragment",
    )
}

/// What reading the server found.
#[derive(Clone, Debug)]
pub enum Listing {
    Listed(Models),
    /// No address is set: its models go.
    Off,
    /// The models read from this server before stay.
    Failed(Error),
}

/// What [`fetch`] read, and from which server.
#[derive(Clone, Debug)]
pub struct Fetched {
    pub server: Option<String>,
    pub listing: Listing,
}

/// What a refresh did, as `models.catalog_status` says it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub id: u64,
    /// Whether a server is set up.
    pub configured: bool,
    /// Models offered now, by what they make.
    pub text: usize,
    pub image: usize,
    /// Listed models of kinds no card runs through LiteLLM.
    pub skipped: usize,
    /// Of those offered, how many had their kind told from their name.
    pub guessed: usize,
    /// Models left out because the catalog was full.
    pub left_out: usize,
    /// Why the list wasn't read; the models read before are kept.
    pub error: Option<String>,
}

impl Report {
    /// One line for a person.
    pub fn summary(&self) -> String {
        if let Some(error) = &self.error {
            return format!("LiteLLM's models couldn't be read: {error}");
        }
        if !self.configured {
            return "No LiteLLM server is set up; add its address in API keys.".into();
        }
        let of = |n: usize, kind: &str| (n > 0).then(|| format!("{n} {kind}"));
        let kinds: Vec<String> = [of(self.text, "text"), of(self.image, "image")].into_iter().flatten().collect();
        let offered = self.text + self.image;
        let mut line = match offered {
            0 => "LiteLLM lists no models this key can use on a card".to_owned(),
            1 => format!("LiteLLM: {} model", kinds.join(" and ")),
            _ => format!("LiteLLM: {} models", kinds.join(" and ")),
        };
        for (n, what) in [
            (self.skipped, "of other kinds aren't offered"),
            (self.guessed, "sorted by name, because the server didn't say what they make"),
            (self.left_out, "left out because the catalog is full"),
        ] {
            if n > 0 {
                line.push_str(&format!("; {n} {what}"));
            }
        }
        line
    }
}

/// The models read last and the server they came from.
#[derive(Default)]
struct Listed {
    server: Option<String>,
    found: Models,
}
struct LastRefresh(Report);

struct Server {
    url: ServerUrl,
    key: Option<Secret>,
}

impl Server {
    /// An error that never repeats the key.
    fn error(&self, kind: ErrorKind, message: &str) -> Error {
        let clean = match &self.key {
            Some(key) => message.replace(key.expose(), "…"),
            None => message.to_owned(),
        };
        Error::new(kind, clean)
    }

    async fn read(&self, env: &HostEnv<'_>, path: &str) -> Result<Vec<u8>, Error> {
        let mut request = HttpRequest::get(self.url.join(path)).header("Accept", "application/json").timeout_ms(TIMEOUT_MS).max_response_bytes(MAX_REPLY_BYTES);
        if let Some(key) = &self.key {
            request = request.secret_header("Authorization", format!("Bearer {}", key.expose()));
        }
        // Never redirected: the key goes to the server it was set up for only.
        let reply = env
            .http
            .send_no_redirect(request)
            .await
            .map_err(|error| self.error(crate::option_fetch::provider_kind(error.kind), &format!("the server can't be reached ({})", error.message)))?;
        // A refusal may repeat the key or a hash of it, so only its status is told.
        let (kind, why) = match reply.status {
            200..=299 => return Ok(reply.body),
            300..=399 => (ErrorKind::Network, "the server redirected the request, which isn't followed; use its final address"),
            401 | 403 if self.key.is_some() => (ErrorKind::Authentication, "the server refused the key"),
            401 | 403 => (ErrorKind::Authentication, "the server needs a key; add one for LiteLLM in API keys"),
            404 | 405 => (ErrorKind::NotFound, "there is no LiteLLM API at this address"),
            429 => (ErrorKind::Busy, "the server is rate limited; try again shortly"),
            _ => (ErrorKind::Network, "the server couldn't answer"),
        };
        Err(self.error(kind, &format!("{why} (HTTP {})", reply.status)))
    }

    async fn models(&self, env: &HostEnv<'_>) -> Result<Models, Error> {
        let names = listing::names(&self.read(env, "v1/models").await?)?;
        let mut details = listing::Details::default();
        // Either may be closed to a virtual key; without them kinds are told by name.
        for (path, name, under) in [("model/info", "model_name", Some("model_info")), ("model_group/info", "model_group", None)] {
            if details.cover(&names) {
                break;
            }
            match self.read(env, path).await.and_then(|body| details.add(&body, name, under)) {
                Ok(()) => {}
                Err(error) => log::info!("LiteLLM's /{path} says nothing about its models: {}", error.message),
            }
        }
        Ok(listing::models(&names, &details))
    }
}

fn server(env: &HostEnv<'_>) -> Result<Option<Server>, Error> {
    let Some(root) = server_root(env.settings.litellm_url.as_deref().unwrap_or_default())? else { return Ok(None) };
    let url = ServerUrl::parse(&root).map_err(|_| bad_address())?;
    let account = Account::new("litellm").map_err(|_| Error::new(ErrorKind::Internal, "invalid keychain account"))?;
    let key = env.keys.get(&account).map_err(|error| Error::new(ErrorKind::Unsupported, format!("the keychain refused: {error}")))?;
    if key.is_some() && !url.may_send_key() {
        let why = "its address starts with http://, so its key would cross the network unencrypted; use an https:// address or a private IP address";
        return Err(Error::new(ErrorKind::Unsupported, why));
    }
    Ok(Some(Server { url, key }))
}

/// Reads the LiteLLM server's models. What went wrong is part of the answer.
pub async fn fetch(env: &HostEnv<'_>) -> Fetched {
    let listing = match server(env) {
        Ok(None) => Listing::Off,
        Ok(Some(server)) => server.models(env).await.map_or_else(Listing::Failed, Listing::Listed),
        Err(error) => Listing::Failed(error),
    };
    Fetched { server: configured(env.settings), listing }
}

/// The server `settings` name, as [`Fetched::server`] has it.
pub fn configured(settings: &crate::settings::ProviderSettings) -> Option<String> {
    let text = settings.litellm_url.as_deref().map(str::trim).filter(|text| !text.is_empty())?;
    // An unusable address is still one: reading it says what is wrong.
    Some(server_root(text).ok().flatten().unwrap_or_else(|| text.to_owned()))
}

/// Drops the models read from another server than `settings` name, before any runs on that one.
pub fn server_changed(session: &mut Session, settings: &crate::settings::ProviderSettings) {
    let server = configured(settings);
    if session.resource::<Listed>().is_none_or(|listed| listed.server == server) {
        return;
    }
    session.swap_resource(Some(Listed { server, found: Models::default() }));
    session.swap_resource::<LastRefresh>(None);
    if let Err(error) = publish(session, &[]) {
        log::warn!("the models of the LiteLLM server before are still offered: {}", error.message);
    }
}

/// Publishes what [`fetch`] read as request `id` and reports it.
pub fn finish(session: &mut Session, id: u64, fetched: Fetched) -> Report {
    let mut listed = session.swap_resource::<Listed>(None).unwrap_or_default();
    if listed.server != fetched.server {
        listed = Listed { server: fetched.server.clone(), found: Models::default() };
    }
    let mut report = Report { id, configured: fetched.server.is_some(), ..Report::default() };
    match fetched.listing {
        Listing::Listed(found) => listed.found = found,
        Listing::Off => listed.found = Models::default(),
        Listing::Failed(error) => report.error = Some(error.message),
    }
    match publish(session, &listed.found.models) {
        Ok(kept) => {
            report.image = kept.iter().filter(|provider| **provider == litellm_images::ID).count();
            report.text = kept.len().saturating_sub(report.image);
            report.left_out = listed.found.models.len().saturating_sub(kept.len());
            report.skipped = listed.found.skipped;
            report.guessed = listed.found.guessed;
        }
        Err(error) => report.error = Some(error.message),
    }
    session.swap_resource(Some(listed));
    session.swap_resource(Some(LastRefresh(report.clone())));
    report
}

/// Puts `models` in the catalog in place of the listed ones, as many as it holds, and returns the
/// provider of each. Images come first: there are fewer, and nothing else offers them.
fn publish(session: &mut Session, models: &[ModelDescriptor]) -> Result<Vec<&'static str>, Error> {
    let mut seen = BTreeSet::new();
    let mut offered: Vec<ModelDescriptor> = models.iter().filter(|model| seen.insert(model.id.as_str())).cloned().collect();
    offered.sort_by_key(rank);
    offered.truncate(MAX_LISTED);
    let providers: Vec<&'static str> = offered.iter().map(|model| if model.provider == litellm_images::ID { litellm_images::ID } else { "litellm" }).collect();
    let kept = session.publish_listed_models(offered)?;
    Ok(providers.into_iter().take(kept).collect())
}

pub(crate) fn rank(model: &ModelDescriptor) -> u8 {
    u8::from(model.provider != litellm_images::ID)
}

/// The last refresh's report.
pub fn last(session: &Session) -> Option<&Report> {
    session.resource::<LastRefresh>().map(|last| &last.0)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoParams {}

fn schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": [], "properties": {}})
}

fn enabled_refresh(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    let _: NoParams = params(value)?;
    if !c.services.contains(SERVICE) {
        return Err(Error::new(ErrorKind::Unsupported, "this host can't read a LiteLLM server's models; the desktop app can"));
    }
    Ok(())
}

fn refresh(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    enabled_refresh(c, value)?;
    Ok(Effect::Service { capability: SERVICE, request: json!({}) })
}

fn enabled_status(_: &Context<'_>, value: &Value) -> Result<(), Error> {
    let _: NoParams = params(value)?;
    Ok(())
}

fn status(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let _: NoParams = params(value)?;
    if c.phase == Phase::Preview {
        return Ok(Effect::None { result: Value::Null });
    }
    Ok(Effect::None { result: json!({"last": c.resources.get::<LastRefresh>().map(|last| &last.0)}) })
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "models.catalog_refresh",
            label: "Refresh LiteLLM models",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: schema,
            params_doc: "{} -> {pending: id}; reads the models the LiteLLM server in settings lists and offers them in model pickers as `litellm.<name>`. The answer comes later: read it with models.catalog_status. A server that can't be read keeps the models read before. Refused where the host can't fetch.",
            enabled: enabled_refresh,
            run: refresh,
        },
        CommandSpec {
            id: "models.catalog_status",
            label: "LiteLLM model list status",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: schema,
            params_doc: "{} -> {last: {id, configured, text, image, skipped, guessed, left_out, error} | null}; what the last models.catalog_refresh found: models offered by what they make, those of other kinds, those sorted by name, and why the list couldn't be read.",
            enabled: enabled_status,
            run: status,
        },
    ]
}
