//! Opt-in result caching (#91): a node about to run whose inputs (kind, settings, input values;
//! the input hash, #75) match a result already made reuses that result instead of computing or
//! paying again.
//!
//! - **Where results come from.** The node's own history first (a setting changed back selects
//!   the result it had then); otherwise another node of the same kind on the canvas whose result
//!   has the same input hash (copied as a new generation). Nothing outside the project is looked at.
//! - **Who reuses.** A node's `config["nodecraft.cache"]` decides; without it, every kind that
//!   doesn't call a model reuses, and kinds that call a model don't, because a model with the same inputs may be wanted
//!   again for a different take. The switch is left out of the input hash, so turning it on or off
//!   never makes a result stale.
//! - **Results only.** A hit changes the document like any result does (one undo step, or the
//!   edit's own step when live recompute applies it), and costs nothing.
//! - **Where.** Live recompute reuses before it computes, `run.reuse` when asked, and
//!   `run.quote`/`run.start` before they price or start a run (see `run_cmds::reuse`).
use nodecraft_exec::staleness::{CACHE_CONFIG, InputHasher, MAX_QUERY_BYTES};
use nodecraft_graph::{Canvas, Change, Changeset, Generation, JobSettings, Node, Project};
use nodecraft_nodes::{Category, Registry};
use nodecraft_types::{Blake3, CanvasId, Error, GenerationId, NodeId, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Whether `node` reuses identical results.
pub fn enabled(node: &Node, kinds: &Registry) -> bool {
    // A plugin's results depend on its package, which the input hash doesn't cover (#173).
    if crate::plugin_runtime::is_plugin(&node.kind) {
        return false;
    }
    match node.config.get(CACHE_CONFIG) {
        Some(Value::Bool(on)) => *on,
        _ => kinds.get(&node.kind).is_ok_and(|k| k.descriptor().category != Category::Generation),
    }
}

/// A result `node` can reuse.
#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    /// One of its own results: select it.
    Own { node: NodeId, generation: GenerationId },
    /// Another node's: copy it as a new result of this node.
    Copy { node: NodeId, generation: Generation },
}

impl Hit {
    pub fn node(&self) -> NodeId {
        match self {
            Hit::Own { node, .. } | Hit::Copy { node, .. } => *node,
        }
    }
}

/// Most results indexed on a canvas per round.
const MAX_SCANNED: usize = 100_000;
/// Most hits one call returns (what one step can record).
pub const MAX_HITS: usize = crate::run_cmds::MAX_RESULTS;

/// A fresh random generation id.
pub(crate) fn fresh_id() -> Result<GenerationId, Error> {
    let bytes = crate::execution_identity::nonce()?;
    let mut id = [0u8; 16];
    id.copy_from_slice(bytes.get(..16).unwrap_or(&[0; 16]));
    Ok(GenerationId::from_bytes(id))
}

/// The hits for `nodes` on `canvas_id` of `project` (those with caching on whose active result
/// isn't already current), each node at most once and at most [`MAX_HITS`]. Chains are
/// followed: a hit's node is treated as holding its reused result when the nodes it feeds are
/// looked at, so one call settles a whole chain. A copy its node couldn't record (too large) is
/// skipped, never returned.
pub fn hits(
    project: &Project,
    canvas_id: CanvasId,
    kinds: &Registry,
    nodes: impl IntoIterator<Item = NodeId>,
    fresh: impl FnMut() -> Result<GenerationId, Error>,
) -> Result<Vec<Hit>, Error> {
    Ok(lookup(project, canvas_id, kinds, nodes, fresh)?.hits)
}

/// What [`lookup`] found.
pub struct Lookup {
    /// As [`hits`] returns them.
    pub hits: Vec<Hit>,
    /// The nodes asked about, with caching on, whose active result is current once the hits are
    /// in place: they have nothing to reuse and nothing to redo. Left empty when the look stopped
    /// at [`MAX_HITS`], before it could tell.
    pub current: BTreeSet<NodeId>,
    /// `project` with the hits applied, when there are any.
    pub project: Option<Project>,
}

/// [`hits`], with the nodes already current and the project the hits made.
pub fn lookup(
    project: &Project,
    canvas_id: CanvasId,
    kinds: &Registry,
    nodes: impl IntoIterator<Item = NodeId>,
    mut fresh: impl FnMut() -> Result<GenerationId, Error>,
) -> Result<Lookup, Error> {
    let Some(canvas) = project.canvases().get(&canvas_id) else { return Ok(Lookup { hits: Vec::new(), current: BTreeSet::new(), project: None }) };
    let mut wanted: BTreeSet<NodeId> = nodes.into_iter().filter(|id| canvas.nodes().get(id).is_some_and(|n| enabled(n, kinds))).collect();
    // The project with this call's hits applied, copied only once there is one. Live recompute
    // gets here only for an edit that changed what a run reads — a settled canvas skips the look
    // entirely (#549) — and `run.reuse` gets here when asked; an input that has just changed
    // usually matches no result to reuse, so the copy stays the exception (#556).
    let mut scratch: Option<Project> = None;
    let mut found: Vec<Hit> = Vec::new();
    let mut up_to_date = BTreeSet::new();
    while !wanted.is_empty() && found.len() < MAX_HITS {
        let Some(canvas) = scratch.as_ref().unwrap_or(project).canvases().get(&canvas_id) else { break };
        // Every result on the canvas by kind and input hash, once per round.
        let mut index: BTreeMap<(&str, Blake3), (NodeId, &Generation)> = BTreeMap::new();
        for node in canvas.nodes().values() {
            for generation in &node.history {
                if index.len() >= MAX_SCANNED {
                    break;
                }
                // A partial result (#480) is never reused.
                if let Some(hash) = generation.input_hash.filter(|_| !generation.is_partial()) {
                    index.entry((node.kind.as_str(), hash)).or_insert((node.id, generation));
                }
            }
        }
        let mut hasher = InputHasher::new(canvas, kinds, MAX_QUERY_BYTES)?;
        let mut round = Vec::new();
        let mut done = Vec::new();
        let mut now_current = BTreeSet::new();
        for id in &wanted {
            let Some(node) = canvas.nodes().get(id) else {
                done.push(*id);
                continue;
            };
            let Ok(Some(current)) = hasher.hash(canvas, kinds, *id, &BTreeMap::new()) else { continue };
            let active = node.active.and_then(|a| node.history.iter().find(|g| g.id == a));
            // Current now; a hit upstream in this round may still make it reusable next round.
            if active.is_some_and(|g| g.input_hash == Some(current) && !g.is_partial()) {
                now_current.insert(*id);
                continue;
            }
            if let Some(own) = node.history.iter().find(|g| g.input_hash == Some(current) && !g.is_partial()) {
                round.push(Hit::Own { node: *id, generation: own.id });
            } else if let Some((_, other)) = index.get(&(node.kind.as_str(), current)).filter(|(owner, _)| owner != id) {
                let source_versions = if node.kind == nodecraft_nodes::timeline::ID {
                    // Clip ids can differ although media/configuration hash identically. Record
                    // this recipient's recipe, never claim it rendered the donor's clip ids.
                    let Some(sources) = timeline_sources(canvas, kinds, *id) else { continue };
                    sources
                } else {
                    other.source_versions.clone()
                };
                let generation = Generation {
                    id: fresh()?,
                    outputs: other.outputs.clone(),
                    input_hash: Some(current),
                    items: other.items.clone(),
                    // What the other result was billed is not this copy's: nothing was (#437).
                    settings: other.settings.iter().cloned().map(|s| JobSettings { billable_units: None, execution_ms: None, ..s }).collect(),
                    source_versions,
                    job_keys: None,
                    incomplete: None,
                };
                if nodecraft_exec::run::record_changes(canvas_id, node, generation.clone()).is_ok() {
                    round.push(Hit::Copy { node: *id, generation });
                }
            }
            if found.len().saturating_add(round.len()) >= MAX_HITS {
                break;
            }
        }
        for id in done {
            wanted.remove(&id);
        }
        if round.is_empty() {
            // Nothing changed this round: what was current in it is current with every hit.
            up_to_date = now_current;
            break;
        }
        let changeset = Changeset::new(changes(canvas_id, canvas, &round)?);
        changeset.apply(scratch.get_or_insert_with(|| project.clone()))?;
        for hit in &round {
            wanted.remove(&hit.node());
        }
        found.extend(round);
    }
    found.truncate(MAX_HITS);
    Ok(Lookup { hits: found, current: up_to_date, project: scratch })
}

/// The results of their own that `nodes` could show again: each whose active result was made from
/// something else than it reads now, with the last result it has that was made from just that.
/// Chains are followed as in [`hits`]. Whether a node reuses results doesn't matter: this selects
/// what is there already, and the result it replaces is out of date.
pub fn own_again(
    project: &Project,
    canvas_id: CanvasId,
    kinds: &Registry,
    nodes: impl IntoIterator<Item = NodeId>,
) -> Result<Vec<(NodeId, GenerationId)>, Error> {
    let mut wanted: Vec<NodeId> = nodes.into_iter().collect();
    let mut found = Vec::new();
    let mut scratch: Option<Project> = None;
    while found.len() < MAX_HITS {
        let Some(canvas) = scratch.as_ref().unwrap_or(project).canvases().get(&canvas_id) else { break };
        // A bypassed card shows what it last made, and nothing reads it.
        wanted.retain(|id| canvas.nodes().get(id).is_some_and(|node| !node.history.is_empty() && !nodecraft_nodes::bypass::is_on(canvas, kinds, node)));
        let mut hasher = InputHasher::new(canvas, kinds, MAX_QUERY_BYTES)?;
        let mut round = Vec::new();
        for id in &wanted {
            let Some(node) = canvas.nodes().get(id) else { continue };
            let Some(now) = hasher.hash(canvas, kinds, *id, &BTreeMap::new())? else { continue };
            let current = |g: &&Generation| g.input_hash == Some(now) && !g.is_partial();
            if node.active.and_then(|active| node.history.iter().find(|g| g.id == active)).is_some_and(|g| current(&g)) {
                continue;
            }
            round.extend(node.history.iter().rev().find(current).map(|own| (*id, own.id)));
        }
        if round.is_empty() {
            break;
        }
        let hits: Vec<Hit> = round.iter().map(|(node, generation)| Hit::Own { node: *node, generation: *generation }).collect();
        let changes = Changeset::new(changes(canvas_id, canvas, &hits)?);
        changes.apply(scratch.get_or_insert_with(|| project.clone()))?;
        wanted.retain(|id| !round.iter().any(|(node, _)| node == id));
        found.extend(round);
    }
    found.truncate(MAX_HITS);
    Ok(found)
}

fn timeline_sources(canvas: &Canvas, kinds: &Registry, node: NodeId) -> Option<Vec<nodecraft_graph::SourceVersion>> {
    use nodecraft_exec::planner::{Planned, RunMode, plan};
    use nodecraft_nodes::JobSpec;
    let Planned::Ready(plan) = plan(canvas, kinds, &RunMode::Selected, &BTreeSet::from([node]), &BTreeSet::new()).ok()? else { return None };
    let step = plan.steps.iter().find(|step| step.node == node)?;
    if step.fanout.as_ref().is_some_and(|f| f.resume.is_some()) {
        return None;
    }
    let mut sources = Vec::new();
    let mut job = 0usize;
    let cells: Vec<usize> = step.fanout.as_ref().map_or_else(|| vec![step.jobs.as_ref().map_or(0, Vec::len)], |f| f.jobs.clone());
    for (cell, count) in cells.into_iter().enumerate() {
        let item = if step.fanout.is_some() { Some(u32::try_from(cell).ok()?) } else { None };
        for _ in 0..count {
            let JobSpec::Action { action, params, inputs, .. } = step.jobs.as_ref()?.get(job)? else { return None };
            if action != nodecraft_nodes::timeline::ID {
                return None;
            }
            sources.extend(nodecraft_nodes::timeline::provenance::source_versions(params, inputs, item).ok()?);
            if sources.len() > nodecraft_graph::MAX_SOURCE_VERSIONS {
                return None;
            }
            job = job.checked_add(1)?;
        }
    }
    Some(sources)
}

/// The changes applying `hits` on `canvas`.
pub fn changes(canvas_id: CanvasId, canvas: &Canvas, hits: &[Hit]) -> Result<Vec<Change>, Error> {
    let mut changes = Vec::new();
    for hit in hits {
        match hit {
            Hit::Own { node, generation } => changes.push(Change::SetActiveGeneration { canvas: canvas_id, id: *node, generation: Some(*generation) }),
            Hit::Copy { node, generation } => {
                let current = canvas.nodes().get(node).ok_or_else(|| Error::new(nodecraft_types::ErrorKind::NotFound, "a cached result's node is gone"))?;
                changes.extend(nodecraft_exec::run::record_changes(canvas_id, current, generation.clone())?);
            }
        }
    }
    Ok(changes)
}

#[cfg(test)]
mod tests;
