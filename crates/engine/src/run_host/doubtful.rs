//! The cards with a job that was charged, or may have been, and kept no result for it (#163): what a bulk
//! "retry failed" leaves for a person. Kept apart from the listed jobs, which are cleared and make room,
//! until the card runs again or every such charge of it turns out never to have been billed.
use crate::run_jobs::{Billed, JobKey, JobView};
use nodecraft_exec::cost::{Charge, UsageLog};
use nodecraft_types::{CanvasId, NodeId, ProviderTarget};
use std::collections::{BTreeMap, BTreeSet};

type Card = (CanvasId, NodeId);

struct Job {
    /// The key it was charged under, where it is known: a decision about it is found by that.
    charged_as: Option<(ProviderTarget, String)>,
    /// Nobody knows yet whether it was charged.
    open: bool,
    /// [`JobView::may_have_been_charged`]: running it again may pay a second time for what it made.
    lost: bool,
}

#[derive(Default)]
pub(super) struct Doubtful {
    jobs: BTreeMap<Card, BTreeMap<JobKey, Job>>,
    /// The cards in `jobs` with a lost one, and those with an open one.
    cards: BTreeSet<Card>,
    open: BTreeSet<Card>,
    /// Cards all of whose such charges turned out never to have been billed, until they run again.
    cleared: BTreeSet<Card>,
}

impl Doubtful {
    pub(super) fn cards(&self) -> &BTreeSet<Card> {
        &self.cards
    }

    pub(super) fn open(&self) -> &BTreeSet<Card> {
        &self.open
    }

    pub(super) fn cleared(&self) -> &BTreeSet<Card> {
        &self.cleared
    }

    /// A card that runs again starts afresh: what its earlier jobs may have cost is past.
    pub(super) fn starts(&mut self, card: Card) {
        self.jobs.remove(&card);
        for cards in [&mut self.cards, &mut self.open, &mut self.cleared] {
            cards.remove(&card);
        }
    }

    /// Takes in a job that ended, before the list of jobs can drop it.
    pub(super) fn ended(&mut self, view: &JobView) {
        let (card, open, lost) = ((view.canvas, view.node), view.is_open_charge(), view.may_have_been_charged());
        if !open && !lost {
            return;
        }
        self.jobs.entry(card).or_default().insert(view.key, Job { charged_as: view.charged_as.clone(), open, lost });
        if lost {
            self.cards.insert(card);
        }
        if open {
            self.open.insert(card);
        }
        self.cleared.remove(&card);
    }

    /// Follows what `log` says of these jobs now, and what was noted from it on those still `listed`:
    /// drops the ones that were never billed. `generations`: every key one job may have been charged under.
    pub(super) fn settle<'a>(&mut self, log: &UsageLog, listed: impl Iterator<Item = &'a JobView>, generations: impl Fn(&str) -> Vec<String>) {
        if self.jobs.is_empty() {
            return;
        }
        let listed: BTreeMap<JobKey, Billed> = listed.map(|view| (view.key, view.billed())).collect();
        // For the jobs that aren't listed any more.
        let logged = |target: &ProviderTarget, base: &str| {
            let keys = generations(base);
            let charges: Vec<Charge> = keys.iter().filter_map(|key| log.charge_target(target, key)).map(|entry| entry.status).collect();
            match charges.as_slice() {
                [] if keys.iter().any(|key| log.is_decided(target, key)) => Billed::No,
                [] => Billed::Maybe,
                charges if charges.iter().all(|charge| *charge == Charge::Actual) => Billed::Yes,
                _ => Billed::Maybe,
            }
        };
        let (cards, open, cleared) = (&mut self.cards, &mut self.open, &mut self.cleared);
        self.jobs.retain(|card, jobs| {
            jobs.retain(|key, job| {
                let billed = match (listed.get(key), &job.charged_as) {
                    (Some(billed), _) => *billed,
                    (None, Some((target, base))) => logged(target, base),
                    (None, None) => return true,
                };
                job.open = billed == Billed::Maybe;
                billed != Billed::No
            });
            if jobs.values().any(|job| job.open) {
                open.insert(*card)
            } else {
                open.remove(card)
            };
            if !jobs.values().any(|job| job.lost) {
                cards.remove(card);
            }
            if jobs.is_empty() {
                cleared.insert(*card);
            }
            !jobs.is_empty()
        });
    }
}
