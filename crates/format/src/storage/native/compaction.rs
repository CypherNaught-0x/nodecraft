//! Packs private backing files while the session is quiet, so that an import, a save or an edit
//! rarely has to: see [`crate::asset_store`]'s packing.
use super::*;

/// Ticks of the recovery worker (250 ms each) without a change in the number of open files
/// before packing starts, so that a run of imports isn't raced.
const QUIET: u32 = 8;

pub(super) struct Compactor {
    context: AssetContext,
    cancel: TransferCancel,
    /// Whether the pass packed anything.
    running: Option<JoinHandle<bool>>,
    files: u64,
    quiet: u32,
    /// The last pass gained nothing at this many files, so another waits for a change.
    settled: bool,
}
impl Compactor {
    pub(super) fn new(context: AssetContext) -> Self {
        Self { context, cancel: TransferCancel::default(), running: None, files: 0, quiet: 0, settled: false }
    }
    pub(super) fn tick(&mut self) {
        if let Some(pass) = self.running.take() {
            if !pass.is_finished() {
                self.running = Some(pass);
                return;
            }
            self.settled = !pass.join().unwrap_or(false);
        }
        let Some(Ok(files)) = self.context.0.workspace.as_ref().map(|workspace| workspace.quota().backing_count()) else { return };
        if files != self.files {
            (self.files, self.quiet, self.settled) = (files, 0, false);
            return;
        }
        self.quiet = self.quiet.saturating_add(1);
        if files < crate::asset_store::COMPACT_BEFORE_OUTPUT || self.settled || self.quiet < QUIET {
            return;
        }
        let (context, cancel) = (self.context.clone(), self.cancel.clone());
        // Failing leaves every file as it was; the next change of their number tries again.
        self.running = thread::Builder::new()
            .name("nodecraft-compaction".into())
            .spawn(move || context.compact_aside(&cancel, &StreamMetrics::default()).unwrap_or(false))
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
}
