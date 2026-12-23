//! Kept recovery copies (documents-i2): listed, glanced at without their media, read whole, and
//! deleted with their records, and only while they are the copy that was listed.
#![cfg(not(target_arch = "wasm32"))]
use nodecraft_format::{
    ArchivePlan, AssetStore, CheckpointPlan, NativeStorage, ProjectStorage, Snapshot,
    asset_source::{StreamMetrics, TransferCancel},
    journal::RecoveryDamageReason,
    kept_copies,
};
use nodecraft_graph::{Canvas, Change, Changeset, Project};
use nodecraft_types::{Blake3, CanvasId, ErrorKind, ProjectId};
use std::path::{Path, PathBuf};

fn frame(checkpoint: Blake3, sequence: u64, changes: serde_json::Value) -> Vec<u8> {
    let json = serde_json::to_vec(&serde_json::json!({"checkpoint": checkpoint, "sequence": sequence, "changes": changes})).unwrap();
    let mut payload = (json.len() as u64).to_le_bytes().to_vec();
    payload.extend_from_slice(&json);
    payload.extend_from_slice(&0u64.to_le_bytes());
    let mut frame = (payload.len() as u64).to_le_bytes().to_vec();
    frame.extend_from_slice(blake3::hash(&payload).as_bytes());
    frame.extend_from_slice(&payload);
    frame
}

fn title(text: &str) -> serde_json::Value {
    serde_json::to_value(Changeset::new(vec![Change::SetProjectTitle { title: text.into() }])).unwrap()
}

/// A journal in `dir` with one checkpoint, and its identity.
fn journal(dir: &Path) -> (PathBuf, Blake3) {
    let path = dir.join("session.journal");
    let mut storage = NativeStorage::new(path.clone()).unwrap();
    let mut project = Project::new(ProjectId::from_bytes([1; 16]), "Root").unwrap();
    Change::AddCanvas { canvas: Canvas::new(CanvasId::from_bytes([2; 16]), "Canvas") }.apply(&mut project).unwrap();
    let snapshot = Snapshot { project, assets: AssetStore::with_context(storage.asset_context().unwrap()), epoch: 0 };
    let archive = ArchivePlan::prepare(&snapshot, storage.capability(), &TransferCancel::default(), &StreamMetrics::default()).unwrap();
    let plan = CheckpointPlan::new(archive).unwrap();
    storage.checkpoint_plan(&plan, &TransferCancel::default(), &StreamMetrics::default()).unwrap();
    (path, plan.identity())
}
fn keep(journal: &Path, slot: u32, frames: &[Vec<u8>]) -> PathBuf {
    let kept = journal.with_file_name(format!("session.journal.unrecovered-{slot}"));
    std::fs::write(&kept, [std::fs::read(journal).unwrap(), frames.concat()].concat()).unwrap();
    kept
}
fn at(path: &Path, seconds: u64) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)).unwrap();
}

#[test]
fn copies_are_listed_read_and_deleted_by_an_id_only_they_have() {
    let dir = tempfile::tempdir().unwrap();
    let (path, checkpoint) = journal(dir.path());
    let first = keep(&path, 1, &[frame(checkpoint, 1, title("Older"))]);
    let second = keep(&path, 3, &[frame(checkpoint, 1, title("Newer")), frame(checkpoint, 2, title("Newest"))]);
    at(&first, 1_782_000_000);
    at(&second, 1_782_100_000);
    std::fs::write(dir.path().join("session.journal.unrecovered-100"), b"no slot").unwrap();
    std::fs::create_dir(dir.path().join("session.journal.unrecovered-4")).unwrap();
    for record in [".origin", ".location", ".unreadable"] {
        std::fs::write(dir.path().join(format!("session.journal.unrecovered-3{record}")), b"{}").unwrap();
    }

    let mut storage = NativeStorage::new(path.clone()).unwrap();
    let copies = storage.kept_copies().unwrap();
    let names: Vec<&str> = copies.iter().map(|copy| copy.name.as_str()).collect();
    assert_eq!(names, ["session.journal.unrecovered-3", "session.journal.unrecovered-1"], "the last changed first");
    assert_eq!(copies[0].changed_ms, Some(1_782_100_000_000));
    assert_eq!(copies[0].bytes, std::fs::metadata(&second).unwrap().len());

    let glance = kept_copies::glance(&second, &TransferCancel::default()).unwrap();
    assert_eq!((glance.project.title(), glance.changes, glance.damage, glance.checkpoint), ("Newest", 2, None, checkpoint));
    let read = storage.kept_copy(&copies[0].id, &TransferCancel::default(), &StreamMetrics::default()).unwrap();
    assert_eq!(read.project.title(), "Newest");
    assert!(second.exists(), "reading leaves it");

    // The slot holds other work now: the id from before finds nothing.
    std::fs::write(&second, b"other work").unwrap();
    for id in [copies[0].id.as_str(), "", "3", "../session.journal"] {
        assert_eq!(storage.delete_kept_copy(id).unwrap_err().kind, ErrorKind::NotFound, "{id}");
        assert!(storage.kept_copy(id, &TransferCancel::default(), &StreamMetrics::default()).is_err());
    }
    let now = storage.kept_copies().unwrap().into_iter().find(|copy| copy.name.ends_with("-3")).unwrap();
    storage.delete_kept_copy(&now.id).unwrap();
    let left: Vec<String> = std::fs::read_dir(dir.path()).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    assert!(!left.iter().any(|name| name.starts_with("session.journal.unrecovered-3")), "{left:?}");
    assert!(first.exists() && path.exists());
}

/// A glance says what a whole replay would, for every way a copy can end.
#[test]
fn a_glance_stops_where_a_replay_would() {
    let dir = tempfile::tempdir().unwrap();
    let (path, checkpoint) = journal(dir.path());
    let good = frame(checkpoint, 1, title("Kept"));
    let cut = frame(checkpoint, 2, title("Cut short"));
    let ends: [(Vec<u8>, RecoveryDamageReason); 5] = [
        (cut[..20].to_vec(), RecoveryDamageReason::IncompleteHeader),
        (vec![0; 64], RecoveryDamageReason::ZeroFilledHeader),
        ([u64::MAX.to_le_bytes().to_vec(), vec![1; 56]].concat(), RecoveryDamageReason::InvalidFrameLength),
        (cut[..cut.len() - 4].to_vec(), RecoveryDamageReason::IncompletePayload),
        (frame(checkpoint, 2, serde_json::json!([{"op": "from_a_newer_version"}])), RecoveryDamageReason::UnreadableChange),
    ];
    for (n, (end, reason)) in ends.into_iter().enumerate() {
        let kept = keep(&path, n as u32 + 1, &[good.clone(), end]);
        let glance = kept_copies::glance(&kept, &TransferCancel::default()).unwrap();
        let replayed = NativeStorage::new(kept).unwrap().recover_with(&TransferCancel::default(), &StreamMetrics::default()).unwrap();
        assert_eq!((glance.project.title(), glance.changes), ("Kept", 1), "{reason:?}");
        assert_eq!((glance.damage, Some(reason)), (replayed.damage, glance.damage.map(|damage| damage.reason)));
        assert_eq!((glance.project, glance.changes), (replayed.snapshot.project, replayed.changes));
    }
}

#[test]
fn a_hostile_or_unreadable_copy_is_an_error_and_a_cancel_stops() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = journal(dir.path());
    let whole = std::fs::read(&path).unwrap();
    let kept = dir.path().join("session.journal.unrecovered-1");
    let bad: [Vec<u8>; 5] = [Vec::new(), b"NCRJ".to_vec(), b"NCRJ0009 something newer".to_vec(), whole[..90].to_vec(), {
        let mut huge = whole.clone();
        huge[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
        huge
    }];
    for bytes in bad {
        std::fs::write(&kept, &bytes).unwrap();
        assert!(kept_copies::glance(&kept, &TransferCancel::default()).is_err(), "{}", bytes.len());
    }
    let cancel = TransferCancel::default();
    cancel.cancel();
    std::fs::write(&kept, &whole).unwrap();
    assert!(kept_copies::glance(&kept, &cancel).is_err_and(|error| TransferCancel::is_cancellation(&error)));
    assert!(kept_copies::glance(&dir.path().join("gone"), &TransferCancel::default()).is_err());
}
