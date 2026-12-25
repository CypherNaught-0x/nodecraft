#![cfg(not(target_arch = "wasm32"))]
use crate::common;
use nodecraft_engine::Session;
use nodecraft_format::{AssetStore, LoadedProject, NativeStorage, ProjectStorage, Snapshot, StorageLocation, encode};
use nodecraft_types::{Error, ErrorKind};
use serde_json::json;
use std::{cell::RefCell, path::Path, rc::Rc};

struct State {
    storage: NativeStorage,
    fail_checkpoint: bool,
}
#[derive(Clone)]
struct Storage(Rc<RefCell<State>>);
impl ProjectStorage for Storage {
    fn load(&mut self, location: &StorageLocation) -> Result<Vec<u8>, Error> {
        self.0.borrow_mut().storage.load(location)
    }
    fn prepare_open(&mut self, location: &StorageLocation) -> Result<LoadedProject, Error> {
        self.0.borrow_mut().storage.prepare_open(location)
    }
    fn commit_open(&mut self) {
        self.0.borrow_mut().storage.commit_open();
    }
    fn cancel_open(&mut self) {
        self.0.borrow_mut().storage.cancel_open();
    }
    fn save(&mut self, location: &StorageLocation, bytes: &[u8]) -> Result<(), Error> {
        self.0.borrow_mut().storage.save(location, bytes)
    }
    fn save_with_access(&mut self, location: &StorageLocation, bytes: &[u8]) -> Result<nodecraft_format::ProjectAccess, Error> {
        self.0.borrow_mut().storage.save_with_access(location, bytes)
    }
    fn checkpoint(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let mut state = self.0.borrow_mut();
        if state.fail_checkpoint {
            return Err(Error::new(ErrorKind::Conflict, "injected checkpoint failure"));
        }
        state.storage.checkpoint(bytes)
    }
    fn append(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.0.borrow_mut().storage.append(bytes)
    }
    fn flush(&mut self) -> Result<(), Error> {
        self.0.borrow_mut().storage.flush()
    }
    fn discard(&mut self) -> Result<(), Error> {
        self.0.borrow_mut().storage.discard()
    }
}
fn snapshot() -> Snapshot {
    Snapshot { project: common::project(), assets: AssetStore::default(), epoch: 0 }
}
fn params(path: &Path) -> serde_json::Value {
    json!({"location":path.to_str().unwrap(),"discard_dirty":true})
}
fn setup(dir: &Path) -> (Session, Storage) {
    let storage = Storage(Rc::new(RefCell::new(State { storage: NativeStorage::new(dir.join("recovery")).unwrap(), fail_checkpoint: false })));
    (Session::with_storage(snapshot(), Box::new(storage.clone())).unwrap(), storage)
}

#[test]
fn failed_load_decode_checkpoint_and_save_keep_old_document_location_recovery_and_guard() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("old.ncraft");
    let next = dir.path().join("next.ncraft");
    let malformed = dir.path().join("malformed.ncraft");
    let (mut session, storage) = setup(dir.path());
    session.dispatch("file.save_as", &json!({"location":old.to_str().unwrap()})).unwrap();
    let old_bytes = std::fs::read(&old).unwrap();
    let bytes = encode(&snapshot()).unwrap();
    std::fs::write(&next, &bytes).unwrap();
    std::fs::write(&malformed, b"not an archive").unwrap();
    let status = session.file_status();
    let document = session.document().clone();
    let revision = session.revision();
    let recovery = std::fs::read(dir.path().join("recovery")).unwrap();
    for candidate in [dir.path().join("missing.ncraft"), malformed.clone(), next.clone()] {
        storage.0.borrow_mut().fail_checkpoint = candidate == next;
        assert!(session.dispatch("file.open", &params(&candidate)).is_err());
        storage.0.borrow_mut().fail_checkpoint = false;
        assert_eq!(session.document(), &document);
        assert_eq!(session.file_status(), status);
        assert_eq!(session.revision(), revision);
        assert_eq!(std::fs::read(dir.path().join("recovery")).unwrap(), recovery);
        let mut probe = NativeStorage::new(dir.path().join("probe-recovery")).unwrap();
        assert_eq!(probe.load(&StorageLocation::Path(old.clone())).unwrap_err().kind, ErrorKind::Busy);
        if candidate.exists() {
            assert!(probe.load(&StorageLocation::Path(candidate)).is_ok(), "failed open must drop its candidate guard");
        }
    }
    let bad_save = dir.path().join("directory");
    std::fs::create_dir(&bad_save).unwrap();
    assert!(session.dispatch("file.save_as", &json!({"location":bad_save.to_str().unwrap()})).is_err());
    #[cfg(unix)]
    {
        let absent = dir.path().join("unpublished.ncraft");
        let alias = dir.path().join("dangling.ncraft");
        std::os::unix::fs::symlink(&absent, &alias).unwrap();
        assert!(session.dispatch("file.save_as", &json!({"location":alias.to_str().unwrap()})).is_err());
        assert!(!absent.exists());
    }
    assert_eq!(session.file_status(), status);
    assert_eq!(session.document(), &document);
    assert_eq!(std::fs::read(dir.path().join("recovery")).unwrap(), recovery);
    let mut probe = NativeStorage::new(dir.path().join("probe-recovery")).unwrap();
    assert_eq!(probe.load(&StorageLocation::Path(old.clone())).unwrap_err().kind, ErrorKind::Busy);
    let result = session.dispatch("file.open", &params(&next)).unwrap();
    assert_eq!(result, json!({"opened":true,"read_only":false}));
    assert_eq!(probe.load(&StorageLocation::Path(old)).unwrap(), old_bytes);
    assert_eq!(probe.load(&StorageLocation::Path(next)).unwrap_err().kind, ErrorKind::Busy);
}

#[cfg(unix)]
#[test]
fn readonly_source_status_disables_save_but_local_edit_and_save_as_remain_available() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    struct Restore(std::path::PathBuf, std::fs::Permissions);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, self.1.clone());
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let readonly = dir.path().join("readonly");
    std::fs::create_dir(&readonly).unwrap();
    let source = readonly.join("example.ncraft");
    let bytes = encode(&snapshot()).unwrap();
    std::fs::write(&source, &bytes).unwrap();
    let restore = Restore(readonly.clone(), std::fs::metadata(&readonly).unwrap().permissions());
    std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o555)).unwrap();
    let (mut session, _storage) = setup(dir.path());
    let opened = session.dispatch("file.open", &params(&source)).unwrap();
    assert_eq!((&opened["read_only"], &opened["read_only_reason"]["code"]), (&json!(true), &json!("folder_marked")));
    assert!(session.file_status().read_only);
    assert!(!session.file_status().dirty);
    assert!(session.enabled("file.save", &json!({})).is_err());
    assert!(session.dispatch("file.save", &json!({})).is_err());
    session.dispatch("node.move", &json!({"canvas":common::canvas(),"id":common::node_id(1),"pos":{"x":100,"y":50}})).unwrap();
    assert!(session.file_status().dirty);
    let alias = dir.path().join("alias");
    symlink(&source, &alias).unwrap();
    assert!(session.dispatch("file.save_as", &json!({"location":alias.to_str().unwrap()})).is_err());
    assert!(session.file_status().read_only);
    let destination = dir.path().join("copy.ncraft");
    session.enabled("file.save_as", &json!({"location":destination.to_str().unwrap()})).unwrap();
    session.dispatch("file.save_as", &json!({"location":destination.to_str().unwrap()})).unwrap();
    assert!(!session.file_status().read_only);
    assert!(!session.file_status().dirty);
    session.enabled("file.save", &json!({})).unwrap();
    assert_eq!(std::fs::read(&source).unwrap(), bytes);
    assert_eq!(std::fs::read_dir(&readonly).unwrap().count(), 1);
    let mut probe = NativeStorage::new(dir.path().join("probe-recovery")).unwrap();
    assert!(probe.load(&StorageLocation::Path(source)).is_ok());
    drop(restore);
}

fn native(dir: &Path, recovery: &str) -> Session {
    Session::with_storage(snapshot(), Box::new(NativeStorage::new(dir.join(recovery)).unwrap())).unwrap()
}
/// A valid project that isn't the session's own, as a second machine would sync over it.
fn external(name: &str) -> Vec<u8> {
    use nodecraft_graph::{Canvas, Change, Project};
    let mut project = Project::new(nodecraft_types::ProjectId::from_bytes([77; 16]), name).unwrap();
    Change::AddCanvas { canvas: Canvas::new(common::canvas(), "Canvas") }.apply(&mut project).unwrap();
    Change::AddNode { canvas: common::canvas(), node: common::node(1) }.apply(&mut project).unwrap();
    encode(&Snapshot { project, assets: AssetStore::default(), epoch: 0 }).unwrap()
}
fn rename(session: &mut Session, title: &str) {
    session.dispatch("node.title", &json!({"canvas": common::canvas(), "id": common::node_id(1), "title": title})).unwrap();
}

/// documents-1: saving over a file something else changed is refused before anything is written,
/// and only an explicit overwrite, or a copy elsewhere, gets the work out.
#[test]
fn a_save_refuses_a_project_changed_on_disk_until_overwrite_is_asked_for() {
    use nodecraft_format::is_changed_on_disk;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.ncraft");
    let location = path.to_str().unwrap();
    let mut session = native(dir.path(), "recovery");
    session.dispatch("file.save_as", &json!({"location": location})).unwrap();
    assert!(session.file_baseline().is_some());
    let theirs = external("Theirs");
    std::fs::write(&path, &theirs).unwrap();
    rename(&mut session, "Mine");
    for (id, params) in [("file.save", json!({})), ("file.save_as", json!({"location": location})), ("file.save", json!({"overwrite": false}))] {
        let error = session.dispatch(id, &params).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Conflict);
        assert!(is_changed_on_disk(&error), "{id}: {error}");
        assert!(error.message.contains("overwrite: true") && error.message.contains("file.save_as") && !error.message.contains(location));
        assert_eq!(std::fs::read(&path).unwrap(), theirs, "nothing was written");
        assert!(session.file_status().dirty);
    }
    let last = session.dispatch("file.status", &json!({})).unwrap();
    assert_eq!((&last["last"]["ok"], &last["last"]["error"]["kind"]), (&json!(false), &json!("conflict")));
    // Editing goes on, and a copy can be saved beside it.
    rename(&mut session, "Mine too");
    let copy = dir.path().join("copy.ncraft");
    session.dispatch("file.save_as", &json!({"location": copy.to_str().unwrap()})).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), theirs);
    // The copy is the project's file now, and it is watched the same way.
    std::fs::write(&copy, &theirs).unwrap();
    rename(&mut session, "Mine again");
    assert!(is_changed_on_disk(&session.dispatch("file.save", &json!({})).unwrap_err()));
    session.dispatch("file.save", &json!({"overwrite": true})).unwrap();
    assert!(!session.file_status().dirty);
    assert_ne!(std::fs::read(&copy).unwrap(), theirs);
    // Overwriting was for that one save.
    std::fs::write(&copy, &theirs).unwrap();
    rename(&mut session, "Once more");
    assert!(is_changed_on_disk(&session.dispatch("file.save", &json!({})).unwrap_err()));
}

/// A sync client that only moves the file's times, or writes the same bytes again, is no reason
/// to stop a save.
#[test]
fn a_save_goes_ahead_when_only_the_files_times_changed_or_it_was_removed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.ncraft");
    let mut session = native(dir.path(), "recovery");
    std::fs::write(&path, external("Opened")).unwrap();
    session.dispatch("file.open", &params(&path)).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
    rename(&mut session, "Edited");
    session.dispatch("file.save", &json!({})).unwrap();
    assert_ne!(std::fs::read(&path).unwrap(), bytes);
    std::fs::remove_file(&path).unwrap();
    session.dispatch("file.save", &json!({})).unwrap();
    assert!(path.exists(), "a deleted file is written again");
}

/// documents-1 and documents-2: recovered work carries what its session last saw of the file.
#[test]
fn saving_recovered_work_compares_the_file_with_what_the_earlier_session_saw() {
    use nodecraft_format::is_changed_on_disk;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.ncraft");
    let location = StorageLocation::Path(path.clone());
    let baseline = {
        let mut session = native(dir.path(), "first");
        session.dispatch("file.save_as", &json!({"location": path.to_str().unwrap()})).unwrap();
        session.file_baseline().cloned().unwrap()
    };
    let theirs = external("Theirs");
    std::fs::write(&path, &theirs).unwrap();
    let mut session = native(dir.path(), "second");
    session.recover_from(snapshot(), Some((location.clone(), Some(baseline.clone())))).unwrap();
    assert_eq!(session.file_baseline(), Some(&baseline), "kept for another crash");
    assert!(is_changed_on_disk(&session.dispatch("file.save", &json!({})).unwrap_err()));
    assert_eq!(std::fs::read(&path).unwrap(), theirs);
    session.dispatch("file.save", &json!({"overwrite": true})).unwrap();
    session.dispatch("file.save", &json!({})).unwrap();
}

/// The project was opened through a link that another tool has since pointed at a newer version.
#[cfg(unix)]
#[test]
fn a_save_never_follows_a_moved_link_onto_another_version() {
    use nodecraft_format::is_changed_on_disk;
    let dir = tempfile::tempdir().unwrap();
    let (v1, v2, current) = (dir.path().join("v1.ncraft"), dir.path().join("v2.ncraft"), dir.path().join("current.ncraft"));
    let newer = external("Newer");
    std::fs::write(&v1, external("Older")).unwrap();
    std::fs::write(&v2, &newer).unwrap();
    std::os::unix::fs::symlink(&v1, &current).unwrap();
    let mut session = native(dir.path(), "recovery");
    session.dispatch("file.open", &params(&current)).unwrap();
    rename(&mut session, "Mine");
    std::fs::remove_file(&current).unwrap();
    std::os::unix::fs::symlink(&v2, &current).unwrap();
    assert!(is_changed_on_disk(&session.dispatch("file.save", &json!({})).unwrap_err()));
    assert_eq!(std::fs::read(&v2).unwrap(), newer);
    session.dispatch("file.save", &json!({"overwrite": true})).unwrap();
    assert_ne!(std::fs::read(&v2).unwrap(), newer);
}
