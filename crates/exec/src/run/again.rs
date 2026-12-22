//! Asking for the same thing twice (#517). A model job can fail here although the provider
//! accepted it and may still finish it, or may have run it. A host keeps what such a job asked
//! for as a [`JobRequest`], and a later run whose job asks for exactly that is sent as the earlier
//! one ([`Run::job_again`]): under its key, with its seeds, so the provider's answer is fetched
//! rather than bought a second time.
use super::{JobId, Run};
use nodecraft_nodes::{JobSpec, comfy_workflow};
use nodecraft_types::{Blake3, ParamValues, Value};
use serde::{Deserialize, Serialize};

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
        if let Some(state) = self.jobs.get_mut(&job).filter(|state| !state.done && state.key.is_some()) {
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
}
