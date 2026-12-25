//! `recovery.*` (documents-i2): unsaved work kept from earlier sessions, opened as a copy that
//! leaves it where it is, and deleted only on purpose.
use crate::common;
use nodecraft_engine::Session;
use nodecraft_format::{AssetStore, NativeStorage, Snapshot};
use nodecraft_types::ErrorKind;
use serde_json::{Value, json};
use std::path::Path;

fn session(dir: &Path) -> Session {
    let snapshot = Snapshot { project: common::project(), assets: AssetStore::default(), epoch: 0 };
    Session::with_sendable_storage(snapshot, Box::new(NativeStorage::new(dir.join("recovery")).unwrap())).unwrap()
}
/// What a session that died with `edits` unsaved left, as the next launch keeps it.
fn left_behind(dir: &Path, slot: u32, edits: u32) -> std::path::PathBuf {
    let mut old = session(dir);
    for x in 0..edits {
        old.dispatch("node.move", &json!({"canvas": common::canvas(), "id": common::node_id(1), "pos": {"x": x + 5, "y": 0}})).unwrap();
    }
    let kept = dir.join(format!("recovery.unrecovered-{slot}"));
    std::fs::copy(dir.join("recovery"), &kept).unwrap();
    std::mem::drop(old);
    std::fs::remove_file(dir.join("recovery")).unwrap();
    kept
}
fn copies(session: &mut Session) -> Vec<Value> {
    session.dispatch("recovery.list", &json!({})).unwrap()["copies"].as_array().unwrap().clone()
}
fn x(session: &Session) -> f64 {
    let node = &session.document().canvases()[&common::canvas()].nodes()[&common::node_id(1)];
    f64::from(node.pos.x)
}

#[test]
fn a_kept_copy_opens_untitled_and_stays_until_it_is_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let kept = left_behind(dir.path(), 2, 3);
    let bytes = std::fs::read(&kept).unwrap();
    let mut session = session(dir.path());
    let file = dir.path().join("open.ncraft");
    session.dispatch("file.save_as", &json!({"location": file})).unwrap();
    let id = copies(&mut session)[0]["id"].clone();
    assert_eq!(copies(&mut session)[0]["bytes"], json!(bytes.len()));

    // Unsaved changes here are not thrown away without a word.
    session.dispatch("node.move", &json!({"canvas": common::canvas(), "id": common::node_id(1), "pos": {"x": 90, "y": 0}})).unwrap();
    assert_eq!(session.dispatch("recovery.open_copy", &json!({"id": id})).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(x(&session), 90.0);

    session.dispatch("recovery.open_copy", &json!({"id": id, "discard_dirty": true})).unwrap();
    assert_eq!(x(&session), 7.0);
    let status = session.file_status();
    assert!(status.dirty && status.location.is_none(), "{status:?}");
    assert_eq!(std::fs::read(&kept).unwrap(), bytes);

    assert!(session.dispatch("recovery.delete", &json!({"id": id, "confirm": false})).is_err());
    assert!(kept.exists());
    session.dispatch("recovery.delete", &json!({"id": id, "confirm": true})).unwrap();
    assert!(!kept.exists() && copies(&mut session).is_empty());
    assert_eq!(session.dispatch("recovery.open_copy", &json!({"id": id, "discard_dirty": true})).unwrap_err().kind, ErrorKind::NotFound);
    assert_eq!(x(&session), 7.0, "a copy that is gone replaces nothing");
}

#[test]
fn a_damaged_copy_opens_as_far_as_it_reads_and_a_broken_one_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let kept = left_behind(dir.path(), 1, 3);
    let whole = std::fs::read(&kept).unwrap();
    std::fs::write(&kept, &whole[..whole.len() - 5]).unwrap();
    std::fs::write(dir.path().join("recovery.unrecovered-7"), b"nothing a journal starts with").unwrap();
    let mut session = session(dir.path());
    let before = x(&session);
    let listed = copies(&mut session);
    let id = |name: &str| listed.iter().find(|copy| copy["name"] == json!(name)).unwrap()["id"].clone();
    assert!(session.dispatch("recovery.open_copy", &json!({"id": id("recovery.unrecovered-7")})).is_err());
    assert_eq!(x(&session), before);
    session.dispatch("recovery.open_copy", &json!({"id": id("recovery.unrecovered-1"), "discard_dirty": true})).unwrap();
    assert_eq!(x(&session), 6.0);
}

#[test]
fn without_storage_there_are_none() {
    let mut session = Session::new(common::project()).unwrap();
    assert!(copies(&mut session).is_empty());
    assert_eq!(session.dispatch("recovery.delete", &json!({"id": "1-2-3", "confirm": true})).unwrap_err().kind, ErrorKind::Unsupported);
}
