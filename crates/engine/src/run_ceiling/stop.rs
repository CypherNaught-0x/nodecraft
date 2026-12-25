//! "Stop at": the most a run may cost altogether, jobs without a price beforehand included.
//!
//! The accepted amounts bound what is reserved, and a job without a price reserves nothing: only
//! its count was accepted. A run given an amount to stop at also counts what those jobs turn out
//! to cost, and what a priced job was billed past its estimate. A job is refused before anything
//! is sent once the amount is reached, or when it would be passed if the job, and each one still
//! out, cost as much as the dearest of its model so far: in this run, or in the usage log before
//! it. A model never used before has nothing to go by, so its first job goes ahead alone and the
//! others wait to learn what it cost ([`RunCeiling::turn`]). A job can still cost more than the
//! dearest before it, and then the run ends above the amount; nothing is sent after it.
use super::{Reservation, RunCeiling};
use nodecraft_types::{Currency, Money, ProviderTarget};
use std::collections::{BTreeMap, BTreeSet};

/// What the dearest job of each model cost, by what the usage log calls the model. A run has few.
pub(crate) type Usual = Vec<(Box<str>, Money)>;

/// How a refusal at the run's limit starts, after the budget prefix.
const STOPPED: &str = "the run stopped at its limit of ";
/// How the refusals at the accepted amount or count end.
pub(super) const ACCEPT_AGAIN: &str = "quote and accept again to continue";

/// What a refusal says is over when the accepted count of jobs without a price is.
pub(super) const USED_UP: &str = "jobs of unknown price are used up";

/// Whether a job's failure says that its run sent as many jobs without a price as were accepted: no
/// amount was reached.
pub fn is_count_stop(reason: &str) -> bool {
    reason.contains(USED_UP)
}

/// Whether a job's failure says that its run reached the most it may cost: what is missing can be
/// run with a higher limit. A budget's refusal isn't one.
pub fn is_limit_stop(reason: &str) -> bool {
    reason.contains(STOPPED) || reason.contains(ACCEPT_AGAIN)
}

#[derive(Debug, Default)]
pub(super) struct Stop {
    limits: BTreeMap<Currency, u64>,
    /// What was billed beside the reservations, by currency and by the job it was for.
    billed: BTreeMap<Currency, u64>,
    known: BTreeSet<Reservation>,
    /// Admitted jobs whose cost isn't known, with their model: no more than are out at once.
    open: Vec<(Reservation, Box<str>)>,
    dearest: Usual,
    /// Models nothing is known about whose first job is out.
    ahead: Vec<Box<str>>,
    /// Models whose provider finished a job without saying what it cost: waiting teaches nothing.
    silent: Vec<Box<str>>,
}

/// Whether a job may be sent now.
pub(crate) enum Turn {
    /// It may; the first of its model holds [`Ahead`] until it ended.
    Go(Option<Ahead>),
    /// Another job of its model is out that will tell what one costs.
    Wait,
}

/// Held by the job others wait for. Dropped however it ends, so they never wait for one that is
/// gone.
pub(crate) struct Ahead {
    run: RunCeiling,
    model: Box<str>,
}

impl Drop for Ahead {
    fn drop(&mut self) {
        if let Some(stop) = &mut self.run.ledger().stop {
            stop.ahead.retain(|model| *model != self.model);
        }
    }
}

fn names(models: &[Box<str>], model: &str) -> bool {
    models.iter().any(|known| **known == *model)
}

impl Stop {
    fn dearest(&self, model: &str) -> Option<Money> {
        self.dearest.iter().find(|(known, _)| **known == *model).map(|(_, money)| *money)
    }

    fn close(&mut self, id: &Reservation) {
        self.open.retain(|(open, _)| open != id);
    }

    /// What is billed, or may be by the jobs that are out, in `currency`, beside the reservations.
    fn beside(&self, currency: Currency) -> u64 {
        let out = self.open.iter().filter_map(|(_, model)| self.dearest(model)).filter(|money| money.currency == currency);
        out.fold(self.billed.get(&currency).copied().unwrap_or(0), |sum, money| sum.saturating_add(money.micros))
    }

    fn limit(&self, currency: Currency) -> u64 {
        self.limits.get(&currency).copied().unwrap_or(0)
    }

    fn refusal(&self) -> String {
        let amounts: Vec<String> = self.limits.iter().map(|(currency, micros)| nodecraft_exec::cost::format_money(Money::new(*currency, *micros))).collect();
        format!("{STOPPED}{}; quote and accept a higher one to go on", amounts.join(" + "))
    }

    /// Refuses a job that would take `reserved` in its currency past the limit.
    pub(super) fn check_priced(&self, currency: Currency, reserved: u64) -> Result<(), String> {
        if reserved.saturating_add(self.beside(currency)) > self.limit(currency) { Err(self.refusal()) } else { Ok(()) }
    }

    /// Refuses a job of `model`, whose price isn't known, once the limit is reached or it is
    /// likely to take the run past it.
    pub(super) fn check_unpriced(&self, model: &str, reserved: &BTreeMap<Currency, u64>) -> Result<(), String> {
        let used = |currency: Currency| reserved.get(&currency).copied().unwrap_or(0).saturating_add(self.beside(currency));
        let reached = self.limits.iter().any(|(currency, limit)| used(*currency) >= *limit);
        // Money in a currency no limit was given in has a limit of zero.
        let elsewhere = reserved.keys().chain(self.billed.keys()).any(|currency| !self.limits.contains_key(currency) && used(*currency) > 0);
        let passes = self.dearest(model).is_some_and(|money| used(money.currency).saturating_add(money.micros) > self.limit(money.currency));
        if reached || elsewhere || passes { Err(self.refusal()) } else { Ok(()) }
    }

    pub(super) fn admit(&mut self, id: Reservation, model: &str) {
        if !self.known.contains(&id) && !self.open.iter().any(|(open, _)| *open == id) {
            self.open.push((id, model.into()));
        }
    }

    fn bill(&mut self, id: Reservation, money: Money) {
        if self.known.insert(id) {
            let billed = self.billed.entry(money.currency).or_default();
            *billed = billed.saturating_add(money.micros);
        }
    }
}

impl RunCeiling {
    /// Stops the run at `limits` altogether, jobs of unknown price included. `usual` is what each
    /// model's dearest recent job cost.
    pub(crate) fn stopping_at(self, limits: BTreeMap<Currency, u64>, usual: Usual) -> Self {
        {
            let mut ledger = self.ledger();
            ledger.limits = limits.clone();
            ledger.stop = Some(Stop { limits, dearest: usual, ..Stop::default() });
        }
        self
    }

    /// Whether a job of `model` whose price isn't known may be sent now. Jobs that wait hold no
    /// reservation, and only wait for one that is out already, so none can wait for each other.
    pub(crate) fn turn(&self, model: &str) -> Turn {
        let mut ledger = self.ledger();
        let Some(stop) = &mut ledger.stop else { return Turn::Go(None) };
        if stop.dearest(model).is_some() || names(&stop.silent, model) {
            return Turn::Go(None);
        }
        if names(&stop.ahead, model) {
            return Turn::Wait;
        }
        stop.ahead.push(model.into());
        Turn::Go(Some(Ahead { run: self.clone(), model: model.into() }))
    }

    /// A job of `model` finished and nobody said what it cost.
    pub(crate) fn unreported(&self, model: &str) {
        if let Some(stop) = &mut self.ledger().stop
            && !names(&stop.silent, model)
        {
            stop.silent.push(model.into());
        }
    }

    /// Notes what the job sent under `key` cost, once its provider said so.
    pub(crate) fn charged(&self, provider: &ProviderTarget, key: &str, model: &str, estimate: Option<Money>, cost: Money) {
        let mut ledger = self.ledger();
        let Some(stop) = &mut ledger.stop else { return };
        let id = (provider.clone(), key.to_owned());
        match estimate {
            None => {
                stop.close(&id);
                if stop.dearest(model).is_none_or(|dearest| dearest.currency != cost.currency || dearest.micros < cost.micros) {
                    stop.dearest.retain(|(known, _)| **known != *model);
                    stop.dearest.push((model.into(), cost));
                }
                stop.bill(id, cost);
            }
            Some(estimate) if estimate.currency != cost.currency => stop.bill(id, cost),
            Some(estimate) if cost.micros > estimate.micros => stop.bill(id, Money::new(cost.currency, cost.micros.saturating_sub(estimate.micros))),
            Some(_) => {}
        }
    }

    /// The cost of an unknown-price job found in the usage log was debited as it stands.
    pub(crate) fn debited_as_known(&self, provider: &ProviderTarget, key: &str) {
        if let Some(stop) = &mut self.ledger().stop {
            stop.close(&(provider.clone(), key.to_owned()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> ProviderTarget {
        ProviderTarget::default_instance("mock").unwrap()
    }
    fn usd(micros: u64) -> Money {
        Money::new(Currency::USD, micros)
    }
    fn stopping(limit: u64, usual: Option<u64>) -> RunCeiling {
        let usual = usual.map(|micros| ("writer".into(), usd(micros))).into_iter().collect();
        RunCeiling::new([(Currency::USD, 0)].into(), u64::MAX).stopping_at([(Currency::USD, limit)].into(), usual)
    }

    #[test]
    fn jobs_of_unknown_price_stop_once_their_costs_reach_the_limit() {
        let run = stopping(100, None);
        let send = |key: &str| run.admit_unpriced(&target(), key, "writer", false);
        send("a").unwrap();
        send("b").unwrap();
        run.charged(&target(), "a", "writer", None, usd(40));
        run.charged(&target(), "a", "writer", None, usd(40));
        // 40 billed, 40 likely for "b": one more could make 120.
        let refused = send("c").unwrap_err();
        assert!(is_limit_stop(&refused) && refused.contains("0.0001 USD"), "{refused}");
        run.charged(&target(), "b", "writer", None, usd(10));
        send("c").unwrap();
        run.charged(&target(), "c", "writer", None, usd(60));
        assert!(send("d").is_err(), "110 of 100");
        assert!(run.admit_unpriced(&target(), "e", "another", false).is_err(), "whatever the model");
        send("a").unwrap();
    }

    #[test]
    fn what_a_model_cost_before_bounds_the_first_jobs_too() {
        let run = stopping(100, Some(45));
        run.admit_unpriced(&target(), "a", "writer", false).unwrap();
        run.admit_unpriced(&target(), "b", "writer", false).unwrap();
        assert!(run.admit_unpriced(&target(), "c", "writer", false).is_err());
    }

    #[test]
    fn a_priced_job_is_counted_with_the_unknown_ones_and_at_what_it_was_billed() {
        let run = stopping(100, None);
        run.debit(&target(), "a", usd(50), false).unwrap();
        run.charged(&target(), "a", "painter", Some(usd(50)), usd(70));
        run.admit_unpriced(&target(), "b", "writer", false).unwrap();
        run.charged(&target(), "b", "writer", None, usd(10));
        let refused = run.debit(&target(), "c", usd(21), false).unwrap_err();
        assert!(is_limit_stop(&refused), "{refused}");
        run.debit(&target(), "c", usd(20), false).unwrap();
    }

    #[test]
    fn the_first_job_of_an_unknown_model_goes_ahead_alone() {
        let run = stopping(100, None);
        let Turn::Go(Some(first)) = run.turn("writer") else { panic!("the first goes") };
        assert!(matches!(run.turn("writer"), Turn::Wait));
        assert!(matches!(run.turn("another"), Turn::Go(Some(_))));
        // It ended without a word: the next one takes its place.
        drop(first);
        let Turn::Go(Some(second)) = run.turn("writer") else { panic!("the next goes") };
        run.charged(&target(), "b", "writer", None, usd(40));
        assert!(matches!(run.turn("writer"), Turn::Go(None)), "what one costs is known");
        drop(second);
        run.unreported("quiet");
        assert!(matches!(run.turn("quiet"), Turn::Go(None)));
        assert!(matches!(stopping(100, Some(5)).turn("writer"), Turn::Go(None)));
        assert!(matches!(RunCeiling::new([].into(), 9).turn("writer"), Turn::Go(None)), "no amount to stop at");
    }

    #[test]
    fn nothing_and_other_currencies_stop_it_at_once() {
        assert!(stopping(0, None).admit_unpriced(&target(), "a", "writer", false).is_err());
        let run = stopping(100, None);
        run.admit_unpriced(&target(), "a", "writer", false).unwrap();
        run.charged(&target(), "a", "writer", None, Money::new(Currency::EUR, 1));
        assert!(run.admit_unpriced(&target(), "b", "writer", false).is_err(), "no limit was given in EUR");
        let most = stopping(u64::MAX, None);
        most.debit(&target(), "a", usd(u64::MAX), true).unwrap();
        most.charged(&target(), "b", "writer", None, usd(u64::MAX));
        assert!(most.debit(&target(), "c", usd(1), false).is_err(), "no overflow");
    }
}
