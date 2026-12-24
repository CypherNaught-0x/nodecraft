//! What jobs without a price beforehand usually cost, from the usage log: something to go by when
//! a run is given an amount to stop at.
use super::{MAX_LISTED, UsageSnapshot, money};
use nodecraft_exec::cost::{Charge, StepQuote, UsageLog};
use nodecraft_types::{Currency, Money, NodeId};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// How many of a model's latest charges are looked at.
const LATEST: usize = 20;

/// The dearest recent job by what the usage log calls the model.
type Usual = BTreeMap<Box<str>, Money>;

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
    let mut seen: BTreeMap<Box<str>, (usize, Option<Money>)> = unpriced(steps).map(|step| (label(step), (0, None))).collect();
    if seen.is_empty() {
        return Usual::new();
    }
    let mut entries: Vec<_> = usage.entries().filter(|entry| entry.status == Charge::Actual && seen.contains_key(entry.model.as_str())).collect();
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.at_ms));
    for entry in entries {
        let Some((count, most)) = seen.get_mut(entry.model.as_str()) else { continue };
        if *count >= LATEST {
            continue;
        }
        *count = count.saturating_add(1);
        // A model priced in another currency before says nothing about what it costs now.
        match most {
            Some(money) if money.currency == entry.cost.currency => money.micros = money.micros.max(entry.cost.micros),
            Some(_) => {}
            None => *most = Some(entry.cost),
        }
    }
    seen.into_iter().filter_map(|(model, (_, most))| Some((model, most?))).collect()
}

/// The steps without a price as `run.quote` lists them: `currency_of` a catalog model is the one
/// it is billed in.
pub(super) fn json(steps: &[StepQuote], usual: &Usual, owner: impl Fn(NodeId) -> NodeId, currency_of: impl Fn(&str) -> Option<Currency>) -> Vec<Value> {
    let listed = unpriced(steps).map(|step| {
        let model = label(step);
        let each = usual.get(&model);
        let currency = step.models.iter().find_map(|model| currency_of(model)).or_else(|| each.map(|each| each.currency));
        json!({"node": owner(step.node), "model": model, "jobs": step.jobs, "currency": currency, "each": each.map(|each| money(*each))})
    });
    listed.take(MAX_LISTED).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_exec::cost::{Unpriced, UsageEntry};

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
        assert_eq!(usual.get("writer"), Some(&Money::new(Currency::USD, 21)), "the older 900 and what nobody knows are left out");
        assert_eq!(usual.get("moved"), Some(&Money::new(Currency::USD, 5)));
        assert_eq!(usual.len(), 2);
        let listed = json(&steps, &usual, |id| id, |model| (model == "new").then_some(Currency::EUR));
        let said = |at: usize| (listed[at]["jobs"].as_u64(), listed[at]["currency"].as_str(), listed[at]["each"]["micros"].as_u64());
        assert_eq!([said(0), said(1), said(2)], [(Some(3), Some("USD"), Some(21)), (Some(3), Some("USD"), Some(5)), (Some(3), Some("EUR"), None)]);
    }
}
