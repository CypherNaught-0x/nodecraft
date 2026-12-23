use super::*;
use nodecraft_exec::cost::{Basis, Charge, UnpricedOutcome, UsageEntry, UsageMetadata};
use nodecraft_types::{NodeId, ProjectId, ProviderTarget};
use std::sync::Arc;

const PROJECT: ProjectId = ProjectId::from_bytes([9; 16]);
const DAY: u64 = 86_400_000;
/// 23 December 2026, 10:00 UTC.
const NOW: u64 = 1_797_984_000_000 + 36_000_000;

fn usd(micros: u64) -> Money {
    Money::new(Currency::USD, micros)
}

fn charge(log: &mut UsageLog, at_ms: u64, model: &str, cost: Money, settled: Option<(Money, Option<Basis>)>) {
    let key = format!("k{}", log.listed());
    let entry = UsageEntry {
        at_ms,
        session: "now".into(),
        node: NodeId::from_bytes([1; 16]),
        provider: "tripo".into(),
        instance: None,
        project: Some(PROJECT),
        model: model.into(),
        cost,
        idempotency_key: key.clone(),
        status: Charge::Estimate,
        basis: None,
        quoted: None,
    };
    assert!(log.record(entry).unwrap());
    if let Some((cost, basis)) = settled {
        log.settle_target_as(&ProviderTarget::default_instance("tripo").unwrap(), &key, cost, basis).unwrap();
    }
}

fn session(log: UsageLog) -> crate::Session {
    let project = nodecraft_graph::Project::new(PROJECT, "Test").unwrap();
    let mut session = crate::Session::new(project).unwrap();
    session.swap_resource(Some(UsageSnapshot(Arc::new(log))));
    session
}

fn spending() -> UsageLog {
    let mut log = UsageLog::default();
    charge(&mut log, NOW - 40 * DAY, "old", usd(9_000_000), Some((usd(9_000_000), None)));
    charge(&mut log, NOW - DAY, "tripo.text", usd(200_000), Some((usd(300_000), Some(Basis::Reported))));
    charge(&mut log, NOW, "tripo.image", usd(250_000), None);
    charge(&mut log, NOW, "tripo.text", Money::new(Currency::EUR, 70_000), Some((Money::new(Currency::EUR, 70_000), None)));
    log.name_project(PROJECT, "Harbour");
    let permit = log
        .reserve_metadata(UsageMetadata {
            at_ms: NOW,
            session: "now",
            project: Some(PROJECT),
            node: NodeId::from_bytes([1; 16]),
            provider: "fal",
            instance: None,
            model: "fal.sound",
            idempotency_key: "free?",
        })
        .unwrap();
    assert!(log.note_unpriced(&permit, UnpricedOutcome::Finished));
    log
}

#[test]
fn spending_is_answered_by_day_model_and_project_with_currencies_apart() {
    let mut s = session(spending());
    let from = NOW - 2 * DAY;
    let days = s.dispatch("usage.summary", &json!({"by": "day", "from_ms": from})).unwrap();
    assert_eq!(
        days["rows"],
        json!([
            {"day": "2026-12-22", "jobs": 1, "amounts": [{"currency": "USD", "total": {"micros": 300_000, "text": "0.30 USD", "jobs": 1},
                "charged": {"micros": 300_000, "text": "0.30 USD", "jobs": 1}}]},
            {"day": "2026-12-23", "jobs": 3, "unpriced_jobs": 1, "amounts": [
                {"currency": "EUR", "total": {"micros": 70_000, "text": "0.07 EUR", "jobs": 1}, "estimated": {"micros": 70_000, "text": "0.07 EUR", "jobs": 1}},
                {"currency": "USD", "total": {"micros": 250_000, "text": "0.25 USD", "jobs": 1}, "running": {"micros": 250_000, "text": "0.25 USD", "jobs": 1}}]},
        ])
    );
    assert_eq!((&days["more_rows"], &days["rest"], &days["unlisted"]), (&json!(0), &Value::Null, &json!([])));
    assert_eq!(days["total"]["jobs"], 4);

    let models = s.dispatch("usage.summary", &json!({"limit": 1})).unwrap();
    assert_eq!((&models["by"], &models["rows"][0]["model"], &models["rows"][0]["provider"]), (&json!("model"), &json!("old"), &json!("tripo")));
    assert_eq!((&models["more_rows"], &models["rest"]["jobs"], &models["total"]["jobs"]), (&json!(3), &json!(4), &json!(5)));

    let projects = s.dispatch("usage.summary", &json!({"by": "project"})).unwrap();
    assert_eq!((&projects["rows"][0]["project"], &projects["rows"][0]["project_name"]), (&json!(PROJECT), &json!("Harbour")));
    assert!(!s.can_undo(), "it changes nothing");
}

#[test]
fn a_period_is_checked_and_counted_on_the_callers_calendar() {
    let at = |value: Value| request(&value, || NOW).map(|r| (r.period.from_ms, r.period.to_ms));
    let midnight = NOW - 36_000_000;
    assert_eq!(at(json!({"days": 1})), Ok((Some(midnight), None)));
    assert_eq!(at(json!({"days": 7})), Ok((Some(midnight - 6 * DAY), None)));
    // 10:00 UTC is already the 24th fourteen hours east.
    assert_eq!(at(json!({"days": 1, "utc_offset_minutes": 840})), Ok((Some(midnight + DAY - 840 * 60_000), None)));
    assert_eq!(at(json!({"days": 1, "utc_offset_minutes": -660})), Ok((Some(midnight - DAY + 660 * 60_000), None)));
    assert_eq!(at(json!({"from_ms": 5, "to_ms": 6})), Ok((Some(5), Some(6))));
    assert_eq!(at(json!({})), Ok((None, None)));
    for bad in [
        json!({"days": 0}),
        json!({"days": 3_661}),
        json!({"days": 1, "from_ms": 5}),
        json!({"days": 1, "to_ms": 5}),
        json!({"from_ms": 6, "to_ms": 6}),
        json!({"from_ms": -1}),
        json!({"utc_offset_minutes": 841}),
        json!({"utc_offset_minutes": -2_000_000_000}),
        json!({"limit": 0}),
        json!({"limit": 501}),
        json!({"by": "session"}),
        json!({"unknown": 1}),
    ] {
        assert_eq!(request(&bad, || NOW).err().map(|e| e.kind), Some(ErrorKind::InvalidInput), "{bad}");
    }
    // A clock at either end of time.
    for now in [0, u64::MAX] {
        for offset in [-840, 840] {
            assert!(request(&json!({"days": 3_660, "utc_offset_minutes": offset}), || now).is_ok());
        }
    }
    assert_eq!(day_of(0, -60_000), -1);
}

#[test]
fn a_host_without_a_usage_log_says_so() {
    let project = nodecraft_graph::Project::new(PROJECT, "Test").unwrap();
    let mut s = crate::Session::new(project).unwrap();
    assert_eq!(s.dispatch("usage.summary", &json!({})).unwrap_err().kind, ErrorKind::Unsupported);
}

#[test]
fn an_answer_keeps_to_its_size_and_still_adds_up() {
    let mut log = UsageLog::default();
    for n in 0..60_u64 {
        charge(&mut log, n, &format!("{n}-{}", "m".repeat(400)), usd(1_000 + n), None);
    }
    for n in 0..20_u8 {
        let currency = Currency::try_from(format!("AA{}", char::from(b'A' + n))).unwrap();
        charge(&mut log, 0, "many", Money::new(currency, 5), None);
    }
    let request = request(&json!({"limit": 500}), || NOW).unwrap();
    let whole = bounded(&log, &request, None, MAX_PAGE_JSON_BYTES).unwrap();
    assert_eq!((whole["rows"].as_array().unwrap().len(), &whole["more_rows"]), (61, &json!(0)));
    let many = whole["rows"].as_array().unwrap().iter().find(|row| row["model"] == "many").unwrap();
    assert_eq!((many["amounts"].as_array().unwrap().len(), &many["more_currencies"]), (MAX_CURRENCIES, &json!(4)));
    let small = bounded(&log, &request, None, 20_000).unwrap();
    assert!(serde_json::to_vec(&small).unwrap().len() <= 20_000);
    let rows = small["rows"].as_array().unwrap().len();
    assert!((1..61).contains(&rows), "{rows}");
    assert_eq!(small["more_rows"], json!(61 - rows));
    assert_eq!(small["total"], whole["total"]);
    let (shown, rest) = (small["rows"].as_array().unwrap(), &small["rest"]);
    let jobs: u64 = shown.iter().chain([rest]).map(|row| row["jobs"].as_u64().unwrap()).sum();
    assert_eq!(jobs, 80);
    assert_eq!(bounded(&log, &request, None, 100).unwrap_err().kind, ErrorKind::Overflow);
}

#[test]
fn a_quote_that_keeps_being_wrong_is_reported_unless_it_was_only_a_maximum() {
    let catalog = Catalog::builtin().unwrap();
    let up_to = catalog.models().find(|model| model.up_to).unwrap().id.clone();
    let exact = catalog.models().find(|model| !model.up_to).unwrap().id.clone();
    let mut log = UsageLog::default();
    for _ in 0..3 {
        charge(&mut log, 1, &up_to, usd(100), Some((usd(40), Some(Basis::Reported))));
        charge(&mut log, 1, &exact, usd(100), Some((usd(40), Some(Basis::Reported))));
    }
    let mut s = session(log.clone());
    s.swap_resource(Some(RunCatalog::new(catalog).unwrap()));
    let drift = |s: &mut crate::Session| s.dispatch("usage.summary", &json!({})).unwrap()["price_drift"].clone();
    let named = json!([{"provider": "tripo", "model": exact, "jobs": 3, "differing": 3,
        "quoted": {"currency": "USD", "micros": 300, "text": "0.0003 USD"}, "charged": {"currency": "USD", "micros": 120, "text": "0.00012 USD"}}]);
    assert_eq!(drift(&mut s), named);
    // Costing more than the most it can is worth saying.
    for _ in 0..3 {
        charge(&mut log, 1, &up_to, usd(100), Some((usd(900), Some(Basis::Reported))));
    }
    s.swap_resource(Some(UsageSnapshot(Arc::new(log))));
    assert_eq!(drift(&mut s).as_array().unwrap().len(), 2);
}
