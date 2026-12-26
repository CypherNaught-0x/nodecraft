//! Jobs that failed here although their provider accepted them and may still finish them, or may
//! have run them (no connection until the deadline, a download that broke off, a key that was
//! revoked meanwhile). What the provider gave us to ask by is all that is left of the money, so
//! the host keeps it: a later run whose job asks for exactly the same follows it instead of
//! buying another, and a paid one is saved in the journal and followed at the next launch too.
//!
//! Following a handle sends nothing, so it is kept for every provider. A job with no handle (its
//! reply was lost on submit) is sent again under its old key, which only a provider that answers
//! a key it knows with the job it already has allows; the runner says which
//! ([`crate::jobs::Billed::resend`]). A provider that knows a key only for as long as it remembers the
//! job is asked under it too, but its card doesn't promise that this costs nothing.
//!
//! Some results can never be fetched: a download link that expired, a key for another account. A
//! job whose provider answered [`MAX_ANSWERS`] times without giving its result is let go, and a
//! person who decides its charge lets go of it at once. The card's next run then buys a new one,
//! for a batch item too, although its partial result still has the old key ([`leave_decided`]).
use super::{Active, Shared, lock};
use crate::Session;
use crate::jobs::JobBudget;
use crate::key_marks::Whose;
use crate::provider_routing::RegisteredProvider;
use crate::run_journal::{MAX_ANSWERS, PluginGrant, Submitted};
use nodecraft_exec::cost::{Charge, UnpricedJob, UnpricedOutcome};
use nodecraft_exec::scheduler::{JobId, JobSpec as Scheduled};
use nodecraft_types::{Blake3, CanvasId, NodeId, ProjectId, ProviderTarget};

/// Most of these jobs kept; the oldest goes first. Its charge stays in the usage log.
const MAX_UNFINISHED: usize = 1024;

/// One such job. `entry.key` is the key the provider got, whatever its generation was.
#[derive(Clone)]
pub(super) struct Unfinished {
    pub(super) entry: Submitted,
    /// Whether the next launch still has it: it cost something, and there is something to follow, or its
    /// provider can be asked for it by its key.
    pub(super) saved: bool,
    /// The number of the run that left it; 0 for one from an earlier session.
    pub(super) run: u64,
}

/// How a job that failed is worth asking for again, for its card.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Left {
    /// The provider accepted it.
    Accepted,
    /// The same, and it was already asked for again without success. Its charge can be decided.
    Again,
    /// The provider accepted it, and may have finished it, but what it answers can't be used here.
    Unusable,
    /// It may have been accepted; its reply was lost.
    Lost,
    /// The same, at a provider that knows a key only while it remembers the job (a ComfyUI
    /// server's paid partner nodes): asking under it finds the job, or buys it.
    LostUnlessKnown,
    /// The same, at a provider that can't be asked for it: a key means nothing to it.
    LostForGood,
    /// It isn't asked for any more.
    GivenUp,
}

impl Left {
    /// `headless`: nothing outlives the run, so there is no running the card again to get it.
    pub(super) fn note(self, headless: bool) -> &'static str {
        match self {
            Self::Accepted | Self::Again if headless => {
                "the provider may still finish it and charge for it; look for it in your account there before running it again"
            }
            Self::Unusable if headless => "it may have been charged; look for its result in your account at the provider before running it again",
            Self::Lost | Self::LostUnlessKnown if headless => "it may have been charged; look for it in your account at the provider before running it again",
            Self::Accepted => "the provider may still finish it. Run this card again, unchanged, to get the result without paying twice",
            Self::Again => {
                "the provider may still finish it. Run this card again, unchanged, to try for the result once more, or settle its charge under \"Charges that may have been billed\" and then run the card to buy a new one"
            }
            Self::Unusable => "it may have been charged. Run this card again, unchanged, to ask for its result once more without paying twice",
            Self::Lost => "it may have been charged. Run this card again, unchanged, to get its result without paying twice",
            Self::LostUnlessKnown => {
                "it may have been charged. Running this card again, unchanged, looks for it first, and sends it again only if the provider doesn't have it, which may cost a second time"
            }
            Self::LostForGood if headless => {
                "it may have been charged, and its provider can't be asked for it again; look for it in your account there before running it again"
            }
            Self::LostForGood => {
                "it may have been charged, and its provider can't be asked for it again. Look for it in your account there first: running this card again buys a new one"
            }
            Self::GivenUp => GIVEN_UP,
        }
    }
}

/// What a job that is asked for no longer says.
pub(super) const GIVEN_UP: &str = "asking for it again didn't bring its result, so NodeCraft stopped asking. It may have been charged; look for it in your account at the provider. Running this card again buys a new one";

/// What a job asked for, and for which card: another that is equal would buy the same thing twice.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Asked {
    target: ProviderTarget,
    plugin: Option<PluginGrant>,
    project: ProjectId,
    canvas: CanvasId,
    node: NodeId,
    digest: Blake3,
}

impl Asked {
    /// `None` for free work, which is simply done again, and for a job saved without its request.
    pub(super) fn of(entry: &Submitted) -> Option<Self> {
        let digest = entry.request.as_ref().filter(|_| entry.priced)?.digest;
        let (target, plugin) = (entry.target.clone(), entry.plugin.clone());
        Some(Self { target, plugin, project: entry.project, canvas: entry.canvas, node: entry.node, digest })
    }
}

/// Whether the job of an earlier session that asked for what `job` asks for is still being
/// followed: its result is on its way, so sending `job` would buy it twice.
pub(super) fn on_its_way(session: &Session, active: &Active, node: NodeId, job: JobId) -> bool {
    let Ok(binding) = active.run.binding(job) else { return false };
    let Some(asks) = active.run.job_asks(job) else { return false };
    let target = binding.target().clone();
    let plugin = session.plugins().provider(target.adapter()).map(|p| PluginGrant::of(&p.stamp));
    let project = active.project;
    let shared = lock(&active.shared);
    let followed = |digest| {
        let asked = Asked { target: target.clone(), plugin: plugin.clone(), project, canvas: active.canvas, node, digest };
        shared.following.asked.contains(&asked)
    };
    asks.digests().any(followed)
}

impl Unfinished {
    /// A restored job the host stops following for now.
    pub(super) fn restored(entry: Submitted) -> Self {
        let key = entry.sent_key();
        Self { entry: Submitted { key, generation: 0, ..entry }, saved: true, run: 0 }
    }

    /// Whether the provider can be asked for it, rather than sent it again.
    pub(super) fn followable(&self) -> bool {
        !self.entry.handle.remote_id.is_empty() || self.entry.staged.is_some()
    }

    /// Whether asking for it again still settles its charge: one with nothing to follow isn't
    /// waited for, so a person may have decided its charge meanwhile.
    fn undecided(&self, budget: &JobBudget) -> bool {
        self.followable()
            || self.entry.estimate.is_none()
            || lock(&budget.log).charge_target(&self.entry.target, &self.entry.key).is_some_and(|charge| charge.status != Charge::Actual)
    }
}

impl Shared {
    /// Keeps `job`, which ended here and was shown so, for a later run and the next launch.
    pub(super) fn keep_unfinished(&mut self, mut job: Unfinished) {
        job.entry.ended = true;
        self.unfinished.retain(|kept| (&kept.entry.target, &kept.entry.key) != (&job.entry.target, &job.entry.key));
        if self.unfinished.len() >= MAX_UNFINISHED {
            self.unfinished.remove(0);
        }
        self.unfinished.push(job);
    }

    /// Remembers that a card was stopped with the kept requests `of_card` picks. One that no handle
    /// came back for may never have arrived, so a restart must not send it by itself. Following a job
    /// by its handle sends nothing, so that goes on unless the job itself was stopped. Whether there
    /// was one.
    pub(super) fn stop_kept(&mut self, of_card: impl Fn(&Unfinished) -> bool) -> bool {
        let mut any = false;
        for job in &mut self.unfinished {
            if !job.entry.stopped && job.entry.handle.remote_id.is_empty() && of_card(job) {
                job.entry.stopped = true;
                any = true;
            }
        }
        any
    }
}

/// Gives `spec` a key of its own when a partial result kept the key of a job that isn't asked for any more,
/// so its item is bought again like a card alone: one whose charge a person decided, that went to another key
/// or server of its provider than the card runs on now (#1272), or that wasn't sent with the key in use now, as
/// far as anybody knows ([`can_ask`]). Asked under its key, another account would
/// sell it again, and the usage log would have one charge for both, or all logs together would once the app
/// has taken over those of other programs. Call after [`recall`].
///
/// Where no log on this computer has the job, it goes under the key it had: the project was made elsewhere,
/// and whoever charged it there has a log of their own. This may be the same person's other computer, whose
/// batch is finished here without paying twice.
pub(super) fn leave_decided(active: &mut Active, budget: &JobBudget, spec: &mut Scheduled) {
    if !active.run.is_sent_again(spec.id) {
        return;
    }
    let Ok(binding) = active.run.binding(spec.id) else { return };
    let (target, key) = (binding.target(), &spec.idempotency_key);
    let other = |adapter: &str, instance| adapter == target.adapter() && instance != target.instance();
    let (kept, moved, elsewhere, unread) = {
        let shared = lock(&active.shared);
        let kept = shared.unfinished.iter().find(|job| job.entry.target == *target && job.entry.key == *key).map(|job| can_ask(binding, &job.entry));
        let left = shared.left_elsewhere.contains(&(target.adapter().to_owned(), target.instance(), key.clone()));
        let moved = shared.unfinished.iter().any(|job| job.entry.key == *key && other(job.entry.target.adapter(), job.entry.target.instance()))
            || shared.left_elsewhere.iter().any(|(adapter, instance, sent)| sent == key && other(adapter, *instance));
        (kept, moved, left, shared.elsewhere_unread)
    };
    let gone = {
        let log = lock(&budget.log);
        let unknown = |job: &UnpricedJob| {
            (job.outcome, job.idempotency_key.as_str(), job.provider.as_str(), job.instance)
                == (UnpricedOutcome::Unknown, key.as_str(), target.adapter(), target.instance())
        };
        // One that may have been charged and isn't kept was sent by another program or an earlier version, or
        // its journal is gone: nobody knows with which key.
        let open = || match log.charge_target(target, key).map(|charge| charge.status) {
            Some(status) => status == Charge::Unresolved,
            None => elsewhere || unread || log.unpriced().any(unknown),
        };
        let moved = || {
            moved
                || log.entries().chain(log.pending()).any(|entry| entry.idempotency_key == *key && other(&entry.provider, entry.instance))
                || log.unpriced().any(|job| job.idempotency_key == *key && other(&job.provider, job.instance))
        };
        log.is_decided(target, key) || !kept.unwrap_or_else(|| !moved() && !open())
    };
    if gone && let Some(key) = active.run.job_afresh(spec.id) {
        spec.idempotency_key = key;
    }
}

/// Whether `binding` can be asked for `entry`: by its handle, or because one of its adapters has the key it was
/// sent with. A run holds those that were replaced since it began, too.
fn can_ask(binding: &RegisteredProvider, entry: &Submitted) -> bool {
    !entry.is_lost() || binding.keys().that_sent(entry.sent_with).is_some()
}

/// Finds the job `spec` was already asked for as, for `node`'s card, and makes `spec` that job:
/// under its key and with its seeds. It is kept no longer; [`let_go`] puts it back if the job
/// ends without the provider having been asked.
pub(super) fn recall(session: &Session, active: &mut Active, budget: &JobBudget, node: NodeId, spec: &mut Scheduled) -> Option<Unfinished> {
    let binding = active.run.binding(spec.id).ok()?.clone();
    let target = binding.target().clone();
    let asks = active.run.job_asks(spec.id)?.clone();
    let project = active.project;
    let plugin = session.plugins().provider(target.adapter()).map(|p| PluginGrant::of(&p.stamp));
    let mut shared = lock(&active.shared);
    shared.unfinished.retain(|job| job.undecided(budget));
    let run = &mut active.run;
    let same = |job: &Unfinished| job.entry.target == target && job.entry.plugin == plugin && job.entry.project == project && can_ask(&binding, &job.entry);
    let asked = |job: &Unfinished| job.entry.request.as_ref().filter(|asked| asks.matches(asked)).map(|asked| asked.drawn.clone());
    // The very job a partial result kept the key of, or one that asked for the same for the same
    // card. Free work is simply done again.
    let kept = shared.unfinished.iter().position(|job| same(job) && job.entry.key == spec.idempotency_key);
    let index = match kept {
        Some(index) => {
            if let Some((key, drawn)) = shared.unfinished.get(index).and_then(|job| Some((&job.entry.key, asked(job)?))) {
                run.job_again(spec.id, key, &drawn);
            }
            index
        }
        None => shared.unfinished.iter().position(|job| {
            same(job)
                && job.entry.priced
                && (job.entry.canvas, job.entry.node) == (active.canvas, node)
                && asked(job).is_some_and(|drawn| run.job_again(spec.id, &job.entry.key, &drawn))
        })?,
    };
    let job = shared.unfinished.remove(index);
    spec.idempotency_key.clone_from(&job.entry.key);
    Some(job)
}

/// Keeps what an earlier run left of `job`, which ends before its provider was asked, as it was.
pub(super) fn never_asked(active: &mut Active, job: JobId, recalled: Option<Unfinished>) {
    active.run.job_unanswered(job);
    if let Some(kept) = recalled {
        lock(&active.shared).keep_unfinished(kept);
        active.journal_changed = true;
    }
}

/// Remembers that the cards stopped in `active` were, for their requests that no handle came back
/// for: one kept from an earlier job, whether or not this run got to asking for it, or one that is
/// out ([`Shared::stop_kept`]). One that a later run of the card left isn't what was stopped here.
/// Returns whether there was one.
pub(super) fn stop_kept(active: &Active) -> bool {
    let mut shared = lock(&active.shared);
    let stopped = |entry: &Submitted| {
        (entry.project, entry.canvas) == (active.project, active.canvas) && active.order.contains_key(&entry.node) && active.run.is_stopped(entry.node)
    };
    let mut any = shared.stop_kept(|job| job.run <= active.seq && stopped(&job.entry));
    for ((run, _), entry) in &mut shared.staging {
        if *run == active.seq && !entry.stopped && entry.handle.remote_id.is_empty() && stopped(entry) {
            entry.stopped = true;
            any = true;
        }
    }
    any
}

/// Keeps what is left of `job`, which ended without a result, before the run lets go of it; what
/// its card should say, if running it again can still get a result that may be paid for. Of free work
/// nothing is said: there is no charge, and it is simply done again.
pub(super) fn let_go(active: &mut Active, job: JobId) -> Option<Left> {
    if !active.provider_jobs.contains(&job) {
        return None;
    }
    let recalled = active.recalled.remove(&job);
    let Some(billed) = active.runner.provider.take_billed(job) else {
        // Never asked for (cancelled while it waited, say): kept as it was.
        if !active.runner.provider.is_over(job) {
            never_asked(active, job, recalled);
        }
        let paid = || lock(&active.templates).get(&job).is_some_and(Submitted::is_paid);
        return (active.runner.provider.is_lost(job) && paid()).then_some(Left::LostForGood);
    };
    // A plain refusal leaves nothing. One of a job sent again leaves what the earlier run did.
    if billed.refused && recalled.is_none() && !active.run.is_sent_again(job) {
        return None;
    }
    let template = lock(&active.templates).get(&job).cloned()?;
    // Only a partial result has that job ([`leave_decided`]). It keeps the key, and the card's next run asks under
    // that once more. Nobody here knows what became of the job, so nothing else is kept or promised.
    if billed.refused && recalled.is_none() {
        active.run.job_unanswered(job);
        return template.is_paid().then_some(Left::LostUnlessKnown);
    }
    let answered = template.answered.saturating_add(u32::from(billed.answered));
    // An answer that can't be used is asked for once more, and one that brings no result a few
    // times, not forever: a link that expired never works again.
    if (billed.unusable && recalled.is_some()) || answered >= MAX_ANSWERS {
        active.journal_changed = true;
        return template.is_paid().then_some(Left::GivenUp);
    }
    let (sent_with, now) = active.runner.provider.sent_with(job);
    let sent_with = sent_with.or_else(|| recalled.as_ref().and_then(|job| job.entry.sent_with));
    let elsewhere = billed.handle.is_none() && Whose::of(sent_with, now) != Whose::Same;
    if billed.resend && !elsewhere {
        active.run.job_may_be_billed(job, &billed.key);
    }
    if billed.refused || !billed.answered {
        active.run.job_unanswered(job);
    }
    let mut shared = lock(&active.shared);
    let staged = shared.staging.get(&(active.seq, job)).and_then(|entry| entry.staged.clone()).filter(|_| billed.handle.is_none());
    let left = match &billed.handle {
        // Its charge can be decided only if there is one.
        Some(_) if billed.unusable => Left::Unusable,
        Some(_) if recalled.is_some() && template.estimate.is_some() => Left::Again,
        Some(_) => Left::Accepted,
        None if elsewhere => Left::LostForGood,
        None if billed.bills_again => Left::LostUnlessKnown,
        None => Left::Lost,
    };
    let (priced, paid) = (template.priced, template.is_paid());
    if !priced && billed.handle.is_none() {
        return None;
    }
    let handle = billed.handle.unwrap_or_else(|| template.handle.clone());
    let mut kept = Unfinished {
        entry: Submitted { key: billed.key, generation: 0, handle, staged, answered, sent_with, elsewhere, ..template },
        saved: false,
        run: active.seq,
    };
    // One with nothing to follow is saved for its key: asked under that, its provider answers with the job it
    // has. A batch none of whose items finished has no result to keep the keys in.
    kept.saved = priced && (kept.followable() || billed.resend);
    shared.keep_unfinished(kept);
    drop(shared);
    active.journal_changed = true;
    paid.then_some(left)
}

#[cfg(test)]
mod tests {
    use super::Left;
    use crate::run_jobs::{cause_of, says_may_be_billed, with_note, without_doubt};

    const NOTES: [Left; 7] = [Left::Accepted, Left::Again, Left::Unusable, Left::Lost, Left::LostUnlessKnown, Left::LostForGood, Left::GivenUp];

    /// A card reads from the reason whether it may claim that nothing was charged.
    #[test]
    fn every_note_about_an_unfinished_job_reads_as_maybe_billed() {
        for left in NOTES {
            for headless in [false, true] {
                assert!(says_may_be_billed(&format!("network error: no answer; {}", left.note(headless))), "{}", left.note(headless));
            }
        }
        assert!(!says_may_be_billed("rate limited: the provider asked to wait"));
    }

    /// What the adapters say of a job whose charge is open, and what is left of it once a person found that
    /// nothing was billed: why it failed, and neither the doubt nor advice on a result there isn't.
    #[test]
    fn a_failure_keeps_its_cause_and_loses_doubt_and_advice_once_its_charge_is_released() {
        let texts = [
            // The adapter's own advice, before the note's.
            (
                "Higgsfield already took a request under this run's key with other inputs, most likely an earlier attempt whose reply was lost. It may have been billed; check Higgsfield before running again",
                "Higgsfield already took a request under this run's key with other inputs, most likely an earlier attempt whose reply was lost",
            ),
            (
                "the Higgsfield request saved before NodeCraft closed is damaged, so it wasn't sent again; it may have been billed, so check Higgsfield before running it again",
                "the Higgsfield request saved before NodeCraft closed is damaged, so it wasn't sent again",
            ),
            (
                "Comfy Cloud already took a submission of this run, whose reply was lost; it may be running there. NodeCraft won't submit it twice: check your Comfy Cloud queue, or run the node again.",
                "Comfy Cloud already took a submission of this run, whose reply was lost.",
            ),
            (
                "the server doesn't have this prompt (was it restarted?). Its partner nodes may have spent comfy.org credits: check your Comfy account before you run it again",
                "the server doesn't have this prompt (was it restarted?)",
            ),
            (
                "the workflow was sent, but the server's answer was lost (no route). Its partner nodes may still run and spend comfy.org credits: look at the server's queue before you run it again",
                "the workflow was sent, but the server's answer was lost (no route)",
            ),
            (
                "the server closed the connection. It wasn't run again by itself, because its partner nodes may have spent comfy.org credits",
                "the server closed the connection. It wasn't run again by itself",
            ),
            // The cause after the doubt.
            (
                "the job has finished and may have been billed, but the workflow saved no files NodeCraft can use (skipped: a.exr)",
                "the workflow saved no files NodeCraft can use (skipped: a.exr)",
            ),
            // Advice on the cause stands before the doubt and stays.
            (
                "fal's safety checker withheld the image; change the prompt and run again. It may have been billed",
                "fal's safety checker withheld the image; change the prompt and run again",
            ),
            (
                "Stability AI's content filter withheld the result; change the prompt and run again. It may have been billed",
                "Stability AI's content filter withheld the result; change the prompt and run again",
            ),
            (
                "OpenAI audio refused or failed (HTTP 500); check the model, input and account; it may have been billed",
                "OpenAI audio refused or failed (HTTP 500); check the model, input and account",
            ),
            (
                "Higgsfield's reply to this Soul ID's training was lost and its list doesn't show the Soul ID yet. It may have been billed, so it wasn't sent again. Refresh option lists in a few minutes and look for it in SOUL 2's Soul ID picker, or on Higgsfield, before training again: a new run trains and bills a new one",
                "Higgsfield's reply to this Soul ID's training was lost and its list doesn't show the Soul ID yet",
            ),
            // What became of the request stays.
            (
                "fal's reply is unreadable; accepted request r-1; cancel outcome failed_busy; billing remains uncertain",
                "fal's reply is unreadable; accepted request r-1; cancel outcome failed_busy",
            ),
            (
                "invalid Replicate prediction fields; accepted prediction p-1: cancellation unconfirmed; prior billing remains uncertain",
                "invalid Replicate prediction fields; accepted prediction p-1: cancellation unconfirmed",
            ),
            (
                "the provider was asked to stop the job, but it hasn't ended, so it may still run and be billed",
                "the provider was asked to stop the job, but it hasn't ended",
            ),
        ];
        // The rest say why, then one of these.
        let doubts = [
            "it may have been billed",
            "it may still have been billed",
            "it may still be billed",
            "the request may have been billed",
            "the images may have been billed",
            "sent requests may have been billed",
            "the accepted prediction may have been billed",
            "the job has finished and may have been billed",
            "the job may still run and be billed",
            "the job may have been created",
            "a submitted generation may still run and be billed",
            "an accepted request may still be running or billed",
            "the original operation may have been processed",
            "prior processing or billing may be uncertain",
            "processing or billing may have occurred",
            "billing may be unresolved",
        ];
        let rest = doubts.map(|doubt| (format!("the request failed (HTTP 500): out of memory; {doubt}"), "the request failed (HTTP 500): out of memory"));
        let texts = texts.into_iter().map(|(said, cause)| (said.to_owned(), cause)).chain(rest);
        for (said, cause) in texts {
            // On its own, as the job list has it, and with the kind of failure and each note, as a card has it.
            assert_eq!(without_doubt(&said), cause);
            for (left, headless) in NOTES.into_iter().flat_map(|left| [(left, false), (left, true)]) {
                let reason = with_note(&format!("job failed: {said}"), left.note(headless));
                assert!(says_may_be_billed(&reason), "{reason}");
                let released = without_doubt(&reason);
                let known = format!("job failed: {}", cause.trim_end_matches('.'));
                let stopped = "; asking for it again didn't bring its result, so NodeCraft stopped asking";
                let after = released.strip_prefix(&known).unwrap_or_else(|| panic!("{reason}\n{released}"));
                let after = after.strip_prefix(". A").map_or_else(|| after.to_owned(), |after| format!("; a{after}"));
                assert!(after.trim_end_matches('.').is_empty() || left == Left::GivenUp && after.trim_end_matches('.') == stopped, "{reason}\n{released}");
                assert_eq!(cause_of(&released), cause_of("job failed: x"), "{released}");
                assert_eq!(without_doubt(&released), released, "said again");
            }
        }
    }
}
