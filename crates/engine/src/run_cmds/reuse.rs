//! Cached results a run reuses instead of running (#91). `run.quote` and `run.start` look for
//! them among the steps they planned, using [`crate::cache`], and plan again with those nodes
//! settled: a run never quotes, admits or pays for a node with caching on whose identical result
//! is already in the project, whether it is already active or only has to be selected or copied.
//! `run.start` applies the reused results as their own undo step before the run goes to the host.
//!
//! Technique nodes never reuse in a run: a technique runs its version's nodes, which may call a
//! model, and its own result would be reused in their place. Live recompute reuses only those
//! made of local work.
//!
//! A node a run names in `if_outdated` keeps a result that is still right whether or not it has
//! caching on, a technique node too: nobody asked for another take of it. It is there because it
//! lies between two nodes of the run, and has to run after the first of them when that one does.
//!
//! A node that shows a result chosen for what it reads now (#1285) keeps it, so the run uses what the card
//! shows, unless the run is about that node: it names it alone, or starts from it ([`ending`]). Then the
//! choice ends and the node is brought up to date, whatever reads it. Where a result reused before such a node ends
//! its choice, it and what follows it are looked at too, in the plan made on that (`reuse_past_choices`).

use super::{MAX_REQUESTED, ModeParam, RunParams, invalid};
use crate::cache::{self, Hit, Judged};
use nodecraft_exec::chosen;
use nodecraft_exec::planner::RunPlan;
use nodecraft_graph::{Change, Changeset, Project};
use nodecraft_nodes::{Registry, technique};
use nodecraft_types::{CanvasId, Error, NodeId};
use std::collections::BTreeSet;

/// The results a run reuses, and the project with them in place, which the run is planned on.
pub(super) struct Reuse {
    /// Every node that doesn't run: given a cached result, or holding it already.
    settled: BTreeSet<NodeId>,
    /// The changes giving the nodes their cached results; empty when every one already holds it.
    pub changes: Vec<Change>,
    /// The project with `changes` applied; `None` when there are none.
    project: Option<Project>,
}

impl Reuse {
    /// The nodes that don't run.
    pub fn settled(&self) -> &BTreeSet<NodeId> {
        &self.settled
    }
    /// The nodes that don't run, as a quote lists them.
    pub fn reused(&self) -> Vec<NodeId> {
        self.settled.iter().copied().take(super::MAX_LISTED).collect()
    }
    /// Every node that doesn't run, as the start reports them (at most [`cache::MAX_HITS`] of
    /// them get a result in one look).
    pub fn all(&self) -> Vec<NodeId> {
        self.settled.iter().copied().collect()
    }
    /// The project the run is planned on: `document` with the reused results in place.
    pub fn project<'a>(&'a self, document: &'a Project) -> &'a Project {
        self.project.as_ref().unwrap_or(document)
    }
}

pub(super) fn check(p: &RunParams) -> Result<(), Error> {
    if p.if_outdated.is_empty() {
        return Ok(());
    }
    if !matches!(p.mode, ModeParam::Selected | ModeParam::WithUpstream) {
        return Err(invalid("`if_outdated` is only for the modes selected and with_upstream"));
    }
    if p.if_outdated.len() > MAX_REQUESTED {
        return Err(invalid(format!("`if_outdated` names at most {MAX_REQUESTED} cards")));
    }
    let named: BTreeSet<_> = p.nodes.iter().collect();
    if p.if_outdated.iter().any(|node| !named.contains(node)) {
        return Err(invalid("`if_outdated` names a card that isn't in `nodes`"));
    }
    if p.if_outdated.iter().any(|node| p.variations.contains_key(node)) {
        return Err(invalid("a card can't be in both `if_outdated` and `variations`"));
    }
    Ok(())
}

/// What marks the nodes in a quote's token.
const BOUND: &[u8] = b"nodecraft.run.if_outdated";

/// What [`bind`] hashes, in bytes.
pub(super) fn binding_bytes(p: &RunParams) -> Option<usize> {
    if p.if_outdated.is_empty() { Some(0) } else { p.if_outdated.len().checked_mul(16)?.checked_add(BOUND.len()) }
}

/// Makes the quote's token one for these nodes alone. The last of what is hashed.
pub(super) fn bind(p: &RunParams, hash: &mut blake3::Hasher) {
    if !p.if_outdated.is_empty() {
        hash.update(BOUND);
        for node in &p.if_outdated {
            hash.update(node.as_bytes());
        }
    }
}

/// The nodes whose chosen result (#1285) gives way in this run, if they show one: the only one it names, and
/// all that a run from cards on starts from. Not those to be kept while they are right.
pub(super) fn ending(p: &RunParams) -> BTreeSet<NodeId> {
    let named: BTreeSet<NodeId> = p.nodes.iter().copied().collect();
    let about = match p.mode {
        ModeParam::FromHere => true,
        ModeParam::Selected | ModeParam::WithUpstream => named.len() == 1,
        ModeParam::Field | ModeParam::AllStale | ModeParam::Pending | ModeParam::Workflow => false,
    };
    if about { named.difference(&p.if_outdated).copied().collect() } else { BTreeSet::new() }
}

/// The nodes that don't run, the hits among them and the changes applying those.
type Picked = (BTreeSet<NodeId>, Vec<Hit>, Vec<Change>);

/// The steps that reuse, given the nodes that may: a node reuses only when everything it reads in
/// this run reuses too, since one fed by a step that runs would be stale as soon as that step
/// finished. Steps are in dependency order, so a step's `after` is decided by the time it is
/// reached.
fn settle(plan: &RunPlan, may: impl Fn(&NodeId) -> bool) -> BTreeSet<NodeId> {
    let mut settled = BTreeSet::new();
    for step in &plan.steps {
        if may(&step.node) && step.after.iter().all(|before| settled.contains(before)) {
            settled.insert(step.node);
        }
    }
    settled
}

/// The cached results `plan`'s steps on `canvas` can reuse, if any. Nodes inlined from a
/// technique aren't on the document and never reuse, nor do technique nodes (see the module
/// docs), nor does one that `may` refuses. The nodes in `kept` don't run either when their
/// result is still right, nor those that show a chosen one, but for `ending`. The changes stay within what one undo step may hold: past it, the latest
/// hits in dependency order run instead. With `earlier`, `plan` is the one made on what was reused before, and
/// what is given back holds that too.
pub(super) fn find(
    (document, canvas): (&Project, CanvasId),
    kinds: &Registry,
    plan: &RunPlan,
    may: impl Fn(NodeId) -> bool,
    kept: &BTreeSet<NodeId>,
    ending: &BTreeSet<NodeId>,
    earlier: Option<&Reuse>,
) -> Result<Option<Reuse>, Error> {
    let document = earlier.map_or(document, |found| found.project(document));
    let before = earlier.map(|found| found.changes.as_slice()).unwrap_or_default();
    let Some(on) = document.canvases().get(&canvas) else { return Ok(None) };
    let candidates: Vec<NodeId> = plan
        .steps
        .iter()
        .map(|step| step.node)
        .filter(|id| may(*id))
        .filter(|id| !plan.inner.contains_key(id) && on.nodes().get(id).is_some_and(|node| node.kind != technique::ID && cache::enabled(node, kinds)))
        .collect();
    let judged: BTreeSet<NodeId> = plan.steps.iter().map(|step| step.node).filter(|id| kept.contains(id) && !candidates.contains(id)).collect();
    let chosen: BTreeSet<NodeId> = plan
        .steps
        .iter()
        .map(|step| step.node)
        .filter(|id| may(*id) && !ending.contains(id) && !candidates.contains(id) && !judged.contains(id))
        .filter(|id| on.nodes().get(id).is_some_and(|node| chosen::under(kinds, node).is_some()))
        .collect();
    if candidates.is_empty() && judged.is_empty() && chosen.is_empty() {
        return Ok(None);
    }
    let found = cache::lookup(document, canvas, kinds, candidates, &Judged { kept: &judged, chosen: &chosen, ended: ending }, cache::fresh_id)?;
    if found.hits.is_empty() && found.current.is_empty() {
        return Ok(None);
    }
    // Hit nodes in step order, so the budget below drops the latest first.
    let order: Vec<NodeId> = plan.steps.iter().map(|step| step.node).filter(|id| found.hits.iter().any(|hit| hit.node() == *id)).collect();
    let hit_of = |id: &NodeId| found.hits.iter().find(|hit| hit.node() == *id);
    let pick = |keep: usize| -> Result<Picked, Error> {
        let allowed: BTreeSet<NodeId> = order.iter().take(keep).copied().collect();
        // A technique node that keeps its result has no use for the nodes inlined for it.
        let mut settled = settle(plan, |id| allowed.contains(id) || found.current.contains(plan.inner.get(id).unwrap_or(id)));
        settled.retain(|id| !plan.inner.contains_key(id));
        let hits: Vec<Hit> = order.iter().filter(|id| settled.contains(id)).filter_map(|id| hit_of(id).cloned()).collect();
        let changes = cache::changes(canvas, on, &hits)?;
        Ok((settled, hits, changes))
    };
    let fits =
        |changes: &[Change]| Changeset::new([before, changes].concat()).validate_replay_budget(crate::session::MAX_HISTORY_BYTES.saturating_sub(12)).is_ok();
    let mut picked = pick(order.len())?;
    if !fits(&picked.2) {
        // The most hits, in step order, whose changes fit (none always fit): a binary search.
        let (mut low, mut high) = (0usize, order.len().saturating_sub(1));
        while low < high {
            let mid = low.saturating_add(high).saturating_add(1) / 2;
            if fits(&pick(mid)?.2) {
                low = mid;
            } else {
                high = mid.saturating_sub(1);
            }
        }
        picked = pick(low)?;
    }
    let (settled, hits, changes) = picked;
    if settled.is_empty() {
        return Ok(None);
    }
    // The look's own copy has every hit applied; reuse it unless some were left to run.
    let project = if changes.is_empty() {
        None
    } else if hits.len() == found.hits.len()
        && let Some(project) = found.project
    {
        Some(project)
    } else {
        let mut project = document.clone();
        Changeset::new(changes.clone()).apply(&mut project)?;
        Some(project)
    };
    let Some(earlier) = earlier else { return Ok(Some(Reuse { settled, changes, project })) };
    Ok(Some(Reuse {
        settled: settled.union(&earlier.settled).copied().collect(),
        changes: [before, &changes].concat(),
        project: project.or_else(|| earlier.project.clone()),
    }))
}
