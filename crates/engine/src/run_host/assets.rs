//! A result's conversion, copy into private storage and sync run on a thread of their own, before
//! its job is reported as done; the pump, on the UI thread, only adopts receipts. The runtime's
//! threads are few and poll every other job, so none of them is held for a disk. Hosts without
//! private storage keep small results in memory, which costs the pump nothing worth moving.
use crate::{Session, generate, jobs::CompletionDelivery};
use nodecraft_exec::{
    driver::{Runtime, aside},
    scheduler::JobId,
};
use nodecraft_format::{AssetStore, asset_source::TransferCancel};
#[cfg(not(target_arch = "wasm32"))]
use nodecraft_format::{
    SealedAsset,
    asset_source::{AssetRange, MemorySource, StreamMetrics},
};
use nodecraft_nodes::GenerateOutput;
use nodecraft_providers::{Completed, Output};
use nodecraft_types::{Blake3, Error, Value};
#[cfg(not(target_arch = "wasm32"))]
use std::collections::BTreeSet;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    task::Poll,
};
#[cfg(test)]
pub(super) type Hook = Arc<dyn Fn() + Send + Sync>;
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
struct Input {
    store: Arc<AssetStore>,
    routes: Vec<GenerateOutput>,
    cancel: TransferCancel,
    #[cfg(test)]
    hook: Option<Hook>,
}
pub(super) struct Prepared {
    made: generate::Produced,
    #[cfg(not(target_arch = "wasm32"))]
    sealed: Vec<SealedAsset>,
}
impl Prepared {
    pub(super) fn outputs(&self) -> &[(String, Value)] {
        &self.made.outputs
    }
    pub(super) fn take_outputs(&mut self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.made.outputs)
    }
    pub(super) fn adopt(self, keeper: &mut impl Keeper) -> Result<Vec<(String, Value)>, String> {
        #[cfg(not(target_arch = "wasm32"))]
        for sealed in self.sealed {
            keeper.adopt_sealed(sealed).map_err(|error| error.message)?;
        }
        for (hash, bytes) in self.made.assets {
            import_small(keeper, hash, bytes)?;
        }
        Ok(self.made.outputs)
    }
}
/// What takes in the media of a result: the open project, or the run that made it.
pub(super) trait Keeper {
    #[cfg(not(target_arch = "wasm32"))]
    fn adopt_sealed(&mut self, sealed: SealedAsset) -> Result<Blake3, Error>;
    fn import(&mut self, bytes: &[u8]) -> Result<Blake3, Error>;
}
impl Keeper for Session {
    #[cfg(not(target_arch = "wasm32"))]
    fn adopt_sealed(&mut self, sealed: SealedAsset) -> Result<Blake3, Error> {
        self.adopt_sealed_asset(sealed)
    }
    fn import(&mut self, bytes: &[u8]) -> Result<Blake3, Error> {
        self.import_asset(bytes)
    }
}
impl Keeper for AssetStore {
    #[cfg(not(target_arch = "wasm32"))]
    fn adopt_sealed(&mut self, sealed: SealedAsset) -> Result<Blake3, Error> {
        Self::adopt_sealed(self, sealed)
    }
    fn import(&mut self, bytes: &[u8]) -> Result<Blake3, Error> {
        self.insert(bytes)
    }
}
/// A mailbox that keeps what model jobs delivered.
pub(super) trait Deliveries: Send + 'static {
    fn deliveries(&mut self) -> &mut BTreeMap<JobId, Delivery>;
}
/// Prepares what `job` delivered to `mailbox`, if that is worth it, before the job is reported as
/// done. The thread leaves its answer in the mailbox itself, whatever became of the caller.
pub(super) async fn prepare_delivery<M: Deliveries>(mailbox: Arc<Mutex<M>>, job: JobId, worker: Worker) {
    let work = super::lock(&mailbox).deliveries().get(&job).filter(|delivery| delivery.preparing).map(|delivery| delivery.completion.completed.clone());
    let Some(completed) = work else { return };
    let answers = Arc::clone(&mailbox);
    let answered = aside(move || {
        let prepared = worker.prepare(job, &completed);
        if let Some(delivery) = super::lock(&answers).deliveries().get_mut(&job) {
            delivery.prepared = Some(prepared);
            delivery.preparing = false;
        }
    });
    if answered.await.is_none()
        && let Some(delivery) = super::lock(&mailbox).deliveries().get_mut(&job)
    {
        // Without a thread the pump still takes in a small result; a large one is held.
        delivery.preparing = false;
    }
}
fn large(completed: &Completed) -> bool {
    completed.outputs.iter().any(|output| matches!(output,Output::Bytes{bytes,..} if bytes.len()>nodecraft_format::MAX_ASSET_BYTES))
}
/// Whether `completed` is prepared in a worker for a project keeping its media in `store`: any
/// media where it goes to disk, and what is too large to keep in memory everywhere.
fn worth_a_worker(completed: &Completed, store: &AssetStore) -> bool {
    large(completed) || (store.context().supports_large_assets() && completed.outputs.iter().any(|output| matches!(output, Output::Bytes { .. })))
}
#[cfg(not(target_arch = "wasm32"))]
fn prepare(input: &Input, completed: &Completed) -> Result<Prepared, String> {
    // A small one can still be kept without its copy: cancelling doesn't lose it.
    let check = || if large(completed) { input.cancel.check().map_err(|error| error.message) } else { Ok(()) };
    check()?;
    if !input.store.context().supports_large_assets() {
        return Err("large generated images need streaming asset storage on this host".into());
    }
    #[cfg(test)]
    if let Some(hook) = &input.hook {
        hook();
    }
    check()?;
    // Includes aggregate admission and hashing; no large conversion runs on the frame.
    let mut made = generate::produced(&input.routes, completed).map_err(|error| error.message)?;
    let mut sealed = Vec::new();
    let mut small = Vec::new();
    for (hash, bytes) in std::mem::take(&mut made.assets) {
        match seal(&input.store, hash, Arc::clone(&bytes), &input.cancel) {
            Ok(receipt) => sealed.push(receipt),
            // The pump takes a small one in itself, which works, or says why not, as it did.
            Err(_) if bytes.len() <= nodecraft_format::MAX_ASSET_BYTES => small.push((hash, bytes)),
            Err(reason) => return Err(reason),
        }
    }
    made.assets = small;
    Ok(Prepared { made, sealed })
}
/// Copies `bytes`, which hash to `hash`, into `store`'s private storage: slow, for a worker.
#[cfg(not(target_arch = "wasm32"))]
fn seal(store: &AssetStore, hash: Blake3, bytes: Arc<[u8]>, cancel: &TransferCancel) -> Result<SealedAsset, String> {
    let length = u64::try_from(bytes.len()).map_err(|_| "generated asset extent is out of range")?;
    let source = AssetRange::new(Arc::new(MemorySource::new(bytes)), 0, length).map_err(|error| error.message)?;
    let receipt = store.seal_aside(&source, cancel, &StreamMetrics::default()).map_err(|error| error.message)?;
    if receipt.hash() != hash {
        return Err("a generated asset changed while it was sealed".into());
    }
    Ok(receipt)
}
/// What a run's local jobs made (images and rendered videos), sealed by their own threads before
/// the pump learns they are done. Anything missing here the pump imports itself.
#[derive(Default)]
pub(super) struct LocalSeals {
    /// Hashes sealed already, held while sealing: a second job finishing meanwhile waits here,
    /// so its results are sealed too when it reports.
    #[cfg(not(target_arch = "wasm32"))]
    done: Mutex<BTreeSet<Blake3>>,
    #[cfg(not(target_arch = "wasm32"))]
    ready: Mutex<BTreeMap<Blake3, SealedAsset>>,
}
impl LocalSeals {
    /// Whether [`Self::seal`] has anything to do. Never waits: when another job's results are
    /// being sealed it may have.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn has_work(&self, actions: &crate::action_exec::LocalActions, store: &AssetStore) -> bool {
        if !store.context().supports_large_assets() {
            return false;
        }
        let staged = actions.staged();
        let videos = actions.staged_videos();
        let mut made = staged.hashes().copied().chain(videos.iter().map(|(hash, _)| *hash)).filter(|hash| !store.contains(hash));
        match self.done.try_lock() {
            Ok(done) => made.any(|hash| !done.contains(&hash)),
            Err(_) => made.next().is_some(),
        }
    }
    #[cfg(target_arch = "wasm32")]
    pub(super) fn has_work(&self, _: &crate::action_exec::LocalActions, _: &AssetStore) -> bool {
        false
    }
    /// Seals what `actions` staged and `store` doesn't hold. Blocks: see [`aside`].
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn seal(&self, actions: &crate::action_exec::LocalActions, store: &AssetStore) {
        if !store.context().supports_large_assets() {
            return;
        }
        let mut done = super::lock(&self.done);
        let staged = actions.staged();
        let images = staged.iter().map(|(hash, bytes)| (*hash, Arc::from(bytes)));
        for (hash, bytes) in images.chain(actions.staged_videos()) {
            if done.contains(&hash) || store.contains(&hash) {
                continue;
            }
            if let Ok(receipt) = seal(store, hash, bytes, &TransferCancel::default()) {
                done.insert(hash);
                super::lock(&self.ready).insert(hash, receipt);
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    pub(super) fn seal(&self, _: &crate::action_exec::LocalActions, _: &AssetStore) {}
    /// Adds the sealed asset `hash` to `keeper`; whether there was one that could be added.
    pub(super) fn adopt(&self, keeper: &mut impl Keeper, hash: &Blake3) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(sealed) = {
            let mut ready = super::lock(&self.ready);
            ready.remove(hash)
        } {
            return keeper.adopt_sealed(sealed).is_ok();
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (keeper, hash);
        false
    }
}
pub(super) fn ready(routes: &[GenerateOutput], completed: &Completed, prepared: Option<Result<Prepared, String>>) -> Result<Prepared, String> {
    match prepared {
        Some(result) => result,
        None if large(completed) => Err("large generated results need worker preparation".into()),
        None => Ok(Prepared {
            made: generate::produced(routes, completed).map_err(|error| error.message)?,
            #[cfg(not(target_arch = "wasm32"))]
            sealed: Vec::new(),
        }),
    }
}
fn import_small(keeper: &mut impl Keeper, expected: Blake3, bytes: Arc<[u8]>) -> Result<(), String> {
    if bytes.len() > nodecraft_format::MAX_ASSET_BYTES {
        return Err("large generated results need worker preparation".into());
    }
    if keeper.import(&bytes).map_err(|error| error.message)? != expected {
        return Err("a generated asset changed while it was imported".into());
    }
    Ok(())
}
pub(super) struct Delivery {
    pub completion: CompletionDelivery,
    pub prepared: Option<Result<Prepared, String>>,
    pub preparing: bool,
}
impl Delivery {
    /// Retains the paid original before its potentially slow preparation ([`prepare_delivery`]).
    pub(super) fn new(completion: CompletionDelivery, job: JobId, worker: &Worker) -> Self {
        let preparing = worker.takes(job, &completion.completed);
        Self { completion, preparing, prepared: None }
    }
}
/// The owner cancels on close/drop. Workers clone the map, never the owning scope.
#[derive(Default)]
pub(super) struct Scope {
    #[cfg(not(target_arch = "wasm32"))]
    inputs: Arc<Mutex<BTreeMap<JobId, Input>>>,
    #[cfg(not(target_arch = "wasm32"))]
    busy: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(test)]
    pub(super) hook: Option<Hook>,
}
#[derive(Clone)]
pub(super) struct Worker(
    #[cfg(not(target_arch = "wasm32"))] Arc<Mutex<BTreeMap<JobId, Input>>>,
    #[cfg(not(target_arch = "wasm32"))] Arc<std::sync::atomic::AtomicUsize>,
);
impl Scope {
    pub(super) fn worker(&self) -> Worker {
        Worker(
            #[cfg(not(target_arch = "wasm32"))]
            self.inputs.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            self.busy.clone(),
        )
    }
    pub(super) fn is_busy(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.busy.load(std::sync::atomic::Ordering::SeqCst) > 0
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }
    pub(super) fn register(&self, job: JobId, store: Arc<AssetStore>, routes: Vec<GenerateOutput>) {
        #[cfg(not(target_arch = "wasm32"))]
        super::lock(&self.inputs).insert(
            job,
            Input {
                store,
                routes,
                cancel: TransferCancel::default(),
                #[cfg(test)]
                hook: self.hook.clone(),
            },
        );
        #[cfg(target_arch = "wasm32")]
        let _ = (job, store, routes);
    }
    pub(super) fn forget(&self, job: JobId) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            super::lock(&self.inputs).remove(&job);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = job;
    }
    pub(super) fn cancel(&self, job: JobId) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(input) = super::lock(&self.inputs).get(&job) {
            input.cancel.cancel();
        }
        #[cfg(target_arch = "wasm32")]
        let _ = job;
    }
    pub(super) fn cancel_all(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        for input in super::lock(&self.inputs).values() {
            input.cancel.cancel();
        }
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        self.cancel_all();
    }
}
impl Worker {
    fn takes(&self, job: JobId, completed: &Completed) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(input) = super::lock(&self.0).get(&job) {
            return worth_a_worker(completed, &input.store);
        }
        let _ = job;
        large(completed)
    }
    pub(super) fn prepare(&self, job: JobId, completed: &Completed) -> Result<Prepared, String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _busy = Busy(self.1.clone());
            let input = super::lock(&self.0).get(&job).cloned().ok_or("generated result preparation input is missing")?;
            prepare(&input, completed)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (job, completed);
            Err("large generated images need native streaming asset storage".into())
        }
    }
}
#[cfg(not(target_arch = "wasm32"))]
struct Busy(Arc<std::sync::atomic::AtomicUsize>);
#[cfg(not(target_arch = "wasm32"))]
impl Drop for Busy {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}
struct Pending {
    #[cfg(not(target_arch = "wasm32"))]
    done: std::sync::mpsc::Receiver<Result<Prepared, String>>,
    cancel: TransferCancel,
}
/// Held actions stay pending while a worker owns their byte Arcs/context. Poll never waits.
#[derive(Default)]
pub(super) struct Actions {
    pending: BTreeMap<u64, Pending>,
    #[cfg(test)]
    pub(super) hook: Option<Hook>,
}
impl Actions {
    pub(super) fn is_busy(&self) -> bool {
        !self.pending.is_empty()
    }
    pub(super) fn poll(
        &mut self,
        id: u64,
        store: &AssetStore,
        routes: &[GenerateOutput],
        result: Arc<super::held::HeldResult>,
        runtime: &Arc<dyn Runtime>,
    ) -> Poll<Result<Prepared, String>> {
        if !worth_a_worker(&result.completed, store) {
            return Poll::Ready(ready(routes, &result.completed, None));
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (id, store, runtime);
            return Poll::Ready(Err("large generated images need native streaming asset storage".into()));
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(pending) = self.pending.get_mut(&id) {
                let outcome = match pending.done.try_recv() {
                    Err(std::sync::mpsc::TryRecvError::Empty) => return Poll::Pending,
                    Ok(outcome) => outcome,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("generated result preparation worker stopped".into()),
                };
                self.pending.remove(&id);
                return Poll::Ready(outcome);
            }
            if self.pending.len() >= super::MAX_HELD {
                return Poll::Ready(Err("too many generated results are being prepared".into()));
            }
            let input = Input {
                store: Arc::new(store.clone()),
                routes: routes.to_vec(),
                cancel: TransferCancel::default(),
                #[cfg(test)]
                hook: self.hook.clone(),
            };
            let cancel = input.cancel.clone();
            let (send, done) = std::sync::mpsc::sync_channel(1);
            runtime.spawn(Box::pin(async move {
                // Dropped unsent, as when its thread can't start, it reads as a stopped worker.
                if let Some(prepared) = aside(move || prepare(&input, &result.completed)).await {
                    let _ = send.send(prepared);
                }
            }));
            self.pending.insert(id, Pending { done, cancel });
            Poll::Pending
        }
    }
    pub(super) fn cancel(&mut self, id: u64) {
        if let Some(pending) = self.pending.remove(&id) {
            pending.cancel.cancel();
        }
    }
    pub(super) fn cancel_all(&mut self) {
        for (_, pending) in std::mem::take(&mut self.pending) {
            pending.cancel.cancel();
        }
    }
}
impl Drop for Actions {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
