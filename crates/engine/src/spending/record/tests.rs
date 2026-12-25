use super::*;
use crate::run_journal::{JOURNAL_VERSION, Journal};
use nodecraft_exec::cost::{Charge, UsageEntry};
use nodecraft_types::{Currency, Money, NodeId, ProjectId};

fn log_of(charges: &[(&str, u64)]) -> UsageLog {
    let mut log = UsageLog::default();
    for (key, micros) in charges {
        log.record(UsageEntry {
            at_ms: 1,
            session: "s".into(),
            node: NodeId::from_bytes([1; 16]),
            provider: "mock".into(),
            instance: None,
            project: Some(ProjectId::from_bytes([3; 16])),
            model: "m".into(),
            cost: Money::new(Currency::USD, *micros),
            idempotency_key: (*key).into(),
            status: Charge::Estimate,
            basis: None,
            quoted: None,
        })
        .unwrap();
    }
    log
}

fn publish(record: &SpendingRecord, charges: &[(&str, u64)]) {
    record.hold(Wait::Long).unwrap().publish(&record.told(&log_of(charges))).unwrap();
}

fn others(record: &SpendingRecord) -> Result<u64, String> {
    let spent = record.hold(Wait::Long).unwrap().others().map_err(|error| error.message)?;
    let project = spent.projects.get(&ProjectId::from_bytes([3; 16])).cloned().unwrap_or_default();
    assert_eq!(project, spent.total, "all of it was one project's");
    Ok(spent.total.get(&Currency::USD).map_or(0, |money| money.micros))
}

fn files(dir: &Path) -> usize {
    std::fs::read_dir(dir.join(FOLDER)).unwrap().filter(|entry| entry.as_ref().unwrap().file_name() != LOCK).count()
}

fn save_journal(dir: &Path, charges: &[(&str, u64)]) {
    let journal = Journal { version: JOURNAL_VERSION, usage: log_of(charges), ..Journal::default() };
    FileJournal::at(app_journal(dir)).save(&journal).unwrap();
}

#[test]
fn programs_count_each_other_while_they_run_and_after_they_ended() {
    let dir = tempfile::tempdir().unwrap();
    let one = SpendingRecord::guest(dir.path(), false).unwrap();
    assert!(!dir.path().join(FOLDER).exists(), "nothing is made before something is spent");
    let two = SpendingRecord::guest(dir.path(), false).unwrap();
    publish(&one, &[("a", 10)]);
    publish(&two, &[("b", 5)]);
    assert_eq!((others(&one), others(&two)), (Ok(5), Ok(10)));
    publish(&one, &[("a", 10), ("c", 2)]);
    assert_eq!(others(&two), Ok(12));
    assert!(two.hold(Wait::Long).unwrap().left().is_empty(), "it still runs");
    drop(one);
    assert_eq!(others(&two), Ok(12), "what it spent stays spent");
    let held = two.hold(Wait::Long).unwrap();
    let left = held.left();
    assert_eq!(left.iter().map(|(_, log)| log.listed()).collect::<Vec<_>>(), [2]);
    held.forget(&left[0].0);
    drop(held);
    assert_eq!(others(&two), Ok(0));
}

#[test]
fn a_program_that_spent_nothing_leaves_no_files() {
    let dir = tempfile::tempdir().unwrap();
    let one = SpendingRecord::guest(dir.path(), false).unwrap();
    publish(&one, &[]);
    assert_eq!(files(dir.path()), 3);
    drop(one);
    assert_eq!(files(dir.path()), 0);
}

#[test]
fn the_app_counts_by_what_it_says_while_it_runs_and_by_its_journal_otherwise() {
    let dir = tempfile::tempdir().unwrap();
    let guest = SpendingRecord::guest(dir.path(), false).unwrap();
    assert_eq!(others(&guest), Ok(0), "there never was an app");
    save_journal(dir.path(), &[("a", 7)]);
    assert_eq!(others(&guest), Ok(7), "an app from before this record");
    let app = SpendingRecord::app(dir.path(), &app_journal(dir.path()), &Outside::of(&log_of(&[("a", 7)])), false).unwrap();
    app.hold(Wait::Long).unwrap().publish(&app.told(&log_of(&[("a", 7), ("b", 20)]))).unwrap();
    assert_eq!(others(&guest), Ok(27), "before its journal says so");
    assert!(SpendingRecord::app(dir.path(), &app_journal(dir.path()), &Outside::default(), false).is_err(), "there is one app");
    publish(&guest, &[("c", 1)]);
    assert_eq!(others(&app), Ok(1), "and it doesn't count itself");
    save_journal(dir.path(), &[("a", 7), ("b", 19)]);
    drop(app);
    assert_eq!(others(&guest), Ok(26));
    // A damaged journal isn't an empty one.
    std::fs::write(app_journal(dir.path()), b"{").unwrap();
    let why = others(&guest).unwrap_err();
    assert!(why.contains("app spent isn't known") && why.contains("damaged"), "{why}");
}

#[test]
fn what_the_app_spent_isnt_forgotten_with_its_journal() {
    let dir = tempfile::tempdir().unwrap();
    let journal = app_journal(dir.path());
    drop(SpendingRecord::app(dir.path(), &journal, &Outside::of(&log_of(&[("a", 7)])), false).unwrap());
    // The journal is gone or damaged: the app starts an empty log.
    let app = SpendingRecord::app(dir.path(), &journal, &Outside::default(), true).unwrap();
    assert_eq!(others(&app), Ok(7));
    assert!(app.hold(Wait::Long).unwrap().left().is_empty(), "there is no log to take over");
    drop(app);
    let app = SpendingRecord::app(dir.path(), &journal, &Outside::default(), true).unwrap();
    assert_eq!(others(&app), Ok(7), "and it counts once");
}

#[test]
fn what_cant_be_read_is_not_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let guest = SpendingRecord::guest(dir.path(), false).unwrap();
    publish(&guest, &[("a", 1)]);
    let total = dir.path().join(FOLDER).join(format!("0123456789abcdef{TOTAL}"));
    for (text, why) in [
        ("", "is damaged"),
        ("{\"version\":1}", "is damaged"),
        ("{\"version\":2,\"spent\":{},\"more\":1}", "newer NodeCraft"),
        ("{\"version\":1,\"spent\":{\"total\":{\"USD\":{\"currency\":\"EUR\",\"micros\":1}}}}", "is damaged"),
        ("{\"version\":1,\"spent\":{\"total\":{\"USD\":{\"currency\":\"USD\",\"micros\":18446744073709551615}}}}", "is damaged"),
    ] {
        std::fs::write(&total, text).unwrap();
        let said = others(&guest).unwrap_err();
        assert!(said.contains(why) && said.contains("0123456789abcdef"), "{text}: {said}");
        assert!(!said.contains(dir.path().to_str().unwrap()), "no folder of the person's is named");
    }
    std::fs::remove_file(&total).unwrap();
    assert_eq!(others(&guest), Ok(0));
    // Files that aren't of the record are left alone.
    std::fs::write(dir.path().join(FOLDER).join("notes.total.json"), "x").unwrap();
    assert_eq!(others(&guest), Ok(0));
}

#[test]
fn the_logs_of_many_ended_programs_are_put_in_one() {
    let dir = tempfile::tempdir().unwrap();
    for n in 0..TIDY_AT {
        publish(&SpendingRecord::guest(dir.path(), false).unwrap(), &[(&format!("k{n}"), 3)]);
    }
    assert_eq!(files(dir.path()), TIDY_AT * 3);
    std::fs::write(dir.path().join(FOLDER).join(format!("00000000000000aa{LOG}")), "x").unwrap();
    let next = SpendingRecord::guest(dir.path(), false).unwrap();
    publish(&next, &[("mine", 1)]);
    assert_eq!(others(&next), Ok(3 * TIDY_AT as u64));
    assert_eq!(files(dir.path()), 3 + 2, "its own, and one log with its total");
    let held = next.hold(Wait::Long).unwrap();
    let [(_, log)] = held.left().try_into().unwrap();
    assert!(log.entries().all(|entry| entry.status == Charge::Unresolved), "their jobs are followed by nobody");
}

#[test]
fn a_record_another_program_holds_is_waited_for_and_then_given_up() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two) = (SpendingRecord::guest(dir.path(), false).unwrap(), SpendingRecord::guest(dir.path(), false).unwrap());
    let held = one.hold(Wait::Long).unwrap();
    assert_eq!(two.hold(Wait::No).err().map(|error| error.kind), Some(ErrorKind::Busy));
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| two.hold(Wait::Long).is_ok());
        std::thread::sleep(Duration::from_millis(30));
        drop(held);
        assert!(waiting.join().unwrap());
    });
}

#[test]
fn the_caps_are_read_again_and_must_be_readable() {
    let dir = tempfile::tempdir().unwrap();
    let guest = SpendingRecord::guest(dir.path(), true).unwrap();
    let launch = Budgets { launch: Some(Money::new(Currency::USD, 9)), ..Budgets::default() };
    assert_eq!(guest.caps(&launch).unwrap(), launch, "none are saved");
    std::fs::write(dir.path().join("config.toml"), "schema_version = 2\n[budgets]\ntotal_usd_cents = 5\n").unwrap();
    let caps = guest.caps(&launch).unwrap();
    assert_eq!((caps.project.map(|cap| cap.micros), caps.launch), (Some(50_000), launch.launch));
    std::fs::write(dir.path().join("config.toml"), "").unwrap();
    assert!(guest.caps(&launch).is_err());
    assert_eq!(SpendingRecord::guest(dir.path(), false).unwrap().caps(&launch).unwrap(), launch, "they were asked to be ignored");
}

/// A window is told its caps by its own settings, which may be behind the file or ahead of it (#1239).
#[test]
fn a_window_is_held_to_what_another_one_saved() {
    let dir = tempfile::tempdir().unwrap();
    let usd = |micros| Some(Money::new(Currency::USD, micros));
    let total = |micros| Budgets { project: usd(micros), ..Budgets::default() };
    let save = |cents: u64| std::fs::write(dir.path().join("config.toml"), format!("schema_version = 2\n[budgets]\ntotal_usd_cents = {cents}\n")).unwrap();
    let journal = app_journal(dir.path());
    let first = SpendingRecord::app(dir.path(), &journal, &Outside::default(), false).unwrap();
    for window in [first, SpendingRecord::window(dir.path()).unwrap()] {
        let _ = std::fs::remove_file(dir.path().join("config.toml"));
        assert_eq!(window.caps(&total(5)).unwrap(), total(5), "there is no file yet");
        save(500);
        assert_eq!(window.caps(&Budgets::default()).unwrap(), total(5_000_000));
        // Lowered, raised and taken away in another window, while this one still has the old ones.
        for cents in [100, 900] {
            let before = window.caps(&window.caps(&total(5_000_000)).unwrap()).unwrap();
            save(cents);
            assert_eq!(window.caps(&before).unwrap(), total(cents * 10_000));
            save(500);
            window.caps(&total(cents * 10_000)).unwrap();
        }
        std::fs::write(dir.path().join("config.toml"), "schema_version = 2\n[budgets]\nper_call_usd_cents = 7\n").unwrap();
        assert_eq!(window.caps(&total(5_000_000)).unwrap(), Budgets { per_call: usd(70_000), ..Budgets::default() });
        save(500);
        window.caps(&Budgets { per_call: usd(70_000), ..Budgets::default() }).unwrap();
        // Changed here and not saved yet: that holds, and where both did the lower does.
        assert_eq!(window.caps(&total(3)).unwrap(), total(3));
        save(400);
        assert_eq!(window.caps(&total(9_000_000)).unwrap(), total(4_000_000));
        // One that can't be read any more refuses, and says what to do.
        std::fs::write(dir.path().join("config.toml"), "[budgets\n").unwrap();
        let error = window.caps(&total(4_000_000)).unwrap_err();
        assert!(error.message.contains("config.toml") && error.message.ends_with("Save your spending caps again in Budgets"), "{}", error.message);
        save(400);
        assert_eq!(window.caps(&total(4_000_000)).unwrap(), total(4_000_000));
    }
    // One that never could be read, as of a newer NodeCraft: the window's own hold.
    std::fs::write(dir.path().join("config.toml"), "schema_version = 999\n").unwrap();
    assert_eq!(SpendingRecord::window(dir.path()).unwrap().caps(&total(0)).unwrap(), total(0));
}

/// What the others may have been charged for is read without changing anything, and is never taken for
/// nothing when it can't be.
#[test]
fn what_others_sent_last_is_read_from_their_logs_and_the_apps_journal() {
    let dir = tempfile::tempdir().unwrap();
    let mine = SpendingRecord::guest(dir.path(), false).unwrap();
    assert_eq!(mine.last_runs().unwrap(), LastRuns::default());
    assert!(!dir.path().join(FOLDER).exists(), "nothing is made by looking");

    std::fs::create_dir_all(dir.path().join("recovery")).unwrap();
    save_journal(dir.path(), &[("app:1", 10)]);
    let app = LastRuns::of(&log_of(&[("app:1", 10)]), true);
    assert_eq!(mine.last_runs().unwrap(), app);
    assert_eq!(mine.last_runs().unwrap(), app, "read once");

    let theirs = SpendingRecord::guest(dir.path(), false).unwrap();
    publish(&theirs, &[("cli:1", 10), ("cli:2", 10)]);
    let with = |ended| {
        let mut all = app.clone();
        all.add(LastRuns::of(&log_of(&[("cli:1", 10), ("cli:2", 10)]), ended));
        all
    };
    assert_eq!(mine.last_runs().unwrap(), with(false), "it still runs, so what it has out isn't lost");
    let journal = app_journal(dir.path());
    let running = SpendingRecord::app(dir.path(), &journal, &Outside::default(), false).unwrap();
    let log = LastRuns::of(&log_of(&[("cli:1", 10), ("cli:2", 10)]), false);
    assert_eq!(running.last_runs().unwrap(), log, "the app has its own at hand, and needs those of the others");
    drop(running);
    drop(theirs);
    assert_eq!(mine.last_runs().unwrap(), with(true));
    assert_eq!(SpendingRecord::look_back(dir.path()).unwrap(), with(true));

    let log = std::fs::read_dir(dir.path().join(FOLDER)).unwrap().map(|entry| entry.unwrap().path());
    let log = log.into_iter().find(|path| path.to_str().unwrap().ends_with(LOG)).unwrap();
    std::fs::write(&log, "{").unwrap();
    assert!(mine.last_runs().unwrap_err().message.contains("is damaged"));
    // The app passes over it and has what the others say.
    let running = SpendingRecord::app(dir.path(), &journal, &Outside::default(), false).unwrap();
    let another = SpendingRecord::guest(dir.path(), false).unwrap();
    publish(&another, &[("cli:3", 10)]);
    assert_eq!(running.last_runs().unwrap(), LastRuns::of(&log_of(&[("cli:3", 10)]), false));
    drop((another, running));
    std::fs::remove_file(&log).unwrap();
    std::fs::write(app_journal(dir.path()), "{").unwrap();
    assert!(mine.last_runs().unwrap_err().message.contains("Open the app to repair it"));
}
