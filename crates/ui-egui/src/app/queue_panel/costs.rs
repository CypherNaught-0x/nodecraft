//! What the queue says jobs cost: the settled charge once the usage log has one, the run's estimate
//! until then. A job that may have been billed is never shown as refunded or free, and an amount nobody
//! but NodeCraft stands for is called an estimate. A row says each thing once: the price column how
//! much, and [`status`] that nobody knows yet whether it was billed.
use super::is_open;
use crate::controls;
use nodecraft_engine::run_jobs::{JobCharge, JobState, JobView};
use nodecraft_exec::cost::format_money;
use nodecraft_types::{Currency, Money};
use std::collections::BTreeMap;

/// Which jobs the panel lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Filter {
    #[default]
    All,
    Running,
    Failed,
    Unresolved,
}

impl Filter {
    pub(super) const ALL: [(Self, &str); 4] = [(Self::All, "All"), (Self::Running, "Running"), (Self::Failed, "Failed"), (Self::Unresolved, "Unresolved")];

    pub(super) fn has(self, view: &JobView) -> bool {
        match self {
            Self::All => true,
            Self::Running => !view.state.is_final(),
            Self::Failed => matches!(view.state, JobState::Failed { .. }),
            Self::Unresolved => is_open(view),
        }
    }

    /// The filters worth offering for `jobs`, which part them: with `chosen`, so that it can be left
    /// again once its last job is gone.
    pub(super) fn offered(jobs: &[JobView], chosen: Self) -> Vec<(Self, &'static str)> {
        let parts = |filter: Self| {
            let count = jobs.iter().filter(|view| filter.has(view)).count();
            count > 0 && count < jobs.len()
        };
        let offered: Vec<_> = Self::ALL.into_iter().filter(|(filter, _)| *filter == Self::All || *filter == chosen || parts(*filter)).collect();
        if offered.len() > 1 { offered } else { Vec::new() }
    }

    /// What an empty list says.
    pub(super) fn nothing(self) -> &'static str {
        match self {
            Self::All => "No jobs",
            Self::Running => "Nothing is running",
            Self::Failed => "No job failed",
            Self::Unresolved => "No job may still be billed",
        }
    }
}

/// The price column.
pub(super) fn price(view: &JobView) -> String {
    if view.skipped {
        return "Not charged".into();
    }
    if view.paid_before {
        return "Paid before".into();
    }
    if view.provider.is_none() {
        return controls::FREE.into();
    }
    let estimate = view.estimate.map(|estimate| guess(view, estimate));
    if let Some(charge) = view.charge {
        match charge {
            JobCharge { moved: true, .. } => return "With its newer job".into(),
            JobCharge { released: true, .. } => return "Not charged".into(),
            JobCharge { settled: Some(settled), reported: true, .. } => return format!("{} charged", format_money(settled)),
            JobCharge { settled: Some(settled), .. } => return guess(view, settled),
            JobCharge { unresolved: Some(unresolved), .. } if view.state.is_final() => return guess(view, unresolved),
            _ => {}
        }
    }
    match (&view.state, estimate) {
        // Its provider asks nothing for it, as a ComfyUI on this computer doesn't.
        _ if !view.priced => controls::FREE.into(),
        (JobState::Cancelled | JobState::Failed { .. }, _) if !is_open(view) && !view.may_have_been_charged() => "Not charged".into(),
        (_, Some(estimate)) => estimate,
        (_, None) => "Unpriced".into(),
    }
}

/// `amount` as a figure of NodeCraft's own: a bound where the job's price is one and nothing
/// measured it, and free where the job was admitted at nothing.
fn guess(view: &JobView, amount: Money) -> String {
    if amount.micros == 0 && view.estimate == Some(amount) {
        return controls::FREE.into();
    }
    let amount_words = format_money(amount);
    if view.up_to && view.estimate == Some(amount) { format!("Up to {amount_words}") } else { format!("{amount_words} est.") }
}

/// The run host's own words for a stopped job. It doesn't learn that a person settled the charge.
const UNRESOLVED: &str = "cost unresolved";

/// How a job stands, in a few words, with what is to be known about its cost.
pub(super) fn status(view: &JobView) -> String {
    let said = view.status();
    let said = said.strip_suffix(&format!(" ({UNRESOLVED})")).unwrap_or(&said);
    match beside(view).or_else(|| is_open(view).then(|| UNRESOLVED.to_owned())) {
        Some(more) => format!("{said} ({more})"),
        None => said.to_owned(),
    }
}

/// What the price column has no room for: the quote a charge differs from, and what an earlier try
/// of the job may have cost besides.
fn beside(view: &JobView) -> Option<String> {
    let charge = view.charge.filter(|charge| !charge.moved && !charge.released)?;
    let settled = charge.settled?;
    let quoted = view.estimate.filter(|estimate| *estimate != settled).map(|estimate| {
        let most = if view.up_to { "up to " } else { "" };
        format!("est. {most}{}", format_money(estimate))
    });
    let earlier = charge.unresolved.map(|unresolved| format!("an earlier try, {}, is unresolved", format_money(unresolved)));
    let all: Vec<String> = quoted.into_iter().chain(earlier).collect();
    (!all.is_empty()).then(|| all.join("; "))
}

/// Amounts of one currency, by how sure they are.
#[derive(Default)]
struct Sum {
    charged: u64,
    estimated: u64,
    running: u64,
    unresolved: u64,
}

/// What `jobs` cost together, one line for each currency: never one sum of two. Jobs without a
/// known price come last.
pub(super) fn totals<'a>(jobs: impl Iterator<Item = &'a JobView>) -> Vec<String> {
    let mut sums: BTreeMap<Currency, Sum> = BTreeMap::new();
    let mut unpriced = 0_usize;
    for view in jobs.filter(|view| view.priced && !view.skipped) {
        let ended = view.state.is_final();
        let charge = view.charge.unwrap_or_default();
        let stopped = matches!(view.state, JobState::Failed { .. } | JobState::Cancelled);
        if charge.moved || charge.released || (ended && !view.sent) || (stopped && charge.settled.is_none() && !is_open(view)) {
            continue;
        }
        let mut add = |amount: Option<Money>, part: fn(&mut Sum) -> &mut u64| {
            let Some(amount) = amount else { return false };
            let part = part(sums.entry(amount.currency).or_default());
            *part = part.saturating_add(amount.micros);
            true
        };
        let settled = add(charge.settled, if charge.reported { |sum| &mut sum.charged } else { |sum| &mut sum.estimated });
        let unresolved = add(charge.unresolved, |sum| &mut sum.unresolved);
        if settled || unresolved {
            continue;
        }
        let part: fn(&mut Sum) -> &mut u64 = match view.state {
            JobState::Done => |sum| &mut sum.estimated,
            JobState::Failed { .. } | JobState::Cancelled => |sum| &mut sum.unresolved,
            _ => |sum| &mut sum.running,
        };
        if !add(view.estimate, part) {
            unpriced = unpriced.saturating_add(1);
        }
    }
    let mut lines: Vec<String> = Vec::new();
    for (currency, sum) in sums {
        let parts = [(sum.charged, "charged"), (sum.estimated, "estimated"), (sum.running, "running"), (sum.unresolved, "unresolved")];
        let said: Vec<String> =
            parts.iter().filter(|(micros, _)| *micros > 0).map(|(micros, what)| format!("{} {what}", format_money(Money::new(currency, *micros)))).collect();
        if !said.is_empty() {
            lines.push(said.join(", "));
        }
    }
    match unpriced {
        0 => {}
        1 => lines.push("1 job without a known price".into()),
        jobs => lines.push(format!("{jobs} jobs without a known price")),
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_types::{CanvasId, NodeId};

    fn usd(micros: u64) -> Money {
        Money::new(Currency::USD, micros)
    }

    fn job(state: JobState, charge: Option<JobCharge>) -> JobView {
        let mut view = JobView::fixture(CanvasId::from_bytes([1; 16]), NodeId::from_bytes([2; 16]), state);
        (view.provider, view.priced, view.sent, view.estimate, view.charge) = (Some("mock".into()), true, true, Some(usd(500_000)), charge);
        view
    }

    fn with(mut job: JobView, edit: impl FnOnce(&mut JobView)) -> JobView {
        edit(&mut job);
        job
    }

    fn failed() -> JobState {
        JobState::Failed { reason: "x".into(), cause: None }
    }

    fn settled(micros: u64, reported: bool) -> Option<JobCharge> {
        Some(JobCharge { settled: Some(usd(micros)), reported, ..JobCharge::default() })
    }

    #[test]
    fn a_settled_charge_takes_the_place_of_the_estimate() {
        let says = |view: &JobView| (price(view), beside(view));
        assert_eq!(says(&job(JobState::Done, None)), ("0.50 USD est.".into(), None));
        assert_eq!(says(&job(JobState::Done, settled(500_000, true))), ("0.50 USD charged".into(), None));
        assert_eq!(says(&job(JobState::Done, settled(350_000, true))), ("0.35 USD charged".into(), Some("est. 0.50 USD".into())));
        assert_eq!(says(&job(JobState::Done, settled(500_000, false))), ("0.50 USD est.".into(), None));
        // Of a price that is only a maximum the charge says more than the bound.
        let bound = |charge| with(job(JobState::Done, charge), |job| job.up_to = true);
        assert_eq!(says(&bound(settled(500_000, false))), ("Up to 0.50 USD".into(), None));
        assert_eq!(says(&bound(settled(1_100, false))), ("0.0011 USD est.".into(), Some("est. up to 0.50 USD".into())));
        assert_eq!(says(&bound(settled(1_100, true))), ("0.0011 USD charged".into(), Some("est. up to 0.50 USD".into())));

        let open = JobCharge { unresolved: Some(usd(500_000)), ..JobCharge::default() };
        assert_eq!(says(&job(failed(), Some(open))), ("0.50 USD est.".into(), None));
        let twice = JobCharge { unresolved: Some(usd(500_000)), ..settled(500_000, true).unwrap() };
        assert_eq!(says(&job(JobState::Done, Some(twice))), ("0.50 USD charged".into(), Some("an earlier try, 0.50 USD, is unresolved".into())));
        let released = JobCharge { released: true, ..JobCharge::default() };
        assert_eq!(says(&job(failed(), Some(released))), ("Not charged".into(), None));
        let moved = JobCharge { moved: true, ..JobCharge::default() };
        assert_eq!(says(&job(JobState::Cancelled, Some(moved))), ("With its newer job".into(), None));
        let free = with(job(JobState::Done, None), |job| (job.priced, job.estimate) = (false, Some(usd(0))));
        assert_eq!(says(&free), ("Free".into(), None));
        assert_eq!(says(&with(free, |job| job.state = failed())), ("Free".into(), None), "however it ended");
        for charge in [None, settled(0, false)] {
            let nothing = with(job(JobState::Done, charge), |job| job.estimate = Some(usd(0)));
            assert_eq!(says(&nothing), ("Free".into(), None), "a ComfyUI card's price is known, and nothing");
        }
        assert_eq!(says(&job(JobState::Done, settled(0, false))), ("0.00 USD est.".into(), Some("est. 0.50 USD".into())));
        // It uses what an earlier run paid for: it cost nothing, but isn't something for nothing.
        let before = with(job(JobState::Done, None), |job| (job.priced, job.sent, job.paid_before) = (false, false, true));
        assert_eq!((says(&before), status(&before)), (("Paid before".into(), None), "Done with a held result".into()));
        assert!(totals([&before].into_iter()).is_empty());
    }

    /// Each thing once: the price says how much, the status that nobody knows whether it was billed.
    #[test]
    fn a_row_says_once_that_a_charge_is_open_and_never_that_it_is_settled_too() {
        let open = Some(JobCharge { unresolved: Some(usd(500_000)), ..JobCharge::default() });
        let gone = Some(JobCharge { released: true, ..JobCharge::default() });
        let twice = Some(JobCharge { unresolved: Some(usd(500_000)), ..settled(350_000, true).unwrap() });
        let unknown = with(job(failed(), None), |job| job.estimate = None);
        let cases = [
            (job(failed(), None), "0.50 USD est.", "Failed (cost unresolved)"),
            (job(failed(), open), "0.50 USD est.", "Failed (cost unresolved)"),
            (job(JobState::Cancelled, open), "0.50 USD est.", "Cancelled after it was sent (cost unresolved)"),
            (unknown, "Unpriced", "Failed (cost unresolved)"),
            // The run host still says that it doesn't know: a person did, since.
            (job(JobState::Cancelled, gone), "Not charged", "Cancelled after it was sent"),
            (job(JobState::Cancelled, settled(500_000, true)), "0.50 USD charged", "Cancelled after it was sent"),
            (job(JobState::Done, twice), "0.35 USD charged", "Done (est. 0.50 USD; an earlier try, 0.50 USD, is unresolved)"),
        ];
        for (view, amount, said) in cases {
            assert_eq!((price(&view).as_str(), status(&view).as_str()), (amount, said), "{view:?}");
            assert!((amount.to_owned() + said).matches("unresolved").count() <= 1);
            let marked = said.contains("unresolved");
            assert_eq!(is_open(&view), marked, "what is said to be open is what is counted: {view:?}");
        }
    }

    #[test]
    fn the_filters_tell_running_failed_and_unresolved_jobs_apart() {
        let open = Some(JobCharge { unresolved: Some(usd(5)), ..JobCharge::default() });
        let released = Some(JobCharge { released: true, ..JobCharge::default() });
        let unsent = with(job(failed(), None), |job| job.sent = false);
        let free = with(job(failed(), None), |job| job.priced = false);
        let cases = [
            (job(JobState::Queued, None), [true, true, false, false]),
            (job(JobState::Done, settled(5, true)), [true, false, false, false]),
            (job(failed(), open), [true, false, true, true]),
            (job(failed(), None), [true, false, true, true]),
            (job(failed(), released), [true, false, true, false]),
            (job(JobState::Cancelled, open), [true, false, false, true]),
            (unsent, [true, false, true, false]),
            (free, [true, false, true, false]),
        ];
        for (view, expected) in cases {
            assert_eq!(Filter::ALL.map(|(filter, _)| filter.has(&view)), expected, "{view:?}");
        }
    }

    #[test]
    fn only_filters_that_part_the_jobs_are_offered() {
        let offered = |jobs: &[JobView], chosen| Filter::offered(jobs, chosen).into_iter().map(|(filter, _)| filter).collect::<Vec<_>>();
        let (done, running, lost) = (job(JobState::Done, None), job(JobState::Queued, None), job(failed(), None));
        assert_eq!(offered(&[done.clone(), done.clone()], Filter::All), []);
        assert_eq!(offered(&[running.clone(), running.clone()], Filter::All), [], "all of them are running");
        assert_eq!(offered(&[done.clone(), running], Filter::All), [Filter::All, Filter::Running]);
        assert_eq!(offered(&[done.clone(), lost], Filter::All), [Filter::All, Filter::Failed, Filter::Unresolved]);
        assert_eq!(offered(&[done], Filter::Failed), [Filter::All, Filter::Failed], "the last failed job is gone");
    }

    #[test]
    fn totals_never_add_two_currencies_or_an_estimate_to_a_charge() {
        let euro = with(job(JobState::Queued, None), |job| job.estimate = Some(Money::new(Currency::EUR, 70_000)));
        let open = Some(JobCharge { unresolved: Some(usd(900_000)), ..JobCharge::default() });
        let moved = Some(JobCharge { moved: true, ..JobCharge::default() });
        let jobs = [
            job(JobState::Done, settled(350_000, true)),
            job(JobState::Done, settled(40_000, true)),
            job(JobState::Done, settled(20_000, false)),
            job(JobState::Queued, None),
            job(failed(), open),
            job(JobState::Cancelled, moved),
            with(job(JobState::Cancelled, None), |job| job.sent = false),
            with(job(JobState::Done, None), |job| job.priced = false),
            euro,
            with(job(JobState::Done, None), |job| job.estimate = None),
        ];
        assert_eq!(
            totals(jobs.iter()),
            ["0.07 EUR running", "0.39 USD charged, 0.02 USD estimated, 0.50 USD running, 0.90 USD unresolved", "1 job without a known price"]
        );
        assert!(totals([with(job(JobState::Done, None), |job| job.priced = false)].iter()).is_empty());
        let most = job(JobState::Done, settled(u64::MAX, true));
        assert_eq!(totals([most.clone(), most].iter()).len(), 1, "a hostile amount doesn't overflow");
    }
}
