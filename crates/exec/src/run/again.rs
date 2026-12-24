//! Asking for the same thing twice (#517). A model job can fail here although the provider
//! accepted it and may still finish it, or may have run it. A host keeps what such a job asked
//! for as a [`JobRequest`], and a later run whose job asks for exactly that is sent as the earlier
//! one ([`Run::job_again`]): under its key, with its seeds, so the provider's answer is fetched
//! rather than bought a second time.
use super::{JobId, Run};
use crate::planner::InputSource;
use nodecraft_graph::Generation;
use nodecraft_nodes::{JobSpec, comfy_workflow};
use nodecraft_types::{Blake3, MediaMeta, NodeId, ParamValues, Value};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// What a model job asks its provider for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobRequest {
    /// Of the provider, the model, the parameters and the inputs, but not the seeds the run chose:
    /// every run chooses its own, and any of them is what a random or counting seed asks for.
    /// Compare it with [`Asks::matches`]: one saved by an earlier NodeCraft may be written differently.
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

/// What a job asks for, to be found again among what was kept: by what is sent, which a file's hash and
/// type say, and not by what its reference says about it besides ([`MediaMeta::choices`]). One card may
/// know a picture's size where another doesn't, and it is the same picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asks {
    digest: Blake3,
    /// The digests an earlier NodeCraft kept of the same request: it hashed references whole, as a
    /// result has them (how its colours are read, and nothing else) or as they are now.
    earlier: Vec<Blake3>,
}

impl Asks {
    /// Of `work`, before the run chooses its seeds; a ComfyUI workflow card's are among its inputs as
    /// well as its parameters. `None` for a job that isn't a model call.
    pub fn of(work: &JobSpec) -> Option<Self> {
        let JobSpec::Generate { provider, instance, model, params, inputs, outputs, .. } = work else { return None };
        let digest = |params: &ParamValues, inputs: &[nodecraft_nodes::GenerateInput]| {
            let mut hasher = blake3::Hasher::new();
            hasher.update(b"nodecraft.run.request");
            serde_json::to_writer(&mut hasher, &Asked { provider, instance: *instance, model, outputs, params, inputs }).ok()?;
            Some(Blake3::from_bytes(*hasher.finalize().as_bytes()))
        };
        let whole = digest(params, inputs)?;
        if !params.values().chain(inputs.iter().map(|input| &input.value)).any(says_more) {
            return Some(Self { digest: whole, earlier: Vec::new() });
        }
        let (mut params, mut inputs) = (params.clone(), inputs.clone());
        let mut told = |what: fn(&MediaMeta) -> MediaMeta| {
            params.values_mut().chain(inputs.iter_mut().map(|input| &mut input.value)).for_each(|value| tell(value, what));
            digest(&params, &inputs)
        };
        // From more to less, in place.
        let as_made = told(|meta| MediaMeta { color_profile: meta.color_profile, ..meta.choices() })?;
        let digest = told(MediaMeta::choices)?;
        let mut earlier = vec![as_made, whole];
        earlier.retain(|earlier| *earlier != digest);
        earlier.dedup();
        Some(Self { digest, earlier })
    }

    /// Every [`JobRequest::digest`] that may have been kept of this request, today's first.
    pub fn digests(&self) -> impl Iterator<Item = Blake3> + '_ {
        std::iter::once(self.digest).chain(self.earlier.iter().copied())
    }

    /// Whether `kept` asked for the same, but for the seeds its run chose.
    pub fn matches(&self, kept: &JobRequest) -> bool {
        self.digests().any(|digest| digest == kept.digest)
    }
}

/// Whether a file in `value` is described beyond what was chosen for it.
fn says_more(value: &Value) -> bool {
    match value {
        Value::Media(asset) => asset.meta != asset.meta.choices(),
        Value::List(items) => items.iter().any(says_more),
        Value::Bool(_) | Value::Integer(_) | Value::Unsigned(_) | Value::Number(_) | Value::Text(_) => false,
    }
}

/// Has every file in `value` described by `what` of its description.
fn tell(value: &mut Value, what: fn(&MediaMeta) -> MediaMeta) {
    match value {
        Value::Media(asset) => asset.meta = what(&asset.meta),
        Value::List(items) => items.iter_mut().for_each(|item| tell(item, what)),
        Value::Bool(_) | Value::Integer(_) | Value::Unsigned(_) | Value::Number(_) | Value::Text(_) => {}
    }
}

impl Run {
    /// What `job` asks for; `None` for a job that isn't a model call.
    pub fn job_request(&self, job: JobId) -> Option<JobRequest> {
        let state = self.jobs.get(&job)?;
        Some(JobRequest { digest: state.asked.as_ref()?.digest, drawn: state.seeds.clone() })
    }

    /// What `job` asks for, to look for a kept [`JobRequest`] with; `None` for a job that isn't a
    /// model call.
    pub fn job_asks(&self, job: JobId) -> Option<&Asks> {
        self.jobs.get(&job)?.asked.as_ref()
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

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_nodes::{GenerateInput, GenerateOutput};
    use nodecraft_types::{AssetRef, Modality};
    use serde_json::{Value as Json, json};

    fn file(hash: u8, mime: &str, meta: Json) -> Value {
        Value::Media(AssetRef { hash: Blake3::from_bytes([hash; 32]), mime: mime.parse().unwrap(), meta: serde_json::from_value(meta).unwrap() })
    }
    fn picture(meta: Json) -> Value {
        file(7, "image/png", meta)
    }
    /// What the header of a picture says.
    fn known(profile: Option<&str>) -> Value {
        let mut meta = json!({"width": 640, "height": 480, "has_alpha": false, "bits_per_channel": 8, "color_space": "icc_profile"});
        if let Some(profile) = profile {
            meta["color_profile"] = json!(profile);
        }
        picture(meta)
    }
    fn job(first: Value) -> JobSpec {
        JobSpec::Generate {
            node: NodeId::from_bytes([1; 16]),
            provider: "mock".into(),
            instance: None,
            model: "film".into(),
            params: [("style".into(), Value::Text("ink".into()))].into(),
            inputs: vec![
                GenerateInput { role: "prompt".into(), value: Value::Text("A fox".into()) },
                GenerateInput { role: "first_frame".into(), value: first },
            ],
            outputs: vec![GenerateOutput { port: "out".into(), modality: Modality::Video, style_family: None }],
        }
    }
    fn asks(first: Value) -> Asks {
        Asks::of(&job(first)).unwrap()
    }
    fn kept(asks: &Asks) -> JobRequest {
        JobRequest { digest: asks.digest, drawn: ParamValues::new() }
    }
    /// As one was saved before a reference's description was left out, computed by that NodeCraft.
    fn saved(digest: &str) -> JobRequest {
        serde_json::from_value(json!({"digest": digest})).unwrap()
    }

    #[test]
    fn a_picture_asks_for_the_same_however_much_is_known_about_it() {
        let forms = [picture(json!({})), known(None), known(Some("unsupported")), known(Some("srgb")), picture(json!({"color_profile": "srgb"}))];
        for (kept_as, asked_as) in forms.iter().flat_map(|a| forms.iter().map(move |b| (a, b))) {
            assert!(asks(asked_as.clone()).matches(&kept(&asks(kept_as.clone()))), "{kept_as:?} {asked_as:?}");
        }
        let mut listed = job(Value::List(vec![known(None)]));
        let list = Asks::of(&listed).unwrap();
        assert!(list.matches(&kept(&asks(Value::List(vec![picture(json!({}))])))));
        // One among the parameters is a file like any other.
        let JobSpec::Generate { params, .. } = &mut listed else { panic!() };
        params.insert("mask".into(), known(None));
        let described = Asks::of(&listed).unwrap();
        let JobSpec::Generate { params, .. } = &mut listed else { panic!() };
        params.insert("mask".into(), picture(json!({})));
        assert!(described.matches(&kept(&Asks::of(&listed).unwrap())) && !described.matches(&kept(&list)));
    }

    #[test]
    fn what_is_sent_or_chosen_makes_another_request() {
        let p3 = known(Some("display_p3"));
        assert!(asks(p3.clone()).matches(&kept(&asks(picture(json!({"color_profile": "display_p3"}))))));
        let others = [
            known(None),
            known(Some("adobe_rgb")),
            known(Some("unsupported")),
            file(8, "image/png", json!({"color_profile": "display_p3"})),
            file(7, "image/webp", json!({"color_profile": "display_p3"})),
            Value::List(vec![p3.clone()]),
            Value::List(vec![p3.clone(), p3.clone()]),
            Value::Text("a fox".into()),
        ];
        for other in others {
            assert!(!asks(other.clone()).matches(&kept(&asks(p3.clone()))), "{other:?}");
            assert!(!asks(p3.clone()).matches(&kept(&asks(other.clone()))), "{other:?}");
        }
    }

    #[test]
    fn what_an_earlier_version_saved_is_still_found() {
        let bare = saved("72ed073cd65ab33e88423fd981b12743e12d5bf1703b348a2809b5c7a20af3cb");
        let full = saved("d4ef288228c72777a75d42b49fb1f44d825a7f6cd6030a3225e443a4bcb7d751");
        let listed = saved("8df090624515eeee6f0c639505c3da9587fbe4cecb9ed53944fc9ee4380b5278");
        let srgb = saved("b8b5bb64286144553f600fa8f824a423063c8221b571cd481b8bd45689a89ab0");
        // Kept of a result, and asked for by a card that knows more about the picture.
        assert!(asks(picture(json!({}))).matches(&bare) && asks(known(None)).matches(&bare) && asks(known(Some("unsupported"))).matches(&bare));
        assert!(asks(picture(json!({"color_profile": "srgb"}))).matches(&srgb) && asks(known(Some("srgb"))).matches(&srgb));
        // Kept of a card that knew as much.
        assert!(asks(known(None)).matches(&full));
        assert!(asks(Value::List(vec![known(None), Value::Text("x".into())])).matches(&listed));
        // Never for a picture whose colours are read differently, or for another one.
        for other in [known(Some("display_p3")), picture(json!({"color_profile": "display_p3"})), file(8, "image/png", json!({}))] {
            assert!([&bare, &full, &listed, &srgb].iter().all(|saved| !asks(other.clone()).matches(saved)), "{other:?}");
        }
        // What is saved says no more than before, so an earlier version still reads it.
        assert_eq!(serde_json::to_value(kept(&asks(known(None)))).unwrap(), serde_json::to_value(&bare).unwrap());
    }
}
