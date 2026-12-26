//! Technique Builder (#93): check a workflow on a canvas and publish it as a Technique version
//! (`docs/decisions/2026-10-20-techniques.md`). Picking outputs traces everything they are made
//! from; picked inputs are the nodes a caller replaces. A published version is a frozen copy on a
//! canvas of kind technique, so later edits to the source canvas never change it; republishing
//! adds the next version beside it.
//!
//! `technique.check` reports why a selection can't be published yet without changing anything;
//! `technique.publish` refuses exactly when it reports a problem: both build the version the same
//! way. Like the sheet commands, publish derives every new id from one caller-supplied `seed`.
//! Removing a version retires it: an empty stub keeps its number, so a version number never
//! names two different graphs.
use crate::commands::{CommandSpec, Context, Effect, Phase, invalid, params};
use crate::provider_routing::RoutingAuthority;
use crate::run_cmds::{RunCatalog, assumed};
use crate::settings::ProviderSettings;
use nodecraft_exec::{
    planner::{Planned, RunMode, plan_expanded},
    technique::Expanded,
};
use nodecraft_graph::{
    Canvas, CanvasKind, Change, Changeset, Edge, Endpoint, MAX_TECHNIQUE_NAME_BYTES, MAX_TECHNIQUE_NODES, MAX_TECHNIQUE_PORTS, Node, Technique, TechniqueParam,
    TechniquePort, upstream_of,
};
use nodecraft_types::{CanvasId, EdgeId, Error, ErrorKind, GenerationId, NodeId, ParamValues, ProviderTarget, TargetSelection, TechniqueId, Value};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

mod draft;
mod lineage;
mod switched_off;

use draft::draft as draft_run;
pub use draft::{TechniqueDraft, TechniqueDraftParam, TechniqueDraftPort, TechniqueParamChoice, TechniquePortChoice, TechniqueSuggestion, suggestion};
use lineage::Last;
pub use lineage::{TechniqueChange, TechniqueChangeKind, TechniquePart};
pub(crate) use lineage::{placed, uses};

/// Most jobs one run of a technique may make, counting each batch item: a published technique
/// can't fan out without bound.
pub const MAX_TECHNIQUE_JOBS: usize = 1000;
/// Most problems one check reports.
const MAX_PROBLEMS: usize = 20;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PortParams {
    node: NodeId,
    /// The node's output to expose; may be left out when it has only one.
    #[serde(default)]
    port: Option<String>,
    /// Defaults to the node's title, or its port's name.
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: String,
    /// What placed cards call their port for it, to keep one of an earlier version's under
    /// another name; made from `name` when left out.
    #[serde(default)]
    key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ParamParams {
    node: NodeId,
    param: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: String,
    /// As a port's.
    #[serde(default)]
    key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckParams {
    canvas: CanvasId,
    /// The technique it would be a version of, for its version number.
    #[serde(default)]
    technique: Option<TechniqueId>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    inputs: Vec<PortParams>,
    outputs: Vec<PortParams>,
    #[serde(default)]
    params: Vec<ParamParams>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublishParams {
    canvas: CanvasId,
    /// The new canvas holding this version.
    published: CanvasId,
    seed: NodeId,
    technique: TechniqueId,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    inputs: Vec<PortParams>,
    outputs: Vec<PortParams>,
    #[serde(default)]
    params: Vec<ParamParams>,
}

/// What check and publish share: the selection and the metadata.
struct Draft<'a> {
    canvas: CanvasId,
    technique: Option<TechniqueId>,
    name: Option<&'a str>,
    description: &'a str,
    category: &'a str,
    tags: &'a [String],
    inputs: &'a [PortParams],
    outputs: &'a [PortParams],
    params: &'a [ParamParams],
}

/// Something that keeps a selection from being published, and what it is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TechniqueIssue {
    pub message: String,
    pub part: TechniquePart,
    /// Its place in that list, for an input, an output or a setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<NodeId>,
}

/// A card that runs a Technique, and the version it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TechniqueUse {
    pub canvas: CanvasId,
    pub node: NodeId,
    pub version: u32,
}

/// The issues found, at most [`MAX_PROBLEMS`], and the same as `problems` names them.
#[derive(Default)]
struct Issues {
    list: Vec<TechniqueIssue>,
    problems: Vec<String>,
}

impl Issues {
    fn add(&mut self, part: TechniquePart, index: Option<usize>, node: Option<NodeId>, message: impl Into<String>) {
        let message = message.into();
        self.add_as(part, index, node, message.clone(), message);
    }
    /// An issue whose `problem` text says more than its `message`, which stands beside its field.
    fn add_as(&mut self, part: TechniquePart, index: Option<usize>, node: Option<NodeId>, problem: String, message: String) {
        if self.list.len() < MAX_PROBLEMS {
            self.problems.push(problem);
            self.list.push(TechniqueIssue { message, part, index, node });
        }
    }
    fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

/// A selection, checked, and the version it would publish when it has no problems.
struct Built {
    /// Everything the outputs are made from, the outputs and inputs included.
    nodes: BTreeSet<NodeId>,
    inputs: Vec<TechniquePort>,
    outputs: Vec<TechniquePort>,
    params: Vec<TechniqueParam>,
    /// Jobs one run makes, when it could be planned.
    jobs: Option<usize>,
    /// What those jobs cost, when it was asked for and the catalog is at hand.
    price: Option<TechniquePrice>,
    version: u32,
    issues: Issues,
    /// The frozen copy, ready to add.
    canvas: Option<Canvas>,
}

fn source<'a>(c: &'a Context<'_>, canvas: CanvasId) -> Result<&'a Canvas, Error> {
    let found = c.document.canvases().get(&canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist"))?;
    if found.kind() != CanvasKind::Canvas {
        return Err(invalid("a technique is published from a plain canvas"));
    }
    Ok(found)
}

/// What a person calls `node`: its title, else what its kind is called.
fn called(kinds: &nodecraft_nodes::Registry, node: &Node) -> String {
    if !node.title.trim().is_empty() {
        return node.title.trim().to_owned();
    }
    if let Some(pinned) =
        Some(node).filter(|node| node.kind == nodecraft_nodes::technique::ID).and_then(|node| nodecraft_nodes::technique::interface(node).ok())
    {
        return pinned.name;
    }
    kinds.get(&node.kind).map_or_else(|_| node.kind.clone(), |kind| kind.descriptor().label.clone())
}

fn port(c: &Context<'_>, canvas: &Canvas, p: &PortParams) -> Result<TechniquePort, String> {
    let node = canvas.nodes().get(&p.node).ok_or_else(|| format!("Node {} is not on this canvas.", p.node))?;
    let output = match &p.port {
        Some(name) => node.outputs.iter().find(|output| &output.name == name),
        None if node.outputs.len() == 1 => node.outputs.first(),
        None => {
            let names: Vec<&str> = node.outputs.iter().map(|output| output.name.as_str()).collect();
            return Err(format!("{} has {} outputs; pick one of: {}.", called(c.kinds, node), names.len(), names.join(", ")));
        }
    }
    .ok_or_else(|| format!("{} has no such output to expose.", called(c.kinds, node)))?;
    if nodecraft_nodes::bypass::is_on(canvas, c.kinds, node) {
        return Err(format!("{} is bypassed, so it makes nothing. Switch bypass off, or pick another card.", called(c.kinds, node)));
    }
    let name = p.name.clone().unwrap_or_else(|| if node.title.trim().is_empty() { output.name.clone() } else { node.title.clone() });
    Ok(TechniquePort { name, description: p.description.clone(), node: node.id, port: output.name.clone(), port_type: output.port_type, key: p.key.clone() })
}

/// Jobs a plan makes: each step's planned jobs when they are known, else one per item.
fn job_count(steps: &[nodecraft_exec::planner::Step]) -> Option<usize> {
    steps.iter().try_fold(0usize, |n, step| {
        let jobs = match (&step.jobs, &step.fanout) {
            (Some(jobs), _) => jobs.len(),
            (None, Some(fanout)) => fanout.running().max(1),
            (None, None) => 1,
        };
        n.checked_add(jobs)
    })
}

/// A new id for the `n`th node, wire or result a publish makes from `seed`.
pub(crate) fn derive(seed: NodeId, what: &str, n: usize) -> [u8; 16] {
    let mut hash = blake3::Hasher::new_derive_key("nodecraft technique ids 2026-10-20");
    hash.update(seed.as_bytes());
    hash.update(what.as_bytes());
    hash.update(&(n as u64).to_le_bytes());
    let mut bytes = [0; 16];
    if let Some(head) = hash.finalize().as_bytes().first_chunk::<16>() {
        bytes = *head;
    }
    bytes
}

/// The next version number of `technique` in this project. Retired versions keep their numbers.
fn next_version(c: &Context<'_>, technique: Option<TechniqueId>) -> Result<u32, Error> {
    let latest =
        c.document.canvases().values().filter_map(Canvas::technique_info).filter(|info| Some(info.id) == technique).map(|info| info.version).max().unwrap_or(0);
    latest.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "this technique has no version numbers left"))
}

/// Names a caller sees: each needs one of its own.
fn check_names<'n>(issues: &mut Issues, what: &str, names: impl Iterator<Item = (TechniquePart, usize, &'n str)>) {
    let mut seen = BTreeSet::new();
    for (part, index, name) in names {
        if name.trim().is_empty() {
            issues.add(part, Some(index), None, "Give it a name.");
        } else if name.len() > MAX_TECHNIQUE_NAME_BYTES {
            issues.add(part, Some(index), None, "That name is too long.");
        } else if !seen.insert(name) {
            let problem = format!("Two {what}s are called {name:?}; give one another name.");
            issues.add_as(part, Some(index), None, problem, format!("Another one here is called “{name}” too. Give this its own name."));
        }
    }
}

/// Checks `draft` and, when nothing is wrong, builds the version it publishes on `published`
/// with ids from `seed`. Check and publish both use this, so publish refuses exactly what check
/// reports. Only a missing or non-plain canvas and over-long lists are errors; everything else
/// is a problem.
fn build(c: &Context<'_>, draft: &Draft<'_>, published: CanvasId, seed: NodeId, pricing: Pricing<'_>) -> Result<Built, Error> {
    let canvas = source(c, draft.canvas)?;
    if draft.inputs.len() > MAX_TECHNIQUE_PORTS || draft.outputs.len() > MAX_TECHNIQUE_PORTS || draft.params.len() > MAX_TECHNIQUE_PORTS {
        return Err(Error::new(
            ErrorKind::Overflow,
            format!("a technique has at most {MAX_TECHNIQUE_PORTS} inputs, {MAX_TECHNIQUE_PORTS} outputs and {MAX_TECHNIQUE_PORTS} parameters"),
        ));
    }
    let version = next_version(c, draft.technique)?;
    let mut issues = Issues::default();
    let mut resolve = |part: TechniquePart, ports: &[PortParams]| {
        let mut found = Vec::with_capacity(ports.len());
        // Where each stands in the caller's list, which those that don't resolve leave gaps in.
        let mut places = Vec::with_capacity(ports.len());
        for (index, p) in ports.iter().enumerate() {
            match port(c, canvas, p) {
                Ok(port) => {
                    found.push(port);
                    places.push(index);
                }
                Err(problem) => issues.add(part, Some(index), Some(p.node), problem),
            }
        }
        (found, places)
    };
    let (mut inputs, input_places) = resolve(TechniquePart::Inputs, draft.inputs);
    let (mut outputs, output_places) = resolve(TechniquePart::Outputs, draft.outputs);
    let nodes = upstream_of(canvas, outputs.iter().map(|output| output.node));
    let name = |id: NodeId| canvas.nodes().get(&id).map_or_else(|| "a missing card".to_owned(), |node| called(c.kinds, node));
    if draft.outputs.is_empty() {
        issues.add(TechniquePart::Outputs, None, None, "Pick at least one output.");
    }
    if let Some(name) = draft.name {
        if name.trim().is_empty() {
            issues.add(TechniquePart::Name, None, None, "Give the Technique a name.");
        } else if name.trim().len() > MAX_TECHNIQUE_NAME_BYTES {
            issues.add(TechniquePart::Name, None, None, "That name is too long.");
        }
    }
    let fed: BTreeSet<NodeId> = canvas.edges().values().map(|edge| edge.to.node).collect();
    let given: BTreeSet<NodeId> = outputs.iter().map(|output| output.node).collect();
    for (input, index) in inputs.iter().zip(&input_places) {
        let problem = if fed.contains(&input.node) {
            "has incoming wires, so it can't be an input."
        } else if given.contains(&input.node) {
            "can't be both an input and an output."
        } else if !nodes.contains(&input.node) {
            "doesn't feed any output."
        } else {
            continue;
        };
        issues.add(TechniquePart::Inputs, Some(*index), Some(input.node), format!("{} {problem}", name(input.node)));
    }
    let named_ports = |ports: &'_ [TechniquePort]| -> Vec<String> { ports.iter().map(|port| port.name.clone()).collect() };
    let (input_names, output_names) = (named_ports(&inputs), named_ports(&outputs));
    check_names(
        &mut issues,
        "port",
        input_places
            .iter()
            .zip(&input_names)
            .map(|(at, name)| (TechniquePart::Inputs, *at, name.as_str()))
            .chain(output_places.iter().zip(&output_names).map(|(at, name)| (TechniquePart::Outputs, *at, name.as_str()))),
    );
    if nodes.len() > MAX_TECHNIQUE_NODES {
        issues.add(
            TechniquePart::Cards,
            None,
            None,
            format!("The outputs are made from {} cards; a technique holds at most {MAX_TECHNIQUE_NODES}.", nodes.len()),
        );
    }
    for id in &nodes {
        // A mention names a card by its id, which its copy doesn't have.
        if canvas.nodes().get(id).and_then(|node| nodecraft_exec::node_mentions::prompt(canvas, node)).is_some_and(mentions_a_card) {
            let message = format!("The prompt of {} mentions another card with @. Wire that card into it instead, so it comes along.", name(*id));
            issues.add(TechniquePart::Cards, None, Some(*id), message);
        }
    }
    let mut exposed = Vec::with_capacity(draft.params.len());
    let mut param_places = Vec::with_capacity(draft.params.len());
    for (index, param) in draft.params.iter().enumerate() {
        let mut wrong = |problem: String| issues.add(TechniquePart::Params, Some(index), Some(param.node), problem);
        let Some(node) = canvas.nodes().get(&param.node).filter(|_| nodes.contains(&param.node)) else {
            wrong(format!("Node {} isn't part of this technique.", param.node));
            continue;
        };
        let instance = c.kinds.get(&node.kind).and_then(|kind| kind.resolve_instance(node));
        match instance.as_ref().map(|instance| instance.params.params.iter().find(|spec| spec.name == param.param)) {
            Ok(Some(spec)) => {
                exposed.push(TechniqueParam {
                    name: param.name.clone().unwrap_or_else(|| spec.label.clone()),
                    description: param.description.clone(),
                    node: param.node,
                    param: param.param.clone(),
                    key: param.key.clone(),
                });
                param_places.push(index);
            }
            Ok(None) => wrong(format!("{} has no parameter {}.", called(c.kinds, node), param.param)),
            Err(error) => wrong(format!("{}: {}", called(c.kinds, node), error.message)),
        }
    }
    check_names(&mut issues, "setting", param_places.iter().zip(&exposed).map(|(at, param)| (TechniquePart::Params, *at, param.name.as_str())));
    // A run of the technique makes every result afresh, so plan as if each traced node were stale.
    let mut jobs = None;
    let mut price = None;
    if issues.is_empty() {
        // Techniques inside the selection run their own versions' nodes.
        let planned = nodecraft_exec::technique::expand(c.document.canvases(), canvas, c.kinds).and_then(|expanded| {
            let assumed = match pricing {
                Pricing::With(settings) if c.resources.get::<RunCatalog>().is_some() => assumed(c, &expanded, |id| nodes.contains(&id), settings)?,
                _ => None,
            };
            let routing = assumed.as_ref().unwrap_or(c.routing);
            let (targets, routed) = targets(c, routing, &expanded, &nodes)?;
            let planned = plan_expanded(&expanded, c.kinds, &RunMode::WithUpstream, &given, &nodes, &targets, &nodecraft_types::NoOptions)?;
            let price = match &planned {
                Planned::Ready(plan) if !matches!(pricing, Pricing::Skip) => price_of(c, routing, plan, &expanded.canvas, routed),
                _ => None,
            };
            Ok((planned, price))
        });
        match planned {
            Ok((Planned::Ready(plan), cost)) => match job_count(&plan.steps) {
                Some(count) if count <= MAX_TECHNIQUE_JOBS => (jobs, price) = (Some(count), cost),
                _ => issues.add(TechniquePart::Cards, None, None, format!("One run would make more than {MAX_TECHNIQUE_JOBS} jobs; make its batches smaller.")),
            },
            Ok((Planned::Blocked(blockers), _)) => {
                let mut said = BTreeSet::new();
                for blocker in &blockers {
                    let problem = blocker.message_named(canvas, |node| called(c.kinds, node));
                    // The card to do something about: the one above, when that is what is wrong.
                    let about = blocker.upstream.unwrap_or(blocker.node);
                    // A choice its provider switched off is said beside the setting that holds it.
                    let off: Vec<(usize, String)> = match canvas.nodes().get(&about) {
                        Some(node) => (param_places.iter().zip(&exposed))
                            .filter(|(_, param)| param.node == about)
                            .filter_map(|(at, param)| Some((*at, switched_off::notice(c, node, &param.param)?)))
                            .collect(),
                        None => Vec::new(),
                    };
                    if !off.is_empty() {
                        if said.insert(about) {
                            for (at, notice) in off {
                                issues.add_as(TechniquePart::Params, Some(at), Some(about), problem.clone(), notice);
                            }
                        }
                        continue;
                    }
                    let index = inputs.iter().zip(&input_places).find(|(input, _)| input.node == about).map(|(_, at)| *at);
                    let part = if index.is_some() { TechniquePart::Inputs } else { TechniquePart::Cards };
                    if !canvas.nodes().get(&about).is_some_and(|node| is_empty_source(c.kinds, node)) {
                        issues.add(part, index, Some(about), problem);
                    } else if said.insert(about) {
                        let message = match index {
                            Some(_) => "Its card is empty. Put an example in it: that is what people see and try first.".to_owned(),
                            None => format!("{} is empty. Fill it in, or make it an input.", name(about)),
                        };
                        issues.add_as(part, index, Some(about), problem, message);
                    }
                }
            }
            Err(error) => issues.add(TechniquePart::Cards, None, None, error.message),
        }
    }
    lineage::settle_keys(&mut inputs, &mut outputs, &mut exposed);
    let mut built = Built { nodes, inputs, outputs, params: exposed, jobs, price, version, issues, canvas: None };
    if built.issues.is_empty() {
        match copy(canvas, draft, &built, published, seed) {
            Ok(copy) => built.canvas = Some(copy),
            Err(error) => built.issues.add(TechniquePart::Cards, None, None, error.message),
        }
    }
    Ok(built)
}

/// Whether `prompt` names other cards by their ids.
fn mentions_a_card(prompt: &str) -> bool {
    !nodecraft_nodes::mention::tokens(prompt).is_empty()
}

/// The parameters `node` is published with. A prompt that a wire replaces stays behind when it
/// mentions a card: nothing reads it, and in a copy it could only come back broken.
fn published_params<'a>(canvas: &Canvas, node: &'a Node) -> Cow<'a, ParamValues> {
    const PROMPT: &str = nodecraft_nodes::generation::PROMPT;
    let unused = nodecraft_nodes::generation::is_generation(&node.kind)
        && matches!(node.params.get(PROMPT), Some(Value::Text(text)) if mentions_a_card(text))
        && nodecraft_exec::node_mentions::prompt(canvas, node).is_none();
    if !unused {
        return Cow::Borrowed(&node.params);
    }
    let mut params = node.params.clone();
    params.remove(PROMPT);
    Cow::Owned(params)
}

/// Whether `node` is a source card nothing has been put in yet.
fn is_empty_source(kinds: &nodecraft_nodes::Registry, node: &Node) -> bool {
    let Ok(kind) = kinds.get(&node.kind) else { return false };
    kind.descriptor().category == nodecraft_nodes::Category::Source
        && kind.descriptor().params.params.iter().filter(|spec| spec.required || spec.name == "text").any(|spec| match node.params.get(&spec.name) {
            None => true,
            Some(Value::Text(text)) => text.trim().is_empty(),
            Some(_) => false,
        })
}

/// What a build says about the price of one use.
#[derive(Clone, Copy)]
enum Pricing<'a> {
    Skip,
    /// As far as this session has set up its providers.
    Routed,
    /// As if every provider these settings allow were set up.
    With(&'a ProviderSettings),
}

/// The provider each card with a model runs on, and whether all of them are set up. One that isn't
/// is planned for all the same: publishing sends nothing, and whoever uses the version runs it on
/// providers of their own.
fn targets<'r>(
    c: &Context<'_>,
    routing: &'r RoutingAuthority,
    expanded: &Expanded<'_>,
    nodes: &BTreeSet<NodeId>,
) -> Result<(Cow<'r, TargetSelection>, bool), Error> {
    let known = routing.routing.targets();
    let (mut targets, mut routed) = (Cow::Borrowed(known), true);
    let Some(catalog) = c.resources.get::<RunCatalog>() else { return Ok((targets, routed)) };
    for (id, node) in expanded.canvas.nodes().iter().filter(|(id, _)| nodes.contains(&expanded.owner(**id))) {
        let Some(Value::Text(model)) = node.params.get(nodecraft_nodes::generation::MODEL) else { continue };
        let Some(model) = catalog.catalog().get(model).filter(|model| known.get(*id, &model.provider).is_none()) else { continue };
        targets.to_mut().insert(*id, &ProviderTarget::default_instance(&model.provider)?)?;
        routed = false;
    }
    Ok((targets, routed))
}

/// What the jobs of `plan` cost by the local catalog and the quotes already fetched. Nothing is
/// asked of a provider; `None` when this host has no catalog or the plan can't be priced. Until all
/// of it is `routed` the price is unknown: where a card runs decides what it costs.
fn price_of(c: &Context<'_>, routing: &RoutingAuthority, plan: &nodecraft_exec::planner::RunPlan, canvas: &Canvas, routed: bool) -> Option<TechniquePrice> {
    let catalog = c.resources.get::<RunCatalog>()?.catalog();
    if !routed {
        return Some(TechniquePrice::default());
    }
    let mut quote = nodecraft_exec::admission::quote(plan, canvas, c.kinds, catalog).ok()?;
    let later = plan.steps.iter().filter(|step| step.jobs.is_none()).map(|step| step.node).collect();
    crate::comfy_partner_quotes::apply(c.resources, &routing.routing, canvas, &mut quote).ok()?;
    let found = crate::provider_quotes::found(plan, c.resources, routing.nonce).ok()?;
    crate::provider_quotes::apply(&mut quote, &found).ok()?;
    crate::custom_endpoints::apply(&routing.routing, &mut quote).ok()?;
    Some(TechniquePrice {
        totals: quote.totals.values().copied().collect(),
        complete: quote.is_complete(),
        up_to: !crate::run_cmds::up_to(catalog, &quote.steps, &later).is_empty(),
    })
}

/// The frozen copy of a checked selection, validated as a technique canvas.
fn copy(canvas: &Canvas, draft: &Draft<'_>, built: &Built, published: CanvasId, seed: NodeId) -> Result<Canvas, Error> {
    // Copies get new ids: ids are unique across a project's canvases. They say which card each was
    // made from, which is how the next version finds out what it changes.
    let mut ids: BTreeMap<NodeId, NodeId> = BTreeMap::new();
    for id in &built.nodes {
        ids.insert(*id, lineage::copy_id(published, *id));
    }
    let copy = |id: NodeId| ids.get(&id).copied().ok_or_else(|| Error::new(ErrorKind::Internal, "a traced node has no copy"));
    let mut nodes = Vec::with_capacity(ids.len());
    for (n, (id, new)) in ids.iter().enumerate() {
        let original = canvas.nodes().get(id).ok_or_else(|| Error::new(ErrorKind::Internal, "a traced node is missing"))?;
        let mut node = original.clone();
        node.id = *new;
        node.params = published_params(canvas, original).into_owned();
        node.tag = None;
        node.field = None;
        // What the cards after a bypassed one showed is of this canvas only.
        node.config.remove(nodecraft_nodes::bypass::SHOWN_CONFIG);
        nodecraft_exec::chosen::clear(&mut node);
        // Whoever uses the version runs it on keys of their own (#1272).
        node.config.remove(crate::named_keys::KEY_CONFIG);
        // Only the result in use comes along, as the version's example. One a batch fanned out
        // names that batch's items on the source canvas, so it stays behind.
        let example = original.history.iter().find(|generation| Some(generation.id) == original.active && generation.items.is_empty());
        node.history = example.cloned().map(nodecraft_graph::Generation::without_charges).into_iter().collect();
        node.active = None;
        if let Some(generation) = node.history.first_mut() {
            generation.id = GenerationId::from_bytes(derive(seed, "generation", n));
            node.active = Some(generation.id);
        }
        nodes.push(node);
    }
    let mut edges = Vec::new();
    for edge in canvas.edges().values().filter(|edge| built.nodes.contains(&edge.from.node) && built.nodes.contains(&edge.to.node)) {
        edges.push(Edge {
            id: EdgeId::from_bytes(derive(seed, "edge", edges.len())),
            from: Endpoint { node: copy(edge.from.node)?, port: edge.from.port.clone() },
            to: Endpoint { node: copy(edge.to.node)?, port: edge.to.port.clone() },
            order: edge.order,
        });
    }
    let rebase =
        |ports: &[TechniquePort]| ports.iter().map(|port| Ok(TechniquePort { node: copy(port.node)?, ..port.clone() })).collect::<Result<Vec<_>, Error>>();
    let params = built.params.iter().map(|param| Ok(TechniqueParam { node: copy(param.node)?, ..param.clone() })).collect::<Result<Vec<_>, Error>>()?;
    let name = draft.name.map_or("Untitled technique", str::trim).to_owned();
    let title = format!("{name} v{}", built.version);
    let technique = Technique {
        id: draft.technique.unwrap_or(TechniqueId::from_bytes([0; 16])),
        version: built.version,
        name,
        description: draft.description.to_owned(),
        category: draft.category.to_owned(),
        tags: draft.tags.to_vec(),
        inputs: rebase(&built.inputs)?,
        outputs: rebase(&built.outputs)?,
        params,
        source: Some(draft.canvas),
        retired: false,
    };
    Canvas::technique(published, title, technique, nodes, edges)
}

fn ports_json(ports: &[TechniquePort]) -> Json {
    ports.iter().map(|p| json!({"name": p.name, "node": p.node, "port": p.port, "type": p.port_type})).collect()
}

// ---- technique.check ----

/// What `technique.check` finds about a version, as far as this computer knows by itself.
#[derive(Clone, Debug, Default)]
pub struct TechniqueCheck {
    /// The issues as `technique.check` has always worded them.
    pub problems: Vec<String>,
    pub issues: Vec<TechniqueIssue>,
    /// Everything the outputs are made from, the outputs and inputs included.
    pub nodes: BTreeSet<NodeId>,
    pub inputs: Vec<TechniquePort>,
    pub outputs: Vec<TechniquePort>,
    /// How many jobs one use makes, when it could be planned.
    pub jobs: Option<usize>,
    pub price: Option<TechniquePrice>,
    /// The number it would get.
    pub version: u32,
    /// The last version, and what this one changes.
    pub since: Option<u32>,
    pub changes: Vec<TechniqueChange>,
    /// The cards that run the technique now.
    pub uses: Vec<TechniqueUse>,
}

/// What the jobs of one use cost by the local catalog.
#[derive(Clone, Debug, Default)]
pub struct TechniquePrice {
    /// One amount for each currency.
    pub totals: Vec<nodecraft_types::Money>,
    /// Whether that is all of it.
    pub complete: bool,
    /// Whether it can come to less.
    pub up_to: bool,
}

fn checked(c: &Context<'_>, draft: &Draft<'_>, pricing: Pricing<'_>) -> Result<TechniqueCheck, Error> {
    // Built on a stand-in canvas: only whether it can be built matters here.
    let built = build(c, draft, CanvasId::from_bytes([0; 16]), NodeId::from_bytes([0; 16]), pricing)?;
    let source = source(c, draft.canvas)?;
    let last = draft.technique.and_then(|technique| Last::of(c.document, technique, source));
    let changes = match &last {
        Some(last) if !built.outputs.is_empty() => lineage::changes(c, source, last, &built),
        _ => Vec::new(),
    };
    Ok(TechniqueCheck {
        problems: built.issues.problems,
        issues: built.issues.list,
        nodes: built.nodes,
        inputs: built.inputs,
        outputs: built.outputs,
        jobs: built.jobs,
        price: built.price,
        version: built.version,
        since: last.map(|last| last.info.version),
        changes,
        uses: draft.technique.map(|technique| uses(c.document, technique)).unwrap_or_default(),
    })
}

/// What the answer of [`check`] depends on beside the draft: the document, the catalog, the providers
/// and the quotes they gave. It is the same as long as none of them changed.
pub fn check_stamp(session: &crate::session::Session) -> [u8; 32] {
    let c = session.context(Phase::Preview);
    let mut hash = blake3::Hasher::new();
    hash.update(&c.revision.to_le_bytes());
    if let Some(catalog) = c.resources.get::<RunCatalog>() {
        hash.update(&catalog.definition_identity());
    }
    c.routing.bind(&mut hash);
    crate::provider_quotes::bind(c.resources, &mut hash);
    crate::comfy_partner_quotes::stamp(c.resources, &mut hash);
    *hash.finalize().as_bytes()
}

/// `technique.check` for a caller that has the session: it can ask on every key press, as nothing
/// is written as JSON and read again. It knows the provider settings too, so the price is the one a
/// run would have once its providers are set up as they say.
pub fn check(session: &crate::session::Session, draft: &TechniqueDraft, settings: &ProviderSettings) -> Result<TechniqueCheck, Error> {
    let ports = |ports: &[TechniqueDraftPort]| -> Vec<PortParams> {
        let port = |port: &TechniqueDraftPort| PortParams {
            node: port.node,
            port: Some(port.port.clone()),
            name: Some(port.name.clone()),
            description: port.description.clone(),
            key: port.key.clone(),
        };
        ports.iter().map(port).collect()
    };
    let param = |param: &TechniqueDraftParam| ParamParams {
        node: param.node,
        param: param.param.clone(),
        name: Some(param.name.clone()),
        description: param.description.clone(),
        key: param.key.clone(),
    };
    let draft = Draft {
        canvas: draft.canvas,
        technique: draft.technique,
        name: Some(&draft.name),
        description: &draft.description,
        category: &draft.category,
        tags: &draft.tags,
        inputs: &ports(&draft.inputs),
        outputs: &ports(&draft.outputs),
        params: &draft.params.iter().map(param).collect::<Vec<_>>(),
    };
    checked(&session.context(Phase::Dispatch), &draft, Pricing::With(settings))
}

fn run_check(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: CheckParams = params(value)?;
    if c.phase == Phase::Preview {
        source(c, p.canvas)?;
        return Ok(Effect::None { result: Json::Null });
    }
    let draft = Draft {
        canvas: p.canvas,
        technique: p.technique,
        name: p.name.as_deref(),
        description: &p.description,
        category: &p.category,
        tags: &p.tags,
        inputs: &p.inputs,
        outputs: &p.outputs,
        params: &p.params,
    };
    let found = checked(c, &draft, Pricing::Routed)?;
    let price = found.price.map(|price| {
        let totals: serde_json::Map<String, Json> =
            price.totals.iter().map(|amount| (String::from(amount.currency), crate::run_cmds::money(*amount))).collect();
        json!({"totals": totals, "complete": price.complete, "up_to": price.up_to})
    });
    Ok(Effect::None {
        result: json!({
            "ok": found.issues.is_empty(),
            "problems": found.problems,
            "issues": found.issues,
            "nodes": found.nodes,
            "inputs": ports_json(&found.inputs),
            "outputs": ports_json(&found.outputs),
            "jobs": found.jobs,
            "price": price,
            "version": found.version,
            "since": found.since,
            "changes": found.changes,
            "uses": found.uses,
        }),
    })
}

// ---- technique.publish ----

fn publish(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: PublishParams = params(value)?;
    if c.document.canvases().contains_key(&p.published) {
        return Err(Error::new(ErrorKind::Conflict, "that canvas id is taken"));
    }
    let draft = Draft {
        canvas: p.canvas,
        technique: Some(p.technique),
        name: Some(&p.name),
        description: &p.description,
        category: &p.category,
        tags: &p.tags,
        inputs: &p.inputs,
        outputs: &p.outputs,
        params: &p.params,
    };
    let built = build(c, &draft, p.published, p.seed, Pricing::Skip)?;
    let Some(published) = built.canvas.filter(|_| built.issues.is_empty()) else {
        return Err(Error::new(ErrorKind::InvalidInput, format!("can't publish yet: {}", built.issues.problems.join(" "))));
    };
    let count = published.nodes().len();
    let mut changes = vec![Change::AddCanvas { canvas: published }];
    // It holds copies of the canvas's cards, so it is no less private.
    if source(c, p.canvas)?.is_private() {
        changes.push(Change::SetCanvasPrivate { canvas: p.published, private: true });
    }
    let changes = crate::canvas_cmds::with_room(c, changes)?;
    c.preview_changes(&changes)?;
    Ok(Effect::Edit { changes, result: json!({"canvas": p.published, "technique": p.technique, "version": built.version, "nodes": count}), gesture: None })
}

// ---- technique.list / technique.show / technique.remove ----

fn list(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    if !value.as_object().is_some_and(serde_json::Map::is_empty) && !value.is_null() {
        return Err(invalid("technique.list takes no parameters"));
    }
    if c.phase == Phase::Preview {
        return Ok(Effect::None { result: Json::Null });
    }
    let mut versions: Vec<(&Canvas, &Technique)> =
        c.document.canvases().values().filter_map(|canvas| canvas.technique_info().filter(|info| !info.retired).map(|info| (canvas, info))).collect();
    versions.sort_by(|a, b| a.1.name.cmp(&b.1.name).then(a.1.id.cmp(&b.1.id)).then(a.1.version.cmp(&b.1.version)));
    let names = |ports: &[TechniquePort]| ports.iter().map(|port| port.name.clone()).collect::<Vec<_>>();
    let techniques: Vec<Json> = versions
        .into_iter()
        .map(|(canvas, info)| {
            json!({"canvas": canvas.id(), "technique": info.id, "version": info.version, "name": info.name, "category": info.category, "tags": info.tags,
                "inputs": names(&info.inputs), "outputs": names(&info.outputs), "nodes": canvas.nodes().len()})
        })
        .collect();
    Ok(Effect::None { result: json!({"techniques": techniques}) })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VersionParams {
    canvas: CanvasId,
}

fn version<'a>(c: &'a Context<'_>, canvas: CanvasId) -> Result<(&'a Canvas, &'a Technique), Error> {
    let found = c.document.canvases().get(&canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist"))?;
    found.technique_info().map(|info| (found, info)).ok_or_else(|| invalid("that canvas isn't a published technique"))
}

fn show(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: VersionParams = params(value)?;
    let (canvas, info) = version(c, p.canvas)?;
    if c.phase == Phase::Preview {
        return Ok(Effect::None { result: Json::Null });
    }
    let nodes: Vec<Json> = canvas.nodes().values().map(|node| json!({"id": node.id, "kind": node.kind, "title": node.title})).collect();
    let mut technique = serde_json::to_value(info).map_err(|_| Error::new(ErrorKind::Internal, "technique could not be described"))?;
    if let Some(object) = technique.as_object_mut() {
        object.insert("canvas".into(), json!(canvas.id()));
        object.insert("nodes".into(), Json::Array(nodes));
        object.insert("edges".into(), json!(canvas.edges().len()));
        object.insert("retired".into(), json!(info.retired));
    }
    Ok(Effect::None { result: technique })
}

fn remove(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: VersionParams = params(value)?;
    let (canvas, info) = version(c, p.canvas)?;
    if info.retired {
        return Err(Error::new(ErrorKind::Conflict, "that technique version is already removed"));
    }
    let result = json!({"technique": info.id, "version": info.version});
    // The stub keeps the version's number taken; undo puts the version back.
    let changes = Changeset::new(vec![Change::RemoveCanvas { id: p.canvas }, Change::AddCanvas { canvas: canvas.retired_technique()? }]);
    c.preview_changes(&changes)?;
    Ok(Effect::Edit { changes, result, gesture: None })
}

// ---- registration ----

/// Enabled when it would succeed; edits also need an editable document.
fn enabled(c: &Context<'_>, value: &Json, run: fn(&Context<'_>, &Json) -> Result<Effect, Error>) -> Result<(), Error> {
    if let Effect::Edit { .. } = run(c, value)? {
        c.editable()?;
    }
    Ok(())
}

fn uuid() -> Json {
    json!({"type": "string", "format": "uuid"})
}
fn schema(required: &[&str], properties: Json) -> Json {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": required, "properties": properties})
}
fn text(max: usize) -> Json {
    json!({"type": "string", "maxLength": max})
}
fn key() -> Json {
    json!({"type": "string", "pattern": "^[a-z0-9_]{1,128}$"})
}
fn params_schema() -> Json {
    json!({"type": "array", "maxItems": MAX_TECHNIQUE_PORTS, "items": {"type": "object", "additionalProperties": false, "required": ["node", "param"],
        "properties": {"node": uuid(), "param": text(256), "name": text(256), "description": text(4096), "key": key()}}})
}
fn ports() -> Json {
    json!({"type": "array", "maxItems": MAX_TECHNIQUE_PORTS, "items": {"type": "object", "additionalProperties": false, "required": ["node"],
        "properties": {"node": uuid(), "port": text(128), "name": text(256), "description": text(4096), "key": key()}}})
}

macro_rules! spec {
    ($id:literal, $label:literal, $schema:expr, $doc:literal, $run:ident) => {
        CommandSpec {
            id: $id,
            label: $label,
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: || $schema,
            params_doc: $doc,
            enabled: |c, v| enabled(c, v, $run),
            run: $run,
        }
    };
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "technique.draft",
            "Suggest a technique",
            schema(
                &["canvas"],
                json!({"canvas": uuid(), "nodes": {"type": "array", "maxItems": nodecraft_graph::MAX_NODES, "items": uuid()}, "technique": uuid()})
            ),
            "{canvas, nodes?: [NodeId], technique?} -> {draft: {canvas, technique?, name, description, category, tags, inputs, outputs, params}, inputs, outputs, params, version, missing}; a first draft for publishing `nodes` (all of the canvas when left out), in the fields technique.check takes: cards nothing is made from are outputs, the text and media sources they are made from inputs, and prompts typed on generation cards settings, named after their cards. With `technique`, its last version again on the cards it was made from, to publish the next one: each input, output and parameter has its `key` from before, `version` is that version and `missing` names what it had and the canvas no longer has: the card is gone, or the card has no such output or parameter now. `inputs`, `outputs` and `params` list what else could be chosen, with each card's title and present value; a setting has a `problem` when it is on a choice its provider switched off. Read-only.",
            draft_run
        ),
        spec!(
            "technique.check",
            "Check a technique",
            schema(
                &["canvas", "outputs"],
                json!({"canvas": uuid(), "technique": uuid(), "name": text(256), "description": text(4096), "category": text(256),
                    "tags": {"type": "array", "maxItems": 32, "items": {"type": "string", "maxLength": 64}},
                    "inputs": ports(), "outputs": ports(), "params": params_schema()})
            ),
            "{canvas, technique?, name?, description?, category?, tags?, inputs?: [{node, port?, name?, description?, key?}], outputs: [{node, port?, name?, description?, key?}], params?: [{node, param, name?, description?, key?}]} -> {ok, problems: [text], issues: [{message, part, index?, node?}], nodes: [NodeId], inputs, outputs, jobs, price, version, since, changes: [{part, change, message, affected}], uses: [{canvas, node, version}]}; whether technique.publish would accept the same fields, with inputs as the nodes a caller replaces (no incoming wires). `port` may be left out for a node with one output. `jobs` counts one run's jobs, batch items included (at most 1000); `issues` are the problems again with where each belongs: `part` is name, inputs, outputs, params or cards, and `index` its place in that list. `price` is what those jobs cost by the local catalog, {totals, complete, up_to}, not complete while a provider it needs isn't set up in this session, or null; nothing is asked of a provider. `version` is the number it would get. With `technique`, `since` is its last version, `changes` what this one changes, `affected` counting the placed cards that lose a wire or a value of theirs by it, and `uses` the first 1000 cards that run the technique. Read-only.",
            run_check
        ),
        spec!(
            "technique.publish",
            "Publish a technique",
            schema(
                &["canvas", "published", "seed", "technique", "name", "outputs"],
                json!({"canvas": uuid(), "published": uuid(), "seed": uuid(), "technique": uuid(),
                    "name": {"type": "string", "minLength": 1, "maxLength": 256}, "description": text(4096), "category": text(256),
                    "tags": {"type": "array", "maxItems": 32, "items": {"type": "string", "minLength": 1, "maxLength": 64}},
                    "inputs": ports(), "outputs": ports(), "params": params_schema()})
            ),
            "{canvas, published: new CanvasId, seed: new UUID, technique: TechniqueId, name, description?, category?, tags?, inputs?, outputs, params?: [{node, param, name?, description?, key?}]} -> {canvas, technique, version, nodes}; publishes what technique.check accepts as the next version of `technique` (1 for a new id): a frozen copy on the new canvas, with each node's result in use as its example. `params` are parameters a caller may override. `key` is what placed cards call an input, output or parameter, made from its name when left out: pass on the one technique.draft gives to rename it without cards losing its wires or value when they are upgraded. New ids derive from `published` and `seed`. Refused while technique.check reports a problem.",
            publish
        ),
        spec!(
            "technique.list",
            "List techniques",
            schema(&[], json!({})),
            "{} -> {techniques: [{canvas, technique, version, name, category, tags, inputs: [name], outputs: [name], nodes}]}; every published version not removed, by name then version. Read-only.",
            list
        ),
        spec!(
            "technique.show",
            "Show a technique",
            schema(&["canvas"], json!({"canvas": uuid()})),
            "{canvas} -> {id, version, name, description, category, tags, inputs, outputs, params, source, canvas, nodes: [{id, kind, title}], edges, retired}; one published version, or the stub a removed one leaves. Read-only.",
            show
        ),
        spec!(
            "technique.remove",
            "Remove a technique version",
            schema(&["canvas"], json!({"canvas": uuid()})),
            "{canvas} -> {technique, version}; removes one published version, as one undo step. An empty stub keeps its version number, so republishing never reuses it.",
            remove
        ),
    ]
}

#[cfg(test)]
mod tests;
