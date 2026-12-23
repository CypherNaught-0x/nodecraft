//! What a save replaces is kept beside the recovery journal (documents-i1).
#![cfg(not(target_arch = "wasm32"))]
use nodecraft_format::{
    ArchivePlan, AssetStore, EarlierLimits, NativeStorage, ProjectStorage, Snapshot, StorageCapability, StorageLocation,
    asset_source::{StreamMetrics, TransferCancel},
};
use nodecraft_graph::{Canvas, Change, Node, Project};
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId, ProjectId};
use std::path::Path;

const LIMITS: EarlierLimits = EarlierLimits { newest: 3, days: 0, project: 1 << 20, all: 1 << 20, copy: 1 << 20, free: 0 };

fn storage(dir: &Path, limits: EarlierLimits) -> NativeStorage {
    let mut storage = NativeStorage::new(dir.join("session.journal")).unwrap();
    storage.keep_earlier_saves(dir.join("earlier-saves"), limits);
    storage
}
fn project(cards: u8) -> Project {
    let canvas = CanvasId::from_bytes([1; 16]);
    let mut project = Project::new(ProjectId::from_bytes([3; 16]), "Sea").unwrap();
    Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
    for n in 0..cards {
        Change::AddNode { canvas, node: Node::new(NodeId::from_bytes([n + 1; 16]), "source.text") }.apply(&mut project).unwrap();
    }
    project
}
fn save(storage: &mut NativeStorage, file: &StorageLocation, cards: u8) -> Result<(), Error> {
    // A file's time says which save it was.
    std::thread::sleep(std::time::Duration::from_millis(5));
    let (cancel, metrics) = (TransferCancel::default(), StreamMetrics::default());
    let snapshot = Snapshot { project: project(cards), assets: AssetStore::with_context(storage.asset_context().unwrap()), epoch: 1 };
    let plan = ArchivePlan::prepare(&snapshot, StorageCapability::StreamingV2, &cancel, &metrics)?;
    storage.save_plan(file, &plan, &cancel, &metrics).map(|_| ())
}
fn listed(storage: &mut NativeStorage, file: &StorageLocation) -> Vec<u32> {
    storage.earlier_saves(file).unwrap().iter().map(|save| save.cards).collect()
}

#[test]
fn each_save_keeps_what_it_replaced_within_the_limits() {
    let dir = tempfile::tempdir().unwrap();
    let mut storage = storage(dir.path(), LIMITS);
    let file = StorageLocation::Path(dir.path().join("sea.ncraft"));
    save(&mut storage, &file, 1).unwrap();
    assert!(listed(&mut storage, &file).is_empty(), "nothing was replaced");
    for cards in 2..=5 {
        save(&mut storage, &file, cards).unwrap();
    }
    assert_eq!(listed(&mut storage, &file), [4, 3, 2], "newest first, three of them");
    let saves = storage.earlier_saves(&file).unwrap();
    assert!(saves.iter().all(|save| save.canvases == 1 && save.bytes > 0 && save.saved_ms > 0));

    let (cancel, metrics) = (TransferCancel::default(), StreamMetrics::default());
    let earlier = storage.earlier_save(&file, &saves[1].id, &cancel, &metrics).unwrap();
    assert_eq!(earlier.project, project(3));
    // The active file is still the last one saved, and saves go on without reading it again.
    save(&mut storage, &file, 6).unwrap();
    assert_eq!(listed(&mut storage, &file), [5, 4, 3]);
    for id in ["", "../../sea", "1-2-3", "copying"] {
        assert_eq!(storage.earlier_save(&file, id, &cancel, &metrics).unwrap_err().kind, ErrorKind::NotFound, "{id}");
    }
    let other = StorageLocation::Path(dir.path().join("other.ncraft"));
    assert!(listed(&mut storage, &other).is_empty());
    assert_eq!(storage.forget_earlier_saves(&file).unwrap(), 3);
    assert!(listed(&mut storage, &file).is_empty());
}

/// A link moves the file's time of change, which must not read as someone else changing it, nor
/// hide that someone did.
#[test]
fn keeping_one_neither_blocks_a_save_nor_hides_a_change_by_others() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sea.ncraft");
    let file = StorageLocation::Path(path.clone());
    let mut storage = storage(dir.path(), LIMITS);
    save(&mut storage, &file, 1).unwrap();
    save(&mut storage, &file, 2).unwrap();
    let theirs = b"written by something else".to_vec();
    std::fs::write(&path, &theirs).unwrap();
    let refused = save(&mut storage, &file, 3).unwrap_err();
    assert!(nodecraft_format::is_changed_on_disk(&refused), "{refused:?}");
    assert_eq!(std::fs::read(&path).unwrap(), theirs);
    assert_eq!(listed(&mut storage, &file), [1]);
    // Told to save over it all the same: it is no project, so there is nothing to list.
    storage.allow_overwrite(true);
    save(&mut storage, &file, 3).unwrap();
    assert_eq!(listed(&mut storage, &file), [1]);
}

#[test]
fn a_save_that_fails_leaves_no_entry_and_a_full_folder_never_fails_a_save() {
    let dir = tempfile::tempdir().unwrap();
    let file = StorageLocation::Path(dir.path().join("sea.ncraft"));
    {
        let mut storage = storage(dir.path(), LIMITS);
        save(&mut storage, &file, 1).unwrap();
        // The archive was planned, then the save was cancelled.
        let (cancel, metrics) = (TransferCancel::default(), StreamMetrics::default());
        let snapshot = Snapshot { project: project(2), assets: AssetStore::with_context(storage.asset_context().unwrap()), epoch: 1 };
        let plan = ArchivePlan::prepare(&snapshot, StorageCapability::StreamingV2, &cancel, &metrics).unwrap();
        cancel.cancel();
        assert!(storage.save_plan(&file, &plan, &cancel, &metrics).is_err());
        assert!(listed(&mut storage, &file).is_empty());
    }
    // Where the folder should be is a file, or the drive is as good as full.
    for limits in [EarlierLimits { free: u64::MAX, ..LIMITS }, EarlierLimits { project: 1, ..LIMITS }] {
        let mut storage = storage(dir.path(), limits);
        save(&mut storage, &file, 3).unwrap();
        assert!(listed(&mut storage, &file).is_empty());
    }
    let _ = std::fs::remove_dir_all(dir.path().join("earlier-saves"));
    std::fs::write(dir.path().join("earlier-saves"), b"in the way").unwrap();
    let mut storage = storage(dir.path(), LIMITS);
    save(&mut storage, &file, 4).unwrap();
    assert!(listed(&mut storage, &file).is_empty());
}

#[test]
fn all_projects_together_stay_within_their_own_limit() {
    let dir = tempfile::tempdir().unwrap();
    let mut storage = storage(dir.path(), LIMITS);
    let files = ["one", "two"].map(|name| StorageLocation::Path(dir.path().join(format!("{name}.ncraft"))));
    for file in &files {
        save(&mut storage, file, 1).unwrap();
        save(&mut storage, file, 2).unwrap();
    }
    let bytes: u64 = files.iter().map(|file| storage.earlier_saves(file).unwrap()[0].bytes).sum();
    storage.keep_earlier_saves(dir.path().join("earlier-saves"), EarlierLimits { all: bytes, ..LIMITS });
    save(&mut storage, &files[1], 3).unwrap();
    assert_eq!(listed(&mut storage, &files[0]), [0u32; 0], "the oldest goes, whoever's it is");
    assert!(!listed(&mut storage, &files[1]).is_empty());
}

/// Someone saves in order to open the oldest save kept: that save must not be the one that makes room.
#[test]
fn one_that_is_held_survives_the_next_save_at_every_limit() {
    // Room for the first three by number, by the project's bytes, and by everybody's.
    let room = {
        let dir = tempfile::tempdir().unwrap();
        let mut storage = storage(dir.path(), LIMITS);
        let file = StorageLocation::Path(dir.path().join("sea.ncraft"));
        for cards in 1..=4 {
            save(&mut storage, &file, cards).unwrap();
        }
        storage.earlier_saves(&file).unwrap().iter().map(|save| save.bytes).sum()
    };
    for limits in [LIMITS, EarlierLimits { newest: 10, project: room, ..LIMITS }, EarlierLimits { newest: 10, all: room, ..LIMITS }] {
        let dir = tempfile::tempdir().unwrap();
        let mut storage = storage(dir.path(), limits);
        let file = StorageLocation::Path(dir.path().join("sea.ncraft"));
        for cards in 1..=4 {
            save(&mut storage, &file, cards).unwrap();
        }
        assert_eq!(listed(&mut storage, &file), [3, 2, 1], "{limits:?}");
        let oldest = storage.earlier_saves(&file).unwrap()[2].id.clone();
        assert_eq!(storage.hold_earlier_save(&file, "1-2-3").unwrap_err().kind, ErrorKind::NotFound);
        storage.hold_earlier_save(&file, &oldest).unwrap();
        save(&mut storage, &file, 5).unwrap();
        assert!(listed(&mut storage, &file).contains(&1), "{limits:?}");
        let (cancel, metrics) = (TransferCancel::default(), StreamMetrics::default());
        assert_eq!(storage.earlier_save(&file, &oldest, &cancel, &metrics).unwrap().project, project(1));
        // For one save only: after it, it is as old as it is. (By the project's bytes a small old one
        // may still fit beside a large new one.)
        save(&mut storage, &file, 6).unwrap();
        if limits.project != room {
            assert!(!listed(&mut storage, &file).contains(&1), "{limits:?}");
            assert_eq!(storage.earlier_save(&file, &oldest, &cancel, &metrics).unwrap_err().kind, ErrorKind::NotFound);
        }
    }
}

/// A project that can't be saved to its own file is saved to another on the way.
#[test]
fn one_that_is_held_is_found_after_a_save_to_another_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut storage = storage(dir.path(), LIMITS);
    let [file, other] = ["sea", "other"].map(|name| StorageLocation::Path(dir.path().join(format!("{name}.ncraft"))));
    save(&mut storage, &file, 1).unwrap();
    save(&mut storage, &file, 2).unwrap();
    let id = storage.earlier_saves(&file).unwrap()[0].id.clone();
    let (cancel, metrics) = (TransferCancel::default(), StreamMetrics::default());
    assert!(storage.earlier_save(&other, &id, &cancel, &metrics).is_err());
    storage.hold_earlier_save(&file, &id).unwrap();
    save(&mut storage, &other, 3).unwrap();
    assert_eq!(storage.earlier_save(&other, &id, &cancel, &metrics).unwrap().project, project(1));
}
