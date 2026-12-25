//! What the log notes about its charges, and what was spent added up from it.
use super::*;

const A: ProjectId = ProjectId::from_bytes([1; 16]);
const B: ProjectId = ProjectId::from_bytes([2; 16]);
const DAY: u64 = 86_400_000;

fn eur(micros: u64) -> Money {
    Money::new(Currency::EUR, micros)
}

fn target(provider: &str) -> nodecraft_types::ProviderTarget {
    nodecraft_types::ProviderTarget::default_instance(provider).unwrap()
}

/// A charge of `provider`'s `model` at `at_ms`, reserved at `cost`.
fn reserve(log: &mut UsageLog, key: &str, at_ms: u64, provider: &str, model: &str, cost: Money) {
    let entry = UsageEntry { at_ms, provider: provider.into(), model: model.into(), cost, ..charge(key, 0, Charge::Estimate) };
    assert!(log.record(entry).unwrap());
}

fn shell<'a>(key: &'a str, at_ms: u64) -> UsageMetadata<'a> {
    UsageMetadata { at_ms, session: "now", project: Some(A), node: id(7), provider: "fal", instance: None, model: "fal.sound", idempotency_key: key }
}

fn by(log: &UsageLog, by: GroupBy) -> Summary {
    log.summary(Period::default(), by, 100, &|ms| i64::try_from(ms / DAY).unwrap())
}

fn saved(log: &UsageLog) -> serde_json::Value {
    serde_json::to_value(log).unwrap()
}

/// Noting where an amount comes from changes nothing about the money: the same settlement with and
/// without it leaves the same totals, and a log that notes nothing is saved as before.
#[test]
fn notes_never_change_what_budgets_count_and_leave_older_logs_alone() {
    let settled = |basis| {
        let mut log = UsageLog::default();
        reserve(&mut log, "a", 1, "runway", "runway.gen4", usd(500_000));
        log.settle_target_as(&target("runway"), "a", usd(350_000), basis).unwrap();
        log
    };
    let (plain, noted) = (settled(None), settled(Some(Basis::Reported)));
    assert_eq!(plain.spent("now"), noted.spent("now"));
    assert_eq!(noted.spent("now").project, [(Currency::USD, usd(350_000))].into());
    let entry = noted.charge("runway", "a").unwrap();
    assert_eq!((entry.basis, entry.quoted, entry.status), (Some(Basis::Reported), Some(usd(500_000)), Charge::Actual));
    assert_ne!(plain, noted, "so the noted log is saved");

    let old = saved(&plain).to_string();
    for field in ["basis", "quoted", "unpriced", "project_names"] {
        assert!(!old.contains(field), "{field}: an older NodeCraft would refuse the log");
    }
    let read: UsageLog = serde_json::from_value(saved(&noted)).unwrap();
    assert_eq!(read, noted);
    // Unresolved is no amount anyone stands for.
    let mut lost = UsageLog::default();
    reserve(&mut lost, "a", 1, "runway", "runway.gen4", usd(500_000));
    lost.settle_target(&target("runway"), "a", usd(500_000), Charge::Unresolved).unwrap();
    assert_eq!((lost.charge("runway", "a").unwrap().basis, lost.charge("runway", "a").unwrap().quoted), (None, None));
}

#[test]
fn a_persons_decision_is_noted_as_theirs() {
    let mut log = UsageLog::default();
    reserve(&mut log, "a", 1, "t", "m", usd(500_000));
    log.settle("t", "a", usd(500_000), Charge::Unresolved).unwrap();
    let token = log.unresolved_charges().first().unwrap().token;
    let decision = BillingDecision {
        provider: "t".into(),
        instance: None,
        idempotency_key: "a".into(),
        token,
        resolution: Resolution::Settled { cost: usd(420_000) },
        note: None,
    };
    log.resolve_unresolved(&decision, 2).unwrap();
    let entry = log.charge("t", "a").unwrap();
    assert_eq!((entry.basis, entry.quoted), (Some(Basis::Confirmed), Some(usd(500_000))));
    let total = by(&log, GroupBy::Provider).total.amounts.remove(&Currency::USD).unwrap();
    assert_eq!((total.charged, total.unresolved.jobs), (Part { micros: 420_000, jobs: 1 }, 0));
}

#[test]
fn a_job_without_a_price_is_noted_and_never_counted_as_money() {
    let mut log = UsageLog::default();
    let mut permit = log.reserve_metadata(shell("a", 5)).unwrap();
    let before = log.spent_in("now", Some(A));
    assert!(log.note_unpriced(&permit, UnpricedOutcome::Unknown));
    assert!(log.note_unpriced(&permit, UnpricedOutcome::Finished), "the same job, now finished");
    let noted: Vec<_> = log.unpriced().map(|job| (job.idempotency_key.as_str(), job.at_ms, job.project, job.outcome)).collect();
    assert_eq!(noted, [("a", 5, Some(A), UnpricedOutcome::Finished)]);
    assert_eq!(log.spent_in("now", Some(A)), before);
    assert!(!log.has_recorded("fal", "a").unwrap(), "it was never charged, so it can still be");
    assert_eq!(serde_json::from_value::<UsageLog>(saved(&log)).unwrap().unpriced().count(), 1);

    // Its provider names an amount after all.
    log.finalize_metadata_as(&mut permit, usd(7), Some(Basis::Reported)).unwrap();
    assert_eq!((log.unpriced().count(), log.entries().count()), (0, 1));
    assert_eq!(log.entries().next().unwrap().basis, Some(Basis::Reported));
    assert!(!log.note_unpriced(&permit, UnpricedOutcome::Unknown), "a used reservation notes nothing");
    let other = UsageLog::default().reserve_metadata(shell("b", 5)).unwrap();
    assert!(!log.note_unpriced(&other, UnpricedOutcome::Unknown), "nor does another log's");
}

/// A job is noted before it is sent, and only that note is taken back when it wasn't.
#[test]
fn a_note_made_before_sending_is_taken_back_alone() {
    let mut log = UsageLog::default();
    let permit = log.reserve_metadata(shell("a", 5)).unwrap();
    assert!(log.note_out(&permit) && !log.note_out(&permit), "new only once");
    assert_eq!(serde_json::from_value::<UsageLog>(saved(&log)).unwrap().unpriced().map(|job| job.outcome).collect::<Vec<_>>(), [UnpricedOutcome::Unknown]);
    log.take_back(&permit);
    assert_eq!(log.unpriced().count(), 0);
    // One an earlier run left under the same key stays as it is.
    log.note_unpriced(&permit, UnpricedOutcome::Finished);
    assert!(!log.note_out(&permit));
    assert_eq!(log.unpriced().map(|job| job.outcome).collect::<Vec<_>>(), [UnpricedOutcome::Finished]);
    let mut other = UsageLog::default();
    assert!(!other.note_out(&permit), "another log's reservation notes nothing");
    other.take_back(&permit);
}

/// What a session that ended left out is noted by the next one, without a reservation.
#[test]
fn a_lost_job_is_noted_once_and_only_while_nothing_else_is_known_of_it() {
    let fal = target("fal");
    let lost = |key: &str| UnpricedJob {
        at_ms: 5,
        session: "now".into(),
        node: id(7),
        provider: "fal".into(),
        instance: None,
        project: Some(A),
        model: "fal.sound".into(),
        idempotency_key: key.into(),
        outcome: UnpricedOutcome::Unknown,
    };
    let mut log = UsageLog::default();
    assert!(log.note_lost(&fal, lost("a")) && log.note_lost(&fal, lost("a")));
    assert_eq!((log.unpriced().count(), log.entries().count()), (1, 0));
    assert_eq!(serde_json::from_value::<UsageLog>(saved(&log)).unwrap(), log);
    // An amount recorded for it later takes its place, and it isn't noted beside that.
    log.record(charge("a", 6, Charge::Actual)).unwrap();
    let charged = log.entries().next().unwrap().clone();
    let of = target(&charged.provider);
    let again = UnpricedJob { provider: charged.provider, ..lost("a") };
    assert!(!log.note_lost(&of, again));
    // Nor is one a person decided about.
    reserve(&mut log, "b", 1, "fal", "fal.sound", usd(500_000));
    log.settle("fal", "b", usd(500_000), Charge::Unresolved).unwrap();
    let token = log.unresolved_charges().first().unwrap().token;
    let released = BillingDecision { provider: "fal".into(), instance: None, idempotency_key: "b".into(), token, resolution: Resolution::Released, note: None };
    log.resolve_unresolved(&released, 2).unwrap();
    assert!(!log.note_lost(&fal, lost("b")));
    // Texts a saved log would be refused for, and another provider's job.
    for refused in [lost(""), UnpricedJob { session: String::new(), ..lost("c") }, UnpricedJob { model: "m".repeat(MAX_TEXT + 1), ..lost("c") }] {
        assert!(!log.note_lost(&fal, refused));
    }
    assert!(!log.note_lost(&target("runway"), lost("c")));
}

#[test]
fn the_newest_jobs_without_a_price_are_kept_and_the_rest_counted() {
    let mut log = UsageLog::default();
    for n in 0..MAX_UNPRICED + 3 {
        let permit = log.reserve_metadata(shell(&format!("k{n}"), n as u64)).unwrap();
        assert!(log.note_unpriced(&permit, UnpricedOutcome::Finished));
    }
    assert_eq!((log.unpriced().len(), log.unpriced_dropped()), (MAX_UNPRICED, 3));
    assert_eq!(log.unpriced().next().unwrap().idempotency_key, "k3");
    let all = by(&log, GroupBy::Model);
    assert_eq!((all.total.unpriced, all.unlisted_unpriced), (MAX_UNPRICED as u64, 3));
    let since = log.summary(Period { from_ms: Some(10), to_ms: None }, GroupBy::Model, 9, &|_| 0);
    assert_eq!((since.total.unpriced, since.unlisted_unpriced), (MAX_UNPRICED as u64 - 7, 0), "those are older than the period");
}

#[test]
fn only_charged_projects_are_named() {
    let mut log = UsageLog::default();
    log.name_project(A, "Harbour");
    assert_eq!(log.project_name(A), None, "nothing was charged for it");
    log.record(UsageEntry { project: Some(A), ..charge("a", 1, Charge::Actual) }).unwrap();
    log.name_project(A, "  Harbour\n\u{202e}at dawn ");
    assert_eq!(log.project_name(A), Some("Harbour at dawn"));
    log.name_project(A, " \u{200b}");
    assert_eq!(log.project_name(A), Some("Harbour at dawn"), "a name nobody can read isn't one");
    log.name_project(A, &"é".repeat(400));
    assert_eq!(log.project_name(A).map(str::len), Some(MAX_PROJECT_NAME));
    let read: UsageLog = serde_json::from_value(saved(&log)).unwrap();
    assert_eq!(read, log);
}

#[test]
fn a_damaged_or_hostile_file_is_refused() {
    let mut log = UsageLog::default();
    reserve(&mut log, "a", 1, "runway", "runway.gen4", usd(500_000));
    reserve(&mut log, "b", 1, "runway", "runway.gen4", usd(500_000));
    log.settle_target_as(&target("runway"), "a", usd(350_000), Some(Basis::Reported)).unwrap();
    let permit = log.reserve_metadata(shell("c", 5)).unwrap();
    assert!(log.note_unpriced(&permit, UnpricedOutcome::Unknown));
    let good = saved(&log);
    assert!(serde_json::from_value::<UsageLog>(good.clone()).is_ok());
    let refused = |what: &str, change: &dyn Fn(&mut serde_json::Value)| {
        let mut file = good.clone();
        change(&mut file);
        assert!(serde_json::from_value::<UsageLog>(file).is_err(), "{what}");
    };
    refused("an open charge with a basis", &|file| file["entries"][1]["basis"] = "reported".into());
    refused("an unknown basis", &|file| file["entries"][0]["basis"] = "guessed".into());
    refused("a quote in another currency", &|file| file["entries"][0]["quoted"] = serde_json::to_value(eur(5)).unwrap());
    refused("a quote without a basis", &|file| {
        file["entries"][0].as_object_mut().unwrap().remove("basis");
    });
    refused("an absurd quote", &|file| file["entries"][0]["quoted"] = serde_json::to_value(usd(u64::MAX)).unwrap());
    refused("a job without a key", &|file| file["unpriced"][0]["idempotency_key"] = "".into());
    refused("a job with a huge model", &|file| file["unpriced"][0]["model"] = "m".repeat(MAX_TEXT + 1).into());
    refused("the same job twice", &|file| {
        let job = file["unpriced"][0].clone();
        file["unpriced"].as_array_mut().unwrap().push(job);
    });
    refused("too many jobs", &|file| file["unpriced"] = vec![file["unpriced"][0].clone(); MAX_UNPRICED + 1].into());
}

/// The log holds what every budget counts, so no file name may make it unreadable.
#[test]
fn a_projects_name_never_makes_the_log_unreadable() {
    let mut log = UsageLog::default();
    log.record(UsageEntry { project: Some(A), ..charge("a", 1, Charge::Actual) }).unwrap();
    for name in ["\u{200e} Harbour", "\u{feff} Harbour", "\u{200f}\u{200f} Harbour", "\u{1} \u{7}\tHarbour", " \u{feff} Harbour \u{200b} \u{1}"] {
        log.name_project(A, "before");
        log.name_project(A, name);
        assert_eq!(log.project_name(A), Some("Harbour"), "{name:?}");
        let read: UsageLog = serde_json::from_value(saved(&log)).unwrap_or_else(|e| panic!("{name:?}: {e}"));
        assert_eq!(read, log, "{name:?}");
    }
    // A file with names NodeCraft wouldn't write keeps its charges; such a name is cleaned or left out.
    let long = "x".repeat(MAX_PROJECT_NAME + 1);
    for (name, kept) in [("", None), ("\u{200b} ", None), (" x", Some("x")), ("a\nb", Some("a b")), ("a\u{202e}b", Some("ab")), (&long, long.get(1..))] {
        let mut file = saved(&log);
        file["project_names"] = serde_json::json!({(A.to_string()): name});
        let read: UsageLog = serde_json::from_value(file).unwrap();
        assert_eq!(read.project_name(A), kept, "{name:?}");
        assert!(read.entries().eq(log.entries()));
        assert_eq!(read.spent_in("now", Some(A)), log.spent_in("now", Some(A)));
    }
    let mut file = saved(&log);
    let many = (0..=MAX_PROJECTS as u128).map(|n| (ProjectId::from_bytes(n.to_be_bytes()).to_string(), "x".into())).collect();
    file["project_names"] = serde_json::Value::Object(many);
    assert!(serde_json::from_value::<UsageLog>(file).unwrap().entries().eq(log.entries()));
}

proptest::proptest! {
    #[test]
    fn a_cleaned_name_stays_as_it_is(name in proptest::collection::vec(proptest::prop_oneof![
        proptest::char::any(),
        proptest::sample::select(vec![' ', '\t', '\n', '\u{1}', '\u{85}', '\u{a0}', '\u{200b}', '\u{200e}', '\u{2028}', '\u{3000}', '\u{feff}', 'x', 'é']),
    ], 0..160)) {
        let name: String = name.into_iter().collect();
        let once = super::super::notes::clean(&name);
        proptest::prop_assert!(once.len() <= MAX_PROJECT_NAME && once.trim() == once);
        proptest::prop_assert_eq!(super::super::notes::clean(&once), once);
    }
}

/// Four kinds of charge, two currencies, three days.
fn spending() -> UsageLog {
    let mut log = UsageLog::default();
    reserve(&mut log, "a", DAY + 5, "runway", "runway.gen4", usd(500_000));
    log.settle_target_as(&target("runway"), "a", usd(350_000), Some(Basis::Reported)).unwrap();
    reserve(&mut log, "b", DAY + 6, "fal", "fal.image", usd(40_000));
    log.settle_target_as(&target("fal"), "b", usd(40_000), None).unwrap();
    reserve(&mut log, "c", 2 * DAY, "fal", "fal.image", usd(40_000));
    reserve(&mut log, "d", 2 * DAY, "fal", "fal.video", usd(900_000));
    log.settle_target(&target("fal"), "d", usd(900_000), Charge::Unresolved).unwrap();
    reserve(&mut log, "e", 3 * DAY, "mistral", "mistral.large", eur(5_000_000));
    log.settle_target_as(&target("mistral"), "e", eur(1_000), Some(Basis::Measured)).unwrap();
    let permit = log.reserve_metadata(shell("f", 3 * DAY + 1)).unwrap();
    assert!(log.note_unpriced(&permit, UnpricedOutcome::Finished));
    drop(permit);
    let permit = log.reserve_metadata(shell("g", 3 * DAY + 2)).unwrap();
    assert!(log.note_unpriced(&permit, UnpricedOutcome::Unknown));
    log
}

#[test]
fn spending_is_added_up_by_day_provider_model_and_project_within_each_currency() {
    let log = spending();
    let part = |micros, jobs| Part { micros, jobs };
    let days = by(&log, GroupBy::Day);
    let row =
        |amounts: &[(Currency, Tally)], unpriced, unpriced_unresolved| SummaryRow { amounts: amounts.iter().copied().collect(), unpriced, unpriced_unresolved };
    let first = Tally { charged: part(350_000, 1), estimated: part(40_000, 1), ..Tally::default() };
    let second = Tally { running: part(40_000, 1), unresolved: part(900_000, 1), ..Tally::default() };
    // Counted tokens at list prices are still an estimate of what was charged.
    let third = Tally { estimated: part(1_000, 1), ..Tally::default() };
    assert_eq!(
        days.rows,
        [
            (Group::Day(1), row(&[(Currency::USD, first)], 0, 0)),
            (Group::Day(2), row(&[(Currency::USD, second)], 0, 0)),
            (Group::Day(3), row(&[(Currency::EUR, third)], 1, 1)),
        ]
    );
    assert_eq!(days.total.amounts.get(&Currency::USD).unwrap().total(), part(1_330_000, 4));
    assert_eq!(days.total.amounts.get(&Currency::EUR).unwrap().total(), part(1_000, 1));
    assert_eq!((days.total.jobs(), days.more, days.rest.is_empty(), days.unlisted.is_empty()), (7, 0, true, true));
    for (currency, tally) in &days.total.amounts {
        assert_eq!(log.spent("").project.get(currency).map(|m| m.micros), Some(tally.total().micros), "exactly what budgets count");
    }

    let names = |summary: &Summary| summary.rows.iter().map(|(group, _)| group.clone()).collect::<Vec<_>>();
    let provider = |name: &str| Group::Provider(name.into());
    // Most spent first in the currency most jobs were charged in; the euros come after.
    let providers = by(&log, GroupBy::Provider);
    assert_eq!(names(&providers), [provider("fal"), provider("runway"), provider("mistral")]);
    let model = |provider: &str, model: &str| Group::Model { provider: provider.into(), model: model.into() };
    let models = by(&log, GroupBy::Model);
    assert_eq!(
        names(&models),
        [model("fal", "fal.video"), model("runway", "runway.gen4"), model("fal", "fal.image"), model("mistral", "mistral.large"), model("fal", "fal.sound")]
    );
    let projects = by(&log, GroupBy::Project);
    assert_eq!(names(&projects), [Group::Project(None), Group::Project(Some(A))]);
    for summary in [&providers, &models, &projects] {
        assert_eq!(summary.total, days.total, "every grouping adds up to the same");
    }
}

#[test]
fn a_summary_keeps_to_its_period_its_rows_and_the_persons_calendar() {
    let log = spending();
    let days = |period, limit| log.summary(period, GroupBy::Day, limit, &|ms| i64::try_from(ms / DAY).unwrap());
    let middle = days(Period { from_ms: Some(2 * DAY), to_ms: Some(3 * DAY) }, 10);
    assert_eq!(middle.rows.iter().map(|(group, _)| group.clone()).collect::<Vec<_>>(), [Group::Day(2)]);
    assert_eq!(middle.total.jobs(), 2);
    // Too many days: the latest stay, the rest is still added up.
    let short = days(Period::default(), 1);
    assert_eq!(short.rows.first().map(|(group, _)| group.clone()), Some(Group::Day(3)));
    assert_eq!((short.rows.len(), short.more, short.rest.jobs()), (1, 2, 4));
    // Too many models: the largest stay.
    let models = log.summary(Period::default(), GroupBy::Model, 2, &|_| 0);
    assert_eq!((models.rows.len(), models.more, models.rest.jobs(), models.total.jobs()), (2, 3, 5, 7));
    let none = log.summary(Period::default(), GroupBy::Model, 0, &|_| 0);
    assert_eq!((none.rows.len(), none.more, none.rest.clone()), (0, 5, none.total));
    // An hour west, the third day's first charges are the second day's.
    let west = log.summary(Period::default(), GroupBy::Day, 10, &|ms| (i64::try_from(ms).unwrap() - 3_600_000).div_euclid(DAY as i64));
    assert_eq!(west.rows.last().map(|(group, row)| (group.clone(), row.jobs())), Some((Group::Day(2), 3)));
    assert!(days(Period { from_ms: Some(9 * DAY), to_ms: None }, 10).total.is_empty());
}

#[test]
fn charges_that_left_the_list_are_given_apart() {
    let mut file: serde_json::Value = saved(&spending());
    // As a log that has dropped 2 USD of older charges is saved.
    let more = serde_json::to_value(usd(3_330_000)).unwrap();
    file["project"]["USD"] = more.clone();
    file["sessions"][""] = serde_json::json!({"USD": serde_json::to_value(usd(2_000_000)).unwrap()});
    let log: UsageLog = serde_json::from_value(file).unwrap();
    assert_eq!(by(&log, GroupBy::Day).unlisted, [(Currency::USD, usd(2_000_000))].into());
    assert_eq!(by(&log, GroupBy::Day).total, by(&spending(), GroupBy::Day).total, "never mixed into the rows");
    let since = |from| log.summary(Period { from_ms: Some(from), to_ms: None }, GroupBy::Day, 9, &|_| 0).unlisted.is_empty();
    assert!(since(2 * DAY), "a period the list covers has none");
    assert!(!since(DAY), "one that starts before the oldest listed charge may");
}

#[test]
fn a_model_charged_unlike_its_quote_again_and_again_is_named() {
    let mut log = UsageLog::default();
    let mut n = 0;
    let mut job = |log: &mut UsageLog, model: &str, quoted: u64, charged: u64, basis| {
        n += 1;
        let key = format!("k{n}");
        reserve(log, &key, n, "tripo", model, usd(quoted));
        log.settle_target_as(&target("tripo"), &key, usd(charged), basis).unwrap();
    };
    // Twice is not again and again, a cent on ten is nothing, and an estimate says nothing.
    for (quoted, charged) in [(100, 150), (100, 150), (100, 100), (100, 110)] {
        job(&mut log, "twice", quoted, charged, Some(Basis::Reported));
    }
    for _ in 0..5 {
        job(&mut log, "measured", 100, 500, Some(Basis::Measured));
    }
    // It was put right since: only the latest ten count.
    for _ in 0..9 {
        job(&mut log, "fixed", 100, 150, Some(Basis::Reported));
    }
    for _ in 0..8 {
        job(&mut log, "fixed", 150, 150, Some(Basis::Reported));
    }
    for charged in [150, 100, 150, 160] {
        job(&mut log, "dearer", 100, charged, Some(Basis::Reported));
    }
    let drift = by(&log, GroupBy::Model).drift;
    let expected = Drift { provider: "tripo".into(), model: "dearer".into(), jobs: 4, differing: 3, quoted: usd(300), charged: usd(460) };
    assert_eq!(drift, [expected]);
    // Judged by the period asked about.
    assert!(log.summary(Period { from_ms: Some(n - 1), to_ms: None }, GroupBy::Model, 9, &|_| 0).drift.is_empty());
}

#[test]
fn a_periods_csv_holds_every_charge_the_summary_counts() {
    let mut log = spending();
    log.name_project(A, "=Harbour, \"dawn\"");
    let mut out = Vec::new();
    log.write_period_csv(&mut out, Period { from_ms: Some(2 * DAY), to_ms: None }).unwrap();
    let csv = String::from_utf8(out).unwrap();
    let lines: Vec<&str> = csv.split("\r\n").collect();
    assert_eq!(
        lines.first(),
        Some(&"time_ms,session,node,provider,model,amount,currency,status,idempotency_key,provider_instance,project,project_name,basis,quoted")
    );
    let ends = |n: usize, end: &str| assert!(lines.get(n).unwrap().ends_with(end), "{end}: {lines:?}");
    ends(1, ",fal,fal.image,0.04,USD,estimate,c,,,,,");
    ends(2, ",fal,fal.video,0.9,USD,unresolved,d,,,,,");
    ends(3, ",mistral,mistral.large,0.001,EUR,actual,e,,,,measured,5");
    ends(4, &format!(",fal,fal.sound,,,unpriced,f,,{A},\"'=Harbour, \"\"dawn\"\"\",,"));
    ends(5, &format!(",fal,fal.sound,,,unpriced_unresolved,g,,{A},\"'=Harbour, \"\"dawn\"\"\",,"));
    assert_eq!(lines.len(), 7, "a header, five rows and the last line's end");
    // The export of the list names the same columns.
    assert!(log.to_csv().starts_with("time_ms,session,node,provider,model,amount,currency,status,idempotency_key,project,project_name,basis,quoted\r\n"));
    let _ = B;
}
