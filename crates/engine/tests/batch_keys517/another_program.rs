//! A project whose partial result keeps the key of a lost item, opened by another program than the one that
//! sent it (#1264): `nodecraft-cli`, or a second window, with a usage log of its own and no request kept.
use super::*;
use nodecraft_engine::run_journal::FileJournal;
use nodecraft_engine::spending::record::{FOLDER, SpendingRecord, app_journal};

const BY_USAGE: &str = r#"type = "by_usage", currency = "USD""#;

/// The app, whose batch lost the owl's reply, and what it says of its charges on disk.
fn app(settings: &std::path::Path, pricing: &str) -> (Fixture, String) {
    let journal = app_journal(settings);
    let mut f = fixture_of(catalog(pricing));
    f.host.open_journal(Box::new(FileJournal::at(journal.clone()))).unwrap();
    f.host.share_app_spending(settings, &journal, false).unwrap();
    f.keeper.set("an owl", Mode::LoseReply);
    run(&mut f);
    f.keeper.set("an owl", Mode::Answer);
    f.host.pump(&mut f.session);
    let (_, keys) = missing_owl(&f);
    let [key] = keys.as_slice() else { panic!("{keys:?}") };
    let key = key.clone();
    (f, key)
}

/// The project as `f` has it, opened by a program of its own whose provider has the key of `account`.
fn opened(f: &Fixture, settings: &std::path::Path, window: bool, account: u32, pricing: &str) -> Fixture {
    let mut next = fixture_with(&f.keeper.with_key_of(account), f.session.document().clone(), UsageLog::default(), catalog(pricing), 1);
    let record = if window { SpendingRecord::window(settings) } else { SpendingRecord::guest(settings, true) };
    next.host.share_spending(Arc::new(record.unwrap()));
    next.host.install(&mut next.session);
    next
}

fn again(f: &mut Fixture) -> serde_json::Value {
    f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [PAINTER]})).unwrap()["may_pay_again"].clone()
}

/// What Spending has: the keys of the charges and of the jobs without a price, and how many are open.
fn charges(log: &UsageLog) -> (std::collections::BTreeSet<String>, usize) {
    let priced = log.entries().map(|entry| (entry.idempotency_key.clone(), entry.status == Charge::Unresolved));
    let unpriced = log.unpriced().map(|job| (job.idempotency_key.clone(), job.outcome == nodecraft_exec::cost::UnpricedOutcome::Unknown));
    let all: Vec<_> = priced.chain(unpriced).collect();
    let keys: std::collections::BTreeSet<_> = all.iter().map(|(key, _)| key.clone()).collect();
    assert_eq!(keys.len(), all.len(), "each once: {all:?}");
    (keys, all.iter().filter(|(_, open)| *open).count())
}

/// The other program can't tell with which key the owl was sent, so it buys it under a key of its own, whether
/// the account is another one or not. It says so before, and once the app has taken its log over, Spending has a
/// charge for each request.
#[test]
fn a_lost_item_the_app_has_open_is_bought_anew_with_a_warning_and_a_charge_of_its_own() {
    for (window, account, pricing) in [(false, 1, PER_CALL), (true, 1, PER_CALL), (false, 0, PER_CALL), (false, 1, BY_USAGE)] {
        let case = format!("window {window}, account {account}, {pricing}");
        let settings = tempfile::tempdir().unwrap();
        let (mut app, key) = app(settings.path(), pricing);
        let mut other = opened(&app, settings.path(), window, account, pricing);
        assert_eq!(again(&mut other), json!([{"node": PAINTER, "requests": 1}]), "{case}");
        run(&mut other);
        assert!(active(&other).incomplete.is_none(), "{case}");
        let sent = other.keeper.sent();
        assert!(sent.len() == 3 && sent[2] != key, "{case}: {sent:?}");
        assert_eq!(other.keeper.billed(), 3, "{case}");
        // It ends, and the app takes its log over at its next start.
        other.host.shut_down();
        drop(other);
        app.host.shut_down();
        let project = app.session.document().clone();
        let keeper = app.keeper.clone();
        drop(app);
        let mut app = fixture_with(&keeper, project, UsageLog::default(), catalog(pricing), 1);
        app.host.open_journal(Box::new(FileJournal::at(app_journal(settings.path())))).unwrap();
        app.host.share_app_spending(settings.path(), &app_journal(settings.path()), false).unwrap();
        pump_until(&mut app, &format!("{case}: the log was never taken over"), |app| charges(&app.budget.log.lock().unwrap()).0.len() == 3);
        let (keys, open) = charges(&app.budget.log.lock().unwrap());
        assert_eq!((keys, open), (sent.into_iter().collect(), 1), "{case}");
    }
}

/// A person found in the app that the owl was never billed. Another program doesn't ask under its key: a
/// charge there would be dropped as decided when the logs are joined.
#[test]
fn a_lost_item_whose_charge_was_decided_in_the_app_is_not_asked_for_under_its_key() {
    let settings = tempfile::tempdir().unwrap();
    let (mut app, key) = app(settings.path(), PER_CALL);
    decide(&mut app, "released").unwrap();
    app.host.pump(&mut app.session);
    let mut other = opened(&app, settings.path(), false, 1, PER_CALL);
    assert_eq!(again(&mut other), json!([]), "nothing is owed");
    run(&mut other);
    let sent = other.keeper.sent();
    assert!(sent.len() == 3 && sent[2] != key, "{sent:?}");
    let theirs = other.budget.log.lock().unwrap().clone();
    let mut joined = app.budget.log.lock().unwrap().clone();
    joined.take_over(&theirs).unwrap();
    assert_eq!(charges(&joined), (sent.into_iter().filter(|sent| *sent != key).collect(), 0));
}

/// Where the other programs' logs can't be read the item may be in one of them. That is told, and it is
/// bought under a key of its own too.
#[test]
fn a_lost_item_nobody_can_look_up_is_bought_under_a_key_of_its_own() {
    let settings = tempfile::tempdir().unwrap();
    let (app, key) = app(settings.path(), PER_CALL);
    std::fs::write(app_journal(settings.path()), b"damaged").unwrap();
    let mut other = fixture_with(&app.keeper, app.session.document().clone(), UsageLog::default(), catalog(PER_CALL), 1);
    let record = Arc::new(SpendingRecord::guest(settings.path(), true).unwrap());
    other.host.share_spending(record.clone());
    other.host.install(&mut other.session);
    assert!(record.take_trouble().is_some_and(|trouble| trouble.contains("isn't known")));
    run(&mut other);
    assert!(other.keeper.sent().len() == 3 && other.keeper.sent()[2] != key);
}

/// No program of this computer sent it, as with a project from one's other computer: whoever sent it has the
/// charge in a log of their own, and the batch is finished under the key it kept, without paying twice.
#[test]
fn a_lost_item_no_program_here_knows_is_asked_for_under_the_key_it_kept() {
    let (there, here) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (app, key) = app(there.path(), PER_CALL);
    let mut other = opened(&app, here.path(), false, 0, PER_CALL);
    run(&mut other);
    assert!(active(&other).incomplete.is_none() && here.path().join(FOLDER).exists());
    assert_eq!((other.keeper.sent().last(), other.keeper.billed()), (Some(&key), 2), "the owl's job is the one already paid for");
    assert_eq!(charges(&other.budget.log.lock().unwrap()).0, [key].into());
}

/// The other way round: a second window lost the owl and still runs when the app opens the project. The app reads
/// that window's log too. Once it has taken it over, what a person decides about the charge ends the warning.
#[test]
fn a_lost_item_a_running_window_has_open_is_bought_anew_by_the_app_with_a_warning() {
    for pricing in [PER_CALL, BY_USAGE] {
        let settings = tempfile::tempdir().unwrap();
        let mut window = fixture_of(catalog(pricing));
        window.host.share_spending(Arc::new(SpendingRecord::window(settings.path()).unwrap()));
        window.keeper.set("an owl", Mode::LoseReply);
        run(&mut window);
        window.keeper.set("an owl", Mode::Answer);
        window.host.pump(&mut window.session);
        let (_, keys) = missing_owl(&window);

        let journal = app_journal(settings.path());
        let project = window.session.document().clone();
        let mut app = fixture_with(&window.keeper.with_key_of(1), project, UsageLog::default(), catalog(pricing), 1);
        app.host.open_journal(Box::new(FileJournal::at(journal.clone()))).unwrap();
        app.host.share_app_spending(settings.path(), &journal, false).unwrap();
        app.host.install(&mut app.session);
        assert_eq!(again(&mut app), json!([{"node": PAINTER, "requests": 1}]), "{pricing}");
        run(&mut app);
        let sent = app.keeper.sent();
        assert!(sent.len() == 3 && !keys.contains(&sent[2]), "{pricing}: {sent:?}");
        assert_eq!(app.keeper.billed(), 3, "{pricing}");

        // Both end, and the app takes the log over at its next start, whatever pause its last look asked for.
        window.host.shut_down();
        app.host.shut_down();
        let (keeper, project) = (app.keeper.clone(), app.session.document().clone());
        drop((window, app));
        let mut app = fixture_with(&keeper, project, UsageLog::default(), catalog(pricing), 1);
        app.host.open_journal(Box::new(FileJournal::at(journal.clone()))).unwrap();
        app.host.share_app_spending(settings.path(), &journal, false).unwrap();
        pump_until(&mut app, &format!("{pricing}: the log was never taken over"), |app| charges(&app.budget.log.lock().unwrap()).0.len() == 3);
        assert_eq!(charges(&app.budget.log.lock().unwrap()), (sent.into_iter().collect(), 1), "{pricing}");
    }
}

/// What the app read of a running window is that window's until it ends. Then it is in the app's own log, and a
/// charge that a person releases there is warned of no more.
#[test]
fn a_charge_taken_over_from_a_window_and_released_is_no_longer_warned_of() {
    let settings = tempfile::tempdir().unwrap();
    let mut window = fixture_on(&Keeper::default(), "an owl");
    window.keeper.ignores_keys.store(true, std::sync::atomic::Ordering::SeqCst);
    window.host.share_spending(Arc::new(SpendingRecord::window(settings.path()).unwrap()));
    window.keeper.set("an owl", Mode::LoseReply);
    run(&mut window);
    window.host.pump(&mut window.session);

    let journal = app_journal(settings.path());
    let mut app = fixture_with(&window.keeper, window.session.document().clone(), UsageLog::default(), catalog(PER_CALL), 1);
    app.host.open_journal(Box::new(FileJournal::at(journal.clone()))).unwrap();
    app.host.share_app_spending(settings.path(), &journal, false).unwrap();
    app.host.install(&mut app.session);
    assert_eq!(again(&mut app), json!([{"node": PAINTER, "requests": 1}]));

    window.host.shut_down();
    drop(window);
    pump_until(&mut app, "the log was never taken over", |app| charges(&app.budget.log.lock().unwrap()).0.len() == 1);
    assert_eq!(again(&mut app), json!([{"node": PAINTER, "requests": 1}]), "once, though it is known from both");
    decide(&mut app, "released").unwrap();
    app.host.pump(&mut app.session);
    assert_eq!(again(&mut app), json!([]));
}

/// A damaged log of a program that ended stays in the folder. It doesn't make the app buy a batch that was begun on
/// another computer again, whose items no log here knows.
#[test]
fn a_damaged_log_beside_the_app_doesnt_make_it_pay_twice_for_a_batch_from_another_computer() {
    let (there, here) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (other, key) = app(there.path(), PER_CALL);
    let mut ended = fixture_on(&Keeper::default(), "a fox");
    ended.host.share_spending(Arc::new(SpendingRecord::guest(here.path(), true).unwrap()));
    run(&mut ended);
    ended.host.shut_down();
    drop(ended);
    let logs = std::fs::read_dir(here.path().join(FOLDER)).unwrap().map(|entry| entry.unwrap().path());
    let logs: Vec<_> = logs.filter(|path| path.to_str().unwrap().ends_with(".log.json")).collect();
    let [log] = logs.as_slice() else { panic!("{logs:?}") };
    std::fs::write(log, b"damaged").unwrap();

    let journal = app_journal(here.path());
    let mut app = fixture_with(&other.keeper, other.session.document().clone(), UsageLog::default(), catalog(PER_CALL), 1);
    app.host.open_journal(Box::new(FileJournal::at(journal.clone()))).unwrap();
    app.host.share_app_spending(here.path(), &journal, false).unwrap();
    app.host.install(&mut app.session);
    run(&mut app);
    assert!(active(&app).incomplete.is_none());
    assert_eq!((app.keeper.sent().last(), app.keeper.billed()), (Some(&key), 2), "the owl's job is the one already paid for");
}
