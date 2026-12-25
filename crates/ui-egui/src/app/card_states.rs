//! What each card says about its run and its result, worked out from its jobs, its held results and the
//! checks of its inputs. `card/states.rs` draws it and offers what can be done; the app does that.
use super::queue_panel::{CardStatus, card_status};
use super::runs::Runs;
use super::*;
use crate::card::states::{Act, Cost, Going, Kind, Mark, Message, Status, Work};
use nodecraft_engine::run_jobs::{
    Billed, JobKey, JobState, JobView, cause_of, failure_hint, failure_label, is_limit_stop, is_skipped, names_a_charge, refused_for_money, says_may_be_billed,
    without_doubt,
};
use nodecraft_engine::{run_host::VariationsLeft, run_jobs::LIMIT_AGAIN_HINT};
use nodecraft_exec::run::Unfinished;

/// How long a card says that it is done, in seconds.
const DONE_FOR: f64 = 3.0;
/// A guess at the time left is only as good as this many milliseconds.
const ROUGHLY: u64 = 5_000;
/// Before this much of the work is done, how far it is says nothing about how long the rest takes.
const TELLING: f32 = 0.1;

/// Which cards have just finished. View state: nothing of it is saved.
#[derive(Default)]
pub(super) struct CardStates {
    canvas: Option<CanvasId>,
    /// The cards that were working in the last frame, with the job they worked on.
    working: BTreeMap<NodeId, JobKey>,
    /// Those that finished since, when, and what they say about it.
    done: BTreeMap<NodeId, (f64, String)>,
    /// What cards are made to say, for a picture of it.
    #[cfg(test)]
    pub(super) posed: BTreeMap<NodeId, Status>,
}

impl CardStates {
    /// Notes which cards finished since the last frame. Call before the cards are drawn.
    pub(super) fn refresh(&mut self, runs: Option<&Runs>, canvas: CanvasId, ctx: &egui::Context) {
        if self.canvas != Some(canvas) {
            self.canvas = Some(canvas);
            self.working.clear();
            self.done.clear();
        }
        let now = ctx.input(|i| i.time);
        self.done.retain(|_, (since, _)| now - *since < DONE_FOR);
        let jobs = runs.map(Runs::jobs).unwrap_or_default();
        if jobs.is_empty() && self.working.is_empty() {
            return;
        }
        let mut working = BTreeMap::new();
        for job in jobs.iter().filter(|job| job.canvas == canvas) {
            if !job.state.is_final() {
                working.insert(job.node, job.key);
                self.done.remove(&job.node);
            } else if job.state == JobState::Done && !job.cancel_requested && self.working.get(&job.node) == Some(&job.key) {
                self.done.insert(job.node, (now, done(job.timing.elapsed_ms)));
            }
        }
        // One of several jobs of a card may end before the others.
        self.done.retain(|node, _| !working.contains_key(node));
        self.working = working;
        if let Some(since) = self.done.values().map(|(since, _)| *since).reduce(f64::min) {
            // egui wakes a frame early: ask for one later, so that it wakes once.
            let frame = f64::from(ctx.input(|i| i.predicted_dt));
            let left = Some(since + DONE_FOR - now + frame).filter(|left| left.is_finite()).unwrap_or(DONE_FOR);
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left.clamp(0.001, DONE_FOR * 2.0)));
        }
    }
}

fn done(elapsed_ms: Option<u64>) -> String {
    match elapsed_ms.map(|ms| ms / 1000) {
        None | Some(0) => "Done".into(),
        Some(seconds @ 1..60) => format!("Done in {seconds} s"),
        Some(seconds) => format!("Done in {}", crate::video::clock(seconds.saturating_mul(1_000_000))),
    }
}

/// What is known about the cards of the open canvas besides their jobs.
pub(super) struct Facts<'a> {
    pub runs: Option<&'a Runs>,
    pub states: &'a CardStates,
    pub stale: Option<&'a stale_badges::StaleBadges>,
    pub masks: Option<&'a mask_badges::MaskBadges>,
    pub session: &'a Session,
    pub live: &'a live::Live,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub videos: &'a crate::video::Videos,
}

impl Facts<'_> {
    /// What `node`'s card says. What it does comes first, then what became of it, then what is wrong
    /// with its result.
    pub(super) fn of(&self, canvas: CanvasId, node: NodeId, t: &Tokens) -> Status {
        #[cfg(test)]
        if let Some(posed) = self.states.posed.get(&node) {
            return posed.clone();
        }
        let mut status = Status::default();
        let (mut running, mut held_back) = (false, false);
        let mut kept_too = None;
        if let Some(runs) = self.runs {
            let card = runs.card(canvas, node);
            running = runs.is_running(canvas, node);
            let ended = runs.failure(canvas, node).is_some() || runs.stopped(canvas, node).is_some();
            held_back = card.held;
            if card.held {
                held(runs, canvas, node, &mut status);
            } else if card.kept && !card.live && !ended && !runs.finished(canvas, node) {
                kept(runs, canvas, node, &mut status);
            }
            if card.live || ended {
                ran(runs, canvas, node, t, &mut status);
            }
            // Its last run gave less than was paid for, and the next one makes up for it.
            if card.kept && !card.held && ended && !card.live {
                kept_too = Some(if paid_inside(runs, canvas, node) { KEPT_PAID } else { KEPT });
            }
        }
        // A failure NodeCraft can put right says how, whether a run or a live recompute met it.
        if !running && !held_back {
            #[cfg(not(target_arch = "wasm32"))]
            if status.message.is_none() {
                status.message = media_convert::foreign_video(self.session, self.videos, canvas, node);
            }
            let run = self.runs.and_then(|runs| runs.failure(canvas, node)).map(|reason| (reason, Work::of_run(reason)));
            let failed = run.or_else(|| self.live.failure(canvas, node).map(|reason| (reason, Work::Live)));
            let reason = failed.map(|(reason, _)| reason);
            let fix = reason.and_then(|reason| media_fixes::message(self.session, canvas, node, reason));
            #[cfg(not(target_arch = "wasm32"))]
            let fix = fix.or_else(|| media_convert::message(self.session, self.videos, self.runs, canvas, node, reason?));
            if let Some(fix) = fix {
                let more = status.message.take().and_then(|message| message.more);
                status.message = Some(Message { more, ..fix });
                status.tells = failed.map(|(_, work)| work);
            }
        }
        if let Some((message, kept)) = status.message.as_mut().zip(kept_too) {
            message.about = format!("{} {kept}", sentence(&message.about));
        }
        if let Some((_, words)) = self.states.done.get(&node)
            && status.marks.is_empty()
        {
            let words: Cow<'static, str> = words.clone().into();
            status.marks.push(Mark { kind: Kind::Done, word: words.clone(), said: words, about: "".into(), act: None });
        }
        let bypassed = self.stale.is_some_and(|badges| badges.stuck.bypassed(node));
        if bypassed {
            // What its last run left can't be run now.
            if let Some((.., act, why_not)) = status.message.as_mut().and_then(|message| message.main.as_mut())
                && act.runs()
            {
                *why_not = why_not.or(Some("Switch bypass off first"));
            }
            if status.message.is_none() {
                status.message = self.stale.and_then(|badges| badges.stuck.gives_nothing(node));
            }
        } else if let Some(mark) = self.stale.filter(|_| !running).and_then(|badges| badges.stuck.gets_nothing(node)) {
            status.marks.push(mark);
            return status;
        }
        // A mask whose image drifted says that instead of being out of date: refreshing it would
        // paint the old strokes onto the new image.
        if let Some(drift) = self.masks.and_then(|badges| badges.masks.get(&node)) {
            status.marks.push(drift.mark());
        } else if let Some((_, why)) = self.stale.and_then(|badges| badges.unchecked.as_ref()).filter(|(id, _)| *id == node) {
            status.marks.push(stale_badges::unchecked_mark(why));
        } else if let Some(changed) = self.stale.filter(|_| !running).and_then(|badges| badges.changed(node)) {
            // A card being refreshed keeps its old result until the run records, but offers no
            // second refresh meanwhile.
            status.marks.push(stale_badges::stale_mark());
            if status.message.is_none() {
                status.note = Some(changed.into());
            }
        }
        status
    }
}

/// A result that couldn't be put on its card. It is said to be paid for only when
/// something was, as in the queue.
fn held(runs: &Runs, canvas: CanvasId, node: NodeId, status: &mut Status) {
    let Some(view) = runs.held().iter().find(|view| view.canvas == canvas && view.node == node && !view.reuse) else { return };
    let waits = if view.paid { "A paid result isn't on its card" } else { "A result isn't on its card" };
    status.marks.push(Mark {
        kind: Kind::Held,
        word: "Needs you".into(),
        said: format!("Needs you: {}", if view.paid { "a paid result isn't on its card" } else { "a result isn't on its card" }).into(),
        about: view.reason.clone().into(),
        act: Some(Act::Queue),
    });
    let why_not = match (view.pending, view.retry) {
        (Some(_), _) => Some("Wait for its pending request to finish"),
        (None, false) => Some("Its step needed other jobs' results too"),
        (None, true) => None,
    };
    status.message = Some(Message {
        title: waits.into(),
        about: format!("{} Keeping it sends and charges nothing.", sentence(&view.reason)),
        main: Some(("Keep result", "Record it on its card; nothing is sent or charged", Act::Keep(view.id), why_not)),
        more: Some(Act::Queue),
    });
}

pub(super) const KEPT_PAID: &str = "What was paid for is kept. Running it again uses it unless something before it changed.";
const KEPT: &str = "What was made is kept. Running it again uses it unless something before it changed.";

/// The held results made inside a technique's card, which its next run uses.
fn made_inside(runs: &Runs, canvas: CanvasId, node: NodeId) -> impl Iterator<Item = &nodecraft_engine::run_host::HeldView> {
    runs.held().iter().filter(move |view| view.canvas == canvas && view.node == node && view.reuse)
}

fn paid_inside(runs: &Runs, canvas: CanvasId, node: NodeId) -> bool {
    made_inside(runs, canvas, node).any(|view| view.paid)
}

/// A technique's card whose last run isn't known any more, but not all that was made for it is on it.
fn kept(runs: &Runs, canvas: CanvasId, node: NodeId, status: &mut Status) {
    let Some(view) = made_inside(runs, canvas, node).next() else { return };
    let about = if paid_inside(runs, canvas, node) { KEPT_PAID } else { KEPT };
    status.marks.push(Mark {
        kind: Kind::Held,
        word: "Needs you".into(),
        said: "Needs you: an earlier run didn't finish".into(),
        about: view.reason.clone().into(),
        act: Some(Act::Queue),
    });
    status.message = Some(Message {
        title: "An earlier run didn't finish".into(),
        about: about.into(),
        main: Some(("Run again", "The price is shown first", Act::Again, None)),
        more: Some(Act::Queue),
    });
}

/// What the card's jobs are doing, or how its last run ended.
fn ran(runs: &Runs, canvas: CanvasId, node: NodeId, t: &Tokens, status: &mut Status) {
    let Some(CardStatus { text, why, failed, live, color: _ }) = card_status(runs, canvas, node, t) else { return };
    let mine = || runs.jobs().iter().rev().filter(move |job| job.canvas == canvas && job.node == node);
    if live {
        let Some(job) = mine().find(|job| !job.state.is_final()) else { return };
        let (kind, word) = doing(job);
        status.marks.insert(0, Mark { kind, word, said: text.into(), about: time_left(job).map_or_else(Default::default, |left| left.into()), act: None });
        status.note = note(job).map(Into::into);
        let runs_on: BTreeSet<u64> = mine().filter(|job| !job.state.is_final()).map(|job| job.key.run).collect();
        let cost = cost(mine().filter(|job| !job.skipped && runs_on.contains(&job.key.run)));
        status.going = Some(Going { share: share(job), stoppable: runs.stoppable(canvas, node), cost });
        // One result that waits for a decision doesn't cover the next one's progress.
        status.message = None;
        return;
    }
    let mark = |kind, word: &'static str, act| Mark { kind, word: word.into(), said: text.clone().into(), about: why.clone().unwrap_or_default().into(), act };
    if failed {
        let details = runs.failed_job(canvas, node).map(|_| Act::Details);
        status.marks.push(mark(Kind::Failed, "Failed", details));
        if status.message.is_none() {
            let reason = runs.failure(canvas, node).unwrap_or_default();
            let card = runs.card(canvas, node);
            // The words are what is left to go by where the usage log has no charge of a request.
            let run = mine().find(|job| !job.skipped).map(|job| job.key.run);
            let asked = || mine().filter(|job| Some(job.key.run) == run && job.priced && job.sent && job.state != JobState::Done);
            let known = asked().next().is_some() && asked().all(|job| job.charge.is_some());
            let charged = card.open_charge || says_may_be_billed(reason) && !known;
            let unsent = runs.failed_unsent(canvas, node) || is_skipped(reason);
            let bill = known_of(card, unsent, bill(mine, charged, unsent));
            status.message = Some(failure(reason, runs.left(canvas, node), runs.is_technique(canvas, node), bill, details));
            status.tells = Some(Work::of_run(reason));
        }
        return;
    }
    status.marks.push(mark(Kind::Stopped, "Stopped", None));
    if status.message.is_none() {
        let unsent = runs.stopped(canvas, node) == Some(true);
        // Whether the run that was stopped had sent something, as far as it is still listed.
        let sent = mine().find(|job| !job.skipped).is_none_or(|last| mine().any(|job| job.sent && job.key.run == last.key.run));
        let card = runs.card(canvas, node);
        let (title, about) = match known_of(card, unsent, bill(mine, card.open_charge, false)) {
            Some(MAYBE) if unsent => ("It never started", "It was stopped, or a card it waits for was. An earlier request may still be billed."),
            _ if unsent => ("It never started", "It was stopped, or a card it waits for was. Nothing was sent or charged."),
            Some(MAYBE) if !sent => ("It didn't finish", "It was stopped before it was sent. An earlier request may still be billed."),
            Some(MAYBE) => ("It was already sent", "It was stopped after that, so it may still be billed."),
            Some(LOST) => ("It was already sent", "It was stopped after that, and it was billed."),
            Some(BILLED) => ("It didn't finish", "It was stopped. A request that finished was billed."),
            _ => ("It didn't finish", "It was stopped. Your settings are kept."),
        };
        let again = ("Run again", again(runs.left(canvas, node), "Run this card again; the price is shown first"), Act::Again, None);
        status.message = Some(Message { title: title.into(), about: about.into(), main: Some(again), more: None });
    }
}

/// What running a card again makes, where it has some of its variations; `whole` for any other.
fn again(left: VariationsLeft, whole: &'static str) -> &'static str {
    match left {
        VariationsLeft::All => whole,
        VariationsLeft::Missing(0) => "It has all of its variations; this makes new ones. The price is shown first",
        VariationsLeft::Missing(_) => "Make only the variations that are missing; the price is shown first",
        VariationsLeft::Unknown => "Make all of its variations again; the price is shown first",
    }
}

/// What to do about a failure. `goes_on`: a run stopped at its limit can be followed by one that makes
/// only what is missing. Otherwise none is promised, nor for a technique: its steps run together, and
/// what was free is made again.
///
/// `said`: whether it was charged is known, or what stands beside the hint leaves it open already, so the hint
/// says nothing of it.
pub(super) fn hint(cause: nodecraft_providers::ErrorKind, reason: &str, goes_on: bool, said: bool) -> String {
    let hint = if goes_on || !is_limit_stop(reason) { failure_hint(cause, reason) } else { LIMIT_AGAIN_HINT };
    if said { without_doubt(hint) } else { hint.to_owned() }
}

/// Why a run gave nothing or not everything, what to do about it and what it cost. `left`: what going
/// on has to make of the card's variations.
pub(super) fn failure(reason: &str, left: VariationsLeft, technique: bool, bill: Option<&str>, details: Option<Act>) -> Message {
    // Once it is known, neither the reason nor the advice leaves it open any more.
    let known = bill.is_some_and(|bill| bill != MAYBE);
    let settled = known.then(|| without_doubt(reason));
    let reason = settled.as_deref().unwrap_or(reason);
    let goes_on = is_limit_stop(reason) && left.is_known();
    let unfinished = refused_for_money(reason).map_or_else(|| Unfinished::read(reason).0, |(unfinished, _)| unfinished);
    let (title, mut about) = match cause_of(reason) {
        Some(cause) => {
            let hint = hint(cause, reason, left.is_known() && !technique, known);
            let about = unfinished.map_or_else(|| hint.clone(), |unfinished| format!("{unfinished} didn't finish. {hint}"));
            (sentence(failure_label(cause, reason)).trim_end_matches('.').to_owned(), about)
        }
        None if is_skipped(reason) => {
            let why = reason.split_once(':').map_or(reason, |(_, why)| why);
            ("A card before it gave no result".to_owned(), sentence(why))
        }
        None => ("The run failed".to_owned(), sentence(reason)),
    };
    // What was billed of a card that made the rest is on it, and that it may be is said once.
    let more = |bill: &&str| (*bill != BILLED || unfinished.is_none()) && !(*bill == MAYBE && names_a_charge(&about));
    if let Some(bill) = bill.filter(more) {
        about = format!("{} {bill}", sentence(&about));
    }
    const PRICE: &str = "The price is shown first";
    let (words, hover, act) = if is_skipped(reason) {
        ("Run again", PRICE, Act::Refresh)
    } else if goes_on {
        (generate::CONTINUE_HIGHER, again(left, PRICE), Act::Further)
    } else {
        ("Try again", again(left, PRICE), Act::Again)
    };
    Message { title, about, main: Some((words, hover, act, None)), more: details }
}

pub(super) const MAYBE: &str = "It may still be billed.";
const BILLED: &str = "A request that finished was billed.";
/// Of one that kept no result.
const LOST: &str = "It was billed.";
const NOT: &str = "Not charged.";

/// What a run that gave nothing cost, as far as it is known, judged by all the jobs of its card, the
/// newest first: one that was refused says nothing about the one sent before it. `charged`: one of them
/// may have been, whether or not it is still listed. `unsent`: this run asked for nothing, so what is
/// listed is from before it.
pub(super) fn bill<'a, I: Iterator<Item = &'a JobView>>(jobs: impl Fn() -> I, charged: bool, unsent: bool) -> Option<&'static str> {
    let run = jobs().find(|job| !job.skipped).map(|job| job.key.run);
    let mine = || jobs().filter(|job| !job.skipped && Some(job.key.run) == run);
    // What costs nothing may have been sent too: that alone is no charge to be unsure about.
    let free = || jobs().any(|job| !job.priced && job.sent && !job.skipped && job.state.is_final() && job.state != JobState::Done);
    let unanswered = |job: &JobView| job.priced && job.sent && job.state != JobState::Done;
    // Neither a free request since nor a run that starts afresh settles what a paid one may have cost.
    if jobs().any(JobView::is_open_charge) || charged && (!free() || mine().any(unanswered)) {
        Some(MAYBE)
    } else if unsent {
        None
    } else if mine().any(|job| job.may_have_been_charged()) {
        Some(LOST)
    } else if mine().any(|job| job.sent && job.state == JobState::Done && job.billed() == Billed::Yes) {
        // Its result is not on the card: it couldn't be used, or was let go.
        Some(BILLED)
    } else {
        // What runs here, and what is free, has no bill.
        mine().any(|job| job.provider.is_some() && (job.priced || !job.sent)).then_some(NOT)
    }
}

/// [`bill`], or what is known of the card's charges where none of its jobs is listed any more to say it.
fn known_of(card: super::runs::CardJobs, unsent: bool, bill: Option<&'static str>) -> Option<&'static str> {
    match bill {
        None | Some(NOT) if card.maybe_charged && !unsent => Some(LOST),
        None if card.uncharged && !unsent => Some(NOT),
        bill => bill,
    }
}

/// `text` with a capital at its start and a full stop at its end.
pub(super) fn sentence(text: &str) -> String {
    let text = text.trim();
    let mut chars = text.chars();
    let Some(first) = chars.next() else { return String::new() };
    let mut said: String = first.to_uppercase().chain(chars).collect();
    if !said.ends_with(['.', '!', '?', '…']) {
        said.push('.');
    }
    said
}

/// What a job that hasn't ended is doing, in a word.
fn doing(job: &JobView) -> (Kind, Cow<'static, str>) {
    match &job.state {
        _ if job.cancel_refused || job.stopping => (Kind::Running(job_fraction(job)), "Still running".into()),
        _ if job.cancel_requested => (Kind::Running(job_fraction(job)), "Stopping".into()),
        JobState::Retrying { .. } => (Kind::Waiting, "Trying again".into()),
        JobState::Running { waiting: false, .. } => match job_fraction(job) {
            // Rounded as the queue does; between 0 and 1, so the cast can't overflow.
            Some(fraction) => (Kind::Running(Some(fraction)), format!("{} %", (fraction * 100.0).round() as u32).into()),
            None => (Kind::Running(share(job)), "Running".into()),
        },
        _ => (Kind::Waiting, "Waiting".into()),
    }
}

fn job_fraction(job: &JobView) -> Option<f32> {
    match job.state {
        JobState::Running { waiting: false, fraction, .. } => fraction.filter(|fraction| fraction.is_finite()).map(|fraction| fraction.clamp(0.0, 1.0)),
        _ => None,
    }
}

/// How long the job has worked and how long it usually takes, in milliseconds.
fn usual(job: &JobView) -> Option<(u64, u64)> {
    Some((job.timing.elapsed_ms?, job.timing.typical_ms.filter(|typical| *typical > 0)?))
}

/// How far a job is: as it says, or by the time such a job usually takes, which it never quite reaches.
fn share(job: &JobView) -> Option<f32> {
    job_fraction(job).or_else(|| {
        let (elapsed, typical) = usual(job)?;
        Some((elapsed as f64 / typical as f64).min(0.95) as f32)
    })
}

/// "About 0:40 left", once there is something to judge it by.
fn time_left(job: &JobView) -> Option<String> {
    if job.cancel_requested || !matches!(job.state, JobState::Running { waiting: false, reconnecting: false, .. }) {
        return None;
    }
    let left = match (job_fraction(job), job.timing.elapsed_ms, usual(job)) {
        // Between 0.1 and 1, so what is left is at most nine times what was.
        (Some(fraction), Some(elapsed), _) if fraction >= TELLING && elapsed >= ROUGHLY => (elapsed as f64 * f64::from((1.0 - fraction) / fraction)) as u64,
        (_, _, Some((elapsed, typical))) if elapsed < typical => typical.saturating_sub(elapsed),
        _ => return None,
    };
    let left = left.div_ceil(ROUGHLY).max(1).saturating_mul(ROUGHLY);
    Some(format!("About {} left", crate::video::clock(left.saturating_mul(1000))))
}

/// What is said where the result will be.
fn note(job: &JobView) -> Option<String> {
    match &job.state {
        JobState::Queued if !job.cancel_requested => Some("Starts when there is room".into()),
        JobState::Running { reconnecting: false, waiting: false, message, .. } if !job.cancel_requested => match message {
            // A local job says how far it is and how long it takes in its own words.
            Some(message) if job.provider.is_none() => Some(message.clone()),
            Some(message) => Some(time_left(job).map_or_else(|| message.clone(), |left| format!("{message} · {left}"))),
            None => time_left(job).or_else(|| {
                let elapsed = job.timing.elapsed_ms.filter(|ms| *ms >= ROUGHLY)?;
                let clock = crate::video::clock(elapsed.saturating_mul(1000));
                Some(if usual(job).is_some() { format!("{clock}, longer than usual") } else { format!("{clock} so far") })
            }),
        },
        _ if job.cancel_requested && !job.cancel_refused && !job.stopping => None,
        _ => Some(job.status()),
    }
}

/// What the jobs of a card's run were admitted at, together: those that ended too, so that the price of a
/// run doesn't seem to fall as its variations come in.
fn cost<'a>(jobs: impl Iterator<Item = &'a JobView>) -> Cost {
    let mut totals: BTreeMap<nodecraft_types::Currency, u64> = BTreeMap::new();
    let (mut complete, mut most) = (true, false);
    for job in jobs.filter(|job| job.priced) {
        most |= job.up_to;
        let Some(estimate) = job.estimate else {
            complete = false;
            continue;
        };
        let total = totals.entry(estimate.currency).or_default();
        let Some(sum) = total.checked_add(estimate.micros) else { return Cost::Unknown };
        *total = sum;
    }
    let amounts = generate::amounts(totals.into_iter().map(|(currency, micros)| nodecraft_types::Money { currency, micros }), complete);
    price_cache::on_card(&generate::price_words(&amounts, complete, most))
}

/// Draws the picture a running job sent of what it is making in `area` of its card, in its own shape.
/// Returns where it is, if there is one to see.
#[allow(clippy::too_many_arguments)]
pub(super) fn sketch(
    ui: &egui::Ui,
    tiles: &mut run_pictures::RunPictures,
    previews: &mut crate::preview::Previews,
    node: NodeId,
    picture: &nodecraft_engine::run_jobs::PicturePreview,
    area: Rect,
    zoom: f32,
    t: &Tokens,
) -> Option<Rect> {
    // A tile takes the room a card's tokens give it: here, that of the card's picture.
    let own =
        Tokens { card_width: area.width(), card_preview_height: area.height(), card_radius: t.control_radius, panel_stroke: egui::Color32::TRANSPARENT, ..*t };
    let edge = area.width() * zoom * ui.ctx().pixels_per_point();
    // While the next picture decodes the last one stays, which has the same shape.
    let shape_id = egui::Id::new(("run picture shape", node));
    if let crate::preview::Preview::Ready { source_size, mean, .. } = previews.request(ui.ctx(), picture.hash, edge, || Some(picture.bytes.to_vec())) {
        ui.data_mut(|data| data.insert_temp(shape_id, (source_size, mean)));
    }
    let ([width, height], mean) = ui.data(|data| data.get_temp::<([u32; 2], egui::Color32)>(shape_id))?;
    let shape = Vec2::new(width.max(1) as f32, height.max(1) as f32);
    let shown = shape * (area.width() / shape.x).min(area.height() / shape.y);
    let tile = tiles.tile(ui.ctx(), previews, node, picture, area.center() - shown / 2.0, zoom, &own)?;
    ui.painter().rect_filled(area, t.control_radius, card::mat(mean, t));
    // A card draws in the canvas's own coordinates.
    tile.paint(ui, ui.painter(), &CanvasView { zoom: 1.0, pan: Vec2::ZERO }, Pos2::ZERO, &own);
    Some(Rect::from_center_size(area.center(), shown))
}

impl NodeCraftApp {
    /// Does what a card's state offers.
    pub(super) fn act_on_state(&mut self, ctx: &egui::Context, node: NodeId, act: Act) {
        let done = match act {
            // The button says what stopping a job already sent may cost, so clicking it accepts that.
            Act::Stop => self.session.dispatch("run.cancel_all", &json!({"accept_loss": true, "canvas": self.canvas, "node": node})).map(|_| ()),
            Act::Refresh => self.press_run(vec![node], generate::RunKind::Refresh),
            Act::Again => self.request_run(node, generate::RunKind::Again),
            Act::Further => self.request_run(node, generate::RunKind::Further),
            Act::Mask => {
                self.mask_editor = Some(mask_editor::MaskEditor::new(self.canvas, node));
                Ok(())
            }
            Act::Unbypass => {
                self.set_bypass(vec![node], false);
                Ok(())
            }
            Act::Details => {
                self.show_failure(ctx, node);
                Ok(())
            }
            Act::Queue => {
                self.queue_open = true;
                Ok(())
            }
            Act::Reduce => {
                self.media_fix(media_fixes::Fix::Reduce(node));
                Ok(())
            }
            #[cfg(not(target_arch = "wasm32"))]
            Act::Convert => {
                self.convert_video(node);
                Ok(())
            }
            Act::Keep(id) => {
                let done = self.session.dispatch("run.held_retry", &json!({"id": id})).map(|_| ());
                if let Some(runs) = &mut self.runs {
                    runs.refresh_held();
                }
                done
            }
        };
        if let Err(error) = done {
            self.notice = self.notices.error(error.message);
        }
    }
}
