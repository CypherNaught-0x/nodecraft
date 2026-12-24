//! Putting batch items that finished after a restart on their card (#1239). The run that planned
//! them is gone, so nothing assembles the batch's whole result; each item goes into a partial result
//! of the card instead, as an item of a run that others failed in would ([`crate::partial`]), and
//! running the card again plans only what is still missing.
//!
//! An item goes to a partial result made of the same items from the same inputs that lacks it: the
//! active one first, so that is what the next run completes. Where there is none, one is begun, but
//! only while the card's inputs and items are still the ones the job was sent for. Nothing on the
//! card is ever replaced: an item that is there already is either this very result, which is then on
//! its card, or another, and this one stays where it is kept.
use super::resume::{RecipeItem, ResumeRecipe, items_digest};
use super::{fit, record_changes, recordable, shed};
use crate::planner::{Planned, RunMode, plan_expanded};
use crate::staleness::{InputHasher, MAX_QUERY_BYTES};
use crate::technique::Expanded;
use nodecraft_graph::{Change, Generation, Incomplete, ItemTag, Missing, MissingItem, Node};
use nodecraft_nodes::Registry;
use nodecraft_types::{Blake3, CanvasId, Error, GenerationId, NodeId, TargetSelection, Value};
use std::collections::{BTreeMap, BTreeSet};

/// What a node would run now: its batch items, and the hash of its inputs.
pub struct Layout {
    pub items: Vec<ItemTag>,
    pub input_hash: Blake3,
}

/// The [`Layout`] of `node` on `expanded`, `None` when it can't run now or no batch fans it out. A
/// model without its provider in `targets` can't run.
pub fn layout(expanded: &Expanded<'_>, kinds: &Registry, node: NodeId, targets: &TargetSelection) -> Result<Option<Layout>, Error> {
    let none = BTreeSet::new();
    let planned = plan_expanded(expanded, kinds, &RunMode::Selected, &BTreeSet::from([node]), &none, targets, &nodecraft_types::NoOptions)?;
    let Planned::Ready(plan) = planned else { return Ok(None) };
    let Some(fanout) = plan.steps.into_iter().find(|step| step.node == node).and_then(|step| step.fanout) else { return Ok(None) };
    let mut hasher = InputHasher::new(&expanded.canvas, kinds, MAX_QUERY_BYTES)?;
    let hash = hasher.hash(&expanded.canvas, kinds, node, &BTreeMap::new())?;
    Ok(hash.map(|input_hash| Layout { items: fanout.items, input_hash }))
}

/// One item's result: its recipe, and the generation it assembles alone ([`ResumeRecipe::assemble`]).
pub struct Part {
    pub recipe: ResumeRecipe,
    pub made: Generation,
}

/// The partial result `node` has once `parts`, items of one step, are in it, for `run.record` to
/// record or put in the place of the one with its id. `None` when it has them all already. `now`
/// says what the card would run now, and is asked only when a result has to be begun. `Err` says why
/// they can't go on the card; they are then kept where they are.
pub fn land(node: &Node, parts: Vec<Part>, now: impl FnOnce() -> Result<Option<Layout>, Error>) -> Result<Option<Generation>, String> {
    let Some(first) = parts.first() else { return Ok(None) };
    let (step, hash) = (first.recipe.generation, first.recipe.input_hash);
    let item = first.recipe.item.clone().ok_or("it isn't one item of a batch")?;
    let layout_of = |recipe: &ResumeRecipe| recipe.item.as_ref().is_some_and(|other| other.items == item.items);
    if parts.iter().any(|part| part.recipe.generation != step || part.recipe.input_hash != hash || !layout_of(&part.recipe)) {
        return Err("its items are not of one batch".into());
    }
    if node.outputs.len() != first.recipe.ports.len()
        || node.outputs.iter().zip(&first.recipe.ports).any(|(port, was)| port.name != was.name || port.port_type.many != was.many)
    {
        return Err("its card has other outputs now".into());
    }
    let ours = |generation: &&Generation| {
        (generation.id == step || (hash.is_some() && generation.input_hash == hash))
            && generation.outputs.len() == node.outputs.len()
            && !generation.items.is_empty()
            && items_digest(&generation.items) == item.items
    };
    let candidates: Vec<&Generation> = {
        let active = node.active.and_then(|active| node.history.iter().find(|generation| generation.id == active));
        let others = node.history.iter().rev().filter(|generation| Some(generation.id) != node.active);
        active.into_iter().chain(others).filter(ours).collect()
    };
    // What isn't on the card yet.
    let mut open = Vec::new();
    for part in parts {
        let Some(RecipeItem { index, .. }) = part.recipe.item else { return Err("it isn't one item of a batch".into()) };
        let there = candidates.iter().any(|generation| {
            !lacks(generation, index) && (generation.id == step || at(generation, index).is_some_and(|values| values.into_iter().eq(part.made.outputs.iter())))
        });
        if !there {
            open.push((index, part.made));
        }
    }
    if open.is_empty() {
        return Ok(None);
    }
    let mut result = match candidates.iter().find(|generation| open.iter().all(|(index, _)| lacks(generation, *index))) {
        Some(partial) => (*partial).clone(),
        None if !candidates.is_empty() => return Err("its card has another result for that item by now".into()),
        None => {
            let changed = "its card or its batch changed since it was sent";
            let now = now().map_err(|error| error.message)?.ok_or(changed)?;
            if Some(now.input_hash) != hash || items_digest(&now.items) != item.items {
                return Err(changed.into());
            }
            begin(step, node.outputs.len(), now)?
        }
    };
    for (index, made) in open {
        put(&mut result, index, made)?;
    }
    if result.incomplete.as_ref().is_some_and(|incomplete| incomplete.missing.is_empty()) {
        result.incomplete = None;
    }
    recordable(result).map(Some)
}

/// Whether `generation` is a partial result without item `index`.
fn lacks(generation: &Generation, index: u32) -> bool {
    generation.incomplete.as_ref().is_some_and(|incomplete| incomplete.missing.iter().any(|missing| missing.item == index))
}

/// What `generation` has for item `index`, one value per output.
fn at(generation: &Generation, index: u32) -> Option<Vec<&Value>> {
    let index = usize::try_from(index).ok()?;
    generation.outputs.iter().map(|output| if let Value::List(values) = output { values.get(index) } else { None }).collect()
}

/// A result of `now`'s items, with none of them.
fn begin(id: GenerationId, outputs: usize, now: Layout) -> Result<Generation, String> {
    let count = u32::try_from(now.items.len()).map_err(|_| "its batch has too many items")?;
    Ok(Generation {
        input_hash: Some(now.input_hash),
        outputs: vec![Value::List(vec![Value::List(Vec::new()); now.items.len()]); outputs],
        items: now.items,
        // They didn't finish before NodeCraft stopped. Nothing here knows of a charge for one: a job
        // that may have been billed is kept, and asked for again, by the run host.
        // The calls of what is put in it are added with it.
        job_keys: Some(Vec::new()),
        incomplete: Some(Incomplete { missing: (0..count).map(|item| MissingItem::new(item, Missing::Cancelled)).collect() }),
        ..Generation::new(id, Vec::new())
    })
}

/// Puts what `made` has in place of the missing item `index`.
fn put(result: &mut Generation, index: u32, made: Generation) -> Result<(), String> {
    let at = usize::try_from(index).map_err(|_| "its item is out of range")?;
    if made.outputs.len() != result.outputs.len() {
        return Err("its card has other outputs now".into());
    }
    for (output, value) in result.outputs.iter_mut().zip(made.outputs) {
        let Value::List(values) = output else { return Err("the result it completes isn't per item".into()) };
        *values.get_mut(at).ok_or("its item is out of range")? = value;
    }
    // The settings stay in item order.
    result.settings.retain(|job| job.item != Some(index));
    let before = result.settings.partition_point(|job| job.item.is_some_and(|item| item < index));
    result.settings.splice(before..before, made.settings);
    if let Some(incomplete) = &mut result.incomplete {
        incomplete.missing.retain(|missing| missing.item != index);
    }
    // A result that doesn't know one of the calls behind it knows none (#1232): a list without that
    // one would be taken for all of them.
    result.job_keys = result.job_keys.take().zip(made.job_keys).and_then(|(mut keys, more)| {
        let known: BTreeSet<String> = keys.iter().cloned().collect();
        keys.extend(more.into_iter().filter(|key| !known.contains(key)));
        (keys.len() <= nodecraft_graph::MAX_JOB_KEYS).then_some(keys)
    });
    Ok(())
}

/// The changes that put `generation` in the place of the partial result with its id on `node`, which
/// stays the active one if it was; without one, [`record_changes`]. `Err` when that result isn't a
/// partial one of the same items, or has an item that `generation` lacks or has another value for.
pub fn fill_changes(canvas: CanvasId, node: &Node, mut generation: Generation) -> Result<Vec<Change>, Error> {
    let Some(index) = node.history.iter().position(|old| old.id == generation.id) else { return record_changes(canvas, node, generation) };
    let mut without = node.clone();
    let old = without.history.remove(index);
    let count = u32::try_from(old.items.len()).unwrap_or(u32::MAX);
    let kept = |item| lacks(&old, item) || (!lacks(&generation, item) && at(&old, item) == at(&generation, item));
    if old.incomplete.is_none() || old.items != generation.items || old.outputs.len() != generation.outputs.len() || !(0..count).all(kept) {
        return Err(super::invalid("the result it completes isn't a partial one of the same items"));
    }
    let active = without.active == Some(old.id);
    if active {
        without.active = None;
    }
    let mut changes = loop {
        match fit(canvas, &without, generation.clone()) {
            Err(_) if shed(&mut generation) => {}
            fitted => break fitted?,
        }
    };
    let earlier: BTreeSet<GenerationId> = without.history.iter().take(index).map(|generation| generation.id).collect();
    let gone = changes.iter().filter(|change| matches!(change, Change::RemoveGeneration { generation, .. } if earlier.contains(generation))).count();
    for change in &mut changes {
        if let Change::AddGeneration { index: at, .. } = change {
            *at = index.saturating_sub(gone);
        }
    }
    if !active {
        changes.retain(|change| !matches!(change, Change::SetActiveGeneration { .. }));
    }
    let mut first = Vec::with_capacity(changes.len().saturating_add(2));
    if active {
        first.push(Change::SetActiveGeneration { canvas, id: node.id, generation: None });
    }
    first.push(Change::RemoveGeneration { canvas, id: node.id, generation: old.id });
    first.extend(changes);
    Ok(first)
}
