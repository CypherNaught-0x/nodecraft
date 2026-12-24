//! The app's host beside other programs that spend against the same caps (#1239).
use super::*;
use nodecraft_engine::spending::record::{FOLDER, SpendingRecord};
use nodecraft_engine::spending::{SharedSpending, Wait};
use nodecraft_exec::cost::Budgets;

fn spent_by_another(settings: &std::path::Path, micros: u64) -> SpendingRecord {
    let mut log = UsageLog::default();
    log.record(UsageEntry {
        at_ms: 5,
        session: "cli".into(),
        node: NodeId::from_bytes([8; 16]),
        provider: "mock".into(),
        instance: None,
        project: Some(PROJECT),
        model: "fixture.other".into(),
        cost: Money::new(Currency::USD, micros),
        idempotency_key: "cli-1".into(),
        status: Charge::Estimate,
        basis: None,
        quoted: None,
    })
    .unwrap();
    let program = SpendingRecord::guest(settings, false).unwrap();
    program.hold(Wait::Long).unwrap().publish(&program.told(&log)).unwrap();
    program
}

fn quote(f: &mut Fixture) -> serde_json::Value {
    f.session.dispatch("run.quote", &json!({"canvas":C,"mode":"selected","nodes":[SOURCE, WRITER]})).unwrap()
}

fn total(f: &Fixture) -> u64 {
    f.host.spent(Some(PROJECT)).project.get(&Currency::USD).map_or(0, |money| money.micros)
}

#[test]
fn the_app_counts_another_program_and_takes_its_log_over_once_it_ended() {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockProvider::new("mock", [("mock-text".to_owned(), MockModel::new(MockOutput::Text))]);
    let journal = MemoryJournal::default();
    let (mut app, _) = launch(&mock, &journal, None, 0);
    app.host.share_app_spending(dir.path(), &dir.path().join("runs.json"), false).unwrap();
    let program = spent_by_another(dir.path(), 4_000);
    // One job is 10,000: with 4,000 spent elsewhere it doesn't fit in 13,999, but it does in 14,000.
    for (cap, allowed) in [(13_999, false), (14_000, true)] {
        for caps in [
            Budgets { project: Some(Money::new(Currency::USD, cap)), ..Budgets::default() },
            Budgets { this_project: Some(Money::new(Currency::USD, cap)), ..Budgets::default() },
        ] {
            app.host.set_budgets(&mut app.session, caps);
            app.host.install(&mut app.session);
            assert_eq!(quote(&mut app)["allowed"], allowed, "{cap}");
        }
    }
    assert_eq!(total(&app), 4_000);
    assert_eq!(app.budget.log.lock().unwrap().listed(), 0, "it still runs, and keeps its own log");
    drop(program);
    app.host.pump(&mut app.session);
    let log = app.budget.log.lock().unwrap().clone();
    let rows: Vec<_> = log.entries().map(|entry| (entry.idempotency_key.as_str(), entry.status)).collect();
    assert_eq!(rows, [("cli-1", Charge::Unresolved)]);
    assert_eq!(journal.saved().unwrap().usage, log, "saved before the other's files go");
    assert_eq!(total(&app), 4_000, "it counts once");
    assert!(app.host.spent_elsewhere().is_nothing());
    let ids = std::fs::read_dir(dir.path().join(FOLDER)).unwrap().filter(|entry| entry.as_ref().unwrap().file_name().to_str().unwrap().len() > 16);
    assert_eq!(ids.count(), 0, "nothing of it is left behind");
    // What the app then spends is what the next program counts.
    start(&mut app);
    pump_until(&mut app, "the run never ended", |f| !f.host.is_busy());
    let next = SpendingRecord::guest(dir.path(), false).unwrap();
    assert_eq!(next.hold(Wait::Long).unwrap().others().unwrap().total[&Currency::USD].micros, 14_000);
}

/// Nothing is let go of that wasn't saved.
#[test]
fn a_log_that_cant_be_saved_stays_with_the_program_that_ended() {
    struct Full(MemoryJournal);
    impl JournalStore for Full {
        fn load(&self) -> Result<Option<Journal>, nodecraft_types::Error> {
            self.0.load()
        }
        fn save(&self, _: &Journal) -> Result<(), nodecraft_types::Error> {
            Err(nodecraft_types::Error::new(nodecraft_types::ErrorKind::Internal, "the disk is full"))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let mock = MockProvider::standard();
    let (mut app, _) = launch(&mock, &MemoryJournal::default(), None, 0);
    app.host.open_journal(Box::new(Full(MemoryJournal::default()))).unwrap();
    app.host.share_app_spending(dir.path(), &dir.path().join("runs.json"), false).unwrap();
    drop(spent_by_another(dir.path(), 4_000));
    app.host.pump(&mut app.session);
    assert_eq!(app.budget.log.lock().unwrap().listed(), 0);
    assert_eq!(total(&app), 4_000, "and it still counts");
    let look = SpendingRecord::look(dir.path()).unwrap();
    assert_eq!(look.total[&Currency::USD].micros, 4_000);
}

/// The caps were lowered in another window while this one, behind it, starts a run.
#[test]
fn a_window_that_is_behind_spends_no_more_than_was_saved_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    let save = |cents: u64| std::fs::write(dir.path().join("config.toml"), format!("schema_version = 2\n[budgets]\ntotal_usd_cents = {cents}\n")).unwrap();
    for second in [false, true] {
        save(100);
        let mock = MockProvider::new("mock", [("mock-text".to_owned(), MockModel::new(MockOutput::Text))]);
        let (mut app, _) = launch(&mock, &MemoryJournal::default(), None, 0);
        if second {
            app.host.share_spending(std::sync::Arc::new(SpendingRecord::window(dir.path()).unwrap()));
        } else {
            app.host.share_app_spending(dir.path(), &dir.path().join("runs.json"), false).unwrap();
        }
        app.host.set_budgets(&mut app.session, Budgets { project: Some(Money::new(Currency::USD, 1_000_000)), ..Budgets::default() });
        app.host.install(&mut app.session);
        save(0);
        start(&mut app);
        let notices = pump_until(&mut app, "the run never ended", |f| !f.host.is_busy());
        assert!(mock.requests().is_empty(), "nothing was sent: {notices:?}");
        assert!(format!("{notices:?}").contains("total budget"), "{notices:?}");
        // And raised again.
        save(100);
        app.host.install(&mut app.session);
        start(&mut app);
        pump_until(&mut app, "the run never ended", |f| !f.host.is_busy());
        assert_eq!(mock.billed(), 1);
    }
}
