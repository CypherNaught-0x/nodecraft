//! Packs private backing files while the session is quiet, so that an import, a save or an edit
//! rarely has to: see [`crate::asset_store`]'s packing.
use super::*;
use crate::asset_store::Compacted;

/// Ticks of the recovery worker (250 ms each) without a change in the number of open files
/// before packing starts, so that a run of imports isn't raced.
const QUIET: u32 = 8;

pub(super) struct Compactor {
    context: AssetContext,
    cancel: TransferCancel,
    running: Option<JoinHandle<Compacted>>,
    files: u64,
    quiet: u32,
    /// The last pass gained nothing at this many files, so another waits for a change: of their
    /// number, or of the free disk space when it was that.
    settled: Option<Compacted>,
}
impl Compactor {
    pub(super) fn new(context: AssetContext) -> Self {
        Self { context, cancel: TransferCancel::default(), running: None, files: 0, quiet: 0, settled: None }
    }
    pub(super) fn tick(&mut self) {
        if let Some(pass) = self.running.take() {
            if !pass.is_finished() {
                self.running = Some(pass);
                return;
            }
            self.settled = match pass.join() {
                Ok(Compacted::Packed) => None,
                Ok(other) => Some(other),
                Err(_) => Some(Compacted::Nothing),
            };
            self.quiet = 0;
        }
        let Some(workspace) = &self.context.0.workspace else { return };
        let Ok(files) = workspace.quota().backing_count() else { return };
        if files != self.files {
            (self.files, self.quiet, self.settled) = (files, 0, None);
            return;
        }
        self.quiet = self.quiet.saturating_add(1);
        if files < crate::asset_store::COMPACT_BEFORE_OUTPUT || self.quiet < QUIET {
            return;
        }
        match self.settled {
            None | Some(Compacted::Packed) => {}
            Some(Compacted::Nothing) => return,
            Some(Compacted::NoSpace(needed)) => {
                self.quiet = 0;
                if workspace.free_space().is_some_and(|free| free < needed) {
                    return;
                }
            }
        }
        let (context, cancel) = (self.context.clone(), self.cancel.clone());
        // Failing leaves every file as it was; the next change of their number tries again.
        self.running = thread::Builder::new()
            .name("nodecraft-compaction".into())
            .spawn(move || context.compact_aside(&cancel, &StreamMetrics::default()).unwrap_or(Compacted::Nothing))
            .ok();
    }
}
impl Drop for Compactor {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(pass) = self.running.take() {
            let _ = pass.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AssetStore, asset_source::AssetRange};

    fn import(store: &mut AssetStore, value: u32, bytes: usize) -> Blake3 {
        let mut body = vec![0u8; bytes];
        body[..4].copy_from_slice(&value.to_le_bytes());
        let source = AssetRange::new(Arc::new(crate::asset_source::MemorySource::new(Arc::from(body))), 0, bytes as u64).unwrap();
        store.import_stream(&source, &TransferCancel::default(), &StreamMetrics::default()).unwrap()
    }
    #[test]
    fn a_quiet_session_with_many_files_is_packed_without_holding_up_an_import_or_an_edit() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = crate::NativeAssetWorkspace::new(dir.path(), crate::disk_quota::DiskQuota::default()).unwrap();
        let context = AssetContext::native(workspace.clone());
        let mut store = AssetStore::with_context(context.clone());
        let hashes: Vec<_> = (0..26).map(|value| import(&mut store, value, 4096)).collect();
        let mut compactor = Compactor::new(context.clone());
        // A long copy and a transfer hold both gates throughout.
        let gate = context.operation().unwrap();
        let stage = workspace.quota().stage_operation().unwrap();
        for _ in 0..QUIET {
            compactor.tick();
            assert!(compactor.running.is_none(), "the session isn't quiet yet");
        }
        compactor.tick();
        while !compactor.running.as_ref().unwrap().is_finished() {
            thread::yield_now();
        }
        assert_eq!(workspace.quota().backing_count().unwrap(), 1);
        drop((gate, stage));
        for (value, hash) in hashes.iter().enumerate() {
            let read = store.verified_content(hash, &TransferCancel::default(), &StreamMetrics::default()).unwrap();
            assert_eq!(read.read_small(4096, &StreamMetrics::default()).unwrap()[..4], u32::try_from(value).unwrap().to_le_bytes());
        }
        // Few files: nothing more to do.
        for _ in 0..QUIET * 3 {
            compactor.tick();
        }
        assert!(compactor.running.is_none());
    }
    #[test]
    fn files_that_readers_hold_are_not_packed_again_and_again() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = crate::NativeAssetWorkspace::new(dir.path(), crate::disk_quota::DiskQuota::default()).unwrap();
        let context = AssetContext::native(workspace.clone());
        let mut store = AssetStore::with_context(context.clone());
        let hashes: Vec<_> = (0..26).map(|value| import(&mut store, value, 64)).collect();
        let lease = |hash| store.verified_content(hash, &TransferCancel::default(), &StreamMetrics::default()).unwrap();
        let leases: Vec<_> = hashes.iter().map(lease).collect();
        let mut compactor = Compactor::new(context);
        let mut passes = 0;
        for _ in 0..QUIET * 10 {
            compactor.tick();
            if let Some(pass) = &compactor.running {
                passes += 1;
                while !pass.is_finished() {
                    thread::yield_now();
                }
            }
        }
        assert_eq!(passes, 1);
        assert_eq!(workspace.quota().backing_count().unwrap(), 26);
        drop(leases);
    }
    /// A pack writes its copy before the files it replaces go: on a nearly full disk it would
    /// leave no room for the recovery journal, and the edit that finds that out breaks it.
    #[test]
    fn a_pack_the_disk_has_no_room_for_waits_until_it_has() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = crate::NativeAssetWorkspace::new(dir.path(), crate::disk_quota::DiskQuota::default()).unwrap();
        let context = AssetContext::native(workspace.clone());
        let mut store = AssetStore::with_context(context.clone());
        for value in 0..26 {
            import(&mut store, value, 4096);
        }
        let needed = (1 << 30) + 26 * 4096;
        assert_eq!(
            {
                workspace.set_free_space(Some(needed - 1));
                context.compact_aside(&TransferCancel::default(), &StreamMetrics::default()).unwrap()
            },
            Compacted::NoSpace(needed)
        );
        let mut compactor = Compactor::new(context);
        let mut passes = 0;
        let mut ticks = |compactor: &mut Compactor, count: u32| {
            for _ in 0..count {
                compactor.tick();
                if let Some(pass) = &compactor.running {
                    passes += 1;
                    while !pass.is_finished() {
                        thread::yield_now();
                    }
                }
            }
            passes
        };
        assert_eq!(ticks(&mut compactor, QUIET * 10), 1, "it asks for the free space, not for the files again");
        assert_eq!(workspace.quota().backing_count().unwrap(), 26);
        // Another file is another look, and nothing more; imports themselves go on.
        import(&mut store, 26, 4096);
        assert_eq!(ticks(&mut compactor, QUIET * 10), 2);
        assert_eq!(workspace.quota().backing_count().unwrap(), 27);
        workspace.set_free_space(Some(needed + 4096));
        ticks(&mut compactor, QUIET * 3);
        assert_eq!(workspace.quota().backing_count().unwrap(), 1);
    }
    /// With 30 files open and no room for a pack and its reserve, a result takes another file. The
    /// last one is kept for a pack, which may then use the reserve; without room even so, the
    /// result is refused for the disk space it needs, and goes in once that is there.
    #[test]
    fn a_result_is_sealed_on_a_disk_with_no_room_for_a_pack() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = crate::NativeAssetWorkspace::new(dir.path(), crate::disk_quota::DiskQuota::default()).unwrap();
        let mut store = AssetStore::with_context(AssetContext::native(workspace.clone()));
        for value in 0..30 {
            import(&mut store, value, 64);
        }
        workspace.set_free_space(Some(0));
        let mut late = |bytes: [u8; 4]| {
            let source = AssetRange::new(Arc::new(crate::asset_source::MemorySource::new(Arc::from(bytes))), 0, 4).unwrap();
            let sealed = store.seal_aside(&source, &TransferCancel::default(), &StreamMetrics::default())?;
            store.adopt_sealed(sealed)?;
            Ok::<_, nodecraft_types::Error>(workspace.quota().backing_count().unwrap())
        };
        assert_eq!(late(*b"late").unwrap(), 31);
        let refused = late(*b"last").unwrap_err();
        assert!(refused.kind == nodecraft_types::ErrorKind::Busy && refused.message.contains("free disk space"), "{refused:?}");
        assert_eq!(workspace.quota().backing_count().unwrap(), 31, "the last file is still there for a pack");
        // Far less than the reserve, but the copy fits.
        workspace.set_free_space(Some(1 << 20));
        assert!(late(*b"last").unwrap() < 16);
    }
}
