//! What NodeCraft's programs on one computer spend together (#1239).
//!
//! The desktop app keeps its usage log in its run journal, which only it may write. `nodecraft-cli`
//! and the app's further windows spend against the same saved caps, so each tells the others what it
//! spent in a folder of the settings: [`SharedSpending`] is that folder as the run host sees it, and
//! [`record::SpendingRecord`] the folder itself. A priced job is checked and written down while the
//! folder's lock is held, so two programs can never both take the last of a budget. A host without one
//! (the browser, tests) counts only itself.
use nodecraft_exec::cost::{Budgets, Spent, UsageLog};
use nodecraft_types::{Currency, Error, Money, ProjectId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[cfg(not(target_arch = "wasm32"))]
pub mod record;

pub use crate::run_host::LastRuns;

/// How the name of a session begins whose runs are the parts of one, such as the rows of a batch: a later
/// row says nothing of what became of an earlier one.
pub const ONE_RUN: &str = "cli-batch-";

type Totals = BTreeMap<Currency, Money>;

/// What programs spent: everything, and each project's own part of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outside {
    #[serde(default)]
    pub total: Totals,
    #[serde(default)]
    pub projects: BTreeMap<ProjectId, Totals>,
}

/// `into` with `more` added; past what fits it stays at the most there is, so a cap still holds.
fn add(into: &mut Totals, more: &Totals) {
    for (currency, money) in more {
        let sum = into.entry(*currency).or_insert_with(|| Money::zero(*currency));
        sum.micros = sum.micros.saturating_add(money.micros);
    }
}

impl Outside {
    /// What `log` records.
    pub fn of(log: &UsageLog) -> Self {
        let (total, projects) = log.totals();
        Self { total, projects }
    }
    pub fn add(&mut self, more: &Self) {
        add(&mut self.total, &more.total);
        for (project, totals) in &more.projects {
            add(self.projects.entry(*project).or_default(), totals);
        }
    }
    /// Whether nothing was spent.
    pub fn is_nothing(&self) -> bool {
        self.total.values().all(|money| money.micros == 0)
    }
    /// Counts this in `spent`, whose [`Spent::this_project`] is `project`'s.
    pub fn count_in(&self, spent: &mut Spent, project: Option<ProjectId>) {
        add(&mut spent.project, &self.total);
        if let Some(totals) = project.and_then(|project| self.projects.get(&project)) {
            add(&mut spent.this_project, totals);
        }
    }
}

/// What a program tells the others about what it spent.
pub struct Told {
    pub spent: Outside,
    /// Its whole usage log, from a program that has no run journal to keep it in.
    pub log: Option<UsageLog>,
}

/// How long to wait for another program to be done with the record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// Not at all: it is asked again soon.
    No,
    /// A moment: the program is quitting, or a price is shown.
    Short,
    /// As long as it can take on a slow disk: money depends on it.
    Long,
}

/// The programs' common record. `Send + Sync`: jobs reserve on their own threads.
pub trait SharedSpending: Send + Sync {
    /// Takes the record for this program alone until the answer is dropped. Never call it while
    /// holding the usage log's or the journal's lock.
    fn hold(&self, wait: Wait) -> Result<Box<dyn HeldRecord + '_>, Error>;
    /// Whether [`Told::log`] is wanted.
    fn keeps_log(&self) -> bool;
    /// Whether this program wrote something down already, which others go by until it writes again.
    fn wrote(&self) -> bool;
    /// The caps that hold now, given those the host was last told; an error refuses paid work.
    fn caps(&self, now: &Budgets) -> Result<Budgets, Error> {
        Ok(now.clone())
    }
    /// What other programs sent last for each card, as far as they still know it. Changes nothing, and an error
    /// means it isn't known.
    fn last_runs(&self) -> Result<LastRuns, Error> {
        Ok(LastRuns::default())
    }
    /// Keeps `problem` for whoever runs the program: spending wasn't written down.
    fn trouble(&self, problem: &str);
    /// What to tell the others about `log`.
    fn told(&self, log: &UsageLog) -> Told {
        Told { spent: Outside::of(log), log: self.keeps_log().then(|| log.clone()) }
    }
}

/// The record while this program alone may read and write it.
pub trait HeldRecord {
    /// What every other program spent. An error means it isn't known, never that it is nothing.
    fn others(&self) -> Result<Outside, Error>;
    /// Writes down what this program spent.
    fn publish(&self, told: &Told) -> Result<(), Error>;
    /// The logs of programs that ended or crashed, for the app to take into its own.
    fn left(&self) -> Vec<(String, UsageLog)>;
    /// Lets go of one, once its charges are saved elsewhere.
    fn forget(&self, id: &str);
}

/// A record that can't be used, for tests of what is refused then.
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    pub(crate) struct Fake {
        pub others: Mutex<Outside>,
        pub told: Mutex<Vec<Outside>>,
        /// Fails to be held, read, or written.
        pub fails: Mutex<Option<&'static str>>,
        pub troubles: Mutex<Vec<String>>,
        pub left: Mutex<Vec<(String, UsageLog)>>,
        pub caps: Mutex<Option<Result<Budgets, Error>>>,
    }
    impl Fake {
        pub fn new() -> Arc<Self> {
            Arc::default()
        }
        fn check(&self, what: &str) -> Result<(), Error> {
            match *self.fails.lock().unwrap() {
                Some(fails) if fails == what => Err(Error::new(nodecraft_types::ErrorKind::Internal, format!("it can't {what}"))),
                _ => Ok(()),
            }
        }
    }
    impl SharedSpending for Fake {
        fn hold(&self, _: Wait) -> Result<Box<dyn HeldRecord + '_>, Error> {
            self.check("hold")?;
            Ok(Box::new(self))
        }
        fn keeps_log(&self) -> bool {
            false
        }
        fn wrote(&self) -> bool {
            !self.told.lock().unwrap().is_empty()
        }
        fn caps(&self, now: &Budgets) -> Result<Budgets, Error> {
            self.caps.lock().unwrap().clone().unwrap_or_else(|| Ok(now.clone()))
        }
        fn trouble(&self, problem: &str) {
            self.troubles.lock().unwrap().push(problem.into());
        }
    }
    impl HeldRecord for &Fake {
        fn others(&self) -> Result<Outside, Error> {
            self.check("read")?;
            Ok(self.others.lock().unwrap().clone())
        }
        fn publish(&self, told: &Told) -> Result<(), Error> {
            self.check("write")?;
            self.told.lock().unwrap().push(told.spent.clone());
            Ok(())
        }
        fn left(&self) -> Vec<(String, UsageLog)> {
            self.left.lock().unwrap().clone()
        }
        fn forget(&self, id: &str) {
            self.left.lock().unwrap().retain(|(left, _)| left != id);
        }
    }

    #[test]
    fn what_others_spent_counts_in_full_and_never_wraps() {
        let usd = |micros| Totals::from([(Currency::USD, Money::new(Currency::USD, micros))]);
        let (mine, theirs) = (ProjectId::from_bytes([1; 16]), ProjectId::from_bytes([2; 16]));
        let mut outside = Outside { total: usd(30), projects: [(mine, usd(10)), (theirs, usd(20))].into() };
        assert!(Outside::default().is_nothing() && !outside.is_nothing());
        let mut spent = Spent { session: usd(1), project: usd(5), this_project: usd(2) };
        outside.count_in(&mut spent, Some(mine));
        assert_eq!((spent.session, spent.project, spent.this_project), (usd(1), usd(35), usd(12)));
        outside.add(&Outside { total: usd(u64::MAX), projects: BTreeMap::new() });
        assert_eq!(outside.total, usd(u64::MAX));
    }
}
