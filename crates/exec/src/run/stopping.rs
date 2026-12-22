//! Stopping part of a run, or all of it. A stopped card stays stopped for the run: none of its
//! steps is started any more, and neither is any card that waits on it, however far down. What is
//! out already is the host's to cancel ([`Run::is_stopped`] says whose new jobs not to send); a job
//! that finishes anyway still counts for its own step, but unlocks nothing.

use super::{Progress, Run, Status};
use crate::scheduler::JobId;
use nodecraft_types::NodeId;
use std::collections::{BTreeMap, BTreeSet};

/// The cards still to do in a run, a technique's steps counted as its card's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CardsLeft {
    /// Cards no job was handed out for yet: they wait for another card's result.
    pub waiting: BTreeSet<NodeId>,
    /// Cards with jobs out that something still to be started waits for: another card, or a
    /// technique's own next step.
    pub holding: BTreeSet<NodeId>,
}

impl Run {
    /// Stops `card` for the rest of the run, with every card that waits on it; `reason` says why,
    /// as [`Run::job_cancelled`]'s does. Nothing for a card that isn't in the run or has ended.
    pub fn stop_card(&mut self, card: NodeId, reason: &str) -> Progress {
        let mut open: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
        for (id, _) in self.steps.iter().filter(|(_, state)| matches!(state.status, Status::Waiting(_) | Status::Running(_))) {
            open.entry(self.owner(*id)).or_default().push(*id);
        }
        let mut cards = BTreeSet::new();
        let mut queue = vec![card];
        while let Some(card) = queue.pop() {
            let Some(steps) = open.get(&card) else { continue };
            if !cards.insert(card) {
                continue;
            }
            let after = steps.iter().filter_map(|step| self.steps.get(step)).flat_map(|state| &state.dependents);
            queue.extend(after.map(|next| self.owner(*next)));
        }
        let steps: Vec<NodeId> = cards.iter().filter_map(|card| open.get(card)).flatten().copied().collect();
        self.stopped.extend(cards);
        self.stop_waiting(steps, reason)
    }

    /// Stops every card for the rest of the run.
    pub fn stop_all(&mut self, reason: &str) -> Progress {
        self.stopped_all = true;
        let steps = self.steps.keys().copied().collect();
        self.stop_waiting(steps, reason)
    }

    /// Ends those of `steps` that haven't started.
    fn stop_waiting(&mut self, steps: Vec<NodeId>, reason: &str) -> Progress {
        self.cancel_reason = Some(reason.to_owned());
        let mut progress = Progress::default();
        for step in steps {
            let Some(state) = self.steps.get_mut(&step).filter(|state| matches!(state.status, Status::Waiting(_))) else { continue };
            state.status = Status::Failed;
            self.open_steps = self.open_steps.saturating_sub(1);
            progress.stopped.push(step);
        }
        self.outward(progress)
    }

    /// Whether `card` was stopped, itself or with a card it waits on: no new job of it is sent.
    pub fn is_stopped(&self, card: NodeId) -> bool {
        self.stopped_all || self.stopped.contains(&card)
    }

    /// Whether cancelling `job` ends its step: no other item or variation of the step has jobs of
    /// its own to go on with.
    pub fn ends_step(&self, job: JobId) -> bool {
        let Some(state) = self.jobs.get(&job).and_then(|of| self.steps.get(&of.step)) else { return false };
        let groups = if state.job_variants.is_empty() { &state.job_items } else { &state.job_variants };
        // Empty: the step's jobs stand or fall together.
        groups.first() == groups.last()
    }

    /// Which cards are still to do.
    pub fn cards_left(&self) -> CardsLeft {
        let mut left = CardsLeft::default();
        let mut begun = BTreeSet::new();
        // A technique card's own step only gathers what its steps made: nothing worth waiting for.
        let gathers: BTreeSet<NodeId> = self.inner.values().copied().collect();
        let mut awaited = Vec::new();
        for (id, state) in &self.steps {
            if !state.jobs.is_empty() {
                begun.insert(self.owner(*id));
            }
            if matches!(state.status, Status::Waiting(_)) {
                left.waiting.insert(self.owner(*id));
                if !gathers.contains(id) {
                    awaited.push(*id);
                }
            }
        }
        left.waiting.retain(|card| !begun.contains(card));
        let mut seen: BTreeSet<NodeId> = awaited.iter().copied().collect();
        while let Some(id) = awaited.pop() {
            for before in self.steps.get(&id).into_iter().flat_map(|state| &state.step.after) {
                if seen.insert(*before) {
                    awaited.push(*before);
                }
            }
        }
        let running = seen.into_iter().filter(|id| self.is_running(*id));
        left.holding = running.map(|id| self.owner(id)).collect();
        left
    }

    /// The cards that come right after each card in this run.
    pub fn card_order(&self) -> BTreeMap<NodeId, BTreeSet<NodeId>> {
        let mut order: BTreeMap<NodeId, BTreeSet<NodeId>> = BTreeMap::new();
        for (id, state) in &self.steps {
            let card = self.owner(*id);
            let after = state.dependents.iter().map(|next| self.owner(*next)).filter(|next| *next != card);
            order.entry(card).or_default().extend(after);
        }
        order
    }

    /// A job id no job of this run has or will have, for a host that shows a card that never got
    /// a job.
    pub fn spare_job_id(&mut self) -> Option<JobId> {
        let id = self.next_job;
        self.next_job = id.checked_add(1)?;
        Some(JobId(id))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{C, RUN, drive, id, kinds, opts, plan_of, project};
    use super::super::{Run, RunLimits};
    use super::{CardsLeft, Progress};
    use nodecraft_types::Value;
    use std::collections::BTreeSet;

    /// 1 → 2 → 3 → 4, and 5 → 6 beside them; jobs of 2 and 6 are out.
    fn started() -> (Run, Progress) {
        let p = project(
            &[(1, "source.text", "fox"), (2, "test.join", ""), (3, "test.join", ""), (4, "test.join", ""), (5, "source.text", "owl"), (6, "test.join", "")],
            &[(1, "out", 2, 0), (2, "out", 3, 0), (3, "out", 4, 0), (5, "out", 6, 0)],
        );
        Run::start(&plan_of(&p, &[2, 3, 4, 6]), C, p.canvases().get(&C).unwrap(), &kinds(), opts(RUN, 1, RunLimits::default())).unwrap()
    }

    #[test]
    fn a_stopped_card_unlocks_nothing_and_the_others_carry_on() {
        let kinds = kinds();
        let (mut run, first) = started();
        assert_eq!(run.cards_left(), CardsLeft { waiting: [id(3), id(4)].into(), holding: [id(2)].into() });
        assert_eq!(run.card_order().get(&id(2)), Some(&[id(3)].into()));
        let progress = run.stop_card(id(2), "cancelled");
        assert_eq!((progress.stopped.as_slice(), progress.failed.len()), ([id(3), id(4)].as_slice(), 0), "stopped, not failed");
        assert!([2, 3, 4].iter().all(|n| run.is_stopped(id(*n))) && !run.is_stopped(id(6)));
        assert_eq!(run.cards_left(), CardsLeft::default());
        assert_eq!(run.stop_card(id(2), "cancelled"), Progress::default(), "asking twice says nothing new");
        // Both jobs finish: 2's result counts, and nothing more is handed out.
        let (finished, failed, jobs) = drive(&mut run, &kinds, first, &BTreeSet::new());
        assert_eq!(finished.iter().map(|result| result.node).collect::<BTreeSet<_>>(), [id(2), id(6)].into());
        assert_eq!((failed.len(), jobs.len(), run.is_finished()), (0, 2, true));
        assert_eq!(run.stop_card(id(2), "cancelled"), Progress::default(), "a card that ended has nothing to stop");
    }

    #[test]
    fn a_waiting_card_is_stopped_without_touching_what_it_waits_for() {
        let kinds = kinds();
        let (mut run, first) = started();
        assert_eq!(run.stop_card(id(4), "cancelled").stopped, [id(4)]);
        assert_eq!(run.stop_card(id(9), "cancelled"), Progress::default(), "not in the run");
        let (finished, failed, _) = drive(&mut run, &kinds, first, &BTreeSet::new());
        assert_eq!(finished.iter().map(|result| result.node).collect::<BTreeSet<_>>(), [id(2), id(3), id(6)].into());
        assert!(failed.is_empty() && run.is_finished());
    }

    #[test]
    fn stopping_everything_ends_the_run_with_its_jobs() {
        let kinds = kinds();
        let (mut run, first) = started();
        assert_eq!(run.stop_all("cancelled").stopped, [id(3), id(4)]);
        let mut ended = Progress::default();
        for job in &first.jobs {
            ended.absorb(run.job_cancelled(&kinds, job.id, "cancelled"));
        }
        assert_eq!(ended.failed.iter().map(|failure| failure.reason.as_str()).collect::<Vec<_>>(), ["cancelled"; 2]);
        assert!(ended.jobs.is_empty() && ended.stopped.is_empty() && run.is_finished());
    }

    /// What waits on a cancelled job is stopped with it, not failed; an id handed to a host for a
    /// card without a job is never a job's.
    #[test]
    fn what_waits_on_a_cancelled_job_is_stopped() {
        let kinds = kinds();
        let (mut run, first) = started();
        let spare = run.spare_job_id().unwrap();
        assert!(first.jobs.iter().all(|job| job.id != spare && run.ends_step(job.id)));
        assert!(!run.ends_step(spare));
        let job = first
            .jobs
            .iter()
            .find(|job| matches!(run.work(job.id), Some(nodecraft_nodes::JobSpec::Source { value: Value::Text(text), .. }) if text == "(fox)"))
            .unwrap();
        let progress = run.job_cancelled(&kinds, job.id, "cancelled");
        assert_eq!(progress.failed.iter().map(|failure| failure.node).collect::<Vec<_>>(), [id(2)]);
        assert_eq!(progress.stopped, [id(3), id(4)]);
    }
}
