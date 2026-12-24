//! What jobs without a price beforehand usually cost, from the usage log: something to go by when
//! a run is given an amount to stop at.
use super::{MAX_LISTED, UsageSnapshot, money};
use crate::run_ceiling::Usual;
use nodecraft_exec::cost::{Charge, StepQuote, UsageEntry, UsageLog};
use nodecraft_types::{Currency, NodeId};
use serde_json::{Value, json};

/// How many of a model's latest charges are looked at.
const LATEST: usize = 20;

/// The name a step's charges have in the usage log.
fn label(step: &StepQuote) -> Box<str> {
    step.models.join("+").into()
}

/// The steps the run can't price beforehand.
fn unpriced(steps: &[StepQuote]) -> impl Iterator<Item = &StepQuote> {
    steps.iter().filter(|step| step.per_job.is_err() && step.jobs > 0)
}

/// What the dearest of the last jobs of each model in `steps` without a price was billed.
pub(super) fn of(resources: &crate::commands::Resources, steps: &[StepQuote]) -> Usual {
    resources.get::<UsageSnapshot>().map(|usage| dearest(&usage.0, steps)).unwrap_or_default()
}

fn dearest(usage: &UsageLog, steps: &[StepQuote]) -> Usual {
    let mut models: Vec<(Box<str>, Vec<&UsageEntry>)> = Vec::new();
    for model in unpriced(steps).map(label) {
        if !models.iter().any(|(known, _)| *known == model) {
            models.push((model, Vec::new()));
        }
    }
    for entry in usage.entries().filter(|entry| entry.status == Charge::Actual) {
        let Some((_, latest)) = models.iter_mut().find(|(model, _)| **model == *entry.model) else { continue };
        latest.push(entry);
        if latest.len() > LATEST
            && let Some(oldest) = latest.iter().enumerate().min_by_key(|(at, entry)| (entry.at_ms, std::cmp::Reverse(*at))).map(|(at, _)| at)
        {
            latest.swap_remove(oldest);
        }
    }
    // A model priced in another currency before says nothing about what it costs now.
    let most = |latest: Vec<&UsageEntry>| {
        let currency = latest.iter().max_by_key(|entry| entry.at_ms)?.cost.currency;
        latest.iter().map(|entry| entry.cost).filter(|cost| cost.currency == currency).max_by_key(|cost| cost.micros)
    };
    models.into_iter().filter_map(|(model, latest)| Some((model, most(latest)?))).collect()
}

/// The steps without a price as `run.quote` lists them: `currency_of` a catalog model is the one
/// it is billed in.
pub(super) fn json(steps: &[StepQuote], usual: &Usual, owner: impl Fn(NodeId) -> NodeId, currency_of: impl Fn(&str) -> Option<Currency>) -> Vec<Value> {
    let listed = unpriced(steps).map(|step| {
        let model = label(step);
        let each = usual.iter().find(|(known, _)| *known == model).map(|(_, each)| each);
        let currency = step.models.iter().find_map(|model| currency_of(model)).or_else(|| each.map(|each| each.currency));
        json!({"node": owner(step.node), "model": model, "jobs": step.jobs, "currency": currency, "each": each.map(|each| money(*each))})
    });
    listed.take(MAX_LISTED).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_exec::cost::Unpriced;
    use nodecraft_types::Money;

    fn step(model: &str) -> StepQuote {
        StepQuote {
            node: NodeId::from_bytes([1; 16]),
            models: vec![model.into()],
            per_job: Err(Unpriced::ByUsage(model.into())),
            jobs: 3,
            jobs_known: true,
            up_to: false,
        }
    }

    #[test]
    fn it_is_the_dearest_of_the_latest_bills_in_the_currency_used_now() {
        let mut log = UsageLog::default();
        let mut bill = |n: u64, model: &str, cost: Money, status| {
            let entry = UsageEntry {
                at_ms: n,
                session: "s".into(),
                node: NodeId::from_bytes([1; 16]),
                provider: "mock".into(),
                instance: None,
                project: None,
                model: model.into(),
                cost,
                idempotency_key: format!("k{n}"),
                status,
                basis: None,
                quoted: None,
            };
            log.record(entry).unwrap();
        };
        bill(1, "writer", Money::new(Currency::USD, 900), Charge::Actual);
        for n in 2..=21 {
            bill(n, "writer", Money::new(Currency::USD, n), Charge::Actual);
        }
        bill(5_000, "writer", Money::new(Currency::USD, 7_000), Charge::Unresolved);
        bill(30, "moved", Money::new(Currency::EUR, 800), Charge::Actual);
        bill(31, "moved", Money::new(Currency::USD, 5), Charge::Actual);
        let steps = [step("writer"), step("moved"), step("new")];
        let usual = dearest(&log, &steps);
        assert_eq!(usual[0], ("writer".into(), Money::new(Currency::USD, 21)), "the older 900 and what nobody knows are left out");
        assert_eq!(usual[1], ("moved".into(), Money::new(Currency::USD, 5)));
        assert_eq!(usual.len(), 2);
        let listed = json(&steps, &usual, |id| id, |model| (model == "new").then_some(Currency::EUR));
        let said = |at: usize| (listed[at]["jobs"].as_u64(), listed[at]["currency"].as_str(), listed[at]["each"]["micros"].as_u64());
        assert_eq!([said(0), said(1), said(2)], [(Some(3), Some("USD"), Some(21)), (Some(3), Some("USD"), Some(5)), (Some(3), Some("EUR"), None)]);
    }
}
