//! What a run may need stays through whatever lets go of media, and goes when the run is over.
#![allow(clippy::unwrap_used)]
use super::*;
use nodecraft_graph::{Canvas, Change, Node};
use nodecraft_types::{AssetRef, Blake3, MediaMeta, ProjectId, Value as Wire};
use serde_json::json;
use std::{cell::Cell, rc::Rc};

const C: CanvasId = CanvasId::from_bytes([31; 16]);
const CARD: NodeId = NodeId::from_bytes([1; 16]);

/// A session on disk whose run host is going while the cell says so.
fn session(dir: &std::path::Path) -> (Session, Rc<Cell<bool>>) {
    let mut project = Project::new(ProjectId::from_bytes([32; 16]), "Run media").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let snapshot = nodecraft_format::Snapshot { project, assets: Default::default(), epoch: 0 };
    let going = Rc::new(Cell::new(true));
    let mut services = Services::default();
    let busy = Rc::clone(&going);
    services.register_run_host_busy(move || busy.get()).unwrap();
    let storage = nodecraft_format::NativeStorage::new(dir.join("recovery")).unwrap();
    (Session::with_storage(snapshot, Box::new(storage)).unwrap().with_services(services), going)
}
/// A card that shows `bytes`.
fn card(session: &mut Session, bytes: &[u8]) -> Blake3 {
    let hash = session.import_asset(bytes).unwrap();
    let mut node = Node::new(CARD, "text");
    node.params.insert("file".into(), Wire::Media(AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: MediaMeta::default() }));
    session.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
    hash
}
fn names(file: &std::path::Path, hash: Blake3) -> bool {
    let (bytes, name) = (std::fs::read(file).unwrap(), hash.to_string());
    bytes.windows(name.len()).any(|part| part == name.as_bytes())
}

#[test]
fn what_a_run_needs_stays_until_it_is_over_and_out_of_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let (mut session, going) = session(dir.path());
    let (first, second) = (dir.path().join("first.ncraft"), dir.path().join("second.ncraft"));
    session.dispatch("file.save_as", &json!({"location": first})).unwrap();

    // A run began with this card, which is deleted since, with the undo steps that could bring it back.
    let read = card(&mut session, b"what a step reads");
    session.dispatch("file.save", &json!({})).unwrap();
    assert!(names(&first, read), "the project refers to it");
    session.dispatch("node.remove", &json!({"canvas": C, "id": CARD})).unwrap();
    session.undo = History::default();
    // And a step of a Technique made this, which no card shows.
    let made = session.import_asset(b"what a step made").unwrap();
    let there = |session: &Session| (session.assets().contains(&read), session.assets().contains(&made));

    session.dispatch("file.save", &json!({})).unwrap();
    assert_eq!(there(&session), (true, true), "a save");
    session.dispatch("file.save_as", &json!({"location": second})).unwrap();
    assert_eq!(there(&session), (true, true), "a save as");
    assert!(!session.collect_assets().unwrap(), "housekeeping lets go of nothing");
    session.let_go_of_run_media();
    assert_eq!(there(&session), (true, true), "nor is it let go of while the run is going");
    for hash in [read, made] {
        let asset = AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: MediaMeta::default() };
        session.assets().open_verified(&asset, &Default::default(), &Default::default()).unwrap();
        assert!(!names(&first, hash) && !names(&second, hash), "the files hold what the project refers to");
    }

    going.set(false);
    session.let_go_of_run_media();
    assert_eq!(there(&session), (false, false), "the run is over");
}

/// Only what a run made a save keep goes with it: without that, media waits for a save, as it did.
#[test]
fn the_end_of_a_run_without_a_save_lets_go_of_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (mut session, going) = session(dir.path());
    let made = session.import_asset(b"what a step made").unwrap();
    going.set(false);
    session.let_go_of_run_media();
    assert!(session.assets().contains(&made));
    session.dispatch("file.save_as", &json!({"location": dir.path().join("a.ncraft")})).unwrap();
    assert!(!session.assets().contains(&made));
}
