use super::*;
use crate::{NativeAssetWorkspace, disk_quota::DiskQuota};

fn setup() -> (tempfile::TempDir, NativeAssetWorkspace, AssetStore) {
    let dir = tempfile::tempdir().unwrap();
    let workspace = NativeAssetWorkspace::new(dir.path(), DiskQuota::default()).unwrap();
    let store = AssetStore::with_context(AssetContext::native(workspace.clone()));
    (dir, workspace, store)
}
fn import(store: &mut AssetStore, value: u32, bytes: usize) -> Blake3 {
    let mut body = vec![7u8; bytes];
    body[..4].copy_from_slice(&value.to_le_bytes());
    let source = AssetRange::new(Arc::new(MemorySource::new(Arc::from(body))), 0, bytes as u64).unwrap();
    store.import_stream(&source, &TransferCancel::default(), &StreamMetrics::default()).unwrap()
}
fn group(bytes: u64, reclaimable: bool) -> Group<()> {
    Group { bytes, reclaimable, items: Vec::new() }
}
fn sizes(chosen: Vec<Group<()>>) -> Vec<u64> {
    chosen.into_iter().map(|group| group.bytes).collect()
}

#[test]
fn a_large_pack_is_left_alone_until_what_joins_it_is_as_large() {
    let small = |n: usize| std::iter::repeat_with(|| group(1, true)).take(n);
    assert_eq!(sizes(choose(24, small(23).chain([group(1000, true)]).collect())), vec![1; 23]);
    assert_eq!(sizes(choose(24, small(23).chain([group(40, true)]).collect())).len(), 24);
    // Unless the count has to come down.
    assert_eq!(sizes(choose(24, (1..=24).map(|n| group(4 << (2 * n), true)).collect())), (1..=9).map(|n| 4 << (2 * n)).collect::<Vec<u64>>());
    // A file in use stays open, so it doesn't bring the count down.
    assert_eq!(choose(24, (1..=24).map(|n| group(4 << (2 * n), n > 3)).collect()).len(), 12);
    assert!(choose(24, small(1).collect()).len() < 2);
}
/// What packing writes over a session: a rewrite of everything at each pack would be some 60 MB.
#[test]
fn a_session_of_imports_rewrites_each_asset_a_few_times_only() {
    let (_dir, workspace, mut store) = setup();
    let metrics = StreamMetrics::default();
    let mut hashes = Vec::new();
    for value in 0..600u32 {
        let mut body = vec![7u8; 8192];
        body[..4].copy_from_slice(&value.to_le_bytes());
        let source = AssetRange::new(Arc::new(MemorySource::new(Arc::from(body))), 0, 8192).unwrap();
        hashes.push(store.import_stream(&source, &TransferCancel::default(), &metrics).unwrap());
        assert!(workspace.quota().backing_count().unwrap() <= 30);
    }
    let logical = 600 * 8192;
    let read = metrics.stats().source_bytes;
    // The import itself reads the source; a pack reads twice, to copy and to check.
    assert!(read < logical * 11, "{read} bytes read for {logical} imported");
    for (value, hash) in hashes.iter().enumerate() {
        let read = store.verified_content(hash, &TransferCancel::default(), &metrics).unwrap().read_small(8192, &metrics).unwrap();
        assert_eq!(read[..4], u32::try_from(value).unwrap().to_le_bytes());
    }
}
#[test]
fn a_pack_beside_a_session_keeps_what_changed_meanwhile_and_an_old_reader() {
    let (_dir, workspace, mut store) = setup();
    let hashes: Vec<_> = (0..25).map(|value| import(&mut store, value, 4096)).collect();
    let lease = store.verified_content(&hashes[3], &TransferCancel::default(), &StreamMetrics::default()).unwrap();
    let context = store.context().clone();
    let plan = Plan::of(choose(25, context.groups().unwrap())).unwrap().unwrap();
    let sealed = workspace.seal_pack_aside(&plan.ranges(), &TransferCancel::default(), &StreamMetrics::default()).unwrap();
    // Meanwhile one asset goes, and another is imported.
    store.retain(&hashes[1..].iter().copied().collect());
    let late = import(&mut store, 99, 4096);
    context.bind(plan, sealed, &TransferCancel::default(), &StreamMetrics::default()).unwrap();
    store.collect_garbage().unwrap();
    assert_eq!(context.retained_usage().unwrap().0, 25);
    // The pack, the late import and the file its reader holds.
    assert_eq!(workspace.quota().backing_count().unwrap(), 3);
    assert_eq!(lease.read_small(4096, &StreamMetrics::default()).unwrap()[..4], 3u32.to_le_bytes());
    drop(lease);
    assert_eq!(workspace.quota().backing_count().unwrap(), 2);
    for hash in hashes[1..].iter().chain([&late]) {
        store.verified_content(hash, &TransferCancel::default(), &StreamMetrics::default()).unwrap().read_small(4096, &StreamMetrics::default()).unwrap();
    }
}
/// What arrives by itself never waits for a save or an import, nor makes one wait.
#[test]
fn sealing_aside_works_while_a_save_and_an_import_hold_their_gates() {
    let (_dir, workspace, mut store) = setup();
    for value in 0..40 {
        let context = store.context().clone();
        let (operation, stage) = (context.operation().unwrap(), workspace.quota().stage_operation().unwrap());
        let mut body = vec![7u8; 4096];
        body[..4].copy_from_slice(&u32::to_le_bytes(value));
        let source = AssetRange::new(Arc::new(MemorySource::new(Arc::from(body))), 0, 4096).unwrap();
        let sealed = store.seal_aside(&source, &TransferCancel::default(), &StreamMetrics::default()).unwrap();
        drop((operation, stage));
        store.adopt_sealed(sealed).unwrap();
        assert!(workspace.quota().backing_count().unwrap() <= 30);
    }
    assert_eq!(store.len(), 40);
}
#[test]
fn a_stopped_or_failed_pack_beside_a_session_changes_nothing() {
    let (_dir, workspace, mut store) = setup();
    for value in 0..25 {
        import(&mut store, value, 4096);
    }
    let usage = workspace.quota().usage().unwrap();
    let cancel = TransferCancel::default();
    cancel.cancel();
    assert!(store.context().compact_aside(&cancel, &StreamMetrics::default()).is_err());
    workspace.fail_next_write_after(1).unwrap();
    assert!(store.context().compact_aside(&TransferCancel::default(), &StreamMetrics::default()).is_err());
    assert_eq!((workspace.quota().usage().unwrap(), workspace.quota().backing_count().unwrap()), (usage, 25));
    assert_eq!(store.context().compact_aside(&TransferCancel::default(), &StreamMetrics::default()).unwrap(), Compacted::Packed);
    assert_eq!(workspace.quota().backing_count().unwrap(), 1);
    assert_eq!(store.context().compact_aside(&TransferCancel::default(), &StreamMetrics::default()).unwrap(), Compacted::Nothing);
}
#[test]
fn content_at_hand_is_read_while_a_long_copy_holds_the_store() {
    let (_dir, _workspace, mut store) = setup();
    let png: Arc<[u8]> = Arc::from(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".as_slice());
    let source = AssetRange::new(Arc::new(MemorySource::new(png)), 0, 16).unwrap();
    let on_disk = store.import_stream(&source, &TransferCancel::default(), &StreamMetrics::default()).unwrap();
    let context = store.context().clone();
    let gate = context.operation().unwrap();
    let in_memory = store.insert(b"waits in memory").unwrap();
    for hash in [on_disk, in_memory] {
        store.verified_content(&hash, &TransferCancel::default(), &StreamMetrics::default()).unwrap();
        let asset = AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: Default::default() };
        // The checks an edit makes come with it: an image isn't text.
        assert_eq!(store.open_verified(&asset, &TransferCancel::default(), &StreamMetrics::default()).is_ok(), hash == in_memory);
    }
    drop(gate);
}
/// Runs `work`, which a pack in progress mustn't hold up, and cancels it if it waits all the same.
fn without_waiting<T>(work: impl FnOnce(&TransferCancel) -> Result<T, Error>) -> Result<T, Error> {
    let cancel = TransferCancel::default();
    let (done, waiting) = std::sync::mpsc::channel::<()>();
    let watched = &cancel;
    std::thread::scope(|scope| {
        scope.spawn(move || {
            if waiting.recv_timeout(std::time::Duration::from_secs(5)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                watched.cancel();
            }
        });
        let result = work(&cancel);
        drop(done);
        result
    })
}
#[test]
fn a_result_waits_for_a_running_pack_only_when_there_is_no_room_for_its_file() {
    let (_dir, workspace, mut store) = setup();
    for value in 0..24 {
        import(&mut store, value, 4096);
    }
    let context = store.context().clone();
    let packing = context.0.packing.lock().unwrap();
    let source = |value: u32| AssetRange::new(Arc::new(MemorySource::new(Arc::from(value.to_le_bytes()))), 0, 4).unwrap();
    while workspace.quota().backing_count().unwrap() < COMPACT_BEFORE_IMPORT {
        let next = source(1000 + store.len() as u32);
        let sealed = without_waiting(|cancel| store.seal_aside(&next, cancel, &StreamMetrics::default())).unwrap();
        store.adopt_sealed(sealed).unwrap();
    }
    assert_eq!(store.len(), 30);
    // Now it has to wait, and stops waiting when it is cancelled; so does the one behind it.
    let cancel = TransferCancel::default();
    std::thread::scope(|scope| {
        let waiting: Vec<_> = (0..2)
            .map(|n| {
                scope.spawn({
                    let (store, cancel, next) = (&store, &cancel, source(n));
                    move || store.seal_aside(&next, cancel, &StreamMetrics::default())
                })
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(waiting.iter().all(|waiting| !waiting.is_finished()));
        cancel.cancel();
        for waiting in waiting {
            assert!(waiting.join().unwrap().is_err());
        }
    });
    drop(packing);
    let sealed = store.seal_aside(&source(5000), &TransferCancel::default(), &StreamMetrics::default()).unwrap();
    store.adopt_sealed(sealed).unwrap();
    assert!(workspace.quota().backing_count().unwrap() < 24, "it packed first");
}
/// A save asks for its space while an import packs. The pack finds every file free to go: had it
/// taken the estimate's list for readers, the import would have been refused as busy.
#[test]
fn a_pack_never_takes_a_space_estimate_for_a_reader() {
    let (_dir, _workspace, mut store) = setup();
    for value in 0..29 {
        import(&mut store, value, 64);
    }
    let context = store.context().clone();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let in_use = std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    context.pack_estimate(&[]).unwrap();
                }
            });
        }
        let in_use = (0..10_000).map(|_| context.groups().unwrap().iter().filter(|group| !group.reclaimable).count()).max();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        in_use
    });
    assert_eq!(in_use, Some(0));
}
