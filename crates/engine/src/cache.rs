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
//! - **A chosen result stays** (#1285). A card that shows a result chosen for what it reads now has
//!   nothing to reuse, unless it is `ended`: asked for by itself. Reusing a result ends the choice.
//! - **Where.** Live recompute reuses before it computes, `run.reuse` when asked, and
//!   `run.quote`/`run.start` before they price or start a run (see `run_cmds::reuse`).
use nodecraft_exec::chosen;
use nodecraft_exec::planner::Links;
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
/// skipped, never returned. A result chosen on one of `ended` gives way; on the others it stays.
pub fn hits(
    project: &Project,
    canvas_id: CanvasId,
    kinds: &Registry,
    nodes: impl IntoIterator<Item = NodeId>,
    ended: &BTreeSet<NodeId>,
    fresh: impl FnMut() -> Result<GenerationId, Error>,
) -> Result<Vec<Hit>, Error> {
    let none = BTreeSet::new();
    Ok(lookup(project, canvas_id, kinds, nodes, &Judged { kept: &none, chosen: &none, ended }, fresh)?.hits)
}

/// The nodes a [`lookup`] treats in a way of their own.
pub struct Judged<'a> {
    /// Looked at with or without caching, only for whether their active result is current.
    pub kept: &'a BTreeSet<NodeId>,
    /// Looked at with or without caching, only for whether they show a chosen result (#1285).
    pub chosen: &'a BTreeSet<NodeId>,
    /// Those whose chosen result gives way to the one made from what they read now.
    pub ended: &'a BTreeSet<NodeId>,
}

/// What [`lookup`] found.
pub struct Lookup {
    /// As [`hits`] returns them.
    pub hits: Vec<Hit>,
    /// The nodes asked about, with caching on or [`Judged`], whose active result is current once the
    /// hits are in place: they have nothing to reuse and nothing to redo. Left empty when the look
    /// stopped at [`MAX_HITS`], before it could tell.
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
    judged: &Judged<'_>,
    mut fresh: impl FnMut() -> Result<GenerationId, Error>,
) -> Result<Lookup, Error> {
    let Some(canvas) = project.canvases().get(&canvas_id) else { return Ok(Lookup { hits: Vec::new(), current: BTreeSet::new(), project: None }) };
    let mut wanted: BTreeSet<NodeId> = nodes.into_iter().filter(|id| canvas.nodes().get(id).is_some_and(|n| enabled(n, kinds))).collect();
    wanted.extend(judged.kept.iter().chain(judged.chosen));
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
            if !judged.ended.contains(id) && chosen::holds(kinds, node, current) {
                now_current.insert(*id);
                continue;
            }
            // Current now; a hit upstream in this round may still make it reusable next round.
            if !judged.chosen.contains(id) && active.is_some_and(|g| g.input_hash == Some(current) && !g.is_partial()) {
                now_current.insert(*id);
                continue;
            }
            if judged.chosen.contains(id) {
                continue;
            }
            if judged.kept.contains(id) {
                // Without a recorded hash nothing says it is out of date (see `staleness::stale`).
                if active.is_some_and(|g| g.input_hash.is_none() && !g.is_partial()) {
                    now_current.insert(*id);
                }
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
                    // One that called no model says so on the copy too: there is no charge to count twice,
                    // and a chosen result after it is judged by that (#1285).
                    job_keys: other.job_keys.clone().filter(Vec::is_empty),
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

/// Which result a card showed while it read what this input hash stands for, and the newest one it had
/// then; one for each card and hash. A short list: a map of this key would bring 7 kB of code to the browser.
pub type Shown = Vec<(NodeId, Blake3, [GenerationId; 2])>;

/// Most results a [`Shown`] holds; the ones noted first go first.
const MAX_SHOWN: usize = 512;

/// Sets what `shown` says for `node` and `hash`.
pub fn note(shown: &mut Shown, node: NodeId, hash: Blake3, result: Option<[GenerationId; 2]>) {
    shown.retain(|(of, made_from, _)| (*of, *made_from) != (node, hash));
    if shown.len() >= MAX_SHOWN && result.is_some() {
        shown.remove(0);
    }
    shown.extend(result.map(|result| (node, hash, result)));
}

/// The whole results of `node` made from what `hash` stands for, the newest first.
fn made_from(node: &Node, hash: Blake3) -> impl Iterator<Item = &Generation> {
    node.history.iter().rev().filter(move |g| g.input_hash == Some(hash) && !g.is_partial())
}

/// How many items of its batch a result lacks. What it holds is paid for, and the next run makes only the rest.
fn lacks(made: &Generation) -> usize {
    made.incomplete.as_ref().map_or(0, |incomplete| incomplete.missing.len())
}

/// The part of a batch that `node` has of what `hash` stands for: of several the one that lacks least, then
/// the newest.
fn part_from(node: &Node, hash: Blake3) -> Option<&Generation> {
    // The first of those that are alike, which is the newest.
    node.history.iter().rev().filter(|g| g.input_hash == Some(hash) && g.is_partial()).min_by_key(|g| lacks(g))
}

/// Notes in `shown` what each of `nodes` shows now, where [`own_again`] couldn't tell from its results
/// alone: when several were made from what it reads now, or another one is shown.
pub fn note_shown(canvas: &Canvas, kinds: &Registry, nodes: &BTreeSet<NodeId>, shown: &mut Shown) -> Result<(), Error> {
    let mut hasher = InputHasher::new(canvas, kinds, MAX_QUERY_BYTES)?;
    for id in nodes {
        let Some(node) = canvas.nodes().get(id).filter(|node| !nodecraft_nodes::bypass::is_on(canvas, kinds, node)) else { continue };
        let (Some(active), Some(now)) = (node.active, hasher.hash(canvas, kinds, *id, &BTreeMap::new())?) else { continue };
        let mut made = made_from(node, now);
        let clear = made.next().map(|g| g.id) == Some(active) && made.next().is_none();
        note(shown, *id, now, node.history.last().filter(|_| !clear).map(|newest| [active, newest.id]));
    }
    Ok(())
}

/// Whether a result that a run made of `node` from something else than the card reads by now leaves the one
/// it shows in place: that one was made from what the card reads now, and nothing before the card is out of
/// date, so it goes on reading that. Taking its place would only put the card out of date, and what
/// is there already would be paid for again. The person switched a bypass meanwhile, or changed something and
/// back.
pub(crate) fn stays(canvas: &Canvas, kinds: &Registry, node: NodeId, made: &Generation) -> bool {
    let card = canvas.nodes().get(&node);
    let shown = card.and_then(|node| node.history.iter().find(|g| Some(g.id) == node.active)).and_then(|g| g.input_hash);
    // A result chosen for what the card reads now isn't replaced by one made from something else (#1285).
    if let (Some(under), Some(from)) = (card.and_then(|card| chosen::under(kinds, card)), made.input_hash)
        && from != under
        && nodecraft_exec::staleness::input_hash(canvas, kinds, node).is_ok_and(|now| now == under)
    {
        return true;
    }
    // Another take of the same is what somebody asked for.
    shown.is_some()
        && made.input_hash.is_some()
        && made.input_hash != shown
        && nodecraft_exec::staleness::input_hash(canvas, kinds, node).is_ok_and(|now| Some(now) == shown)
        && nodecraft_exec::staleness::stale(canvas, kinds).is_ok_and(|stale| {
            // A source is read for what it holds, whatever a run left on it.
            let source =
                |id: &NodeId| canvas.nodes().get(id).and_then(|n| kinds.get(&n.kind).ok()).is_some_and(|k| k.descriptor().category == Category::Source);
            let fresh = |before: &NodeId| *before == node || !stale.contains(before) || source(before);
            Links::of(canvas, kinds).is_ok_and(|links| links.before(&[node].into()).iter().all(fresh))
        })
}

/// What `node` shows once it reads what `now` stands for again, where it `showed` a result then, and `newest`
/// was its last one: that one, unless a run that was still going ended since. What came of that, of several the
/// one that lacks least, is what the card would show now, however out of date the other one was, and is paid
/// for. Nothing is shown in the place of a result that lacks less. `None` where this doesn't say: the one it
/// showed is gone, or was out of date and nobody can tell any more what came after it.
fn as_before(node: &Node, now: Blake3, [showed, newest]: [GenerationId; 2]) -> Option<GenerationId> {
    let own = |g: &&Generation| g.input_hash == Some(now);
    let of = |id: GenerationId| node.history.iter().find(|g| g.id == id);
    let told = of(newest).is_some();
    let came = node.history.iter().rev().take_while(|g| told && g.id != newest).filter(own).min_by_key(|g| lacks(g));
    let before = of(showed);
    // The first of those that are alike, here and above: one that is in use was chosen, or came last.
    let right = [node.active.and_then(of), came, before].into_iter().flatten().filter(own).min_by_key(|g| lacks(g));
    right.or(before.filter(|_| told)).map(|g| g.id)
}

/// The results of their own that `nodes` could show again: each whose active result isn't the one it
/// showed when it last read what it reads now (`shown`, [`as_before`]), or else was made from something else,
/// with a result that was made from just that. Chains are followed: a card is looked at once those it reads
/// show what they will. Whether a node reuses results doesn't matter: this selects what is there
/// already, and the result it replaces is out of date or was shown for something else.
pub fn own_again(
    project: &Project,
    canvas_id: CanvasId,
    kinds: &Registry,
    nodes: BTreeSet<NodeId>,
    shown: &Shown,
) -> Result<Vec<(NodeId, GenerationId)>, Error> {
    let mut wanted = nodes;
    let mut found = Vec::new();
    let mut tries = MAX_TRIES;
    let mut scratch: Option<Project> = None;
    while found.len() < MAX_HITS {
        let Some(canvas) = scratch.as_ref().unwrap_or(project).canvases().get(&canvas_id) else { break };
        // A bypassed card shows what it last made, and nothing reads it.
        wanted.retain(|id| canvas.nodes().get(id).is_some_and(|node| !node.history.is_empty() && !nodecraft_nodes::bypass::is_on(canvas, kinds, node)));
        let mut hasher = InputHasher::new(canvas, kinds, MAX_QUERY_BYTES)?;
        let mut round: Vec<(NodeId, GenerationId)> = Vec::new();
        for id in &wanted {
            let Some(node) = canvas.nodes().get(id) else { continue };
            let Some(now) = hasher.hash(canvas, kinds, *id, &BTreeMap::new())? else { continue };
            // It shows what was chosen for just that (#1285).
            if chosen::holds(kinds, node, now) {
                continue;
            }
            let before = shown.iter().find(|(of, made_from, _)| (*of, *made_from) == (*id, now)).map(|(.., before)| *before);
            let again = match before.and_then(|before| as_before(node, now, before)) {
                Some(again) => Some(again),
                None if node.history.iter().any(|g| Some(g.id) == node.active && g.input_hash == Some(now) && !g.is_partial()) => None,
                // Failing all else, what it showed then.
                None => best_of(canvas, kinds, node, now, &wanted, &mut tries)?
                    .or_else(|| before.map(|[showed, _]| showed).filter(|showed| node.history.iter().any(|g| g.id == *showed))),
            };
            if let Some(again) = again.filter(|again| Some(*again) != node.active) {
                round.push((*id, again));
            }
        }
        // What follows another of these reads something else once that one is back.
        let mut first = BTreeSet::new();
        first.extend(round.iter().map(|(id, _)| *id));
        let after = Links::of(canvas, kinds)?.after(&first);
        round.retain(|(id, _)| !after.contains(id));
        if round.is_empty() {
            break;
        }
        let hits: Vec<Hit> = round.iter().map(|(node, generation)| Hit::Own { node: *node, generation: *generation }).collect();
        let changes = Changeset::new(changes(canvas_id, canvas, &hits)?);
        changes.apply(scratch.get_or_insert_with(|| project.clone()))?;
        wanted.retain(|id| !first.contains(id) || after.contains(id));
        found.extend(round);
    }
    found.truncate(MAX_HITS);
    Ok(found)
}

/// Most results one [`own_again`] tries on the cards that read them.
const MAX_TRIES: usize = 64;

/// The result of `node` made from `now` that most of the cards reading it have one made from, so that
/// as little as possible after it has to be made again; the newest of those that are alike in this. Without a
/// whole one, the part it has.
fn best_of(canvas: &Canvas, kinds: &Registry, node: &Node, now: Blake3, wanted: &BTreeSet<NodeId>, tries: &mut usize) -> Result<Option<GenerationId>, Error> {
    let newest = made_from(node, now).next().or_else(|| part_from(node, now)).map(|g| g.id);
    if made_from(node, now).nth(1).is_none() || *tries == 0 {
        return Ok(newest);
    }
    let reads = nodecraft_exec::routing::reads(canvas, kinds);
    let readers: Vec<&Node> =
        reads.iter().filter(|(id, from)| wanted.contains(id) && from.contains(&node.id)).filter_map(|(id, _)| canvas.nodes().get(id)).collect();
    let mut best = (0usize, newest);
    for made in made_from(node, now).take(*tries) {
        *tries = tries.saturating_sub(1);
        let mut hasher = InputHasher::new(canvas, kinds, MAX_QUERY_BYTES)?;
        let mut given = BTreeMap::new();
        given.insert(node.id, made.outputs.clone());
        let mut fit = 0usize;
        for reader in &readers {
            let hash = hasher.hash(canvas, kinds, reader.id, &given)?;
            // A part is worth something, a whole one more.
            let worth = |hash| if made_from(reader, hash).next().is_some() { 2 } else { usize::from(part_from(reader, hash).is_some()) };
            fit = fit.saturating_add(hash.map_or(0, worth));
        }
        if fit > best.0 {
            best = (fit, Some(made.id));
        }
    }
    Ok(best.1)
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

/// The changes applying `hits` on `canvas`. A choice (#1285) on such a card ends with it.
pub fn changes(canvas_id: CanvasId, canvas: &Canvas, hits: &[Hit]) -> Result<Vec<Change>, Error> {
    let mut changes = Vec::new();
    for hit in hits {
        if let Some(chosen) = canvas.nodes().get(&hit.node()).filter(|node| node.config.contains_key(chosen::CHOSEN_CONFIG)) {
            let mut node = chosen.clone();
            chosen::clear(&mut node);
            changes.push(Change::SetNode { canvas: canvas_id, node });
        }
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
