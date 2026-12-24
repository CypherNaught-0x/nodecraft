//! Asking for the same thing twice (#517). A model job can fail here although the provider
//! accepted it and may still finish it, or may have run it. A host keeps what such a job asked
//! for as a [`JobRequest`], and a later run whose job asks for exactly that is sent as the earlier
//! one ([`Run::job_again`]): under its key, with its seeds, so the provider's answer is fetched
//! rather than bought a second time.
use super::{JobId, Run};
use crate::planner::InputSource;
use nodecraft_graph::Generation;
use nodecraft_nodes::{JobSpec, comfy_workflow};
use nodecraft_types::{Blake3, NodeId, ParamValues, Value};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// What a model job asks its provider for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobRequest {
    /// Of the provider, the model, the parameters and the inputs, but not the seeds the run chose:
    /// every run chooses its own, and any of them is what a random or counting seed asks for.
    pub digest: Blake3,
    /// The numbers the run chose for its seeds.
    #[serde(default, skip_serializing_if = "ParamValues::is_empty")]
    pub drawn: ParamValues,
}

/// What is hashed; field order is part of the digest.
#[derive(Serialize)]
struct Asked<'a> {
    provider: &'a str,
    instance: Option<nodecraft_types::ProviderInstanceId>,
    model: &'a str,
    outputs: &'a [nodecraft_nodes::GenerateOutput],
    params: &'a ParamValues,
    inputs: &'a [nodecraft_nodes::GenerateInput],
}

/// [`JobRequest::digest`] of `work`, before the run chooses its seeds; a ComfyUI workflow card's
/// are among its inputs as well as its parameters. `None` for a job that isn't a model call.
pub(super) fn digest(work: &JobSpec) -> Option<Blake3> {
    let JobSpec::Generate { provider, instance, model, params, inputs, outputs, .. } = work else { return None };
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"nodecraft.run.request");
    serde_json::to_writer(&mut hasher, &Asked { provider, instance: *instance, model, outputs, params, inputs }).ok()?;
    Some(Blake3::from_bytes(*hasher.finalize().as_bytes()))
}

impl Run {
    /// What `job` asks for; `None` for a job that isn't a model call.
    pub fn job_request(&self, job: JobId) -> Option<JobRequest> {
        let state = self.jobs.get(&job)?;
        Some(JobRequest { digest: state.asked?, drawn: state.seeds.clone() })
    }

    /// Whether `job` goes under a key an earlier run may have been billed under.
    pub fn is_sent_again(&self, job: JobId) -> bool {
        self.jobs.get(&job).is_some_and(|state| state.key.is_some())
    }

    /// `job` is about to end without the provider having said anything about it. When it went (or
    /// was to go) under a key kept from an earlier run, its item keeps that key, unlike after a
    /// second answer that can't be used ([`Run::job_may_be_billed`]). Call before
    /// [`Run::job_failed`] or [`Run::job_cancelled`].
    pub fn job_unanswered(&mut self, job: JobId) {
        if let Some(state) = self.jobs.get_mut(&job).filter(|state| !state.done && !state.paid_before && state.key.is_some()) {
            state.billed_key.clone_from(&state.key);
        }
    }

    /// Sends `job` under a key of its own rather than the one a partial result kept with its item,
    /// for a host that knows the old job is settled. Returns the new key; `None`, changing
    /// nothing, when it has no kept key. Call before the job is queued.
    pub fn job_afresh(&mut self, job: JobId) -> Option<String> {
        self.jobs.get_mut(&job).filter(|state| !state.done)?.key.take()?;
        Some(self.key(job))
    }

    /// Sends `job` as an earlier run's that asked for the same: under `key`, with the seeds that
    /// one chose, which its result then records. Call before the job is queued. False, changing
    /// nothing, when it asks for other seeds or another job of the run already has that key.
    pub fn job_again(&mut self, job: JobId, key: &str, drawn: &ParamValues) -> bool {
        let Some(state) = self.jobs.get(&job) else { return false };
        let own = state.key.as_deref() == Some(key);
        // The seeds may come from a saved file: only whole numbers are seeds.
        if !drawn.values().all(|seed| matches!(seed, Value::Unsigned(_) | Value::Integer(_))) {
            return false;
        }
        if state.done || (!own && self.sent_again.contains(key)) || !drawn.keys().eq(state.seeds.keys()) {
            return false;
        }
        // A workflow card sends its seeds among its inputs too.
        let card = self.canvas.nodes().get(&state.step).map(comfy_workflow::run_seeds).and_then(Result::ok).unwrap_or_default();
        let Some(card) = card.into_iter().map(|seed| seed.sent_before(drawn).map(|sent| (seed, sent))).collect::<Option<Vec<_>>>() else { return false };
        let Some(state) = self.jobs.get_mut(&job) else { return false };
        if !card.is_empty() {
            let mut work = state.work.clone();
            if comfy_workflow::apply_seeds(&mut work, &card).is_err() {
                return false;
            }
            state.work = work;
        }
        let JobSpec::Generate { params, .. } = &mut state.work else { return false };
        params.extend(drawn.iter().map(|(name, value)| (name.clone(), value.clone())));
        state.seeds.clone_from(drawn);
        state.key = Some(key.to_owned());
        self.sent_again.insert(key.to_owned());
        true
    }

    /// Gives `job` the result an earlier run paid for and couldn't use, when it asks for the same
    /// ([`Run::job_again`]): nothing is sent for it. Whatever becomes of its step, its key isn't
    /// kept to ask a provider by, for there is nothing left to ask for.
    pub fn job_paid_before(&mut self, job: JobId, key: &str, drawn: &ParamValues) -> bool {
        let taken = self.job_again(job, key, drawn);
        if let Some(state) = self.jobs.get_mut(&job).filter(|_| taken) {
            state.paid_before = true;
        }
        taken
    }

    /// The batch item `job` is for, when its step is fanned out.
    pub fn item_of(&self, job: JobId) -> Option<u32> {
        let step = self.steps.get(&self.jobs.get(&job)?.step)?;
        step.step.fanout.as_ref()?;
        let index = step.jobs.iter().position(|of_step| *of_step == job)?;
        step.job_items.get(index).and_then(|item| u32::try_from(*item).ok())
    }

    /// The model jobs of the steps inlined from technique node `node` that made nothing of its
    /// `result`: those of batch items it lacks. A host that paid for what they made keeps it. None
    /// for a whole result.
    pub fn unused_jobs(&self, node: NodeId, result: &Generation) -> BTreeSet<JobId> {
        let Some(incomplete) = &result.incomplete else { return BTreeSet::new() };
        let lacks = |cell: usize| u32::try_from(cell).is_ok_and(|cell| incomplete.missing.iter().any(|missing| missing.item == cell));
        // Back from what the result has, item by item: `None` is all of a step.
        let mut used: BTreeSet<(NodeId, Option<usize>)> = BTreeSet::new();
        let cells = self.steps.get(&node).and_then(|state| state.step.fanout.as_ref()).map_or(0, |fanout| fanout.cells.len());
        let mut open: Vec<(NodeId, Option<usize>)> = (0..cells).filter(|cell| !lacks(*cell)).map(|cell| (node, Some(cell))).collect();
        while let Some((at, cell)) = open.pop() {
            if !used.insert((at, cell)) {
                continue;
            }
            let Some(state) = self.steps.get(&at) else { continue };
            let inputs: Vec<&crate::planner::PlannedInput> = match (&state.step.fanout, cell) {
                (Some(fanout), Some(cell)) => fanout.cells.get(cell).into_iter().flatten().collect(),
                (Some(fanout), None) => {
                    open.extend((0..fanout.cells.len()).map(|cell| (at, Some(cell))));
                    continue;
                }
                (None, _) => state.step.inputs.iter().collect(),
            };
            for source in inputs.into_iter().flat_map(|input| &input.from) {
                match source {
                    InputSource::Step { node, .. } => open.push((*node, None)),
                    InputSource::Item { node, index, .. } => open.push((*node, Some(*index))),
                    InputSource::Value(_) => {}
                }
            }
        }
        let mut unused = BTreeSet::new();
        for (id, _) in self.inner.iter().filter(|(_, owner)| **owner == node) {
            let Some(state) = self.steps.get(id) else { continue };
            for (n, job) in state.jobs.iter().enumerate() {
                let cell = state.step.fanout.as_ref().and_then(|_| state.job_items.get(n).copied());
                let generates = self.jobs.get(job).is_some_and(|job| matches!(job.work, JobSpec::Generate { .. }));
                if generates && !used.contains(&(*id, cell)) && !used.contains(&(*id, None)) {
                    unused.insert(*job);
                }
            }
        }
        unused
    }
}
