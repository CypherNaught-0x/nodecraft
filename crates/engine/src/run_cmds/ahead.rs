//! What a run would cost once its providers are set up. A run is routed to its providers only when
//! it is asked for: that reads keys, and may start an adapter. A price shown beside the button that
//! asks for it can't wait for that, so here [`run.quote`](super) is answered as if each provider the
//! run needs stood ready under the current settings. Nothing is read, built or sent, and the session
//! stays as it was. It is a price to look at: it carries no token, so no run can start from it.
use super::{RunCatalog, RunMode, check_requested, mode_of, params, priced_in, run_canvas};
use crate::commands::{Context, Phase};
use crate::provider_routing::{ProviderRouting, RoutingAuthority};
use crate::provider_setup::{comfy_instance, comfy_slot_server, slot_adapter, slot_for};
use crate::settings::ProviderSettings;
use nodecraft_providers::{BoxFuture, ErrorKind as Failure, JobHandle, JobProgress, Provider, ProviderError, ProviderJob, Submission};
use nodecraft_types::{Error, ErrorKind, NodeId, Value as Param};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The response of `run.quote` for `request`, in mode `selected`, `from_here` or `pending` (what
/// `run.changed` quotes), priced as if the providers of its nodes were set up as `settings` say. Nodes that are
/// routed already are quoted as they are. The `token` is empty.
pub fn quote_ahead(session: &crate::Session, request: &Value, settings: &ProviderSettings) -> Result<Value, Error> {
    crate::session::guard(|| {
        crate::commands::validate_json(request)?;
        check_requested(request)?;
        let p: super::RunParams = params(request)?;
        if !matches!(mode_of(&p)?, RunMode::Selected | RunMode::FromHere | RunMode::Pending) {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "only a run of named nodes, from named nodes on, or of what changed, can be priced before its providers are set up",
            ));
        }
        let c = session.context(Phase::Preview);
        let canvas = run_canvas(c.document, p.canvas)?;
        let expanded = nodecraft_exec::technique::expand(c.document.canvases(), canvas, c.kinds)?;
        // A run of what changed, or from a card on, may reach any node: only its plan says which.
        let whole = matches!(mode_of(&p)?, RunMode::Pending | RunMode::FromHere);
        let assumed = assumed(&c, &expanded, |id| whole || p.nodes.contains(&id), settings)?;
        let mut priced = match &assumed {
            Some(routing) => priced_in(&Context { routing, ..session.context(Phase::Preview) }, &p)?,
            None => priced_in(&c, &p)?,
        };
        if let Some(token) = priced.response.get_mut("token") {
            *token = json!("");
        }
        Ok(priced.response)
    })
}

/// The nodes a run from `nodes` on (#1258) would run on `canvas`, for setting up their providers: the
/// steps of its price. A blocked run has none, so for that one they are what it would take in: only with
/// their providers there does its quote say what else is in the way, and nothing that isn't.
pub fn from_here_steps(
    session: &crate::Session,
    canvas: nodecraft_types::CanvasId,
    nodes: &[NodeId],
    settings: &ProviderSettings,
) -> Result<BTreeSet<NodeId>, Error> {
    let quote = quote_ahead(session, &json!({"canvas": canvas, "mode": super::FROM_HERE_MODE, "nodes": nodes}), settings)?;
    let steps = quote.get("steps").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let total = quote.get("steps_total").and_then(Value::as_u64);
    let blocked = quote.get("blocked").is_some_and(|blocked| !blocked.is_null());
    if blocked || total.is_some_and(|total| u64::try_from(steps.len()).is_ok_and(|listed| listed < total)) {
        let canvas = run_canvas(session.document(), canvas)?;
        let stale = nodecraft_exec::staleness::stale(canvas, session.kinds())?;
        return nodecraft_exec::planner::taken_in_from(canvas, session.kinds(), &nodes.iter().copied().collect(), &stale);
    }
    Ok(nodes_of(steps))
}

/// The nodes that a run of what changed would run on `canvas`, for setting up their providers: the steps of
/// its price. That goes past a result a person chose (#1285) where a card before it only takes a cached one,
/// which what is out of date by now doesn't say. None when the run can't start.
pub fn changed_steps(session: &crate::Session, canvas: nodecraft_types::CanvasId, settings: &ProviderSettings) -> Result<BTreeSet<NodeId>, Error> {
    let quote = quote_ahead(session, &json!({"canvas": canvas, "mode": super::CHANGED_MODE}), settings)?;
    Ok(nodes_of(quote.get("steps").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()))
}

fn nodes_of(steps: &[Value]) -> BTreeSet<NodeId> {
    steps.iter().filter_map(|step| serde_json::from_value(step.get("node")?.clone()).ok()).collect()
}

/// Routes for every node run for one that `runs`, unless each has one. A provider that can't be set
/// up under these settings gets none, which blocks the quote as it blocks the run.
pub(crate) fn assumed(
    c: &Context<'_>,
    expanded: &nodecraft_exec::technique::Expanded<'_>,
    runs: impl Fn(NodeId) -> bool,
    settings: &ProviderSettings,
) -> Result<Option<RoutingAuthority>, Error> {
    let catalog = c.resources.require::<RunCatalog>()?;
    let mut slots: BTreeMap<NodeId, String> = BTreeMap::new();
    let mut routed = true;
    for (id, node) in expanded.canvas.nodes() {
        let Some(Param::Text(model)) = node.params.get(nodecraft_nodes::generation::MODEL) else { continue };
        if nodecraft_nodes::bypass::is_on(&expanded.canvas, c.kinds, node) {
            continue;
        }
        let Some(model) = catalog.catalog().get(model).filter(|_| runs(expanded.owner(*id))) else { continue };
        routed &= c.routing.routing.targets().get(*id, &model.provider).is_some();
        slots.insert(*id, slot_for(&model.provider, node, settings));
    }
    if routed {
        return Ok(None);
    }
    let mut routing = ProviderRouting::new();
    let mut bound = BTreeMap::new();
    for (node, slot) in &slots {
        if !bound.contains_key(slot) {
            let Some(provider) = Assumed::new(slot, settings) else { continue };
            let provider: Arc<dyn Provider> = Arc::new(provider);
            let binding = match comfy_slot_server(slot) {
                Some(name) => match comfy_instance(name) {
                    Some(instance) => routing.bind_named(provider, instance)?,
                    None => continue,
                },
                None => match crate::named_keys::slot_instance(slot) {
                    Some(instance) => routing.bind_named(provider, instance)?,
                    None => routing.bind_default(provider)?,
                },
            };
            bound.insert(slot, binding);
        }
        if let Some(binding) = bound.get(slot) {
            routing.select(*node, slot_adapter(slot), binding.target())?;
        }
    }
    Ok(Some(RoutingAuthority { routing, nonce: None }))
}

/// Stands in for a provider in a price: it has what a quote asks of one, and does nothing.
struct Assumed {
    adapter: String,
    base_url: Option<String>,
    metered_comfy: bool,
}

impl Assumed {
    /// `None` where these settings refuse the provider.
    fn new(slot: &str, settings: &ProviderSettings) -> Option<Self> {
        let adapter = slot_adapter(slot);
        let settings = &*crate::named_keys::settings_for(slot, settings).ok()?;
        if crate::custom_endpoints::shared_key_conflict(settings, adapter).is_some() {
            return None;
        }
        let base_url = crate::custom_endpoints::base_url(settings, adapter).ok()?.map(|url| url.as_str().to_owned());
        let server = comfy_slot_server(slot).and_then(|name| settings.comfy_server(name));
        // Without a server there is nothing to tell a free run from a hosted one.
        if adapter == "comfyui" && server.is_none() {
            return None;
        }
        Some(Self { adapter: adapter.to_owned(), base_url, metered_comfy: server.is_some_and(crate::settings::ComfyServer::is_cloud) })
    }
}

fn refused<'a, T: 'a>() -> BoxFuture<'a, Result<T, ProviderError>> {
    Box::pin(async { Err(ProviderError::new(Failure::UnsupportedInput, "this provider hasn't been set up")) })
}

impl Provider for Assumed {
    fn id(&self) -> &str {
        &self.adapter
    }
    fn custom_base_url(&self) -> Option<&str> {
        self.base_url.as_deref()
    }
    fn metered_comfy_workflows(&self) -> bool {
        self.metered_comfy
    }
    fn submit<'a>(&'a self, _: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        refused()
    }
    fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        refused()
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        refused()
    }
}
