//! What jobs without a price beforehand usually cost, from the usage log: something to go by when
//! a run is given an amount to stop at. With them, for a card to show, what its own last run cost and what
//! the server lists its model at (#1284). Neither is a price: a step stays unpriced, and budgets block it.
use super::{MAX_LISTED, UsageSnapshot, money};
use crate::commands::Resources;
use crate::provider_setup::key_account;
use crate::run_ceiling::Usual;
use crate::session::Session;
use nodecraft_exec::cost::{Charge, StepQuote, UsageEntry, UsageLog};
use nodecraft_exec::run::run_of_key;
use nodecraft_graph::{Canvas, Node};
use nodecraft_types::{Currency, Money, NodeId, ProjectId, ProviderInstanceId};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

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

/// Whose charges count for a card: those of the model it has now, on the key it has now.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Asked {
    model: String,
    provider: String,
    /// `None` where the provider has no keys to tell apart.
    instance: Option<Option<ProviderInstanceId>>,
}

impl Asked {
    fn of(resources: &Resources, node: &Node) -> Option<Self> {
        let Some(nodecraft_types::Value::Text(model)) = node.params.get(nodecraft_nodes::generation::MODEL) else { return None };
        let provider = resources.get::<super::RunCatalog>()?.catalog().get(model)?.provider.clone();
        let instance = key_account(&provider).map(|own| crate::named_keys::asked_of(own, node).and_then(|name| crate::named_keys::instance(own, &name)));
        Some(Self { model: model.clone(), provider, instance })
    }

    fn is(&self, (model, provider, instance): (&str, &str, Option<ProviderInstanceId>)) -> bool {
        self.model == model && self.provider == provider && self.instance.is_none_or(|own| own == instance)
    }
}

/// The runs of the open project's steps that aren't done, so that what they have cost so far isn't taken for
/// what a run cost. A host resource; without one nothing runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StillGoing(Arc<Going>);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Going {
    /// Steps with jobs that haven't ended, each with the run those are charged to.
    pub(crate) steps: BTreeSet<(NodeId, [u8; 16])>,
    /// The keys of jobs from before a restart. Of one inside a Technique only the log knows the step.
    pub(crate) keys: BTreeSet<String>,
}

impl Going {
    /// [`Self::steps`], with those `usage` has the jobs of [`Self::keys`] under.
    fn steps_in(&self, usage: &UsageLog) -> BTreeSet<(NodeId, [u8; 16])> {
        let mut steps = self.steps.clone();
        if !self.keys.is_empty() {
            let charges = usage.entries().chain(usage.pending()).map(|entry| (entry.node, &entry.idempotency_key));
            let jobs = charges.chain(usage.unpriced().map(|job| (job.node, &job.idempotency_key))).filter(|(_, key)| self.keys.contains(*key));
            steps.extend(jobs.filter_map(|(node, key)| Some((node, run_of_key(key)?.0))));
        }
        steps
    }

    /// Has `session` know it. Every frame asks, so nothing changes where it is known already.
    pub(crate) fn publish(self, session: &mut Session) {
        if session.resource::<StillGoing>().map_or(self != Self::default(), |known| *known.0 != self) {
            session.swap_resource(Some(StillGoing(Arc::new(self))));
        }
    }
}

/// What [`last_costs`] leaves out now.
pub fn still_going(session: &Session) -> StillGoing {
    session.resource::<StillGoing>().cloned().unwrap_or_default()
}

/// What the cards of a canvas would be asked of now, which decides whose charges [`last_costs`] counts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LastAsked(BTreeMap<NodeId, Asked>);

/// The cards of `canvas` that have a model.
pub fn last_asked(session: &Session, canvas: &Canvas) -> LastAsked {
    LastAsked(canvas.nodes().values().filter_map(|node| Some((node.id, Asked::of(&session.resources, node)?))).collect())
}

/// What the last run of each card cost, for those where it said so. One that still goes on isn't the last
/// yet: the one before it is. It says nothing of what the next one will.
pub fn last_costs(session: &Session, asked: &LastAsked) -> BTreeMap<NodeId, LastCost> {
    session.usage_log().map(|log| last_runs(log, session.document().id(), &asked.0, &still_going(session).0)).unwrap_or_default()
}

/// What the jobs of a card's last run cost together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastCost {
    pub cost: Money,
    /// Every job said what it cost, and nothing of it is open: else it is the least the run cost.
    pub whole: bool,
}

/// The jobs of the last run of one card seen so far.
struct Run {
    id: [u8; 16],
    at_ms: u64,
    charged: BTreeMap<u32, Money>,
    /// Jobs that may have cost something else, or something at all.
    open: BTreeSet<u32>,
}

/// What the last run of each card in `asked` cost that isn't `going` on, for those where it said so.
fn last_runs(usage: &UsageLog, project: ProjectId, asked: &BTreeMap<NodeId, Asked>, going: &Going) -> BTreeMap<NodeId, LastCost> {
    let mut runs: BTreeMap<NodeId, Run> = BTreeMap::new();
    let going = going.steps_in(usage);
    let charges = usage.entries().map(|e| (e.node, e.project, (&*e.model, &*e.provider, e.instance), &*e.idempotency_key, e.at_ms, Some((e.cost, e.status))));
    let silent = usage.unpriced().map(|j| (j.node, j.project, (&*j.model, &*j.provider, j.instance), &*j.idempotency_key, j.at_ms, None));
    for (node, of, what, key, at_ms, charge) in charges.chain(silent) {
        // A copy of a project has its cards' ids.
        if of.is_some_and(|of| of != project) || !asked.get(&node).is_some_and(|asked| asked.is(what)) {
            continue;
        }
        let Some((id, job)) = run_of_key(key).filter(|(id, _)| !going.contains(&(node, *id))) else { continue };
        let new = || Run { id, at_ms, charged: BTreeMap::new(), open: BTreeSet::new() };
        let run = runs.entry(node).or_insert_with(new);
        if run.id != id {
            if at_ms < run.at_ms {
                continue;
            }
            *run = new();
        }
        run.at_ms = run.at_ms.max(at_ms);
        match charge {
            // A retry of a job is charged under a key of its own.
            Some((cost, Charge::Actual)) => match run.charged.get(&job).map(|before| before.checked_add(cost)) {
                None => drop(run.charged.insert(job, cost)),
                Some(Ok(sum)) => drop(run.charged.insert(job, sum)),
                Some(Err(_)) => drop(run.open.insert(job)),
            },
            Some((_, Charge::Estimate | Charge::Unresolved)) | None => drop(run.open.insert(job)),
        }
    }
    let total = |run: Run| {
        let whole = run.open.iter().all(|job| run.charged.contains_key(job));
        let mut costs = run.charged.into_values();
        let first = costs.next()?;
        let cost = costs.try_fold(first, |sum, cost| sum.checked_add(cost).ok())?;
        (cost.micros > 0).then_some(LastCost { cost, whole })
    };
    runs.into_iter().filter_map(|(node, run)| Some((node, total(run)?))).collect()
}

/// What is known of the steps without a price beside what their models usually cost: for each its server's
/// list price, and what the last run of its card cost.
pub(super) fn known(c: &super::Context<'_>, canvas: &Canvas, steps: &[StepQuote]) -> BTreeMap<NodeId, [Value; 2]> {
    let nodes = || unpriced(steps).take(MAX_LISTED).filter_map(|step| canvas.nodes().get(&step.node).map(|node| (step, node)));
    let asked = nodes().filter_map(|(step, node)| Some((step.node, Asked::of(c.resources, node)?))).collect();
    let going = c.resources.get::<StillGoing>().cloned().unwrap_or_default();
    let last = c.resources.get::<UsageSnapshot>().map(|usage| last_runs(&usage.0, c.document.id(), &asked, &going.0)).unwrap_or_default();
    let said = |(step, node): (&StepQuote, _)| {
        let last = last.get(&step.node).map_or(Value::Null, |last| {
            let mut value = money(last.cost);
            if let Some(value) = value.as_object_mut() {
                value.insert("whole".into(), json!(last.whole));
            }
            value
        });
        (step.node, [crate::model_catalogs::of_card(c.resources, node).map_or(Value::Null, |price| price.json()), last])
    };
    nodes().map(said).collect()
}

/// The steps without a price as `run.quote` lists them: `currency_of` a catalog model is the one
/// it is billed in, and `known` what [`known`] found.
pub(super) fn json(
    steps: &[StepQuote],
    usual: &Usual,
    mut known: BTreeMap<NodeId, [Value; 2]>,
    owner: impl Fn(NodeId) -> NodeId,
    currency_of: impl Fn(&str) -> Option<Currency>,
) -> Vec<Value> {
    let listed = unpriced(steps).map(|step| {
        let model = label(step);
        let each = usual.iter().find(|(known, _)| *known == model).map(|(_, each)| each);
        let currency = step.models.iter().find_map(|model| currency_of(model)).or_else(|| each.map(|each| each.currency));
        let [listed, last] = known.remove(&step.node).unwrap_or_default();
        json!({"node": owner(step.node), "model": model, "jobs": step.jobs, "currency": currency, "each": each.map(|each| money(*each)), "listed": listed, "last": last})
    });
    listed.take(MAX_LISTED).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_exec::cost::Unpriced;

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
        let listed = json(&steps, &usual, BTreeMap::new(), |id| id, |model| (model == "new").then_some(Currency::EUR));
        let said = |at: usize| (listed[at]["jobs"].as_u64(), listed[at]["currency"].as_str(), listed[at]["each"]["micros"].as_u64());
        assert_eq!([said(0), said(1), said(2)], [(Some(3), Some("USD"), Some(21)), (Some(3), Some("USD"), Some(5)), (Some(3), Some("EUR"), None)]);
    }

    /// `job` of run `run` of card `node`, charged `cost`, or without a word about it.
    fn job(log: &mut UsageLog, node: u8, (run, job): (u8, &str), at_ms: u64, model: &str, (cost, status): (u64, Charge), instance: Option<ProviderInstanceId>) {
        let entry = UsageEntry {
            at_ms,
            session: "s".into(),
            node: NodeId::from_bytes([node; 16]),
            provider: "litellm-images".into(),
            instance,
            project: None,
            model: model.into(),
            cost: Money::new(Currency::USD, cost),
            idempotency_key: format!("nodecraft:{}:{job}", format!("{run:02x}").repeat(16)),
            status,
            basis: None,
            quoted: None,
        };
        log.record(entry).unwrap();
    }

    fn last(log: &UsageLog, instance: Option<ProviderInstanceId>) -> Option<LastCost> {
        last_but(log, instance, &Going::default())
    }

    fn last_but(log: &UsageLog, instance: Option<ProviderInstanceId>, going: &Going) -> Option<LastCost> {
        let card = NodeId::from_bytes([1; 16]);
        let asked = Asked { model: "paint".into(), provider: "litellm-images".into(), instance: Some(instance) };
        last_runs(log, ProjectId::from_bytes([9; 16]), &[(card, asked)].into(), going).remove(&card)
    }

    #[test]
    fn a_cards_last_run_is_all_its_jobs_and_nobody_elses() {
        let usd = |micros| Money::new(Currency::USD, micros);
        let mut log = UsageLog::default();
        assert_eq!(last(&log, None), None);
        job(&mut log, 1, (1, "0"), 10, "paint", (500, Charge::Actual), None);
        assert_eq!(last(&log, None), Some(LastCost { cost: usd(500), whole: true }));
        job(&mut log, 1, (2, "0"), 20, "paint", (40, Charge::Actual), None);
        job(&mut log, 1, (2, "1"), 21, "paint", (41, Charge::Actual), None);
        // Of another card, model and key.
        job(&mut log, 2, (3, "0"), 30, "paint", (7, Charge::Actual), None);
        job(&mut log, 1, (4, "0"), 31, "other", (8, Charge::Actual), None);
        let studio = crate::named_keys::instance("litellm", "studio");
        job(&mut log, 1, (5, "0"), 32, "paint", (900, Charge::Actual), studio);
        assert_eq!(last(&log, None), Some(LastCost { cost: usd(81), whole: true }));
        assert_eq!(last(&log, studio), Some(LastCost { cost: usd(900), whole: true }), "each key's server has prices of its own");
        // While the second run goes on, the one before it is the last; another card's doesn't matter.
        let going = |card: u8, run: u8| Going { steps: [(NodeId::from_bytes([card; 16]), [run; 16])].into(), ..Going::default() };
        assert_eq!(last_but(&log, None, &going(1, 2)), Some(LastCost { cost: usd(500), whole: true }));
        assert_eq!(last_but(&log, None, &going(2, 2)), Some(LastCost { cost: usd(81), whole: true }));
        // Of a job from before a restart the log tells the step, here also where another card's has the key.
        let followed = |run: u8, job: &str| Going { keys: [format!("nodecraft:{}:{job}", format!("{run:02x}").repeat(16))].into(), ..Going::default() };
        assert_eq!(last_but(&log, None, &followed(2, "1")), Some(LastCost { cost: usd(500), whole: true }));
        assert_eq!(last_but(&log, None, &followed(3, "0")), Some(LastCost { cost: usd(81), whole: true }));
        // What one of its jobs cost isn't settled: the rest is the least it was.
        job(&mut log, 1, (2, "2"), 22, "paint", (5_000, Charge::Unresolved), None);
        assert_eq!(last(&log, None), Some(LastCost { cost: usd(81), whole: false }));
        // A later run that said nothing: the one before isn't the last.
        job(&mut log, 1, (6, "0"), 40, "paint", (5_000, Charge::Unresolved), None);
        assert_eq!(last(&log, None), None);
    }
}
