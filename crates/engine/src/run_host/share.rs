//! The host's side of the spending the computer's NodeCraft programs share (#1239): it tells the
//! others what its usage log comes to whenever that changed, counts what they spent in the prices it
//! shows, and, in the app, takes the logs of programs that ended into its own. What a job may spend is
//! decided where it is reserved (`crate::jobs`); nothing here allows any.
use super::*;
use crate::spending::{HeldRecord, Outside, SharedSpending, Wait};

/// How often the others are looked at while nothing happens here.
const LOOK_EVERY_MS: u64 = 2_000;
/// The longest pause after others that failed.
const LOOK_AT_MOST_MS: u64 = 60_000;
/// A look that took long, as on a slow disk, is followed by a pause this many times as long.
const PAUSE: u64 = 50;

/// What was last heard and told.
#[derive(Default)]
pub(super) struct Shown {
    outside: Outside,
    /// The last runs of other programs, whose requests may have been charged without a result.
    last_runs: super::LastRuns,
    told: Option<Outside>,
    /// The log changed since it was told.
    changed: bool,
    next_look: u64,
    /// How many times in a row it couldn't be told; another program's turn isn't one.
    failed: u32,
}

impl RunHost {
    /// Holds runs to the caps together with every other program that spends through `shared`. Call
    /// after [`Self::open_journal`] and before [`Self::install`].
    pub fn share_spending(&mut self, shared: Arc<dyn SharedSpending>) {
        self.shared = Some(shared);
    }

    /// The others' common record, if there is one.
    pub(super) fn shared(&self) -> Option<&Arc<dyn SharedSpending>> {
        on_disk(self.shared.as_ref())
    }

    /// [`Self::share_spending`] for the app's window that keeps the run journal at `journal`, in the
    /// settings folder `settings`. `lost` says the journal wasn't there or couldn't be read. Where that
    /// can't be, this host counts as a program beside the app, and the error says why.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn share_app_spending(&mut self, settings: &std::path::Path, journal: &std::path::Path, lost: bool) -> Result<(), Error> {
        use crate::spending::record::SpendingRecord;
        let spent = Outside::of(&lock(&self.budget.log));
        match SpendingRecord::app(settings, journal, &spent, lost) {
            Ok(record) => {
                self.share_spending(Arc::new(record));
                Ok(())
            }
            Err(error) => {
                self.share_spending(Arc::new(SpendingRecord::window(settings)?));
                Err(error)
            }
        }
    }

    /// What other programs spent, as last heard: jobs still running there included.
    pub fn spent_elsewhere(&self) -> Outside {
        lock(&self.shown).outside.clone()
    }

    /// Hears what the others spent and which caps are saved, before prices are checked.
    pub(super) fn hear(&self) {
        let Some(shared) = self.shared() else { return };
        self.hear_caps();
        match shared.hold(Wait::Short).and_then(|record| record.others()) {
            Ok(outside) => lock(&self.shown).outside = outside,
            Err(error) => shared.trouble(&error.message),
        }
    }

    /// Hears what other programs sent last for each card, so that a price says what may already have been
    /// charged there. Once for each opened project: it reads whole logs.
    pub(super) fn hear_last_runs(&self) {
        let Some(shared) = self.shared() else { return };
        match shared.last_runs() {
            Ok(last_runs) => lock(&self.shown).last_runs = last_runs,
            Err(error) => shared.trouble(&error.message),
        }
    }

    /// Takes over the caps saved elsewhere. Whether that changed any.
    fn hear_caps(&self) -> bool {
        let Some(shared) = self.shared() else { return false };
        let now = lock(&self.budget.budgets).clone();
        // What can't be read refuses the job that would spend, and keeps the caps shown.
        let Some(caps) = shared.caps(&now).ok().filter(|caps| *caps != now) else { return false };
        *lock(&self.budget.budgets) = caps;
        true
    }

    /// Tells and hears if there is reason to, without waiting for another program. Returns whether
    /// the prices shown may have changed.
    pub(super) fn share(&mut self, changed: bool) -> bool {
        if self.shared().is_none() {
            return false;
        }
        let now = self.runtime.now_ms();
        {
            let mut shown = lock(&self.shown);
            shown.changed |= changed;
            // What can't be told is tried again, but not in every frame.
            if now < shown.next_look && (!shown.changed || shown.failed > 0) {
                return false;
            }
        }
        let capped = self.hear_caps();
        let news = self.exchange(Wait::No) || capped;
        let after = self.runtime.now_ms();
        let mut shown = lock(&self.shown);
        let pause = LOOK_EVERY_MS.checked_shl(shown.failed.saturating_sub(1).min(5)).map_or(LOOK_AT_MOST_MS, |pause| pause.min(LOOK_AT_MOST_MS));
        shown.next_look = after.saturating_add(pause.max(after.saturating_sub(now).saturating_mul(PAUSE)));
        drop(shown);
        news
    }

    /// The log changed outside a run: the next pump tells the others.
    pub(super) fn share_changed(&self) {
        lock(&self.shown).changed = true;
    }

    /// Tells the others the last of it, when the host shuts down.
    pub(super) fn share_last(&mut self) {
        lock(&self.shown).changed = true;
        self.exchange(Wait::Short);
    }

    fn exchange(&self, wait: Wait) -> bool {
        let Some(shared) = self.shared() else { return false };
        let record = match shared.hold(wait) {
            Ok(record) => record,
            Err(error) => {
                if error.kind != ErrorKind::Busy || wait != Wait::No {
                    let mut shown = lock(&self.shown);
                    shown.failed = shown.failed.saturating_add(1);
                    shared.trouble(&error.message);
                }
                return false;
            }
        };
        let taken = !shared.keeps_log() && self.take_in(record.as_ref());
        let mut shown = lock(&self.shown);
        let (told, empty) = {
            let log = lock(&self.budget.log);
            let changed = shown.changed || taken || shown.told.as_ref().is_none_or(|told| *told != Outside::of(&log));
            (changed.then(|| shared.told(&log)), log.is_empty())
        };
        // A program that spent nothing leaves no trace.
        if let Some(told) = told.filter(|_| !(empty && shared.keeps_log() && shown.told.is_none())) {
            match record.publish(&told) {
                Ok(()) => (shown.told, shown.changed, shown.failed) = (Some(told.spent), false, 0),
                Err(error) => {
                    shown.failed = shown.failed.saturating_add(1);
                    shared.trouble(&error.message);
                }
            }
        } else {
            (shown.changed, shown.failed) = (false, 0);
        }
        match record.others() {
            Ok(outside) if outside != shown.outside => {
                shown.outside = outside;
                true
            }
            Ok(_) => taken,
            Err(error) => {
                shared.trouble(&error.message);
                taken
            }
        }
    }

    /// Takes the logs of programs that ended into this one's: saved first, then told, and only then
    /// let go of there. Stopped in between, the same charges are found again and count once.
    fn take_in(&self, record: &dyn HeldRecord) -> bool {
        let Some(shared) = self.shared() else { return false };
        let mut taken = false;
        for (id, log) in record.left() {
            let kept = |journal: &Shared| {
                if journal.store().is_none() || journal.closing {
                    return Err(Error::new(ErrorKind::Unsupported, "there is no run journal to keep it in"));
                }
                Ok(())
            };
            let took = keep_decision(&self.journal, &self.budget.log, 0, kept, |_| false, |usage, _| usage.take_over(&log).map(|new| json!(new)));
            let told = shared.told(&lock(&self.budget.log));
            match took.and_then(|_| record.publish(&told)) {
                Ok(()) => {
                    record.forget(&id);
                    lock(&self.shown).told = Some(told.spent);
                    taken = true;
                }
                Err(error) => {
                    shared.trouble(&format!("what another NodeCraft program spent wasn't taken over: {}", error.message));
                    break;
                }
            }
        }
        taken
    }

    /// The keys of `accounts` were replaced or removed. A request whose reply was
    /// lost before is asked for under the key it had, and another account doesn't know that: its card's
    /// next run buys a new one, with a charge of its own, and `run.quote` says so.
    pub fn keys_replaced(&mut self, session: &mut Session, accounts: &[String]) {
        let recalled = self.runs.iter_mut().flat_map(|active| active.recalled.values_mut().map(|job| &mut job.entry));
        let followed = self.resumes.live.values_mut().map(|(entry, _)| entry);
        self.journal_changed |= lock(&self.journal).keys_replaced(accounts, recalled.chain(followed).chain(&mut self.parked));
        // Nothing waits for its project or its provider any more: a person may decide its charge at once.
        let (elsewhere, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.parked).into_iter().partition(Submitted::is_elsewhere);
        self.parked = waiting;
        for entry in elsewhere {
            self.give_up_unasked(entry);
        }
        self.publish_following();
        self.refresh_budget(session);
    }

    /// Puts the budget, and what others spent, where quotes read them.
    pub(super) fn refresh_budget(&self, session: &mut Session) {
        session.swap_resource(Some(self.spent_elsewhere()));
        refresh(session, &self.budget);
        let elsewhere = lock(&self.shown).last_runs.clone();
        let again = {
            let shared = lock(&self.journal);
            let followed = self.resumes.live.values().map(|(entry, _)| entry).chain(&self.parked);
            let kept = shared.unfinished.iter().map(|job| &job.entry).chain(followed).filter(|entry| !entry.is_elsewhere());
            MayPayAgain::of(&lock(&self.budget.log), session.document().id(), kept, &elsewhere)
        };
        session.swap_resource(Some(again));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spending::tests::Fake;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[derive(Default)]
    struct Clock(AtomicU64);
    impl Runtime for Clock {
        fn spawn(&self, _: nodecraft_exec::driver::TaskFuture<()>) {}
        fn sleep(&self, _: u64) -> nodecraft_exec::driver::TaskFuture<()> {
            Box::pin(async {})
        }
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    /// The window asks in every frame: a disk that can't be written isn't tried in each of them.
    #[test]
    fn what_cant_be_told_is_tried_again_after_a_growing_pause() {
        let clock = Arc::new(Clock::default());
        let budget = JobBudget { log: Default::default(), budgets: Default::default(), session: "share".into(), wall_clock_ms: Arc::new(|| 0) };
        let mut host = RunHost::new(clock.clone(), budget);
        let shared = Fake::new();
        *shared.fails.lock().unwrap() = Some("write");
        host.share_spending(shared.clone());
        let tried = || shared.troubles.lock().unwrap().len();
        let mut at = Vec::new();
        for now in (0..200_000).step_by(100) {
            clock.0.store(now, Ordering::SeqCst);
            let before = tried();
            host.share(now == 0);
            if tried() > before {
                at.push(now);
            }
        }
        assert_eq!(at, [0, 2_000, 6_000, 14_000, 30_000, 62_000, 122_000, 182_000]);
        // Once it can be, it is told, and the next change goes out at once.
        *shared.fails.lock().unwrap() = None;
        clock.0.store(242_000, Ordering::SeqCst);
        host.share(false);
        assert_eq!(shared.told.lock().unwrap().len(), 1);
        clock.0.store(242_001, Ordering::SeqCst);
        host.share(true);
        assert_eq!(shared.told.lock().unwrap().len(), 2);
    }

    /// Prices shown here follow the caps another window saves, without this one being touched.
    #[test]
    fn caps_saved_elsewhere_are_heard_of_in_time_and_only_once() {
        let clock = Arc::new(Clock::default());
        let budget = JobBudget { log: Default::default(), budgets: Default::default(), session: "share".into(), wall_clock_ms: Arc::new(|| 0) };
        let mut host = RunHost::new(clock.clone(), budget.clone());
        let shared = Fake::new();
        host.share_spending(shared.clone());
        assert!(!host.share(true));
        let caps = Budgets { project: Some(nodecraft_types::Money::new(nodecraft_types::Currency::USD, 7)), ..Budgets::default() };
        *shared.caps.lock().unwrap() = Some(Ok(caps.clone()));
        clock.0.store(1_000, Ordering::SeqCst);
        assert!(!host.share(false), "not in every frame");
        clock.0.store(2_000, Ordering::SeqCst);
        assert!(host.share(false), "prices are checked again");
        assert_eq!(*budget.budgets.lock().unwrap(), caps);
        clock.0.store(4_000, Ordering::SeqCst);
        assert!(!host.share(false));
        // What can't be read leaves the ones that were known.
        *shared.caps.lock().unwrap() = Some(Err(Error::new(ErrorKind::Budget, "damaged")));
        clock.0.store(6_000, Ordering::SeqCst);
        assert!(!host.share(false));
        assert_eq!(*budget.budgets.lock().unwrap(), caps);
    }
}
