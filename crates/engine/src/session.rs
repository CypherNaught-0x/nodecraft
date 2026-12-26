use std::{
    collections::VecDeque,
    io::Write,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

use nodecraft_format::{AssetStore, ProjectStorage, Snapshot, StorageLocation};
use nodecraft_graph::{Change, Changeset, Project, StagedChanges};
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId};
use serde_json::Value;

use crate::commands::{Context, Effect, Phase, Registry, Resources, Services, invalid, validate_input_json, validate_json};
use crate::version_cmds::Request;

/// One completed actual graph stage, with no document/error ownership.
struct StageObservation {
    start: u64,
    end: u64,
    refused: bool,
}
impl StageObservation {
    fn record(self, recorder: &mut crate::perf::Recorder) {
        let metric = if self.refused { crate::perf::Metric::GraphStageRefused } else { crate::perf::Metric::GraphStage };
        recorder.record_between(metric, self.start, self.end);
    }
}

/// Step ceiling, subject to the byte budget below. The UI regression proves a 200-node graph
/// built with 599 create/edit/move steps undoes to its original document (#65).
pub const MAX_HISTORY_STEPS: usize = 4096;
pub const MAX_HISTORY_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_EVENTS: usize = 256;

mod compaction;
mod document_extract;
mod imports;
mod run_media;
mod starters;
mod versions;
pub use imports::PreparedImports;
mod file_lifecycle;
pub(crate) mod project_identity;
mod remote;
pub use file_lifecycle::DocumentLineage;

/// Notification log entry. Each consumer keeps its own revision cursor and reads the current
/// document after a notification. A lagging consumer receives a resync error, not partial history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocChanged {
    pub revision: u64,
    pub command: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MoveKey {
    canvas: CanvasId,
    node: NodeId,
    gesture: String,
}

/// The state of a document no save holds: an undo step's, after another peer's edit.
const NEVER_SAVED: u64 = u64::MAX;

struct Entry {
    inverse: Changeset,
    bytes: usize,
    state: u64,
    /// A peer's edit came after this step, so it may no longer fit the document (#701).
    shared: bool,
}

#[derive(Default)]
struct History {
    entries: VecDeque<Entry>,
    bytes: usize,
}

impl History {
    fn push(&mut self, entry: Entry) {
        self.bytes = self.bytes.saturating_add(entry.bytes);
        self.entries.push_back(entry);
        while self.entries.len() > MAX_HISTORY_STEPS || self.bytes > MAX_HISTORY_BYTES {
            if let Some(old) = self.entries.pop_front() {
                self.bytes = self.bytes.saturating_sub(old.bytes);
            } else {
                break;
            }
        }
    }
    fn pop(&mut self) {
        if let Some(old) = self.entries.pop_back() {
            self.bytes = self.bytes.saturating_sub(old.bytes);
        }
    }
    /// How many steps, from the oldest, have to go so that none is left naming media outside
    /// `used`.
    fn keeping_other_than(&self, used: &std::collections::BTreeSet<nodecraft_types::Blake3>) -> Result<usize, Error> {
        let mut drop = 0;
        for (index, entry) in self.entries.iter().enumerate() {
            if !nodecraft_format::assets_in_changes(&entry.inverse)?.is_subset(used) {
                drop = index.saturating_add(1);
            }
        }
        Ok(drop)
    }
    fn drop_oldest(&mut self, steps: usize) {
        for _ in 0..steps {
            let Some(old) = self.entries.pop_front() else { return };
            self.bytes = self.bytes.saturating_sub(old.bytes);
        }
    }
}

enum Direction {
    Edit,
    Undo,
    Redo,
    /// A derived result (#88): replaces the top undo entry with one that also undoes it.
    Amend,
    /// Another peer's edit, taken in from a shared document (#119): nobody's undo step here.
    Remote,
}
struct Prepared {
    document: Project,
    inverse: Entry,
    direction: Direction,
    gesture: Option<MoveKey>,
    result: Value,
    admission: Option<PersistentAdmission>,
    source: SourceStamp,
    state: u64,
    next_execution_generation: u64,
    assets: AssetStore,
    next_identity: Arc<()>,
}
/// Borrowed authority for ordinary staging or Cut's private prospective document.
struct PreparationSource<'a> {
    /// A change from the shared document, which the relay checked: this session's role doesn't
    /// apply to it.
    remote: bool,
    document: &'a Project,
    revision: u64,
    state: u64,
    execution: &'a crate::execution_identity::ExecutionSource,
    assets: &'a AssetStore,
    identity: &'a Arc<()>,
}
struct SourceStamp {
    identity: Arc<()>,
    revision: u64,
}
impl SourceStamp {
    fn matches(&self, session: &Session) -> bool {
        self.revision == session.revision && Arc::ptr_eq(&self.identity, &session.admission_identity)
    }
}
/// Only Session::prepare can construct this private document-admission capability.
/// The owning Prepared bundle pairs it with the exact graph-staged prospective document.
pub(crate) struct PersistentAdmission {
    replay: nodecraft_format::journal::AdmittedReplay,
}
impl PersistentAdmission {
    pub(crate) fn into_replay(self) -> nodecraft_format::journal::AdmittedReplay {
        self.replay
    }
}

/// A background save's session-side completion: the assets it retains and its execution step.
struct PendingSave {
    roots: std::collections::BTreeSet<nodecraft_types::Blake3>,
    next: u64,
}
/// A background open's session-side completion: the revision and authority it publishes.
struct PendingOpen {
    revision: u64,
    next: u64,
    identity: Arc<()>,
}
enum PendingFile {
    Save(PendingSave),
    Open(PendingOpen),
    /// Recovered work being restored (#367); it replaces the document as an open does.
    Recover(PendingOpen),
    /// A copy of a kept state being opened by the named command; it replaces the document too.
    Copy(PendingOpen, &'static str),
}
impl PendingFile {
    /// Why a change is refused while this runs, when it replaces the document: the change would
    /// be lost or land on the wrong project.
    fn replacing(&self) -> Option<Error> {
        match self {
            Self::Save(_) => None,
            Self::Open(_) | Self::Copy(..) => Some(opening()),
            Self::Recover(_) => Some(Error::new(ErrorKind::Busy, "recovered work is still being restored; wait for it, or cancel it with file.cancel")),
        }
    }
}
fn opening() -> Error {
    Error::new(ErrorKind::Busy, "a project is still opening; wait for it, or cancel it with file.cancel")
}
/// Why a change is refused while the host holds the session for storage (#1053).
const KEEPING_ASIDE: &str = "NodeCraft is still keeping the last session's unsaved work safe; try again once it finishes, which the window shows";
/// Why a change is refused while the host asks what to do with recovered work.
const ASKING_ABOUT_RECOVERY: &str =
    "NodeCraft's window is asking whether to recover unsaved work, so nothing was done; answer that question in the window, then try again";

/// Refusal for a change that would wait for a background save, from a caller that must not
/// block (#367): the control channel, MCP and the agent dispatch on the UI thread.
fn still_saving() -> Error {
    Error::new(ErrorKind::Busy, "the project is still being saved; try again when the save finishes, or cancel it with file.cancel")
}

/// Owns the document and is its only command mutation path. Read access is immutable.
/// The panic guard stages edits before publication; native unwinding preserves the live state.
/// Abort-only targets (including the default wasm target) still rely on fallible validation.
pub struct Session {
    view_identity: std::sync::Arc<()>,
    file_lifecycle: file_lifecycle::FileLifecycle,
    routing: crate::provider_routing::RoutingAuthority,
    document: Project,
    registry: Registry,
    /// Shared with live recompute, which runs on the kinds it was planned with.
    kinds: Arc<nodecraft_nodes::Registry>,
    /// The granted plugins' actions (#173); their kinds are in `kinds`.
    plugins: Arc<crate::plugin_runtime::PluginSnapshot>,
    pub(crate) resources: Resources,
    services: Services,
    undo: History,
    redo: History,
    gesture: Option<MoveKey>,
    revision: u64,
    events: VecDeque<DocChanged>,
    state: u64,
    assets: AssetStore,
    persistence: Option<crate::persistence::Persistence>,
    save_runner: Option<Arc<dyn crate::save_runner::SaveRunner>>,
    exports: crate::export_job::Exports,
    /// A background save, open or recovery still running: what to finish once it has.
    pending: Option<PendingFile>,
    /// Media outside the document and its history was kept for a run that was going.
    run_media: bool,
    /// Set for the length of [`Self::dispatch_without_waiting`]: a change refuses rather than
    /// waits for a background save.
    never_wait: bool,
    /// Set by the host while it makes storage safe to take over (#1053): every change is
    /// refused as `Busy` until [`Self::attach_storage`] or the host lifts it.
    storage_hold: bool,
    /// Set by the host while it asks what to do with recovered work: the answer may replace this
    /// document, so nothing may change it, or run from it, meanwhile.
    recovery_hold: bool,
    /// The revision the current document was adopted at ([`Self::untouched`]); none for an opened
    /// copy, which is unsaved work from the start.
    adopted_revision: Option<u64>,
    /// The outcome of a background save that an edit waited for, until the host polls it.
    settled: Option<Result<Value, Error>>,
    status_revision: u64,
    admission_identity: Arc<()>,
    #[cfg(test)]
    replay_limit: usize,
    execution: crate::execution_identity::ExecutionSource,
    perf: crate::perf::Recorder,
    /// What this session may change: everything, unless it joined through a share link (#121).
    access: crate::access::Access,
}

impl Session {
    pub fn new(document: Project) -> Result<Self, Error> {
        Self::with_registry(document, Registry::builtins()?)
    }

    pub fn with_registry(document: Project, registry: Registry) -> Result<Self, Error> {
        let (kinds, generation) = crate::generation_catalog::default_registry()?;
        let mut session = Self::with_registries(document, registry, kinds)?;
        generation.install(&mut session);
        Ok(session)
    }

    pub fn with_registries(document: Project, registry: Registry, kinds: nodecraft_nodes::Registry) -> Result<Self, Error> {
        document.validate()?;
        let execution = crate::execution_identity::ExecutionSource::new()?;
        Ok(Self::from_validated(document, registry, kinds, execution))
    }
    fn from_validated(document: Project, registry: Registry, kinds: nodecraft_nodes::Registry, execution: crate::execution_identity::ExecutionSource) -> Self {
        Self::from_validated_identity(document, registry, kinds, execution, Arc::new(()))
    }
    fn from_validated_identity(
        document: Project,
        registry: Registry,
        kinds: nodecraft_nodes::Registry,
        execution: crate::execution_identity::ExecutionSource,
        identity: Arc<()>,
    ) -> Self {
        Self {
            view_identity: std::sync::Arc::new(()),
            file_lifecycle: file_lifecycle::FileLifecycle::new(),
            document,
            registry,
            kinds: Arc::new(kinds),
            plugins: Arc::default(),
            resources: Resources::default(),
            routing: Default::default(),
            services: Services::default(),
            undo: History::default(),
            redo: History::default(),
            gesture: None,
            revision: 0,
            events: VecDeque::new(),
            state: 0,
            assets: AssetStore::default(),
            persistence: None,
            save_runner: None,
            exports: Default::default(),
            pending: None,
            run_media: false,
            never_wait: false,
            storage_hold: false,
            recovery_hold: false,
            adopted_revision: Some(0),
            settled: None,
            status_revision: 0,
            admission_identity: identity,
            #[cfg(test)]
            replay_limit: MAX_HISTORY_BYTES,
            execution,
            perf: crate::perf::Recorder::default(),
            access: crate::access::Access::owner(),
        }
    }

    /// The performance recorder (#151): off until `perf.start`; the host gives it a clock.
    pub fn perf(&self) -> &crate::perf::Recorder {
        &self.perf
    }
    pub fn perf_mut(&mut self) -> &mut crate::perf::Recorder {
        &mut self.perf
    }

    /// Non-persistent host identity; retained tokens prevent address reuse across Session replacement.
    pub fn view_identity(&self) -> std::sync::Arc<()> {
        std::sync::Arc::clone(&self.view_identity)
    }

    pub fn document(&self) -> &Project {
        &self.document
    }
    pub fn registry(&self) -> &Registry {
        &self.registry
    }
    pub fn kinds(&self) -> &nodecraft_nodes::Registry {
        &self.kinds
    }
    /// The node kinds, to plan or run with off the session.
    pub fn kinds_shared(&self) -> Arc<nodecraft_nodes::Registry> {
        Arc::clone(&self.kinds)
    }
    /// The granted plugins' actions runs execute (#173).
    pub fn plugins(&self) -> &Arc<crate::plugin_runtime::PluginSnapshot> {
        &self.plugins
    }
    /// Publishes what the plugin store may run now (#173): its actions' node kinds replace the
    /// plugin kinds, its providers' models replace the plugin models in the generation catalog
    /// (#174), and actions and providers whose grant is gone are flagged revoked, so their
    /// running jobs stop and their results are dropped. Changes no document.
    pub fn set_plugins(&mut self, next: crate::plugin_runtime::PluginSnapshot) -> Result<(), Error> {
        if self.plugins.same(&next) {
            return Ok(());
        }
        let next = self.plugins.succeed(next);
        match self.publish_plugins(&next) {
            Ok(()) => {
                self.plugins = Arc::new(next);
                Ok(())
            }
            Err(error) => {
                // Cards and actions must agree: if the cards can't be published, nothing runs
                // until the next snapshot, which is tried afresh since it differs from none.
                let none = next.succeed(crate::plugin_runtime::PluginSnapshot::default());
                self.publish_plugins(&none)?;
                self.plugins = Arc::new(none);
                Err(error)
            }
        }
    }
    /// Installs the node kinds and catalog models of `plugins`, or nothing when either fails.
    fn publish_plugins(&mut self, plugins: &crate::plugin_runtime::PluginSnapshot) -> Result<(), Error> {
        let prefix = nodecraft_plugin::id::PLUGIN_PREFIX;
        let changed = !self.plugins.same_providers(plugins);
        let catalog = match self.resources.get::<crate::generation_catalog::GenerationCatalog>() {
            // A session built on its own registry has no catalog to publish models in.
            None => None,
            Some(_) if !changed => None,
            Some(_) => Some(crate::generation_catalog::GenerationCatalog::current(&self.resources)?.with_plugin_models(plugins.packages())?),
        };
        let kinds = match &catalog {
            Some(catalog) => catalog.rebind(&self.kinds)?,
            None => (*self.kinds).clone(),
        };
        let kinds = kinds.with_replaced(prefix, plugins.kinds())?;
        if let Some(catalog) = catalog {
            catalog.install(self);
        }
        self.kinds = Arc::new(kinds);
        Ok(())
    }
    /// Publishes the models a server lists ([`crate::model_catalogs`]) in place of the listed ones, as
    /// many as the catalog holds, and returns how many. Changes no document: cards keep their models.
    pub(crate) fn publish_listed_models(&mut self, models: Vec<nodecraft_catalog::ModelDescriptor>) -> Result<usize, Error> {
        let (catalog, kept) = crate::generation_catalog::GenerationCatalog::current(&self.resources)?.with_listed_models(models)?;
        let kinds = catalog.rebind(&self.kinds)?;
        catalog.install(self);
        self.kinds = Arc::new(kinds);
        Ok(kept)
    }
    #[cfg(test)]
    pub(crate) fn exhaust_execution_generation(&mut self) {
        self.execution.exhaust();
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// What this session may change (#121).
    pub fn access(&self) -> &crate::access::Access {
        &self.access
    }
    /// Sets what this session may change, as the share it joined through says. Edits already
    /// made stay; undoing one is checked as any edit is.
    pub fn set_access(&mut self, access: crate::access::Access) {
        if self.access != access {
            self.access = access;
            self.status_revision = self.status_revision.saturating_add(1);
        }
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.entries.is_empty()
    }
    /// The private canvases the next `edit.undo` (or `edit.redo`, if `redo`) would share: a host
    /// asks the person first while the project is shared live ([`crate::private_cmds::MayShare`]).
    pub fn step_would_share(&self, redo: bool) -> Vec<CanvasId> {
        let entries = if redo { &self.redo.entries } else { &self.undo.entries };
        entries.back().map(|entry| crate::private_cmds::would_share(&self.document, &entry.inverse)).unwrap_or_default()
    }
    /// Whether the next `edit.undo` puts canvas `id` back, or takes it away again: a notice that
    /// offers Undo for one of those must not take back something else.
    pub fn undoes_canvas(&self, id: CanvasId) -> bool {
        self.undo.entries.back().is_some_and(|entry| {
            entry.inverse.changes.iter().any(|change| match change {
                nodecraft_graph::Change::AddCanvas { canvas } => canvas.id() == id,
                nodecraft_graph::Change::RemoveCanvas { id: gone } => *gone == id,
                _ => false,
            })
        })
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.entries.is_empty()
    }

    /// Install endpoint authority atomically. Generic resources cannot change this nonce.
    pub fn set_provider_routing(&mut self, routing: crate::provider_routing::ProviderRouting) -> Result<(), Error> {
        let nonce = crate::execution_identity::nonce()?;
        self.routing = crate::provider_routing::RoutingAuthority { routing, nonce: Some(nonce) };
        Ok(())
    }

    /// The provider chosen for each card, as far as they are set up.
    pub(crate) fn provider_targets(&self) -> &nodecraft_types::TargetSelection {
        self.routing.routing.targets()
    }

    /// Changes whenever a routing is installed.
    pub fn provider_routing_stamp(&self) -> crate::provider_routing::RoutingStamp {
        self.routing.stamp()
    }

    /// Borrow the current paired generation definitions. UI draft stamps must retain
    /// generation_catalog_stamp in addition to Session identity and document revision.
    pub fn generation_catalog(&self) -> Result<&crate::generation_catalog::GenerationCatalog, Error> {
        crate::generation_catalog::GenerationCatalog::current(&self.resources)
    }
    pub fn generation_catalog_stamp(&self) -> Result<crate::generation_catalog::GenerationCatalogStamp, Error> {
        Ok(self.generation_catalog()?.stamp())
    }
    /// The run-time option lists the host has fetched (#529), so a view can offer a parameter's
    /// list as a picker (#676). `None` until a fetch installs some.
    pub fn option_lists(&self) -> Option<&nodecraft_types::OptionLists> {
        self.resources.get::<nodecraft_types::OptionLists>()
    }

    /// What runs have cost so far, as the host last published it; another `Arc` once that changed. For a
    /// view of the charges nobody has settled ([`UsageLog::unresolved_charges`](nodecraft_exec::cost::UsageLog::unresolved_charges)).
    pub fn usage_log(&self) -> Option<&Arc<nodecraft_exec::cost::UsageLog>> {
        self.resources.get::<crate::run_cmds::UsageSnapshot>().map(|usage| &usage.0)
    }

    /// A resource the host installed, for engine code outside a command.
    pub(crate) fn resource<T: std::any::Any>(&self) -> Option<&T> {
        self.resources.get::<T>()
    }

    /// Replace a host-owned capability without discarding other injected resources.
    /// A host may scope a live view snapshot to one enabled/dispatch call and restore it after.
    pub fn swap_resource<T: std::any::Any>(&mut self, value: Option<T>) -> Option<T> {
        self.resources.swap(value)
    }
    /// Add a host callback without replacing services supplied by another frontend.
    pub fn register_host_service(&mut self, id: &'static str, handler: impl FnMut(&Value) -> Result<Value, Error> + 'static) -> Result<(), Error> {
        self.services.register(id, handler)
    }
    /// The OS clipboard `history.copy` writes to (#831); without one the command is refused.
    pub fn register_clipboard_host(&mut self, handler: impl FnMut(crate::copy_cmds::Clip) -> Result<(), Error> + 'static) -> Result<(), Error> {
        self.services.register_clipboard(handler)
    }
    /// Receives/enqueues typed work. Authorize outside dispatch before scheduling.
    pub fn register_run_host(&mut self, handler: impl FnMut(crate::run_cmds::PreparedRun) -> Result<Value, Error> + 'static) -> Result<(), Error> {
        self.services.register_run_host(handler)
    }
    pub fn authorize_prepared_run(
        &self,
        prepared: crate::run_cmds::PreparedRun,
        options: nodecraft_exec::run::RunOptions,
    ) -> Result<(crate::run_cmds::AuthorizedRun, nodecraft_exec::run::Progress), Error> {
        guard(|| crate::run_cmds::authorize(&self.context(Phase::Dispatch), prepared, options))
    }
    /// The by-usage jobs `run.estimate` asked about (#663), built for the run host to quote.
    pub fn provider_estimates(&self, request: &Value) -> Result<crate::run_cmds::Estimating, Error> {
        guard(|| crate::run_cmds::estimate_jobs(&self.context(Phase::Dispatch), request))
    }
    /// Keeps quotes providers gave, asked under `routing` and answered at `at_ms` on the host's
    /// clock (see [`crate::provider_quotes`]).
    pub fn keep_provider_quotes(&mut self, routing: Option<[u8; 32]>, at_ms: u64, answers: Vec<(crate::provider_quotes::QuoteKey, nodecraft_types::Money)>) {
        let mut quotes = self.swap_resource::<crate::provider_quotes::ProviderQuotes>(None).unwrap_or_default();
        quotes.keep(routing, at_ms, answers);
        self.swap_resource(Some(quotes));
    }
    /// Drops the provider quotes answered before `before_ms`, so a run is quoted again.
    pub fn expire_provider_quotes(&mut self, before_ms: u64) {
        if !self.resources.get::<crate::provider_quotes::ProviderQuotes>().is_some_and(|quotes| quotes.has_expired(before_ms)) {
            return;
        }
        let Some(mut quotes) = self.swap_resource::<crate::provider_quotes::ProviderQuotes>(None) else { return };
        quotes.expire(before_ms);
        self.swap_resource(Some(quotes));
    }
    pub fn with_storage(snapshot: Snapshot, storage: Box<dyn ProjectStorage>) -> Result<Self, Error> {
        Self::with_store(snapshot, crate::persistence::Store::Local(storage), None)
    }
    /// A decoded source whose location supplies stable legacy identity, without granting
    /// save authority there. Read-only hosts must normalize filesystem aliases first.
    pub fn with_storage_origin(snapshot: Snapshot, storage: Box<dyn ProjectStorage>, origin: StorageLocation) -> Result<Self, Error> {
        Self::with_store(snapshot, crate::persistence::Store::Local(storage), Some(origin))
    }
    /// [`Self::with_storage`] over a storage a [`crate::save_runner::SaveRunner`] can write
    /// through on another thread, so `file.save` with `background` keeps the UI responsive.
    pub fn with_sendable_storage(snapshot: Snapshot, storage: Box<dyn ProjectStorage + Send>) -> Result<Self, Error> {
        Self::with_store(snapshot, crate::persistence::Store::Sendable(storage), None)
    }
    /// Host lifecycle boundary (#1053): gives a session started without storage the storage it
    /// may now take over, checkpointing the current document and its assets there as
    /// [`Self::with_sendable_storage`] would. The desktop starts its window without storage
    /// while an earlier session's journal is kept aside, since this checkpoint replaces that
    /// journal. Edits already made stay, and stay undoable; the project is untitled and unsaved.
    /// Refused when the session already has storage.
    pub fn attach_storage(&mut self, storage: Box<dyn ProjectStorage + Send>) -> Result<(), Error> {
        if self.persistence.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "this session already has project storage"));
        }
        // No origin: the document keeps its identity, so nothing is migrated.
        let prepared = Self::prepare_storage(storage, Snapshot { project: self.document.clone(), assets: self.assets.clone(), epoch: 0 })?;
        self.attach_prepared(prepared)
    }
    /// [`Self::attach_storage`]'s disk work, done on another thread (#367): checkpoints
    /// `snapshot` (the document a held session shows, and its assets) into `storage`, so the UI
    /// thread only installs the result with [`Self::attach_prepared`]. That checkpoint replaces
    /// the storage's journal, as attaching does.
    pub fn prepare_storage(storage: Box<dyn ProjectStorage + Send>, snapshot: Snapshot) -> Result<PreparedStorage, Error> {
        snapshot.project.validate()?;
        let project = snapshot.project.clone();
        let asset_hashes: Vec<nodecraft_types::Blake3> = snapshot.assets.hashes().copied().collect();
        let mut storage = storage;
        let (opening, document) = crate::persistence::Persistence::open_in(storage.as_mut(), snapshot, None)?;
        if document.migration.is_some() || document.snapshot.project.id() != project.id() {
            return Err(Error::new(ErrorKind::Internal, "attaching storage changed the project's identity"));
        }
        Ok(PreparedStorage { storage, opening, project, asset_hashes, assets: document.snapshot.assets })
    }
    /// Installs storage [`Self::prepare_storage`] checkpointed, when this session still shows
    /// exactly the document and assets it was prepared from (a held session can't change). A
    /// session that changed meanwhile is refused rather than given a checkpoint without its
    /// changes; the storage, and its lock, go with the refusal.
    pub fn attach_prepared(&mut self, prepared: PreparedStorage) -> Result<(), Error> {
        if self.persistence.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "this session already has project storage"));
        }
        let hashes: Vec<nodecraft_types::Blake3> = self.assets.hashes().copied().collect();
        if prepared.project != self.document || prepared.asset_hashes != hashes {
            return Err(Error::new(ErrorKind::Conflict, "the project changed while its storage was prepared"));
        }
        self.assets = prepared.assets;
        self.persistence = Some(crate::persistence::Persistence::assemble(crate::persistence::Store::Sendable(prepared.storage), prepared.opening));
        self.storage_hold = false;
        self.status_revision = self.status_revision.saturating_add(1);
        Ok(())
    }
    fn with_store(snapshot: Snapshot, storage: crate::persistence::Store, origin: Option<StorageLocation>) -> Result<Self, Error> {
        // All constructor failures, including entropy, precede durable checkpointing.
        snapshot.project.validate()?;
        let registry = Registry::builtins()?;
        let (kinds, generation) = crate::generation_catalog::default_registry()?;
        let execution = crate::execution_identity::ExecutionSource::new()?;
        let identity = Arc::new(());
        let (persistence, document) = crate::persistence::Persistence::new(storage, snapshot, origin)?;
        let project_identity::OpenedDocument { snapshot, migration } = document;
        let mut session = Self::from_validated_identity(snapshot.project, registry, kinds, execution, identity);
        session.undo = migration.map_or_else(History::default, |migration| migration.history);
        generation.install(&mut session);
        session.assets = snapshot.assets;
        session.persistence = Some(persistence);
        Ok(session)
    }
    /// The disk-space inventory a save to `location` (or the current file) would be checked
    /// against, and the free space reported for it (#367): what hosts can show before saving,
    /// and what calibration compares with real writes. `None` when nothing would be checked.
    pub fn save_space(
        &mut self,
        location: Option<StorageLocation>,
    ) -> Result<Option<(nodecraft_format::space::SpaceInventory, nodecraft_format::space::SpaceProbe)>, Error> {
        let roots = self.kept_by_save()?;
        let Some(storage) = self.persistence.as_mut() else { return Ok(None) };
        storage.next_save_inventory(&self.document, &self.assets, &roots, location)
    }
    pub fn assets(&self) -> &AssetStore {
        &self.assets
    }
    /// Lets `file.save`, `file.save_as` and `file.open` with `background` run on `runner` (#461,
    /// #367).
    pub fn set_save_runner(&mut self, runner: Arc<dyn crate::save_runner::SaveRunner>) {
        self.save_runner = Some(runner);
    }
    /// Installs a host executor for read-only exports; exports never lend project storage or
    /// make subsequent document edits wait. A rejected job is never run inline.
    pub fn set_export_runner(&mut self, runner: Arc<dyn crate::save_runner::SaveRunner>) {
        self.exports.set_runner(runner);
    }
    pub fn export_status(&self) -> Option<crate::export_job::ExportStatus> {
        self.exports.status()
    }
    /// Observe this export's cleanup even if another document replaces the Session.
    pub fn export_watch(&self) -> Option<crate::export_job::ExportWatch> {
        self.exports.watch()
    }
    /// Adds the next file to a ZIP being built in memory (#1224), on a host that installed
    /// [`crate::zip_export::MemoryExports`]; returns the ZIP once it is whole. The host calls
    /// this between frames while [`Self::export_status`] has no result.
    pub fn step_export(&mut self) -> Option<Vec<u8>> {
        self.exports.step()
    }
    /// The latest background save's or open's outcome once it has finished, the same value
    /// `file.save` or `file.open` returns inline; `None` while it is still running or when
    /// there was none.
    pub fn poll_file(&mut self) -> Option<Result<Value, Error>> {
        self.latest_file(false)
    }
    /// [`Self::poll_file`], waiting for a background operation to finish (before quitting, say).
    pub fn finish_file(&mut self) -> Option<Result<Value, Error>> {
        self.latest_file(true)
    }
    fn latest_file(&mut self, wait: bool) -> Option<Result<Value, Error>> {
        // An open settling now supersedes an earlier save's stashed outcome: the open needed
        // `discard_dirty` to start, so that save's result no longer describes the project.
        let settled = self.settled.take();
        self.settle_file(wait).or(settled)
    }
    fn settle_file(&mut self, wait: bool) -> Option<Result<Value, Error>> {
        let before = self.file_status();
        let persistence = self.persistence.as_mut()?;
        // Housekeeping has no outcome to tell. Nobody who waits is waiting for it.
        if wait {
            persistence.stop_compacting()
        } else {
            persistence.settle_compaction(false)
        }
        let outcome = persistence.settle(wait)?;
        let pending = self.pending.take();
        let result = outcome.and_then(|settled| match (settled, pending) {
            (crate::persistence::Settled::Saved(ready), pending) => {
                if let Some(PendingFile::Save(pending)) = pending {
                    self.saved(pending);
                }
                Ok(self.file_status().tell_access(serde_json::json!({"saved":true,"recovery_ready":ready})))
            }
            (crate::persistence::Settled::Opened(snapshot), Some(PendingFile::Open(pending))) => Ok(self.install(*snapshot, pending)),
            (crate::persistence::Settled::Recovered(document), Some(PendingFile::Recover(pending))) => Ok(self.restored(*document, pending)),
            (crate::persistence::Settled::Recovered(document), Some(PendingFile::Copy(pending, command))) => Ok(self.copied(*document, pending, command)),
            (crate::persistence::Settled::Opened(_) | crate::persistence::Settled::Recovered(_), _) => {
                Err(Error::new(ErrorKind::Internal, "an open finished without the session waiting for it"))
            }
        });
        if self.file_status() != before {
            self.status_revision = self.status_revision.saturating_add(1);
        }
        Some(result)
    }
    /// Every change to the document, its assets or its storage first waits for a background
    /// save, so the save publishes exactly the state it snapshotted. Keeps the outcome for
    /// [`Self::poll_file`]; a later save's outcome replaces an earlier one, since it describes
    /// the file as it now is. During a background open it refuses instead: the document is
    /// about to be replaced, so the change would be lost or land on the wrong project.
    ///
    /// Inside [`Self::dispatch_without_waiting`] a save still writing refuses too (`Busy`, naming
    /// `file.cancel`) instead of blocking the caller for as long as the disk takes; one that has
    /// finished is settled at once, as here.
    pub(crate) fn settle_for_edit(&mut self) -> Result<(), Error> {
        self.not_held()?;
        self.stop_compacting();
        match &self.pending {
            None => Ok(()),
            Some(pending @ (PendingFile::Open(_) | PendingFile::Recover(_) | PendingFile::Copy(..))) => Err(pending.replacing().unwrap_or_else(opening)),
            Some(PendingFile::Save(_)) if self.never_wait => match self.settle_file(false) {
                Some(outcome) => {
                    self.settled = Some(outcome);
                    Ok(())
                }
                None if self.file_status().operation.is_some() => Err(still_saving()),
                None => {
                    self.pending = None;
                    Ok(())
                }
            },
            Some(PendingFile::Save(_)) => {
                match self.settle_file(true) {
                    Some(outcome) => self.settled = Some(outcome),
                    // Nothing was pending after all: never wait (or re-dispatch) for it again.
                    None => self.pending = None,
                }
                Ok(())
            }
        }
    }
    /// Publishes an opened project: the new document, fresh history and the open's authority.
    fn install(&mut self, document: project_identity::OpenedDocument, pending: PendingOpen) -> Value {
        let project_identity::OpenedDocument { snapshot, migration } = document;
        let receipt = migration.as_ref().map(|migration| serde_json::json!({"from": migration.from, "to": migration.to}));
        self.document = snapshot.project;
        self.assets = snapshot.assets;
        self.undo = migration.map_or_else(History::default, |migration| migration.history);
        self.redo = History::default();
        self.gesture = None;
        self.state = pending.revision;
        self.adopted_revision = Some(pending.revision);
        // Adoption, not dispatch, replaces the lineage: a background open may still fail.
        self.file_lifecycle.replaced(Arc::clone(&pending.identity));
        self.publish(pending.revision, "file.open", pending.next, pending.identity);
        let mut result = self.file_status().tell_access(serde_json::json!({"opened":true}));
        if let Some(receipt) = receipt {
            result["identity_migrated"] = receipt;
        }
        result
    }
    /// A save's successful completion, inline or settled from the background (#450): only now
    /// may the host treat this document's recovery copy as superseded.
    fn saved(&mut self, pending: PendingSave) {
        // Every change waits for a save still writing, so what was saved is the document as it is.
        self.file_lifecycle.saved(self.revision);
        self.assets.retain(&pending.roots);
        self.admission_identity = Arc::new(());
        self.execution.advance(pending.next);
        self.gesture = None;
    }
    pub fn validate_asset(&self, asset: &nodecraft_types::AssetRef) -> Result<(), Error> {
        self.assets.validate_reference(asset)
    }
    pub fn import_asset(&mut self, bytes: &[u8]) -> Result<nodecraft_types::Blake3, Error> {
        self.settle_for_edit()?;
        self.import_small(bytes)
    }
    /// Host housekeeping: remove logical assets absent from the document and all undo/redo
    /// entries. This does not change document history, dirty state or the recovery ledger.
    /// A true result invalidates prepared source authority, but does not promise immediate
    /// physical reclamation: readers and preparations retain their pins. Ordinary source Drop
    /// may perform owned cleanup and retain debt; no explicit fallible step follows publication.
    pub fn collect_assets(&mut self) -> Result<bool, Error> {
        self.settle_for_edit()?;
        // Keep the complete live map until all explicit fallible maintenance succeeds.
        guard(|| self.retain_rooted(|assets| assets.collect_garbage()))
    }
    /// Lets go of the media nothing in the session keeps, once `first` has succeeded; whether
    /// there was any. While a run is going, what it may need stays: see [`run_media`].
    fn retain_rooted(&mut self, first: impl FnOnce(&nodecraft_format::AssetStore) -> Result<(), Error>) -> Result<bool, Error> {
        if self.runs_in_progress() {
            first(&self.assets)?;
            self.run_media = true;
            return Ok(false);
        }
        let roots = self.retained_assets()?;
        let changed = self.assets.hashes().any(|hash| !roots.contains(hash));
        let authority = if changed { Some((self.execution.next()?, Arc::new(()))) } else { None };
        first(&self.assets)?;
        if let Some((next, identity)) = authority {
            self.assets.retain(&roots);
            self.admission_identity = identity;
            self.execution.advance(next);
        }
        Ok(changed)
    }
    /// How full the project's storage is, for a host to show and warn about. Cheap enough to ask
    /// every frame.
    pub fn storage_use(&self) -> Result<crate::project_storage::StorageUse, Error> {
        crate::project_storage::StorageUse::of(&self.assets, self.persistence.as_ref().map(crate::persistence::Persistence::recovery_use))
    }
    /// The media the project holds that no canvas uses: files, and their bytes. Only undo and
    /// redo keep it, unless [`Self::runs_in_progress`], whose results may be among it. Walks the
    /// whole document.
    pub fn unused_media(&self) -> Result<(u64, u64), Error> {
        Ok(crate::project_storage::outside(&self.assets, &self.assets.validate_project_presence(&self.document)?))
    }
    /// Whether a run is waiting or going in this session's host, or a restored job is followed.
    pub fn runs_in_progress(&self) -> bool {
        self.services.run_host_busy()
    }
    /// `project.remove_unused_media`: lets go of the media no canvas uses, and of the undo and
    /// redo steps that keep it. Steps are taken in order, so the ones behind such a step go too;
    /// newer undo steps stay.
    fn remove_unused_media(&mut self) -> Result<Value, Error> {
        self.settle_for_edit()?;
        guard(|| {
            let used = self.assets.validate_project_presence(&self.document)?;
            let (undo, redo) = (self.undo.keeping_other_than(&used)?, self.redo.keeping_other_than(&used)?);
            let before = crate::project_storage::outside(&self.assets, &used);
            // The step that is refused while another thread uses the storage comes first, and
            // only once: nothing is dropped if it fails.
            self.assets.collect_garbage()?;
            self.undo.drop_oldest(undo);
            self.redo.drop_oldest(redo);
            self.gesture = None;
            self.retain_rooted(|_| Ok(()))?;
            let after = crate::project_storage::outside(&self.assets, &used);
            Ok(serde_json::json!({
                "files": before.0.saturating_sub(after.0),
                "bytes": before.1.saturating_sub(after.1),
                "steps": undo.saturating_add(redo),
            }))
        })
    }
    /// Compatibility name for explicit logical housekeeping, not import rollback.
    /// See `collect_assets`: unchanged maps preserve authority and pinned bytes remain charged.
    pub fn prune_assets(&mut self) -> Result<(), Error> {
        self.collect_assets().map(|_| ())
    }
    pub fn file_status(&self) -> crate::file_cmds::FileStatus {
        self.persistence.as_ref().map(|p| p.status(self.state)).unwrap_or(crate::file_cmds::FileStatus {
            dirty: true,
            unavailable_reason: Some(if self.storage_hold {
                KEEPING_ASIDE
            } else {
                "Project storage is not configured for this session. Reopen NodeCraft in a desktop window with a writable settings folder."
            }),
            ..Default::default()
        })
    }
    /// The file this document was opened from or last saved to, by a hash of its bytes, so a host
    /// can tell later whether a file is that one, an older or another copy. `None` for a document
    /// that never was a file's, or was recovered: it needn't be as any file has it. Edits since
    /// then don't change it ([`crate::file_cmds::FileStatus::dirty`]).
    pub fn saved_file(&self) -> Option<nodecraft_types::Blake3> {
        self.persistence.as_ref().and_then(|p| p.file())
    }
    /// The [`Self::revision`] whose document this session last saved, which is what the file
    /// [`Self::saved_file`] names holds, however much was changed since. `None` until this session
    /// saves it, also for a document it opened.
    pub fn saved_revision(&self) -> Option<u64> {
        self.file_lifecycle.saved_revision()
    }
    /// Host lifecycle boundary (#1053): while `held`, the session is waiting for storage the
    /// host is making safe to take over, and every change, from any surface, is refused as
    /// `Busy` saying so; reads still answer. [`Self::attach_storage`] lifts it.
    pub fn hold_for_storage(&mut self, held: bool) {
        if self.storage_hold != held {
            self.storage_hold = held;
            self.status_revision = self.status_revision.saturating_add(1);
        }
    }
    /// Host lifecycle boundary: while `held`, the host is asking what to do with recovered work.
    /// Every change, run, save and open, from any surface, is refused as `Busy` saying so; reads
    /// still answer. The host lifts it to carry out the answer.
    pub fn hold_for_recovery(&mut self, held: bool) {
        if self.recovery_hold != held {
            self.recovery_hold = held;
            self.status_revision = self.status_revision.saturating_add(1);
        }
    }
    fn not_held(&self) -> Result<(), Error> {
        if self.storage_hold {
            Err(Error::new(ErrorKind::Busy, KEEPING_ASIDE))
        } else if self.recovery_hold {
            Err(Error::new(ErrorKind::Busy, ASKING_ABOUT_RECOVERY))
        } else {
            Ok(())
        }
    }
    /// Why nothing but a read may run now: the document is being replaced, or may be by the
    /// answer to a question the host is asking.
    fn refusing(&self) -> Option<Error> {
        self.pending.as_ref().and_then(PendingFile::replacing).or_else(|| self.not_held().err())
    }
    /// Whether nobody has changed this document since it was opened, recovered, joined or started:
    /// no edit here, and none that arrived from someone sharing it, which leaves no undo step.
    /// For a joiner that includes cards that came after the rest, once their images had arrived.
    /// An edit that was undone still counts, since it can be redone. A copy opened from a version, an
    /// earlier save or a recovery copy never is: it may be the only place left with that state.
    pub fn untouched(&self) -> bool {
        self.adopted_revision == Some(self.revision) && !self.can_undo() && !self.can_redo()
    }
    /// What this project's file held when it was last read or written, for the host to keep
    /// beside the recovery journal ([`Self::recover_from`]). `None` while untitled, and where the
    /// storage can't tell.
    pub fn file_baseline(&self) -> Option<&nodecraft_format::FileBaseline> {
        self.persistence.as_ref().and_then(crate::persistence::Persistence::baseline)
    }
    /// The checkpoint this session's recovery journal continues from
    /// ([`nodecraft_format::journal::Recovered::checkpoint`]): a host's records beside the journal
    /// name it, so they are never taken for another journal's. `None` without storage.
    pub fn recovery_checkpoint(&self) -> Option<nodecraft_types::Blake3> {
        self.persistence.as_ref().map(crate::persistence::Persistence::checkpoint)
    }
    /// Host observation of this adopted document; not inferred from ids, paths or revisions.
    pub fn document_lineage(&self) -> DocumentLineage {
        self.file_lifecycle.current()
    }
    pub fn is_current_document(&self, lineage: &DocumentLineage) -> bool {
        self.file_lifecycle.is_current(lineage)
    }
    /// True only after this document's destination was successfully saved. A later failed
    /// recovery checkpoint does not undo that save. Replacing the document invalidates it.
    pub fn has_saved_document(&self, lineage: &DocumentLineage) -> bool {
        self.file_lifecycle.has_saved(lineage)
    }
    pub fn status_revision(&self) -> u64 {
        self.status_revision
    }
    /// Host lifecycle boundary (#408): replaces the document with work recovered from an earlier
    /// session's journal, checkpointing it at once. It is unsaved at `location` (the earlier
    /// session's file, or untitled), history starts fresh, and the change is published like an
    /// open (`file.recover`, a synthetic lifecycle event id, not a registered command).
    /// Refused once this session has edits of its own: they'd be lost. Runs inline; see
    /// [`Self::recover_in_background`] for the host's window.
    pub fn recover(&mut self, snapshot: Snapshot, location: Option<StorageLocation>) -> Result<(), Error> {
        match self.begin_recover(snapshot, location.map(|location| (location, None)), false)? {
            std::task::Poll::Ready(()) => Ok(()),
            std::task::Poll::Pending => Err(Error::new(ErrorKind::Internal, "an inline recovery was left running")),
        }
    }
    /// [`Self::recover`] on the save runner (#367): the recovered media are copied into this
    /// session's workspace and the checkpoint written there, so the window keeps drawing.
    /// Returns `{"recovered":false,"recovering":true}` while it runs ([`Self::poll_file`] gives
    /// `{"recovered":true,...}` or the error once it has settled), or `{"recovered":true,...}`
    /// when it ran inline (no runner, or a storage that can't be lent). Until it settles every
    /// change, run, file command and another recovery is refused as `Busy` naming `file.cancel`;
    /// `file.cancel` stops it until its checkpoint is published, keeping the current project and
    /// its journal. Nothing here touches the copy the work was recovered from: the host keeps it
    /// until the recovered work is saved.
    pub fn recover_in_background(&mut self, snapshot: Snapshot, location: Option<StorageLocation>) -> Result<Value, Error> {
        self.recover_from(snapshot, location.map(|location| (location, None)))
    }
    /// [`Self::recover_in_background`] with what the earlier session last saw of its file
    /// ([`Self::file_baseline`]): a save then refuses to replace the file if something else has
    /// changed it since, as it would have in that session. Without it the file is taken as it is
    /// now.
    pub fn recover_from(&mut self, snapshot: Snapshot, origin: Option<(StorageLocation, Option<nodecraft_format::FileBaseline>)>) -> Result<Value, Error> {
        let before = self.file_status();
        let started = self.begin_recover(snapshot, origin, true);
        if self.file_status() != before {
            self.status_revision = self.status_revision.saturating_add(1);
        }
        Ok(match started? {
            std::task::Poll::Ready(()) => serde_json::json!({"recovered":true,"read_only":false}),
            std::task::Poll::Pending => serde_json::json!({"recovered":false,"recovering":true}),
        })
    }
    fn begin_recover(
        &mut self,
        snapshot: Snapshot,
        origin: Option<(StorageLocation, Option<nodecraft_format::FileBaseline>)>,
        background: bool,
    ) -> Result<std::task::Poll<()>, Error> {
        self.settle_for_edit()?;
        if !self.untouched() {
            return Err(Error::new(ErrorKind::Conflict, "recovering would discard this session's changes"));
        }
        if !self.file_status().available {
            return Err(Error::new(ErrorKind::Unsupported, "project storage is not available"));
        }
        snapshot.project.validate()?;
        let revision = self.revision.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "document revision overflow"))?;
        let next = self.execution.next()?;
        let pending = PendingOpen { revision, next, identity: Arc::new(()) };
        self.reserve_event()?;
        let runner = if background { self.save_runner.clone() } else { None };
        let context = self.assets.context().clone();
        let before = self.file_status();
        let storage = self.persistence.as_mut().ok_or_else(|| Error::new(ErrorKind::Unsupported, "project storage is not configured"))?;
        let started = storage.recover(snapshot, origin, context, runner.as_deref())?;
        Ok(match started {
            std::task::Poll::Ready(document) => {
                self.restored(document, pending);
                if self.file_status() != before {
                    self.status_revision = self.status_revision.saturating_add(1);
                }
                std::task::Poll::Ready(())
            }
            std::task::Poll::Pending => {
                self.pending = Some(PendingFile::Recover(pending));
                std::task::Poll::Pending
            }
        })
    }
    /// Publishes recovered work: the new document, fresh history (a migrated identity keeps its
    /// receipt step) and the recovery's authority, as `file.recover`.
    fn restored(&mut self, document: project_identity::OpenedDocument, pending: PendingOpen) -> Value {
        self.replaced(document, pending, "file.recover");
        serde_json::json!({"recovered":true,"read_only":false})
    }
    fn replaced(&mut self, document: project_identity::OpenedDocument, pending: PendingOpen, command: &'static str) {
        let project_identity::OpenedDocument { snapshot, migration } = document;
        self.document = snapshot.project;
        self.assets = snapshot.assets;
        self.undo = migration.map_or_else(History::default, |migration| migration.history);
        self.redo = History::default();
        self.gesture = None;
        self.state = pending.revision;
        self.adopted_revision = Some(pending.revision);
        self.file_lifecycle.replaced(Arc::clone(&pending.identity));
        self.publish(pending.revision, command, pending.next, pending.identity);
    }
    /// Host boundary for joining a shared project (#698): replaces the document with `project`,
    /// the empty start a joiner takes the shared project in from ([`crate::collab::joining`]).
    /// It is untitled and unsaved, history starts fresh, and the change is published like an
    /// open (`share.adopt`, a synthetic lifecycle event id, not a registered command). Refused once this session has edits of its own: they'd be lost.
    pub fn adopt_joined(&mut self, project: Project) -> Result<(), Error> {
        self.settle_for_edit()?;
        if !self.untouched() {
            return Err(Error::new(ErrorKind::Conflict, "joining would discard this session's changes"));
        }
        self.replace_untouched(Snapshot { project, assets: AssetStore::default(), epoch: 0 })
    }
    /// Host boundary for a joiner's first catch-up (#714): replaces the empty start
    /// [`Self::adopt_joined`] opened with `project`, the shared project, in one step rather than
    /// one changeset at a time. The assets already imported stay, and must include every one
    /// `project` names. Published as `share.adopt`, with fresh history.
    pub fn adopt_shared(&mut self, shared: crate::collab::SharedProject) -> Result<(), Error> {
        let crate::collab::SharedProject { project, assets } = shared;
        self.settle_for_edit()?;
        let id = self.document.id();
        if self.can_undo() || self.can_redo() || self.document != crate::collab::joining(id)? {
            return Err(Error::new(ErrorKind::Conflict, "the shared project can only replace the empty project a joiner starts with"));
        }
        if project.id() != id {
            return Err(Error::new(ErrorKind::Conflict, "this session holds a different project from the one shared"));
        }
        if assets.iter().any(|hash| !self.assets.contains(hash)) {
            return Err(Error::new(ErrorKind::NotFound, "a shared card names an asset that hasn't arrived"));
        }
        // Checked when it was made, away from the window.
        self.replace_valid(Snapshot { project, assets: self.assets.clone(), epoch: 0 })
    }
    fn replace_untouched(&mut self, snapshot: Snapshot) -> Result<(), Error> {
        snapshot.project.validate()?;
        self.replace_valid(snapshot)
    }
    /// Replaces the document with a joiner's shared project (#698, #714), keeping the room's
    /// identity. Its media are already in this workspace, so nothing is copied; recovery has a
    /// path of its own ([`Self::begin_recover`]).
    fn replace_valid(&mut self, snapshot: Snapshot) -> Result<(), Error> {
        self.adopt_as(snapshot, "share.adopt")
    }
    /// `file.new`: a new project takes this one's place, unsaved and without a file, as a new
    /// window starts with one. Its identity is its own, so budgets, saved jobs and held results
    /// stay with the project they belong to.
    fn start_new(&mut self, discard_dirty: bool) -> Result<Value, Error> {
        if self.persistence.is_none() {
            return Err(Error::new(ErrorKind::Unsupported, "project storage is not configured"));
        }
        if self.file_status().dirty && !discard_dirty {
            return Err(Error::new(ErrorKind::Conflict, "a new project would discard unsaved changes"));
        }
        let (project, canvas) = crate::starter::project(crate::starter::fresh_id()?)?;
        self.adopt_as(Snapshot { project, assets: AssetStore::default(), epoch: 0 }, "file.new")?;
        Ok(serde_json::json!({"created": true, "canvas": canvas}))
    }
    /// Replaces the document with `snapshot`, untitled and unsaved, checkpointed at once and
    /// published as `command`.
    fn adopt_as(&mut self, mut snapshot: Snapshot, command: &'static str) -> Result<(), Error> {
        snapshot.assets = snapshot.assets.in_context(
            self.assets.context().clone(),
            &nodecraft_format::asset_source::TransferCancel::default(),
            &nodecraft_format::asset_source::StreamMetrics::default(),
        )?;
        let revision = self.revision.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "document revision overflow"))?;
        let next = self.execution.next()?;
        let identity = Arc::new(());
        self.reserve_event()?;
        let before = self.file_status();
        if let Some(storage) = self.persistence.as_mut() {
            storage.adopt_recovered(&snapshot, None)?;
        }
        self.document = snapshot.project;
        self.assets = snapshot.assets;
        self.undo = History::default();
        self.redo = History::default();
        self.gesture = None;
        self.state = revision;
        self.adopted_revision = Some(revision);
        self.file_lifecycle.replaced(Arc::clone(&identity));
        self.publish(revision, command, next, identity);
        if self.file_status() != before {
            self.status_revision = self.status_revision.saturating_add(1);
        }
        Ok(())
    }
    /// Host boundary for live recompute (#88): records results derived from the document as it
    /// is at `base` (the revision the results were computed from), importing the images they
    /// name from `staged`. The record joins the undo step of the edit that made the results
    /// stale, so one undo restores that edit's old values and old results together, and a
    /// result never becomes an undo step of its own. Refused (`Conflict`, nothing changed) when
    /// the document has moved on since `base`, or while there is something to redo.
    pub fn record_derived(
        &mut self,
        canvas: CanvasId,
        results: Vec<(NodeId, nodecraft_graph::Generation)>,
        staged: &AssetStore,
        base: u64,
    ) -> Result<(), Error> {
        self.record_derived_with(canvas, results, &[], staged, base)
    }

    /// [`Self::record_derived`], also applying cached results (`hits`, #91) in the same step.
    pub fn record_derived_with(
        &mut self,
        canvas: CanvasId,
        results: Vec<(NodeId, nodecraft_graph::Generation)>,
        hits: &[crate::cache::Hit],
        staged: &AssetStore,
        base: u64,
    ) -> Result<(), Error> {
        self.settle_for_edit()?;
        if self.revision != base {
            return Err(Error::new(ErrorKind::Conflict, "the results are out of date"));
        }
        if !self.redo.entries.is_empty() {
            return Err(Error::new(ErrorKind::Conflict, "derived results wait until there is nothing to redo"));
        }
        let count = results.len().saturating_add(hits.len());
        if count == 0 || count > crate::run_cmds::MAX_RESULTS {
            return Err(invalid("record 1 to 1000 derived results"));
        }
        // Validate every result before touching the assets.
        let live = self.document.canvases().get(&canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist"))?;
        let mut changes = crate::cache::changes(canvas, live, hits)?;
        let mut seen: std::collections::BTreeSet<NodeId> = hits.iter().map(crate::cache::Hit::node).collect();
        if seen.len() != hits.len() {
            return Err(invalid("a node has two derived results"));
        }
        for (node, generation) in &results {
            if !seen.insert(*node) {
                return Err(invalid("a node has two derived results"));
            }
            let current = live.nodes().get(node).ok_or_else(|| Error::new(ErrorKind::NotFound, "a derived result's node is gone"))?;
            changes.extend(nodecraft_exec::run::record_changes(canvas, current, generation.clone())?);
        }
        let mut needed = Vec::new();
        for (_, generation) in &results {
            media(&generation.outputs, &mut needed);
        }
        for hash in needed {
            if !self.assets.contains(&hash) {
                let bytes = staged.get(&hash).ok_or_else(|| Error::new(ErrorKind::NotFound, "a derived result names an image that wasn't staged"))?.to_vec();
                self.import_asset(&bytes)?;
            }
        }
        let mut prepared = guard(|| self.prepare(Effect::Edit { changes: Changeset::new(changes), result: Value::Null, gesture: None }))?;
        // One undo entry: first undo the result, then the edit below it (if any).
        // When the combined step would exceed the history or replay budgets, the results get a
        // step of their own instead: never evict history or make an undo unreplayable.
        if let Some(below) = self.undo.entries.back() {
            let mut combined = prepared.inverse.inverse.changes.clone();
            combined.extend(below.inverse.changes.iter().cloned());
            let inverse = Changeset::new(combined);
            let fits = inverse.validate_replay_budget(MAX_HISTORY_BYTES.saturating_sub(12)).is_ok();
            if let (true, Ok(bytes)) = (fits, history_bytes(&inverse)) {
                let total = self.undo.bytes.saturating_sub(below.bytes).saturating_add(bytes);
                if total <= MAX_HISTORY_BYTES {
                    prepared.inverse = Entry { inverse, bytes, state: below.state, shared: below.shared };
                    prepared.direction = Direction::Amend;
                }
            }
        }
        self.commit_prepared(prepared, "run.derived").map(|_| ())
    }
    /// Host lifecycle boundary: flush and discard recovery after a clean close or explicit discard.
    pub fn close_recovery(&mut self, discard_dirty: bool) -> Result<(), Error> {
        self.settle_for_edit()?;
        let before = self.file_status();
        let result =
            self.persistence.as_mut().ok_or_else(|| Error::new(ErrorKind::Unsupported, "project storage is not configured"))?.close(self.state, discard_dirty);
        if self.file_status() != before {
            self.status_revision = self.status_revision.saturating_add(1);
        }
        result
    }
    fn retained_assets(&self) -> Result<std::collections::BTreeSet<nodecraft_types::Blake3>, Error> {
        let mut roots = self.assets.validate_project_presence(&self.document)?;
        for entry in self.undo.entries.iter().chain(&self.redo.entries) {
            roots.extend(nodecraft_format::assets_in_changes(&entry.inverse)?);
        }
        if roots.iter().any(|hash| !self.assets.contains(hash)) {
            return Err(Error::new(ErrorKind::InvalidInput, "history references a missing retained asset"));
        }
        Ok(roots)
    }

    pub fn with_resources(mut self, resources: Resources) -> Self {
        self.resources = resources;
        self
    }

    pub fn with_services(mut self, services: Services) -> Self {
        self.services = services;
        self
    }

    pub(crate) fn context(&self, phase: Phase) -> Context<'_> {
        Context {
            assets: &self.assets,
            exports: &self.exports,
            routing: &self.routing,
            document: &self.document,
            revision: self.revision,
            kinds: &self.kinds,
            commands: &self.registry,
            can_undo: self.can_undo(),
            can_redo: self.can_redo(),
            resources: &self.resources,
            services: &self.services,
            phase,
            file: self.file_status(),
            file_last: self.persistence.as_ref().and_then(crate::persistence::Persistence::last),
            execution: &self.execution,
            recovery: self.persistence.as_ref().map(crate::persistence::Persistence::recovery_use),
            perf: &self.perf,
            access: &self.access,
        }
    }

    /// Returns an actionable reason when disabled; never mutates the session.
    pub fn enabled(&self, id: &str, params: &Value) -> Result<(), Error> {
        guard(|| {
            validate_input_json(params)?;
            let spec = self.registry.get(id)?;
            let context = self.context(Phase::Preview);
            (spec.enabled)(&context, params)?;
            // Handlers describe effects without I/O. Preview custom edits through the same
            // admission boundary as dispatch; services and file I/O are never invoked here.
            match (spec.run)(&context, params)? {
                Effect::None { .. }
                | Effect::Perf { .. }
                | Effect::Service { .. }
                | Effect::Export { .. }
                | Effect::Copy { .. }
                | Effect::Version { request: Request::Compare { .. } }
                | Effect::CancelFile
                | Effect::CancelExport { .. }
                | Effect::Elements { .. }
                | Effect::Assets { .. } => Ok(()),
                // Dispatch refuses everything else until the open (or recovery) settles.
                _ if let Some(refusal) = self.refusing() => Err(refusal),
                effect @ (Effect::Edit { .. } | Effect::Undo | Effect::Redo) => self.prepare(effect).map(|_| ()),
                // Images still in the library are checked when they are copied in.
                Effect::Place { media, changes, result, .. } if media.iter().all(|hash| self.assets.contains(hash)) => {
                    self.prepare(Effect::Edit { changes, result, gesture: None }).map(|_| ())
                }
                _ => Ok(()),
            }
        })
    }

    /// Inspect the exact fresh node described by a creation command, without publishing or
    /// executing services. Hosts can measure it before supplying the final position.
    pub fn preview_created_node(&self, command: &str, params: &Value, id: nodecraft_types::NodeId) -> Result<nodecraft_graph::Node, Error> {
        let created = self.preview_created_nodes(command, params)?;
        created.into_iter().find(|node| node.id == id).ok_or_else(|| invalid("command does not create that node"))
    }

    /// As [`Self::preview_created_node`], every card a command makes that may add several.
    pub fn preview_created_nodes(&self, command: &str, params: &Value) -> Result<Vec<nodecraft_graph::Node>, Error> {
        guard(|| {
            let spec = self.registry.get(command)?;
            let effect = Self::describe(spec, &self.context(Phase::Preview), params)?;
            let changes = match effect {
                Effect::Edit { changes, .. } | Effect::Place { changes, .. } => changes,
                _ => return Err(invalid("command does not describe a node creation")),
            };
            let created = changes.changes.into_iter().filter_map(|change| if let Change::AddNode { node, .. } = change { Some(node) } else { None });
            Ok(created.collect())
        })
    }

    /// What dispatching `id` with `params` would do, without doing it (#114). The handler runs
    /// as dispatch would run it, so a run is classified by the run it would really start and
    /// what it accepted; the effect is then dropped, never applied.
    /// An edit is also prepared against the document (and dropped), so one that dispatch would
    /// refuse is refused here. A `run.start` that also applies cached results reports only
    /// `Impact::Run` (including its accepted ceiling), not a separate edit; if every node reuses
    /// and no run starts, it reports `Impact::Edit` when results change, or `Impact::Read` when
    /// all results were already active.
    pub fn impact(&self, id: &str, params: &Value) -> Result<crate::impact::Impact, Error> {
        let spec = *self.registry.get(id)?;
        let effect = Self::describe(&spec, &self.context(Phase::Dispatch), params)?;
        let names = crate::impact::Namer { document: &self.document, kinds: &self.kinds };
        // The log says what happened on this computer. It only reads, but the in-canvas agent, which
        // sends what it reads to its model, asks first where it asks at all.
        let impact = if id == crate::diagnostics_cmds::REPORT {
            crate::impact::Impact::Host(crate::impact::reading_diagnostics())
        } else {
            crate::impact::Impact::of(&effect, params, &names)?
        };
        // As dispatch: only pure reads go past an open.
        if let Some(refusal) = self.refusing()
            && !matches!(
                effect,
                Effect::None { .. }
                    | Effect::Perf { .. }
                    | Effect::Service { .. }
                    | Effect::Export { .. }
                    | Effect::Copy { .. }
                    | Effect::Version { request: Request::Compare { .. } }
                    | Effect::CancelFile
                    | Effect::CancelExport { .. }
                    | Effect::Elements { .. }
                    | Effect::Assets { .. }
            )
        {
            return Err(refusal);
        }
        match effect {
            Effect::Edit { .. } | Effect::Undo | Effect::Redo => {
                let prepared = guard(|| self.prepare(effect))?;
                return Ok(crate::impact::Impact::Edit(names.between(&prepared.document)));
            }
            Effect::Version { request: request @ (Request::Keep(_) | Request::Restore { .. }) } => {
                let mut after = self.document.clone();
                guard(|| self.version_edit(request)?.changes.apply(&mut after).map(|_| ()))?;
                return Ok(crate::impact::Impact::Edit(names.between(&after)));
            }
            Effect::Place { media, changes, result, .. } if media.iter().all(|hash| self.assets.contains(hash)) => {
                let prepared = guard(|| self.prepare(Effect::Edit { changes, result, gesture: None }))?;
                return Ok(crate::impact::Impact::Edit(names.between(&prepared.document)));
            }
            // Its files come from a library first, so what it leaves is worked out without them.
            Effect::Place { changes, .. } => {
                let mut after = self.document.clone();
                guard(|| changes.apply(&mut after).map(|_| ()))?;
                return Ok(crate::impact::Impact::Edit(names.between(&after)));
            }
            _ => {}
        }
        Ok(impact)
    }

    pub fn dispatch(&mut self, id: &str, params: &Value) -> Result<Value, Error> {
        let before = self.file_status();
        // Capture commands don't time themselves.
        let start = if id.starts_with("perf.") { None } else { self.perf.now() };
        let result = self.dispatch_inner(id, params);
        if self.file_status() != before {
            self.status_revision = self.status_revision.saturating_add(1);
        }
        // Only commands that ran count: a refusal is fast and would pull the latencies down.
        if let Some(start) = start.filter(|_| result.is_ok()) {
            self.perf.record_since(crate::perf::Metric::Dispatch, start);
            if let Some(metric) = crate::perf::Metric::of_command(id) {
                self.perf.record_since(metric, start);
            }
        }
        result
    }
    /// [`Self::dispatch`] for a caller that must never block on the disk (#367): the control
    /// channel, MCP and the in-canvas agent, which the desktop answers on its UI thread. Where
    /// dispatch would wait for a background save still writing, this refuses as `Busy` naming
    /// `file.cancel`; a save that has already finished is settled first, as dispatch would.
    /// Reads, and everything else, behave exactly as in dispatch.
    pub fn dispatch_without_waiting(&mut self, id: &str, params: &Value) -> Result<Value, Error> {
        self.never_wait = true;
        let result = self.dispatch(id, params);
        self.never_wait = false;
        result
    }
    /// Settles a background save that has already finished, without waiting for one that hasn't;
    /// its outcome is kept for [`Self::poll_file`]. For a host about to judge what a command may
    /// do (`enabled`) from the file's state, which a finished save has changed.
    pub fn settle_finished(&mut self) {
        if !matches!(self.pending, Some(PendingFile::Save(_))) {
            return;
        }
        let before = self.file_status();
        if let Some(outcome) = self.settle_file(false) {
            self.settled = Some(outcome);
        }
        if self.file_status() != before {
            self.status_revision = self.status_revision.saturating_add(1);
        }
    }
    /// For a caller about to change the document by other means than [`Self::dispatch`] that
    /// must not block on the disk either (a host command that edits, say): settles a background
    /// save that has finished, and refuses as [`Self::dispatch_without_waiting`] does while one
    /// is still writing. Nothing else is checked here.
    pub fn settle_without_waiting(&mut self) -> Result<(), Error> {
        self.not_held()?;
        if !matches!(self.pending, Some(PendingFile::Save(_))) {
            return Ok(());
        }
        let before = self.file_status();
        self.never_wait = true;
        let result = self.settle_for_edit();
        self.never_wait = false;
        if self.file_status() != before {
            self.status_revision = self.status_revision.saturating_add(1);
        }
        result
    }
    /// Cut's delete is published only after the real registered paste admits its roundtrip.
    /// Handlers/kinds retain the ordinary trusted-pure description contract; this does not
    /// sandbox interior-mutating native extensions or acknowledge OS clipboard delivery.
    pub fn dispatch_clipboard_cut(&mut self, delete: &Value, paste: &Value) -> Result<Value, Error> {
        let before = self.file_status();
        let start = self.perf.now();
        let result = guard(|| self.clipboard_cut_inner(delete, paste));
        if self.file_status() != before {
            self.status_revision = self.status_revision.saturating_add(1);
        }
        if let Some(start) = start.filter(|_| result.is_ok()) {
            self.perf.record_since(crate::perf::Metric::Dispatch, start);
            if let Some(metric) = crate::perf::Metric::of_command("canvas.delete") {
                self.perf.record_since(metric, start);
            }
        }
        result
    }
    fn describe(spec: &crate::commands::CommandSpec, context: &Context<'_>, params: &Value) -> Result<Effect, Error> {
        guard(|| {
            validate_input_json(params)?;
            (spec.enabled)(context, params)?;
            (spec.run)(context, params)
        })
    }
    fn clipboard_cut_inner(&mut self, delete: &Value, paste: &Value) -> Result<Value, Error> {
        // Like any edit, a cut first waits for a background save and refuses during an open.
        self.settle_for_edit()?;
        let delete_spec = *self.registry.get("canvas.delete")?;
        let paste_spec = *self.registry.get("canvas.paste")?;
        validate_input_json(paste)?;
        let effect = Self::describe(&delete_spec, &self.context(Phase::Dispatch), delete)?;
        if !matches!(&effect, Effect::Edit { .. }) {
            return Err(invalid("cut requires a document delete effect"));
        }
        let mut stage = None;
        let prepared = guard(|| self.prepare_observed(effect, Some(&mut stage)));
        if let Some(stage) = stage {
            stage.record(&mut self.perf);
        }
        let prepared = prepared?;
        let future_execution = self.execution.prospective(prepared.next_execution_generation);
        let revision = self.revision.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "document revision overflow"))?;
        let mut stage = None;
        let hypothetical = guard(|| {
            let mut context = self.context(Phase::Dispatch);
            context.document = &prepared.document;
            context.assets = &prepared.assets;
            context.revision = revision;
            context.can_undo = true;
            context.can_redo = false;
            context.file.dirty = true;
            context.execution = &future_execution;
            let effect = Self::describe(&paste_spec, &context, paste)?;
            if !matches!(&effect, Effect::Edit { .. }) {
                return Err(invalid("cut roundtrip requires a document paste effect"));
            }
            // No service/file effect is executed. Drop the hypothetical graph/replay before
            // the real append, retaining the same candidate asset authority throughout.
            self.prepare_source_observed(
                effect,
                PreparationSource {
                    remote: false,
                    document: &prepared.document,
                    revision,
                    state: prepared.state,
                    execution: &future_execution,
                    assets: &prepared.assets,
                    identity: &prepared.next_identity,
                },
                false,
                Some(&mut stage),
            )
            .map(|_| ())
        });
        if let Some(stage) = stage {
            stage.record(&mut self.perf);
        }
        hypothetical?;
        self.commit_prepared(prepared, delete_spec.id)
    }
    fn dispatch_inner(&mut self, id: &str, params: &Value) -> Result<Value, Error> {
        let spec = *self.registry.get(id)?;
        let effect = Self::describe(&spec, &self.context(Phase::Dispatch), params)?;
        // A run that reuses cached results (#91) edits the document first.
        let reads = match &effect {
            Effect::PreparedRun { prepared } => !prepared.reuses(),
            effect => matches!(
                effect,
                Effect::None { .. }
                    | Effect::Perf { .. }
                    | Effect::Service { .. }
                    | Effect::Export { .. }
                    | Effect::Copy { .. }
                    | Effect::Version { request: Request::Compare { .. } }
                    | Effect::CancelFile
                    | Effect::CancelExport { .. }
                    | Effect::Elements { .. }
                    | Effect::Assets { .. }
            ),
        };
        // A run would start on the project being replaced, so only pure reads, and the Elements
        // library (which never touches the project), go past an open. The same goes while the host
        // holds the session for storage or a recovery question.
        if let Some(refusal) = self.refusing()
            && !matches!(
                effect,
                Effect::None { .. }
                    | Effect::Perf { .. }
                    | Effect::Service { .. }
                    | Effect::Export { .. }
                    | Effect::Copy { .. }
                    | Effect::Version { request: Request::Compare { .. } }
                    | Effect::CancelFile
                    | Effect::CancelExport { .. }
                    | Effect::Elements { .. }
                    | Effect::Assets { .. }
            )
        {
            return Err(refusal);
        }
        if !reads && self.pending.is_some() {
            // The save's outcome can change what this command may do: decide again after it.
            self.settle_for_edit()?;
            return self.dispatch_inner(id, params);
        }
        let effect = match effect {
            Effect::DocumentExtract { request } => {
                let prepared = guard(|| self.prepare_document_extract(*request))?;
                return self.commit_prepared(prepared, spec.id);
            }
            Effect::None { result } => {
                validate_json(&result)?;
                return Ok(result);
            }
            Effect::PreparedRun { mut prepared } => {
                self.access.runs()?;
                // The cached results the run reuses go in first, as their own undo step: the run
                // was planned on the document with them in place, and is bound to it now.
                // A run waiting in the host is bound to the document as it is: an edit now would
                // leave it to be refused, so this one waits until those have started.
                if prepared.reuses() && !self.services.run_host_idle() {
                    return Err(Error::new(ErrorKind::Busy, "another run is starting; try again in a moment"));
                }
                if let Some(changes) = prepared.take_reuse() {
                    let edit = guard(|| self.prepare(Effect::Edit { changes, result: Value::Null, gesture: None }))?;
                    self.commit_prepared(edit, spec.id)?;
                    guard(|| prepared.rebind(&self.context(Phase::Dispatch)))?;
                }
                let reused = prepared.take_reused();
                return guard(|| {
                    let mut result = self.services.invoke_run_host(*prepared)?;
                    if let (false, Some(object)) = (reused.is_empty(), result.as_object_mut()) {
                        object.insert("reused".into(), serde_json::json!(reused));
                    }
                    validate_json(&result)?;
                    Ok(result)
                });
            }
            Effect::CancelFile => {
                let cancelling = self.persistence.as_ref().is_some_and(|persistence| persistence.cancel());
                if cancelling {
                    self.status_revision = self.status_revision.saturating_add(1);
                }
                return Ok(serde_json::json!({"cancelling":cancelling}));
            }
            Effect::Perf { action } => {
                match action {
                    crate::perf_cmds::PerfAction::Start => self.perf.set_enabled(true),
                    crate::perf_cmds::PerfAction::Stop => self.perf.set_enabled(false),
                    crate::perf_cmds::PerfAction::Clear => self.perf.clear(),
                }
                return Ok(crate::perf_cmds::applied(action, self.perf.enabled()));
            }
            Effect::RemoveUnusedMedia => return self.remove_unused_media(),
            Effect::CancelExport { id } => {
                self.exports.cancel(id)?;
                return Ok(serde_json::json!({"cancelling":true}));
            }
            Effect::Export { what, path, overwrite, background } => {
                if background {
                    let id = self.exports.start(&self.assets, what, path, overwrite)?;
                    return Ok(serde_json::json!({"pending":id}));
                }
                return guard(|| crate::export::write(&self.assets, &what, &path, overwrite));
            }
            Effect::Version { request } => return self.version_request(spec.id, request),
            Effect::EarlierSave { request } => return self.earlier_save_request(spec.id, request),
            Effect::KeptCopy { request } => return self.kept_copy_request(spec.id, request),
            Effect::Backup { request } => return self.backup_request(request),
            Effect::Copy { what } => {
                let clip = guard(|| crate::copy_cmds::read(&self.assets, what))?;
                let result = crate::copy_cmds::summary(&clip);
                guard(|| self.services.invoke_clipboard(clip))?;
                return Ok(result);
            }
            Effect::Elements { request } => {
                let shelf = self.resources.require::<crate::element_library::ElementShelf>()?.clone();
                return guard(|| {
                    let result = crate::element_library::handle(&shelf, &self.assets, request)?;
                    validate_json(&result)?;
                    Ok(result)
                });
            }
            Effect::Assets { request } => {
                let shelf = self.resources.require::<crate::asset_library::AssetShelf>()?.clone();
                return guard(|| {
                    let result = crate::asset_library::handle(&shelf, &self.assets, request)?;
                    validate_json(&result)?;
                    Ok(result)
                });
            }
            Effect::Place { from, media, changes, result } => return self.place(spec.id, from, media, changes, result),
            Effect::TemplateAdd { template } => return self.add_template(spec.id, *template),
            Effect::Service { capability, request } => {
                validate_json(&request)?;
                return guard(|| {
                    let result = self.services.invoke(capability, &request)?;
                    validate_json(&result)?;
                    Ok(result)
                });
            }
            Effect::ResultsExport { plan } => {
                let id = self.exports.start_results(&self.assets, *plan)?;
                return Ok(serde_json::json!({"pending": id}));
            }
            Effect::ZipExport { archive, path: Some(path), overwrite, background } => {
                let what = crate::export::Exported::Zip(archive);
                if background {
                    let id = self.exports.start(&self.assets, what, path, overwrite)?;
                    return Ok(serde_json::json!({"pending": id}));
                }
                return guard(|| crate::export::write(&self.assets, &what, &path, overwrite));
            }
            Effect::ZipExport { archive, path: None, .. } => {
                let limit = self.resources.require::<crate::zip_export::MemoryExports>()?.limit;
                let id = guard(|| self.exports.start_memory(&self.assets, *archive, limit))?;
                return Ok(serde_json::json!({"pending": id}));
            }
            Effect::LocalExport { plan, background } => {
                // Export changes no document, so nothing is staged and there is nothing to undo.
                // Authority is enforced here as well as where the plan was built, because this is
                // where the writing happens: the folder must still be one the app authorized, and
                // without an authorized folder this session writes nothing anywhere.
                let host = self
                    .resources
                    .get::<crate::local_export::ExportHost>()
                    .ok_or_else(|| Error::new(ErrorKind::Unsupported, nodecraft_format::export::reasons::NO_HOST))?;
                if !host.authorizes(&plan.destination) {
                    return Err(Error::new(ErrorKind::Unsupported, nodecraft_format::export::reasons::UNSUPPORTED_TARGET));
                }
                if background {
                    // The job retains its own clone of the grant (and its pinned descriptor) and an
                    // asset snapshot; the document is never touched (#746).
                    let host = host.clone();
                    let id = self.exports.start_local(&self.assets, plan, host)?;
                    return Ok(serde_json::json!({"pending": id}));
                }
                // Publication retains the host's pinned root descriptor throughout the run.
                let outcome = guard(|| crate::local_export::run(&self.assets, &plan, host))?;
                let result = crate::local_export::outcome_json(&outcome);
                validate_json(&result)?;
                return Ok(result);
            }
            Effect::Save { location, background, overwrite } => {
                let next = self.execution.next()?;
                let roots = self.kept_by_save()?;
                self.run_media |= self.runs_in_progress();
                let runner = if background { self.save_runner.clone() } else { None };
                let target = crate::persistence::SaveTarget { location, overwrite };
                let storage = self.persistence.as_mut().ok_or_else(|| Error::new(ErrorKind::Unsupported, "project storage is not configured"))?;
                let saving = storage.save(&self.document, &self.assets, &roots, self.state, target, runner.as_deref())?;
                let pending = PendingSave { roots, next };
                let status = self.file_status();
                return Ok(match saving {
                    std::task::Poll::Ready(ready) => {
                        self.saved(pending);
                        status.tell_access(serde_json::json!({"saved":true,"recovery_ready":ready}))
                    }
                    std::task::Poll::Pending => {
                        self.pending = Some(PendingFile::Save(pending));
                        status.tell_access(serde_json::json!({"saved":false,"saving":true,"recovery_ready":false}))
                    }
                });
            }
            Effect::New { discard_dirty } => return guard(|| self.start_new(discard_dirty)),
            Effect::Open { location, discard_dirty, background } => {
                if self.file_status().dirty && !discard_dirty {
                    return Err(Error::new(ErrorKind::Conflict, "opening would discard unsaved changes"));
                }
                let revision = self.revision.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "document revision overflow"))?;
                let next = self.execution.next()?;
                let pending = PendingOpen { revision, next, identity: Arc::new(()) };
                self.reserve_event()?;
                let runner = if background { self.save_runner.clone() } else { None };
                let storage = self.persistence.as_mut().ok_or_else(|| Error::new(ErrorKind::Unsupported, "project storage is not configured"))?;
                return Ok(match storage.open(location, revision, runner.as_deref())? {
                    std::task::Poll::Ready(snapshot) => self.install(snapshot, pending),
                    std::task::Poll::Pending => {
                        self.pending = Some(PendingFile::Open(pending));
                        serde_json::json!({"opened":false,"opening":true})
                    }
                });
            }
            document_effect => document_effect,
        };
        let mut stage = None;
        let step = match effect {
            Effect::Undo => Some(Direction::Undo),
            Effect::Redo => Some(Direction::Redo),
            _ => None,
        };
        let prepared = guard(|| self.prepare_observed(effect, Some(&mut stage)));
        // Preserve completed staging observations even if later admission fails. A stage
        // that unwinds cannot finish its observation and contributes no fabricated sample.
        if let Some(stage) = stage {
            stage.record(&mut self.perf);
        }
        if prepared.is_err()
            && let Some(step) = step
            && let Some(dropped) = self.drop_stale_step(&step)
        {
            return Err(dropped);
        }
        self.commit_prepared(prepared?, spec.id)
    }
    /// Takes the step `step` would replay off its history when a peer's edit since means it no
    /// longer fits the document, so it doesn't block the steps below it (#701); `None` when the
    /// step fails for another reason, and stays.
    fn drop_stale_step(&mut self, step: &Direction) -> Option<Error> {
        let (history, message) = match step {
            Direction::Undo => (&mut self.undo, "someone else changed what this step needs, so it can't be undone; it was taken off the undo history"),
            Direction::Redo => (&mut self.redo, "someone else changed what this step needs, so it can't be redone; it was taken off the redo history"),
            _ => return None,
        };
        let entry = history.entries.back().filter(|entry| entry.shared)?;
        if guard(|| Ok(entry.inverse.stage_certified(&self.document).is_err())).unwrap_or(false) {
            history.pop();
            if matches!(step, Direction::Undo) {
                // A gesture under way amended the step just dropped: what follows starts its own.
                self.gesture = None;
            }
            Some(Error::new(ErrorKind::Conflict, message))
        } else {
            None
        }
    }
    fn commit_prepared(&mut self, mut prepared: Prepared, command: &'static str) -> Result<Value, Error> {
        if !prepared.source.matches(self) {
            return Err(Error::new(ErrorKind::Conflict, "prepared edit no longer matches the session document, assets or revision"));
        }
        let revision = self.revision.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "document revision overflow"))?;
        // Reserve bounded publication bookkeeping before the potentially durable append.
        self.reserve_event()?;
        let history = match prepared.direction {
            Direction::Edit | Direction::Redo | Direction::Amend | Direction::Remote => &mut self.undo,
            Direction::Undo => &mut self.redo,
        };
        history.entries.try_reserve(1).map_err(|_| Error::new(ErrorKind::Internal, "cannot reserve undo history publication"))?;
        if let Some(admission) = prepared.admission.take() {
            let storage = self.persistence.as_mut().ok_or_else(|| Error::new(ErrorKind::Conflict, "prepared persistent edit requires its original storage"))?;
            if storage.capability() == nodecraft_format::StorageCapability::StreamingV2 {
                admission.replay.verify_changed_assets(
                    &prepared.document,
                    &prepared.assets,
                    &nodecraft_format::asset_source::TransferCancel::default(),
                    &storage.metrics(),
                )?;
            }
            storage.append(admission)?;
        }
        // No handler or fallible graph operation runs after this point.
        match prepared.direction {
            Direction::Edit => {
                if prepared.gesture.is_none() || prepared.gesture != self.gesture || self.undo.entries.is_empty() {
                    self.undo.push(prepared.inverse);
                }
                self.redo = History::default();
                self.gesture = prepared.gesture;
            }
            Direction::Undo => {
                self.undo.pop();
                self.redo.push(prepared.inverse);
                self.gesture = None;
            }
            Direction::Redo => {
                self.redo.pop();
                self.undo.push(prepared.inverse);
                self.gesture = None;
            }
            // The edit below keeps its gesture: a drag that a result joined stays one step.
            Direction::Amend => {
                self.undo.pop();
                self.undo.push(prepared.inverse);
            }
            // Local history stays: an undo later puts back what this peer had, part by part.
            // No step leads back to a saved document any more, since this edit isn't undone.
            Direction::Remote => {
                for entry in self.undo.entries.iter_mut().chain(self.redo.entries.iter_mut()) {
                    entry.state = NEVER_SAVED;
                    entry.shared = true;
                }
            }
        }
        self.document = prepared.document;
        self.assets = prepared.assets;
        // A state of its own: two that no save holds aren't the same one.
        self.state = if prepared.state == NEVER_SAVED { revision } else { prepared.state };
        self.publish(revision, command, prepared.next_execution_generation, prepared.next_identity);
        Ok(prepared.result)
    }
    fn reserve_event(&mut self) -> Result<(), Error> {
        self.events.try_reserve(1).map_err(|_| Error::new(ErrorKind::Internal, "cannot reserve document event publication"))
    }
    fn publish(&mut self, revision: u64, command: &'static str, next_execution_generation: u64, identity: Arc<()>) {
        self.revision = revision;
        self.execution.advance(next_execution_generation);
        self.admission_identity = identity;
        self.events.push_back(DocChanged { revision, command });
        if self.events.len() > MAX_EVENTS {
            self.events.pop_front();
        }
    }

    fn stage(&self, source: &Project, changes: &Changeset, observation: &mut Option<&mut Option<StageObservation>>) -> Result<StagedChanges, Error> {
        let start = observation.as_ref().and_then(|_| self.perf.now());
        let result = changes.stage_certified(source);
        let end = observation.as_ref().and_then(|_| self.perf.now());
        if let (Some(slot), Some(start), Some(end)) = (observation.as_deref_mut(), start, end) {
            *slot = Some(StageObservation { start, end, refused: result.is_err() });
        }
        result
    }
    fn replay_limit(&self) -> usize {
        #[cfg(test)]
        {
            self.replay_limit
        }
        #[cfg(not(test))]
        {
            MAX_HISTORY_BYTES
        }
    }
    fn validate_actual_redo(&self, redo: Option<&Changeset>, assets: &AssetStore) -> Result<(), Error> {
        if let Some(redo) = redo {
            redo.validate_replay_budget(self.replay_limit().saturating_sub(12))?;
            history_bytes(redo)?;
            if self.persistence.is_some() {
                nodecraft_format::journal::validate_replay(redo, assets)?;
            }
        }
        Ok(())
    }

    fn prepare(&self, effect: Effect) -> Result<Prepared, Error> {
        self.prepare_observed(effect, None)
    }
    fn prepare_observed(&self, effect: Effect, observation: Option<&mut Option<StageObservation>>) -> Result<Prepared, Error> {
        self.prepare_with_assets_observed(effect, &self.assets, false, observation)
    }
    fn prepare_with_assets(&self, effect: Effect, assets: &AssetStore, imported: bool) -> Result<Prepared, Error> {
        self.prepare_with_assets_observed(effect, assets, imported, None)
    }
    fn prepare_with_assets_observed(
        &self,
        effect: Effect,
        assets: &AssetStore,
        imported: bool,
        observation: Option<&mut Option<StageObservation>>,
    ) -> Result<Prepared, Error> {
        self.prepare_source_observed(effect, self.source(assets, false), imported, observation)
    }
    /// A change from the shared document (#121), prepared as an import is.
    fn prepare_remote(&self, effect: Effect) -> Result<Prepared, Error> {
        self.prepare_source_observed(effect, self.source(&self.assets, true), true, None)
    }
    fn source<'a>(&'a self, assets: &'a AssetStore, remote: bool) -> PreparationSource<'a> {
        PreparationSource {
            remote,
            document: &self.document,
            revision: self.revision,
            state: self.state,
            execution: &self.execution,
            assets,
            identity: &self.admission_identity,
        }
    }
    fn prepare_source_observed(
        &self,
        effect: Effect,
        source: PreparationSource<'_>,
        imported: bool,
        mut observation: Option<&mut Option<StageObservation>>,
    ) -> Result<Prepared, Error> {
        let PreparationSource { remote, document: source, revision, state: source_state, execution, assets, identity } = source;
        let next_execution_generation = execution.next()?;
        let context = self.context(Phase::Dispatch);
        if remote {
            context.writable()?
        } else {
            context.editable()?
        }
        let (document, inverse, forward, state, direction, gesture, result) = match effect {
            Effect::Edit { changes, result, gesture } => {
                validate_json(&result)?;
                if changes.changes.is_empty() {
                    return Err(invalid("command must return a nonempty changeset"));
                }
                let gesture = move_key(&changes, gesture)?;
                let mut staged = self.stage(source, &changes, &mut observation)?;
                // A card given a model that its LiteLLM key doesn't offer gets one that does (#1282).
                let recorded = if remote { None } else { crate::model_catalogs::recording(&self.resources, source, &staged.document, &changes) };
                let changes = match recorded {
                    Some(recorded) => {
                        staged = self.stage(source, &recorded, &mut observation)?;
                        recorded
                    }
                    None => changes,
                };
                self.validate_actual_redo(staged.actual_redo.as_ref(), assets)?;
                let (document, inverse) = (staged.document, staged.inverse);
                // Graph canonical sizing includes the operation array. History stores the full
                // {"changes": ...} envelope too (12 bytes), including reserved AddNode replay.
                changes.validate_replay_budget(MAX_HISTORY_BYTES.saturating_sub(12))?;
                (
                    document,
                    inverse,
                    changes,
                    revision.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "document revision overflow"))?,
                    Direction::Edit,
                    gesture,
                    result,
                )
            }
            Effect::Undo => {
                let entry = self.undo.entries.back().ok_or_else(|| Error::new(ErrorKind::Conflict, "nothing to undo"))?;
                let staged = self.stage(source, &entry.inverse, &mut observation)?;
                self.validate_actual_redo(staged.actual_redo.as_ref(), assets)?;
                let (document, inverse) = (staged.document, staged.inverse);
                (document, inverse, entry.inverse.clone(), entry.state, Direction::Undo, None, Value::Null)
            }
            Effect::Redo => {
                let entry = self.redo.entries.back().ok_or_else(|| Error::new(ErrorKind::Conflict, "nothing to redo"))?;
                let staged = self.stage(source, &entry.inverse, &mut observation)?;
                self.validate_actual_redo(staged.actual_redo.as_ref(), assets)?;
                let (document, inverse) = (staged.document, staged.inverse);
                (document, inverse, entry.inverse.clone(), entry.state, Direction::Redo, None, Value::Null)
            }
            Effect::None { .. }
            | Effect::Version { .. }
            | Effect::EarlierSave { .. }
            | Effect::KeptCopy { .. }
            | Effect::Backup { .. }
            | Effect::DocumentExtract { .. }
            | Effect::PreparedRun { .. }
            | Effect::Service { .. }
            | Effect::Export { .. }
            | Effect::Copy { .. }
            | Effect::LocalExport { .. }
            | Effect::ResultsExport { .. }
            | Effect::New { .. }
            | Effect::ZipExport { .. }
            | Effect::Open { .. }
            | Effect::Save { .. }
            | Effect::Perf { .. }
            | Effect::RemoveUnusedMedia
            | Effect::CancelFile
            | Effect::CancelExport { .. }
            | Effect::Elements { .. }
            | Effect::Assets { .. }
            | Effect::TemplateAdd { .. }
            | Effect::Place { .. } => {
                return Err(invalid("non-document effects must bypass history staging"));
            }
        };
        if !remote {
            self.access.permits(&forward)?;
            crate::canvas_cmds::takes_no_paid_canvas(&context, &forward)?;
            if matches!(direction, Direction::Undo | Direction::Redo) {
                crate::private_cmds::shares_nothing_unasked(&context, &forward)?;
            }
        }
        let bytes = history_bytes(&inverse)?;
        if imported && self.persistence.is_none() {
            // Memory-only imports still authenticate their actual references, without
            // imposing the frozen persistent graph-role format on memory documents.
            assets.verify_changed_references(
                &document,
                &forward,
                &nodecraft_format::asset_source::TransferCancel::default(),
                &nodecraft_format::asset_source::StreamMetrics::default(),
            )?;
        }
        let admission = if self.persistence.is_some() {
            // The checkpoint admitted the v1 root. Complete immutable forward/inverse
            // payload guards preserve that representation without another project walk.
            let replay = nodecraft_format::journal::AdmittedReplay::new(forward, assets)?;
            nodecraft_format::journal::validate_replay(&inverse, assets)?;
            if self.persistence.as_ref().is_some_and(|p| p.capability() == nodecraft_format::StorageCapability::StreamingV2) {
                replay.validate_changed_presence(&document, assets)?;
            } else {
                replay.validate_changed_assets(&document, assets)?;
            }
            Some(PersistentAdmission { replay })
        } else {
            None
        };
        Ok(Prepared {
            document,
            inverse: Entry { inverse, bytes, state: source_state, shared: false },
            direction,
            gesture,
            result,
            admission,
            source: SourceStamp { identity: Arc::clone(identity), revision },
            next_execution_generation,
            state,
            assets: assets.clone(),
            next_identity: Arc::new(()),
        })
    }

    /// Each frontend/subscriber owns a cursor. On `Conflict`, reread `document()` and reset
    /// the cursor to `revision()`. Cursor zero subscribes from session creation.
    pub fn events_since(&self, cursor: u64) -> Result<Vec<DocChanged>, Error> {
        if cursor > self.revision {
            return Err(invalid("event cursor is ahead of the session"));
        }
        if self.events.front().is_some_and(|first| cursor < first.revision.saturating_sub(1)) {
            return Err(Error::new(ErrorKind::Conflict, "event history expired; reload the document and reset the revision cursor"));
        }
        Ok(self.events.iter().filter(|event| event.revision > cursor).cloned().collect())
    }
}

pub(crate) fn validate_gesture(gesture: Option<&str>) -> Result<(), Error> {
    if gesture.is_some_and(|token| token.is_empty() || token.len() > 128) {
        return Err(invalid("gesture must contain 1 to 128 bytes"));
    }
    Ok(())
}

fn move_key(changes: &Changeset, gesture: Option<String>) -> Result<Option<MoveKey>, Error> {
    let Some(gesture) = gesture else { return Ok(None) };
    validate_gesture(Some(&gesture))?;
    match changes.changes.as_slice() {
        [Change::MoveNode { canvas, id, .. }] => Ok(Some(MoveKey { canvas: *canvas, node: *id, gesture })),
        _ => Err(invalid("gesture coalescing requires exactly one node move")),
    }
}

pub(crate) fn guard<T>(operation: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
    catch_unwind(AssertUnwindSafe(operation))
        .map_err(|_| Error::new(ErrorKind::Internal, "command failed unexpectedly; document and undo history were preserved"))?
}

/// The asset hashes `values` name (lists included), in order.
fn media(values: &[nodecraft_types::Value], out: &mut Vec<nodecraft_types::Blake3>) {
    for value in values {
        match value {
            nodecraft_types::Value::Media(asset) => out.push(asset.hash),
            nodecraft_types::Value::List(items) => media(items, out),
            _ => {}
        }
    }
}

/// Whether undo can hold `changes` as one step.
pub(crate) fn fits_history(changes: &[Change]) -> bool {
    history_bytes(&Changeset::new(changes.to_vec())).is_ok()
}
fn history_bytes(changes: &Changeset) -> Result<usize, Error> {
    struct Counter(usize);
    impl Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.saturating_add(bytes.len());
            if self.0 > MAX_HISTORY_BYTES {
                return Err(std::io::Error::other("undo step exceeds history budget"));
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter(0);
    serde_json::to_writer(&mut counter, changes).map_err(|_| Error::new(ErrorKind::InvalidInput, "undo step exceeds history budget"))?;
    Ok(counter.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_graph::{Canvas, Generation, Node};
    use nodecraft_types::{GenerationId, ProjectId};
    use serde_json::json;

    #[test]
    fn actual_pin_redo_over_history_limit_preserves_session_and_journal() {
        use nodecraft_format::{MemoryStorage, ProjectStorage, StorageLocation};
        use nodecraft_graph::{Comment, Position};
        use nodecraft_types::CommentId;
        use std::{cell::RefCell, rc::Rc};
        #[derive(Clone, Default)]
        struct Shared(Rc<RefCell<MemoryStorage>>);
        impl ProjectStorage for Shared {
            fn load(&mut self, p: &StorageLocation) -> Result<Vec<u8>, Error> {
                self.0.borrow_mut().load(p)
            }
            fn save(&mut self, p: &StorageLocation, b: &[u8]) -> Result<(), Error> {
                self.0.borrow_mut().save(p, b)
            }
            fn checkpoint(&mut self, b: &[u8]) -> Result<(), Error> {
                self.0.borrow_mut().checkpoint(b)
            }
            fn append(&mut self, b: &[u8]) -> Result<(), Error> {
                self.0.borrow_mut().append(b)
            }
        }
        let canvas = CanvasId::from_bytes([1; 16]);
        let id = CommentId::from_bytes([3; 16]);
        let mut project = Project::new(ProjectId::from_bytes([0; 16]), "Budget").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
        Change::PutComment { canvas, comment: Comment::new(id, "Root", Position::default()) }.apply(&mut project).unwrap();
        let node = Node::new(NodeId::from_bytes([2; 16]), "source.text");
        let forward =
            Changeset::new(vec![Change::SetCommentPin { canvas, id, node: Some(node.id), pos: Position { x: 1.0, y: 2.0 } }, Change::AddNode { canvas, node }]);
        let staged = forward.stage_certified(&project).unwrap();
        let redo = staged.actual_redo.unwrap();
        let cap = history_bytes(&redo).unwrap() - 1;
        forward.validate_replay_budget(cap - 12).unwrap();
        assert!(history_bytes(&staged.inverse).unwrap() <= cap);
        let storage = Shared::default();
        let mut session =
            Session::with_storage(Snapshot { project: project.clone(), assets: Default::default(), epoch: 0 }, Box::new(storage.clone())).unwrap();
        session
            .registry
            .register(crate::commands::CommandSpec {
                id: "test.pin_budget",
                label: "Pin budget",
                shortcut: None,
                alternate_shortcuts: &[],
                input_schema: || json!({}),
                params_doc: "{}",
                enabled: |_, _| Ok(()),
                run: |c, _| Ok(Effect::Edit { changes: c.resources.require::<Changeset>()?.clone(), result: Value::Null, gesture: None }),
            })
            .unwrap();
        session.resources.insert(forward);
        let ticks = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let clock = ticks.clone();
        session.perf_mut().set_clock(Some(Box::new(move || {
            let next = clock.get() + 10;
            clock.set(next);
            next
        })));
        session.perf_mut().set_enabled(true);
        session.replay_limit = cap;
        let journal = storage.0.borrow().recovery.clone();
        assert!(session.dispatch("test.pin_budget", &json!({})).is_err());
        assert_eq!(session.document(), &project);
        assert_eq!(session.revision(), 0);
        assert!(!session.can_undo() && !session.can_redo());
        assert!(session.events.is_empty());
        assert_eq!(storage.0.borrow().recovery, journal);
        // Certification completed; the subsequent actual-redo admission refusal is outside
        // its timing boundary and must not turn that completed work into a refused stage.
        let report = session.perf().report();
        let samples = |metric| report.metrics.iter().find(|row| row.metric == metric).unwrap().samples;
        assert_eq!(samples(crate::perf::Metric::GraphStage), 1);
        assert_eq!(samples(crate::perf::Metric::GraphStageRefused), 0);
        assert_eq!(samples(crate::perf::Metric::Dispatch), 0);
        session.replay_limit = cap + 1;
        session.dispatch("test.pin_budget", &json!({})).unwrap();
        assert_eq!(session.revision(), 1);
    }

    #[test]
    fn non_document_effect_works_at_exhausted_document_revision() {
        fn enabled(_: &Context<'_>, _: &Value) -> Result<(), Error> {
            Ok(())
        }
        fn service(_: &Context<'_>, _: &Value) -> Result<Effect, Error> {
            Ok(Effect::None { result: json!("ok") })
        }
        let mut session = Session::new(Project::new(ProjectId::from_bytes([1; 16]), "Service").unwrap()).unwrap();
        session
            .registry
            .register(crate::commands::CommandSpec {
                id: "test.service",
                label: "Service",
                shortcut: None,
                alternate_shortcuts: &[],
                input_schema: || json!({}),
                params_doc: "{}",
                enabled,
                run: service,
            })
            .unwrap();
        session.revision = u64::MAX;
        assert_eq!(session.dispatch("test.service", &Value::Null).unwrap(), json!("ok"));
        assert_eq!(session.revision(), u64::MAX);
        assert!(!session.can_undo());
        assert!(session.events.is_empty());
    }

    #[test]
    fn canonical_redo_budget_includes_full_changeset_envelope() {
        let canvas = CanvasId::from_bytes([1; 16]);
        let node = Node::new(NodeId::from_bytes([2; 16]), "test.text");
        let changes = Changeset::new(vec![Change::AddNode { canvas, node: node.clone() }]);
        let restore = Changeset::new(vec![Change::RestoreNode { canvas, node, edges: vec![], pins: vec![] }]);
        let full = history_bytes(&restore).unwrap();
        assert!(changes.validate_replay_budget(full - 12).is_ok());
        assert!(changes.validate_replay_budget(full - 13).is_err());
        // The original AddNode spelling is smaller; counting it alone loses the redo boundary.
        assert!(history_bytes(&changes).unwrap() < full);
    }

    #[test]
    fn history_byte_counter_accepts_exact_budget_and_rejects_next_byte() {
        let mut changes = Changeset::new(vec![Change::SetProjectTitle { title: String::new() }]);
        let overhead = history_bytes(&changes).unwrap();
        changes.changes = vec![Change::SetProjectTitle { title: "x".repeat(MAX_HISTORY_BYTES - overhead) }];
        assert_eq!(history_bytes(&changes).unwrap(), MAX_HISTORY_BYTES);
        changes.changes = vec![Change::SetProjectTitle { title: "x".repeat(MAX_HISTORY_BYTES - overhead + 1) }];
        assert!(history_bytes(&changes).is_err());
    }

    #[test]
    fn generation_history_records_only_affected_entry_in_both_directions() {
        let canvas = CanvasId::from_bytes([1; 16]);
        let id = NodeId::from_bytes([2; 16]);
        let mut document = Project::new(ProjectId::from_bytes([3; 16]), "Compact history").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut document).unwrap();
        let mut node = Node::new(id, "test.text");
        for n in 0..6 {
            node.history.push(Generation {
                id: GenerationId::from_bytes([n; 16]),
                outputs: vec![nodecraft_types::Value::Text("x".repeat(512 * 1024))],
                input_hash: None,
                items: Vec::new(),
                settings: Vec::new(),
                source_versions: Vec::new(),
                job_keys: None,
                incomplete: None,
            });
        }
        Change::AddNode { canvas, node }.apply(&mut document).unwrap();
        let session = Session::new(document).unwrap();
        let generation = Generation {
            id: GenerationId::from_bytes([9; 16]),
            outputs: vec![nodecraft_types::Value::Text("new".into())],
            input_hash: None,
            items: Vec::new(),
            settings: Vec::new(),
            source_versions: Vec::new(),
            job_keys: None,
            incomplete: None,
        };
        let changes = Changeset::new(vec![Change::AddGeneration { canvas, id, index: 3, generation }]);
        let prepared = session.prepare(Effect::Edit { changes, result: json!(null), gesture: None }).unwrap();
        assert!(prepared.inverse.bytes < 512);
        let mut edited = prepared.document;
        let redo = prepared.inverse.inverse.apply(&mut edited).unwrap();
        assert!(history_bytes(&redo).unwrap() < 512);
        assert_eq!(edited, *session.document());
        let removal = session
            .prepare(Effect::Edit {
                changes: Changeset::new(vec![Change::RemoveGeneration { canvas, id, generation: GenerationId::from_bytes([2; 16]) }]),
                result: json!(null),
                gesture: None,
            })
            .unwrap();
        assert!(removal.inverse.bytes < 513 * 1024);
    }
    #[test]
    fn generation_transactions_recover_identically_through_undo_redo_and_atomic_failures() {
        use nodecraft_format::{MemoryStorage, StorageLocation, journal};
        use std::{cell::RefCell, rc::Rc};
        #[derive(Clone)]
        struct Shared(Rc<RefCell<MemoryStorage>>);
        impl ProjectStorage for Shared {
            fn load(&mut self, l: &StorageLocation) -> Result<Vec<u8>, Error> {
                self.0.borrow_mut().load(l)
            }
            fn save(&mut self, l: &StorageLocation, b: &[u8]) -> Result<(), Error> {
                self.0.borrow_mut().save(l, b)
            }
            fn checkpoint(&mut self, b: &[u8]) -> Result<(), Error> {
                self.0.borrow_mut().checkpoint(b)
            }
            fn append(&mut self, b: &[u8]) -> Result<(), Error> {
                self.0.borrow_mut().append(b)
            }
        }
        fn enabled(_: &Context<'_>, _: &Value) -> Result<(), Error> {
            Ok(())
        }
        fn edit(_: &Context<'_>, value: &Value) -> Result<Effect, Error> {
            Ok(Effect::Edit { changes: crate::commands::params(value)?, result: Value::Null, gesture: None })
        }
        let canvas = CanvasId::from_bytes([1; 16]);
        let id = NodeId::from_bytes([2; 16]);
        let mut project = Project::new(ProjectId::from_bytes([3; 16]), "Generations").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
        let mut node = Node::new(id, "test.text");
        for n in [5, 7] {
            node.history.push(Generation {
                id: GenerationId::from_bytes([n; 16]),
                outputs: vec![nodecraft_types::Value::Text(format!("output{n}"))],
                input_hash: None,
                items: Vec::new(),
                settings: Vec::new(),
                source_versions: Vec::new(),
                job_keys: None,
                incomplete: None,
            });
        }
        node.active = Some(GenerationId::from_bytes([5; 16]));
        Change::AddNode { canvas, node }.apply(&mut project).unwrap();
        let shared = Shared(Rc::new(RefCell::new(MemoryStorage::default())));
        let mut session = Session::with_storage(Snapshot { project: project.clone(), assets: Default::default(), epoch: 0 }, Box::new(shared.clone())).unwrap();
        session
            .registry
            .register(crate::commands::CommandSpec {
                id: "test.generations",
                label: "Generation edits",
                shortcut: None,
                alternate_shortcuts: &[],
                input_schema: || json!({}),
                params_doc: "Changeset",
                enabled,
                run: edit,
            })
            .unwrap();
        let hash = session.import_asset(b"generation asset").unwrap();
        let generation = Generation {
            input_hash: None,
            items: Vec::new(),
            settings: Vec::new(),
            id: GenerationId::from_bytes([6; 16]),
            outputs: vec![nodecraft_types::Value::List(vec![nodecraft_types::Value::Media(nodecraft_types::AssetRef {
                hash,
                mime: "text/plain".parse().unwrap(),
                meta: Default::default(),
            })])],
            source_versions: Vec::new(),
            job_keys: None,
            incomplete: None,
        };
        let changes = Changeset::new(vec![
            Change::AddGeneration { canvas, id, index: 1, generation },
            Change::SetActiveGeneration { canvas, id, generation: Some(GenerationId::from_bytes([6; 16])) },
            Change::RemoveGeneration { canvas, id, generation: GenerationId::from_bytes([5; 16]) },
        ]);
        session.dispatch("test.generations", &serde_json::to_value(changes).unwrap()).unwrap();
        let edited = session.document().clone();
        for command in ["edit.undo", "edit.redo"] {
            let recovered = journal::recover(&shared.0.borrow().recovery).unwrap();
            assert_eq!(&recovered.snapshot.project, session.document());
            assert_eq!(recovered.snapshot.assets.get(&hash), Some(b"generation asset".as_slice()));
            session.dispatch(command, &Value::Null).unwrap();
            if command == "edit.undo" {
                assert_eq!(session.document(), &project);
            } else {
                assert_eq!(session.document(), &edited);
            }
        }
        assert_eq!(journal::recover(&shared.0.borrow().recovery).unwrap().snapshot.project, edited);
        let bytes = shared.0.borrow().recovery.clone();
        let events = session.events_since(0).unwrap();
        let revision = session.revision();
        let changes = Changeset::new(vec![
            Change::SetProjectTitle { title: "Never published".into() },
            Change::RemoveGeneration { canvas, id, generation: GenerationId::from_bytes([6; 16]) },
        ]);
        assert!(session.dispatch("test.generations", &serde_json::to_value(changes).unwrap()).is_err());
        assert_eq!(session.document(), &edited);
        assert_eq!(session.revision(), revision);
        assert_eq!(session.events_since(0).unwrap(), events);
        assert_eq!(shared.0.borrow().recovery, bytes);
        assert!(!session.file_status().recovery_required);
    }
    #[test]
    fn incremental_large_graph_delete_reserves_replay_after_empty_checkpoint() {
        use nodecraft_format::{MemoryStorage, StorageLocation, journal};
        use nodecraft_graph::Comment;
        use nodecraft_types::{AssetRef, CommentId, MediaMeta};
        use std::{cell::RefCell, rc::Rc};
        #[derive(Clone)]
        struct Shared(Rc<RefCell<MemoryStorage>>);
        impl ProjectStorage for Shared {
            fn load(&mut self, l: &StorageLocation) -> Result<Vec<u8>, Error> {
                self.0.borrow_mut().load(l)
            }
            fn save(&mut self, l: &StorageLocation, b: &[u8]) -> Result<(), Error> {
                self.0.borrow_mut().save(l, b)
            }
            fn checkpoint(&mut self, b: &[u8]) -> Result<(), Error> {
                self.0.borrow_mut().checkpoint(b)
            }
            fn append(&mut self, b: &[u8]) -> Result<(), Error> {
                self.0.borrow_mut().append(b)
            }
        }
        fn enabled(_: &Context<'_>, _: &Value) -> Result<(), Error> {
            Ok(())
        }
        fn edit(_: &Context<'_>, value: &Value) -> Result<Effect, Error> {
            let canvas = CanvasId::from_bytes([1; 16]);
            let change = match value["op"].as_str().unwrap() {
                "comment" => Change::PutComment {
                    canvas,
                    comment: Comment {
                        id: CommentId::from_bytes([value["n"].as_u64().unwrap() as u8; 16]),
                        text: "x".repeat(usize::try_from(value["len"].as_u64().unwrap()).unwrap()),
                        pos: Default::default(),
                        node: None,
                        replies: vec![],
                        resolved: false,
                        author: None,
                    },
                },
                "node" => {
                    let mut node = Node::new(NodeId::from_bytes([value["n"].as_u64().unwrap() as u8; 16]), "test.media");
                    node.params.insert(
                        "asset".into(),
                        nodecraft_types::Value::Media(AssetRef {
                            hash: serde_json::from_value(value["hash"].clone()).unwrap(),
                            mime: "text/plain".parse().unwrap(),
                            meta: MediaMeta::default(),
                        }),
                    );
                    Change::AddNode { canvas, node }
                }
                "delete" => Change::RemoveCanvas { id: canvas },
                _ => panic!("unexpected fixture operation"),
            };
            Ok(Effect::Edit { changes: Changeset::new(vec![change]), result: Value::Null, gesture: None })
        }
        let canvas = CanvasId::from_bytes([1; 16]);
        let mut project = Project::new(ProjectId::from_bytes([2; 16]), "Large boundary").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Large") }.apply(&mut project).unwrap();
        let storage = Shared(Rc::new(RefCell::new(MemoryStorage::default())));
        let mut session = Session::with_storage(Snapshot { project, assets: Default::default(), epoch: 0 }, Box::new(storage.clone())).unwrap();
        session
            .registry
            .register(crate::commands::CommandSpec {
                id: "test.large",
                label: "Boundary edits",
                shortcut: None,
                alternate_shortcuts: &[],
                input_schema: || json!({}),
                params_doc: "fixture",
                enabled,
                run: edit,
            })
            .unwrap();
        for n in 0..3_u8 {
            let hash = session.import_asset(&vec![b'a' + n; nodecraft_format::MAX_ASSET_BYTES]).unwrap();
            session.dispatch("test.large", &json!({"op":"node","n":10+n,"hash":hash})).unwrap();
        }
        for n in 0..16_u8 {
            session.dispatch("test.large", &json!({"op":"comment","n":50+n,"len":if n==15 {0} else {1024*1024}})).unwrap();
        }
        let delete = Changeset::new(vec![Change::RemoveCanvas { id: canvas }]);
        let base_size = {
            let (_, inverse) = delete.stage(session.document()).unwrap();
            history_bytes(&inverse).unwrap()
        };
        let last_len = MAX_HISTORY_BYTES.checked_sub(64).unwrap().checked_sub(base_size).unwrap();
        assert!(last_len < 1024 * 1024);
        session.dispatch("test.large", &json!({"op":"comment","n":65,"len":last_len})).unwrap();
        let revision = session.revision();
        let events = session.events_since(0).unwrap();
        let recovery_len = storage.0.borrow().recovery.len();
        let undo = session.undo.entries.len();
        // The changeset fits engine history, but max-sequence Record+48MiB assets+headers do not.
        assert!(session.dispatch("test.large", &json!({"op":"delete"})).is_err());
        assert_eq!(session.revision(), revision);
        assert_eq!(session.events_since(0).unwrap(), events);
        assert_eq!(storage.0.borrow().recovery.len(), recovery_len);
        assert_eq!(session.undo.entries.len(), undo);
        assert!(!session.file_status().recovery_required);
        // Move safely below both record and binary-frame limits, then exercise the actual future
        // checkpoint shape that omits every retained asset and must re-add them during undo.
        session.dispatch("test.large", &json!({"op":"comment","n":65,"len":last_len-4096})).unwrap();
        session.dispatch("test.large", &json!({"op":"delete"})).unwrap();
        assert!(session.document().canvases().is_empty());
        session.dispatch("file.save_as", &json!({"location":"empty.ncraft"})).unwrap();
        assert_eq!(session.assets().byte_len(), nodecraft_format::MAX_TOTAL_ASSET_BYTES as u64);
        session.dispatch("edit.undo", &Value::Null).unwrap();
        assert_eq!(session.document().canvases().get(&canvas).unwrap().nodes().len(), 3);
        let recovered = journal::recover(&storage.0.borrow().recovery).unwrap();
        assert_eq!(&recovered.snapshot.project, session.document());
        assert_eq!(recovered.snapshot.assets.byte_len(), nodecraft_format::MAX_TOTAL_ASSET_BYTES as u64);
        session.dispatch("edit.redo", &Value::Null).unwrap();
        assert!(session.document().canvases().is_empty());
    }
}

#[cfg(test)]
#[path = "persistence_tests.rs"]
mod persistence_tests;

#[cfg(test)]
#[path = "admission_tests.rs"]
mod admission_tests;

#[cfg(test)]
mod clipboard_tests;

#[cfg(test)]
mod media_storage_tests;
#[cfg(test)]
mod run_media_tests;

/// Project storage checkpointed off the UI thread for a session to take over (#367): see
/// [`Session::prepare_storage`].
pub struct PreparedStorage {
    storage: Box<dyn ProjectStorage + Send>,
    opening: crate::persistence::Opening,
    /// The document and assets it was checkpointed from, to check the session against.
    project: nodecraft_graph::Project,
    asset_hashes: Vec<nodecraft_types::Blake3>,
    /// Those assets, moved into the storage's context.
    assets: nodecraft_format::AssetStore,
}
