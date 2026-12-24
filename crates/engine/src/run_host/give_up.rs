//! Jobs of an earlier session that can't be followed any more: refused by their adapter, or their
//! plugin's grant is gone. Each ends like any other job that failed after it was sent: listed, told on its
//! card, its charge open until a person settles it, and said to be so.
use super::*;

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
    /// Gives up on a restored job: nothing asks for it any more. The next pump tells it ([`Self::tell_given_up`]).
    pub(super) fn give_up(&mut self, entry: Submitted, why: &str) {
        settle_unresolved(&self.budget, &entry);
        self.followed.lose(&entry);
        self.given_up.push((entry, format!("it couldn't be followed after a restart: {why}")));
        self.journal_changed = true;
        // Its card's next run buys anew, which the next quote has to say.
        lock(&self.journal).reconciled = true;
    }

    /// Lists the jobs given up on since the last pump and says why they ended.
    pub(super) fn tell_given_up(&mut self, session: &Session, notices: &mut Vec<RunNotice>) {
        for (entry, why) in std::mem::take(&mut self.given_up) {
            let reason = with_charge(&self.budget, &entry, why);
            let up_to = bounded(session, entry.target.adapter(), &entry.model);
            let view = JobView { state: JobState::Failed { reason: reason.clone(), cause: None }, ..self.resumes.never_followed(&entry, up_to) };
            keep_recent(&mut self.recent, &mut self.charged, std::iter::once(view));
            self.charges_open = true;
            notices.push(RunNotice::Failed { canvas: entry.canvas, node: entry.node, reason, unsent: false });
        }
    }
}
