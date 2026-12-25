//! Going back to an earlier NodeCraft for a while, and updating again: that one can't read this
//! one's journal, moves it aside and begins another. Nothing of it is lost.
use super::*;
use nodecraft_engine::run_journal::FileJournal;
use nodecraft_engine::spending::record::SpendingRecord;

/// What the earlier release does with a journal it can't read, and then writes.
fn went_back(path: &std::path::Path) {
    std::fs::rename(path, path.with_extension("json.damaged")).unwrap();
    let mut usage = UsageLog::default();
    let entry = UsageEntry {
        at_ms: 9,
        session: "earlier".into(),
        node: WRITER,
        provider: "mock".into(),
        instance: None,
        project: Some(PROJECT),
        model: "mock-text".into(),
        cost: Money::new(Currency::USD, 5_000),
        idempotency_key: "spent-meanwhile".into(),
        status: Charge::Actual,
        basis: None,
        quoted: None,
    };
    usage.record(entry).unwrap();
    FileJournal::at(path.to_owned()).save(&Journal { version: JOURNAL_VERSION, usage, submitted: Vec::new() }).unwrap();
}

fn rows(f: &Fixture) -> Vec<(u64, Charge)> {
    let mut rows: Vec<_> = f.budget.log.lock().unwrap().entries().map(|e| (e.cost.micros, e.status)).collect();
    rows.sort_by_key(|(micros, _)| *micros);
    rows
}

#[test]
fn what_an_earlier_release_moved_aside_comes_back_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("recovery").join("runs.json");
    let mock = slow_mock();
    let (mut first, _) = launch(&mock, &MemoryJournal::default(), None, 50);
    first.host.open_journal(Box::new(FileJournal::at(path.clone()))).unwrap();
    start(&mut first);
    let followed = || FileJournal::at(path.clone()).load().ok().flatten().is_some_and(|saved| !saved.submitted.is_empty());
    pump_until(&mut first, "the job's handle was never saved", |_| followed());
    first.runtime.kill();
    let project = first.session.document().clone();
    drop(first);
    went_back(&path);
    let aside = path.with_extension("json.damaged");
    let before = std::fs::read(&aside).unwrap();

    // A program that runs before the app counts both, and changes nothing.
    let look = SpendingRecord::look(dir.path()).unwrap();
    assert_eq!(look.total[&Currency::USD].micros, 15_000);
    assert_eq!(std::fs::read(&aside).unwrap(), before);

    let (mut second, _) = launch(&mock, &MemoryJournal::default(), Some(project.clone()), 0);
    second.host.open_journal(Box::new(FileJournal::at(path.clone()))).unwrap();
    assert_eq!(rows(&second), [(5_000, Charge::Actual), (10_000, Charge::Estimate)]);
    assert!(second.host.has_waiting(), "its job is followed again");
    second.host.pump(&mut second.session);
    assert!(!aside.exists(), "it is in the journal again");
    // Stopped between the two steps: both are there, and it still counts once.
    std::fs::write(&aside, &before).unwrap();
    let binding = second.binding.clone();
    second.host.resume(&second.session, &binding);
    pump_until(&mut second, "the job never ended", |f| !f.host.is_busy());
    assert_eq!(history(&second.session).len(), 1);
    assert_eq!((mock.requests().len(), mock.billed()), (1, 1), "followed, never sent again");
    let settled = [(5_000, Charge::Actual), (10_000, Charge::Actual)];
    assert_eq!(rows(&second), settled);
    drop(second);
    std::fs::write(&aside, &before).unwrap();
    let (mut third, _) = launch(&mock, &MemoryJournal::default(), Some(project), 0);
    third.host.open_journal(Box::new(FileJournal::at(path.clone()))).unwrap();
    assert_eq!(rows(&third), settled, "what is known since stands");
    assert!(!third.host.has_waiting(), "it ended");
    third.host.pump(&mut third.session);
    assert!(!aside.exists());
}

/// A journal that nobody can read stays where it was put, and never replaces one that can be.
#[test]
fn a_damaged_journal_stays_aside_and_replaces_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runs.json");
    let aside = path.with_extension("json.damaged");
    let journal = Journal { version: JOURNAL_VERSION, ..Journal::default() };
    let store = FileJournal::at(path.clone());
    std::fs::write(&aside, b"{").unwrap();
    store.save(&journal).unwrap();
    assert_eq!(store.load().unwrap(), Some(journal.clone()));
    store.save(&journal).unwrap();
    assert_eq!(std::fs::read(&aside).unwrap(), b"{");
    // Readable, and set aside by an earlier release, when the present one is damaged.
    std::fs::rename(&path, &aside).unwrap();
    std::fs::write(&path, b"[").unwrap();
    assert!(store.load().is_err());
    store.set_aside().unwrap();
    assert_eq!(store.load().unwrap(), Some(journal), "the readable one is still there");
    assert_eq!(std::fs::read(dir.path().join("runs.json.damaged-1")).unwrap(), b"[");
}
