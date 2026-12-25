//! What a host keeps to record a model job's result after a restart (#508), when the run that
//! sent it is gone: the generation the step would have recorded, minus its outputs.
//!
//! A job whose result is the step's alone has one: the only job of a step or of a variation (#81).
//! So has the only job of a batch item (#1239), whose result completes, or begins, a partial result
//! of its card ([`super::land`]). A job inlined from a technique has one when all its technique node
//! gives is what this job makes: the result is then the technique node's. Where a result needs those
//! of other jobs, the job is followed to its end (so its charge settles) but not recorded.
use super::{JobId, JobState, Run, recordable};
use crate::planner::InputSource;
use nodecraft_graph::{Generation, ItemTag, JobInput, JobSettings};
use nodecraft_nodes::{JobSpec, Registry};
use nodecraft_types::{BillableUnits, Blake3, GenerationId, NodeId, Value};
use serde::{Deserialize, Serialize};

/// Everything but the outputs of the generation a single-job step records.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeRecipe {
    pub node: NodeId,
    pub generation: GenerationId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_hash: Option<Blake3>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<JobSettings>,
    /// The node's output ports in order, and whether each is a list.
    pub ports: Vec<RecipePort>,
    /// For a variation (#81), the results of the variations after it: recorded after a restart, it
    /// goes before any of them already in the history and leaves the active result alone, so the
    /// last variation stays the active one as in a run that doesn't restart (#808).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub later: Vec<GenerationId>,
    /// For the only job of a batch item (#1239): which item it made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<RecipeItem>,
    /// Whether `node` is a technique node and the job one of a step inlined from it. `None` in a
    /// recipe saved before this was written down: the ports then don't tell, for a technique's
    /// output may have the name of the inner one it gives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub technique: Option<bool>,
    /// For a technique node: the keys of the other model calls behind its result (#1232). `None`
    /// when they aren't all known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub others: Option<Vec<String>>,
    /// For a card that asked for several variations (#81).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variations: Option<RecipeVariations>,
}

/// How many variations (#81) a card asked for, and how many of them the job's run was to make: fewer
/// when others were finished before (#1239).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeVariations {
    pub run: u32,
    pub card: u32,
}

/// Which item of a fanned step a job made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeItem {
    pub index: u32,
    /// The [`items_digest`] of the step's items: the item is only ever put among the same ones.
    pub items: Blake3,
}

/// Names a list of batch items, so that each of its jobs needn't carry it.
pub fn items_digest(items: &[ItemTag]) -> Blake3 {
    let mut hasher = blake3::Hasher::new_derive_key("nodecraft batch items 2026-12-22");
    for tag in items {
        hasher.update(&u64::try_from(tag.len()).unwrap_or(u64::MAX).to_le_bytes());
        for key in tag {
            hasher.update(key.batch.as_bytes());
            hasher.update(key.item.as_bytes());
        }
    }
    Blake3::from_bytes(*hasher.finalize().as_bytes())
}

/// Bytes of a job's inputs past which its recipe leaves them out: a batch may have many out at once,
/// and the run journal holds them all. The result's settings then lack them.
const MAX_ITEM_INPUT_BYTES: usize = 16 * 1024;

/// One output port of a [`ResumeRecipe`]'s node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipePort {
    pub name: String,
    pub many: bool,
    /// For a technique node: the output of the job that this port gives, where it has another name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

impl Run {
    /// The recipe for `job`'s result, if it is a model call and nothing else is needed to record
    /// it. Call when the job is queued: its inputs are known then, so the input hash is the one the
    /// run would stamp.
    pub fn resume_recipe(&mut self, kinds: &Registry, job: JobId) -> Option<ResumeRecipe> {
        let JobState { step: node, work, catalog, seeds, .. } = self.jobs.get(&job)?;
        let node = *node;
        let JobSpec::Generate { provider, instance, model, params, inputs, .. } = work else { return None };
        let mut settings = JobSettings {
            provider: provider.clone(),
            instance: *instance,
            model: model.clone(),
            catalog: catalog.clone(),
            params: params.clone(),
            inputs: inputs.iter().map(|input| JobInput { role: input.role.clone(), value: input.value.clone() }).collect(),
            item: None,
            billable_units: None,
            execution_ms: None,
            cut_short: false,
            drawn: Some(seeds.keys().cloned().collect()),
        };
        let state = self.steps.get(&node)?;
        let position = state.jobs.iter().position(|j| *j == job)?;
        let (mut variant, mut count, mut item) = (0, 1, None);
        let variations = match (u32::try_from(state.step.variations), u32::try_from(state.step.asked)) {
            (Ok(run), Ok(card)) if card > 1 => Some(RecipeVariations { run, card }),
            _ => None,
        };
        if let Some(fanout) = &state.step.fanout {
            let index = *state.job_items.get(position)?;
            let alone = state.job_items.iter().filter(|other| **other == index).count() == 1;
            if !alone || !state.job_variants.is_empty() {
                return None;
            }
            item = Some((u32::try_from(index).ok()?, state.digest.unwrap_or_else(|| items_digest(&fanout.items))));
        } else if !state.job_variants.is_empty() {
            // A variation (#81) made by one job alone is a result of its own, like a single-job step.
            variant = *state.job_variants.get(position)?;
            if state.job_variants.iter().filter(|v| **v == variant).count() != 1 {
                return None;
            }
            count = state.job_variants.last().map_or(1, |last| last.saturating_add(1));
        } else if state.jobs.len() != 1 {
            return None;
        }
        // An inlined step isn't on the canvas: its result is only ever its technique node's.
        let owner = self.owner(node);
        let ports = if owner == node {
            let target = self.canvas.nodes().get(&node)?;
            target.outputs.iter().map(|port| RecipePort { name: port.name.clone(), many: port.port_type.many, from: None }).collect()
        } else {
            // A technique node has one result, so a variation can't be it.
            if count != 1 {
                return None;
            }
            self.technique_ports(owner, node, item)?
        };
        if let Some((index, digest)) = item {
            settings.item = Some(index);
            if let Some(state) = self.steps.get_mut(&node) {
                state.digest = Some(digest);
            }
        }
        if (item.is_some() || owner != node) && super::json_bytes(&settings.inputs) > MAX_ITEM_INPUT_BYTES {
            settings.inputs.clear();
        }
        let input_hash = match self.steps.get(&owner).and_then(|state| state.hashed) {
            Some(hash) => Some(hash),
            None => {
                let hash = self.hasher.hash(&self.canvas, kinds, owner, &self.produced).ok().flatten();
                // Every item is made from the same inputs: hash them once.
                if let Some(state) = self.steps.get_mut(&owner).filter(|_| item.is_some() && owner == node) {
                    state.hashed = hash;
                }
                hash
            }
        };
        // Without it nothing says which partial result the item belongs to.
        if item.is_some() && input_hash.is_none() {
            return None;
        }
        let others = if owner == node { None } else { self.other_calls(owner, node, item.map(|(index, _)| index)) };
        let later = (variant.saturating_add(1)..count).map(|later| self.generation_id(owner, later)).collect();
        Some(ResumeRecipe {
            node: owner,
            generation: self.generation_id(owner, variant),
            input_hash,
            settings: Some(settings),
            ports,
            later,
            item: item.map(|(index, items)| RecipeItem { index, items }),
            technique: Some(owner != node),
            others,
            variations,
        })
    }

    /// The keys of the model calls that the steps inlined from technique node `owner` made for its
    /// result, or for `item` of it, besides `node`'s. `None` while one of them isn't done: what it
    /// will send isn't known.
    fn other_calls(&self, owner: NodeId, node: NodeId, item: Option<u32>) -> Option<Vec<String>> {
        let mut keys = Vec::new();
        for (id, _) in self.inner.iter().filter(|(id, of)| **of == owner && **id != node) {
            let Some(state) = self.steps.get(id) else { continue };
            if !matches!(state.status, super::Status::Done) {
                return None;
            }
            for (n, job) in state.jobs.iter().enumerate() {
                let of_other = item.is_some() && state.job_items.get(n).is_some_and(|index| u32::try_from(*index).ok() != item);
                if !of_other && matches!(self.jobs.get(job), Some(JobState { work: JobSpec::Generate { .. }, unsent: false, .. })) {
                    keys.push(self.key(*job));
                }
            }
        }
        Some(keys)
    }

    /// The outputs of technique node `owner`, when each is one that the inlined step `node` makes:
    /// for `item`, by the same item of a technique node fanned out over the same items.
    fn technique_ports(&self, owner: NodeId, node: NodeId, item: Option<(u32, Blake3)>) -> Option<Vec<RecipePort>> {
        let step = &self.steps.get(&owner)?.step;
        let inputs = match (&step.fanout, item) {
            (Some(fanout), Some((index, digest))) if items_digest(&fanout.items) == digest => fanout.cells.get(usize::try_from(index).ok()?)?,
            (None, None) => &step.inputs,
            _ => return None,
        };
        let target = self.canvas.nodes().get(&owner)?;
        let of = |name: &str| {
            let input = inputs.iter().find(|input| input.port.strip_prefix(nodecraft_nodes::technique::OUTPUT_PREFIX) == Some(name))?;
            match (input.from.as_slice(), item) {
                ([InputSource::Step { node: from, port, .. }], None) if *from == node => Some(port.clone()),
                ([InputSource::Item { node: from, port, index, .. }], Some((item, _))) if *from == node && u32::try_from(*index) == Ok(item) => {
                    Some(port.clone())
                }
                _ => None,
            }
        };
        target
            .outputs
            .iter()
            .map(|port| Some(RecipePort { name: port.name.clone(), many: port.port_type.many, from: Some(of(&port.name)?).filter(|from| *from != port.name) }))
            .collect()
    }
}

impl ResumeRecipe {
    /// Notes that the provider cut the job's result short, wherever it is recorded later.
    pub fn cut_short(&mut self) {
        if let Some(settings) = &mut self.settings {
            settings.cut_short = true;
        }
    }

    /// The keys of every call behind the result of a job sent under `sent`, `None` when one isn't
    /// known: also when the recipe doesn't say whether there may be others.
    fn keys_behind(&self, sent: &[String]) -> Option<Vec<String>> {
        let mut keys = if self.technique == Some(false) { Vec::new() } else { self.others.clone()? };
        for key in sent {
            if !keys.contains(key) {
                keys.push(key.clone());
            }
        }
        let known = !sent.is_empty() && keys.len() <= nodecraft_graph::MAX_JOB_KEYS && keys.iter().all(|key| nodecraft_graph::is_sent_key(key));
        known.then_some(keys)
    }

    /// The generation to record from the job's `outputs` (`(output port, value)`), like the run
    /// assembles a single-job step (for a batch item, what that item alone made), with
    /// provider-reported units and execution time (#339). `sent` are the keys the job was sent under;
    /// without any, or where another call behind a technique's result isn't known, the result says
    /// of none ([`Generation::job_keys`]).
    pub fn assemble(
        &self,
        outputs: Vec<(String, Value)>,
        sent: &[String],
        billable_units: Option<BillableUnits>,
        execution_ms: Option<u64>,
    ) -> Result<Generation, String> {
        let mut per_port: Vec<Vec<Value>> = vec![Vec::new(); self.ports.len()];
        let technique = self.technique.unwrap_or_else(|| self.others.is_some() || self.ports.iter().any(|port| port.from.is_some()));
        for (port, value) in outputs {
            // A technique node may give one output under several names, or not at all.
            let mut known = technique;
            for (given, slot) in self.ports.iter().zip(&mut per_port) {
                if given.from.as_ref().unwrap_or(&given.name) != &port {
                    continue;
                }
                known = true;
                if slot.len() >= crate::planner::MAX_LIST_ITEMS {
                    return Err(format!("its {port} output has more than {} items", crate::planner::MAX_LIST_ITEMS));
                }
                slot.push(value.clone());
            }
            if !known {
                return Err(format!("a job produced an unknown output {port}"));
            }
        }
        let mut assembled = Vec::with_capacity(self.ports.len());
        for (port, values) in self.ports.iter().zip(per_port) {
            if port.many {
                assembled.push(Value::List(values));
                continue;
            }
            let mut values = values.into_iter();
            match (values.next(), values.next()) {
                (Some(value), None) => assembled.push(value),
                (None, _) => return Err(format!("it produced nothing on its {} output", port.name)),
                _ => return Err(format!("it produced several values on its single {} output", port.name)),
            }
        }
        let generation = Generation {
            id: self.generation,
            outputs: assembled,
            input_hash: self.input_hash,
            items: Vec::new(),
            settings: self.settings.iter().cloned().map(|settings| JobSettings { billable_units, execution_ms, ..settings }).collect(),
            source_versions: Vec::new(),
            job_keys: self.keys_behind(sent),
            incomplete: None,
        };
        // An item is only ever recorded among the others ([`super::land`]).
        if self.item.is_some() { Ok(generation) } else { recordable(generation) }
    }
}
