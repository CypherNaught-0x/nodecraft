//! The models LiteLLM servers list, read at run time and added to the generation catalog next to the
//! curated ones (#1270, #1282).
//!
//! - **Where from.** Each [`Source`]: the server set as `[providers] litellm_url` with the optional
//!   `litellm` key, then every named LiteLLM key ([`crate::named_keys`]) at its own address, or the main
//!   server's without one. A key is read with the settings and the keychain a run on it sees, so it goes
//!   nowhere but to its own address. `GET /v1/models` gives the names that key may use. Names only, so
//!   `GET /model/info` and, where the key may not read that or it leaves a kind out,
//!   `GET /model_group/info` say what each model makes. A model whose kind neither says is told by its
//!   name ([`listing`]).
//! - **Which key.** A model is offered once, with a note of the keys that offer it: the main one's
//!   account of it counts, then the first in settings order. A key whose server means something else by
//!   the name doesn't offer it. [`keys`] has a card run on one that does.
//! - **Flow.** `models.catalog_refresh` asks the host's [`SERVICE`], which runs [`fetch_each`] off the
//!   UI thread; [`finish`] publishes a new catalog snapshot, as plugins do, once for each part of the
//!   answer. A source that can't be read keeps the models read from it before; those of one that was
//!   removed or has another address go.
//! - **Untrusted.** Replies are bounded, never redirected, and each entry is checked on its own. The
//!   server's name for a model is sent back to it unchanged; its catalog id is `litellm.<name>`.
//! - **What runs them.** Chat on the `litellm` adapter, images on `litellm-images`. Both go to the
//!   LiteLLM server with its key, never to OpenAI.
//! - **Cost.** Priced by usage: a run needs the unknown-price consent and is charged what the server
//!   reports. What it lists a model at ([`ListPrice`]) is shown as that and never quoted, and only for the
//!   key whose server says it ([`prices`]).
//!
//! Nothing here is saved: listed models last as long as the session and are read again at start.
mod keys;
mod listing;
mod price;
mod prices;
#[cfg(test)]
mod tests;

use crate::commands::{CommandSpec, Context, Effect, Phase, params};
use crate::named_keys;
use crate::provider_setup::HostEnv;
use crate::session::Session;
use crate::settings::ProviderSettings;
use futures::StreamExt as _;
pub use keys::check_keys;
pub(crate) use keys::{recording, rekey, wrong_keys};
pub use listing::Models;
use nodecraft_catalog::ModelDescriptor;
use nodecraft_providers::base_url::ServerUrl;
use nodecraft_providers::secrets::{Account, Secret, SecretStore};
use nodecraft_providers::{HttpRequest, litellm_images};
use nodecraft_types::{Error, ErrorKind};
pub use price::ListPrice;
pub(crate) use prices::of_card;
pub use prices::{for_cards, list_price};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The host service that reads the list.
pub const SERVICE: &str = "models.catalog_fetch";
/// The keychain account of the main LiteLLM key, which the named ones' are made from.
const ACCOUNT: &str = "litellm";
/// The adapters whose models only come from a list.
pub const LISTED_PROVIDERS: [&str; 2] = ["litellm", litellm_images::ID];
/// Most listed models offered at once, whatever the catalog would hold.
const MAX_LISTED: usize = 640;
/// The largest list read.
const MAX_REPLY_BYTES: usize = 16 * 1024 * 1024;
const TIMEOUT_MS: u64 = 20_000;
/// Most sources read at once, so that one that doesn't answer holds up few others.
const AT_ONCE: usize = 8;
/// The longest reason a source gives in a report, in characters.
const MAX_REASON: usize = 400;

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

/// A LiteLLM key and the server it is sent to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The name of a named key; the main one has none.
    pub key: Option<String>,
    /// `None` for a named key without an address while no main server is set. An unusable address is
    /// kept as typed: reading it says what is wrong.
    pub server: Option<String>,
}

/// What reads which models are offered, in the order that decides between them: the main server, if one
/// is set, then the named LiteLLM keys as settings have them.
pub fn sources(settings: &ProviderSettings) -> Vec<Source> {
    let main = configured(settings).map(|server| Source { key: None, server: Some(server) });
    let named = named_keys::named_keys(settings).into_iter().filter(|key| key.provider == ACCOUNT).map(|key| Source {
        server: named_keys::settings_for(&named_keys::slot(ACCOUNT, &key.name), settings).ok().and_then(|seen| configured(&seen)),
        key: Some(key.name.clone()),
    });
    main.into_iter().chain(named).collect()
}

/// Whether some LiteLLM key has a server to go to.
pub fn is_set_up(settings: &ProviderSettings) -> bool {
    sources(settings).iter().any(|source| source.server.is_some())
}

/// What reading a source found.
#[derive(Clone, Debug)]
pub enum Listing {
    Listed(Models),
    /// The models read from this source before stay.
    Failed(Error),
}

/// One source's answer.
#[derive(Clone, Debug)]
pub struct Read {
    pub source: Source,
    pub listing: Listing,
}

/// What was read so far, of all the sources there are.
#[derive(Clone, Debug, Default)]
pub struct Fetched {
    pub sources: Vec<Source>,
    pub read: Vec<Read>,
}

/// What a refresh did, as `models.catalog_status` says it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub id: u64,
    /// Whether a server or a named key is set up.
    pub configured: bool,
    /// Models offered now, by what they make.
    pub text: usize,
    pub image: usize,
    /// Listed models of kinds no card runs through LiteLLM, added up over the sources.
    pub skipped: usize,
    /// Of those offered, how many had their kind told from their name.
    pub guessed: usize,
    /// Models left out because the catalog was full.
    pub left_out: usize,
    /// Why a list wasn't read; the models read before are kept.
    pub error: Option<String>,
    /// Some source hasn't answered this request yet; its models from before are still offered.
    pub pending: bool,
    /// What each key's server lists, the main one first.
    pub sources: Vec<SourceReport>,
}

/// What one source lists. A model that several list counts for each.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SourceReport {
    /// The key's name; `null` for the main one.
    pub key: Option<String>,
    pub text: usize,
    pub image: usize,
    pub skipped: usize,
    pub guessed: usize,
    /// It hasn't answered this request yet; what is counted was read before.
    pub pending: bool,
    pub error: Option<String>,
}

/// `1 text and 2 image models`, with what was left out or guessed.
fn counted(text: usize, image: usize, notes: [(usize, &str); 3]) -> String {
    let of = |n: usize, kind: &str| (n > 0).then(|| format!("{n} {kind}"));
    let kinds: Vec<String> = [of(text, "text"), of(image, "image")].into_iter().flatten().collect();
    let mut line = match text.saturating_add(image) {
        0 => "no models this key can use on a card".to_owned(),
        1 => format!("{} model", kinds.join(" and ")),
        _ => format!("{} models", kinds.join(" and ")),
    };
    for (n, what) in notes {
        if n > 0 {
            line.push_str(&format!("; {n} {what}"));
        }
    }
    line
}
const OTHER_KINDS: &str = "of other kinds aren't offered";
const BY_NAME: &str = "sorted by name, because the server didn't say what they make";
const NO_ROOM: &str = "left out because the catalog is full";

/// What a person knows the key called `name` by.
fn key_label(name: Option<&str>) -> String {
    name.map_or_else(|| "main key".to_owned(), |name| format!("key “{name}”"))
}

impl SourceReport {
    pub fn label(&self) -> String {
        key_label(self.key.as_deref())
    }
    fn offers(&self) -> bool {
        self.text > 0 || self.image > 0
    }
    /// One line for a person, without the key's name.
    pub fn summary(&self) -> String {
        match &self.error {
            Some(error) => format!("couldn't be read: {error}"),
            None if self.pending && !self.offers() => "hasn't answered yet".to_owned(),
            None => {
                let line = counted(self.text, self.image, [(self.skipped, OTHER_KINDS), (self.guessed, BY_NAME), (0, "")]);
                if self.pending { format!("{line}; being read again") } else { line }
            }
        }
    }
}

impl Report {
    /// One line for a person.
    pub fn summary(&self) -> String {
        let answered = self.sources.iter().any(|source| source.error.is_none() && (!source.pending || source.offers()));
        if let Some(error) = self.error.as_ref().filter(|_| !answered) {
            return format!("LiteLLM's models couldn't be read: {error}");
        }
        if !self.configured {
            return "No LiteLLM server is set up; add its address in API keys.".into();
        }
        let notes = [(self.skipped, OTHER_KINDS), (self.guessed, BY_NAME), (self.left_out, NO_ROOM)];
        let line = counted(self.text, self.image, notes);
        let line = match line.strip_prefix("no models") {
            Some(rest) if self.sources.len() == 1 => format!("LiteLLM lists no models{rest}"),
            Some(rest) => format!("LiteLLM lists no models{}", rest.replacen("this key", "these keys", 1)),
            None => format!("LiteLLM: {line}"),
        };
        match &self.error {
            Some(error) => format!("{line}. Not everything could be read: {error}"),
            None => line,
        }
    }
}

/// How reading a source went last.
#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Pending,
    Failed(String),
    Done,
}

/// A source and what is known of it. `models` stays when a later read fails.
#[derive(Clone, Debug)]
struct Known {
    source: Source,
    state: State,
    /// The request it answered last.
    answered: Option<u64>,
    models: Option<Models>,
}

/// The models read last, by source, and which keys offer the ones in the catalog.
#[derive(Default)]
struct Listed {
    known: Vec<Known>,
    /// What was put in the catalog last.
    published: Vec<ModelDescriptor>,
    /// What each key's server listed them at then.
    published_prices: Vec<BTreeMap<String, ListPrice>>,
    /// The keys that offer each model in the catalog, by its id, in the order of the sources.
    offers: BTreeMap<String, Vec<Option<String>>>,
}

impl Listed {
    /// Goes by `sources` from now on: what was read from others is forgotten.
    fn follow(&mut self, sources: &[Source]) {
        let mut before = std::mem::take(&mut self.known);
        self.known = sources
            .iter()
            .map(|source| match before.iter().position(|known| known.source == *source) {
                Some(at) => before.swap_remove(at),
                None => Known { source: source.clone(), state: State::Pending, answered: None, models: None },
            })
            .collect();
    }
    fn follows(&self, sources: &[Source]) -> bool {
        self.known.iter().map(|known| &known.source).eq(sources)
    }
    /// Every model once, as the first source that lists it has it, images first: there are fewer, and
    /// nothing else offers them. With them the keys that offer each.
    fn merged(&self) -> (Vec<ModelDescriptor>, BTreeMap<String, Vec<Option<String>>>) {
        let mut offers: BTreeMap<String, Vec<Option<String>>> = BTreeMap::new();
        let mut at: BTreeMap<&str, &ModelDescriptor> = BTreeMap::new();
        let mut models = Vec::new();
        for known in &self.known {
            for model in known.models.iter().flat_map(|found| &found.models) {
                let first = *at.entry(model.id.as_str()).or_insert(model);
                if std::ptr::eq(first, model) {
                    models.push(model.clone());
                } else if first.provider != model.provider || first.provider_model != model.provider_model {
                    // A run asks for the model by the first one's name and on its adapter.
                    continue;
                }
                let keys = offers.entry(model.id.clone()).or_default();
                if !keys.contains(&known.source.key) {
                    keys.push(known.source.key.clone());
                }
            }
        }
        models.sort_by_key(rank);
        (models, offers)
    }
    /// Whether `id`'s kind was told from its name, by the source whose account of it counts.
    fn guessed(&self, id: &str) -> bool {
        let first = self.offers.get(id).and_then(|keys| keys.first());
        let known = first.and_then(|key| self.known.iter().find(|known| known.source.key == *key));
        known.and_then(|known| known.models.as_ref()).is_some_and(|found| found.unsure.contains(id))
    }
    /// Puts the merged models in the catalog, as many as it holds, and returns how many were left out.
    fn publish(&mut self, session: &mut Session) -> Result<usize, Error> {
        let (mut models, offers) = self.merged();
        let all = models.len();
        models.truncate(MAX_LISTED);
        self.offers.clear();
        let there = |session: &Session| -> Result<Vec<String>, Error> {
            let catalog = session.generation_catalog()?.run_catalog();
            let listed = catalog.catalog().models().filter(|model| LISTED_PROVIDERS.contains(&model.provider.as_str()));
            Ok(listed.map(|model| model.id.clone()).collect())
        };
        let prices: Vec<_> = self.known.iter().map(|known| known.models.as_ref().map(|found| found.prices.clone()).unwrap_or_default()).collect();
        // The same models once more would only make an open model picker start over.
        if self.published != models || self.published_prices != prices || there(session)?.len() != models.len() {
            session.publish_listed_models(models.clone())?;
            (self.published, self.published_prices) = (models, prices);
        }
        let there: BTreeSet<String> = there(session)?.into_iter().collect();
        self.offers = offers;
        self.offers.retain(|id, _| there.contains(id));
        let over = self.known.iter().filter_map(|known| known.models.as_ref()).fold(0usize, |sum, found| sum.saturating_add(found.over));
        Ok(all.saturating_sub(there.len()).saturating_add(over))
    }
    fn report(&self, id: u64, session: &Session) -> Report {
        let mut report = Report { id, configured: !self.known.is_empty(), ..Report::default() };
        if let Ok(catalog) = session.generation_catalog() {
            let catalog = catalog.run_catalog();
            for id in self.offers.keys() {
                match catalog.catalog().get(id).map(|model| model.provider == litellm_images::ID) {
                    Some(true) => report.image = report.image.saturating_add(1),
                    Some(false) => report.text = report.text.saturating_add(1),
                    None => continue,
                }
                report.guessed = report.guessed.saturating_add(usize::from(self.guessed(id)));
            }
        }
        let alone = matches!(self.known.as_slice(), [Known { source: Source { key: None, .. }, .. }]);
        let mut errors = Vec::new();
        for known in &self.known {
            let found = known.models.as_ref();
            let of = |count: fn(&Models) -> usize| found.map(count).unwrap_or_default();
            let pending = known.answered != Some(id);
            report.pending |= pending;
            let error = match &known.state {
                // Of an earlier request: this one may go well.
                State::Failed(why) if !pending => Some(why.clone()),
                _ => None,
            };
            if let Some(why) = &error {
                errors.push(if alone { why.clone() } else { format!("{}: {why}", key_label(known.source.key.as_deref())) });
            }
            report.skipped = report.skipped.saturating_add(of(|found| found.skipped));
            report.sources.push(SourceReport {
                key: known.source.key.clone(),
                text: of(|found| found.text),
                image: of(|found| found.image),
                skipped: of(|found| found.skipped),
                guessed: of(|found| found.guessed),
                pending,
                error,
            });
        }
        report.error = (!errors.is_empty()).then(|| errors.join("; "));
        report
    }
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

/// The server and key of `source`, read as a run on it reads them.
fn server(env: &HostEnv<'_>, source: &Source) -> Result<Server, Error> {
    let Some(name) = source.key.as_deref() else { return at(env.keys, env.settings, false) };
    let settings = named_keys::settings_for(&named_keys::slot(ACCOUNT, name), env.settings).map_err(|why| Error::new(ErrorKind::Unsupported, why))?;
    at(&named_keys::Under { keys: env.keys, own: ACCOUNT, name }, &settings, true)
}

fn at(keys: &dyn SecretStore, settings: &ProviderSettings, named: bool) -> Result<Server, Error> {
    let no_address = || Error::new(ErrorKind::Unsupported, "it has no address of its own, and no main LiteLLM server is set; give it one in API keys");
    let root = server_root(settings.litellm_url.as_deref().unwrap_or_default())?.ok_or_else(no_address)?;
    let url = ServerUrl::parse(&root).map_err(|_| bad_address())?;
    let account = Account::new(ACCOUNT).map_err(|_| Error::new(ErrorKind::Internal, "invalid keychain account"))?;
    let key = keys.get(&account).map_err(|error| Error::new(ErrorKind::Unsupported, format!("the keychain refused: {error}")))?;
    // As for a run: a named key says whose account it is, so its server isn't asked without it.
    if named && key.is_none() {
        return Err(Error::new(ErrorKind::Authentication, "the key itself isn't in the keychain; add it again in API keys"));
    }
    if key.is_some() && !url.may_send_key() {
        let why = "its address starts with http://, so its key would cross the network unencrypted; use an https:// address or a private IP address";
        return Err(Error::new(ErrorKind::Unsupported, why));
    }
    Ok(Server { url, key })
}

/// Reads the models of every source, several at once, and tells each one's answer as it comes. What went
/// wrong is part of the answer.
pub async fn fetch_each(env: &HostEnv<'_>, mut tell: impl FnMut(Read)) {
    // Every key is taken before anything is asked: these settings say where each goes, and another window
    // may give a key a new address while a slow server is waited for.
    let servers: Vec<_> = sources(env.settings).into_iter().map(|source| (server(env, &source), source)).collect();
    let reads = servers.into_iter().map(|(server, source)| async move {
        let listing = match server {
            Ok(server) => server.models(env).await.map_or_else(Listing::Failed, Listing::Listed),
            Err(error) => Listing::Failed(error),
        };
        Read { source, listing }
    });
    let mut reads = futures::stream::iter(reads).buffer_unordered(AT_ONCE);
    while let Some(read) = reads.next().await {
        tell(read);
    }
}

/// [`fetch_each`], all of it.
pub async fn fetch(env: &HostEnv<'_>) -> Fetched {
    let mut read = Vec::new();
    fetch_each(env, |one| read.push(one)).await;
    Fetched { sources: sources(env.settings), read }
}

impl Fetched {
    /// `read` of all the sources in `settings`; the others failed for the reason `why`.
    pub fn with_rest_failed(settings: &ProviderSettings, mut read: Vec<Read>, why: &Error) -> Self {
        let sources = sources(settings);
        for source in &sources {
            if !read.iter().any(|one| one.source == *source) {
                read.push(Read { source: source.clone(), listing: Listing::Failed(why.clone()) });
            }
        }
        Self { sources, read }
    }
}

/// The main server `settings` name, as [`Source::server`] has it.
pub fn configured(settings: &ProviderSettings) -> Option<String> {
    let text = settings.litellm_url.as_deref().map(str::trim).filter(|text| !text.is_empty())?;
    // An unusable address is still one: reading it says what is wrong.
    Some(server_root(text).ok().flatten().unwrap_or_else(|| text.to_owned()))
}

/// Drops the models of sources that `settings` no longer have as they were read, before any runs on
/// another server or key.
pub fn sources_changed(session: &mut Session, settings: &ProviderSettings) {
    let sources = sources(settings);
    if session.resource::<Listed>().is_none_or(|listed| listed.follows(&sources)) {
        return;
    }
    let mut listed = session.swap_resource::<Listed>(None).unwrap_or_default();
    listed.follow(&sources);
    session.swap_resource::<LastRefresh>(None);
    if let Err(error) = listed.publish(session) {
        log::warn!("the models of a LiteLLM server before are still listed: {}", error.message);
    }
    session.swap_resource(Some(listed));
}

/// Publishes what [`fetch_each`] read so far for request `id` and reports what is known now.
pub fn finish(session: &mut Session, id: u64, fetched: Fetched) -> Report {
    let mut listed = session.swap_resource::<Listed>(None).unwrap_or_default();
    listed.follow(&fetched.sources);
    for Read { source, listing } in fetched.read {
        let Some(known) = listed.known.iter_mut().find(|known| known.source == source) else { continue };
        known.answered = Some(id);
        known.state = match listing {
            Listing::Listed(found) => {
                known.models = Some(found);
                State::Done
            }
            Listing::Failed(error) => State::Failed(error.message.chars().take(MAX_REASON).collect()),
        };
    }
    let published = listed.publish(session);
    let mut report = listed.report(id, session);
    match published {
        Ok(left_out) => report.left_out = left_out,
        Err(error) => report.error = Some(error.message),
    }
    session.swap_resource(Some(listed));
    session.swap_resource(Some(LastRefresh(report.clone())));
    report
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusParams {
    #[serde(default)]
    prices: bool,
}

fn schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": [], "properties": {}})
}

fn status_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": [],
        "properties": {"prices": {"type": "boolean"}}})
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
    let _: StatusParams = params(value)?;
    Ok(())
}

fn status(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let p: StatusParams = params(value)?;
    if c.phase == Phase::Preview {
        return Ok(Effect::None { result: Value::Null });
    }
    let mut result = json!({"last": c.resources.get::<LastRefresh>().map(|last| &last.0)});
    if let Some(result) = result.as_object_mut().filter(|_| p.prices) {
        result.insert("prices".into(), prices::json(c.resources));
    }
    Ok(Effect::None { result })
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "models.catalog_refresh",
            label: "Refresh LiteLLM models",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: schema,
            params_doc: "{} -> {pending: id}; reads the models that the LiteLLM server in settings and those of the named LiteLLM keys list, each with its own key, and offers them in model pickers as `litellm.<name>`. A card given a model its key doesn't offer gets one that does (provider.key.use). The answer comes later: read it with models.catalog_status. A server that can't be read keeps the models read before. Refused where the host can't fetch.",
            enabled: enabled_refresh,
            run: refresh,
        },
        CommandSpec {
            id: "models.catalog_status",
            label: "LiteLLM model list status",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: status_schema,
            params_doc: "{prices?: bool} -> {last: {id, configured, text, image, skipped, guessed, left_out, error, pending, sources: [{key: string | null, text, image, skipped, guessed, pending, error}]} | null, prices?: [{model, key: string | null, text, rates: [{per, price: {currency, micros, text}}]}]}; what the last models.catalog_refresh found: models offered by what they make, those of other kinds, those sorted by name, and why a list couldn't be read; under `sources` the same for each key, the main one (null) first. Answers are published as they come: the refresh that returned {pending: N} is done once id is N or more and `pending` is false. A source still `pending` counts what was read from it before. With `prices: true`, `prices` has what each key's server lists its models at (first 640), `text` in short and never null: every rate where there is none to go by, as when only what is sent has a price; a model without one isn't in it. These are the server's own list prices, never quotes: a run is still of unknown price, and no budget goes by them.",
            enabled: enabled_status,
            run: status,
        },
    ]
}
