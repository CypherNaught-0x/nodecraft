//! Jobs of an earlier session that can't be followed any more: refused by their adapter, or their
//! plugin's grant is gone. Each ends like any other job that failed after it was sent: listed, told on its
//! card, its charge open until a person settles it, and said to be so.
use super::*;
use crate::key_marks::{KeyMark, Whose};

/// A restored job that ended, until the next pump tells it.
pub(super) struct GivenUp {
    pub(super) entry: Submitted,
    pub(super) why: Why,
}

pub(super) enum Why {
    /// A person stopped it before.
    Stopped,
    Failed(String),
}

/// Why a request whose reply was lost isn't asked for again with the key in use now.
pub(super) const ANOTHER_KEY: &str = "its provider's key or address was changed since it was sent";
const UNKNOWN_KEY: &str = "NodeCraft can't tell whether it was sent from the account whose key is in use now";
const NO_KEY: &str = "its provider's key was removed since it was sent";

/// The key a provider has now.
#[derive(Clone, Copy)]
pub(super) enum KeyNow {
    /// With its mark, if there is one.
    Holds(Option<KeyMark>),
    Removed,
}

/// Why `entry` can't be asked for with `key`; `None` when it can.
pub(super) fn not_asked(entry: &Submitted, key: KeyNow) -> Option<&'static str> {
    match key {
        KeyNow::Removed => entry.is_lost().then_some(NO_KEY),
        KeyNow::Holds(mark) => match entry.whose(mark) {
            Whose::Same => None,
            Whose::Another => Some(ANOTHER_KEY),
            Whose::Unknown => Some(UNKNOWN_KEY),
        },
    }
}

/// What the failure of a restored job has to say of its charge. Call once the runner has let go of it,
/// so that the usage log has what became of its reservation.
pub(super) fn charge_note(budget: &JobBudget, entry: &Submitted) -> &'static str {
    if !entry.is_paid() {
        return "";
    }
    let key = entry.sent_key();
    let log = lock(&budget.log);
    match log.charge_target(&entry.target, &key).map(|charge| charge.status) {
        Some(Charge::Actual) => "; it was charged",
        None if log.is_decided(&entry.target, &key) => "",
        _ => "; it may have been charged",
    }
}

/// `reason` with [`charge_note`], unless it leaves the charge open in its own words.
pub(super) fn with_charge(budget: &JobBudget, entry: &Submitted, reason: String) -> String {
    if crate::run_jobs::says_may_be_billed(&reason) { reason } else { reason + charge_note(budget, entry) }
}

impl RunHost {
    /// Lets go of the requests to `target` that wait although their reply was lost and `key` isn't the one
    /// they were sent with, whichever project they are of: nothing can settle them but a person, who may do
    /// so at once.
    pub(super) fn leave_elsewhere(&mut self, target: &nodecraft_types::ProviderTarget, key: KeyNow) {
        let mut gone = Vec::new();
        for entry in std::mem::take(&mut self.parked) {
            match not_asked(&entry, key).filter(|_| entry.target == *target) {
                Some(why) => gone.push((entry, why)),
                None => self.parked.push(entry),
            }
        }
        // Quotes say what becomes of them.
        lock(&self.journal).reconciled |= !gone.is_empty();
        for (mut entry, why) in gone {
            entry.elsewhere = true;
            self.give_up_unasked(entry, why);
        }
    }

    /// Gives up on a restored job: nothing asks for it any more. The next pump tells it ([`Self::tell_given_up`]).
    pub(super) fn give_up(&mut self, entry: Submitted, why: &str) {
        leave_open(&self.budget, &entry);
        self.followed.lose(&entry);
        self.given_up.push(GivenUp { entry, why: Why::Failed(format!("it couldn't be followed after a restart: {why}")) });
        self.journal_changed = true;
        // Its card's next run buys anew, which the next quote has to say.
        lock(&self.journal).reconciled = true;
    }

    /// Lists the jobs given up on since the last pump and says why they ended.
    pub(super) fn tell_given_up(&mut self, session: &Session, notices: &mut Vec<RunNotice>) {
        for GivenUp { entry, why } in std::mem::take(&mut self.given_up) {
            let up_to = bounded(session, entry.target.adapter(), &entry.model);
            let (view, notice) = match why {
                Why::Stopped => (self.resumes.never_followed(&entry, up_to), RunNotice::Cancelled { canvas: entry.canvas, node: entry.node }),
                Why::Failed(why) => {
                    let reason = with_charge(&self.budget, &entry, why);
                    let state = JobState::Failed { reason: reason.clone(), cause: None };
                    let notice = RunNotice::Failed { canvas: entry.canvas, node: entry.node, reason, unsent: false };
                    (JobView { state, ..self.resumes.never_followed(&entry, up_to) }, notice)
                }
            };
            keep_recent(&mut self.recent, &mut self.charged, std::iter::once(view));
            self.charges_open = true;
            notices.push(notice);
        }
    }
}
