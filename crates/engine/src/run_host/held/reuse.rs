//! Held results that a later run takes up instead of buying them again (#1239). What a card inside a
//! technique made for a batch item that wasn't finished, or before its technique failed, is paid for,
//! and the technique's next run asks for it again: a job that asks for exactly the same, for the same
//! card, gets it. It is lent: it stays held, and on disk, until the result it goes into is recorded,
//! and is given back when that doesn't happen. So it is never lost, and never in two results.
use super::{Entry, Held, HeldAction, HeldResult, Saved, SpareKey};
use crate::held_store::HeldJob;
use crate::run_journal::PluginGrant;
use nodecraft_exec::run::{Asks, ResumeRecipe};
use nodecraft_providers::{Completed, Output};
use nodecraft_types::{CanvasId, NodeId, ParamValues, ProjectId, ProviderTarget};

/// What a job of a run asks for, and for which card.
pub(in crate::run_host) struct Wanted {
    pub(in crate::run_host) project: ProjectId,
    pub(in crate::run_host) canvas: CanvasId,
    pub(in crate::run_host) node: NodeId,
    pub(in crate::run_host) target: ProviderTarget,
    pub(in crate::run_host) plugin: Option<PluginGrant>,
    pub(in crate::run_host) asks: Asks,
    /// The batch item it is for: one held for that item goes first.
    pub(in crate::run_host) item: Option<u32>,
}

/// A held result's job that a run has.
pub(super) struct Loan {
    entry: u64,
    key: String,
}

/// Where the outputs of each of `jobs` are among the result's; `None` when they don't add up.
fn ranges(jobs: &[HeldJob], outputs: usize) -> Option<Vec<std::ops::Range<usize>>> {
    let mut at = 0usize;
    let mut ranges = Vec::with_capacity(jobs.len());
    for job in jobs {
        let end = at.checked_add(usize::try_from(job.outputs).ok()?)?;
        ranges.push(at..end);
        at = end;
    }
    (at == outputs).then_some(ranges)
}

impl HeldResult {
    /// Forgets which jobs it is made of when a record says something about them that can't be: it is
    /// then only placed, retried or discarded, as one.
    pub(super) fn check_jobs(&mut self) {
        if ranges(&self.jobs, self.completed.outputs.len()).is_none() {
            self.jobs.clear();
        }
    }

    /// Whether a run whose jobs ask for the same uses all of it.
    pub(in crate::run_host) fn is_reusable(&self) -> bool {
        !self.jobs.is_empty() && self.jobs.iter().all(|job| job.asked.is_some())
    }

    /// The batch items it was made for, where that is known of all of it.
    pub(super) fn for_items(&self) -> Vec<u32> {
        let mut items = Vec::new();
        for job in &self.jobs {
            let Some(item) = job.item else { return Vec::new() };
            if let Err(at) = items.binary_search(&item) {
                items.insert(at, item);
            }
        }
        items
    }

    /// What is left without its job `index`.
    fn without_job(&self, index: usize) -> Option<HeldResult> {
        let range = ranges(&self.jobs, self.completed.outputs.len())?.get(index)?.clone();
        let mut rest = self.clone();
        let jobs = rest.jobs.len();
        rest.completed.outputs.drain(range);
        if rest.sent.len() == jobs {
            rest.sent.remove(index);
        }
        if rest.items.len() == jobs {
            rest.items.remove(index);
        }
        rest.jobs.remove(index);
        Some(rest)
    }
}

impl Held {
    /// Lends job `by` a held result that is what it asks for. `take` is told the key and the seeds
    /// that one was sent with, and says whether the job can be it.
    pub(in crate::run_host) fn lend(&mut self, by: SpareKey, wanted: &Wanted, mut take: impl FnMut(&str, &ParamValues) -> bool) -> Option<Completed> {
        let asks = |job: &HeldJob| {
            let same =
                |asked: &crate::held_store::HeldAsked| asked.target == wanted.target && asked.plugin == wanted.plugin && wanted.asks.matches(&asked.request);
            job.asked.as_ref().is_some_and(same)
        };
        // One waiting to go on its card by itself, or to be placed, isn't anybody's.
        let free = |entry: &&Entry| !entry.back && matches!(entry.pending, None | Some(HeldAction::Use));
        let of_card = |result: &HeldResult| (result.project, result.canvas, result.node) == (wanted.project, wanted.canvas, wanted.node);
        // The oldest first, as they are listed, and what was made for the same item before all others.
        let (mut found, mut others) = (Vec::new(), Vec::new());
        for entry in self.entries.iter().filter(free).filter(|entry| of_card(&entry.result)) {
            for (index, job) in entry.result.jobs.iter().enumerate().filter(|(_, job)| asks(job)) {
                if !self.loans.values().any(|loan| loan.entry == entry.id && loan.key == job.key) {
                    let of = if job.item == wanted.item { &mut found } else { &mut others };
                    of.push((entry.id, index));
                }
            }
        }
        for (id, index) in found.into_iter().chain(others) {
            let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else { continue };
            let result = &entry.result;
            let Some(job) = result.jobs.get(index) else { continue };
            let Some(asked) = &job.asked else { continue };
            let Some(range) = ranges(&result.jobs, result.completed.outputs.len()).and_then(|ranges| ranges.get(index).cloned()) else { continue };
            let outputs: Vec<Output> = result.completed.outputs.get(range).unwrap_or_default().to_vec();
            if outputs.is_empty() || !take(&job.key, &asked.request.drawn) {
                continue;
            }
            let mut completed = Completed::new(outputs);
            (completed.usage.billable_units, completed.usage.execution_ms) = (job.billable_units, job.execution_ms);
            self.loans.insert(by, Loan { entry: id, key: job.key.clone() });
            entry.pending = Some(HeldAction::Use);
            return Some(completed);
        }
        None
    }

    /// Whether job `by` has a held result.
    pub(in crate::run_host) fn is_lent(&self, by: SpareKey) -> bool {
        self.loans.contains_key(&by)
    }

    /// Takes back what job `by` had, which its run couldn't use. With `why`, because it can't be
    /// used at all: the next run then makes it anew. Whether it had one.
    pub(in crate::run_host) fn give_back(&mut self, by: SpareKey, why: Option<&str>) -> bool {
        let Some(loan) = self.loans.remove(&by) else { return false };
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == loan.entry)
            && let Some(why) = why
        {
            let mut result = HeldResult::clone(&entry.result);
            result.jobs.iter_mut().filter(|job| job.key == loan.key).for_each(|job| job.asked = None);
            if !result.reason.contains(why) {
                result.reason = format!("{}; {why}", result.reason);
            }
            entry.result = std::sync::Arc::new(result);
            entry.stale = true;
            self.freed = true;
        }
        self.unlock(loan.entry);
        true
    }

    /// Takes back whatever the jobs of run `seq` still have.
    pub(in crate::run_host) fn give_back_run(&mut self, seq: u64) {
        let rest: Vec<SpareKey> = self.loans.keys().filter(|(run, _)| *run == seq).copied().collect();
        for by in rest {
            self.give_back(by, None);
        }
    }

    /// Lets go of what the jobs `by` had: it is in a recorded result.
    pub(in crate::run_host) fn used_up(&mut self, by: &[SpareKey]) {
        for by in by {
            if let Some(loan) = self.loans.remove(by) {
                self.let_go_of_job(loan.entry, &loan.key);
                self.unlock(loan.entry);
            }
        }
    }

    /// Lets go of what is held of the other calls behind a result of `node` that `recipe` recorded: the
    /// earlier cards of its technique, for the same item. One that other items need too stays.
    pub(in crate::run_host) fn recorded_with(&mut self, project: ProjectId, canvas: CanvasId, recipe: &ResumeRecipe) {
        let Some(others) = recipe.others.as_ref().filter(|_| recipe.technique == Some(true)) else { return };
        let item = recipe.item.as_ref().map(|item| item.index);
        let mut behind: Vec<(u64, String)> = Vec::new();
        for entry in self.entries.iter().filter(|entry| entry.pending.is_none()) {
            if (entry.result.project, entry.result.canvas, entry.result.node) == (project, canvas, recipe.node) {
                let of_it = entry.result.jobs.iter().filter(|job| (item.is_none() || job.item == item) && others.contains(&job.key));
                behind.extend(of_it.map(|job| (entry.id, job.key.clone())));
            }
        }
        for (id, key) in behind {
            self.let_go_of_job(id, &key);
        }
    }

    /// Entry `id` can be acted on again once no run has any of it.
    fn unlock(&mut self, id: u64) {
        let lent = self.loans.values().any(|loan| loan.entry == id);
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id).filter(|entry| !lent && entry.pending == Some(HeldAction::Use)) {
            entry.pending = None;
        }
    }

    /// Takes the job sent under `key` out of entry `id`, and the entry away with its last one.
    fn let_go_of_job(&mut self, id: u64, key: &str) {
        let Some(at) = self.entries.iter().position(|entry| entry.id == id) else { return };
        let Some(entry) = self.entries.get_mut(at) else { return };
        let Some(index) = entry.result.jobs.iter().position(|job| job.key == key) else { return };
        let jobs = entry.result.jobs.len();
        if jobs == 1 {
            self.let_go(at);
            return;
        }
        let Some(rest) = entry.result.without_job(index) else { return };
        entry.result = std::sync::Arc::new(rest);
        // Where each job has a record of its own, that one goes. Saved as one they are written again
        // without it; until then the record has it too, which costs nobody anything.
        let mut own: Option<Saved> = None;
        let mut spare: Option<SpareKey> = None;
        if !entry.writing && entry.saved.len() == jobs {
            own = Some(entry.saved.remove(index));
        } else if !entry.writing && entry.saved.is_empty() && entry.spares.len() == jobs {
            spare = Some(entry.spares.remove(index));
        } else {
            entry.stale = true;
            self.freed = true;
        }
        if let Some(saved) = own {
            self.remove_record(saved);
        }
        self.drop_spares(spare.as_slice());
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Inline, part};
    use super::super::{hold, new, save_rest};
    use super::*;
    use crate::held_store::{HeldAsked, HeldRecord, HeldStore, MemoryHeld};
    use crate::run_host::lock;
    use nodecraft_exec::run::{JobRequest, RecipeItem};
    use nodecraft_exec::scheduler::JobId;
    use nodecraft_types::Blake3;
    use std::sync::{Arc, Mutex};

    /// What job `job` asks for: a model of its own.
    fn asks(job: u64) -> Asks {
        Asks::of(&job_spec(job)).unwrap()
    }
    fn job_spec(job: u64) -> nodecraft_nodes::JobSpec {
        let of = part(job, None, None);
        nodecraft_nodes::JobSpec::Generate {
            node: of.node,
            provider: "p".into(),
            instance: None,
            model: job.to_string(),
            params: ParamValues::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
        }
    }
    fn digest(job: u64) -> Blake3 {
        asks(job).digests().next().unwrap()
    }

    /// Job `job`'s text of a technique's card, made for batch item `job`, its request with it.
    fn inner(job: u64) -> HeldResult {
        let result = part(job, None, None);
        let request = JobRequest { digest: digest(job), drawn: ParamValues::new() };
        let asked = Some(HeldAsked { target: ProviderTarget::default_instance("p").unwrap(), plugin: None, request });
        let held =
            HeldJob { outputs: 1, key: result.sent[0].clone(), item: Some(u32::try_from(job).unwrap()), billable_units: None, execution_ms: None, asked };
        HeldResult { jobs: vec![held], part: None, reason: "its technique failed".into(), ..result }
    }

    fn wanted(job: u64) -> Wanted {
        let of = part(job, None, None);
        let target = ProviderTarget::default_instance("p").unwrap();
        Wanted { project: of.project, canvas: of.canvas, node: of.node, target, plugin: None, asks: asks(job), item: Some(u32::try_from(job).unwrap()) }
    }

    /// Three jobs held as one, saved as one record.
    fn three() -> (Arc<Mutex<Held>>, MemoryHeld) {
        let store = MemoryHeld::default();
        let held = new(Arc::new(Inline));
        lock(&held).open(Box::new(store.clone())).unwrap();
        let whole = (1..=3).map(inner).reduce(|mut whole, more| {
            whole.merge(more);
            whole
        });
        hold(&held, whole.unwrap());
        assert_eq!(store.list().unwrap().records.len(), 1);
        (held, store)
    }

    fn texts(completed: &Completed) -> Vec<String> {
        completed.outputs.iter().map(|output| if let Output::Text(text) = output { text.clone() } else { String::new() }).collect()
    }

    fn on_disk(store: &MemoryHeld) -> Vec<Vec<String>> {
        let read = |(id, _)| texts(&HeldRecord::from_bytes(&store.read(id).unwrap()).unwrap().completed);
        store.list().unwrap().records.into_iter().map(read).collect()
    }

    #[test]
    fn one_job_of_a_held_result_is_lent_and_used_once() {
        let (held, store) = three();
        let lent = lock(&held).lend((7, JobId(1)), &wanted(2), |key, _| key == "nodecraft:2").unwrap();
        assert_eq!(texts(&lent), ["text 2"]);
        {
            let mut held = lock(&held);
            assert!(held.lend((7, JobId(2)), &wanted(2), |_, _| true).is_none(), "one job gets it");
            assert!(held.pending().is_empty() && held.is_lent((7, JobId(1))));
            // Another of the same result can be lent meanwhile, and comes back.
            assert!(held.lend((8, JobId(1)), &wanted(3), |_, _| true).is_some());
            held.used_up(&[(7, JobId(1))]);
            assert_eq!(held.views()[0].pending, Some(HeldAction::Use));
            held.give_back_run(8);
            let view = &held.views()[0];
            assert!(view.pending.is_none() && view.reuse && view.outputs == 2, "{view:?}");
            assert_eq!(view.items, [1, 3]);
        }
        // What was used is on disk no longer, and the rest still is.
        assert_eq!(on_disk(&store), [["text 1", "text 2", "text 3"]]);
        save_rest(&held, false);
        assert_eq!(on_disk(&store), [["text 1", "text 3"]]);
        for job in [1, 3] {
            assert!(lock(&held).lend((9, JobId(job)), &wanted(job), |_, _| true).is_some());
            lock(&held).used_up(&[(9, JobId(job))]);
        }
        assert!(lock(&held).views().is_empty() && on_disk(&store).is_empty());
    }

    #[test]
    fn a_result_goes_only_to_the_same_request_of_the_same_card() {
        let (held, _) = three();
        let mut held = lock(&held);
        let others = [
            Wanted { asks: asks(9), ..wanted(1) },
            Wanted { node: NodeId::from_bytes([9; 16]), ..wanted(1) },
            Wanted { canvas: CanvasId::from_bytes([9; 16]), ..wanted(1) },
            Wanted { project: ProjectId::from_bytes([9; 16]), ..wanted(1) },
            Wanted { target: ProviderTarget::default_instance("q").unwrap(), ..wanted(1) },
            Wanted { plugin: Some(PluginGrant { package: "a".into(), digest: "b".into(), epoch: 1 }), ..wanted(1) },
        ];
        for other in &others {
            assert!(held.lend((7, JobId(1)), other, |_, _| true).is_none());
        }
        assert!(held.lend((7, JobId(1)), &wanted(1), |_, _| false).is_none(), "the job can't be sent as that one");
        // Being placed, it is nobody else's.
        held.entries[0].pending = Some(HeldAction::Place);
        assert!(held.lend((7, JobId(1)), &wanted(1), |_, _| true).is_none());
        held.entries[0].pending = None;
        // Another item that asks for the same can have it.
        assert!(held.lend((7, JobId(1)), &Wanted { item: Some(8), ..wanted(1) }, |_, _| true).is_some());
        // One that can't be used isn't lent again, and says why.
        assert!(held.give_back((7, JobId(1)), Some("the disk is full")));
        assert!(!held.give_back((7, JobId(1)), None));
        assert!(held.lend((7, JobId(1)), &wanted(1), |_, _| true).is_none());
        let view = &held.views()[0];
        assert!(!view.reuse && view.outputs == 3 && view.reason.ends_with("the disk is full"), "{view:?}");
    }

    /// A picture whose size is known by now is still the one a result was asked for with, whether an
    /// earlier version held it or this one did.
    #[test]
    fn a_result_goes_to_the_same_request_however_much_is_known_about_its_picture() {
        let of_picture = |meta: serde_json::Value| {
            let file = nodecraft_types::AssetRef {
                hash: Blake3::from_bytes([3; 32]),
                mime: "image/png".parse().unwrap(),
                meta: serde_json::from_value(meta).unwrap(),
            };
            let picture = nodecraft_nodes::GenerateInput { role: "image".into(), value: nodecraft_types::Value::Media(file) };
            let mut work = job_spec(1);
            if let nodecraft_nodes::JobSpec::Generate { inputs, .. } = &mut work {
                inputs.push(picture);
            }
            Asks::of(&work).unwrap()
        };
        let (bare, known) = (serde_json::json!({}), serde_json::json!({"width": 4, "height": 4, "has_alpha": false}));
        let wanted = Wanted { asks: of_picture(known.clone()), ..wanted(1) };
        let kept: Vec<Blake3> = of_picture(bare).digests().chain(wanted.asks.digests()).collect();
        assert_eq!(kept.len(), 3, "today's of both is one, and an earlier version saved a third: {kept:?}");
        for digest in kept {
            let held = new(Arc::new(Inline));
            let mut result = inner(1);
            result.jobs[0].asked.as_mut().unwrap().request.digest = digest;
            hold(&held, result);
            assert!(lock(&held).lend((7, JobId(1)), &wanted, |_, _| true).is_some(), "{digest}");
        }
        let other = Wanted { asks: of_picture(serde_json::json!({"width": 4, "color_profile": "display_p3"})), ..self::wanted(1) };
        let held = new(Arc::new(Inline));
        let mut result = inner(1);
        result.jobs[0].asked.as_mut().unwrap().request.digest = wanted.asks.digests().next().unwrap();
        hold(&held, result);
        assert!(lock(&held).lend((7, JobId(1)), &other, |_, _| true).is_none(), "its colours are read differently");
    }

    #[test]
    fn a_recorded_item_takes_what_was_made_before_it_along() {
        let (held, _) = three();
        let mut held = lock(&held);
        let recipe = |item: Option<u32>, others: Option<Vec<String>>| ResumeRecipe {
            node: part(1, None, None).node,
            generation: nodecraft_types::GenerationId::from_bytes([4; 16]),
            input_hash: None,
            settings: None,
            ports: Vec::new(),
            later: Vec::new(),
            item: item.map(|index| RecipeItem { index, items: digest(1) }),
            technique: Some(true),
            others,
            variations: None,
        };
        let (project, canvas) = (held.entries[0].result.project, held.entries[0].result.canvas);
        let left = |held: &Held| held.views().iter().flat_map(|view| view.items.clone()).collect::<Vec<_>>();
        held.recorded_with(project, canvas, &recipe(Some(1), None));
        held.recorded_with(project, canvas, &recipe(Some(1), Some(vec!["nodecraft:2".into()])));
        held.recorded_with(ProjectId::from_bytes([9; 16]), canvas, &recipe(Some(1), Some(vec!["nodecraft:1".into()])));
        assert_eq!(left(&held), [1, 2, 3], "not known to be behind it");
        held.recorded_with(project, canvas, &recipe(Some(2), Some(vec!["nodecraft:2".into()])));
        assert_eq!(left(&held), [1, 3]);
        held.recorded_with(project, canvas, &recipe(None, Some(vec!["nodecraft:1".into(), "nodecraft:3".into()])));
        assert!(held.entries.is_empty());
    }

    /// Jobs that a damaged or hostile record lists don't have to add up to its outputs.
    #[test]
    fn a_record_whose_jobs_do_not_add_up_is_held_as_one() {
        for outputs in [0, 2, u32::MAX] {
            let mut record = inner(1).record();
            record.jobs[0].outputs = outputs;
            let mut second = record.jobs[0].clone();
            second.outputs = u32::MAX;
            record.jobs.push(second);
            let result = HeldResult::from(HeldRecord::from_bytes(&record.to_bytes().unwrap()).unwrap());
            assert!(result.jobs.is_empty() && !result.is_reusable() && result.completed.outputs.len() == 1);
        }
    }
}
