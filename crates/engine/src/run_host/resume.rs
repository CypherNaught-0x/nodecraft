//! Following jobs submitted before a restart (#508). A restored job is polled from its saved
//! handle, never sent again: its runner registration is resume-only. One saved with only the
//! request its adapter staged (#664) has that request sent again exactly, under its key, and is
//! polled from the handle that brings. When it ends its charge
//! settles like any other job's, and a finished one's result is recorded on its card when it can
//! be (see [`super::RunHost::resume`]): a batch's item in a partial result (#1239).
use super::give_up::{ANOTHER_KEY, with_charge};
use super::held::{self, Held};
use super::made::{Came, Made};
use super::unfinished::GIVEN_UP;
use super::{RunNotice, assets, held_note, lock};
use crate::Session;
use crate::held_store::HeldItem;
use crate::jobs::{CompletionAccounting, JobBudget, JobPrice, ProviderRunner, QueuedJob, Sent};
use crate::provider_routing::RegisteredProvider;
use crate::run_jobs::{JobKey, JobState, JobView, Reports, RunJobs};
use crate::run_journal::{InTechnique, MAX_ANSWERS, Submitted};
use nodecraft_exec::cost::{UnpricedJob, UsageLog};
use nodecraft_exec::driver::{CancelToken, JobRunner, Runtime};
use nodecraft_exec::run::ResumeRecipe;
use nodecraft_exec::scheduler::{JobId, Lane, Outcome, Start};
use nodecraft_graph::Canvas;
use nodecraft_nodes::GenerateOutput;
use nodecraft_providers::{Completed, ProviderJob, RunLimits, RunUpdate};
use nodecraft_types::{CanvasId, GenerationId, NodeId};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// The [`JobKey::run`] of restored jobs; runs started in this session count from 1.
pub const RESUMED_RUN: u64 = 0;
/// Attempts at following a restored job when the provider can't be reached, before it is kept
/// for the next launch.
const ATTEMPTS: u32 = 3;
/// The wait before the next attempt, doubled each time.
const BACKOFF_MS: u64 = 2_000;

#[derive(Default)]
struct Mailbox {
    deliveries: BTreeMap<JobId, assets::Delivery>,
    outcomes: Vec<(JobId, Outcome)>,
    reports: Reports,
    /// Handles a staged request sent again got back (#664).
    submitted: Vec<(JobId, nodecraft_providers::JobHandle)>,
}

impl assets::Deliveries for Mailbox {
    fn deliveries(&mut self) -> &mut BTreeMap<JobId, assets::Delivery> {
        &mut self.deliveries
    }
}

/// Restored jobs being followed.
pub(super) struct Resumes {
    runner: Option<Arc<ProviderRunner>>,
    mailbox: Arc<Mutex<Mailbox>>,
    preparation: assets::Scope,
    next: u64,
    pub(super) live: BTreeMap<JobId, (Submitted, CancelToken)>,
    pub(super) jobs: RunJobs,
}

impl Default for Resumes {
    fn default() -> Self {
        Self { runner: None, mailbox: Arc::default(), preparation: assets::Scope::default(), next: 1, live: BTreeMap::new(), jobs: RunJobs::default() }
    }
}

/// How a restored job ended, for the host.
pub(super) enum Ended {
    /// It ended (finished, failed or was cancelled); its charge has settled.
    Settled,
    /// Its provider may still finish it, but couldn't be asked: keep it for a later run and the
    /// next launch.
    Kept(Box<Submitted>),
}

impl Resumes {
    #[cfg(test)]
    pub(super) fn preparation_hook(&mut self, hook: Option<assets::Hook>) {
        self.preparation.hook = hook;
    }
    fn runner(&mut self, runtime: &Arc<dyn Runtime>, budget: &JobBudget, limits: RunLimits) -> Arc<ProviderRunner> {
        if let Some(runner) = &self.runner {
            return Arc::clone(runner);
        }
        let deliveries = Arc::clone(&self.mailbox);
        let reports = Arc::clone(&self.mailbox);
        let prepare = self.preparation.worker();
        let runner = Arc::new(
            ProviderRunner::new(
                Arc::clone(runtime),
                limits,
                Arc::new(move |job, delivery| {
                    let delivery = assets::Delivery::new(delivery, job, &prepare);
                    lock(&deliveries).deliveries.insert(job, delivery);
                }),
                Arc::new(move |job, sent: Sent<'_>, update: RunUpdate| {
                    let mut mailbox = lock(&reports);
                    if let RunUpdate::Submitted(handle) = &update {
                        mailbox.submitted.push((job, handle.clone()));
                    }
                    mailbox.reports.note(job, sent.attempt, &update);
                }),
            )
            .with_budget(budget.clone()),
        );
        self.runner = Some(Arc::clone(&runner));
        runner
    }

    /// Starts following `entry` on `binding`, its provider, for as long as the host's `limits`
    /// have a run's own jobs followed.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start(
        &mut self,
        mut entry: Submitted,
        binding: &RegisteredProvider,
        runtime: &Arc<dyn Runtime>,
        budget: &JobBudget,
        limits: RunLimits,
        store: Arc<nodecraft_format::AssetStore>,
        up_to: bool,
    ) -> Result<(), Box<(Submitted, String)>> {
        let runner = self.runner(runtime, budget, limits);
        let id = JobId(self.next);
        let lane = match Lane::for_target(binding.target()) {
            Ok(lane) => lane,
            Err(error) => return Err(Box::new((entry, error.message))),
        };
        let job = ProviderJob { model: entry.model.clone(), params: Default::default(), inputs: Vec::new(), idempotency_key: entry.key.clone() };
        // A resumed job carries no token rates (#595): one that reports tokens but no cost settles
        // at its estimate. Chat adapters answer from submit, so they save no handle to resume.
        // Charged as what it was sent for, as the jobs of that run before the restart are.
        let sent_for = entry.priced.then(|| sent_for(&lock(&budget.log), &entry));
        let price = sent_for.map(|(step, model)| JobPrice { project: Some(entry.project), up_to, ..JobPrice::new(step, model, entry.estimate) });
        runner.register(id, QueuedJob::resume(binding.clone(), job, price));
        let restored = match &entry.staged {
            Some(staged) if entry.handle.remote_id.is_empty() => runner.restore_target_staged(binding, entry.key.clone(), entry.generation, staged.clone()),
            _ => runner.restore_target_generation(binding, entry.key.clone(), entry.generation, entry.handle.clone()),
        };
        if let Err(error) = restored {
            runner.forget(id);
            return Err(Box::new((entry, error.message)));
        }
        if entry.is_lost() && !runner.sent_earlier(id, &entry.key, entry.generation, entry.sent_with) {
            runner.forget(id);
            return Err(Box::new((entry, ANOTHER_KEY.into())));
        }
        self.next = self.next.saturating_add(1);
        let cancel = CancelToken::default();
        self.preparation.register(id, store, entry.routes.clone());
        self.jobs.live.insert(id, view(&entry, id, up_to));
        self.jobs.started(id, 1);
        let start = Start { job: id, lane, attempt: 1, idempotency_key: entry.key.clone() };
        let stopped = entry.stopped;
        // How it ends is news again.
        entry.ended = false;
        self.live.insert(id, (entry, cancel.clone()));
        let mailbox = Arc::clone(&self.mailbox);
        let clock = Arc::clone(runtime);
        let preparation = self.preparation.worker();
        runtime.spawn(Box::pin(async move {
            let mut start = start;
            let mut wait = BACKOFF_MS;
            let outcome = loop {
                let outcome = runner.run(start.clone(), cancel.clone()).await;
                match outcome {
                    Outcome::Failed { transient: true, .. } if start.attempt < ATTEMPTS && !cancel.is_cancelled() => {
                        clock.sleep(wait).await;
                        wait = wait.saturating_mul(2);
                        start.attempt = start.attempt.saturating_add(1);
                    }
                    // Cancelled while waiting to try again: stop following it.
                    Outcome::Failed { transient: true, .. } if cancel.is_cancelled() => break Outcome::Cancelled,
                    outcome => break outcome,
                }
            };
            assets::prepare_delivery(Arc::clone(&mailbox), id, preparation).await;
            lock(&mailbox).outcomes.push((id, outcome));
        }));
        if stopped {
            // Stopped before the restart: ask the provider again.
            self.cancel(id);
        }
        Ok(())
    }

    /// The view of a restored job that ends without being followed: because it was stopped, unless the
    /// caller says otherwise.
    pub(super) fn never_followed(&mut self, entry: &Submitted, up_to: bool) -> JobView {
        let id = JobId(self.next);
        self.next = self.next.saturating_add(1);
        JobView { state: JobState::Cancelled, ..view(entry, id, up_to) }
    }

    /// Asks a restored job to stop; whether it was one.
    pub(super) fn cancel(&mut self, job: JobId) -> bool {
        self.preparation.cancel(job);
        let Some((entry, cancel)) = self.live.get_mut(&job) else { return false };
        entry.stopped = true;
        cancel.cancel();
        if let Some(view) = self.jobs.live.get_mut(&job) {
            view.cancel_requested = true;
        }
        true
    }
    /// Whether anything is followed, and the cards whose job was asked to stop.
    pub(super) fn stopped_cards(&self) -> (bool, std::collections::BTreeSet<nodecraft_types::NodeId>) {
        (!self.live.is_empty(), self.live.values().filter(|(entry, _)| entry.stopped).map(|(entry, _)| entry.node).collect())
    }
    pub(super) fn cancel_preparation(&self) {
        self.preparation.cancel_all();
    }
    pub(super) fn is_preparing(&self) -> bool {
        self.preparation.is_busy() || super::lock(&self.mailbox).deliveries.values().any(|delivery| delivery.preparing || delivery.prepared.is_some())
    }

    /// Absorbs what the restored jobs reported: records finished ones, settles every one that
    /// ended. Returns how each ended, and whether a job sent again got a handle to save.
    /// Takes in the handles resumed jobs were submitted under, and their progress reports,
    /// without recording anything; whether a handle came (the journal must be saved).
    pub(super) fn note_submitted(&mut self) -> bool {
        let mailbox = Arc::clone(&self.mailbox);
        let mut mailbox = lock(&mailbox);
        let submitted = std::mem::take(&mut mailbox.submitted);
        let handled = self.follow_handles(submitted);
        self.jobs.absorb_reports(&mut mailbox.reports);
        handled
    }
    /// Each job followed by its handle from here on, after another restart too.
    fn follow_handles(&mut self, submitted: Vec<(JobId, nodecraft_providers::JobHandle)>) -> bool {
        let mut handled = false;
        for (id, handle) in submitted {
            if let Some((entry, _)) = self.live.get_mut(&id) {
                entry.handle = handle;
                (entry.staged, entry.sent_with) = (None, None);
                handled = true;
            }
        }
        handled
    }
    pub(super) fn absorb(
        &mut self,
        session: &mut Session,
        budget: &JobBudget,
        held: &Mutex<Held>,
        made: &mut Made,
        notices: &mut Vec<RunNotice>,
        busy: &dyn Fn(CanvasId, NodeId) -> bool,
    ) -> (Vec<Ended>, bool) {
        // One critical section: a driver pushes its handle and then its outcome, so an outcome
        // taken here always comes with every handle pushed before it.
        let (outcomes, mut reports, submitted): (Vec<(JobId, Outcome)>, _, _) = {
            let mut mailbox = lock(&self.mailbox);
            // A batch's item waits while a run of its card goes on: that run records a result without
            // it, which it then completes. Until then its handle stays saved.
            let waits = |id: &JobId| self.live.get(id).is_some_and(|(entry, _)| of_batch(entry) && busy(entry.canvas, entry.node));
            let (wait, now) = std::mem::take(&mut mailbox.outcomes).into_iter().partition(|(id, _)| waits(id));
            mailbox.outcomes = wait;
            (now, std::mem::take(&mut mailbox.reports), std::mem::take(&mut mailbox.submitted))
        };
        let handled = self.follow_handles(submitted);
        self.jobs.absorb_reports(&mut reports);
        let mut ended = Vec::new();
        for (id, outcome) in outcomes {
            let Some((entry, _)) = self.live.remove(&id) else { continue };
            self.preparation.forget(id);
            let delivery = lock(&self.mailbox).deliveries.remove(&id);
            let (canvas, node) = (entry.canvas, entry.node);
            let runner = self.runner.clone();
            let mut entry = entry;
            recall_technique(session, &mut entry);
            // While a run of the card goes on, that one tells how it fares.
            let how = if busy(canvas, node) { Came::Kept } else { Came::Followed };
            let key = entry.key.clone();
            let mut tell = |generation| made.came((canvas, node), Some(&key), how, generation);
            let forget = || {
                if let Some(runner) = &runner {
                    runner.forget(id);
                }
            };
            if delivery.is_some() {
                self.jobs.arrived(id);
            }
            match (outcome, delivery) {
                (Outcome::Done, Some(delivery)) => {
                    forget();
                    let (notice, generation) = record(session, &entry, delivery, held);
                    tell(generation);
                    self.jobs.end(id, if matches!(notice, RunNotice::Recorded { .. }) { JobState::Done } else { failed(&notice) });
                    notices.push(notice);
                    ended.push(Ended::Settled);
                }
                // The provider finished and billed; only writing the charge failed.
                (Outcome::Failed { .. }, Some(mut delivery)) => {
                    if let CompletionAccounting::Failed(failure) = &mut delivery.completion.accounting {
                        let charged = match failure.retry.as_mut() {
                            Some(retry) => retry.retry(budget).map_err(|error| format!("the charge couldn't be recorded: {error:?}")),
                            None => Err(format!("the charge couldn't be recorded: {}", failure.message)),
                        };
                        if let Err(reason) = charged {
                            notices.push(RunNotice::Unaccounted { canvas, node, reason });
                        }
                    }
                    forget();
                    let (notice, generation) = record(session, &entry, delivery, held);
                    tell(generation);
                    self.jobs.end(id, if matches!(notice, RunNotice::Recorded { .. }) { JobState::Done } else { failed(&notice) });
                    notices.push(notice);
                    ended.push(Ended::Settled);
                }
                (Outcome::Failed { error, transient }, None) => {
                    let left = left(runner.as_deref(), id, transient);
                    // Its reservation is closed as unresolved, however it goes on: only then can
                    // a run of its card take the job over, or a person decide its charge.
                    forget();
                    if let Left::There { answered } = left {
                        entry.answered = entry.answered.saturating_add(u32::from(answered));
                    }
                    let kept = !matches!(left, Left::Nothing) && entry.answered < MAX_ANSWERS;
                    let reason = match left {
                        Left::Nothing => with_charge(budget, &entry, error),
                        Left::There { .. } if !kept && entry.is_paid() => format!("{error}; {GIVEN_UP}"),
                        Left::There { .. } if !kept => format!("{error}; asking for it again didn't bring its result, so NodeCraft stopped asking"),
                        Left::There { .. } => format!(
                            "couldn't get its result from the provider ({error}); run its card again to try now, or it is followed when NodeCraft next starts"
                        ),
                    };
                    tell(None);
                    self.jobs.end(id, JobState::Failed { reason: reason.clone(), cause: None });
                    notices.push(RunNotice::Failed { canvas, node, reason, unsent: false });
                    ended.push(if kept { Ended::Kept(Box::new(entry)) } else { Ended::Settled });
                }
                (Outcome::Cancelled, Some(delivery)) => {
                    forget();
                    let sent = entry.sent_key();
                    held::hold(held, super::completed_result(entry, sent, super::CANCELLED_HELD.into(), delivery.completion.completed));
                    tell(None);
                    self.jobs.end(id, JobState::Cancelled);
                    notices.push(RunNotice::Cancelled { canvas, node });
                    ended.push(Ended::Settled);
                }
                (Outcome::Cancelled, None) => {
                    let left = left(runner.as_deref(), id, false);
                    forget();
                    // Stopped before the runner took its charge over: it may still be billed.
                    super::settle_unresolved(budget, &entry);
                    tell(None);
                    self.jobs.end(id, JobState::Cancelled);
                    notices.push(RunNotice::Cancelled { canvas, node });
                    // Sent before the restart, maybe, and stopped before the provider said it has
                    // it: its card asks for it under its old key. One the provider has, and didn't
                    // confirm stopping, may still be finished and billed: its card follows it.
                    let unanswered = entry.handle.remote_id.is_empty() && entry.staged.is_some();
                    let unstopped = match left {
                        Left::There { answered } => {
                            entry.answered = entry.answered.saturating_add(u32::from(answered));
                            entry.answered < MAX_ANSWERS
                        }
                        Left::Nothing => false,
                    };
                    let kept = entry.priced && (unanswered || unstopped);
                    ended.push(if kept { Ended::Kept(Box::new(entry)) } else { Ended::Settled });
                }
                (Outcome::Done, None) => {
                    forget();
                    let reason = with_charge(budget, &entry, "the model's result went missing".to_owned());
                    tell(None);
                    self.jobs.end(id, JobState::Failed { reason: reason.clone(), cause: None });
                    notices.push(RunNotice::Failed { canvas, node, reason, unsent: false });
                    ended.push(Ended::Settled);
                }
            }
        }
        self.jobs.absorb_reports(&mut reports);
        notices.extend(self.jobs.notes.drain(..).map(|(canvas, node, reason)| RunNotice::Partial { canvas, node, reason }));
        (ended, handled)
    }
}

/// What is left at the provider of a restored job that ended here without a result.
enum Left {
    /// It may still be finished there; whether the provider answered when last asked.
    There { answered: bool },
    /// Nothing, or something that can't be used.
    Nothing,
}

/// What is left of job `id`, which ended without a result, for a passing reason if `transient`.
/// Call before the runner forgets it.
fn left(runner: Option<&ProviderRunner>, id: JobId, transient: bool) -> Left {
    match runner.and_then(|runner| runner.take_billed(id)) {
        Some(left) if transient || (left.handle.is_some() && !left.unusable) => Left::There { answered: left.answered },
        Some(_) => Left::Nothing,
        // Refused here before its provider was asked (the usage log couldn't take it, say).
        None if transient || runner.is_some_and(|runner| !runner.is_over(id)) => Left::There { answered: false },
        None => Left::Nothing,
    }
}

/// A restored job as the queue shows it: it was sent before the restart.
/// `up_to`: the entry's estimate is the most the job can cost.
fn view(entry: &Submitted, id: JobId, up_to: bool) -> JobView {
    JobView {
        provider: Some(entry.target.adapter().to_owned()),
        model: Some(entry.model.clone()),
        estimate: entry.estimate,
        priced: entry.is_paid(),
        up_to: up_to && entry.estimate.is_some(),
        charged_as: Some((entry.target.clone(), entry.key.clone())),
        sent: true,
        reported_sent: true,
        ..JobView::new(JobKey { run: RESUMED_RUN, job: id }, entry.canvas, entry.node, false)
    }
}

fn failed(notice: &RunNotice) -> JobState {
    match notice {
        RunNotice::Failed { reason, .. } => JobState::Failed { reason: reason.clone(), cause: None },
        _ => JobState::Done,
    }
}

/// Whether `entry` made one item of a batch.
fn of_batch(entry: &Submitted) -> bool {
    entry.recipe.as_ref().is_some_and(|recipe| recipe.item.is_some())
}

/// The step `entry` was sent for, and its model's id in the catalog. The journal has the card on the canvas,
/// also for a step inside a technique, and the provider's own name of the model; the usage log has both
/// from before a paid job is sent.
fn sent_for(log: &UsageLog, entry: &Submitted) -> (NodeId, String) {
    let key = entry.sent_key();
    if let Some(charge) = log.charge_target(&entry.target, &key) {
        return (charge.node, charge.model.clone());
    }
    let is = |job: &&UnpricedJob| job.idempotency_key == key && (&*job.provider, job.instance) == (entry.target.adapter(), entry.target.instance());
    log.unpriced().find(is).map_or_else(|| (entry.node, entry.model.clone()), |job| (job.node, job.model.clone()))
}

/// Notes on `entry` that it is of a card inside a technique, where an earlier NodeCraft saved it without
/// saying so: its recipe tells, or else the card it is for, while its project is open. Of one that can't be
/// told nothing is noted. Its result then waits for a person, as a plain card's does, whose next run would
/// buy it again.
fn recall_technique(session: &Session, entry: &mut Submitted) {
    if entry.technique.is_some() {
        return;
    }
    let is = match &entry.recipe {
        Some(recipe) => recipe.technique == Some(true),
        None => {
            let document = session.document();
            let card = document.canvases().get(&entry.canvas).and_then(|canvas| canvas.nodes().get(&entry.node));
            document.id() == entry.project && card.is_some_and(|card| card.kind == nodecraft_nodes::technique::ID)
        }
    };
    let item = entry.recipe.as_ref().and_then(|recipe| recipe.item.as_ref()).map(|item| item.index);
    entry.technique = is.then_some(InTechnique { item });
}

/// Records a restored job's result on its card, when its step can be assembled from it alone and
/// the card is still there. A result that can't be recorded, its project's included when that
/// isn't open, is held (#369); a held result is retried or placed only once its project is open.
fn record(session: &mut Session, entry: &Submitted, delivery: assets::Delivery, held: &Mutex<Held>) -> (RunNotice, Option<GenerationId>) {
    let assets::Delivery { completion: mut delivery, prepared, .. } = delivery;
    let (canvas, node) = (entry.canvas, entry.node);
    let cut_short = delivery.completed.cut_short.is_some();
    let outcome = match &entry.recipe {
        _ if session.document().id() != entry.project => Err("it finished after a restart while its project was closed, so it wasn't recorded".into()),
        _ if delivery.completed.cut_short.is_some() => Err(delivery.completed.cut_short.take().unwrap_or_default()),
        Some(recipe) => record_prepared(session, (canvas, node), &entry.routes, recipe, &[entry.sent_key()], &delivery.completed, prepared, false)
            .map_err(|reason| if of_batch(entry) { format!("it finished after a restart, but {reason}") } else { reason }),
        None => Err("it finished after a restart, but its step needs other jobs' results too, so it wasn't recorded".into()),
    };
    // Its result may have been saved just before NodeCraft stopped, and held at launch: recorded
    // now, or held already, it isn't kept twice.
    let sent = entry.sent_key();
    let note = held_note(false, entry.is_paid());
    match outcome {
        Ok(generation) => {
            let mut held = lock(held);
            held.recorded(entry.target.adapter(), &sent);
            if let Some(recipe) = &entry.recipe {
                held.recorded_with(entry.project, canvas, recipe);
            }
            (RunNotice::Recorded { canvas, node }, Some(generation))
        }
        Err(reason) if lock(held).holds(entry.target.adapter(), &sent) => {
            (RunNotice::Failed { canvas, node, reason: format!("{reason}; {note}"), unsent: false }, None)
        }
        Err(reason) => {
            let mut result = super::completed_result(entry.clone(), sent, reason.clone(), delivery.completed);
            if cut_short {
                result.mark_cut_short();
            }
            held::hold(held, result);
            (RunNotice::Failed { canvas, node, reason: format!("{reason}; {note}"), unsent: false }, None)
        }
    }
}

/// Records `completed` as the whole result of the single-job step `recipe` describes, on
/// `node` on `canvas`: converted by `routes`, its assets imported, assembled and recorded with
/// `run.record`. Returns the result. One a person `asked` for by hand is shown whatever is on the card.
#[allow(clippy::too_many_arguments)]
pub(super) fn record_prepared(
    session: &mut Session,
    (canvas, node): (CanvasId, NodeId),
    routes: &[GenerateOutput],
    recipe: &ResumeRecipe,
    sent: &[String],
    completed: &Completed,
    prepared: Option<Result<assets::Prepared, String>>,
    asked: bool,
) -> Result<GenerationId, String> {
    if recipe.item.is_some() {
        let usage = &completed.usage;
        let outputs = u32::try_from(completed.outputs.len()).map_err(|_| "it has too many outputs")?;
        let item = HeldItem { recipe: recipe.clone(), outputs, billable_units: usage.billable_units, execution_ms: usage.execution_ms };
        return super::land::record_items(session, (canvas, node), routes, &[item], sent, completed, prepared);
    }
    let card = crate::variation_cmds::card_id(recipe.generation);
    let on = session.document().canvases().get(&canvas);
    let made = |on: Option<&Canvas>, id: NodeId, result: GenerationId| {
        on.and_then(|on| on.nodes().get(&id)).is_some_and(|node| node.history.iter().any(|made| made.id == result))
    };
    let has = |id: NodeId| made(on, id, recipe.generation);
    // Recorded before NodeCraft stopped, and saved until after it.
    if has(node) || has(card) {
        return Ok(recipe.generation);
    }
    let outputs = assets::ready(routes, completed, prepared)?.adopt(session)?;
    let generation = recipe.assemble(outputs, sent, completed.usage.billable_units, completed.usage.execution_ms)?;
    // A variation that isn't the last goes on its own card on a canvas that lays them out so (#808).
    let on = session.document().canvases().get(&canvas);
    let as_cards = on.is_some_and(Canvas::variation_cards);
    let entry = match as_cards && !recipe.later.is_empty() {
        true => json!({"node": node, "generation": generation, "card": card}),
        // Before a later one it isn't shown either.
        false if !asked && !recipe.later.iter().any(|later| made(on, node, *later)) && super::beside(session, canvas, node, &generation) => {
            json!({"node": node, "generation": generation, "keep": true})
        }
        false => json!({"node": node, "generation": generation, "later": recipe.later}),
    };
    let params = json!({"canvas": canvas, "results": [entry]});
    session.dispatch("run.record", &params).map(|_| recipe.generation).map_err(|error| format!("the result could not be saved: {}", error.message))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> Submitted {
        serde_json::from_value(json!({
            "project": nodecraft_types::ProjectId::from_bytes([1; 16]), "canvas": CanvasId::from_bytes([2; 16]), "node": NodeId::from_bytes([3; 16]),
            "target": {"adapter": "mock"}, "key": "staged-key", "generation": 0,
            "handle": {"remote_id": ""}, "model": "m", "routes": []
        }))
        .unwrap()
    }
    fn budget() -> JobBudget {
        JobBudget { log: Arc::default(), budgets: Arc::default(), session: "resume367".into(), wall_clock_ms: Arc::new(|| 0) }
    }
    /// A driver pushes its job's handle, then its final outcome (#367 review). The pump takes
    /// both in one critical section, so the interleavings left are "both before" (the kept job
    /// carries the handle, and is followed by it next launch rather than sent again under its
    /// staged key) and "both after" (nothing ends this pump, and the next takes both).
    #[test]
    fn a_handle_pushed_before_a_kept_outcome_goes_with_it() {
        let mut session = Session::new(nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([1; 16]), "Resume").unwrap()).unwrap();
        let held = Mutex::new(Held::default());
        let push = |resumes: &Resumes| {
            let mut mailbox = lock(&resumes.mailbox);
            mailbox.submitted.push((JobId(1), nodecraft_providers::JobHandle { remote_id: "sent-once".into(), data: serde_json::Value::Null }));
            mailbox.outcomes.push((JobId(1), Outcome::Failed { error: "unreachable".into(), transient: true }));
        };
        for before in [true, false] {
            let mut resumes = Resumes::default();
            resumes.live.insert(JobId(1), (entry(), CancelToken::default()));
            let mut notices = Vec::new();
            if !before {
                let (ended, handled) = resumes.absorb(&mut session, &budget(), &held, &mut Made::default(), &mut notices, &|_, _| false);
                assert!(ended.is_empty() && !handled, "nothing came yet");
            }
            push(&resumes);
            let (ended, handled) = resumes.absorb(&mut session, &budget(), &held, &mut Made::default(), &mut notices, &|_, _| false);
            assert!(handled, "the handle was taken in");
            let [Ended::Kept(kept)] = ended.as_slice() else { panic!("the job is kept for the next launch") };
            assert_eq!(kept.handle.remote_id, "sent-once", "followed by its handle, never sent again");
            assert!(kept.staged.is_none());
        }
    }
}
