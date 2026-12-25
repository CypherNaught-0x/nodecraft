//! What the Spending view says, worked out from the usage log without drawing anything. Amounts are
//! the log's exact ones and only ever of the currency shown; what isn't settled and what has no
//! known price have lines of their own.
use super::calendar::Calendar;
use nodecraft_catalog::{Catalog, Date};
use nodecraft_engine::provider_names::provider_name;
use nodecraft_engine::usage_summary_cmds::notable_drift;
use nodecraft_exec::cost::{Group, GroupBy, Part, Period, Summary, SummaryRow, Tally, UsageLog, agent_chat, format_money};
use nodecraft_types::{Currency, Money, ProjectId};

/// Most bars of the chart; a longer time has more days in each.
const MAX_BARS: i64 = 92;
/// Most rows of a table; the others are added up in one.
const MAX_ROWS: usize = 100;
/// Most currencies to choose from. Nobody is charged in more, but a file may say so.
const MAX_CURRENCIES: usize = 8;

/// How far back the figures reach, today included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Span {
    Week,
    #[default]
    Month,
    Quarter,
    All,
}

impl Span {
    pub const ITEMS: [(Self, &str); 4] = [(Self::Week, "7 days"), (Self::Month, "30 days"), (Self::Quarter, "90 days"), (Self::All, "All")];

    fn days(self) -> Option<i64> {
        match self {
            Self::Week => Some(7),
            Self::Month => Some(30),
            Self::Quarter => Some(90),
            Self::All => None,
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Self::Week => "in the last 7 days",
            Self::Month => "in the last 30 days",
            Self::Quarter => "in the last 90 days",
            Self::All => "in all",
        }
    }
}

pub const TABLES: [(GroupBy, &str); 4] = [(GroupBy::Model, "Model"), (GroupBy::Provider, "Provider"), (GroupBy::Project, "Project"), (GroupBy::Day, "Day")];

/// What was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ask {
    pub span: Span,
    pub by: GroupBy,
    /// The currency shown; without one, or with one nothing was charged in, the one most jobs were.
    pub currency: Option<Currency>,
}

impl Default for Ask {
    fn default() -> Self {
        Self { span: Span::default(), by: GroupBy::Model, currency: None }
    }
}

/// What rows are called after.
pub struct Names<'a> {
    pub catalog: Option<&'a Catalog>,
    /// The open project.
    pub project: ProjectId,
}

/// How sure an amount is, and so how it is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Charged,
    Estimated,
    Running,
    Unresolved,
    /// It has no amount in the chart.
    Apart,
}

impl Kind {
    /// The kinds a bar is made of, from the bottom up.
    pub const STACK: [Self; 4] = [Self::Charged, Self::Estimated, Self::Running, Self::Unresolved];

    pub fn of(self, tally: &Tally) -> Part {
        match self {
            Self::Charged => tally.charged,
            Self::Estimated => tally.estimated,
            Self::Running => tally.running,
            Self::Unresolved => tally.unresolved,
            Self::Apart => Part::default(),
        }
    }

    /// In the middle of a sentence, after an amount.
    fn words(self) -> &'static str {
        match self {
            Self::Charged => "charged",
            Self::Estimated => "estimated",
            Self::Running => "running",
            Self::Unresolved => "may have been billed",
            Self::Apart => "",
        }
    }
}

/// A line of what the amount above the chart is made of, or of what isn't in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: Kind,
    pub name: &'static str,
    pub hint: &'static str,
    /// Empty for jobs without a price.
    pub amount: String,
    pub jobs: String,
    /// A person can decide about it.
    pub open: bool,
}

/// A row of the table.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub name: String,
    pub hint: String,
    pub amount: String,
    pub jobs: String,
    /// Of the row that cost most, from 0 to 1.
    pub share: f32,
}

/// One or more days of the chart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bar {
    pub first: i64,
    pub last: i64,
    pub tally: Tally,
}

impl Bar {
    pub fn total(&self) -> u64 {
        self.tally.total().micros
    }
}

pub struct Figures {
    pub ask: Ask,
    pub period: Period,
    pub today: i64,
    /// The currency of every amount here.
    pub currency: Currency,
    /// All there are, the one most jobs were charged in first.
    pub currencies: Vec<Currency>,
    pub total: String,
    /// The jobs `total` was charged for, and of how many.
    pub behind: String,
    /// All jobs of the period, in every currency and without a price.
    pub jobs: u64,
    /// The log has a charge or a job without a price, if not in this period.
    pub any: bool,
    pub lines: Vec<Line>,
    pub bars: Vec<Bar>,
    /// How many days a bar stands for.
    pub days_per_bar: i64,
    pub rows: Vec<Row>,
    pub drift: Vec<String>,
}

pub fn jobs(count: u64) -> String {
    if count == 1 { "1 job".to_owned() } else { format!("{count} jobs") }
}

fn requests(count: u64) -> String {
    if count == 1 { "1 request".to_owned() } else { format!("{count} requests") }
}

/// The jobs an amount is made of: how many of `all` there are where some aren't in it, because they
/// were charged in another currency or have no known price. Older ones have no number any more.
fn behind(priced: u64, all: u64, older: bool) -> String {
    let counted = if priced == all { jobs(all) } else { format!("{priced} of {}", jobs(all)) };
    match (older, priced) {
        (false, _) => counted,
        (true, 0) => "older charges only".to_owned(),
        (true, _) => format!("{counted} and older charges"),
    }
}

/// The number of an amount, where its currency is said elsewhere.
pub fn number(micros: u64) -> String {
    let words = format_money(Money::new(Currency::USD, micros));
    words.split_once(' ').map_or(words.as_str(), |(number, _)| number).to_owned()
}

/// `day` as a person says it; the year only where it isn't this one.
pub fn day_words(day: i64, today: i64) -> String {
    let date = |day: i64| Date::from_unix_ms(u64::try_from(day).unwrap_or(0).saturating_mul(86_400_000));
    let year = |date: Date| date.iso().split('-').next().unwrap_or_default().to_owned();
    let (said, now) = (date(day), date(today));
    if year(said) == year(now) { said.short() } else { format!("{} {}", said.short(), year(said)) }
}

/// What `tally` is made of: one word when it is all alike.
pub fn made_of(tally: &Tally, currency: Currency) -> String {
    let parts: Vec<_> = Kind::STACK.into_iter().map(|kind| (kind, kind.of(tally))).filter(|(_, part)| part.jobs > 0).collect();
    match parts.as_slice() {
        [(kind, _)] => kind.words().to_owned(),
        parts => {
            parts.iter().map(|(kind, part)| format!("{} {}", format_money(Money::new(currency, part.micros)), kind.words())).collect::<Vec<_>>().join(", ")
        }
    }
}

fn unpriced(row: &SummaryRow) -> impl Iterator<Item = String> {
    let count = |count: u64, end: &str| (count > 0).then(|| format!("{} without a known price{end}", jobs(count)));
    count(row.unpriced, "").into_iter().chain(count(row.unpriced_unresolved, " that may have been billed"))
}

/// The amounts of a row, or of several together, in one currency, and what they say.
#[derive(Default)]
struct Sum {
    tally: Tally,
    unpriced: u64,
    unpriced_unresolved: u64,
}

impl Sum {
    fn add(&mut self, row: &SummaryRow, currency: Currency) {
        if let Some(tally) = row.amounts.get(&currency) {
            add(&mut self.tally, tally);
        }
        self.unpriced = self.unpriced.saturating_add(row.unpriced);
        self.unpriced_unresolved = self.unpriced_unresolved.saturating_add(row.unpriced_unresolved);
    }
}

fn add(into: &mut Tally, tally: &Tally) {
    for (to, part) in [
        (&mut into.charged, tally.charged),
        (&mut into.estimated, tally.estimated),
        (&mut into.running, tally.running),
        (&mut into.unresolved, tally.unresolved),
    ] {
        to.micros = to.micros.saturating_add(part.micros);
        to.jobs = to.jobs.saturating_add(part.jobs);
    }
}

impl Figures {
    /// What `log` says about `ask`, on the days of `calendar` up to `today`.
    pub fn read(log: &UsageLog, mut ask: Ask, today: i64, calendar: &Calendar, names: &Names<'_>) -> Self {
        let first = ask.span.days().map(|days| today.saturating_sub(days.saturating_sub(1)));
        let period = Period { from_ms: first.map(|day| calendar.start_of(day)), to_ms: None };
        // A clock set back leaves charges of days still to come: they count as today's.
        let day_of = |at_ms: u64| calendar.day_of(at_ms).min(today);
        let daily = log.summary(period, GroupBy::Day, usize::MAX, &day_of);

        let mut currencies: Vec<_> = daily.total.amounts.iter().map(|(currency, tally)| (std::cmp::Reverse(tally.total().jobs), *currency)).collect();
        currencies
            .extend(daily.unlisted.keys().filter(|currency| !daily.total.amounts.contains_key(currency)).map(|currency| (std::cmp::Reverse(0), *currency)));
        currencies.sort_unstable();
        let mut currencies: Vec<_> = currencies.into_iter().map(|(_, currency)| currency).collect();
        currencies.truncate(MAX_CURRENCIES);
        let currency = ask.currency.filter(|chosen| currencies.contains(chosen)).or_else(|| currencies.first().copied()).unwrap_or(Currency::USD);
        ask.currency = ask.currency.filter(|chosen| *chosen == currency);

        let mut all = Sum::default();
        all.add(&daily.total, currency);
        let older = daily.unlisted.get(&currency).map_or(0, |money| money.micros);
        // Of everything, what has no day any more is a part; of some days it only may be.
        let counted = if ask.span == Span::All { older } else { 0 };
        let total = format_money(Money::new(currency, all.tally.total().micros.saturating_add(counted)));

        let grouped = (ask.by != GroupBy::Day).then(|| log.summary(period, ask.by, usize::MAX, &day_of));
        let mut groups: Vec<_> = match &grouped {
            Some(grouped) => grouped.rows.iter().collect(),
            // The latest day first.
            None => daily.rows.iter().rev().collect(),
        };
        // What was only charged in another currency is listed under that one.
        groups.retain(|(_, row)| row.amounts.is_empty() || row.amounts.contains_key(&currency));
        let cost = |row: &SummaryRow| row.amounts.get(&currency).map_or(0, |tally| tally.total().micros);
        if ask.by != GroupBy::Day {
            // Stable: the log's own order decides between equals.
            groups.sort_by_key(|(_, row)| std::cmp::Reverse(cost(row)));
        }
        let most = groups.iter().map(|(_, row)| cost(row)).max().unwrap_or(0);
        let row = |name: String, about: String, sum: &Sum, also: Vec<String>| {
            let part = sum.tally.total();
            let priced = part.jobs > 0;
            let words = SummaryRow { unpriced: sum.unpriced, unpriced_unresolved: sum.unpriced_unresolved, ..SummaryRow::default() };
            let said = [about, if priced { made_of(&sum.tally, currency) } else { String::new() }];
            Row {
                name,
                hint: said.into_iter().filter(|part| !part.is_empty()).chain(unpriced(&words)).chain(also).collect::<Vec<_>>().join(" · "),
                amount: if priced { format_money(Money::new(currency, part.micros)) } else { "No price".to_owned() },
                // The ones the amount beside it is for; the hint counts the others.
                jobs: jobs(if priced { part.jobs } else { sum.unpriced.saturating_add(sum.unpriced_unresolved) }),
                share: if most == 0 { 0.0 } else { (part.micros as f64 / most as f64).clamp(0.0, 1.0) as f32 },
            }
        };
        let mut rows: Vec<Row> = groups
            .iter()
            .take(MAX_ROWS)
            .map(|(group, of)| {
                let (name, about) = called(group, log, names, today);
                let mut sum = Sum::default();
                sum.add(of, currency);
                let others = of.amounts.iter().filter(|(other, _)| **other != currency).take(MAX_CURRENCIES);
                row(name, about, &sum, others.map(|(other, tally)| format!("also {}", format_money(Money::new(*other, tally.total().micros)))).collect())
            })
            .collect();
        if let Some(more) = groups.get(MAX_ROWS..).filter(|more| !more.is_empty()) {
            let mut sum = Sum::default();
            more.iter().for_each(|(_, of)| sum.add(of, currency));
            let mut rest = row(format!("{} more", more.len()), String::new(), &sum, Vec::new());
            rest.share = rest.share.min(1.0);
            rows.push(rest);
        }

        let mut agent = Sum::default();
        let by_model = || log.summary(period, GroupBy::Model, usize::MAX, &day_of);
        agent.add(&grouped.as_ref().filter(|_| ask.by == GroupBy::Model).map_or_else(|| by_model().agent_chat(), Summary::agent_chat), currency);
        let (bars, days_per_bar) = bars(&daily.rows, first, today, currency);
        let drift = notable_drift(&daily, names.catalog).iter().map(|drift| drifted(drift, names)).collect();
        Self {
            ask,
            period,
            today,
            currency,
            total,
            behind: behind(all.tally.total().jobs, daily.total.jobs(), counted > 0),
            jobs: daily.total.jobs(),
            any: log.entries().next().is_some() || log.unpriced().len() > 0 || !daily.total.is_empty() || !currencies.is_empty() || daily.unlisted_unpriced > 0,
            currencies,
            lines: lines(&all, &agent, older, daily.unlisted_unpriced, ask.span, currency),
            bars,
            days_per_bar,
            rows,
            drift,
        }
    }

    /// There is nothing of this period to show, whatever else there is.
    pub fn is_empty(&self) -> bool {
        self.jobs == 0 && self.lines.is_empty()
    }
}

/// The name of a group, and what else there is to say about it.
fn called(group: &Group, log: &UsageLog, names: &Names<'_>, today: i64) -> (String, String) {
    match group {
        Group::Day(day) => (if *day == today { "Today".to_owned() } else { day_words(*day, today) }, String::new()),
        Group::Provider(provider) => (provider_name(provider).to_owned(), String::new()),
        Group::Model { provider, model } => match agent_chat(model) {
            Some(asked) => {
                let known = names.catalog.and_then(|catalog| catalog.models().find(|known| known.provider == *provider && known.provider_model == asked));
                (format!("Agent chat: {}", known.map_or(asked, |known| known.label.as_str())), provider_name(provider).to_owned())
            }
            None => (label(names, model), provider_name(provider).to_owned()),
        },
        Group::Project(None) => ("No project noted".to_owned(), "charged before NodeCraft noted it".to_owned()),
        Group::Project(Some(id)) => {
            let open = if *id == names.project { "open now" } else { "" };
            let name = log.project_name(*id).map(str::to_owned).unwrap_or_else(|| {
                if *id == names.project {
                    return "This project".to_owned();
                }
                let id = id.to_string();
                format!("Project {}", id.get(..8).unwrap_or(&id))
            });
            (name, open.to_owned())
        }
    }
}

fn label(names: &Names<'_>, model: &str) -> String {
    names.catalog.and_then(|catalog| catalog.get(model)).map_or(model, |found| found.label.as_str()).to_owned()
}

fn drifted(drift: &nodecraft_exec::cost::Drift, names: &Names<'_>) -> String {
    let of = if drift.differing == drift.jobs { "all".to_owned() } else { drift.differing.to_string() };
    format!(
        "{}: {of} of the last {} were charged {} together, not the {} NodeCraft expected. Its price here may be out of date.",
        label(names, &drift.model),
        jobs(drift.jobs),
        format_money(drift.charged),
        format_money(drift.quoted),
    )
}

fn lines(all: &Sum, agent: &Sum, older: u64, older_unpriced: u64, span: Span, currency: Currency) -> Vec<Line> {
    let amount = |micros: u64| format_money(Money::new(currency, micros));
    let mut lines = Vec::new();
    for kind in Kind::STACK {
        let part = kind.of(&all.tally);
        let (name, hint) = match kind {
            Kind::Charged => ("Charged", "What the provider says, or you confirmed"),
            Kind::Estimated => ("Estimated", "Finished, but the provider doesn't say what it charged"),
            Kind::Running => ("Running", "Held at the estimate until they finish"),
            Kind::Unresolved | Kind::Apart => ("May have been billed", "Counted at the estimate until you decide"),
        };
        if part.jobs > 0 {
            lines.push(Line { kind, name, hint, amount: amount(part.micros), jobs: jobs(part.jobs), open: kind == Kind::Unresolved });
        }
    }
    let chats = agent.tally.total();
    if chats.jobs > 0 {
        let hint = "What the agent's own chat model cost, by the tokens it used; part of the amounts above";
        lines.push(Line { kind: Kind::Apart, name: "Of that, agent chat", hint, amount: amount(chats.micros), jobs: requests(chats.jobs), open: false });
    }
    let mut apart = |name, hint, amount: String, count: u64| lines.push(Line { kind: Kind::Apart, name, hint, amount, jobs: jobs(count), open: false });
    if all.unpriced > 0 {
        apart("No known price", "Finished; not in the amounts here", String::new(), all.unpriced);
    }
    if all.unpriced_unresolved > 0 {
        apart("No known price, may have been billed", "Not in the amounts here; check the provider's own records", String::new(), all.unpriced_unresolved);
    }
    let unknown = agent.unpriced.saturating_add(agent.unpriced_unresolved);
    if unknown > 0 {
        let hint = "What the agent's own chat model cost isn't known: it is in no budget either";
        let name = "Of those without a price, agent chat";
        lines.push(Line { kind: Kind::Apart, name, hint, amount: String::new(), jobs: requests(unknown), open: false });
    }
    if older_unpriced > 0 {
        lines.push(Line {
            kind: Kind::Apart,
            name: "Older jobs without a known price",
            hint: "Their days are no longer kept",
            amount: String::new(),
            jobs: jobs(older_unpriced),
            open: false,
        });
    }
    if older > 0 {
        let hint = if span == Span::All { "Their days and models are no longer kept" } else { "Not in the amount above; their days are no longer kept" };
        lines.push(Line { kind: Kind::Apart, name: "Older charges", hint, amount: amount(older), jobs: String::new(), open: false });
    }
    lines
}

/// The days as bars, the last of which ends today, and how many days each has.
fn bars(rows: &[(Group, SummaryRow)], first: Option<i64>, today: i64, currency: Currency) -> (Vec<Bar>, i64) {
    let days = rows.iter().filter_map(|(group, row)| match group {
        Group::Day(day) => Some((*day, row.amounts.get(&currency)?)),
        _ => None,
    });
    let Some(first) = first.or_else(|| days.clone().map(|(day, _)| day).min()) else { return (Vec::new(), 1) };
    let count = today.saturating_sub(first).saturating_add(1).max(1);
    // Whole weeks, once a day has no room of its own.
    let each = if count <= MAX_BARS { 1 } else { ((count - 1) / MAX_BARS / 7).saturating_add(1).saturating_mul(7) };
    let number = (count - 1) / each + 1;
    let mut bars: Vec<Bar> = (0..number)
        .rev()
        .map(|back| {
            let last = today.saturating_sub(back.saturating_mul(each));
            Bar { first: last.saturating_sub(each - 1).max(first), last, tally: Tally::default() }
        })
        .collect();
    for (day, tally) in days {
        let back = usize::try_from(today.saturating_sub(day) / each).ok();
        if let Some(bar) = back.and_then(|back| bars.iter_mut().rev().nth(back)) {
            add(&mut bar.tally, tally);
        }
    }
    (bars, each)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_exec::cost::{Charge, UsageEntry};
    use nodecraft_types::NodeId;

    const DAY: u64 = 86_400_000;
    const TODAY: i64 = 20_810;

    fn log(jobs: impl IntoIterator<Item = (u64, u64)>) -> UsageLog {
        let mut log = UsageLog::default();
        for (n, (at_ms, micros)) in jobs.into_iter().enumerate() {
            let entry = UsageEntry {
                at_ms,
                session: "now".into(),
                node: NodeId::from_bytes([1; 16]),
                provider: "p".into(),
                instance: None,
                project: None,
                model: format!("m{n}"),
                cost: Money::new(Currency::USD, micros),
                idempotency_key: format!("k{n}"),
                status: Charge::Estimate,
                basis: None,
                quoted: None,
            };
            assert!(log.record(entry).unwrap());
        }
        log
    }

    fn read(log: &UsageLog, span: Span, by: GroupBy) -> Figures {
        let calendar = Calendar::of(jiff::tz::TimeZone::UTC);
        let names = Names { catalog: None, project: ProjectId::from_bytes([1; 16]) };
        Figures::read(log, Ask { span, by, currency: None }, TODAY, &calendar, &names)
    }

    fn at(day: i64) -> u64 {
        u64::try_from(day).unwrap() * DAY
    }

    #[test]
    fn bars_hold_every_charge_of_the_time_once() {
        let days = [0, 6, 7, 29, 30, 89, 90, 100, 700, 20_810];
        let log = log(days.map(|back| (at(TODAY - back) + 5, 1_000_000)));
        for (span, bars, each, held) in [(Span::Week, 7, 1, 2), (Span::Month, 30, 1, 4), (Span::Quarter, 90, 1, 6), (Span::All, 91, 231, 10)] {
            let figures = read(&log, span, GroupBy::Model);
            assert_eq!((figures.bars.len(), figures.days_per_bar), (bars, each), "{span:?}");
            assert_eq!(figures.bars.iter().map(Bar::total).sum::<u64>(), held * 1_000_000, "{span:?}");
            assert_eq!(figures.total, format!("{held}.00 USD"));
            assert_eq!(figures.bars.last().unwrap().last, TODAY);
            assert!(figures.bars.windows(2).all(|pair| pair[0].last + 1 == pair[1].first), "no day is missing or in two bars");
        }
        // A quarter and two days have no bar each any more.
        let figures = read(&self::log([(at(TODAY - 92), 1)]), Span::All, GroupBy::Day);
        assert_eq!((figures.bars.len(), figures.days_per_bar), (14, 7));
    }

    /// The clock was set back, or a file lies: such a charge is still counted, as today's.
    #[test]
    fn a_charge_of_a_day_to_come_counts_as_todays() {
        for at_ms in [at(TODAY + 3), u64::MAX] {
            let figures = read(&log([(at_ms, 40_000)]), Span::Week, GroupBy::Day);
            assert_eq!((figures.bars.last().unwrap().total(), figures.rows.len()), (40_000, 1));
            assert_eq!(figures.rows[0].name, "Today");
        }
    }

    #[test]
    fn rows_past_the_most_are_added_up_in_one() {
        let count = MAX_ROWS as u64 + 20;
        let log = log((0..count).map(|n| (at(TODAY), 1_000 * (n + 1))));
        let figures = read(&log, Span::Week, GroupBy::Model);
        assert_eq!(figures.rows.len(), MAX_ROWS + 1);
        assert_eq!((figures.rows[0].name.as_str(), figures.rows[0].share), ("m119", 1.0));
        let rest = figures.rows.last().unwrap();
        assert_eq!((rest.name.as_str(), rest.amount.as_str(), rest.jobs.as_str()), ("20 more", "0.21 USD", "20 jobs"));
    }

    /// Charges the log only keeps a total of are said beside the days, and counted in everything.
    #[test]
    fn charges_that_left_the_list_have_their_own_line() {
        let mut log = UsageLog::default();
        let kept = nodecraft_exec::cost::MAX_USAGE_ENTRIES as u64;
        for n in 0..kept + 2 {
            let entry = UsageEntry { at_ms: at(TODAY), idempotency_key: format!("k{n}"), ..self::log([(0, 1_000_000)]).entries().next().unwrap().clone() };
            let key = entry.idempotency_key.clone();
            assert!(log.record(entry).unwrap());
            log.settle("p", &key, Money::new(Currency::USD, 1_000_000), Charge::Actual).unwrap();
        }
        let older = |figures: &Figures| figures.lines.iter().find(|line| line.name == "Older charges").map(|line| (line.hint, line.amount.clone())).unwrap();
        let started = std::time::Instant::now();
        let (all, week) = (read(&log, Span::All, GroupBy::Provider), read(&log, Span::Week, GroupBy::Provider));
        println!("two readings of {kept} charges: {:?}", started.elapsed());
        assert_eq!((all.total, week.total.clone()), (format!("{}.00 USD", kept + 2), format!("{kept}.00 USD")));
        assert_eq!((all.behind, week.behind.clone()), (format!("{kept} jobs and older charges"), format!("{kept} jobs")));
        assert_eq!(older(&week), ("Not in the amount above; their days are no longer kept", "2.00 USD".to_owned()));
        assert_eq!(older(&read(&log, Span::All, GroupBy::Provider)).1, "2.00 USD");
    }

    /// The agent's own model has its lines and rows, apart from a card's jobs of the same model (#1264).
    #[test]
    fn what_the_agents_chat_cost_is_told_apart() {
        use nodecraft_exec::cost::{UnpricedOutcome, UsageMetadata, agent_chat_model};
        let mut log = UsageLog::default();
        let mut ask = |key: &str, model: &str, micros: Option<u64>, outcome| {
            let asked = UsageMetadata {
                at_ms: at(TODAY),
                session: "now",
                project: None,
                node: NodeId::from_bytes([0; 16]),
                provider: "anthropic",
                instance: None,
                model,
                idempotency_key: key,
            };
            let mut permit = log.reserve_metadata(asked).unwrap();
            match micros {
                Some(micros) => {
                    log.finalize_metadata_as(&mut permit, Money::new(Currency::USD, micros), Some(nodecraft_exec::cost::Basis::Measured)).map(|_| ()).unwrap()
                }
                None => assert!(log.note_unpriced(&permit, outcome)),
            }
        };
        let chat = agent_chat_model("claude-opus-5-5");
        for (key, model, micros, outcome) in [
            ("a", "claude-opus-5-5", Some(300_000), UnpricedOutcome::Finished),
            ("b", chat.as_str(), Some(20_000), UnpricedOutcome::Finished),
            ("c", chat.as_str(), Some(10_000), UnpricedOutcome::Finished),
            ("d", chat.as_str(), None, UnpricedOutcome::Finished),
            ("e", chat.as_str(), None, UnpricedOutcome::Unknown),
        ] {
            ask(key, model, micros, outcome);
        }
        let catalog = Catalog::builtin().unwrap();
        let names = Names { catalog: Some(&catalog), project: ProjectId::from_bytes([1; 16]) };
        for by in [GroupBy::Model, GroupBy::Day, GroupBy::Provider] {
            let figures = Figures::read(&log, Ask { span: Span::Week, by, currency: None }, TODAY, &Calendar::of(jiff::tz::TimeZone::UTC), &names);
            assert_eq!(figures.total, "0.33 USD", "{by:?}");
            let line = |name: &str| figures.lines.iter().find(|line| line.name == name).map(|line| (line.amount.as_str(), line.jobs.as_str()));
            assert_eq!(line("Of that, agent chat"), Some(("0.03 USD", "2 requests")), "{by:?}");
            assert_eq!(line("Of those without a price, agent chat"), Some(("", "2 requests")), "{by:?}");
            if by == GroupBy::Model {
                let rows: Vec<_> = figures.rows.iter().map(|row| (row.name.as_str(), row.amount.as_str())).collect();
                assert_eq!(rows, [("claude-opus-5-5", "0.30 USD"), ("Agent chat: Claude Opus 5.5", "0.03 USD")]);
            }
        }
        let figures = read(&self::log([(at(TODAY), 1)]), Span::Week, GroupBy::Model);
        assert!(!figures.lines.iter().any(|line| line.name.contains("gent chat")), "nothing is said of a chat there was none of");
    }

    #[test]
    fn an_amount_says_how_many_of_the_jobs_it_is_for() {
        for ((priced, all, older), said) in [
            ((1, 1, false), "1 job"),
            ((4, 6, false), "4 of 6 jobs"),
            ((0, 1, false), "0 of 1 job"),
            ((4, 6, true), "4 of 6 jobs and older charges"),
            ((0, 0, true), "older charges only"),
        ] {
            assert_eq!(behind(priced, all, older), said);
        }
    }

    #[test]
    fn a_year_is_named_only_when_it_is_another() {
        let today = i64::try_from("2026-12-23".parse::<Date>().unwrap().days_since_epoch()).unwrap();
        assert_eq!((day_words(today, today).as_str(), day_words(today - 365, today).as_str()), ("23 Dec", "23 Dec 2025"));
        assert_eq!(day_words(-1, today), "1 Jan 1970");
    }
}
