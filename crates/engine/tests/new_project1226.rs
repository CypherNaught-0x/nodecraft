//! `file.new` (#1226): a new project in place of the open one, with the questions a host asks
//! left to the host.
use nodecraft_engine::{Session, starter};
use nodecraft_format::{MemoryStorage, ProjectStorage, Snapshot, StorageLocation, journal};
use nodecraft_types::{Error, ErrorKind, ProjectId};
use serde_json::json;
use std::{cell::RefCell, rc::Rc};

/// One storage the test looks into while the session uses it.
#[derive(Clone, Default)]
struct Storage(Rc<RefCell<MemoryStorage>>);

impl ProjectStorage for Storage {
    fn load(&mut self, location: &StorageLocation) -> Result<Vec<u8>, Error> {
        self.0.borrow_mut().load(location)
    }
    fn save(&mut self, location: &StorageLocation, archive: &[u8]) -> Result<(), Error> {
        self.0.borrow_mut().save(location, archive)
    }
    fn checkpoint(&mut self, recovery: &[u8]) -> Result<(), Error> {
        self.0.borrow_mut().checkpoint(recovery)
    }
    fn append(&mut self, frame: &[u8]) -> Result<(), Error> {
        self.0.borrow_mut().append(frame)
    }
}

const FILE: &str = "/projects/first.ncraft";

fn session(storage: &Storage) -> Session {
    let kinds = nodecraft_engine::generation_catalog::default_registry().unwrap().0;
    let (project, _) = starter::project(&kinds, ProjectId::from_bytes([0x22; 16])).unwrap();
    Session::with_storage(Snapshot { project, assets: Default::default(), epoch: 0 }, Box::new(storage.clone())).unwrap()
}

fn saved(storage: &Storage) -> Session {
    let mut s = session(storage);
    s.dispatch("file.save_as", &json!({"location": FILE})).unwrap();
    s
}

#[test]
fn a_new_project_starts_as_a_new_window_does_with_an_identity_of_its_own() {
    let storage = Storage::default();
    let mut s = saved(&storage);
    let (first, lineage) = (s.document().clone(), s.document_lineage());
    let canvas = first.canvases().keys().next().copied().unwrap();
    s.dispatch("canvas.rename", &json!({"canvas": canvas, "title": "Mine"})).unwrap();
    s.dispatch("file.save", &json!({})).unwrap();

    let made = s.dispatch("file.new", &json!({})).unwrap();
    assert_eq!(made, json!({"created": true, "canvas": canvas}));
    assert_ne!(s.document().id(), first.id());
    let kinds = nodecraft_engine::generation_catalog::default_registry().unwrap().0;
    assert_eq!(s.document(), &starter::project(&kinds, s.document().id()).unwrap().0);
    let status = s.file_status();
    assert_eq!((status.location, status.dirty, status.read_only), (None, true, false), "untitled, as a new window's is");
    assert!(s.untouched() && !s.can_undo() && !s.can_redo());
    assert!(!s.is_current_document(&lineage));

    // A save never lands in the file of the project before.
    assert_eq!(s.dispatch("file.save", &json!({})).unwrap_err().kind, ErrorKind::Conflict);
    let other = s.document().id();
    s.dispatch("file.save_as", &json!({"location": "/projects/second.ncraft"})).unwrap();
    s.dispatch("file.open", &json!({"location": FILE})).unwrap();
    assert_eq!((s.document().id(), s.document().canvases()[&canvas].title()), (first.id(), "Mine"));
    s.dispatch("file.new", &json!({})).unwrap();
    assert!(![first.id(), other].contains(&s.document().id()));
}

#[test]
fn unsaved_work_is_never_replaced_without_saying_so() {
    let storage = Storage::default();
    let mut s = saved(&storage);
    let canvas = s.document().canvases().keys().next().copied().unwrap();
    s.dispatch("canvas.rename", &json!({"canvas": canvas, "title": "Mine"})).unwrap();
    let before = s.document().clone();
    for params in [json!({}), json!({"discard_dirty": false})] {
        assert_eq!(s.enabled("file.new", &params).unwrap_err().kind, ErrorKind::Conflict);
        let error = s.dispatch("file.new", &params).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Conflict);
        assert!(error.message.contains("discard_dirty"), "{}", error.message);
        assert_eq!(s.document(), &before);
    }
    assert_eq!(s.dispatch("file.new", &json!({"discard": true})).unwrap_err().kind, ErrorKind::InvalidInput);
    s.dispatch("file.new", &json!({"discard_dirty": true})).unwrap();
    assert_ne!(s.document().id(), before.id());
}

#[test]
fn a_new_project_is_what_recovery_finds_and_a_session_without_storage_has_none() {
    let storage = Storage::default();
    let mut s = saved(&storage);
    s.dispatch("file.new", &json!({})).unwrap();
    let canvas = s.document().canvases().keys().next().copied().unwrap();
    s.dispatch("canvas.rename", &json!({"canvas": canvas, "title": "Second"})).unwrap();
    let recovered = journal::recover(&storage.0.borrow().recovery).unwrap();
    assert_eq!(&recovered.snapshot.project, s.document());

    let mut bare = Session::new(s.document().clone()).unwrap();
    assert_eq!(bare.dispatch("file.new", &json!({"discard_dirty": true})).unwrap_err().kind, ErrorKind::Unsupported);
}
