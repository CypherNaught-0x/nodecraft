//! The run host's jobs as commands (#167): what the queue panel shows, for agents too.
//!
//! - `run.jobs` (read-only): the host's jobs as of its last frame, newest last, at most
//!   [`MAX_LISTED`]: each one's state, queue position and progress where the provider says, and
//!   whether it was or may have been charged ([`JobView::billed`]).
//! - `run.cancel {run, job, accept_loss?}`: asks the host to stop a job that hasn't ended, as the
//!   queue panel's cancel does. A job not yet sent is never sent. A job already sent
//!   that costs something is asked to stop at its provider only with `accept_loss: true`: that is no
//!   refund, it may still be billed and its result lost, and a provider that refuses or can't cancel is followed to its
//!   end and says so in `run.jobs`. The host carries it out on its next
//!   frame; nothing opens a dialog.
//! - `run.cancel_all {accept_loss, canvas?, node?}`: the same for everything still to do, or for one
//!   card. What is stopped stays stopped for the run: no later step of a stopped card is sent, nor
//!   any card that waits on it, whether or not the provider stops the job that is out; cards that
//!   don't wait on it carry on. The whole of it is refused, naming how many were already sent,
//!   unless their loss is accepted. A run accepted since the host's last frame has no jobs yet:
//!   cancelling everything drops it unsent; cancelling one card stops the card in it before
//!   anything is sent.
//!
//! None spends money. Host contract: provide [`JOBS_SERVICE`] (the desktop's
//! [`crate::run_host::RunHost::register`] does).

use crate::commands::{CommandSpec, Context, Effect, params};
use crate::ownership_cmds::money;
use crate::run_jobs::{Billed, JobKey, JobState, JobView};
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

/// The host service that lists and cancels jobs.
pub const JOBS_SERVICE: &str = "run.jobs_host";
/// Most jobs `run.jobs` lists, newest kept.
pub const MAX_LISTED: usize = 256;
/// Most cancels waiting for the host's next frame.
const MAX_PENDING_CANCELS: usize = 64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListParams {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelParams {
    run: u64,
    job: u64,
    /// Required to cancel a job already sent: its result may be billed and lost.
    #[serde(default)]
    accept_loss: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelAllParams {
    /// Whether jobs already sent may be billed and lost. Asked for every time, so that nobody
    /// stops a paid batch without having said so.
    accept_loss: bool,
    /// Only the jobs of this card, which `canvas` holds.
    #[serde(default)]
    canvas: Option<CanvasId>,
    #[serde(default)]
    node: Option<NodeId>,
}

/// Which jobs a cancel of many is for: one card's, or every one.
pub(crate) type Scope = Option<(CanvasId, NodeId)>;

impl CancelAllParams {
    fn scope(&self) -> Result<Scope, Error> {
        match (self.canvas, self.node) {
            (Some(canvas), Some(node)) => Ok(Some((canvas, node))),
            (None, None) => Ok(None),
            _ => Err(Error::new(ErrorKind::InvalidInput, "give both `canvas` and `node` to cancel one card's jobs, or neither for every job")),
        }
    }
}

fn host(c: &Context<'_>) -> Result<(), Error> {
    if c.services.contains(JOBS_SERVICE) { Ok(()) } else { Err(Error::new(ErrorKind::Unsupported, "this host runs no jobs")) }
}

fn enabled_list(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    params::<ListParams>(value)?;
    host(c)
}

fn run_list(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    enabled_list(c, value)?;
    Ok(Effect::Service { capability: JOBS_SERVICE, request: json!({"op": "list"}) })
}

fn enabled_cancel(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    params::<CancelParams>(value)?;
    host(c)
}

fn run_cancel(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let p = params::<CancelParams>(value)?;
    host(c)?;
    Ok(Effect::Service { capability: JOBS_SERVICE, request: json!({"op": "cancel", "run": p.run, "job": p.job, "accept_loss": p.accept_loss}) })
}

fn enabled_cancel_all(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    params::<CancelAllParams>(value)?.scope()?;
    host(c)
}

fn run_cancel_all(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let p = params::<CancelAllParams>(value)?;
    let scope = p.scope()?;
    host(c)?;
    let mut request = json!({"op": "cancel_all", "accept_loss": p.accept_loss});
    if let (Some((canvas, node)), Some(fields)) = (scope, request.as_object_mut()) {
        fields.insert("canvas".into(), json!(canvas));
        fields.insert("node".into(), json!(node));
    }
    Ok(Effect::Service { capability: JOBS_SERVICE, request })
}

/// The jobs as the host last published them, and the cancels asked since.
#[derive(Default)]
pub(crate) struct Board {
    jobs: Vec<JobView>,
    /// Every job that hasn't ended and isn't stopping yet, listed or not.
    live: Vec<Live>,
    runs: Vec<Order>,
    pub(crate) cancels: Vec<JobKey>,
    /// Cancels of many jobs at once, carried out like the single ones.
    pub(crate) cancel_all: Vec<Scope>,
    /// Accepted runs a cancel of everything dropped before the host started them.
    pub(crate) dropped: usize,
}

/// A job a cancel may stop.
struct Live {
    card: (CanvasId, NodeId),
    /// It may be billed: it costs something and was sent, now or by an earlier run.
    billable: bool,
    /// It still has a request to send, so it is stopped with a card before it too.
    to_send: bool,
}

/// What one started run still has to do, card by card.
pub(crate) struct Order {
    pub canvas: CanvasId,
    /// The cards that come right after each card.
    pub after: Arc<BTreeMap<NodeId, BTreeSet<NodeId>>>,
    /// Cards that have no job yet: they wait for another card.
    pub waiting: BTreeSet<NodeId>,
    /// Its jobs that still have a request to send, whatever was sent for them before.
    pub to_send: BTreeSet<JobKey>,
}

impl Order {
    /// `card` and every card that waits on it, however far down.
    fn from(&self, card: NodeId) -> BTreeSet<NodeId> {
        let mut cards = BTreeSet::new();
        let mut queue = vec![card];
        while let Some(card) = queue.pop() {
            if cards.insert(card) {
                queue.extend(self.after.get(&card).into_iter().flatten());
            }
        }
        cards
    }
}

/// The runs accepted since the host's last frame, which have no jobs yet.
pub(crate) trait Accepted {
    /// Stops a card in each of them that has it, before anything is sent; returns in how many.
    fn stop_card(&self, canvas: CanvasId, node: NodeId) -> usize;
    /// Drops them all, unsent; returns how many.
    fn drop_all(&self) -> usize;
}

impl Board {
    /// Replaces the listed jobs with `jobs`, at most [`MAX_LISTED`]. Past that, the oldest
    /// ended jobs go first, so every live job stays listed and cancellable. `parked` are the cards
    /// of jobs sent before a restart that aren't followed yet, and whether each may be billed; they
    /// aren't listed, but a cancel covers them. `runs` are the runs that have started.
    pub(crate) fn publish(&mut self, mut jobs: Vec<JobView>, parked: Vec<((CanvasId, NodeId), bool)>, runs: Vec<Order>) {
        let live = jobs.iter().filter(|v| !v.state.is_final() && !v.cancel_requested);
        let to_send = |key: &JobKey| runs.iter().any(|run| run.to_send.contains(key));
        self.live = live.map(|v| Live { card: (v.canvas, v.node), billable: v.may_still_be_billed(), to_send: to_send(&v.key) }).collect();
        self.live.extend(parked.into_iter().map(|(card, billable)| Live { card, billable, to_send: false }));
        self.runs = runs;
        let mut extra = jobs.len().saturating_sub(MAX_LISTED);
        if extra > 0 {
            jobs.retain(|v| {
                let drop = extra > 0 && v.state.is_final();
                extra = extra.saturating_sub(usize::from(drop));
                !drop
            });
            // More live jobs than fit: the newest are kept.
            let more = jobs.len().saturating_sub(MAX_LISTED);
            jobs.drain(..more);
        }
        self.jobs = jobs;
    }

    /// What stopping `card` keeps from being sent besides its own jobs: how many cards that have
    /// none yet, and the cards waiting on it.
    fn behind(&self, (canvas, node): (CanvasId, NodeId)) -> (usize, BTreeSet<NodeId>) {
        let live = self.jobs.iter().any(|v| (v.canvas, v.node) == (canvas, node) && !v.state.is_final());
        let mut waiting = 0usize;
        let mut after = BTreeSet::new();
        for run in self.runs.iter().filter(|run| run.canvas == canvas && (live || run.waiting.contains(&node))) {
            let cards = run.from(node);
            waiting = waiting.saturating_add(cards.intersection(&run.waiting).count());
            after.extend(cards);
        }
        after.remove(&node);
        (waiting, after)
    }

    fn serve(&mut self, request: &Value, accepted: &dyn Accepted) -> Result<Value, Error> {
        match request.get("op").and_then(Value::as_str) {
            Some("list") => Ok(json!({"jobs": self.jobs.iter().map(view).collect::<Vec<_>>(), "max": MAX_LISTED})),
            Some("cancel") => {
                let number =
                    |name: &str| request.get(name).and_then(Value::as_u64).ok_or_else(|| Error::new(ErrorKind::InvalidInput, "run and job are numbers"));
                let key = JobKey { run: number("run")?, job: nodecraft_exec::scheduler::JobId(number("job")?) };
                let job = self.jobs.iter().find(|v| v.key == key).ok_or_else(|| Error::new(ErrorKind::NotFound, "no such job; list them with run.jobs"))?;
                if job.state.is_final() {
                    return Err(Error::new(ErrorKind::Conflict, "this job has already ended"));
                }
                let billable = job.may_still_be_billed();
                if billable && request.get("accept_loss").and_then(Value::as_bool) != Some(true) {
                    return Err(Error::new(
                        ErrorKind::InvalidInput,
                        "this job was already sent: cancelling it may lose a result that is billed anyway, and getting it again means paying again. Pass accept_loss: true to cancel it",
                    ));
                }
                if !self.cancels.contains(&key) {
                    if self.cancels.len() >= MAX_PENDING_CANCELS {
                        return Err(Error::new(ErrorKind::Busy, "too many cancels are waiting; try again in a moment"));
                    }
                    self.cancels.push(key);
                }
                // A sent job may already be billed: a cancel only asks the provider to stop.
                Ok(json!({"run": key.run, "job": key.job.0, "cancelling": true, "may_be_billed": billable}))
            }
            Some("cancel_all") => {
                let id = |name: &str| request.get(name).filter(|v| !v.is_null()).cloned();
                let malformed = |_| Error::new(ErrorKind::InvalidInput, "malformed jobs request");
                let scope: Scope = match (id("canvas"), id("node")) {
                    (Some(canvas), Some(node)) => Some((serde_json::from_value(canvas).map_err(malformed)?, serde_json::from_value(node).map_err(malformed)?)),
                    _ => None,
                };
                let (waiting, after) = match scope {
                    Some(card) => self.behind(card),
                    None => (self.runs.iter().map(|run| run.waiting.len()).fold(0, usize::saturating_add), BTreeSet::new()),
                };
                let mut live = 0u64;
                let mut billable = 0u64;
                // A card behind the stopped one may have a job in the queue, not sent yet.
                let covered =
                    |job: &&Live| scope.is_none_or(|scope| scope == job.card || (scope.0 == job.card.0 && job.to_send && after.contains(&job.card.1)));
                for job in self.live.iter().filter(covered) {
                    live = live.saturating_add(1);
                    billable = billable.saturating_add(u64::from(job.billable));
                }
                if billable > 0 && request.get("accept_loss").and_then(Value::as_bool) != Some(true) {
                    return Err(Error::new(
                        ErrorKind::InvalidInput,
                        format!(
                            "{billable} of these {live} jobs were already sent: cancelling them may lose results that are billed anyway, and getting them again means paying again. Pass accept_loss: true to cancel all of them"
                        ),
                    ));
                }
                if !self.cancel_all.contains(&scope) {
                    if self.cancel_all.len() >= MAX_PENDING_CANCELS {
                        return Err(Error::new(ErrorKind::Busy, "too many cancels are waiting; try again in a moment"));
                    }
                    self.cancel_all.push(scope);
                }
                let not_started = match scope {
                    Some((canvas, node)) => accepted.stop_card(canvas, node),
                    None => {
                        let dropped = accepted.drop_all();
                        self.dropped = self.dropped.saturating_add(dropped);
                        dropped
                    }
                };
                Ok(json!({"cancelling": live, "may_be_billed": billable, "waiting": waiting, "not_started": not_started}))
            }
            _ => Err(Error::new(ErrorKind::InvalidInput, "unknown jobs request")),
        }
    }
}

pub(crate) fn register(board: &Arc<Mutex<Board>>, accepted: impl Accepted + 'static, services: &mut crate::commands::Services) -> Result<(), Error> {
    let board = Arc::clone(board);
    services.register(JOBS_SERVICE, move |request| board.lock().unwrap_or_else(PoisonError::into_inner).serve(request, &accepted))
}

fn view(v: &JobView) -> Value {
    let (state, waiting, position, fraction, reason) = match &v.state {
        JobState::Queued => ("queued", false, None, None, None),
        JobState::Running { waiting, position, fraction, .. } => {
            ("running", *waiting && v.provider.is_some(), *position, fraction.filter(|f| f.is_finite()), None)
        }
        JobState::Retrying { reason, .. } => ("retrying", false, None, None, Some(reason.clone())),
        JobState::Done => ("done", false, None, None, None),
        JobState::Failed { reason, .. } => ("failed", false, None, None, Some(reason.clone())),
        JobState::Cancelled => ("cancelled", false, None, None, None),
    };
    json!({
        "run": v.key.run,
        "job": v.key.job.0,
        "canvas": v.canvas,
        "node": v.node,
        "provider": v.provider,
        "model": v.model,
        "estimate": v.estimate,
        "up_to": v.up_to,
        "charge": v.charge.map(|charge| json!({
            "settled": charge.settled.map(money),
            "reported": charge.reported,
            "unresolved": charge.unresolved.map(money),
            "released": charge.released,
            "moved": charge.moved,
        })),
        "state": state,
        "waiting_at_provider": waiting,
        "waiting_for_another_run": v.behind_run,
        "position": position,
        "fraction": fraction,
        "elapsed_ms": v.timing.elapsed_ms,
        "typical_ms": v.timing.typical_ms,
        "reason": reason,
        "detail": v.detail,
        "status": v.status(),
        "sent": v.sent,
        "skipped": v.skipped,
        "paid_before": v.paid_before,
        "cancel_requested": v.cancel_requested,
        "cancel_refused": v.cancel_refused,
        "note": v.note,
        "may_be_billed": v.billed() != Billed::No,
        "may_have_been_charged": v.may_have_been_charged(),
    })
}

fn list_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": [], "properties": {}})
}

fn cancel_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": ["run", "job"],
        "properties": {"run": {"type": "integer", "minimum": 0}, "job": {"type": "integer", "minimum": 0}, "accept_loss": {"type": "boolean"}}})
}

fn cancel_all_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": ["accept_loss"],
        "properties": {"accept_loss": {"type": "boolean"}, "canvas": {"type": "string", "format": "uuid"}, "node": {"type": "string", "format": "uuid"}},
        "dependentRequired": {"canvas": ["node"], "node": ["canvas"]}})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "run.jobs",
            label: "List run jobs",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: list_schema,
            params_doc: "{} -> {jobs: [{run, job, canvas, node, provider, model, estimate, up_to, charge, state: queued|running|retrying|done|failed|cancelled, waiting_at_provider, waiting_for_another_run, position, fraction, elapsed_ms, typical_ms, reason, detail, status, sent, skipped, paid_before, cancel_requested, cancel_refused, note, may_be_billed, may_have_been_charged}], max}. The host's jobs as of its last frame, newest last, at most `max` (ended jobs are dropped first, so live ones stay listed); `up_to`: `estimate` is the most the job can cost, and it may cost less. `charge`: what the usage log has for an ended job, else null: {settled, reported (`settled` is what the provider said or a person confirmed, else an estimate), unresolved (may have been billed besides), released (a person found it was never billed), moved (a newer job has its charge)}. `waiting_for_another_run`: queued because other runs have all the jobs its provider or server takes at once. `position` and `fraction` only where the provider says. `elapsed_ms`: how long it has been working, without time in a queue (null while it isn't running, or was followed after a restart). `typical_ms`: how long this model usually takes, from past runs here or else the catalog's hint (null when unknown). `detail`: what the tool a failed local job ran said, in a few lines (else null). `sent` false proves nothing reached the provider. `skipped`: a card that never got a job, because it or a card it waits on was stopped. `paid_before`: nothing was sent or charged for it, because it uses a held result that an earlier run paid for. `note`: what a finished job left behind (files too large to fetch) and where, else null. `may_be_billed`: it was charged, or may be: it costs something, reached the provider and wasn't proven refused, finished or not, and nobody found that it was never billed; count these when tallying spend. Free work never is. `may_have_been_charged`: the same of a job that ended without a kept result (failed or cancelled), so running it again may pay twice; false for one that was refused outright, although `may_be_billed` stays true until its provider proves that or a person settles its charge. Read-only.",
            enabled: enabled_list,
            run: run_list,
        },
        CommandSpec {
            id: "run.cancel",
            label: "Cancel a run job",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: cancel_schema,
            params_doc: "{run, job (from run.jobs), accept_loss?: bool} -> {run, job, cancelling: true, may_be_billed}. Asks the host to stop a job that hasn't ended, on its next frame. A job not yet sent is never sent and needs nothing more. A sent one that costs something is refused unless `accept_loss` is true: it is asked to stop at its provider, which is no refund, it may still be billed and its result lost, and getting it again means paying again; a provider that refuses, can't cancel or doesn't answer is followed to its end (`cancel_refused` in run.jobs). One that took the cancel may need a while to stop: until then the job stays `running` with `cancel_requested`, and its `status` says so. Ended jobs are refused. Never spends money or opens a dialog.",
            enabled: enabled_cancel,
            run: run_cancel,
        },
        CommandSpec {
            id: "run.cancel_all",
            label: "Cancel all run jobs",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: cancel_all_schema,
            params_doc: "{accept_loss: bool, canvas?: CanvasId, node?: NodeId} -> {cancelling: count, may_be_billed: count, waiting: count, not_started: count}. Asks the host to stop everything still to do, or with `canvas` and `node` one card, on its next frame. A stopped card stays stopped for that run: its jobs not yet sent, its later steps, items and variations, and every card that waits on it are never sent, even when the provider finishes the job it already has; cards that don't wait on it carry on, and results already made are kept. When some jobs that cost something were already sent all of it is refused unless `accept_loss` is true: they are asked to stop at their provider, which is no refund, and `may_be_billed` counts them. Free work, such as on a ComfyUI of one's own, isn't counted and needs no acceptance. A provider that refuses is followed to its end (`cancel_refused` in run.jobs). `waiting` counts the cards that had no job yet and won't get one; run.jobs lists them as `skipped`. A run accepted since the last frame has no jobs yet: without a card it is dropped, never sent; with one, the card is stopped in it before anything is sent; `not_started` counts those runs. Running a stopped card again works as usual. Never spends money or opens a dialog.",
            enabled: enabled_cancel_all,
            run: run_cancel_all,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;
    use nodecraft_exec::scheduler::JobId;
    use nodecraft_types::ProjectId;

    /// Accepted runs that haven't started, by canvas, and the cards stopped in them.
    #[derive(Default)]
    struct Waiting(Mutex<Vec<CanvasId>>, Mutex<Vec<NodeId>>);

    impl Accepted for Waiting {
        fn stop_card(&self, canvas: CanvasId, node: NodeId) -> usize {
            self.1.lock().unwrap().push(node);
            self.0.lock().unwrap().iter().filter(|on| **on == canvas).count()
        }

        fn drop_all(&self) -> usize {
            std::mem::take(&mut *self.0.lock().unwrap()).len()
        }
    }

    fn job(n: u64, state: JobState, sent: bool) -> JobView {
        JobView {
            key: JobKey { run: 1, job: JobId(n) },
            canvas: CanvasId::from_bytes([1; 16]),
            node: NodeId::from_bytes([2; 16]),
            provider: Some("mock".into()),
            model: Some("mock-style".into()),
            estimate: None,
            priced: true,
            up_to: false,
            state,
            behind_run: false,
            lane: None,
            sent,
            cancel_requested: false,
            cancel_refused: false,
            stopping: false,
            skipped: false,
            note: None,
            reported_sent: sent,
            partial: None,
            partial_attempt: 0,
            unrefused_attempt: false,
            preview: None,
            picture: None,
            made: None,
            detail: None,
            timing: Default::default(),
            charge: None,
            arrived: false,
            paid_before: false,
            charged_as: None,
        }
    }

    #[test]
    fn an_ended_jobs_charge_is_given_beside_its_estimate() {
        use crate::run_jobs::JobCharge;
        let usd = |micros| nodecraft_types::Money::new(nodecraft_types::Currency::USD, micros);
        let charge = JobCharge { settled: Some(usd(350_000)), reported: true, ..JobCharge::default() };
        let mut ended = JobView { estimate: Some(usd(500_000)), charge: Some(charge), ..job(1, JobState::Done, true) };
        let listed = view(&ended);
        assert_eq!(listed["charge"]["settled"], json!({"currency": "USD", "micros": 350_000, "text": "0.35 USD"}));
        assert_eq!((&listed["charge"]["reported"], &listed["charge"]["unresolved"]), (&json!(true), &Value::Null));
        ended.charge = None;
        assert_eq!(view(&ended)["charge"], Value::Null);
    }

    fn running() -> JobState {
        JobState::Running { attempt: 1, waiting: false, position: None, fraction: Some(0.5), message: None, reconnecting: false }
    }

    fn cancel(board: &mut Board, n: u64, accept_loss: bool) -> Result<Value, Error> {
        board.serve(&json!({"op": "cancel", "run": 1, "job": n, "accept_loss": accept_loss}), &Waiting::default())
    }

    #[test]
    fn a_host_without_jobs_refuses_both_commands() {
        let project = nodecraft_graph::Project::new(ProjectId::from_bytes([3; 16]), "P").unwrap();
        let mut s = Session::new(project).unwrap();
        for (id, params) in [("run.jobs", json!({})), ("run.cancel", json!({"run": 1, "job": 1})), ("run.cancel_all", json!({"accept_loss": true}))] {
            let error = s.dispatch(id, &params).unwrap_err();
            assert_eq!((error.kind, error.message.as_str()), (ErrorKind::Unsupported, "this host runs no jobs"), "{id}");
        }
        for bad in
            [json!({"run": -1, "job": 1}), json!({"run": 1}), json!({"run": 1, "job": 1, "extra": true}), json!({"run": 1, "job": 1, "accept_loss": "yes"})]
        {
            assert_eq!(s.dispatch("run.cancel", &bad).unwrap_err().kind, ErrorKind::InvalidInput, "{bad}");
        }
        let canvas = CanvasId::from_bytes([1; 16]);
        for bad in [json!({}), json!({"accept_loss": 1}), json!({"accept_loss": true, "canvas": canvas}), json!({"accept_loss": true, "all": true})] {
            assert_eq!(s.dispatch("run.cancel_all", &bad).unwrap_err().kind, ErrorKind::InvalidInput, "{bad}");
        }
        assert_eq!(s.dispatch("run.jobs", &json!({"x": 1})).unwrap_err().kind, ErrorKind::InvalidInput);
    }

    fn publish(board: &mut Board, jobs: Vec<JobView>) {
        board.publish(jobs, Vec::new(), Vec::new());
    }

    #[test]
    fn a_sent_job_is_cancelled_only_when_its_loss_is_accepted() {
        let mut board = Board::default();
        publish(&mut board, vec![job(1, JobState::Queued, false), job(2, running(), true), job(3, JobState::Done, true)]);
        // Not yet sent: nothing can be lost.
        assert_eq!(cancel(&mut board, 1, false).unwrap()["may_be_billed"], false);
        let refused = cancel(&mut board, 2, false).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::InvalidInput);
        assert!(refused.message.contains("billed") && refused.message.contains("paying again") && refused.message.contains("accept_loss"), "{refused:?}");
        assert_eq!(board.cancels, [JobKey { run: 1, job: JobId(1) }], "the refused cancel isn't queued");
        assert_eq!(cancel(&mut board, 2, true).unwrap()["may_be_billed"], true);
        assert_eq!(cancel(&mut board, 2, true).unwrap()["cancelling"], true, "asking twice queues it once");
        assert_eq!(board.cancels.len(), 2);
        assert_eq!(cancel(&mut board, 3, true).unwrap_err().kind, ErrorKind::Conflict, "an ended job");
        assert_eq!(cancel(&mut board, 9, true).unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(board.serve(&json!({"op": "cancel", "run": "1", "job": 1}), &Waiting::default()).unwrap_err().kind, ErrorKind::InvalidInput);
        assert_eq!(board.serve(&json!({"op": "forget"}), &Waiting::default()).unwrap_err().kind, ErrorKind::InvalidInput, "an unknown request");
        assert_eq!(board.serve(&json!({}), &Waiting::default()).unwrap_err().kind, ErrorKind::InvalidInput);
    }

    #[test]
    fn cancelling_all_counts_what_may_be_billed_and_needs_that_accepted() {
        let mut board = Board::default();
        let other = NodeId::from_bytes([7; 16]);
        let stopping = JobView { cancel_requested: true, ..job(6, running(), true) };
        publish(
            &mut board,
            vec![
                job(1, JobState::Queued, false),
                job(2, running(), true),
                job(3, JobState::Done, true),
                JobView { node: other, ..job(4, JobState::Queued, false) },
                stopping,
            ],
        );
        let ask = |board: &mut Board, extra: Value| {
            let mut request = json!({"op": "cancel_all"});
            request.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            board.serve(&request, &Waiting::default())
        };
        let refused = ask(&mut board, json!({"accept_loss": false})).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::InvalidInput);
        assert!(refused.message.contains("1 of these 3 jobs") && refused.message.contains("accept_loss"), "{refused:?}");
        assert!(board.cancel_all.is_empty(), "a refused cancel stops nothing");
        // One card whose job was never sent has nothing to lose.
        let canvas = CanvasId::from_bytes([1; 16]);
        assert_eq!(
            ask(&mut board, json!({"accept_loss": false, "canvas": canvas, "node": other})).unwrap(),
            json!({"cancelling": 1, "may_be_billed": 0, "waiting": 0, "not_started": 0})
        );
        assert_eq!(ask(&mut board, json!({"accept_loss": true})).unwrap(), json!({"cancelling": 3, "may_be_billed": 1, "waiting": 0, "not_started": 0}));
        ask(&mut board, json!({"accept_loss": true})).unwrap();
        assert_eq!(board.cancel_all, [Some((canvas, other)), None], "asking twice queues it once");
        assert!(ask(&mut board, json!({"accept_loss": true, "canvas": 4, "node": other})).is_err());
    }

    /// Work that costs nothing is stopped without a word about money, before a restart or after it.
    #[test]
    fn cancelling_free_work_needs_no_loss_accepted() {
        let mut board = Board::default();
        let free = |n| JobView { priced: false, ..job(n, running(), true) };
        let canvas = CanvasId::from_bytes([1; 16]);
        let jobs = vec![free(1), free(2)];
        board.publish(jobs.clone(), vec![((canvas, NodeId::from_bytes([9; 16])), false)], Vec::new());
        let listed = board.serve(&json!({"op": "list"}), &Waiting::default()).unwrap();
        assert!(listed["jobs"].as_array().unwrap().iter().all(|job| job["sent"] == true && job["may_be_billed"] == false), "{listed}");
        assert_eq!(cancel(&mut board, 1, false).unwrap()["may_be_billed"], false);
        let all = json!({"op": "cancel_all", "accept_loss": false});
        assert_eq!(board.serve(&all, &Waiting::default()).unwrap(), json!({"cancelling": 3, "may_be_billed": 0, "waiting": 0, "not_started": 0}));
        // One that costs something beside them still needs it.
        publish(&mut board, vec![free(1), job(2, running(), true)]);
        let refused = board.serve(&all, &Waiting::default()).unwrap_err();
        assert!(refused.message.contains("1 of these 2 jobs"), "{refused:?}");
    }

    /// A run the host hasn't started has no jobs to count, but what is stopped in it stays unsent.
    #[test]
    fn cancelling_covers_runs_that_were_accepted_but_not_started() {
        let mut board = Board::default();
        publish(&mut board, vec![job(1, running(), true)]);
        let (canvas, elsewhere, node) = (CanvasId::from_bytes([1; 16]), CanvasId::from_bytes([3; 16]), NodeId::from_bytes([2; 16]));
        let waiting = Waiting(Mutex::new(vec![canvas, canvas]), Mutex::default());
        let card = |canvas: CanvasId, accept: bool| json!({"op": "cancel_all", "accept_loss": accept, "canvas": canvas, "node": node});
        assert!(board.serve(&card(canvas, false), &waiting).is_err());
        assert!(waiting.1.lock().unwrap().is_empty(), "a refused cancel stops nothing");
        let reply = board.serve(&card(canvas, true), &waiting).unwrap();
        assert_eq!(reply, json!({"cancelling": 1, "may_be_billed": 1, "waiting": 0, "not_started": 2}));
        assert_eq!(*waiting.1.lock().unwrap(), [node], "stopped in them too");
        assert_eq!(board.serve(&card(elsewhere, true), &waiting).unwrap(), json!({"cancelling": 0, "may_be_billed": 0, "waiting": 0, "not_started": 0}));
        assert!(board.serve(&json!({"op": "cancel_all", "accept_loss": false}), &waiting).is_err());
        assert_eq!((waiting.0.lock().unwrap().len(), board.dropped), (2, 0), "a refused cancel drops nothing");
        let all = json!({"op": "cancel_all", "accept_loss": true});
        assert_eq!(board.serve(&all, &waiting).unwrap(), json!({"cancelling": 1, "may_be_billed": 1, "waiting": 0, "not_started": 2}));
        assert_eq!((waiting.0.lock().unwrap().len(), board.dropped), (0, 2));
    }

    /// The reply says how many cards behind the stopped one won't be sent, and covers a job sent
    /// before a restart that isn't followed yet.
    #[test]
    fn cancelling_a_card_counts_the_cards_that_wait_on_it() {
        let canvas = CanvasId::from_bytes([1; 16]);
        let node = |n: u8| NodeId::from_bytes([n; 16]);
        // 2 -> 4 -> 5, and 3 -> 5 beside them; 6 is behind 3 only. 4 already has a job in the queue.
        let after = [(2, vec![4]), (4, vec![5]), (3, vec![5, 6]), (5, vec![]), (6, vec![])];
        let after = Arc::new(after.into_iter().map(|(card, next)| (node(card), next.into_iter().map(node).collect())).collect());
        let mut board = Board::default();
        // The job of 4 has a request to send, which an earlier run may have sent before.
        let queued = JobView { node: node(4), ..job(2, JobState::Queued, false) };
        let order = |to_send| Order { canvas, after: Arc::clone(&after), waiting: [node(5), node(6)].into(), to_send };
        let mut ask = |card: Option<u8>, sent: bool| {
            let jobs = vec![job(1, running(), true), JobView { sent, ..queued.clone() }];
            board.publish(jobs, vec![((canvas, node(9)), true)], vec![order([queued.key].into())]);
            let mut request = json!({"op": "cancel_all", "accept_loss": true});
            if let Some(card) = card {
                request["canvas"] = json!(canvas);
                request["node"] = json!(node(card));
            }
            let reply = board.serve(&request, &Waiting::default()).unwrap();
            [&reply["cancelling"], &reply["may_be_billed"], &reply["waiting"]].map(|n| n.as_u64().unwrap())
        };
        assert_eq!(ask(Some(2), false), [2, 1, 1], "its job, the queued job behind it, and one card without a job");
        assert_eq!(ask(Some(2), true), [2, 2, 1], "the same, and what an earlier run sent may be billed");
        assert_eq!(ask(Some(6), false), [0, 0, 1], "a card that only waits can be stopped too");
        assert_eq!(ask(Some(3), false), [0, 0, 0], "one that ended stops nothing");
        assert_eq!(ask(Some(9), false), [1, 1, 0], "sent before a restart");
        assert_eq!(ask(None, false), [3, 2, 2]);
    }

    #[test]
    fn cancels_waiting_for_the_host_are_bounded() {
        let mut board = Board::default();
        publish(&mut board, (0..=MAX_PENDING_CANCELS as u64).map(|n| job(n, JobState::Queued, false)).collect());
        for n in 0..MAX_PENDING_CANCELS as u64 {
            cancel(&mut board, n, false).unwrap();
        }
        assert_eq!(cancel(&mut board, MAX_PENDING_CANCELS as u64, false).unwrap_err().kind, ErrorKind::Busy);
        assert!(cancel(&mut board, 0, false).is_ok(), "one already waiting is not counted again");
    }

    #[test]
    fn a_render_waiting_for_another_is_not_listed_as_waiting_at_a_provider() {
        let mut board = Board::default();
        let waiting = |message: Option<&str>| JobState::Running {
            attempt: 1,
            waiting: true,
            position: None,
            fraction: None,
            message: message.map(str::to_owned),
            reconnecting: false,
        };
        let mut render = job(1, waiting(Some("Waiting for another video to finish rendering")), false);
        (render.provider, render.model) = (None, None);
        publish(&mut board, vec![render, job(2, waiting(None), true)]);
        let listed = board.serve(&json!({"op": "list"}), &Waiting::default()).unwrap();
        let said: Vec<_> = listed["jobs"].as_array().unwrap().iter().map(|j| (j["waiting_at_provider"].clone(), j["status"].clone())).collect();
        assert_eq!(said, [(json!(false), json!("Waiting for another video to finish rendering")), (json!(true), json!("Waiting at the provider"))]);
    }

    #[test]
    fn the_list_is_capped_and_keeps_live_jobs_before_ended_ones() {
        let mut board = Board::default();
        // Ended jobs first, then live ones, more than fit.
        let ended = (0..300).map(|n| job(n, JobState::Done, true));
        let live = (300..310).map(|n| job(n, running(), true));
        publish(&mut board, ended.chain(live).collect());
        let listed = board.serve(&json!({"op": "list"}), &Waiting::default()).unwrap();
        let jobs = listed["jobs"].as_array().unwrap();
        assert_eq!((jobs.len(), listed["max"].clone()), (MAX_LISTED, json!(MAX_LISTED)));
        assert!((300..310).all(|n| jobs.iter().any(|j| j["job"] == json!(n))), "every live job stays listed");
        assert_eq!(jobs.first().unwrap()["job"], json!(54), "the oldest ended jobs went first");
        assert!(cancel(&mut board, 309, true).is_ok());
        // More live jobs than fit: the newest are kept.
        publish(&mut board, (0..300).map(|n| job(n, running(), true)).collect());
        let listed = board.serve(&json!({"op": "list"}), &Waiting::default()).unwrap();
        assert_eq!(listed["jobs"][0]["job"], json!(44));
    }

    #[test]
    fn a_running_or_finished_paid_job_may_be_billed() {
        let mut board = Board::default();
        let refused = JobState::Failed { reason: "refused".into(), cause: None };
        // The provider took this one, so its filter may have withheld a result it billed.
        let blocked = JobState::Failed { reason: "blocked".into(), cause: Some(nodecraft_providers::ErrorKind::BlockedContent) };
        publish(
            &mut board,
            vec![job(1, running(), true), job(2, JobState::Done, true), job(3, JobState::Queued, false), job(4, refused, false), job(5, blocked, true)],
        );
        let listed = board.serve(&json!({"op": "list"}), &Waiting::default()).unwrap();
        let flags: Vec<_> = listed["jobs"].as_array().unwrap().iter().map(|j| (j["may_be_billed"].clone(), j["may_have_been_charged"].clone())).collect();
        assert_eq!(
            flags,
            [(json!(true), json!(false)), (json!(true), json!(false)), (json!(false), json!(false)), (json!(false), json!(false)), (json!(true), json!(true))]
        );
    }
}
