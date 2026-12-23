//! What was spent, added up by day, provider, model or project.
//!
//! Amounts are the log's exact ones and are only ever added within one currency. What isn't settled
//! stays apart from what is: a job still running is held at its estimate, one that may have been
//! billed is charged at it, and one whose price was never known has no amount, only a count. The
//! log keeps the totals of charges that left its list, but not their days or models; those are
//! given as an amount of their own, never spread over the rows.
use super::*;

/// What each row of a summary stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GroupBy {
    Day,
    Provider,
    Model,
    Project,
}

/// Charges recorded from `from_ms` (inclusive) to `to_ms` (exclusive), in milliseconds since the
/// Unix epoch; a missing end is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Period {
    pub from_ms: Option<u64>,
    pub to_ms: Option<u64>,
}

impl Period {
    pub(super) fn has(self, at_ms: u64) -> bool {
        self.from_ms.is_none_or(|from| at_ms >= from) && self.to_ms.is_none_or(|to| at_ms < to)
    }
}

/// What a row stands for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// Days since 1970-01-01, on the calendar the summary was asked for.
    Day(i64),
    Provider(String),
    Model {
        provider: String,
        model: String,
    },
    /// `None` for charges recorded before NodeCraft noted the project.
    Project(Option<ProjectId>),
}

/// Charges of one kind and currency.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Part {
    pub micros: u64,
    pub jobs: u64,
}

impl Part {
    fn add(&mut self, other: Self) {
        // The log refuses totals anywhere near overflow.
        self.micros = self.micros.saturating_add(other.micros);
        self.jobs = self.jobs.saturating_add(other.jobs);
    }
}

/// The charges of one row in one currency, by how sure their amount is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// What the provider said it charged, or a person found in its records.
    pub charged: Part,
    /// Finished jobs whose provider didn't say what they cost.
    pub estimated: Part,
    /// Jobs still running, held at their estimate.
    pub running: Part,
    /// Jobs that may have been billed, at their estimate, until a person decides.
    pub unresolved: Part,
}

impl Tally {
    fn add(&mut self, other: &Self) {
        self.charged.add(other.charged);
        self.estimated.add(other.estimated);
        self.running.add(other.running);
        self.unresolved.add(other.unresolved);
    }
    /// Everything budgets count.
    pub fn total(&self) -> Part {
        let mut total = Part::default();
        for part in [self.charged, self.estimated, self.running, self.unresolved] {
            total.add(part);
        }
        total
    }
}

/// One row: what was spent in each currency, never added together, and jobs without a price.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SummaryRow {
    pub amounts: BTreeMap<Currency, Tally>,
    /// Jobs that finished without anyone saying what they cost.
    pub unpriced: u64,
    /// Jobs without a price that may have been billed.
    pub unpriced_unresolved: u64,
}

impl SummaryRow {
    fn add(&mut self, other: &Self) {
        for (currency, tally) in &other.amounts {
            self.amounts.entry(*currency).or_default().add(tally);
        }
        self.unpriced = self.unpriced.saturating_add(other.unpriced);
        self.unpriced_unresolved = self.unpriced_unresolved.saturating_add(other.unpriced_unresolved);
    }
    /// All its jobs, with a price or without.
    pub fn jobs(&self) -> u64 {
        self.amounts.values().fold(self.unpriced.saturating_add(self.unpriced_unresolved), |jobs, tally| jobs.saturating_add(tally.total().jobs))
    }
    /// It stands for no job at all.
    pub fn is_empty(&self) -> bool {
        self.jobs() == 0
    }
}

/// A model whose provider has charged something else than was quoted, again and again: its price
/// in the catalog is probably out of date.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drift {
    pub provider: String,
    /// The catalog's id, as charged.
    pub model: String,
    /// The latest jobs compared, at most [`DRIFT_JOBS`].
    pub jobs: u64,
    /// How many of them were charged noticeably more or less.
    pub differing: u64,
    /// What those jobs were quoted at, and charged, together.
    pub quoted: Money,
    pub charged: Money,
}

/// Jobs of a model compared with their quotes, the latest first.
const DRIFT_JOBS: usize = 10;
/// Differing charges before a model is named: one or two can be anything.
const DRIFT_REPEATS: u64 = 3;
/// Models named at most.
const MAX_DRIFT: usize = 20;

/// Whether `charged` is more than a tenth away from `quoted`.
fn differs(quoted: Money, charged: Money) -> bool {
    u128::from(quoted.micros.abs_diff(charged.micros)) * 10 > u128::from(quoted.micros)
}

/// See [`UsageLog::summary`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Days in order; anything else by what it cost, most first.
    pub rows: Vec<(Group, SummaryRow)>,
    /// How many groups didn't fit the limit, and all of them together.
    pub more: usize,
    pub rest: SummaryRow,
    /// Every row, the rest included.
    pub total: SummaryRow,
    /// Charges that left the log's list and may belong to this period: their amounts count in
    /// budgets, but nothing says any more when, where or for what they were made.
    pub unlisted: BTreeMap<Currency, Money>,
    /// Jobs without a price that are no longer kept, likewise.
    pub unlisted_unpriced: u64,
    pub drift: Vec<Drift>,
}

impl UsageLog {
    /// Every charge the log can still tell apart, the open ones that left the list included, and
    /// whether its owner is uncertain (then it is never "still running").
    pub(super) fn counted(&self) -> impl Iterator<Item = (&UsageEntry, bool)> {
        self.entries()
            .map(|entry| (entry, self.ownership.is_uncertain(entry)))
            .chain(self.pending.values().map(|entry| (entry, self.ownership.is_uncertain(entry))))
            .chain(self.ownership.quarantined.values().map(|entry| (entry, true)))
    }

    /// What was spent in `period`, by `by`, in at most `limit` rows. `day_of` gives the day a time
    /// falls on, so that the days are the person's own. Read-only: budgets go by [`Self::spent`].
    pub fn summary(&self, period: Period, by: GroupBy, limit: usize, day_of: impl Fn(u64) -> i64) -> Summary {
        let group = |at_ms: u64, provider: &str, model: &str, project: Option<ProjectId>| match by {
            GroupBy::Day => Group::Day(day_of(at_ms)),
            GroupBy::Provider => Group::Provider(provider.to_owned()),
            GroupBy::Model => Group::Model { provider: provider.to_owned(), model: model.to_owned() },
            GroupBy::Project => Group::Project(project),
        };
        let mut groups: BTreeMap<Group, SummaryRow> = BTreeMap::new();
        let mut listed = Totals::new();
        for (entry, uncertain) in self.counted() {
            // The log refuses totals anywhere near overflow.
            let _ = add_to(&mut listed, entry.cost);
            if !period.has(entry.at_ms) {
                continue;
            }
            let row = groups.entry(group(entry.at_ms, &entry.provider, &entry.model, entry.project)).or_default();
            let tally = row.amounts.entry(entry.cost.currency).or_default();
            let part = match (entry.status, entry.basis) {
                (Charge::Actual, Some(Basis::Reported | Basis::Confirmed)) => &mut tally.charged,
                (Charge::Actual, Some(Basis::Measured) | None) => &mut tally.estimated,
                (Charge::Estimate, _) if !uncertain => &mut tally.running,
                (Charge::Estimate | Charge::Unresolved, _) => &mut tally.unresolved,
            };
            part.add(Part { micros: entry.cost.micros, jobs: 1 });
        }
        for job in self.unpriced().filter(|job| period.has(job.at_ms)) {
            let row = groups.entry(group(job.at_ms, &job.provider, &job.model, job.project)).or_default();
            let count = match job.outcome {
                UnpricedOutcome::Finished => &mut row.unpriced,
                UnpricedOutcome::Unknown => &mut row.unpriced_unresolved,
            };
            *count = count.saturating_add(1);
        }
        let mut total = SummaryRow::default();
        groups.values().for_each(|row| total.add(row));
        let mut rows: Vec<_> = groups.into_iter().collect();
        if by != GroupBy::Day {
            // Currencies aren't compared: the one most jobs were charged in goes first, the others
            // decide between equals.
            let mut order: Vec<_> = total.amounts.iter().map(|(currency, tally)| (std::cmp::Reverse(tally.total().jobs), *currency)).collect();
            order.sort_unstable();
            let cost = |row: &SummaryRow| -> Vec<u64> {
                order.iter().map(|(_, currency)| row.amounts.get(currency).map_or(0, |tally| tally.total().micros)).chain([row.jobs()]).collect()
            };
            // Stable: equal rows stay in their groups' order.
            rows.sort_by_cached_key(|(_, row)| std::cmp::Reverse(cost(row)));
        }
        // Of too many days the latest are kept.
        let cut = if by == GroupBy::Day { rows.len().saturating_sub(limit) } else { limit.min(rows.len()) };
        let (rows, others) = if by == GroupBy::Day {
            let kept = rows.split_off(cut);
            (kept, rows)
        } else {
            let others = rows.split_off(cut);
            (rows, others)
        };
        let mut rest = SummaryRow::default();
        others.iter().for_each(|(_, row)| rest.add(row));
        // What left the list is older than what is on it.
        let oldest = self.entries().next().map(|entry| entry.at_ms);
        let reaches_back = |oldest: Option<u64>| period.from_ms.is_none_or(|from| oldest.is_none_or(|oldest| from < oldest));
        let unlisted = if reaches_back(oldest) {
            let missing = |(currency, all): (Currency, Money)| {
                let micros = all.micros.saturating_sub(listed.get(&currency).map_or(0, |sum| sum.micros));
                (micros > 0).then(|| (currency, Money::new(currency, micros)))
            };
            self.reported_spent("").project.into_iter().filter_map(missing).collect()
        } else {
            Totals::new()
        };
        Summary {
            rows,
            more: others.len(),
            rest,
            total,
            unlisted,
            unlisted_unpriced: if reaches_back(self.unpriced().next().map(|job| job.at_ms)) { self.unpriced_dropped() } else { 0 },
            drift: self.drift(period),
        }
    }

    /// Models charged noticeably other than quoted at least [`DRIFT_REPEATS`] times among their
    /// latest [`DRIFT_JOBS`] jobs of `period` whose provider said what they cost, and in at least
    /// half of them.
    fn drift(&self, period: Period) -> Vec<Drift> {
        let mut models: BTreeMap<(&str, &str, Currency), Drift> = BTreeMap::new();
        let entries: Vec<&UsageEntry> = self.entries().filter(|entry| period.has(entry.at_ms) && entry.basis == Some(Basis::Reported)).collect();
        for entry in entries.into_iter().rev() {
            let Some(quoted) = entry.quoted.filter(|quoted| quoted.micros > 0) else { continue };
            let none = Money::zero(entry.cost.currency);
            let drift = models.entry((&entry.provider, &entry.model, entry.cost.currency)).or_insert_with(|| Drift {
                provider: entry.provider.clone(),
                model: entry.model.clone(),
                jobs: 0,
                differing: 0,
                quoted: none,
                charged: none,
            });
            if drift.jobs >= DRIFT_JOBS as u64 {
                continue;
            }
            drift.jobs = drift.jobs.saturating_add(1);
            if differs(quoted, entry.cost) {
                drift.differing = drift.differing.saturating_add(1);
                drift.quoted.micros = drift.quoted.micros.saturating_add(quoted.micros);
                drift.charged.micros = drift.charged.micros.saturating_add(entry.cost.micros);
            }
        }
        models.into_values().filter(|drift| drift.differing >= DRIFT_REPEATS && drift.differing.saturating_mul(2) >= drift.jobs).take(MAX_DRIFT).collect()
    }
}
