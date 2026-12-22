//! Edits in a project with a lot of media on disk don't touch that media, and what only undo
//! keeps can be let go.
#![allow(clippy::unwrap_used, clippy::panic)]
use super::*;
use nodecraft_graph::{Canvas, Change, Node};
use nodecraft_types::{AssetRef, MediaMeta, ProjectId, Value as Wire};
use serde_json::json;

const C: CanvasId = CanvasId::from_bytes([31; 16]);

fn node(n: u8) -> NodeId {
    NodeId::from_bytes([n; 16])
}
fn project() -> Project {
    let mut project = Project::new(ProjectId::from_bytes([32; 16]), "Media storage").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    project
}
fn on_disk(dir: &std::path::Path) -> Session {
    let snapshot = nodecraft_format::Snapshot { project: project(), assets: Default::default(), epoch: 0 };
    Session::with_storage(snapshot, Box::new(nodecraft_format::NativeStorage::new(dir.join("recovery")).unwrap())).unwrap()
}
/// A card showing `bytes`, as its own undo step.
fn card(session: &mut Session, n: u8, bytes: &[u8]) {
    let hash = session.import_asset(bytes).unwrap();
    let mut node = Node::new(node(n), "text");
    node.params.insert("file".into(), Wire::Media(AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: MediaMeta::default() }));
    session.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
}
fn title(session: &mut Session, n: u8, title: &str) {
    session.dispatch("node.title", &json!({"canvas": C, "id": node(n), "title": title})).unwrap();
}

/// Every import has a file of its own until some are packed together, which used to happen inside
/// the next edit, on the UI thread, over all of the project's media.
#[test]
fn a_title_edit_with_many_imports_on_disk_reads_and_packs_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = on_disk(dir.path());
    let mut bytes = vec![7; 1 << 20];
    for n in 1..=25u8 {
        bytes[0] = n;
        card(&mut session, n, &bytes);
    }
    let metrics = session.persistence.as_ref().unwrap().metrics();
    let (read, disk) = (metrics.stats().source_bytes, session.assets().context().storage_usage().unwrap());
    let journal = session.persistence.as_ref().unwrap().recovery_use().edits.used;

    title(&mut session, 1, "Renamed");

    let written = session.persistence.as_ref().unwrap().recovery_use().edits.used - journal;
    assert!(written < 64 * 1024, "{written} bytes written to the journal");
    assert_eq!(metrics.stats().source_bytes - read, 0, "no media is read");
    assert_eq!(session.assets().context().storage_usage().unwrap().verified, disk.verified, "and none is packed");
}

#[test]
fn unused_media_goes_with_the_undo_steps_that_keep_it_and_newer_steps_stay() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = on_disk(dir.path());
    card(&mut session, 1, b"kept");
    card(&mut session, 2, b"deleted");
    session.dispatch("node.remove", &json!({"canvas": C, "id": node(2)})).unwrap();
    title(&mut session, 1, "Newer");
    let report = session.dispatch("project.storage", &json!({})).unwrap();
    assert_eq!(report["unused"], json!({"files": 1, "bytes": 7}));
    assert_eq!(report["media"]["files"], json!({"used": 2, "limit": 1024}));
    assert_eq!(report["recovery"]["files"]["used"], 2);
    let before = (session.document().clone(), session.revision());

    assert!(session.dispatch("project.remove_unused_media", &json!({"confirm": false})).is_err());
    assert_eq!(session.undo.entries.len(), 4);
    let done = session.dispatch("project.remove_unused_media", &json!({"confirm": true})).unwrap();

    assert_eq!(done, json!({"files": 1, "bytes": 7, "steps": 3}));
    assert_eq!((session.document().clone(), session.revision()), before, "the document doesn't change");
    assert_eq!(session.storage_use().unwrap().files.used, 1);
    assert_eq!(session.enabled("project.remove_unused_media", &json!({"confirm": true})).unwrap_err().message, "there is no unused media to remove");
    // The step made after the deletion can still be undone, and edits go on.
    session.dispatch("edit.undo", &json!({})).unwrap();
    assert!(!session.can_undo() && session.can_redo());
    session.dispatch("edit.redo", &json!({})).unwrap();
    title(&mut session, 1, "Later");
}

#[test]
fn media_only_redo_keeps_is_unused_too() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = on_disk(dir.path());
    card(&mut session, 1, b"undone");
    session.dispatch("edit.undo", &json!({})).unwrap();
    let done = session.dispatch("project.remove_unused_media", &json!({"confirm": true})).unwrap();
    assert_eq!(done, json!({"files": 1, "bytes": 6, "steps": 1}));
    assert!(!session.can_redo());
    assert_eq!(session.storage_use().unwrap().files.used, 0);
}

/// A background export or grid split reads media on a thread of its own, and the storage may be
/// in its hands at any moment. Refused, the command has dropped nothing.
#[test]
fn removing_unused_media_drops_no_undo_step_when_a_reader_gets_in_its_way() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let mut session = on_disk(dir.path());
    let store = session.assets().clone();
    let stop = AtomicBool::new(false);
    /// Ends the reader however the test ends.
    struct Stop<'a>(&'a AtomicBool);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    std::thread::scope(|scope| {
        let _stop = Stop(&stop);
        scope.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                let _ = store.collect_garbage();
                std::thread::yield_now();
            }
        });
        for n in 0..60u32 {
            let hash = loop {
                match session.import_asset(&n.to_le_bytes()) {
                    Ok(hash) => break hash,
                    Err(error) => assert_eq!(error.kind, ErrorKind::Busy),
                }
            };
            let mut unused = Node::new(node(1), "text");
            unused.params.insert("file".into(), Wire::Media(AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: MediaMeta::default() }));
            session.dispatch("node.add", &json!({"canvas": C, "node": unused})).unwrap();
            session.dispatch("node.remove", &json!({"canvas": C, "id": node(1)})).unwrap();
            let steps = session.undo.entries.len();
            while let Err(error) = session.dispatch("project.remove_unused_media", &json!({"confirm": true})) {
                assert_eq!(error.kind, ErrorKind::Busy);
                assert_eq!(session.undo.entries.len(), steps, "round {n}: undo steps are gone although it was refused");
            }
            assert_eq!(session.undo.entries.len(), 0);
        }
    });
}
