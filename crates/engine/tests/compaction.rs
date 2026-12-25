//! Replacing the recovery journal's frames with a checkpoint while the project stays unsaved: it
//! never costs an edit, whatever it is interrupted by.
use crate::common;
use nodecraft_engine::Session;
use nodecraft_engine::save_runner::{SaveJob, SaveRunner};
use nodecraft_format::{AssetStore, MemoryStorage, NativeStorage, ProjectStorage, Snapshot, StorageLocation, journal};
use nodecraft_graph::{Change, Node};
use nodecraft_types::{AssetRef, Error, Value};
use serde_json::json;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Holds the job until the test runs it, as a slow disk would.
#[derive(Default)]
struct Gate(Mutex<Vec<SaveJob>>);
impl SaveRunner for Gate {
    fn spawn(&self, job: SaveJob) -> Result<(), SaveJob> {
        self.0.lock().unwrap().push(job);
        Ok(())
    }
}
impl Gate {
    fn run(&self) {
        let jobs = std::mem::take(&mut *self.0.lock().unwrap());
        assert_eq!(jobs.len(), 1);
        jobs.into_iter().for_each(SaveJob::run);
    }
}
/// Runs each job on a thread at once.
struct Thread;
impl SaveRunner for Thread {
    fn spawn(&self, job: SaveJob) -> Result<(), SaveJob> {
        std::thread::spawn(move || job.run());
        Ok(())
    }
}
struct Refuses;
impl SaveRunner for Refuses {
    fn spawn(&self, job: SaveJob) -> Result<(), SaveJob> {
        Err(job)
    }
}

fn native(dir: &Path, runner: Arc<dyn SaveRunner>) -> Session {
    let snapshot = Snapshot { project: common::project(), assets: AssetStore::default(), epoch: 0 };
    let mut session = Session::with_sendable_storage(snapshot, Box::new(NativeStorage::new(dir.join("recovery")).unwrap())).unwrap();
    session.set_save_runner(runner);
    session
}
fn move_to(session: &mut Session, x: u32) {
    session.dispatch("node.move", &json!({"canvas":common::canvas(),"id":common::node_id(1),"pos":{"x":x,"y":0}})).unwrap();
}
/// Edits until the journal is worth replacing.
fn edit_until_wanted(session: &mut Session) -> u64 {
    for n in 1..=1000 {
        assert!(!session.recovery_wants_checkpoint(), "not after {n} edits");
        move_to(session, n);
    }
    assert!(session.recovery_wants_checkpoint());
    1000
}
fn recover(dir: &Path) -> journal::Recovered {
    NativeStorage::new(dir.join("recovery")).unwrap().recover().unwrap()
}
fn journal_bytes(dir: &Path) -> u64 {
    std::fs::metadata(dir.join("recovery")).unwrap().len()
}

#[test]
fn a_long_journal_becomes_a_checkpoint_of_work_that_is_still_unsaved() {
    let dir = tempfile::tempdir().unwrap();
    let gate = Arc::new(Gate::default());
    let mut session = native(dir.path(), gate.clone());
    let file = dir.path().join("a.ncraft");
    session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap()})).unwrap();
    let saved = std::fs::read(&file).unwrap();
    assert!(!session.compact_recovery().unwrap(), "nothing to do yet");
    let edits = edit_until_wanted(&mut session);
    let before = (journal_bytes(dir.path()), session.file_status(), session.revision(), session.status_revision());

    assert!(session.compact_recovery().unwrap());
    assert!(session.compacting_recovery() && !session.recovery_wants_checkpoint());
    assert_eq!(session.file_status(), before.1, "no file operation shows");
    assert!(!session.compact_recovery().unwrap(), "one at a time");
    gate.run();
    assert!(session.poll_file().is_none(), "and none is reported");
    assert!(!session.compacting_recovery());
    assert!(journal_bytes(dir.path()) < before.0 / 10, "{} of {}", journal_bytes(dir.path()), before.0);
    assert_eq!((session.file_status(), session.revision(), session.status_revision()), (before.1, before.2, before.3), "as unsaved as it was");
    assert_eq!(std::fs::read(&file).unwrap(), saved, "the project file is untouched");

    // Undo still reaches back over it, and the next edits go after it.
    session.dispatch("edit.undo", &json!({})).unwrap();
    move_to(&mut session, 5);
    let expected = session.document().clone();
    drop(session);
    let recovered = recover(dir.path());
    assert_eq!(recovered.snapshot.project, expected);
    assert_eq!((recovered.applied, recovered.changes), (3, edits + 2), "a crash offers all of it");
}

#[test]
fn a_crash_right_after_the_checkpoint_still_finds_unsaved_work() {
    let dir = tempfile::tempdir().unwrap();
    let gate = Arc::new(Gate::default());
    let mut session = native(dir.path(), gate.clone());
    let edits = edit_until_wanted(&mut session);
    assert!(session.compact_recovery().unwrap());
    let expected = session.document().clone();
    gate.run();
    drop(session);
    let recovered = recover(dir.path());
    assert!(recovered.applied > 0, "a journal without a frame counts as saved work, and nothing would be offered");
    assert_eq!((recovered.changes, recovered.snapshot.project), (edits, expected));
}

#[test]
fn an_edit_stops_it_and_loses_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = native(dir.path(), Arc::new(Thread));
    edit_until_wanted(&mut session);
    for n in 0..20 {
        // Wherever the edit meets it: before it starts, while it writes, or after.
        session.compact_recovery().unwrap();
        std::thread::sleep(std::time::Duration::from_micros(n * 300));
        move_to(&mut session, 5000 + n as u32);
        assert!(!session.compacting_recovery());
    }
    // A caller that must not wait for the disk isn't refused because of housekeeping either.
    session.compact_recovery().unwrap();
    session.dispatch_without_waiting("node.move", &json!({"canvas":common::canvas(),"id":common::node_id(1),"pos":{"x":9000,"y":0}})).unwrap();
    let expected = session.document().clone();
    drop(session);
    let recovered = recover(dir.path());
    assert!(recovered.damage.is_none());
    assert_eq!((recovered.changes, recovered.snapshot.project), (1021, expected));
}

#[test]
fn a_save_stops_it_and_starts_the_count_again() {
    let dir = tempfile::tempdir().unwrap();
    let gate = Arc::new(Gate::default());
    let mut session = native(dir.path(), Arc::new(Thread));
    edit_until_wanted(&mut session);
    assert!(session.compact_recovery().unwrap());
    let file = dir.path().join("a.ncraft");
    session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap()})).unwrap();
    assert!(!session.file_status().dirty && !session.compacting_recovery() && !session.recovery_wants_checkpoint());
    move_to(&mut session, 1);
    drop((session, gate));
    assert_eq!(recover(dir.path()).changes, 1);
}

#[test]
fn quitting_stops_it_and_a_clean_close_leaves_no_journal() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = native(dir.path(), Arc::new(Thread));
    edit_until_wanted(&mut session);
    assert!(session.compact_recovery().unwrap());
    assert!(session.finish_file().is_none());
    assert!(!session.compacting_recovery());
    session.close_recovery(true).unwrap();
    assert!(!dir.path().join("recovery").exists());
}

#[test]
fn without_a_thread_for_it_the_journal_stays_and_edits_go_on() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = native(dir.path(), Arc::new(Refuses));
    edit_until_wanted(&mut session);
    assert!(!session.compact_recovery().unwrap());
    move_to(&mut session, 7);
    let expected = session.document().clone();
    drop(session);
    let recovered = recover(dir.path());
    assert_eq!((recovered.applied, recovered.snapshot.project), (1001, expected));
}

#[derive(Default)]
struct Faults {
    memory: MemoryStorage,
    checkpoint: bool,
}
#[derive(Clone, Default)]
struct Storage(Arc<Mutex<Faults>>);
impl ProjectStorage for Storage {
    fn load(&mut self, l: &StorageLocation) -> Result<Vec<u8>, Error> {
        self.0.lock().unwrap().memory.load(l)
    }
    fn save(&mut self, l: &StorageLocation, b: &[u8]) -> Result<(), Error> {
        self.0.lock().unwrap().memory.save(l, b)
    }
    fn checkpoint(&mut self, b: &[u8]) -> Result<(), Error> {
        let mut faults = self.0.lock().unwrap();
        if faults.checkpoint {
            return Err(Error::new(nodecraft_types::ErrorKind::Conflict, "injected checkpoint failure"));
        }
        faults.memory.checkpoint(b)
    }
    fn append(&mut self, b: &[u8]) -> Result<(), Error> {
        self.0.lock().unwrap().memory.append(b)
    }
}

#[test]
fn a_failed_one_keeps_the_journal_and_is_not_tried_at_every_edit() {
    // A host without threads makes it on the spot.
    let storage = Storage::default();
    let snapshot = Snapshot { project: common::project(), assets: AssetStore::default(), epoch: 0 };
    let mut session = Session::with_storage(snapshot, Box::new(storage.clone())).unwrap();
    edit_until_wanted(&mut session);
    storage.0.lock().unwrap().checkpoint = true;
    let before = storage.0.lock().unwrap().memory.recovery.clone();
    assert!(session.compact_recovery().is_err());
    assert_eq!(storage.0.lock().unwrap().memory.recovery, before);
    assert!(!session.recovery_wants_checkpoint(), "not again at once");
    move_to(&mut session, 1);
    assert!(!session.recovery_wants_checkpoint());
    for n in 0..200 {
        move_to(&mut session, n);
    }
    assert!(session.recovery_wants_checkpoint(), "but after more edits");
    storage.0.lock().unwrap().checkpoint = false;
    assert!(session.compact_recovery().unwrap());
    let recovered = journal::recover(&storage.0.lock().unwrap().memory.recovery).unwrap();
    assert_eq!((recovered.applied, recovered.changes), (1, 1201));
    assert_eq!(&recovered.snapshot.project, session.document());
}

/// Media that only undo keeps live in the journal that goes: undoing to them must still work.
#[test]
fn undo_still_reaches_media_that_only_the_old_journal_held() {
    let dir = tempfile::tempdir().unwrap();
    let gate = Arc::new(Gate::default());
    let storage = NativeStorage::new(dir.path().join("recovery")).unwrap();
    let mut assets = AssetStore::with_context(storage.asset_context().unwrap());
    let hash = assets.insert(b"only in the first journal").unwrap();
    let mut card = Node::new(common::node_id(7), "test.text");
    card.params.insert("content".into(), Value::Media(AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: Default::default() }));
    let mut project = common::project();
    Change::AddNode { canvas: common::canvas(), node: card }.apply(&mut project).unwrap();
    let mut session = Session::with_sendable_storage(Snapshot { project, assets, epoch: 0 }, Box::new(storage)).unwrap();
    session.set_save_runner(gate.clone());
    let with_media = session.document().clone();
    session.dispatch("node.remove", &json!({"canvas":common::canvas(),"id":common::node_id(7)})).unwrap();
    for n in 0..1000 {
        session.dispatch("node.title", &json!({"canvas":common::canvas(),"id":common::node_id(2),"title":format!("Title {n}")})).unwrap();
    }
    assert!(session.compact_recovery().unwrap());
    gate.run();
    assert!(session.poll_file().is_none());
    while session.document() != &with_media {
        session.dispatch("edit.undo", &json!({})).unwrap();
    }
    let expected = session.document().clone();
    drop(session);
    let recovered = recover(dir.path());
    assert_eq!(recovered.snapshot.project, expected);
    assert!(recovered.snapshot.assets.contains(&hash), "the undo brought it into the new journal");
}

/// A project whose own media nearly fill the journal's ledger: a checkpoint holds them again, so one
/// is worth writing only for media that came since the last.
#[test]
fn a_project_with_much_media_of_its_own_is_not_checkpointed_over_and_over() {
    let mut assets = AssetStore::default();
    let mut file = |n: u32| {
        let hash = assets.insert(format!("file {n}").as_bytes()).unwrap();
        Value::Media(AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: Default::default() })
    };
    let mut card = Node::new(common::node_id(7), "test.text");
    card.params.insert("files".into(), Value::List((0..800).map(&mut file).collect()));
    let mut project = common::project();
    Change::AddNode { canvas: common::canvas(), node: card }.apply(&mut project).unwrap();
    let mut session = Session::with_storage(Snapshot { project, assets, epoch: 0 }, Box::new(MemoryStorage::default())).unwrap();
    for n in 0..150 {
        move_to(&mut session, n);
    }
    assert!(!session.recovery_wants_checkpoint(), "a checkpoint could take nothing out");

    // Media that come and go again are what one takes out.
    for n in 0..64u8 {
        let hash = session.import_asset(format!("later file {n}").as_bytes()).unwrap();
        let mut card = Node::new(common::node_id(100 + n), "test.text");
        card.params.insert("file".into(), Value::Media(AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: Default::default() }));
        session.dispatch("node.add", &json!({"canvas": common::canvas(), "node": card})).unwrap();
    }
    assert!(session.recovery_wants_checkpoint());
    assert!(session.compact_recovery().unwrap());
    for n in 0..150 {
        assert!(!session.recovery_wants_checkpoint(), "again after {n} edits");
        move_to(&mut session, n);
    }
}
