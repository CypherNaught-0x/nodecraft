//! Run commands (#201): price a run before it starts, start it within the budgets, record its
//! results, and export what was spent.
//!
//! - `run.quote` (read-only): plans a request and prices it. The response has the steps, each
//!   step's price or why it has none, totals per currency, the budget blocks, and the steps
//!   admitted only provisionally (their job counts aren't known yet). A node with caching on
//!   whose identical result is already in the project (#91) isn't a step: it is listed in
//!   `reused` and costs nothing.
//! - `run.start`: quotes again and refuses when the budgets block the run. The caller must also
//!   `accept` the price it was shown: amounts covering the current totals, and `partial: true`
//!   when some step can't be priced. So no caller (UI, CLI, agent) starts a paid run without
//!   seeing its cost first, and a price that grew since the quote is refused. The run itself goes
//!   to the host's `run.start` service, which plans the same request and runs it. The accepted
//!   amounts and the accepted count of unknown-price jobs stay with the authorized run as its
//!   cumulative ceiling (see [`crate::run_ceiling`]), so deferred fan-out and retries can't
//!   reserve more, or admit more unknown-price jobs, than was accepted. The cached results the
//!   quote listed are applied first, as their own undo step; a run that reuses every node it
//!   planned only applies them and goes to no host.
//! - `run.record` (host only): records a run's results, one generation per node, as one undo
//!   step. A result marked `keep` (a partial answer kept by hand) doesn't replace the node's
//!   active result.
//! - `usage.export_csv` (read-only): spreadsheet-safe CSV pages, at most 2,000 rows and
//!   768 KiB of encoded JSON including the envelope. Continue at the returned actual row offset.
//!
//! Requiring a configured budget for automation-started paid runs remains desktop-host policy
//! for #201 part 2 / #293; these commands do not implement that future host.
//!
//! The model catalog, the caps with what has been spent, and the usage log are host resources
//! ([`RunCatalog`], [`BudgetState`], [`UsageSnapshot`]); without them the commands are
//! unsupported.

use crate::commands::{CommandSpec, Context, Effect, params};
use nodecraft_catalog::Catalog;
use nodecraft_exec::cost::{Budgets, Spent, StepQuote, Unpriced, UsageLog, check, format_money};
use nodecraft_exec::planner::{Planned, RunMode, plan_waiting};
use nodecraft_exec::run::{fill_changes, keep_changes, record_before_changes, record_changes};
use nodecraft_exec::variations::MAX_VARIATIONS;
use nodecraft_graph::{Changeset, Generation};
use nodecraft_types::{CanvasId, Error, ErrorKind, FieldId, GenerationId, Money, NodeId};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The host service that runs a started run.
pub const RUN_SERVICE: &str = "run.start";
/// Most nodes one run request may name.
pub const MAX_REQUESTED: usize = 10_000;
/// Most results one `run.record` may carry. Results carry asset references, not media bytes:
/// the whole request must also fit the command parameter limits (1 MiB of text).
pub const MAX_RESULTS: usize = 1_000;
/// Most steps, blockers and node ids a quote lists (the totals always cover the whole run).
pub const MAX_LISTED: usize = 500;
/// Most usage rows one `usage.export_csv` page returns.
pub const MAX_EXPORT_ROWS: usize = 2_000;

/// Immutable catalog definition snapshot. Clone preserves identity; a newly constructed
/// snapshot invalidates earlier launch consent, even when all prices happen to match.
#[derive(Clone)]
pub struct RunCatalog(Arc<CatalogSnapshot>);
struct CatalogSnapshot {
    catalog: Catalog,
    nonce: [u8; 32],
}
impl RunCatalog {
    pub fn new(catalog: Catalog) -> Result<Self, Error> {
        Ok(Self(Arc::new(CatalogSnapshot { catalog, nonce: crate::execution_identity::nonce()? })))
    }
    pub(crate) fn definition_identity(&self) -> [u8; 32] {
        self.0.nonce
    }
    /// Same immutable catalog admission snapshot; content equality alone is not consent.
    pub fn same_snapshot(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub fn catalog(&self) -> &Catalog {
        &self.0.catalog
    }
}

/// The caps and conservative admission spend (a host resource).
/// Prefer [`BudgetState::from_usage`] when constructing this from a usage log; exact reporting
/// totals alone can understate an uncertain historical session's admission exposure.
pub struct BudgetState {
    pub budgets: Budgets,
    pub spent: Spent,
}

impl BudgetState {
    /// Includes finalized Actuals and the conservative uncertain-session upper bound;
    /// [`Spent::this_project`] is `project`'s (#847).
    pub fn from_usage(budgets: Budgets, usage: &UsageLog, session: &str, project: Option<nodecraft_types::ProjectId>) -> Self {
        Self { budgets, spent: usage.spent_in(session, project) }
    }
}

/// What `budget` says was spent, with the open project's own total taken from the usage log when
/// the host shares one: a project opened since the budget was last installed is checked against
/// its own spending, not the previous project's (#847).
fn admission_spent(c: &Context<'_>, budget: &BudgetState) -> Spent {
    spent_so_far(budget, c.resources.get::<UsageSnapshot>(), c.resources.get::<crate::spending::Outside>(), c.document.id())
}

fn spent_so_far(budget: &BudgetState, usage: Option<&UsageSnapshot>, outside: Option<&crate::spending::Outside>, project: nodecraft_types::ProjectId) -> Spent {
    let mut spent = budget.spent.clone();
    if let Some(usage) = usage {
        spent.this_project = usage.0.reported_spent_in("", Some(project)).this_project;
    }
    // What the computer's other programs spent counts too (#1239).
    if let Some(outside) = outside {
        outside.count_in(&mut spent, Some(project));
    }
    spent
}

/// The usage log, for listed-row export (a host resource). Finalized Actuals are included;
/// evicted uncertain rows remain available through UsageLog's separate quarantine export.
pub struct UsageSnapshot(pub Arc<UsageLog>);

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum ModeParam {
    Selected,
    WithUpstream,
    FromHere,
    Field,
    AllStale,
    Pending,
    Workflow,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunParams {
    canvas: CanvasId,
    mode: ModeParam,
    #[serde(default)]
    nodes: Vec<NodeId>,
    #[serde(default)]
    field: Option<FieldId>,
    /// At most this many variations of a card in `nodes`, made anew (see [`fewer`]).
    #[serde(default)]
    variations: BTreeMap<NodeId, usize>,
    /// Those of `nodes` that keep a result that is still right (see [`reuse`]).
    #[serde(default)]
    if_outdated: BTreeSet<NodeId>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Accept {
    /// The `token` of the quote the caller was shown.
    token: String,
    /// The most the caller agreed to, per currency code, in micro-units.
    #[serde(default)]
    amounts: BTreeMap<String, u64>,
    /// The caller agreed although part of the price isn't known: a step has no price, or its job
    /// count is known only at run time (it could cost more than quoted).
    #[serde(default)]
    partial: bool,
    /// How many jobs of unknown price the run may admit (#366). Required when a step has no
    /// price; absent means none, never unlimited.
    #[serde(default)]
    unpriced_jobs: Option<u64>,
    /// The most the run may cost altogether, per currency code, in micro-units: what jobs of
    /// unknown price turn out to cost counts too, and no more is sent once it is reached.
    #[serde(default)]
    stop_at: Option<BTreeMap<String, u64>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartParams {
    canvas: CanvasId,
    mode: ModeParam,
    #[serde(default)]
    nodes: Vec<NodeId>,
    #[serde(default)]
    field: Option<FieldId>,
    /// At most this many variations of a card in `nodes`, made anew (see [`fewer`]).
    #[serde(default)]
    variations: BTreeMap<NodeId, usize>,
    /// Those of `nodes` that keep a result that is still right (see [`reuse`]).
    #[serde(default)]
    if_outdated: BTreeSet<NodeId>,
    accept: Accept,
}

impl StartParams {
    fn split(self) -> (RunParams, Accept) {
        let Self { canvas, mode, nodes, field, variations, if_outdated, accept } = self;
        (RunParams { canvas, mode, nodes, field, variations, if_outdated }, accept)
    }
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

fn check_requested(value: &Value) -> Result<(), Error> {
    if value.get("nodes").and_then(Value::as_array).is_some_and(|nodes| nodes.len() > MAX_REQUESTED) {
        return Err(invalid(format!("a run names at most {MAX_REQUESTED} nodes")));
    }
    Ok(())
}

fn mode_of(p: &RunParams) -> Result<RunMode, Error> {
    if p.nodes.len() > MAX_REQUESTED {
        return Err(invalid(format!("a run names at most {MAX_REQUESTED} nodes")));
    }
    fewer::check(p)?;
    reuse::check(p)?;
    Ok(match p.mode {
        ModeParam::Selected => RunMode::Selected,
        ModeParam::WithUpstream => RunMode::WithUpstream,
        ModeParam::FromHere => RunMode::FromHere,
        ModeParam::AllStale => RunMode::AllStale,
        ModeParam::Pending => RunMode::Pending,
        ModeParam::Workflow => RunMode::Workflow,
        ModeParam::Field => RunMode::Field(p.field.ok_or_else(|| invalid("a field run needs `field`"))?),
    })
}

pub(crate) fn money(m: Money) -> Value {
    json!({"currency": String::from(m.currency), "micros": m.micros, "text": format_money(m)})
}

fn unpriced_reason(why: &Unpriced) -> String {
    match why {
        Unpriced::NoModel => "no model is chosen".into(),
        Unpriced::UnknownModel(_) => "the selected model is not in the catalog".into(),
        Unpriced::ByUsage(id) => format!("{id} is priced by usage, measured during the run"),
        Unpriced::AwaitsSource(id) => format!("{id} is priced per second of its source video, whose length isn't known yet"),
        Unpriced::Invalid(message) => message.clone(),
    }
}

/// A quoted step, named by the node on the real canvas it runs for: a node inlined from a technique
/// is priced on the technique node.
fn step_json(step: &StepQuote, node: NodeId) -> Value {
    let (price, reason) = match step.total() {
        Ok(Some(total)) => (money(total), Value::Null),
        Ok(None) => (Value::Null, Value::Null),
        Err(why) => (Value::Null, json!(unpriced_reason(&why))),
    };
    // StepQuote.models contains validated catalog identities, independent of which
    // later control supplied the final unpriced reason.
    json!({"node": node, "jobs": step.jobs_known.then_some(step.jobs), "models": step.models, "price": price, "unpriced": reason})
}

/// A request priced against a document: the response `run.quote` returns, and what `run.start`
/// checks.
pub struct Priced {
    /// The `run.quote` response.
    pub response: Value,
    /// Totals per currency code, in micro-units.
    pub totals: BTreeMap<String, u64>,
    /// Every step priced and every job count known: the totals are the whole cost.
    pub complete: bool,
    /// The budgets allow the run (possibly provisionally), and its results have room.
    pub allowed: bool,
    /// Live Session/source-generation, immutable catalog identity and canonical request.
    /// Budgets remain live rechecks; the trusted host must retain the verified execution
    /// snapshot/definitions after checking this token and before scheduling.
    pub token: String,
}

/// Prices the ACTUAL live Session. The returned launch authority cannot be minted
/// from a copied Project and a caller-asserted revision. Hosts enqueue service requests,
/// then revalidate against this Session before reserving/scheduling. They must freeze the
/// verified inputs/assets/plan and retain these same immutable kind/catalog definitions.
/// NodeKind callbacks are trusted pure definitions; hidden interior mutation is unsupported.
pub fn price(session: &crate::Session, request: &Value) -> Result<Priced, Error> {
    crate::session::guard(|| {
        crate::commands::validate_json(request)?;
        check_requested(request)?;
        let p: RunParams = params(request)?;
        priced_in(&session.context(crate::commands::Phase::Preview), &p)
    })
}

const MAX_BINDING_BYTES: usize = 256 * 1024;
fn binding(c: &Context<'_>, catalog: &RunCatalog, p: &RunParams, limit: usize) -> Result<String, Error> {
    let mode = mode_of(p)?;
    let uses_nodes = mode.takes_nodes();
    let requested: BTreeSet<_> = if uses_nodes { p.nodes.iter().copied().collect() } else { BTreeSet::new() };
    // Fixed fields, explicit mode/optional field and counted UUIDs. Check BEFORE hashing;
    // no project/plan serialization, recursive walk or large temporary JSON allocation.
    let bytes = b"nodecraft.run.quote.v3"
        .len()
        .checked_add(32 + 8 + 8 + 16 + 16 + 32 + 32 + 8 + 1 + 8 + if matches!(mode, RunMode::Field(_)) { 16 } else { 0 })
        .and_then(|n| requested.len().checked_mul(16).and_then(|ids| n.checked_add(ids)))
        .and_then(|n| n.checked_add(fewer::binding_bytes(p)?))
        .and_then(|n| n.checked_add(reuse::binding_bytes(p)?))
        .ok_or_else(|| invalid("run quote binding exceeds its byte budget"))?;
    if bytes > limit {
        return Err(invalid("run quote binding exceeds its byte budget"));
    }
    let mut hash = blake3::Hasher::new();
    hash.update(b"nodecraft.run.quote.v3");
    c.execution.bind(&mut hash);
    hash.update(&c.revision.to_le_bytes());
    hash.update(c.document.id().as_bytes());
    hash.update(p.canvas.as_bytes());
    hash.update(&catalog.0.nonce);
    c.routing.bind(&mut hash);
    // A quote a provider gave since (#663) can price the run differently.
    crate::provider_quotes::bind(c.resources, &mut hash);
    crate::comfy_partner_quotes::bind(c.resources, c.routing.routing.targets(), &mut hash);
    crate::custom_endpoints::bind(&c.routing.routing, c.routing.routing.targets(), &mut hash);
    let (tag, field) = match mode {
        RunMode::Selected => (0, None),
        RunMode::WithUpstream => (1, None),
        RunMode::Field(id) => (2, Some(id)),
        RunMode::AllStale => (3, None),
        RunMode::Pending => (4, None),
        RunMode::Workflow => (5, None),
        RunMode::FromHere => (6, None),
    };
    hash.update(&[tag]);
    if let Some(field) = field {
        hash.update(field.as_bytes());
    }
    hash.update(&u64::try_from(requested.len()).map_err(|_| invalid("too many requested nodes"))?.to_le_bytes());
    for id in requested {
        hash.update(id.as_bytes());
    }
    fewer::bind(p, &mut hash);
    reuse::bind(p, &mut hash);
    Ok(hash.finalize().to_hex().to_string())
}

// UUID/reason records with bounded built-in validation text. Bound each retained format,
// including separators when reused by run.start. Native hook strings never enter the report.
const BLOCKED_BYTES: usize = 16 * 1024;
/// Oversized-media and reshaped-mask reasons listed in a quote, together: each is at most about
/// 310 bytes (a role is at most 128), so these fit in [`BLOCKED_BYTES`].
const MAX_RUN_BLOCKS_LISTED: usize = 50;
/// Cards with a key that doesn't offer their model, listed in a quote.
const MAX_KEYS_LISTED: usize = 20;
fn blocked_reasons(blockers: &[nodecraft_exec::planner::Blocker]) -> Vec<String> {
    use nodecraft_exec::planner::{Reason, TargetReason};
    let mut bytes = 0usize;
    let mut out = Vec::new();
    // Cards without a provider come last: what to do about them is one thing, however many they are, and
    // they mustn't push out what is only said here.
    let mut ordered: Vec<_> = blockers.iter().collect();
    ordered.sort_by_cached_key(|blocker| lacks_provider(&blocker.reason));
    for blocker in ordered.iter().take(if blockers.len() > 100 { 99 } else { 100 }) {
        let (code, text) = match &blocker.reason {
            Reason::NoResult => ("input_unavailable", "an input has no result yet; run the card before it first"),
            Reason::Bypassed => {
                ("bypassed", "a card before it is bypassed and has nothing to pass on to an input; switch its bypass off, or wire a value of that type into it")
            }
            Reason::UnknownKind => ("unknown_kind", "this kind of card is not installed; install its definition"),
            Reason::UnsupportedInputs => ("unsupported_inputs", "these inputs do not go together; check what is wired into the card"),
            Reason::Invalid(_) | Reason::PublicInvalid(_) => ("node_validation", blocker.reason.validation_message()),
            Reason::NotAnOption => ("not_an_option", "a value is not on the list the host fetched; refresh the list or pick another"),
            Reason::ProviderTarget(TargetReason::MissingSelection) => ("endpoint_missing", "no provider endpoint is selected for this card"),
            Reason::ProviderTarget(TargetReason::Mismatch) => ("endpoint_mismatch", "work does not match the selected provider endpoint"),
        };
        // The card it waits for, by its id: which one to run, or to switch.
        let upstream = blocker.upstream.filter(|up| *up != blocker.node && matches!(blocker.reason, Reason::NoResult | Reason::Bypassed));
        let extent = 36 + code.len() + text.len() + 12 + if upstream.is_some() { 36 + 8 } else { 0 };
        if bytes + extent > BLOCKED_BYTES {
            break;
        }
        bytes += extent;
        out.push(match upstream {
            Some(up) => format!("node {} [{code}]: {text} (node {up})", blocker.node),
            None => format!("node {} [{code}]: {text}", blocker.node),
        });
    }
    if out.len() < blockers.len() {
        // Pre-reserved fixed trailer space is within the conservative per-row allowance.
        if bytes + 80 <= BLOCKED_BYTES {
            // Marked as the ones it stands for, if they all only lack a provider.
            let same = if ordered.iter().skip(out.len()).all(|blocker| lacks_provider(&blocker.reason)) { " [endpoint_missing]" } else { "" };
            out.push(format!("[blockers_omitted]{same}: {} additional blockers", blockers.len() - out.len()));
        }
    }
    out
}

/// Why cards among `nodes` can't run on the LiteLLM key they have (#1282), by the card.
fn wrong_keys(c: &Context<'_>, expanded: &nodecraft_exec::technique::Expanded<'_>, nodes: impl IntoIterator<Item = NodeId>) -> BTreeMap<NodeId, String> {
    let wrong = crate::model_catalogs::wrong_keys(c.resources, c.document.canvases(), expanded, nodes);
    wrong.into_iter().take(MAX_KEYS_LISTED).map(|(id, why)| (id, format!("node {} [provider_key]: {why}", expanded.owner(id)))).collect()
}

/// [`blocked_reasons`], where a card without a provider that has the wrong key says that instead: the
/// provider it lacks isn't the one to set up.
fn blocked_with_keys(c: &Context<'_>, expanded: &nodecraft_exec::technique::Expanded<'_>, blockers: &[nodecraft_exec::planner::Blocker]) -> Vec<String> {
    let lacking: BTreeSet<NodeId> = blockers.iter().filter(|blocker| lacks_provider(&blocker.reason)).map(|blocker| blocker.node).collect();
    // What is wrong with a card inside a Technique is said of the Technique's card.
    let inside = expanded.inner.iter().filter(|(_, owner)| lacking.contains(owner)).map(|(id, _)| *id);
    let wrong = wrong_keys(c, expanded, lacking.iter().copied().chain(inside));
    let said: BTreeSet<NodeId> = wrong.keys().map(|id| expanded.owner(*id)).collect();
    let others: Vec<_> = blockers.iter().filter(|blocker| !(lacks_provider(&blocker.reason) && said.contains(&blocker.node))).cloned().collect();
    wrong.into_values().chain(blocked_reasons(&others)).collect()
}

/// Whether all that is wrong is that no provider is set up for the card.
fn lacks_provider(reason: &nodecraft_exec::planner::Reason) -> bool {
    use nodecraft_exec::planner::{Reason, TargetReason};
    match reason {
        Reason::ProviderTarget(TargetReason::MissingSelection) => true,
        Reason::Invalid(_) | Reason::PublicInvalid(_) => reason.validation_message().ends_with(nodecraft_nodes::generation::NO_ROUTE),
        _ => false,
    }
}

/// What the run would read from cards it doesn't run and can't take, or takes as they are (#1258):
/// `{node, from, state}`, where `state` is `missing` (`from` has no result), `bypassed` (it has
/// nothing to pass on) or `outdated` (its result is used although it is out of date).
fn read_json(node: NodeId, from: NodeId, state: &str) -> Value {
    json!({"node": node, "from": from, "state": state})
}
fn unread(blockers: &[nodecraft_exec::planner::Blocker]) -> Vec<Value> {
    use nodecraft_exec::planner::Reason;
    let mut found: Vec<(NodeId, NodeId, &str)> = Vec::new();
    for blocker in blockers {
        let state = match blocker.reason {
            Reason::NoResult => "missing",
            Reason::Bypassed => "bypassed",
            _ => continue,
        };
        // A card may read the same one at two inputs.
        if let Some(read) = blocker.upstream.map(|from| (blocker.node, from, state)).filter(|read| !found.contains(read)) {
            found.push(read);
        }
    }
    found.into_iter().take(MAX_LISTED).map(|(node, from, state)| read_json(node, from, state)).collect()
}

fn admission_reason(error: &Error) -> &'static str {
    if error.kind == ErrorKind::Budget {
        "[admission_limit]: run exceeds admission resource limits; reduce the selection or request size"
    } else {
        "[catalog_mismatch]: select an installed catalog model and check its visible parameters"
    }
}

/// The canvas a run is on. A published technique version is frozen, so a run's results couldn't
/// be recorded there: it is refused before anything is quoted or charged.
fn run_canvas(document: &nodecraft_graph::Project, id: nodecraft_types::CanvasId) -> Result<&nodecraft_graph::Canvas, Error> {
    let canvas = document.canvases().get(&id).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist"))?;
    if canvas.kind() == nodecraft_graph::CanvasKind::Technique {
        return Err(Error::new(ErrorKind::Unsupported, "a published technique version can't be run in place"));
    }
    Ok(canvas)
}

/// Whether a run in `mode` reads the canvas's stale set: a plain selection or field doesn't pay
/// to hash the canvas.
fn looks_at_staleness(mode: &RunMode) -> bool {
    matches!(mode, RunMode::WithUpstream | RunMode::FromHere | RunMode::AllStale | RunMode::Pending | RunMode::Workflow)
}

/// Plans `p` on `document`, leaving out the `settled` nodes, with the technique expansion it
/// planned on.
fn plan_on<'a>(
    c: &Context<'_>,
    document: &'a nodecraft_graph::Project,
    p: &RunParams,
    settled: &BTreeSet<NodeId>,
) -> Result<(nodecraft_exec::technique::Expanded<'a>, Planned, BTreeSet<NodeId>), Error> {
    let canvas = run_canvas(document, p.canvas)?;
    let mode = mode_of(p)?;
    let requested: BTreeSet<NodeId> = p.nodes.iter().copied().collect();
    let stale = if looks_at_staleness(&mode) { nodecraft_exec::staleness::stale(canvas, c.kinds)? } else { BTreeSet::new() };
    // Technique nodes run their versions' nodes, inlined for planning, quoting and admission.
    let expanded = nodecraft_exec::technique::expand(document.canvases(), canvas, c.kinds)?;
    // Planning consults the option lists the host has fetched, so a value off a known list is
    // refused here: before a quote, before admission, before an idempotency key exists.
    let (mut planned, waiting) =
        plan_waiting(&expanded, c.kinds, &mode, &requested, settled, &stale, c.routing.routing.targets(), crate::option_cmds::lookup(c.resources))?;
    if let Planned::Ready(plan) = &mut planned {
        nodecraft_exec::variations::limit(plan, &p.variations);
    }
    Ok((expanded, planned, waiting))
}

/// The results a run from chosen cards on takes as they are although they are out of date: it runs
/// nothing before those cards, so it says which.
fn outdated(
    c: &Context<'_>,
    document: &nodecraft_graph::Project,
    p: &RunParams,
    expanded: &nodecraft_exec::technique::Expanded<'_>,
    plan: &nodecraft_exec::planner::RunPlan,
) -> Result<Vec<Value>, Error> {
    let canvas = run_canvas(document, p.canvas)?;
    let stale = nodecraft_exec::staleness::stale(canvas, c.kinds)?;
    let run = plan.steps.iter().map(|step| expanded.owner(step.node)).collect();
    let found = nodecraft_exec::planner::outdated_inputs(canvas, c.kinds, &run, &stale)?;
    Ok(found.into_iter().take(MAX_LISTED).map(|(node, from)| read_json(node, from, "outdated")).collect())
}

/// The cached results a planned run reuses (#91), if any.
fn reusing(c: &Context<'_>, p: &RunParams, planned: &Planned) -> Result<Option<reuse::Reuse>, Error> {
    match planned {
        Planned::Ready(plan) => reuse::find(c.document, p.canvas, c.kinds, plan, |node| !p.variations.contains_key(&node), &p.if_outdated),
        Planned::Blocked(_) => Ok(None),
    }
}

/// Plans `p` as it runs: nodes whose identical result is already in the project, or whose result it
/// names to be kept, don't run, so the run is planned again from the project with those results in
/// place. They are kept in `kept`, which the plan borrows from, and given back.
fn plan_reusing<'a>(c: &'a Context<'_>, p: &RunParams, kept: &'a mut Option<reuse::Reuse>) -> Result<Reusing<'a>, Error> {
    let (expanded, planned, waiting) = plan_on(c, c.document, p, &BTreeSet::new())?;
    *kept = reusing(c, p, &planned)?;
    let Some(reuse) = kept.as_ref() else { return Ok(Reusing { expanded, planned, waiting, reuse: None }) };
    let (expanded, planned, waiting) = plan_on(c, reuse.project(c.document), p, reuse.settled())?;
    Ok(Reusing { expanded, planned, waiting, reuse: Some(reuse) })
}

/// What [`plan_reusing`] planned.
struct Reusing<'a> {
    expanded: nodecraft_exec::technique::Expanded<'a>,
    planned: Planned,
    waiting: BTreeSet<NodeId>,
    reuse: Option<&'a reuse::Reuse>,
}

/// The steps that ask for several variations while pinning a seed (#808): a model that honours
/// its seed returns the same result each time, at the price of all of them. `{node, variations,
/// seeds}` per step, for the first [`MAX_LISTED`].
fn alike(catalog: &Catalog, canvas: &nodecraft_graph::Canvas, steps: &[StepQuote], most: &BTreeMap<NodeId, usize>) -> Vec<Value> {
    steps
        .iter()
        .filter_map(|step| {
            let node = canvas.nodes().get(&step.node)?;
            let variations = nodecraft_exec::variations::requested(node).min(most.get(&step.node).copied().unwrap_or(usize::MAX));
            if variations < 2 {
                return None;
            }
            let mut seeds: Vec<String> = step.models.iter().filter_map(|id| catalog.get(id)?.pinned_seeds(&node.params, false).ok()).flatten().collect();
            seeds.sort();
            seeds.dedup();
            (!seeds.is_empty()).then(|| json!({"node": step.node, "variations": variations, "seeds": seeds}))
        })
        .take(MAX_LISTED)
        .collect()
}

/// The steps whose catalog price is the most they can cost, not what they will cost. With
/// `later`, the steps fed by another one of the run: what they read isn't there to be measured
/// yet, so a price that goes by its length is the dearest it can be.
pub(crate) fn up_to(catalog: &Catalog, steps: &[StepQuote], later: &BTreeSet<NodeId>) -> Vec<NodeId> {
    let measured = |model: &nodecraft_catalog::ModelDescriptor| {
        matches!(model.pricing, nodecraft_catalog::Pricing::ByTextLength { .. }) || model.modes.iter().any(|mode| mode.document.is_some())
    };
    let bounded = |step: &StepQuote, id: &String| catalog.get(id).is_some_and(|model| model.up_to || (later.contains(&step.node) && measured(model)));
    steps.iter().filter(|step| matches!(step.per_job, Ok(Some(_))) && step.models.iter().any(|id| bounded(step, id))).map(|step| step.node).collect()
}

/// What a quote says whether or not the run can start.
struct Told {
    reused: Vec<NodeId>,
    waiting: Vec<NodeId>,
    waiting_total: usize,
}

impl Told {
    /// The quote of a run that can't start, for these reasons.
    fn refused(self, token: String, reasons: Vec<String>, reads: Vec<Value>, requests: Vec<Value>, requests_complete: bool) -> Priced {
        let mut response = json!({"token": token, "blocked": reasons, "totals": {}, "reused": self.reused, "reads": reads, "waiting": self.waiting, "waiting_total": self.waiting_total, "requests": requests, "requests_complete": requests_complete});
        if let Some(response) = response.as_object_mut() {
            for no in ["complete", "allowed"] {
                response.insert(no.into(), Value::Bool(false));
            }
            for none in ["steps", "blocks", "provisional", "estimated", "resumable", "may_pay_again", "asked_again", "quoted", "up_to"] {
                response.insert(none.into(), Value::Array(Vec::new()));
            }
        }
        Priced { response, totals: BTreeMap::new(), complete: false, allowed: false, token }
    }
}

fn priced(c: &Context<'_>, p: &RunParams, token: String) -> Result<Priced, Error> {
    let kinds = c.kinds;
    let catalog = c.resources.require::<RunCatalog>()?;
    let catalog = catalog.catalog();
    let budget = c.resources.require::<BudgetState>()?;
    let resources = c.resources;
    let mut kept = None;
    let Reusing { expanded, planned, waiting, reuse } = plan_reusing(c, p, &mut kept)?;
    // Nodes a whole-canvas run leaves for the next one, after a batch it feeds (#965).
    let waiting_total = waiting.len();
    let waiting: Vec<NodeId> = waiting.into_iter().take(MAX_LISTED).collect();
    let reused = reuse.map(reuse::Reuse::reused).unwrap_or_default();
    let told = Told { reused, waiting, waiting_total };
    let run_plan = match planned {
        Planned::Ready(run_plan) => run_plan,
        Planned::Blocked(blockers) => {
            // Native hook messages stay private. Built-in/planner validation text is bounded
            // separately; at most one hundred UUID/code records share the report byte cap.
            let reasons = blocked_with_keys(c, &expanded, &blockers);
            let reads = unread(&blockers);
            return Ok(told.refused(token, reasons, reads, Vec::new(), false));
        }
    };
    let reads = match mode_of(p)? {
        RunMode::FromHere => outdated(c, reuse.map_or(c.document, |reuse| reuse.project(c.document)), p, &expanded, &run_plan)?,
        _ => Vec::new(),
    };
    let canvas = &*expanded.canvas;
    crate::generation_catalog::validate_plan(resources, kinds, canvas, run_plan.steps.iter().map(|s| s.node))?;
    let wrong = wrong_keys(c, &expanded, run_plan.steps.iter().map(|step| step.node));
    if !wrong.is_empty() {
        return Ok(told.refused(token, wrong.into_values().collect(), reads, Vec::new(), false));
    }
    // A job that couldn't send its media would fail after the cost was accepted (#675); a mask
    // over an image that changed shape would stretch its strokes (#546): ask first.
    let oversized = media_size::oversized(&run_plan, c.assets);
    // Video past what the model sends in one request would fail in its adapter (#84).
    let video = media_size::too_much_video(&run_plan, c.assets, catalog);
    let reshaped = crate::mask_cmds::binding::reshaped(canvas, kinds, run_plan.steps.iter().map(|s| s.node), &expanded.inner);
    // Parameters and inputs that pass graph validation one by one may still be too many for one
    // model call together (#307): the same admission the call runs, over the jobs known now.
    let (requests, requests_complete) = request_size::requests(&run_plan, c.assets);
    // Refused requests are listed first, so a long list never drops one that blocks the run.
    let (refused_first, admitted): (Vec<_>, Vec<_>) = requests.iter().partition(|r| r.check.refusal.is_some());
    let requests_json: Vec<Value> = refused_first.into_iter().chain(admitted).take(MAX_LISTED).map(|r| r.json(expanded.owner(r.node))).collect();
    // A step whose media alone is too large already says so; one reason per cause.
    let refused = requests.iter().filter(|r| !oversized.iter().any(|o| o.node == r.node)).filter_map(|r| r.reason(expanded.owner(r.node)));
    if !oversized.is_empty() || !video.is_empty() || !reshaped.is_empty() || requests.iter().any(|r| r.check.refusal.is_some()) {
        let reasons: Vec<String> = oversized
            .iter()
            .map(|o| o.reason(expanded.owner(o.node)))
            .chain(video.iter().filter(|v| !oversized.iter().any(|o| o.node == v.node)).map(|v| v.reason(expanded.owner(v.node))))
            .chain(reshaped.iter().map(|id| crate::mask_cmds::binding::reason(expanded.owner(*id))))
            .chain(refused)
            .take(MAX_RUN_BLOCKS_LISTED)
            .collect();
        return Ok(told.refused(token, reasons, reads, requests_json, requests_complete));
    }
    let scratch_headroom = request_scratch(p)?;
    let mut priced = match nodecraft_exec::admission::quote_with_scratch(
        &run_plan,
        canvas,
        kinds,
        catalog,
        nodecraft_exec::admission::MAX_SCRATCH_BYTES.checked_sub(scratch_headroom).ok_or_else(|| invalid("run request metadata exceeds scratch limit"))?,
    ) {
        Ok(priced) => priced,
        Err(error) => {
            return Ok(told.refused(token, vec![admission_reason(&error).into()], reads, requests_json, requests_complete));
        }
    };
    storage::check(&priced, catalog, canvas, c.assets.context().supports_large_assets())?;
    // Prices providers quoted (#663) count against budgets like catalog prices.
    crate::comfy_partner_quotes::apply(resources, &c.routing.routing, canvas, &mut priced)?;
    let found = crate::provider_quotes::found(&run_plan, resources, c.routing.nonce)?;
    let quoted = crate::provider_quotes::apply(&mut priced, &found)?;
    // A custom endpoint (#960) is never free.
    crate::custom_endpoints::apply(&c.routing.routing, &mut priced)?;
    let admission = check(&priced, &budget.budgets, &admission_spent(c, budget))?;
    // A paid result needs a place in the project.
    let no_room = media_room::refusal(c, media_room::Known::of(&run_plan).with(&priced, catalog))?;
    let allowed = admission.allowed() && no_room.is_none();
    let mut totals: BTreeMap<String, u64> = BTreeMap::new();
    totals.extend(priced.totals.iter().map(|(currency, m)| (String::from(*currency), m.micros)));
    let mut totals_json = Map::new();
    for m in priced.totals.values() {
        totals_json.insert(String::from(m.currency), money(*m));
    }
    let owned =
        |nodes: &mut dyn Iterator<Item = NodeId>| nodes.map(|id| expanded.owner(id)).collect::<BTreeSet<_>>().into_iter().take(MAX_LISTED).collect::<Vec<_>>();
    let estimated = owned(&mut priced.estimated());
    let resumable = owned(&mut run_plan.resumable(canvas));
    let may_pay_again = resources
        .get::<crate::run_host::MayPayAgain>()
        .map(|again| again.json(that_cost(&priced).map(|step| (step, expanded.owner(step))), &c.routing.routing, MAX_LISTED))
        .unwrap_or_else(|| json!([]));
    let asked_again = resources
        .get::<crate::run_host::MayPayAgain>()
        .map(|again| again.asked_again(that_cost(&priced).map(|step| (step, expanded.owner(step))), &c.routing.routing))
        .unwrap_or_default();
    let asked_again: Vec<NodeId> = asked_again.into_iter().take(MAX_LISTED).collect();
    let later = run_plan.steps.iter().filter(|step| step.jobs.is_none()).map(|step| step.node).collect();
    let provisional = owned(&mut admission.provisional.iter().copied());
    let quoted = owned(&mut quoted.into_iter());
    let up_to = owned(&mut up_to(catalog, &priced.steps, &later).into_iter());
    let response = json!({
        "steps": priced.steps.iter().take(MAX_LISTED).map(|step| step_json(step, expanded.owner(step.node))).collect::<Vec<_>>(),
        "steps_total": priced.steps.len(),
        "totals": Value::Object(totals_json),
        "complete": priced.is_complete(),
        "allowed": allowed,
        "blocks": admission.blocks.iter().map(|b| b.message()).take(MAX_LISTED).collect::<Vec<_>>(),
        "no_room": no_room,
        "provisional": provisional,
        "estimated": estimated,
        "resumable": resumable,
        "may_pay_again": may_pay_again,
        "asked_again": asked_again,
        "quoted": quoted,
        "up_to": up_to,
        "usual": usual::json(
            &priced.steps,
            &usual::of(resources, &priced.steps),
            usual::known(c, canvas, &priced.steps),
            |id| expanded.owner(id),
            |id| catalog.get(id).and_then(|model| model.pricing.currency()),
        ),
        "reused": told.reused,
        "reads": reads,
        "waiting": told.waiting,
        "waiting_total": told.waiting_total,
        "alike": alike(catalog, canvas, &priced.steps, &p.variations),
        "requests": requests_json,
        "requests_complete": requests_complete,
        "token": token,
    });
    Ok(Priced { response, totals, complete: priced.is_complete(), allowed, token })
}

/// The steps of `priced` that send something and aren't known to be free.
fn that_cost(priced: &nodecraft_exec::cost::Quote) -> impl Iterator<Item = NodeId> + '_ {
    priced.steps.iter().filter(|step| !step.runs_nothing() && !matches!(step.total(), Ok(None))).map(|step| step.node)
}

fn priced_in(c: &Context<'_>, p: &RunParams) -> Result<Priced, Error> {
    let catalog = c.resources.require::<RunCatalog>()?;
    let token = binding(c, catalog, p, MAX_BINDING_BYTES)?;
    priced(c, p, token)
}

fn run_quote(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    if c.phase == crate::commands::Phase::Preview {
        return Ok(Effect::None { result: Value::Null });
    }
    check_requested(value)?;
    let p: RunParams = params(value)?;
    Ok(Effect::None { result: priced_in(c, &p)?.response })
}

fn enabled_quote(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    check_requested(value)?;
    let p: RunParams = params(value)?;
    run_canvas(c.document, p.canvas)?;
    c.resources.require::<RunCatalog>()?;
    c.resources.require::<BudgetState>()?;
    mode_of(&p).map(|_| ())
}

// Fixed allowance covers binding tokens, bounded command envelopes, formatting and
// fixed typed shells; per-node entries cover parsed Vec plus simultaneous BTreeSet.
fn request_scratch(p: &RunParams) -> Result<usize, Error> {
    use nodecraft_exec::admission::measure::{add, mul};
    let nodes = mul(p.nodes.len(), std::mem::size_of::<NodeId>() + std::mem::size_of::<(NodeId, ())>() + 48)?;
    let outdated = nodecraft_exec::admission::measure::entries::<NodeId, ()>(p.if_outdated.len())?;
    add(16 * 1024, add(nodes, add(outdated, nodecraft_exec::admission::measure::entries::<NodeId, usize>(p.variations.len())?)?)?)
}
fn start_metadata(value: &Value) -> Result<usize, Error> {
    use nodecraft_exec::admission::measure::{add, entries, mul};
    let nodes = value.get("nodes").and_then(Value::as_array).map_or(0, Vec::len);
    let accept = value.get("accept");
    let token = accept.and_then(|a| a.get("token")).and_then(Value::as_str).map_or(0, str::len);
    let mut n = add(
        std::mem::size_of::<PreparedRun>()
            .checked_sub(std::mem::size_of::<nodecraft_exec::admission::AdmittedRunPlan>() + std::mem::size_of::<nodecraft_exec::cost::Quote>())
            .ok_or_else(|| invalid("run metadata representation overflow"))?
            + std::mem::size_of::<Box<PreparedRun>>(),
        add(mul(nodes, std::mem::size_of::<NodeId>())?, token)?,
    )?;
    let fewer = value.get("variations").and_then(Value::as_object).map_or(0, Map::len);
    n = add(n, entries::<NodeId, usize>(fewer)?)?;
    n = add(n, entries::<NodeId, ()>(value.get("if_outdated").and_then(Value::as_array).map_or(0, Vec::len))?)?;
    for amounts in ["amounts", "stop_at"].into_iter().filter_map(|field| accept?.get(field)?.as_object()) {
        n = add(n, entries::<String, u64>(amounts.len())?)?;
        for k in amounts.keys() {
            n = add(n, k.len())?;
        }
    }
    if n > nodecraft_exec::admission::MAX_SCRATCH_BYTES / 2 {
        return Err(invalid("run request metadata exceeds scratch limit"));
    }
    Ok(n)
}
#[cfg(test)]
thread_local! {static PREPARED_COPIES:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};}
/// Private owned execution authority; its preparation envelope is per object, not per queue.
pub struct PreparedRun {
    admitted: nodecraft_exec::admission::AdmittedRunPlan,
    quote: nodecraft_exec::cost::Quote,
    run: RunParams,
    accept: Accept,
    routing_nonce: Option<[u8; 32]>,
    bindings: Vec<(NodeId, crate::provider_routing::RegisteredProvider)>,
    /// The cached results the run reuses (#91), to apply before it starts.
    reuse: Option<Changeset>,
    /// The nodes that don't run because they reuse a result.
    reused: Vec<NodeId>,
    /// The binding the run was prepared under: the accepted quote's, or the one after the reused
    /// results were applied.
    bound: String,
    /// The media files it brings into the project at least.
    media: u64,
    /// How many requests it buys again that an earlier run may have been charged for (`may_pay_again` of
    /// `run.quote`).
    pays_again: crate::run_host::Again,
    project: nodecraft_types::ProjectId,
}
impl PreparedRun {
    pub(crate) fn media(&self) -> u64 {
        self.media
    }
    pub(crate) fn reuses(&self) -> bool {
        self.reuse.is_some()
    }
    /// The cached results to apply before the run starts; after applying them, [`Self::rebind`]
    /// the run to the document they made.
    pub(crate) fn take_reuse(&mut self) -> Option<Changeset> {
        self.reuse.take()
    }
    /// The nodes that don't run because they reuse a result.
    pub(crate) fn take_reused(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.reused)
    }
    /// Binds the run to `c`, the document right after its reused results were applied: the
    /// document it was planned on.
    pub(crate) fn rebind(&mut self, c: &Context<'_>) -> Result<(), Error> {
        self.bound = binding(c, c.resources.require::<RunCatalog>()?, &self.run, MAX_BINDING_BYTES)?;
        Ok(())
    }
    /// Counts the seeds of its workflow cards on in `counts`, from the results on `document`.
    pub(crate) fn count_seeds(&mut self, counts: &nodecraft_exec::run::SeedCounts, document: &nodecraft_graph::Project) {
        if let Some(live) = document.canvases().get(&self.run.canvas) {
            self.admitted.count_seeds(counts, live);
        }
    }
    pub fn quote(&self) -> &nodecraft_exec::cost::Quote {
        &self.quote
    }
    pub fn canvas_id(&self) -> CanvasId {
        self.run.canvas
    }
    /// The project it was accepted in.
    pub(crate) fn project(&self) -> nodecraft_types::ProjectId {
        self.project
    }
    /// Whether the run has a step for `node`.
    pub(crate) fn runs(&self, node: NodeId) -> bool {
        self.admitted.planned_nodes().any(|planned| planned == node)
    }
    /// The most the run may reserve per currency: the accepted amount, or the one to stop at where
    /// that is higher.
    pub fn ceiling(&self) -> Result<BTreeMap<nodecraft_types::Currency, u64>, Error> {
        let mut most = accepted_limits(&self.accept)?;
        for (currency, micros) in self.accept.stop_at.as_ref().map(limits).transpose()?.into_iter().flatten() {
            let had = most.entry(currency).or_insert(0);
            *had = (*had).max(micros);
        }
        Ok(most)
    }
    /// The caller accepted a price that is partly unknown.
    pub fn partial(&self) -> bool {
        self.accept.partial
    }
    /// How many requests the run buys again that may already have been charged.
    pub fn pays_again(&self) -> u64 {
        self.pays_again.requests.into()
    }

    /// How many of them were perhaps sent from another account than the one in use: nobody knows.
    pub fn account_unknown(&self) -> u64 {
        self.pays_again.account_unknown.into()
    }
    /// How many jobs of unknown price the run may admit.
    pub fn unpriced_jobs(&self) -> u64 {
        self.accept.unpriced_jobs.unwrap_or(0)
    }
}
/// The accepted amounts by currency: the run's ceiling (#366). A code that isn't a currency is
/// refused rather than ignored, so the caller never believes it accepted an amount it didn't.
fn accepted_limits(accept: &Accept) -> Result<BTreeMap<nodecraft_types::Currency, u64>, Error> {
    limits(&accept.amounts)
}
fn limits(amounts: &BTreeMap<String, u64>) -> Result<BTreeMap<nodecraft_types::Currency, u64>, Error> {
    amounts
        .iter()
        .map(|(code, micros)| {
            nodecraft_types::Currency::try_from(code.clone())
                .map(|currency| (currency, *micros))
                .map_err(|_| invalid("an accepted amount names an invalid currency"))
        })
        .collect()
}
fn accept_quote(c: &Context<'_>, quote: &nodecraft_exec::cost::Quote, accept: &Accept) -> Result<(), Error> {
    accepted_limits(accept)?;
    let budget = c.resources.require::<BudgetState>()?;
    if !check(quote, &budget.budgets, &admission_spent(c, budget))?.allowed() {
        return Err(invalid("the run exceeds current budgets"));
    }
    if !quote.is_complete() && !accept.partial {
        return Err(invalid("part of the price is unknown; explicit partial consent is required"));
    }
    // Unknown-price steps need an explicit count of such jobs, at least what the quote shows
    // (a deferred step counts as one job here, as it does for its price).
    let nodes: BTreeSet<NodeId> = quote.unpriced().map(|(node, _)| node).collect();
    let unpriced = quote
        .steps
        .iter()
        .filter(|step| nodes.contains(&step.node))
        .try_fold(0u64, |n, step| n.checked_add(step.jobs))
        .ok_or_else(|| invalid("the quote's job count is out of range"))?;
    if unpriced > 0 && accept.unpriced_jobs.is_none_or(|accepted| accepted < unpriced) {
        return Err(invalid("part of the price is unknown; accept a count of unknown-price jobs (`unpriced_jobs`) covering the quote"));
    }
    for (currency, total) in &quote.totals {
        let agreed = accept.amounts.get(&String::from(*currency)).copied().unwrap_or(0);
        if total.micros > agreed {
            return Err(invalid("the run costs more than was accepted"));
        }
    }
    if let Some(stop_at) = &accept.stop_at {
        let stop_at = limits(stop_at)?;
        if stop_at.is_empty() || quote.totals.iter().any(|(currency, total)| stop_at.get(currency).is_none_or(|limit| *limit < total.micros)) {
            return Err(invalid("the run would stop before it did what its known price is for; stop at that amount or a higher one"));
        }
    }
    Ok(())
}
pub(crate) fn authorize(
    c: &Context<'_>,
    prepared: PreparedRun,
    options: nodecraft_exec::run::RunOptions,
) -> Result<(AuthorizedRun, nodecraft_exec::run::Progress), Error> {
    let catalog = c.resources.require::<RunCatalog>()?;
    storage::check(&prepared.quote, catalog.catalog(), prepared.admitted.canvas(), c.assets.context().supports_large_assets())?;
    if prepared.routing_nonce != c.routing.nonce || binding(c, catalog, &prepared.run, MAX_BINDING_BYTES)? != prepared.bound {
        return Err(invalid("the prepared run is stale; quote and prepare again"));
    }
    let canvas = c.document.canvases().get(&prepared.run.canvas).ok_or_else(|| invalid("canvas does not exist"))?;
    // Nodes inlined from a technique are only on the admitted copy; the rest are checked again
    // against the document.
    let admitted = &prepared.admitted;
    crate::generation_catalog::validate_plan(c.resources, c.kinds, canvas, admitted.planned_nodes().filter(|id| !admitted.is_inlined(*id)))?;
    crate::generation_catalog::validate_plan(c.resources, c.kinds, admitted.canvas(), admitted.planned_nodes().filter(|id| admitted.is_inlined(*id)))?;
    accept_quote(c, &prepared.quote, &prepared.accept)?;
    let ceiling = crate::run_ceiling::RunCeiling::new(accepted_limits(&prepared.accept)?, prepared.accept.unpriced_jobs.unwrap_or(0));
    let ceiling = match &prepared.accept.stop_at {
        Some(stop_at) => ceiling.stopping_at(limits(stop_at)?, usual::of(c.resources, &prepared.quote.steps)),
        None => ceiling,
    };
    let (run, progress) = nodecraft_exec::run::Run::start_admitted(prepared.admitted, c.kinds, options)?;
    // Measured usage is charged at a model's token rates only when the step runs that one model:
    // a combined price has no single set of rates to apply.
    let rates = prepared
        .quote
        .steps
        .iter()
        .filter_map(|step| match step.models.as_slice() {
            [model] => catalog.catalog().get(model).and_then(|m| m.usage.clone()).map(|rates| (step.node, rates)),
            _ => None,
        })
        .collect();
    Ok((AuthorizedRun { run, bindings: prepared.bindings, quote: prepared.quote, ceiling, rates, project: c.document.id() }, progress))
}
fn run_start(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    if c.phase == crate::commands::Phase::Preview {
        return Ok(Effect::None { result: Value::Null });
    }
    check_requested(value)?;
    // Parsed request is admitted temporary ownership before deserialization, and moves
    // into witness ownership only after its aggregate reservation succeeds below.
    let metadata = start_metadata(value)?;
    let (run, accept) = params::<StartParams>(value)?.split();
    let catalog = c.resources.require::<RunCatalog>()?;
    let token = binding(c, catalog, &run, MAX_BINDING_BYTES)?;
    if token != accept.token {
        return Err(invalid("the run changed since quotation; quote again"));
    }
    let mut kept = None;
    let Reusing { expanded, planned, reuse, .. } = plan_reusing(c, &run, &mut kept)?;
    // Preflight ALL snapshot ownership before the single snapshot clone.
    nodecraft_exec::admission::measure::canvas(&expanded.canvas)?;
    let plan = match planned {
        Planned::Ready(plan) => plan,
        Planned::Blocked(blockers) => return Err(invalid(blocked_with_keys(c, &expanded, &blockers).join("; "))),
    };
    let reused = reuse.map(reuse::Reuse::all).unwrap_or_default();
    let applied = reuse.filter(|reuse| !reuse.changes.is_empty()).map(|reuse| Changeset::new(reuse.changes.clone()));
    // Every node reuses a result: there is nothing to run, only the results to apply, if any.
    if plan.steps.is_empty() && !reused.is_empty() {
        accepted_limits(&accept)?;
        return Ok(match applied {
            Some(changes) => Effect::Edit { changes, result: json!({"reused": reused}), gesture: None },
            None => Effect::None { result: json!({"reused": reused}) },
        });
    }
    crate::generation_catalog::validate_plan(c.resources, c.kinds, &expanded.canvas, plan.steps.iter().map(|s| s.node))?;
    if let Some(wrong) = wrong_keys(c, &expanded, plan.steps.iter().map(|step| step.node)).into_values().next() {
        return Err(invalid(wrong));
    }
    if let Some(oversized) = media_size::oversized(&plan, c.assets).first() {
        return Err(invalid(oversized.reason(expanded.owner(oversized.node))));
    }
    if let Some(video) = media_size::too_much_video(&plan, c.assets, c.resources.require::<RunCatalog>()?.catalog()).first() {
        return Err(invalid(video.reason(expanded.owner(video.node))));
    }
    if let Some(reason) = request_size::requests(&plan, c.assets).0.iter().find_map(|r| r.reason(expanded.owner(r.node))) {
        return Err(invalid(reason));
    }
    if let Some(mask) = crate::mask_cmds::binding::reshaped(&expanded.canvas, c.kinds, plan.steps.iter().map(|s| s.node), &expanded.inner).first() {
        return Err(invalid(crate::mask_cmds::binding::reason(expanded.owner(*mask))));
    }
    #[cfg(test)]
    PREPARED_COPIES.with(|n| n.set(n.get() + 1));
    let mut limits = nodecraft_exec::admission::AdmissionLimits::default();
    let temporary = nodecraft_exec::admission::measure::add(metadata, request_scratch(&run)?)?;
    limits.scratch_bytes = limits.scratch_bytes.checked_sub(temporary).ok_or_else(|| invalid("run request metadata exceeds scratch limit"))?;
    // Read before admission takes the plan; applied to the admitted quote below.
    let known = media_room::Known::of(&plan);
    let found = crate::provider_quotes::found(&plan, c.resources, c.routing.nonce)?;
    let (mut admitted, mut quote) = nodecraft_exec::admission::admit_run_with_targets(
        plan,
        run.canvas,
        nodecraft_exec::run::snapshot(expanded.canvas),
        c.kinds,
        catalog.catalog(),
        limits,
        c.routing.routing.targets(),
    )
    .map_err(|error| Error::new(error.kind, admission_reason(&error)))?;
    storage::check(&quote, catalog.catalog(), admitted.canvas(), c.assets.context().supports_large_assets())?;
    crate::comfy_partner_quotes::apply(c.resources, &c.routing.routing, admitted.canvas(), &mut quote)?;
    crate::provider_quotes::apply(&mut quote, &found)?;
    crate::custom_endpoints::apply(&c.routing.routing, &mut quote)?;
    // Parsed request ownership is transferred, never cloned. Reserve all extra metadata
    // before Box/PreparedRun retention; quote ownership was pre-admitted inside exec.
    admitted.reserve_metadata(metadata)?;
    let bindings = capture_bindings(&mut admitted, &c.routing.routing)?;
    accept_quote(c, &quote, &accept)?;
    let media = known.with(&quote, catalog.catalog());
    if let Some(reason) = media_room::refusal(c, media)? {
        return Err(Error::new(ErrorKind::Conflict, reason));
    }
    let bound = accept.token.clone();
    let sends = that_cost(&quote).map(|step| (step, expanded.inner.get(&step).copied().unwrap_or(step)));
    let pays_again = c.resources.get::<crate::run_host::MayPayAgain>().map(|again| again.count(sends, &c.routing.routing)).unwrap_or_default();
    Ok(Effect::PreparedRun {
        prepared: Box::new(PreparedRun {
            admitted,
            quote,
            run,
            accept,
            routing_nonce: c.routing.nonce,
            bindings,
            reuse: applied,
            reused,
            bound,
            media,
            pays_again,
            project: c.document.id(),
        }),
    })
}

fn enabled_start(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    check_requested(value)?;
    let (run, _) = params::<StartParams>(value)?.split();
    run_canvas(c.document, run.canvas)?;
    c.resources.require::<RunCatalog>()?;
    c.resources.require::<BudgetState>()?;
    if !c.services.contains_run_host() {
        return Err(Error::new(ErrorKind::Unsupported, "this host can't run jobs"));
    }
    mode_of(&run).map(|_| ())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordResult {
    node: NodeId,
    generation: Generation,
    /// Kept by hand, like a partial answer (#504): it doesn't replace the node's active result.
    #[serde(default)]
    keep: bool,
    /// Put the result on a new card with this id, a copy of `node` beside it, instead of in
    /// `node`'s history: an extra variation on a canvas that lays them out as cards (#808).
    #[serde(default)]
    card: Option<NodeId>,
    /// The variations after this one (#808): when any is in `node`'s history already (it is
    /// recorded after a restart), it goes before them and doesn't become the active result.
    #[serde(default)]
    later: Vec<GenerationId>,
    /// Batch items that finished after a restart (#1239): the result takes the place of the partial
    /// one with its id, which stays active if it was. Without that one it is recorded as usual.
    #[serde(default)]
    fill: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordParams {
    canvas: CanvasId,
    results: Vec<RecordResult>,
}

fn run_record(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let p: RecordParams = params(value)?;
    if p.results.is_empty() || p.results.len() > MAX_RESULTS {
        return Err(invalid(format!("record 1 to {MAX_RESULTS} results")));
    }
    let canvas = c.document.canvases().get(&p.canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist"))?;
    let mut seen = BTreeSet::new();
    let mut changes = Vec::new();
    let mut placed = Vec::new();
    for result in p.results {
        if !seen.insert(result.node) {
            return Err(invalid("a node is recorded twice"));
        }
        let node = canvas.nodes().get(&result.node).ok_or_else(|| Error::new(ErrorKind::NotFound, "a recorded node is not on the canvas"))?;
        if result.fill && (result.keep || result.card.is_some() || !result.later.is_empty()) {
            return Err(invalid("a result that completes a partial one isn't kept by hand or a variation"));
        }
        if result.later.len() >= MAX_VARIATIONS {
            return Err(invalid(format!("a variation has fewer than {MAX_VARIATIONS} after it")));
        }
        changes.extend(match result.card {
            Some(card) => {
                if result.keep || !seen.insert(card) {
                    return Err(invalid("a variation's card is recorded once, and not kept by hand"));
                }
                crate::variation_cmds::card_changes(p.canvas, canvas, node, card, result.generation, &mut placed)?
            }
            None if result.fill => fill_changes(p.canvas, node, result.generation)?,
            None if result.keep => keep_changes(p.canvas, node, result.generation)?,
            None if !result.later.is_empty() => record_before_changes(p.canvas, node, result.generation, &result.later)?,
            None => record_changes(p.canvas, node, result.generation)?,
        });
    }
    Ok(Effect::Edit { changes: Changeset::new(changes), result: json!({"recorded": seen.len()}), gesture: None })
}

fn enabled_record(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    let p: RecordParams = params(value)?;
    c.document.canvases().get(&p.canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist")).map(|_| ())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportParams {
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    limit: Option<usize>,
}

/// Encoded JSON page ceiling, including CSV escapes and the pagination envelope.
const MAX_EXPORT_JSON_BYTES: usize = 768 * 1024;

fn export_params(value: &Value) -> Result<ExportParams, Error> {
    let p: ExportParams = params(value)?;
    if p.limit == Some(0) {
        return Err(invalid("export limit must be at least 1"));
    }
    Ok(p)
}

/// JSON string content bytes (quotes belong to the envelope). UTF-8 stays literal in serde_json.
fn escaped_csv_bytes(bytes: &[u8]) -> Option<usize> {
    bytes.iter().try_fold(0_usize, |sum, byte| {
        let size = match byte {
            b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 8 | 12 => 2,
            0..=31 => 6,
            _ => 1,
        };
        sum.checked_add(size)
    })
}

fn csv_page(usage: &UsageLog, p: &ExportParams, ceiling: usize) -> Result<Value, Error> {
    let total = usage.listed();
    let limit = p.limit.unwrap_or(MAX_EXPORT_ROWS).min(MAX_EXPORT_ROWS);
    // Reserve the longest possible continuation number, even on the terminal page.
    let envelope = serde_json::to_vec(&json!({"csv":"", "total":total, "next_offset":usize::MAX}))
        .map_err(|_| Error::new(ErrorKind::Internal, "the export envelope couldn't be encoded"))?
        .len();
    let mut header = Vec::new();
    usage.write_scoped_csv_rows(&mut header, usize::MAX, 0).map_err(|_| Error::new(ErrorKind::Internal, "the usage header couldn't be written"))?;
    let mut encoded = escaped_csv_bytes(&header)
        .and_then(|n| n.checked_add(envelope))
        .filter(|n| *n <= ceiling)
        .ok_or_else(|| invalid("export byte limit cannot fit the CSV header"))?;
    let mut out = Vec::new();
    out.try_reserve_exact(ceiling).map_err(|_| Error::new(ErrorKind::Internal, "the export page couldn't be allocated"))?;
    let written = usage
        .write_scoped_csv_rows_while(&mut out, p.offset, limit, |row| {
            let Some(next) = escaped_csv_bytes(row).and_then(|n| encoded.checked_add(n)).filter(|n| *n <= ceiling) else { return false };
            encoded = next;
            true
        })
        .map_err(|_| Error::new(ErrorKind::Internal, "the usage log couldn't be written"))?;
    if written == 0 && p.offset < total {
        return Err(invalid("export byte limit cannot fit a usage row"));
    }
    let csv = String::from_utf8(out).map_err(|_| Error::new(ErrorKind::Internal, "the usage log isn't UTF-8"))?;
    let next = p.offset.saturating_add(written);
    Ok(json!({"csv":csv,"total":total,"next_offset":(next < total).then_some(next)}))
}

fn export_csv(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let p = export_params(value)?;
    let usage = c.resources.require::<UsageSnapshot>()?;
    Ok(Effect::None { result: csv_page(&usage.0, &p, MAX_EXPORT_JSON_BYTES)? })
}

fn enabled_export(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    export_params(value)?;
    c.resources.require::<UsageSnapshot>().map(|_| ())
}

fn run_schema_properties() -> Value {
    json!({
        "canvas": {"type": "string", "format": "uuid"},
        "mode": {"type": "string", "enum": ["selected", "with_upstream", "from_here", "field", "all_stale", "pending", "workflow"]},
        "nodes": {"type": "array", "maxItems": MAX_REQUESTED, "items": {"type": "string", "format": "uuid"}},
        "field": {"type": "string", "format": "uuid"},
        "variations": {"type": "object", "additionalProperties": {"type": "integer", "minimum": 1, "maximum": MAX_VARIATIONS}},
        "if_outdated": {"type": "array", "maxItems": MAX_REQUESTED, "items": {"type": "string", "format": "uuid"}}
    })
}

fn quote_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false,
        "required": ["canvas", "mode"], "properties": run_schema_properties()})
}

fn start_schema() -> Value {
    let mut properties = run_schema_properties();
    if let Some(map) = properties.as_object_mut() {
        map.insert(
            "accept".into(),
            json!({"type": "object", "additionalProperties": false, "required": ["token"], "properties": {
                "token": {"type": "string"},
                "amounts": {"type": "object", "additionalProperties": {"type": "integer", "minimum": 0}},
                "partial": {"type": "boolean"},
                "unpriced_jobs": {"type": "integer", "minimum": 0},
                "stop_at": {"type": "object", "additionalProperties": {"type": "integer", "minimum": 0}}}}),
        );
    }
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false,
        "required": ["canvas", "mode", "accept"], "properties": properties})
}

fn record_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false,
        "required": ["canvas", "results"], "properties": {
            "canvas": {"type": "string", "format": "uuid"},
            "results": {"type": "array", "minItems": 1, "maxItems": MAX_RESULTS, "items": {"type": "object", "additionalProperties": false,
                "required": ["node", "generation"], "properties": {"node": {"type": "string", "format": "uuid"}, "generation": {"type": "object",
                    "required": ["id"], "properties": {"id": {"type": "string", "format": "uuid"}, "outputs": {"type": "array"}, "input_hash": {"type": "string"}}},
                    "keep": {"type": "boolean"}, "fill": {"type": "boolean"}, "card": {"type": "string", "format": "uuid"},
                    "later": {"type": "array", "maxItems": MAX_VARIATIONS - 1, "items": {"type": "string", "format": "uuid"}}}}}}})
}

fn export_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": [], "properties": {
        "offset": {"type": "integer", "minimum": 0}, "limit": {"type": "integer", "minimum": 1, "maximum": MAX_EXPORT_ROWS}}})
}

pub fn specs() -> Vec<CommandSpec> {
    let [run_from_here, run_changed, run_workflow] = whole::specs();
    vec![
        CommandSpec {
            id: "run.quote",
            label: "Price a run",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: quote_schema,
            params_doc: "{canvas, mode: selected|with_upstream|from_here|field|all_stale|pending|workflow, nodes?: [NodeId], field?: FieldId, variations?: {NodeId: count}, if_outdated?: [NodeId]} -> {steps: [{node, jobs, models, price, unpriced}] (first 500), steps_total, totals: {CUR: {currency, micros, text}}, complete, allowed, blocks, no_room, provisional, estimated, resumable, may_pay_again, asked_again, quoted, up_to, usual, reused, waiting, waiting_total, alike, reads, requests, requests_complete, blocked?, token}. `nodes` is used by selected, with_upstream and from_here. `from_here` (run.from_here) runs the named cards and everything after them that has to be made again, and nothing before them. `variations` runs at most that many of a card's variations, each a new result, for making only those an earlier run didn't: {NodeId: count} for cards in `nodes`, with selected and with_upstream. `if_outdated`, with the same two, names cards in `nodes` that run only when a card they read runs too, or their result is out of date, part-made or missing; otherwise they keep it and are listed in `reused`. It is for the cards between two others, which would feed the later one an old result if they were left out. `blocks` says which budgets refuse the price, `no_room` (or null) why the project has no room for the media the run makes, and `blocked` what else is in the way; each makes `allowed` false. `pending` covers every generation, action and technique node that is stale, part-made or has no result, with the upstream it needs (run.changed); `workflow` adds every other generation and technique node (run.workflow). Both also run any node with work between two of their nodes, so nothing runs from an outdated input. These two and `from_here` list in `waiting` (first 500; `waiting_total` counts them all) the nodes left for a later run because they follow a batch fed by this one (a batch collects existing results). `reads` lists [{node, from, state}] for results of cards the run doesn't run (first 500): `missing` (`from` has none, which blocks the run), `bypassed` (`from` is bypassed with nothing to pass on, which blocks it too) and, with from_here, `outdated` (used as it is although it is out of date). `reused` lists nodes with caching on (node.cache_set) whose identical result is already in the project, and those in `if_outdated` that keep theirs: they aren't steps and cost nothing. `quoted` lists by-usage nodes priced from their providers' quotes (run.estimate). `up_to` lists nodes whose price is the most they can cost: the provider measures what it bills, so they may cost less. `usual` lists [{node, model, jobs, currency, each, listed, last}] for nodes without a price: `each` is the most one of the last jobs of that model cost here, or null when none did; `listed` is what the LiteLLM server the node runs on lists the model at, {text, rates: [{per, price}]}, `text` never null, or null; `last` is what the node's own last run on this model and key cost, {currency, micros, text, whole}, `whole` false when some of its jobs didn't say, or null when nothing is known: a run that still goes on doesn't count, and it is read from this program's own usage log, which the standalone CLI's quote has none of. None of them is a price for this run: it stays unknown, and a budget blocks it. `alike` lists [{node, variations, seeds}] for nodes asking for several variations with a pinned seed: a deterministic model returns the same result each time, at the price of all of them. `resumable` lists batch nodes priced for every item that may run only the items their partial result lacks. `may_pay_again` lists [{node, requests}] for nodes whose last run sent requests that may have been charged and brought no result, and that this run doesn't ask for again but sends anew, at a charge of their own: look for them in the provider account first, or settle them (usage.unresolved). `account_unknown`, when there, says for how many of them nobody knows whether they were sent from the account whose key is in use now. `asked_again` lists the nodes whose last run sent such requests too, but that this run asks for again under the key they had, which buys nothing twice. `requests` lists, per node whose model calls are already known, its largest call counted against one call's limits (`values`, `inputs`, `bytes`, `media_bytes`, each with its `*_limit`) and why it would be `refused` (`jobs` of `total_jobs` checked; refused first, first 500); a refused call blocks the run. `requests_complete` is false when some known calls were left to runtime admission (at most 4,096 are checked, each node's first before any node's second). Read-only.",
            enabled: enabled_quote,
            run: run_quote,
        },
        estimate::spec(),
        run_from_here,
        run_changed,
        run_workflow,
        CommandSpec {
            id: "run.start",
            label: "Run",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: start_schema,
            params_doc: "{canvas, mode, nodes?, field?, variations?, if_outdated?, accept: {token, amounts: {CUR: micros}, partial?: bool, unpriced_jobs?: count, stop_at?: {CUR: micros}}}; starts the run only if it is still exactly what run.quote priced (`token`), the budgets allow it, the accepted amounts cover every currency's total, `partial` is set when part of the price isn't known, and `unpriced_jobs` covers the quote's jobs of unknown price. While it runs, the amounts are a ceiling on what it may reserve per currency and `unpriced_jobs` on how many unknown-price jobs it may admit, including deferred fan-out and retries under new keys. `stop_at` is the most the run may cost altogether: what jobs of unknown price turn out to cost counts too, and no job is sent once it is reached or likely to be passed (the first job of a model never charged before goes alone, to learn what one costs; a job that costs more than any before it can still end above the amount). It must cover the totals, and never raises a budget. A job refused there fails with a reason that says so; quote again to run what is missing: a batch then runs only the items its result lacks, and for a card with several variations `variations` says how many are left to make (its reason names them). The cached results the quote listed in `reused` are applied first, as one undo step, and the result adds `reused`; when every planned node reuses, nothing runs and the result is {reused}.",
            enabled: enabled_start,
            run: run_start,
        },
        CommandSpec {
            id: "run.record",
            label: "Record run results",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: record_schema,
            params_doc: "{canvas, results: [{node: NodeId, generation: graph::Generation, keep?: bool, fill?: bool}]}; records each result as the node's new active generation, all in one undo step. A `keep` result (a partial answer kept by hand) joins the history without replacing the active generation, and becomes it only when there is none. A `card` result (an extra variation on a canvas set to canvas.set_variation_cards) goes on a new card with that id instead: a copy of the node, beside it, wired to the same inputs, holding just that result. `later` lists the variations after this one: when one of them is recorded already (this one finished after a restart), this result goes before it in the history and doesn't become the active one. A `fill` result (batch items that finished after a restart) takes the place of the partial result with its id; it must have the same items and keep every value that one has. For the host that ran the jobs.",
            enabled: enabled_record,
            run: run_record,
        },
        CommandSpec {
            id: "usage.export_csv",
            label: "Export usage as CSV",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: export_schema,
            params_doc: "{offset?, limit? (≤ 2000)} -> {csv, total, next_offset}; one page of the usage log as CSV (formula cells neutralised). Read-only.",
            enabled: enabled_export,
            run: export_csv,
        },
    ]
}

mod ahead;
mod caps;
mod estimate;
mod fewer;
mod media_room;
mod media_size;
mod request_size;
mod reuse;
mod storage;
mod usual;
mod whole;
pub(crate) use ahead::assumed;
pub use ahead::{from_here_steps, quote_ahead};
pub use caps::is_far_from_caps;
pub(crate) use estimate::jobs as estimate_jobs;
pub use estimate::{EstimateJob, Estimating};
pub(crate) use media_room::of_job as media_of_job;
pub(crate) use usual::Going;
pub use usual::{LastAsked, LastCost, StillGoing, last_asked, last_costs, still_going};
pub(crate) use whole::schema_of;
pub use whole::{CHANGED_MODE, FROM_HERE_MODE, WORKFLOW_MODE};

#[cfg(test)]
mod tests;

/// Authorized work and only the bindings selected by its immutable admission witness.
pub struct AuthorizedRun {
    quote: nodecraft_exec::cost::Quote,
    /// What the caller accepted, as a cumulative ceiling on the run's priced reservations.
    ceiling: crate::run_ceiling::RunCeiling,
    run: nodecraft_exec::run::Run,
    bindings: Vec<(NodeId, crate::provider_routing::RegisteredProvider)>,
    /// Per-token rates of each step that runs one model with them (#595).
    rates: BTreeMap<NodeId, nodecraft_catalog::TokenRates>,
    /// The project the run started in, which its jobs are charged to (#847).
    project: nodecraft_types::ProjectId,
}
impl std::ops::Deref for AuthorizedRun {
    type Target = nodecraft_exec::run::Run;
    fn deref(&self) -> &Self::Target {
        &self.run
    }
}
impl AuthorizedRun {
    /// The scheduler limits for this run: the defaults, with each bound target that sets its own
    /// cap on jobs at once (a ComfyUI server's, #864; a plugin template's, #174).
    pub fn lane_limits(&self) -> Result<nodecraft_exec::scheduler::Limits, Error> {
        let mut limits = nodecraft_exec::scheduler::Limits::default();
        for (_, binding) in &self.bindings {
            if let Some(limit) = binding.limit() {
                limits.set_target_limit(binding.target(), limit)?;
            }
        }
        Ok(limits)
    }
    /// Each bound target with its own cap on jobs at once, or `None` where it has none.
    pub fn target_limits(&self) -> impl Iterator<Item = (&nodecraft_types::ProviderTarget, Option<usize>)> {
        self.bindings.iter().map(|(_, binding)| (binding.target(), binding.limit()))
    }
    pub fn binding(&self, job: nodecraft_exec::scheduler::JobId) -> Result<&crate::provider_routing::RegisteredProvider, Error> {
        let Some(nodecraft_nodes::JobSpec::Generate { node, provider, instance, .. }) = self.run.work(job) else {
            return Err(invalid("job has no provider binding"));
        };
        self.bindings
            .iter()
            .find(|(n, b)| n == node && b.target().adapter() == provider && b.target().instance() == *instance)
            .map(|(_, b)| b)
            .ok_or_else(|| invalid("job has no provider binding"))
    }
    /// Convert admitted work using its captured binding, without another registry lookup. Work
    /// with media inputs is refused; see [`Self::queued_job_with_media`].
    pub fn queued_job(&self, id: nodecraft_exec::scheduler::JobId, key: &str) -> Result<crate::jobs::QueuedJob, Error> {
        self.queued(id, key, None)
    }
    /// [`Self::queued_job`], reading the job's media inputs from `media` (#502), normally the
    /// session's asset store.
    pub fn queued_job_with_media(
        &self,
        id: nodecraft_exec::scheduler::JobId,
        key: &str,
        media: &dyn crate::generate::MediaSource,
    ) -> Result<crate::jobs::QueuedJob, Error> {
        self.queued(id, key, Some(media))
    }
    fn queued(
        &self,
        id: nodecraft_exec::scheduler::JobId,
        key: &str,
        media: Option<&dyn crate::generate::MediaSource>,
    ) -> Result<crate::jobs::QueuedJob, Error> {
        let binding = self.binding(id)?;
        let work = self.run.work(id).ok_or_else(|| invalid("job is unavailable"))?;
        let nodecraft_nodes::JobSpec::Generate { node, .. } = work else { return Err(invalid("job is not generated work")) };
        let step = self.quote.steps.iter().find(|step| step.node == *node).ok_or_else(|| invalid("job has no admitted price"))?;
        let price = match &step.per_job {
            Ok(None) => None, // Explicitly free catalog selections, not absent host metadata: free work is
            // neither debited nor counted (it isn't unknown-price).
            amount => {
                let length = step
                    .models
                    .iter()
                    .try_fold(0usize, |n, model| n.checked_add(model.len()))
                    .and_then(|n| n.checked_add(step.models.len().saturating_sub(1)))
                    .filter(|n| *n <= nodecraft_exec::cost::MAX_TEXT)
                    .ok_or_else(|| invalid("admitted price model label exceeds accounting bounds"))?;
                let mut model = String::new();
                model.try_reserve_exact(length).map_err(|_| invalid("admitted price label could not be allocated"))?;
                for name in &step.models {
                    if !model.is_empty() {
                        model.push('+');
                    }
                    model.push_str(name);
                }
                Some(crate::jobs::JobPrice {
                    node: *node,
                    model,
                    estimate: amount.as_ref().ok().copied().flatten(),
                    ceiling: Some(self.ceiling.clone()),
                    rates: self.rates.get(node).cloned(),
                    project: Some(self.project),
                    up_to: step.up_to,
                })
            }
        };
        let (_, job) = match media {
            Some(media) => crate::generate::provider_job_with_media(work, key, media)?,
            None => crate::generate::provider_job(work, key)?,
        };
        Ok(crate::jobs::QueuedJob { provider: binding.clone(), job, bound: Some(price.clone()), price, resume_only: false })
    }
    /// The run's accepted amount and what it has reserved against it, in micros.
    pub fn ceiling(&self, currency: nodecraft_types::Currency) -> (u64, u64) {
        self.ceiling.status(currency)
    }
    /// The accepted count of unknown-price jobs and how many the run has admitted.
    pub fn unpriced_jobs(&self) -> (u64, u64) {
        self.ceiling.unpriced_status()
    }
    pub fn job_done(
        &mut self,
        kinds: &nodecraft_nodes::Registry,
        job: nodecraft_exec::scheduler::JobId,
        outputs: Vec<(String, nodecraft_types::Value)>,
    ) -> nodecraft_exec::run::Progress {
        self.run.job_done(kinds, job, outputs)
    }
    /// The units `job`'s provider said it billed (#437), recorded with its settings.
    pub fn job_billed(&mut self, job: nodecraft_exec::scheduler::JobId, units: nodecraft_types::BillableUnits) {
        self.run.job_billed(job, units)
    }
    /// Provider-reported execution time, retained independently of its monetary charge (#339).
    pub fn job_execution_ms(&mut self, job: nodecraft_exec::scheduler::JobId, milliseconds: u64) {
        self.run.job_execution_ms(job, milliseconds)
    }
    /// `job`'s provider cut its result short; call before `job_done`.
    pub fn job_cut_short(&mut self, job: nodecraft_exec::scheduler::JobId) {
        self.run.job_cut_short(job)
    }
    /// `job` may have been billed under `key` although it didn't finish (#517); call before
    /// [`Self::job_failed`].
    pub fn job_may_be_billed(&mut self, job: nodecraft_exec::scheduler::JobId, key: &str) {
        self.run.job_may_be_billed(job, key)
    }
    /// Sends `job` as an earlier run's that asked for the same; see
    /// [`nodecraft_exec::run::Run::job_again`]. Call before [`Self::queued_job`].
    pub fn job_again(&mut self, job: nodecraft_exec::scheduler::JobId, key: &str, drawn: &nodecraft_types::ParamValues) -> bool {
        self.run.job_again(job, key, drawn)
    }
    /// Gives `job` what an earlier run paid for; see
    /// [`nodecraft_exec::run::Run::job_paid_before`]. Call before the job is queued.
    pub(crate) fn job_paid_before(&mut self, job: nodecraft_exec::scheduler::JobId, key: &str, drawn: &nodecraft_types::ParamValues) -> bool {
        self.run.job_paid_before(job, key, drawn)
    }
    /// Sends `job` under a key of its own; see [`nodecraft_exec::run::Run::job_afresh`]. Call
    /// before [`Self::queued_job`].
    pub fn job_afresh(&mut self, job: nodecraft_exec::scheduler::JobId) -> Option<String> {
        self.run.job_afresh(job)
    }
    /// `job` ends without its provider having said anything about it; see
    /// [`nodecraft_exec::run::Run::job_unanswered`]. Call before [`Self::job_failed`].
    pub fn job_unanswered(&mut self, job: nodecraft_exec::scheduler::JobId) {
        self.run.job_unanswered(job)
    }
    /// Nothing was ever sent for `job`; see [`nodecraft_exec::run::Run::job_not_sent`]. Call before
    /// [`Self::job_failed`].
    pub fn job_not_sent(&mut self, job: nodecraft_exec::scheduler::JobId) {
        self.run.job_not_sent(job)
    }
    pub fn job_failed(&mut self, kinds: &nodecraft_nodes::Registry, job: nodecraft_exec::scheduler::JobId, reason: &str) -> nodecraft_exec::run::Progress {
        self.run.job_failed(kinds, job, reason)
    }
    pub fn job_cancelled(&mut self, kinds: &nodecraft_nodes::Registry, job: nodecraft_exec::scheduler::JobId, reason: &str) -> nodecraft_exec::run::Progress {
        self.run.job_cancelled(kinds, job, reason)
    }
    /// Stops `card`, and every card waiting on it, for the rest of the run; see
    /// [`nodecraft_exec::run::Run::stop_card`].
    pub fn stop_card(&mut self, card: NodeId, reason: &str) -> nodecraft_exec::run::Progress {
        self.run.stop_card(card, reason)
    }
    /// Stops every card for the rest of the run.
    pub fn stop_all(&mut self, reason: &str) -> nodecraft_exec::run::Progress {
        self.run.stop_all(reason)
    }
    /// Whether cancelling `job` ends its step; see [`nodecraft_exec::run::Run::ends_step`].
    pub(crate) fn ends_step(&self, job: nodecraft_exec::scheduler::JobId) -> bool {
        self.run.ends_step(job)
    }
    pub(crate) fn spare_job_id(&mut self) -> Option<nodecraft_exec::scheduler::JobId> {
        self.run.spare_job_id()
    }
    /// What recording `job`'s result needs once this run is gone (#508); see
    /// [`nodecraft_exec::run::ResumeRecipe`].
    pub fn resume_recipe(&mut self, kinds: &nodecraft_nodes::Registry, job: nodecraft_exec::scheduler::JobId) -> Option<nodecraft_exec::run::ResumeRecipe> {
        self.run.resume_recipe(kinds, job)
    }
    /// The canvas node a step's jobs belong to: its technique node when it is inlined (#94).
    pub fn owner(&self, node: nodecraft_types::NodeId) -> nodecraft_types::NodeId {
        self.run.owner(node)
    }
}

#[cfg(test)]
thread_local! {static BINDING_COPIES:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};}
fn capture_bindings(
    admitted: &mut nodecraft_exec::admission::AdmittedRunPlan,
    routing: &crate::provider_routing::ProviderRouting,
) -> Result<Vec<(NodeId, crate::provider_routing::RegisteredProvider)>, Error> {
    // Resolve and meter every retained independent binding before the first Arc clone.
    let mut binding_bytes = 0usize;
    for (_, adapter, instance) in admitted.selected_targets() {
        let binding = routing.find_parts(adapter, instance)?;
        binding_bytes =
            binding_bytes.checked_add(std::mem::size_of::<NodeId>() + binding.retained_bytes()).ok_or_else(|| invalid("run binding ownership overflow"))?;
    }
    admitted.reserve_metadata(binding_bytes)?;
    let mut bindings = Vec::new();
    bindings.try_reserve_exact(admitted.selected_targets().count()).map_err(|_| invalid("run bindings cannot be allocated"))?;
    for (node, adapter, instance) in admitted.selected_targets() {
        #[cfg(test)]
        BINDING_COPIES.with(|n| n.set(n.get() + 1));
        bindings.push((node, routing.find_parts(adapter, instance)?.clone()));
    }
    Ok(bindings)
}
