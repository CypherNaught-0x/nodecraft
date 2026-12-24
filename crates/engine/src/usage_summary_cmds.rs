//! What was spent, added up from the usage log: `usage.summary` (read-only).
//!
//! The command answers for any host that installs a [`UsageSnapshot`]: the control channel, the MCP
//! server and the in-canvas agent. The app's own Spending view reads the same
//! [`UsageLog::summary`](nodecraft_exec::cost::UsageLog::summary) directly. Amounts are the log's
//! exact ones, in micros, and are only ever added within one currency; jobs whose price was never
//! known are counted, never given an amount. Every answer is bounded: at most [`MAX_ROWS`] rows, with
//! the others added up as `rest`, [`MAX_CURRENCIES`] currencies a row, and the MCP page budget.

use crate::commands::{CommandSpec, Context, Effect, params};
use crate::ownership_cmds::{MAX_PAGE_JSON_BYTES, invalid, money};
use crate::run_cmds::{RunCatalog, UsageSnapshot};
use nodecraft_catalog::{Catalog, Date};
use nodecraft_exec::cost::{Drift, Group, GroupBy, Part, Period, Summary, SummaryRow, Tally, UsageLog};
use nodecraft_types::{Currency, Error, ErrorKind, Money};
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// Most rows one answer holds.
pub const MAX_ROWS: usize = 500;
/// Rows without a `limit`.
const DEFAULT_ROWS: usize = 100;
/// Most currencies given for one row; nobody is charged in more, but a file may say so.
pub const MAX_CURRENCIES: usize = 16;
/// Longest period `days` can ask for: ten years.
pub const MAX_DAYS: u32 = 3_660;
/// The furthest a time zone is from UTC, in minutes.
const MAX_OFFSET: i32 = 14 * 60;
const DAY_MS: i64 = 86_400_000;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum By {
    Day,
    Provider,
    Model,
    Project,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SummaryParams {
    #[serde(default)]
    by: Option<By>,
    #[serde(default)]
    days: Option<u32>,
    #[serde(default)]
    from_ms: Option<u64>,
    #[serde(default)]
    to_ms: Option<u64>,
    #[serde(default)]
    utc_offset_minutes: Option<i32>,
    #[serde(default)]
    limit: Option<usize>,
}

/// A checked request: how to group, when, on which calendar (its distance from UTC) and how many rows.
struct Request {
    by: GroupBy,
    period: Period,
    offset_ms: i64,
    limit: usize,
}

fn now_ms() -> u64 {
    let since = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
}

/// The day `at_ms` falls on in a calendar `offset_ms` ahead of UTC, counted from 1970-01-01.
fn day_of(at_ms: u64, offset_ms: i64) -> i64 {
    i64::try_from(at_ms).unwrap_or(i64::MAX).saturating_add(offset_ms).div_euclid(DAY_MS)
}

/// The start of the first of `days` calendar days, the one `now` falls on included.
fn since(now: u64, days: u32, offset_ms: i64) -> u64 {
    let first = day_of(now, offset_ms).saturating_sub(i64::from(days).saturating_sub(1));
    u64::try_from(first.saturating_mul(DAY_MS).saturating_sub(offset_ms)).unwrap_or(0)
}

fn request(value: &Value, now: impl Fn() -> u64) -> Result<Request, Error> {
    let p = params::<SummaryParams>(value)?;
    let offset = p.utc_offset_minutes.unwrap_or(0);
    if !(-MAX_OFFSET..=MAX_OFFSET).contains(&offset) {
        return Err(invalid("`utc_offset_minutes` is at most 14 hours either way"));
    }
    let offset_ms = i64::from(offset).saturating_mul(60_000);
    let period = match (p.days, p.from_ms, p.to_ms) {
        (Some(_), from, to) if from.is_some() || to.is_some() => return Err(invalid("give either `days` or `from_ms` and `to_ms`, not both")),
        (Some(days), ..) if !(1..=MAX_DAYS).contains(&days) => return Err(invalid("`days` is from 1 to 3660")),
        (Some(days), ..) => Period { from_ms: Some(since(now(), days, offset_ms)), to_ms: None },
        (None, Some(from), Some(to)) if from >= to => return Err(invalid("`from_ms` must be before `to_ms`")),
        (None, from_ms, to_ms) => Period { from_ms, to_ms },
    };
    let limit = p.limit.unwrap_or(DEFAULT_ROWS);
    if !(1..=MAX_ROWS).contains(&limit) {
        return Err(invalid("`limit` is from 1 to 500"));
    }
    let by = match p.by.unwrap_or(By::Model) {
        By::Day => GroupBy::Day,
        By::Provider => GroupBy::Provider,
        By::Model => GroupBy::Model,
        By::Project => GroupBy::Project,
    };
    Ok(Request { by, period, offset_ms, limit })
}

/// The usage log as it stands, for a host's own view of it.
pub fn usage_log(session: &crate::session::Session) -> Option<&std::sync::Arc<UsageLog>> {
    session.resource::<UsageSnapshot>().map(|usage| &usage.0)
}

/// The [`Summary::drift`] worth telling a person about: a model whose quote is only the most a job can
/// cost is expected to cost less, so that isn't named.
pub fn notable_drift(summary: &Summary, catalog: Option<&Catalog>) -> Vec<Drift> {
    let expected =
        |drift: &Drift| drift.charged.micros < drift.quoted.micros && catalog.and_then(|catalog| catalog.get(&drift.model)).is_some_and(|model| model.up_to);
    summary.drift.iter().filter(|drift| !expected(drift)).cloned().collect()
}

fn part(currency: Currency, part: Part) -> Value {
    let mut out = money(Money::new(currency, part.micros));
    if let Some(out) = out.as_object_mut() {
        out.remove("currency");
        out.insert("jobs".into(), part.jobs.into());
    }
    out
}

/// One currency's amount, with the parts that have any job.
fn tally(currency: Currency, tally: &Tally) -> Value {
    let mut out = Map::new();
    out.insert("currency".into(), String::from(currency).into());
    out.insert("total".into(), part(currency, tally.total()));
    for (name, jobs) in [("charged", tally.charged), ("estimated", tally.estimated), ("running", tally.running), ("unresolved", tally.unresolved)] {
        if jobs.jobs > 0 {
            out.insert(name.into(), part(currency, jobs));
        }
    }
    out.into()
}

fn row(row: &SummaryRow) -> Map<String, Value> {
    let mut amounts: Vec<_> = row.amounts.iter().map(|(currency, tally)| (std::cmp::Reverse(tally.total().jobs), *currency)).collect();
    // The currencies most jobs were charged in first.
    amounts.sort_unstable();
    let mut out = Map::new();
    out.insert("jobs".into(), row.jobs().into());
    out.insert("amounts".into(), amounts.iter().take(MAX_CURRENCIES).filter_map(|(_, currency)| Some(tally(*currency, row.amounts.get(currency)?))).collect());
    if let Some(more) = amounts.len().checked_sub(MAX_CURRENCIES).filter(|more| *more > 0) {
        out.insert("more_currencies".into(), more.into());
    }
    for (name, jobs) in [("unpriced_jobs", row.unpriced), ("unpriced_unresolved_jobs", row.unpriced_unresolved)] {
        if jobs > 0 {
            out.insert(name.into(), jobs.into());
        }
    }
    out
}

fn named(log: &UsageLog, group: &Group, of: &SummaryRow) -> Value {
    let mut out = row(of);
    match group {
        Group::Day(day) => {
            let ms = u64::try_from(*day).unwrap_or(0).saturating_mul(DAY_MS.unsigned_abs());
            // `yyyy-mm-dd`, on the calendar asked for.
            out.insert("day".into(), Date::from_unix_ms(ms).iso().into());
        }
        Group::Provider(provider) => {
            out.insert("provider".into(), provider.as_str().into());
        }
        Group::Model { provider, model } => {
            out.insert("provider".into(), provider.as_str().into());
            out.insert("model".into(), model.as_str().into());
        }
        Group::Project(project) => {
            out.insert("project".into(), json!(project));
            out.insert("project_name".into(), json!(project.and_then(|project| log.project_name(project))));
        }
    }
    out.into()
}

fn answer(log: &UsageLog, request: &Request, catalog: Option<&Catalog>, limit: usize) -> Value {
    let summary = log.summary(request.period, request.by, limit, &|at_ms| day_of(at_ms, request.offset_ms));
    // A part of `total`, whatever the rows stand for.
    let agent = log.summary(request.period, GroupBy::Model, usize::MAX, &|at_ms| day_of(at_ms, request.offset_ms)).agent_chat();
    let by = match request.by {
        GroupBy::Day => "day",
        GroupBy::Provider => "provider",
        GroupBy::Model => "model",
        GroupBy::Project => "project",
    };
    let drift: Vec<_> = notable_drift(&summary, catalog)
        .iter()
        .map(|d| json!({"provider": d.provider, "model": d.model, "jobs": d.jobs, "differing": d.differing, "quoted": money(d.quoted), "charged": money(d.charged)}))
        .collect();
    json!({
        "by": by,
        "from_ms": request.period.from_ms,
        "to_ms": request.period.to_ms,
        "rows": summary.rows.iter().map(|(group, of)| named(log, group, of)).collect::<Vec<_>>(),
        "more_rows": summary.more,
        "rest": (summary.more > 0).then(|| row(&summary.rest)),
        "total": row(&summary.total),
        "agent_chat": (!agent.is_empty()).then(|| row(&agent)),
        "unlisted": summary.unlisted.values().take(MAX_CURRENCIES).map(|amount| money(*amount)).collect::<Vec<_>>(),
        "unlisted_unpriced_jobs": summary.unlisted_unpriced,
        "price_drift": drift,
    })
}

/// The answer in at most `ceiling` bytes of JSON: rows that don't fit are added up in `rest`.
fn bounded(log: &UsageLog, request: &Request, catalog: Option<&Catalog>, ceiling: usize) -> Result<Value, Error> {
    let mut limit = request.limit;
    loop {
        let out = answer(log, request, catalog, limit);
        let size = serde_json::to_vec(&out).map_err(|_| Error::new(ErrorKind::Internal, "the summary couldn't be encoded"))?.len();
        if size <= ceiling {
            return Ok(out);
        }
        if limit == 0 {
            return Err(Error::new(ErrorKind::Overflow, "the summary is too large; ask for a shorter period"));
        }
        limit /= 2;
    }
}

fn run(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let request = request(value, now_ms)?;
    let usage = c.resources.require::<UsageSnapshot>()?;
    let catalog = c.resources.get::<RunCatalog>().map(RunCatalog::catalog);
    Ok(Effect::None { result: bounded(&usage.0, &request, catalog, MAX_PAGE_JSON_BYTES)? })
}

fn enabled(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    request(value, now_ms)?;
    c.resources.require::<UsageSnapshot>().map(|_| ())
}

fn schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": [], "properties": {
        "by": {"type": "string", "enum": ["day", "provider", "model", "project"], "description": "What each row stands for; model without it"},
        "days": {"type": "integer", "minimum": 1, "maximum": MAX_DAYS, "description": "The last days, today included. Not together with from_ms or to_ms"},
        "from_ms": {"type": "integer", "minimum": 0, "description": "Only charges made at or after this time, in ms since 1970-01-01 UTC"},
        "to_ms": {"type": "integer", "minimum": 0, "description": "Only charges made before this time"},
        "utc_offset_minutes": {"type": "integer", "minimum": -MAX_OFFSET, "maximum": MAX_OFFSET, "description": "The calendar days are counted on, in minutes ahead of UTC; 0 (UTC) without it"},
        "limit": {"type": "integer", "minimum": 1, "maximum": MAX_ROWS, "description": "Most rows; 100 without it"}}})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "usage.summary",
        label: "Show spending",
        shortcut: None,
        alternate_shortcuts: &[],
        input_schema: schema,
        params_doc: "{by?: day|provider|model|project (model), days? (≤ 3660) or from_ms? and to_ms?, utc_offset_minutes?, limit? (≤ 500)} -> {by, from_ms, to_ms, rows: [{day | provider | provider, model | project, project_name, jobs, amounts: [{currency, total, charged?, estimated?, running?, unresolved?}], unpriced_jobs?, unpriced_unresolved_jobs?}], more_rows, rest, total, agent_chat, unlisted, unlisted_unpriced_jobs, price_drift}. What was spent, from the usage log. Each amount is {micros, text, jobs}, and currencies are never added together: charged is what the provider said or a person confirmed, estimated is NodeCraft's own figure for finished jobs, running is held for jobs still going, unresolved may have been billed. Unpriced jobs have no known price and no amount. agent_chat is the part of total that the in-canvas agent's own chat model has, null without any; by model its rows are named agent-chat/<model>. rest adds up the rows past the limit, unlisted is older spending the log no longer lists one by one (in total, not in total's rows), and price_drift names models whose provider repeatedly charged something else than was quoted. Read-only.",
        enabled,
        run,
    }]
}

#[cfg(test)]
mod tests;
