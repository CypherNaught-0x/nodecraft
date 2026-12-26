//! The app's runs (#409): the engine's [`RunHost`] on a tokio runtime, with provider adapters
//! built from the keychain on their own thread. In the browser (#118) the host runs on the page's
//! queue and adapters are built at once from the keys the page keeps ([`browser`]).
//!
//! Generate first makes sure the card's adapter is built ([`Runs::route`]). Building reads the
//! provider's key, which can show a keychain prompt, so it happens on the provider thread and
//! the quote waits for the answer ([`Tick::ready`]). Once the adapter is ready, the card is routed
//! to it and quoted as before. [`Runs::tick`] pumps the host once a frame and keeps what the
//! cards show: which are running and why the last run of one failed.
//!
//! With a run journal ([`Runs::open_journal`], #508, desktop only) jobs cut off by quitting or a crash are
//! followed again once their provider is set up ([`Runs::resume_waiting`]), and quitting leaves
//! running jobs at the provider instead of cancelling them.
use super::generate::RunKind;
use super::notices::{self, NoticeKind};
use nodecraft_engine::{
    Session,
    jobs::JobBudget,
    key_marks::{KeyMarks, Made},
    plugin_providers::GrantCheck,
    plugin_runtime::{PluginSnapshot, is_plugin},
    provider_routing::ProviderRouting,
    provider_setup::{self, HostEnv, ProviderSetup, Readiness},
    run_host::{HeldView, RunHost, RunNotice, VariationsLeft},
    run_jobs::{JobKey, JobState, JobView},
    run_journal::PluginGrant,
    secrets::SecretStore,
    settings::ProviderSettings,
};
#[cfg(not(target_arch = "wasm32"))]
use nodecraft_engine::{held_store::FileHeld, run_journal::FileJournal};
use nodecraft_exec::cost::{Budgets, UsageLog};
#[cfg(not(target_arch = "wasm32"))]
use nodecraft_exec::driver::{Runtime, TaskFuture};
use nodecraft_exec::planner::Links;
use nodecraft_providers::{Provider, http::Http};
use nodecraft_types::{CanvasId, Error, ErrorKind, GenerationId, NodeId, Value};
use std::collections::{BTreeMap, BTreeSet};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, Instant};

#[cfg(target_arch = "wasm32")]
mod browser;
mod new_key;
mod put_back;

/// Adapters the provider thread may be asked for before it answers; more fail as busy.
#[cfg(not(target_arch = "wasm32"))]
const ASKS: usize = 16;

/// What a card's jobs say, for views that ask about many cards each frame (#163).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct CardJobs {
    /// A job of it is queued or running.
    pub(super) live: bool,
    /// Its latest job was cancelled.
    pub(super) cancelled: bool,
    /// A job of it was or may have been charged with no result kept (`JobView::may_have_been_charged`).
    pub(super) maybe_charged: bool,
    /// Nobody knows whether a job of it was charged: a person has to settle it.
    pub(super) open_charge: bool,
    /// Whether it was charged was open once, and it turned out that nothing was.
    pub(super) uncharged: bool,
    /// A result of it is held for a decision (#369).
    pub(super) held: bool,
    /// A result made inside it is held, and its next run uses it instead of paying for it again.
    pub(super) kept: bool,
}

/// The engine's runtime over a tokio runtime the app owns.
#[cfg(not(target_arch = "wasm32"))]
struct Tokio {
    handle: tokio::runtime::Handle,
    start: Instant,
}

#[cfg(not(target_arch = "wasm32"))]
impl Runtime for Tokio {
    fn spawn(&self, task: TaskFuture<()>) {
        self.handle.spawn(task);
    }
    fn sleep(&self, ms: u64) -> TaskFuture<()> {
        // Spawned rather than created here, so the timer always belongs to the runtime, whichever
        // thread asks. A dropped sleep stops its timer too.
        let timer = Timer(self.handle.spawn(tokio::time::sleep(Duration::from_millis(ms))));
        Box::pin(async move {
            let mut timer = timer;
            let _ = (&mut timer.0).await;
        })
    }
    fn now_ms(&self) -> u64 {
        let now = u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX);
        #[cfg(test)]
        let now = now.saturating_add(LATER_MS.get());
        now
    }
}

#[cfg(test)]
thread_local! {
    /// Moves the run host's clock ahead on this thread, so a test needn't wait.
    pub(super) static LATER_MS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A sleep's timer task, aborted when the sleep is dropped unfinished.
#[cfg(not(target_arch = "wasm32"))]
struct Timer(tokio::task::JoinHandle<()>);
#[cfg(not(target_arch = "wasm32"))]
impl Drop for Timer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The notice while a card waits for its provider.
pub(super) const SETTING_UP: &str = "Setting up the provider…";

/// Who an adapter is built for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum For {
    /// The runs to come, in one key epoch.
    Next(u64),
    /// Runs that go on, whose key changed ([`new_key`]).
    Going(u64),
}

/// An adapter asked for, and what building it gave.
type Ask = (For, String, ProviderSettings);
type Answer = (Ask, Result<Made, Readiness>);
/// Builds one adapter; the app's reads the keychain ([`provider_setup::make`]).
#[cfg(not(target_arch = "wasm32"))]
type MakeMarked = Box<dyn Fn(&str, &ProviderSettings) -> Result<Made, Readiness> + Send>;
/// In the browser adapters are built on the page's one thread.
#[cfg(target_arch = "wasm32")]
type MakeMarked = Box<dyn Fn(&str, &ProviderSettings) -> Result<Made, Readiness>>;
/// Tests pass mocks, which mostly have no key.
#[cfg(test)]
pub(super) type Make = Box<dyn Fn(&str, &ProviderSettings) -> Result<Arc<dyn Provider>, Readiness> + Send>;
#[cfg(test)]
fn without_a_key(make: Make) -> MakeMarked {
    Box::new(move |adapter, settings| make(adapter, settings).map(Made::from))
}

/// Builds plugin brokers (#174) on a client that reaches public addresses only, so a template
/// can't aim a request at the person's own network.
struct PluginMaker {
    board: Board,
    /// Asks the plugin store whether a broker's grant still holds before it sends anything.
    grants: Grants,
    #[cfg(not(target_arch = "wasm32"))]
    http: Result<Arc<dyn Http>, String>,
}

impl PluginMaker {
    fn new(board: Board, grants: Grants) -> Self {
        Self {
            board,
            grants,
            #[cfg(not(target_arch = "wasm32"))]
            http: nodecraft_providers::http::ReqwestHttp::public_only().map(|h| Arc::new(h) as Arc<dyn Http>).map_err(|e| e.message),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn make(&self, adapter: &str, keys: &dyn SecretStore) -> Result<Arc<dyn Provider>, Readiness> {
        let provider = self.board.lock().unwrap_or_else(std::sync::PoisonError::into_inner).provider(adapter).cloned();
        let provider = provider.ok_or_else(|| Readiness::NotSetUp("that plugin isn't enabled".into()))?;
        let http = self.http.clone().map_err(Readiness::Failed)?;
        let grants = self.grants.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        nodecraft_engine::plugin_providers::broker(adapter, &provider, keys, http, grants)
    }

    /// The browser can't keep a request to public addresses, so plugin providers don't run there.
    #[cfg(target_arch = "wasm32")]
    fn make(&self, _: &str, _: &dyn SecretStore) -> Result<Arc<dyn Provider>, Readiness> {
        let _ = (&self.board, &self.grants);
        Err(Readiness::NotSetUp("plugin providers run in the desktop app only".into()))
    }
}

/// Builds adapters as runs ask for them.
enum Maker {
    /// On a thread: the keychain may show an unlock prompt, which must never block a frame.
    #[cfg(not(target_arch = "wasm32"))]
    Thread { asks: SyncSender<Ask>, made: Receiver<Answer> },
    /// At once, in the browser: its key store answers without a prompt. They are handed over on
    /// the next tick, as the thread's are.
    #[cfg(any(test, target_arch = "wasm32"))]
    Inline { make: MakeMarked, made: Vec<Answer> },
}

impl Maker {
    #[cfg(not(target_arch = "wasm32"))]
    fn spawn(make: MakeMarked) -> Result<Self, Error> {
        let (asks, inbox) = sync_channel::<Ask>(ASKS);
        let (outbox, made) = sync_channel::<Answer>(ASKS);
        std::thread::Builder::new()
            .name("nodecraft-providers".into())
            .spawn(move || {
                for ask in inbox {
                    let (_, adapter, settings) = &ask;
                    // A keychain backend that panics fails this adapter, not the thread.
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(adapter, settings)))
                        .unwrap_or_else(|_| Err(Readiness::Failed("setting it up failed unexpectedly".into())));
                    if outbox.send((ask, result)).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| Error::new(ErrorKind::Unsupported, format!("can't start the provider thread: {e}")))?;
        Ok(Self::Thread { asks, made })
    }

    #[cfg(target_arch = "wasm32")]
    fn spawn(make: MakeMarked) -> Result<Self, Error> {
        Ok(Self::inline(make))
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    fn inline(make: MakeMarked) -> Self {
        Self::Inline { make, made: Vec::new() }
    }

    fn ask(&mut self, ask: Ask) -> Result<(), Error> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Thread { asks, .. } => match asks.try_send(ask) {
                Ok(()) => Ok(()),
                Err(TrySendError::Full(_)) => Err(Error::new(ErrorKind::Busy, "providers are still being set up; try again")),
                Err(TrySendError::Disconnected(_)) => Err(Error::new(ErrorKind::Internal, "the provider thread has stopped")),
            },
            #[cfg(any(test, target_arch = "wasm32"))]
            Self::Inline { make, made } => {
                let result = make(&ask.1, &ask.2);
                made.push((ask, result));
                Ok(())
            }
        }
    }

    fn made(&mut self) -> Vec<Answer> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Thread { made, .. } => made.try_iter().collect(),
            #[cfg(any(test, target_arch = "wasm32"))]
            Self::Inline { made, .. } => std::mem::take(made),
        }
    }
}

/// Whether a card can be quoted now.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Route {
    /// These providers can't run, and why, by setup slot. Nothing is quoted; each is tried afresh
    /// next time.
    NotReady(Vec<(String, Readiness)>),
    /// Its provider is routed (or it needs none): quote it.
    Ready,
    /// Its provider is being set up; [`Tick::ready`] names the card once it is.
    Waiting,
}

/// A run waiting for its providers to be set up.
#[derive(Clone)]
struct Waiting {
    canvas: CanvasId,
    nodes: Vec<NodeId>,
    kind: RunKind,
    /// Adapters asked for and not yet answered.
    pending: BTreeSet<String>,
    settings: ProviderSettings,
}

/// What one frame's pump brought.
#[derive(Default)]
pub(super) struct Tick {
    /// A run whose providers are now set up, to quote again.
    pub ready: Option<(Vec<NodeId>, RunKind)>,
    /// A card stopped waiting for its provider without being quoted (it's on another canvas).
    pub abandoned: bool,
    /// Something to tell the person, with its kind: a run that couldn't start or a provider
    /// that can't run.
    pub notice: Option<(NoticeKind, String)>,
    /// The card `notice` names, when it says that card failed.
    pub show: Option<(CanvasId, NodeId)>,
    /// The cards whose failures are all that `notice` tells of.
    pub failed: Vec<((CanvasId, NodeId), notices::Work)>,
    /// Providers answered `run.estimate` requests (#663), or they couldn't ask them.
    pub estimated: Vec<Estimated>,
    /// A Soul ID training was recorded, so the account's Soul IDs are worth fetching again (#680).
    pub trained: bool,
    /// Runs that are over or need a decision, for a window that isn't in front (#1233).
    #[cfg(not(target_arch = "wasm32"))]
    pub news: Vec<nodecraft_engine::run_host::RunNews>,
}

/// What going on with the cards whose last run failed or was stopped has to make, as of a revision of
/// a session.
#[derive(Default)]
struct Left {
    /// In order, and whether it is a technique.
    cards: Vec<((CanvasId, NodeId), VariationsLeft, bool)>,
    at: Option<(Arc<()>, u64)>,
}

/// What feeds what on a canvas, as of a revision of a session.
struct WiredAt {
    session: Arc<()>,
    revision: u64,
    canvas: CanvasId,
    links: Arc<Links>,
}

/// Why a card's last run gave nothing.
struct Failure {
    reason: String,
    /// It made no job for the card, so it sent nothing.
    unsent: bool,
}

/// The cards a run that failed didn't get to, and how the canvas is wired.
pub(super) struct LeftWaiting {
    /// The cards whose last run failed or was stopped, and whether that was while they waited for
    /// another's result.
    failed: BTreeMap<NodeId, bool>,
    links: Arc<Links>,
}

impl LeftWaiting {
    /// `node`, the cards that were waiting for its result, any other failed card those need too, and
    /// whatever lies between two of them; only `node` when none was waiting, or when its result is
    /// there by now (a held one was kept): making it again would only charge for it twice. A card that
    /// was bypassed since is out of it: with `node` itself bypassed, these are the others.
    ///
    /// What lies between is there whatever became of it since. A card can have its result by now
    /// (worked out live, run by hand, put on it), and that is still made from what the card before it
    /// had: left out, the next paid card would be bought with it.
    pub(super) fn with(&self, node: NodeId) -> Vec<NodeId> {
        if !self.failed.contains_key(&node) {
            return vec![node];
        }
        let waited = |id: &NodeId| self.failed.get(id) == Some(&true);
        let mut cards: BTreeSet<NodeId> = self.links.after(&[node].into()).into_iter().filter(waited).collect();
        if cards.is_empty() || !self.links.is_bypassed(node) {
            cards.insert(node);
        }
        if cards.len() > 1 {
            cards.extend(self.links.before(&cards).into_iter().filter(|id| self.failed.contains_key(id)));
            cards.extend(self.links.between(&cards));
        }
        cards.into_iter().collect()
    }

    /// Those of `cards`, from [`Self::with`], that one run can make. The others come after a batch
    /// that this run makes results for, and wait for a later one.
    pub(super) fn now(&self, cards: &[NodeId]) -> BTreeSet<NodeId> {
        self.links.going_on(&cards.iter().copied().collect()).0
    }
}

/// How the `run.estimate` that returned `request` ended.
pub(super) enum Estimated {
    /// The providers answered; `unquoted` jobs had no price.
    Answered {
        request: u64,
        unquoted: usize,
    },
    Failed {
        request: u64,
        reason: String,
    },
}

/// The catalog model whose recorded result is a new identity on the Higgsfield account.
const SOUL_TRAINER: &str = "higgsfield.soul-id-trainer";

pub(super) struct Runs {
    host: RunHost,
    setup: ProviderSetup,
    maker: Maker,
    /// Adapters asked for in this epoch and not yet answered.
    asked: BTreeSet<String>,
    /// Bumped when a key changes: adapters asked for before then are built with the old key.
    epoch: u64,
    /// The adapters that runs may go on with, for when their key changes.
    new_keys: new_key::NewKeys,
    /// What tells later whether a request was sent with the key in use then.
    marks: KeyMarks,
    /// The run waiting for its adapters.
    waiting: Option<Waiting>,
    /// Why the last run of a card failed, until it runs again.
    failed: BTreeMap<(CanvasId, NodeId), Failure>,
    /// The cards whose last run was stopped, until they run again, and whether that was before
    /// anything of them was sent.
    stopped: BTreeMap<(CanvasId, NodeId), bool>,
    left: Left,
    /// Failed jobs whose card has its result by now without another run.
    put_right: BTreeSet<JobKey>,
    /// The cards of such jobs whose failure said that they may be billed all the same, until they run again.
    unsettled: BTreeSet<(CanvasId, NodeId)>,
    /// How the canvas shown is wired, while cards on it were left without their turn.
    links: Option<WiredAt>,
    /// The last run of a card that ended without all it was asked for.
    short: BTreeMap<(CanvasId, NodeId), u64>,
    asked_for: put_back::Asked,
    /// Cards with no job yet that wait for another's result, and the running cards something not
    /// sent yet waits for.
    waiting_cards: BTreeSet<(CanvasId, NodeId)>,
    holding: BTreeSet<(CanvasId, NodeId)>,
    running: BTreeSet<(CanvasId, NodeId)>,
    /// The Convert for editing cards that a card runs after, once they have converted its videos.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) converting: Vec<(CanvasId, Vec<NodeId>, NodeId)>,
    /// Every job the host is running or recently ran, for the queue panel.
    jobs: Vec<JobView>,
    /// Results the host couldn't keep, waiting for a decision (#369).
    held: Vec<HeldView>,
    /// What each card's jobs and held results say, rebuilt whenever they are read: a sheet asks
    /// for every row each frame, which must not scan every job per row (#163).
    cards: BTreeMap<(CanvasId, NodeId), CardJobs>,
    /// The host's cards possibly charged with no result kept, which outlive their job views.
    charged: BTreeSet<(CanvasId, NodeId)>,
    /// Runs the host's tasks; shut down without waiting when the app closes.
    #[cfg(not(target_arch = "wasm32"))]
    tokio: Option<tokio::runtime::Runtime>,
    /// The runtime and HTTP client runs use, lent to the keychain worker for `keys.test` (#237).
    #[cfg(not(target_arch = "wasm32"))]
    runtime: Arc<dyn Runtime>,
    #[cfg(not(target_arch = "wasm32"))]
    http: Option<Arc<dyn Http>>,
    /// The provider settings `keys.test` checks against as the app last saved them, so Test
    /// follows an endpoint changed in the keys panel (#962).
    #[cfg(not(target_arch = "wasm32"))]
    key_settings: Arc<Mutex<ProviderSettings>>,
    /// Why the run journal couldn't be opened, told on the first frame.
    journal_problem: Option<String>,
    /// The run journal wasn't there, or couldn't be read.
    #[cfg(not(target_arch = "wasm32"))]
    journal_lost: bool,
    /// The plugin providers the provider thread may build brokers for (#174).
    plugins: Board,
    plugin_grants: Grants,
    /// Whether the plugin store has been read, so a plugin missing from `plugins` is gone and
    /// not just still loading.
    plugins_known: bool,
}

/// Where the adapter for `target` is kept. A ComfyUI job goes back to the server it was sent to (#864); one
/// sent before servers had names, to the default server. A server since removed leaves its jobs waiting.
fn slot_of(target: &nodecraft_types::ProviderTarget, settings: &ProviderSettings) -> Option<String> {
    let adapter = target.adapter();
    Some(match (adapter, target.instance()) {
        ("comfyui", Some(instance)) => {
            let server = settings.comfy_servers().into_iter().find(|server| provider_setup::comfy_instance(&server.name) == Some(instance))?;
            provider_setup::comfy_slot(&server.name)
        }
        ("comfyui", None) => settings.default_comfy().map_or_else(|| adapter.to_owned(), |server| provider_setup::comfy_slot(&server.name)),
        // One whose named key was removed leaves its jobs waiting, as a removed server does.
        (_, Some(instance)) if provider_setup::key_account(adapter).is_some() => nodecraft_engine::named_keys::slot_of_instance(adapter, instance, settings)?,
        _ => adapter.to_owned(),
    })
}

/// The session's plugins as the provider thread last saw them.
type Board = Arc<Mutex<Arc<PluginSnapshot>>>;
/// How brokers recheck their grant, shared with the provider thread.
type Grants = Arc<Mutex<GrantCheck>>;

impl Runs {
    /// The runtime, HTTP client and provider thread, with adapters reading their keys from
    /// `keys`; registers `run.start` in `services`.
    pub(super) fn new(services: &mut nodecraft_engine::commands::Services, keys: Arc<dyn SecretStore>) -> Result<Self, Error> {
        let http: Arc<dyn Http> = Arc::new(nodecraft_providers::http::ReqwestHttp::new().map_err(|e| Error::new(ErrorKind::Unsupported, e.message))?);
        let now_ms = monotonic_ms();
        // ComfyUI's progress socket; the browser reports progress by polling only.
        #[cfg(not(target_arch = "wasm32"))]
        let progress: Option<Arc<dyn nodecraft_providers::comfyui::progress::Feeds>> =
            Some(Arc::new(nodecraft_providers::comfyui::progress::native::NativeFeeds { pictures: true }));
        #[cfg(target_arch = "wasm32")]
        let progress: Option<Arc<dyn nodecraft_providers::comfyui::progress::Feeds>> = None;
        #[cfg(not(target_arch = "wasm32"))]
        let key_http = Arc::clone(&http);
        let board = Board::default();
        let grants = Grants::new(Mutex::new(GrantCheck::this_window()));
        let plugins = PluginMaker::new(Arc::clone(&board), Arc::clone(&grants));
        let marks = KeyMarks::default();
        let marking = marks.clone();
        let mut runs = Self::on(
            services,
            Maker::spawn(Box::new(move |adapter, settings| {
                marking.make(adapter, settings, keys.as_ref(), |keys| {
                    if is_plugin(adapter) {
                        return plugins.make(adapter, keys);
                    }
                    let env = HostEnv { keys, http: http.clone(), settings, now_ms: now_ms.clone(), progress: progress.clone() };
                    provider_setup::make(adapter, &env)
                })
            }))?,
        )?;
        runs.marks = marks;
        runs.plugins = board;
        runs.plugin_grants = grants;
        #[cfg(not(target_arch = "wasm32"))]
        {
            runs.http = Some(key_http);
        }
        Ok(runs)
    }

    #[cfg(not(target_arch = "wasm32"))]
    /// Publishes the session's plugin providers to the provider thread (#174). When they
    /// changed, every adapter is forgotten, so no run goes to a broker built under a grant that
    /// is gone (it would refuse anyway) and a new provider is built afresh. `loaded` says the
    /// plugin store was just read in full and published, so restored jobs of a plugin that isn't
    /// there can be given up; until the next such read, they wait.
    pub(super) fn set_plugins(&mut self, session: &mut Session, loaded: bool) -> Result<(), Error> {
        self.plugins_known = loaded;
        let next = Arc::clone(session.plugins());
        let changed = {
            let mut board = self.plugins.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let changed = !board.same_providers(&next);
            *board = next;
            changed
        };
        if changed {
            self.forget_adapters(session)?;
        }
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    /// How plugin brokers built from now on recheck their grant before each request (#174): the
    /// desktop reads the shared plugin store, so a revoke in another window stops them at once.
    pub(super) fn set_plugin_grants(&mut self, grants: GrantCheck) {
        *self.plugin_grants.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = grants;
    }

    /// [`Self::new`] with adapters built by `make`.
    #[cfg(test)]
    pub(super) fn with_maker(services: &mut nodecraft_engine::commands::Services, make: Make) -> Result<Self, Error> {
        Self::on(services, Maker::spawn(without_a_key(make))?)
    }

    /// The same, reading keys from `keys` as [`Self::new`] does; `inline` as the browser does.
    #[cfg(test)]
    pub(super) fn with_keys(
        services: &mut nodecraft_engine::commands::Services,
        inline: bool,
        keys: Arc<dyn SecretStore>,
        make: impl Fn(&str, &dyn SecretStore) -> Result<Arc<dyn Provider>, Readiness> + Send + 'static,
    ) -> Result<Self, Error> {
        let marks = KeyMarks::default();
        let marking = marks.clone();
        let make: MakeMarked = Box::new(move |adapter, settings| marking.make(adapter, settings, keys.as_ref(), |keys| make(adapter, keys)));
        let mut runs = Self::on(services, if inline { Maker::inline(make) } else { Maker::spawn(make)? })?;
        runs.marks = marks;
        Ok(runs)
    }

    /// [`Self::with_maker`] building adapters at once, as the browser does.
    #[cfg(test)]
    pub(super) fn with_inline_maker(services: &mut nodecraft_engine::commands::Services, make: Make) -> Result<Self, Error> {
        Self::on(services, Maker::inline(without_a_key(make)))
    }

    /// Gives `keys.test` checks `http`, as [`Self::new`] gives them the runs' client.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) fn with_key_http(mut self, http: Arc<dyn Http>) -> Self {
        self.http = Some(http);
        self
    }

    fn on(services: &mut nodecraft_engine::commands::Services, maker: Maker) -> Result<Self, Error> {
        #[cfg(not(target_arch = "wasm32"))]
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("nodecraft-runs")
            .enable_all()
            .build()
            .map_err(|e| Error::new(ErrorKind::Unsupported, format!("can't start the run threads: {e}")))?;
        #[cfg(not(target_arch = "wasm32"))]
        let runtime = Arc::new(Tokio { handle: tokio.handle().clone(), start: Instant::now() });
        #[cfg(target_arch = "wasm32")]
        let runtime = Arc::new(browser::Page::new());
        #[cfg(not(target_arch = "wasm32"))]
        let key_runtime: Arc<dyn Runtime> = runtime.clone();
        let mut id = [0u8; 8];
        getrandom::fill(&mut id).map_err(|_| Error::new(ErrorKind::Internal, "session identity entropy is unavailable"))?;
        let budget = JobBudget {
            log: Arc::new(Mutex::new(UsageLog::default())),
            budgets: Arc::new(Mutex::new(Budgets::default())),
            session: id.iter().map(|b| format!("{b:02x}")).collect(),
            wall_clock_ms: wall_clock_ms(),
        };
        // A speech card plays its sound while it arrives (#875), on the desktop and, with the
        // page's own player and `fetch` stream, in the browser (#1070).
        let host = RunHost::new(runtime, budget).with_previews(true);
        host.register(services)?;
        host.register_estimates(services)?;
        host.register_ownership(services)?;
        host.register_resolution(services)?;
        Ok(Self {
            host,
            setup: ProviderSetup::default(),
            maker,
            asked: BTreeSet::new(),
            epoch: 0,
            new_keys: Default::default(),
            marks: KeyMarks::default(),
            waiting: None,
            failed: BTreeMap::new(),
            stopped: BTreeMap::new(),
            left: Default::default(),
            links: None,
            put_right: BTreeSet::new(),
            unsettled: BTreeSet::new(),
            short: BTreeMap::new(),
            asked_for: Default::default(),
            waiting_cards: BTreeSet::new(),
            holding: BTreeSet::new(),
            running: BTreeSet::new(),
            #[cfg(not(target_arch = "wasm32"))]
            converting: Vec::new(),
            jobs: Vec::new(),
            held: Vec::new(),
            cards: BTreeMap::new(),
            charged: BTreeSet::new(),
            #[cfg(not(target_arch = "wasm32"))]
            tokio: Some(tokio),
            #[cfg(not(target_arch = "wasm32"))]
            runtime: key_runtime,
            #[cfg(not(target_arch = "wasm32"))]
            http: None,
            #[cfg(not(target_arch = "wasm32"))]
            key_settings: Arc::default(),
            journal_problem: None,
            #[cfg(not(target_arch = "wasm32"))]
            journal_lost: false,
            plugins: Board::default(),
            plugin_grants: Grants::new(Mutex::new(GrantCheck::this_window())),
            plugins_known: false,
        })
    }

    /// Where the keychain worker sends `keys.test` checks: the runs' own runtime and HTTP client,
    /// so a check goes out like a run's request does. `None` for a test host without a client.
    #[cfg(not(target_arch = "wasm32"))]
    /// `dir` is the settings folder the app's store writes, read afresh at each check.
    pub(super) fn key_test_host(
        &self,
        loaded: nodecraft_engine::settings::ProviderSettings,
        dir: Option<std::path::PathBuf>,
    ) -> Option<nodecraft_engine::key_test::KeyTestHost> {
        let http = self.http.clone()?;
        self.keep_key_settings(&loaded);
        // The settings as the app last saved them (first those loaded at startup) and the file
        // as it is now, read at each check: either marking the account redirected is enough
        // (#960), so an unreadable file never lowers protection below what was loaded, and a
        // check goes to a custom endpoint only when both name the same one (#962).
        let kept = Arc::clone(&self.key_settings);
        let providers: nodecraft_engine::key_test::ProviderSettingsSource = Arc::new(move || {
            let saved = kept.lock().map(|settings| settings.clone()).unwrap_or_else(|poisoned| poisoned.into_inner().clone());
            let file = match &dir {
                Some(dir) => nodecraft_engine::settings::peek_at(dir),
                None => nodecraft_engine::settings::peek(),
            };
            vec![saved, file.providers]
        });
        Some(nodecraft_engine::key_test::KeyTestHost { runtime: Arc::clone(&self.runtime), http, providers: Some(providers) })
    }

    /// The caps later quotes and jobs are checked against (#201).
    pub(super) fn set_budgets(&self, session: &mut Session, budgets: Budgets) {
        self.host.set_budgets(session, budgets);
    }

    /// What this session, everything and the open project have spent so far.
    pub(super) fn spent(&self, session: &Session) -> nodecraft_exec::cost::Spent {
        self.host.spent(Some(session.document().id()))
    }

    pub(super) fn agent_chat_refusal(&self, project: nodecraft_types::ProjectId) -> Option<String> {
        self.host.agent_chat_refusal(project)
    }

    pub(super) fn charge_agent_chat(
        &mut self,
        session: &mut Session,
        chat: &nodecraft_engine::run_host::AgentChat,
        end: nodecraft_engine::run_host::ChatEnd<'_>,
    ) -> Result<(), Error> {
        self.host.charge_agent_chat(session, chat, end)
    }

    /// What waits for `project`, if another took its place.
    pub(super) fn left_for(&self, project: nodecraft_types::ProjectId) -> nodecraft_engine::run_host::LeftFor {
        self.host.left_for(project)
    }

    /// Checks quotes against the open project's spending, after another project was opened.
    pub(super) fn project_opened(&self, session: &mut Session) {
        self.host.install(session);
    }

    /// The ffmpeg and ffprobe the settings name, for the Timeline's renders (#109).
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn set_video_tools(&mut self, tools: Option<(&std::path::Path, &std::path::Path)>) {
        self.host.set_video_tools(tools);
    }

    /// Keeps runs in the journal at `path` across restarts (see the module docs), restoring
    /// what it holds, and held results in the `held` folder beside it (#614). Call before
    /// [`Self::install`], and only while this window owns `path`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn open_journal(&mut self, path: std::path::PathBuf) {
        let held = path.with_file_name("held");
        let mut problems = Vec::new();
        // Before the first adapter is made. Without it a request whose reply was lost is only never asked for
        // by itself after a restart.
        if let Some(Err(error)) = path.parent().map(|dir| self.marks.keep_in(dir)) {
            log::warn!("run journal: {}", error.message);
        }
        self.journal_lost = !path.exists();
        if let Err(error) = self.host.open_journal(Box::new(FileJournal::at(path))) {
            self.journal_lost = true;
            log::warn!("run journal: {}", error.message);
            problems.push(format!("Runs from the last session couldn't be restored: {}", error.message));
        }
        if let Err(error) = self.host.open_held(Box::new(FileHeld::at(held))) {
            log::warn!("held results: {}", error.message);
            problems.push(format!("Results held from the last session: {}", error.message));
        }
        // Restored results show in the queue panel before anything runs.
        self.read_held();
        if !problems.is_empty() {
            self.journal_problem = Some(problems.join("\n"));
        }
    }

    /// Counts what this computer's other NodeCraft programs spend (`nodecraft-cli`, further windows)
    /// against the caps, and tells them what is spent here (#1239), in the settings folder `settings`.
    /// `journal` is the run journal, in the window that keeps it. Call after [`Self::open_journal`]
    /// and before [`Self::install`].
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn share_spending(&mut self, settings: &std::path::Path, journal: Option<&std::path::Path>) {
        let shared = match journal {
            Some(journal) => self.host.share_app_spending(settings, journal, self.journal_lost),
            None => nodecraft_engine::spending::record::SpendingRecord::window(settings).map(|record| self.host.share_spending(Arc::new(record))),
        };
        if let Err(error) = shared {
            log::warn!("spending record: {}", error.message);
        }
    }

    /// What other NodeCraft programs that still run spent: it counts in the caps, and isn't in this
    /// window's usage log yet.
    pub(super) fn spent_elsewhere(&self) -> nodecraft_engine::spending::Outside {
        self.host.spent_elsewhere()
    }

    /// Follows jobs restored from the journal whose provider is ready, and asks for the
    /// providers of the others. A provider that can't run leaves its jobs waiting (their charges
    /// stay counted) until it can, or until the next launch.
    pub(super) fn resume_waiting(&mut self, session: &Session, settings: &ProviderSettings) {
        if !self.host.has_waiting() {
            return;
        }
        let project = session.document().id();
        let looked_at = self.host.waiting_for_replies();
        self.new_keys.look_again.retain(|target| looked_at.contains(target));
        let mut targets = self.host.waiting_targets(project);
        targets.extend(self.new_keys.look_again.iter().cloned());
        for target in targets {
            let adapter = target.adapter().to_owned();
            if is_plugin(&adapter) {
                // A plugin's broker is built from its grant, which is known once the store is read.
                if !self.plugins_known {
                    continue;
                }
                let current = self.plugins.lock().unwrap_or_else(std::sync::PoisonError::into_inner).provider(&adapter).map(|p| PluginGrant::of(&p.stamp));
                let Some(current) = current else {
                    self.host.abandon(project, &adapter, "its plugin is no longer enabled or granted");
                    continue;
                };
                // Only jobs sent under the grant that stands now are followed; the broker checks
                // that grant against the store before every poll.
                self.host.abandon_other_grants(project, &adapter, &current);
                if !self.host.waiting_targets(project).contains(&target) {
                    continue;
                }
            }
            let Some(slot) = slot_of(&target, settings) else { continue };
            match self.setup.readiness(&slot) {
                Some(Readiness::Ready) => match self.setup.registered(&slot, target.instance()) {
                    Some(Ok(binding)) => {
                        self.host.resume(session, &binding);
                        self.new_keys.look_again.remove(&target);
                    }
                    Some(Err(error)) => log::warn!("can't resume jobs on {adapter}: {}", error.message),
                    None => {}
                },
                Some(Readiness::NeedsKey { .. }) => {
                    self.host.without_key(&target);
                    self.new_keys.look_again.remove(&target);
                }
                Some(_) => {}
                None => {
                    // Asked again on a later frame if the thread is busy.
                    let _ = self.ask(&slot, settings);
                }
            }
        }
    }

    /// Whether restored jobs wait for their provider.
    pub(super) fn has_waiting(&self) -> bool {
        self.host.has_waiting()
    }

    /// Puts the budget resources in place, before the first quote.
    pub(super) fn install(&self, session: &mut Session) {
        self.host.install(session);
    }

    /// Refreshes the usage snapshot after a charge-ownership decision, so the review panel reads
    /// the log as it now is.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn sync_usage(&self, session: &mut Session) {
        self.host.sync_usage(session);
    }

    /// Routes the cards a run of `ids` will run (the cards alone, or with their stale or unrun
    /// upstream for a refresh; `stale` is the canvas's stale set) to their providers when those
    /// are set up, or asks for them to be.
    pub(super) fn route(
        &mut self,
        session: &mut Session,
        canvas: CanvasId,
        ids: &[NodeId],
        kind: RunKind,
        stale: &BTreeSet<NodeId>,
        settings: &ProviderSettings,
    ) -> Result<Route, Error> {
        let (adapters, inner) = adapters_of(session, canvas, settings);
        let mut reached: BTreeSet<NodeId> = match kind {
            RunKind::Generate | RunKind::Continue | RunKind::Further | RunKind::Again => ids.iter().copied().collect(),
            RunKind::Refresh | RunKind::Changed | RunKind::Workflow => with_upstream(session, canvas, ids, stale),
            // One that can't be planned asks for none; its quote then says why.
            RunKind::FromHere => nodecraft_engine::run_cmds::from_here_steps(session, canvas, ids, settings).unwrap_or_default(),
        };
        // A technique node runs the nodes inlined for it.
        reached.extend(inner.iter().filter(|(_, owner)| reached.contains(owner)).map(|(id, _)| *id).collect::<Vec<_>>());
        let needed: BTreeSet<String> = reached.iter().filter_map(|node| adapters.get(node).cloned()).collect();
        let mut pending = BTreeSet::new();
        let mut unready = Vec::new();
        for adapter in needed {
            match self.setup.readiness(&adapter) {
                Some(Readiness::Ready) => {}
                Some(other) => {
                    unready.push((adapter.clone(), other.clone()));
                    // Tried afresh next time: the person may add the key or the server meanwhile.
                    self.setup.forget(&adapter);
                }
                None => {
                    self.ask(&adapter, settings)?;
                    pending.insert(adapter);
                }
            }
        }
        if !unready.is_empty() {
            return Ok(Route::NotReady(unready));
        }
        if !pending.is_empty() {
            self.waiting = Some(Waiting { canvas, nodes: ids.to_vec(), kind, pending, settings: settings.clone() });
            return Ok(Route::Waiting);
        }
        // Every card whose provider is ready, so a run of more than these cards reaches its
        // providers too.
        let ready = adapters.iter().filter(|(_, a)| self.setup.readiness(a) == Some(&Readiness::Ready)).map(|(node, a)| (*node, a.as_str()));
        session.set_provider_routing(self.setup.routing_for(ready, settings)?)?;
        Ok(Route::Ready)
    }

    /// The cards that a run waiting for its provider leaves for a later one, to be told of when it is
    /// quoted.
    pub(super) fn leaves(&mut self, cards: &[NodeId]) {
        if let Some(waiting) = &mut self.waiting {
            waiting.nodes.extend(cards);
        }
    }

    /// Asks the provider thread for `adapter`, unless it already was in this epoch.
    fn ask(&mut self, adapter: &str, settings: &ProviderSettings) -> Result<(), Error> {
        if self.asked.contains(adapter) {
            return Ok(());
        }
        self.maker.ask((For::Next(self.epoch), adapter.to_owned(), settings.clone()))?;
        self.asked.insert(adapter.to_owned());
        Ok(())
    }

    /// Whether a card is waiting for its provider.
    pub(super) fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    #[cfg(test)]
    pub(super) fn waits_for(&self, adapter: &str) -> bool {
        self.waiting.as_ref().is_some_and(|waiting| waiting.pending.contains(adapter))
    }

    #[cfg(test)]
    pub(super) fn has_cached_adapters(&self) -> bool {
        self.setup.adapters().next().is_some()
    }

    /// Forgets every adapter, so the next run reads keys again (after one was saved or deleted).
    /// The session's routing goes too, so nothing quotes or starts on an adapter holding the old
    /// key, and one still being built with it is dropped when it arrives. A card waiting for its
    /// provider is asked for again.
    pub(super) fn forget_adapters(&mut self, session: &mut Session) -> Result<(), Error> {
        let adapters: Vec<String> = self.setup.adapters().map(|(adapter, _)| adapter.to_owned()).collect();
        for adapter in adapters {
            self.setup.forget(&adapter);
        }
        self.rebuild(session)
    }

    #[cfg(not(target_arch = "wasm32"))]
    /// Forgets the adapter of the ComfyUI server called `name` alone, after it changed or was
    /// removed (#864): other servers and providers keep theirs. Builds in flight are asked again
    /// with `settings`, since they read the old ones.
    pub(super) fn forget_comfy_server(&mut self, session: &mut Session, name: &str, settings: &ProviderSettings) -> Result<(), Error> {
        if let Some(waiting) = &mut self.waiting {
            waiting.settings = settings.clone();
        }
        self.host.set_server_limits(settings);
        self.setup.forget(&provider_setup::comfy_slot(name));
        // A card that found no server tries again.
        self.setup.forget("comfyui");
        self.rebuild(session)
    }

    /// Drops builds in flight and the session's routing, and asks again for what a waiting card
    /// needs.
    fn rebuild(&mut self, session: &mut Session) -> Result<(), Error> {
        self.epoch = self.epoch.wrapping_add(1);
        self.asked.clear();
        session.set_provider_routing(ProviderRouting::default())?;
        if let Some(waiting) = self.waiting.clone() {
            for adapter in &waiting.pending {
                if let Err(error) = self.ask(adapter, &waiting.settings) {
                    self.waiting = None;
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn keep_key_settings(&self, settings: &ProviderSettings) {
        match self.key_settings.lock() {
            Ok(mut kept) => *kept = settings.clone(),
            Err(poisoned) => *poisoned.into_inner() = settings.clone(),
        }
    }

    pub(super) fn settings_changed(&mut self, session: &mut Session, settings: &ProviderSettings) -> Result<(), Error> {
        if let Some(waiting) = &mut self.waiting {
            waiting.settings = settings.clone();
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.keep_key_settings(settings);
        self.host.set_server_limits(settings);
        self.forget_adapters(session)
    }

    /// One frame: takes built adapters and pumps the host.
    pub(super) fn tick(&mut self, session: &mut Session, canvas: CanvasId) -> Tick {
        let mut tick = Tick::default();
        let made = self.maker.made();
        for ((whom, adapter, settings), result) in made {
            match whom {
                For::Next(epoch) if epoch == self.epoch => {}
                For::Next(_) => continue,
                For::Going(id) => {
                    self.key_made(id, result);
                    continue;
                }
            }
            self.asked.remove(&adapter);
            self.setup.forget(&adapter);
            self.setup.ensure(&adapter, |_| result);
            self.built(&adapter, settings);
            if let Some(waiting) = &mut self.waiting
                && waiting.pending.remove(&adapter)
                && waiting.pending.is_empty()
            {
                if waiting.canvas == canvas {
                    tick.ready = Some((std::mem::take(&mut waiting.nodes), waiting.kind));
                } else {
                    tick.abandoned = true;
                }
                self.waiting = None;
            }
        }
        self.ask_for_keys();
        let mut told: Vec<(NoticeKind, String)> = self.journal_problem.take().map(|problem| (NoticeKind::Error, problem)).into_iter().collect();
        // The cards that failed, and the first of them with what is said of it.
        let mut failed = Vec::new();
        let mut first: Option<(String, (CanvasId, NodeId))> = None;
        let mut any = false;
        for notice in self.host.pump(session) {
            any = true;
            // The kind comes from one place for every run event (#1110).
            let kind = notices::kind_for(&notice).unwrap_or(NoticeKind::Info);
            let mut say = |text: String| told.push((kind, text));
            let unsent = matches!(notice, RunNotice::Failed { unsent: true, .. });
            match notice {
                RunNotice::Started { canvas, nodes } => {
                    for node in nodes {
                        self.failed.remove(&(canvas, node));
                        self.stopped.remove(&(canvas, node));
                        self.unsettled.remove(&(canvas, node));
                    }
                }
                RunNotice::Recorded { canvas, node } => {
                    self.failed.remove(&(canvas, node));
                    self.stopped.remove(&(canvas, node));
                    self.unsettled.remove(&(canvas, node));
                    let card = session.document().canvases().get(&canvas).and_then(|c| c.nodes().get(&node));
                    tick.trained |= card.is_some_and(|card| matches!(card.params.get("model"), Some(Value::Text(model)) if model == SOUL_TRAINER));
                }
                RunNotice::Cancelled { canvas, node } => {
                    self.failed.remove(&(canvas, node));
                    self.stopped.insert((canvas, node), false);
                    self.fell_short((canvas, node));
                }
                RunNotice::Stopped { canvas, node } => {
                    self.failed.remove(&(canvas, node));
                    self.stopped.insert((canvas, node), true);
                    self.fell_short((canvas, node));
                }
                RunNotice::Failed { canvas, node, reason, .. } | RunNotice::Unaccounted { canvas, node, reason } => {
                    let card = session.document().canvases().get(&canvas).and_then(|c| c.nodes().get(&node));
                    let text = match card {
                        Some(card) => {
                            let title = crate::card::title(card, session.kinds().get(&card.kind).ok().map(|kind| kind.descriptor()));
                            match nodecraft_engine::run_jobs::refused_for_money(&reason).filter(|_| nodecraft_engine::run_jobs::is_limit_stop(&reason)) {
                                // What to do about it is on the card, in the words of its button.
                                Some((_, limit)) => format!("“{title}” isn't finished: {}", limit.split_once(';').map_or(limit, |(limit, _)| limit)),
                                None => {
                                    super::provider_guide::not_offered(session, card, &title, &reason).unwrap_or_else(|| format!("“{title}” failed: {reason}"))
                                }
                            }
                        }
                        None => format!("A run failed: {reason}"),
                    };
                    if card.is_some() {
                        failed.push(((canvas, node), notices::Work::of_run(&reason)));
                        first.get_or_insert_with(|| (text.clone(), (canvas, node)));
                    }
                    say(text);
                    self.stopped.remove(&(canvas, node));
                    self.failed.insert((canvas, node), Failure { reason, unsent });
                    self.fell_short((canvas, node));
                }
                RunNotice::Partial { reason, .. } => say(reason),
                RunNotice::Placed { canvas, node } => {
                    say("The held result is on the canvas.".into());
                    self.failed.remove(&(canvas, node));
                    self.stopped.remove(&(canvas, node));
                }
                RunNotice::CutShort { reason, .. } => say(format!("A result is incomplete: {reason}")),
                RunNotice::Refused { reason } => say(format!("The run didn't start: {reason}")),
                RunNotice::Unsaved { reason } => say(format!("Runs can't be kept for a restart: {reason}")),
                RunNotice::Estimated { request, unquoted, .. } => tick.estimated.push(Estimated::Answered { request, unquoted }),
                RunNotice::NotEstimated { request, reason } => tick.estimated.push(Estimated::Failed { request, reason }),
                RunNotice::Finished { .. } => {}
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        tick.news.extend_from_slice(self.host.news());
        tick.notice = lead(&told);
        tick.show = first.filter(|(text, _)| tick.notice.as_ref().is_some_and(|(_, notice)| notice.starts_with(text.as_str()))).map(|(_, card)| card);
        // Where it tells of anything else, putting these right leaves that as it is.
        if failed.len() == told.len() {
            tick.failed = failed;
        }
        self.running = self.host.running();
        self.waiting_cards = self.host.waiting_cards();
        self.holding = self.host.holding_cards();
        // One that waits its turn in a new run isn't stopped any more.
        for card in &self.waiting_cards {
            self.stopped.remove(card);
        }
        self.jobs = self.host.jobs();
        self.held = self.host.held_results();
        self.summarize();
        self.follow_document(session);
        self.read_left(session, any);
        self.read_links(session, canvas);
        tick
    }

    /// The queue panel's jobs: recently ended ones first, then those queued or running.
    pub(super) fn jobs(&self) -> &[JobView] {
        &self.jobs
    }

    /// The results waiting for a decision, oldest first.
    pub(super) fn held(&self) -> &[HeldView] {
        &self.held
    }

    /// Has batch items that a stop left waiting put on their cards (#1239).
    pub(super) fn put_back(&self, session: &Session) {
        self.host.put_back(session);
    }

    /// Reads the held results again, after a decision about one.
    pub(super) fn refresh_held(&mut self) {
        self.read_held();
    }

    /// Asks one job to stop; its end shows on the next frames.
    pub(super) fn cancel(&mut self, key: JobKey) -> Result<(), Error> {
        self.host.cancel(key)?;
        self.read_jobs();
        Ok(())
    }

    /// Forgets the jobs that ended.
    pub(super) fn clear_finished(&mut self) {
        self.host.clear_finished();
        self.read_jobs();
    }

    /// A card's status while it has work queued or running: "Queued", "Generating 40%", ….
    pub(super) fn card_status(&self, canvas: CanvasId, node: NodeId) -> Option<String> {
        let view = self.jobs.iter().rev().find(|view| view.canvas == canvas && view.node == node && !view.state.is_final())?;
        Some(match &view.state {
            _ if view.cancel_refused => "Cancel refused".into(),
            _ if view.cancel_requested => "Cancelling…".into(),
            // Once it has taken a while, the time says more than dots.
            JobState::Running { waiting: false, fraction: None, message: None, reconnecting: false, .. } => match view.status() {
                status if status == "Generating" => "Generating…".into(),
                status => status,
            },
            JobState::Retrying { .. } => "Retrying…".into(),
            _ => view.status(),
        })
    }

    /// Whether stopping card `node` would do anything: it has a job that wasn't asked to stop yet,
    /// or something not sent yet that waits for the one that was.
    pub(super) fn stoppable(&self, canvas: CanvasId, node: NodeId) -> bool {
        let mut live = self.jobs.iter().filter(|view| view.canvas == canvas && view.node == node && !view.state.is_final()).peekable();
        live.peek().is_some() && (self.holding.contains(&(canvas, node)) || live.any(|view| !view.cancel_requested))
    }

    /// Stops cards for the rest of their runs; see [`RunHost::stop_card`]. Whether there was
    /// anything to stop.
    pub(super) fn stop_cards(&mut self, canvas: CanvasId, nodes: &BTreeSet<NodeId>) -> bool {
        let stopped = nodes.iter().filter(|node| self.host.stop_card(canvas, **node)).count();
        self.read_jobs();
        stopped > 0
    }

    /// What waits for the jobs that run now: how many cards, and whether anything does (a card's
    /// own later steps count too).
    pub(super) fn behind(&self) -> (usize, bool) {
        (self.waiting_cards.len(), !self.waiting_cards.is_empty() || !self.holding.is_empty())
    }

    /// Whether `node`'s last run was stopped, and if so whether before anything of it was sent.
    pub(super) fn stopped(&self, canvas: CanvasId, node: NodeId) -> Option<bool> {
        self.stopped.get(&(canvas, node)).copied()
    }

    /// Card `node`'s newest job. A card that was stopped before it got one keeps the one before.
    fn newest(&self, canvas: CanvasId, node: NodeId) -> Option<&JobView> {
        self.jobs.iter().rev().find(|view| view.canvas == canvas && view.node == node && !view.skipped)
    }

    /// A text card's answer still streaming in, or left by its last job when that was cancelled
    /// or failed (#504), with why it stopped.
    pub(super) fn partial(&self, canvas: CanvasId, node: NodeId) -> Option<crate::card::generate::Partial<'_>> {
        let view = self.newest(canvas, node)?;
        let text = view.partial.as_deref().filter(|text| !text.is_empty())?;
        let stopped = match &view.state {
            JobState::Done => return None,
            JobState::Cancelled => Some("Stopped before it finished"),
            JobState::Failed { .. } => Some("Failed before it finished"),
            _ => None,
        };
        Some(crate::card::generate::Partial { text, stopped })
    }

    /// The latest preview of the sound card `node`'s newest job is making (#875), while it runs.
    pub(super) fn audio_preview(&self, canvas: CanvasId, node: NodeId) -> Option<&nodecraft_engine::run_jobs::AudioPreview> {
        self.newest(canvas, node)?.preview.as_ref()
    }

    /// The latest picture of what card `node`'s newest job that sent one is making, while it runs.
    pub(super) fn picture(&self, canvas: CanvasId, node: NodeId) -> Option<&nodecraft_engine::run_jobs::PicturePreview> {
        self.jobs.iter().rev().filter(|view| view.canvas == canvas && view.node == node).find_map(|view| view.picture.as_ref())
    }

    /// The take of card `node`'s newest job, if it finished with the sound `shown`: that sound
    /// continues the take's preview (#875). A sound it didn't make (an earlier take, while this
    /// one's result is held) continues nothing.
    pub(super) fn finished_take(&self, canvas: CanvasId, node: NodeId, shown: nodecraft_types::Blake3) -> Option<nodecraft_engine::run_jobs::Take> {
        let view = self.newest(canvas, node).filter(|view| view.state == JobState::Done)?;
        let made = view.made.as_ref().filter(|made| made.assets.contains(&shown))?;
        Some(nodecraft_engine::run_jobs::Take { job: view.key, attempt: made.attempt })
    }

    /// Records the partial answer a card's last job left, without changing the answer it shows.
    pub(super) fn keep_partial(&mut self, session: &mut Session, canvas: CanvasId, node: NodeId) -> Result<(), Error> {
        let key = self.ended_partial(canvas, node)?;
        let kept = self.host.keep_partial(session, key);
        self.read_jobs();
        kept
    }

    /// Lets go of the partial answer a card's last job left.
    pub(super) fn discard_partial(&mut self, canvas: CanvasId, node: NodeId) -> Result<(), Error> {
        let key = self.ended_partial(canvas, node)?;
        self.host.discard_partial(key);
        self.read_jobs();
        Ok(())
    }

    fn ended_partial(&self, canvas: CanvasId, node: NodeId) -> Result<JobKey, Error> {
        let view = self.jobs.iter().rev().find(|view| view.canvas == canvas && view.node == node && view.partial.is_some());
        view.filter(|view| matches!(view.state, JobState::Cancelled | JobState::Failed { .. }))
            .map(|view| view.key)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "that partial answer is no longer kept"))
    }

    /// Whether anything is in progress, so the next frame comes without input.
    pub(super) fn is_busy(&self) -> bool {
        self.host.is_busy() || self.host.is_estimating() || !self.asked.is_empty()
    }
    #[cfg(not(target_arch = "wasm32"))]
    /// The last pump at quit (#367): records what has finished, starts and sends nothing.
    pub(super) fn record_for_quit(&mut self, session: &mut Session) {
        let _ = self.host.pump_for_quit(session);
    }
    /// Now, on the clock the runs are timed by.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn now_ms(&self) -> u64 {
        self.runtime.now_ms()
    }
    /// Now, on the clock the runs are timed by.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn now_ms(&self) -> u64 {
        browser::now_ms()
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn is_preparing_results(&self) -> bool {
        self.host.is_preparing_results()
    }

    pub(super) fn is_running(&self, canvas: CanvasId, node: NodeId) -> bool {
        self.running.contains(&(canvas, node))
    }

    /// The cards with a job that was or may have been charged with no result kept, until they run
    /// again (`RunHost::possibly_charged`).
    pub(super) fn possibly_charged(&self) -> &BTreeSet<(CanvasId, NodeId)> {
        &self.charged
    }

    /// What card `node`'s jobs and held results say.
    pub(super) fn card(&self, canvas: CanvasId, node: NodeId) -> CardJobs {
        self.cards.get(&(canvas, node)).copied().unwrap_or_default()
    }

    fn read_jobs(&mut self) {
        self.jobs = self.host.jobs();
        self.summarize();
    }

    fn read_held(&mut self) {
        self.held = self.host.held_results();
        self.summarize();
    }

    /// One pass over the jobs (in order, so a card's last view is its latest job) and the held
    /// results.
    fn summarize(&mut self) {
        let mut cards: BTreeMap<(CanvasId, NodeId), CardJobs> = BTreeMap::new();
        for view in &self.jobs {
            let card = cards.entry((view.canvas, view.node)).or_default();
            let (held, kept) = (card.held, card.kept);
            *card = CardJobs {
                live: card.live || !view.state.is_final(),
                cancelled: view.state == JobState::Cancelled,
                // Stopped before it was sent: what the job before it may have cost still stands.
                maybe_charged: if view.skipped { card.maybe_charged } else { view.may_have_been_charged() },
                open_charge: if view.skipped { card.open_charge } else { view.is_open_charge() },
                uncharged: false,
                held,
                kept,
            };
        }
        for view in &self.held {
            let card = cards.entry((view.canvas, view.node)).or_default();
            if view.reuse { card.kept = true } else { card.held = true }
        }
        // Remembered after its job view is gone ("clear finished", newer jobs pushing it out).
        self.charged.clone_from(self.host.possibly_charged());
        for card in &self.charged {
            cards.entry(*card).or_default().maybe_charged = true;
        }
        for card in self.host.open_charges() {
            cards.entry(*card).or_default().open_charge = true;
        }
        // What a failure said about a charge is past once a person found that nothing was billed.
        for card in self.host.found_uncharged() {
            cards.entry(*card).or_default().uncharged = true;
            if let Some(failure) = self.failed.get_mut(card) {
                failure.reason = nodecraft_engine::run_jobs::without_doubt(&failure.reason);
            }
        }
        self.cards = cards;
    }

    /// The cards of `canvas` a failure or a stop left without their turn, to offer running them
    /// again with the card that failed or was stopped; `None` when there are none.
    pub(super) fn left_waiting(&self, canvas: &nodecraft_graph::Canvas) -> Option<LeftWaiting> {
        let failed = self.failed.iter().map(|(card, why)| (card, nodecraft_engine::run_jobs::is_skipped(&why.reason)));
        let here = failed.chain(self.stopped.iter().map(|(card, unsent)| (card, *unsent))).filter(|((on, _), _)| *on == canvas.id());
        let mut failed: BTreeMap<NodeId, bool> = BTreeMap::new();
        failed.extend(here.map(|((_, node), waited)| (*node, waited)));
        if !failed.values().any(|skipped| *skipped) {
            return None;
        }
        let links = Arc::clone(&self.links.as_ref().filter(|at| at.canvas == canvas.id())?.links);
        Some(LeftWaiting { failed, links })
    }

    /// Reads how `canvas` is wired, for [`Runs::left_waiting`], when it may have changed.
    fn read_links(&mut self, session: &Session, canvas: CanvasId) {
        let waited = self.failed.iter().any(|((on, _), why)| *on == canvas && nodecraft_engine::run_jobs::is_skipped(&why.reason))
            || self.stopped.iter().any(|((on, _), unsent)| *on == canvas && *unsent);
        if !waited {
            self.links = None;
            return;
        }
        let (now, revision) = (session.view_identity(), session.revision());
        if self.links.as_ref().is_some_and(|at| Arc::ptr_eq(&at.session, &now) && at.revision == revision && at.canvas == canvas) {
            return;
        }
        // One that can't be read offers nothing to go on with; each card's own Retry stays.
        let links = session.document().canvases().get(&canvas).and_then(|on| Links::of(on, session.kinds()).ok());
        self.links = links.map(|links| WiredAt { session: now, revision, canvas, links: Arc::new(links) });
    }

    /// Whether the last run of a card failed or was stopped, and it has nothing newer.
    pub(super) fn fell_out(&self, canvas: CanvasId, node: NodeId) -> bool {
        self.failed.contains_key(&(canvas, node)) || self.stopped.contains_key(&(canvas, node))
    }

    /// The results that the run card `node` tells about put on it: the one going on, else its last one.
    pub(super) fn made(&self, canvas: CanvasId, node: NodeId) -> &[GenerationId] {
        let going = self.jobs.iter().rev().find(|job| job.canvas == canvas && job.node == node && !job.state.is_final());
        self.host.made(canvas, node).filter(|(run, _)| going.is_none_or(|job| job.key.run == *run)).map_or(&[], |(_, made)| made)
    }

    pub(super) fn failure(&self, canvas: CanvasId, node: NodeId) -> Option<&str> {
        self.failed.get(&(canvas, node)).map(|failure| failure.reason.as_str())
    }

    /// A card has a new result that no run made, so how its last run ended says nothing any more, on the
    /// card or in the queue. What going on after that run has to make is another matter: see
    /// [`LeftWaiting::with`]. Whether a notice of that failure is over as well: not when it may have been
    /// charged, which the new result doesn't settle.
    pub(super) fn made_live(&mut self, canvas: CanvasId, node: NodeId) -> bool {
        let charged = self.may_be_charged(canvas, node);
        if charged {
            self.unsettled.insert((canvas, node));
        }
        self.failed.remove(&(canvas, node));
        self.stopped.remove(&(canvas, node));
        self.put_right.retain(|key| self.jobs.iter().any(|view| view.key == *key));
        let failed = self.jobs.iter().filter(|view| view.canvas == canvas && view.node == node && matches!(view.state, JobState::Failed { .. }));
        self.put_right.extend(failed.filter(|view| !view.may_have_been_charged()).map(|view| view.key));
        !charged
    }

    /// Whether the last run of a card may have been charged without a result: as its job or the account of
    /// charges tells, or as its failure says, also where the card has a result that no run made since.
    pub(super) fn may_be_charged(&self, canvas: CanvasId, node: NodeId) -> bool {
        let card = self.card(canvas, node);
        card.maybe_charged || card.open_charge || self.said_to_be_billed(canvas, node)
    }

    /// Whether the failure of a card's last run left open that it was billed, where nothing else tells: its
    /// words count for less than the account of charges ([`nodecraft_engine::run_jobs::JobView::billed`]).
    fn said_to_be_billed(&self, canvas: CanvasId, node: NodeId) -> bool {
        let said = || self.unsettled.contains(&(canvas, node)) || self.failure(canvas, node).is_some_and(nodecraft_engine::run_jobs::says_may_be_billed);
        !self.card(canvas, node).uncharged && said() && !self.charge_is_known(canvas, node)
    }

    /// The listed jobs of a card's last run.
    fn last_run(&self, canvas: CanvasId, node: NodeId) -> impl Iterator<Item = &JobView> + Clone {
        let mine = self.jobs.iter().rev().filter(move |job| job.canvas == canvas && job.node == node);
        let run = mine.clone().find(|job| !job.skipped).map(|job| job.key.run);
        mine.filter(move |job| Some(job.key.run) == run)
    }

    /// Whether what the requests of a card's last run cost that brought nothing is known without the words of
    /// its failure: each is free or in the account of charges.
    pub(super) fn charge_is_known(&self, canvas: CanvasId, node: NodeId) -> bool {
        let mut asked = self.last_run(canvas, node).filter(|job| job.sent && job.state != JobState::Done).peekable();
        asked.peek().is_some() && asked.all(|job| !job.priced || job.charge.is_some())
    }

    /// Whether anything of a card's last run was charged or may have been; `None` where none of its jobs is
    /// listed to tell.
    pub(super) fn last_run_billed(&self, canvas: CanvasId, node: NodeId) -> Option<bool> {
        let mut mine = self.last_run(canvas, node).peekable();
        mine.peek()?;
        Some(mine.any(|job| job.billed() != nodecraft_engine::run_jobs::Billed::No))
    }

    /// Whether live recompute made what this failed job didn't.
    pub(super) fn is_put_right(&self, job: JobKey) -> bool {
        self.put_right.contains(&job)
    }

    fn fell_short(&mut self, card: (CanvasId, NodeId)) {
        if let Some((run, _)) = self.host.made(card.0, card.1) {
            self.short.insert(card, run);
        }
    }

    /// Whether the last run of a card was one of this launch and made all it was asked for.
    pub(super) fn finished(&self, canvas: CanvasId, node: NodeId) -> bool {
        let here = self.host.made(canvas, node).filter(|(run, made)| *run != nodecraft_engine::run_host::RESUMED_RUN && !made.is_empty());
        here.is_some_and(|(run, _)| self.short.get(&(canvas, node)) != Some(&run))
    }

    /// Whether a card whose last run failed or was stopped is a technique, as of this frame.
    pub(super) fn is_technique(&self, canvas: CanvasId, node: NodeId) -> bool {
        self.left_of(canvas, node).is_some_and(|(_, technique)| technique)
    }

    /// Whether a run can go on where the one stopped that sent `view`: it was the last of its card, the
    /// card is still not finished, and what is missing can be run alone. A technique's cards run together,
    /// and use what was paid for.
    pub(super) fn goes_on_from(&self, session: &Session, view: &JobView) -> bool {
        let exists = session.document().canvases().get(&view.canvas).is_some_and(|canvas| canvas.nodes().contains_key(&view.node));
        let newest = self.jobs.iter().filter(|job| job.canvas == view.canvas && job.node == view.node).map(|job| job.key.run).max();
        newest == Some(view.key.run)
            && exists
            && self.left(view.canvas, view.node).is_known()
            && (self.is_running(view.canvas, view.node) || self.failure(view.canvas, view.node).is_some())
    }

    /// What going on with `nodes` has to make of the variations of each whose last run failed or was
    /// stopped. One that another of them comes before isn't among them: it asks for something else once
    /// that one has run, so what it has is no part of that.
    pub(super) fn variations_left(&self, session: &Session, canvas: CanvasId, nodes: &[NodeId]) -> Vec<(NodeId, VariationsLeft)> {
        let Some(on) = session.document().canvases().get(&canvas) else { return Vec::new() };
        // One whose wires can't be read has no price either.
        let Ok(links) = Links::of(on, session.kinds()) else { return Vec::new() };
        let ended = |node: &&NodeId| self.fell_out(canvas, **node);
        let alone = |node: &&NodeId| {
            let before = links.before(&[**node].into());
            !nodes.iter().any(|other| other != *node && before.contains(other))
        };
        nodes.iter().filter(ended).filter(alone).map(|node| (*node, self.host.variations_left(session, canvas, *node))).collect()
    }

    /// The same for one card, as of this frame.
    pub(super) fn left(&self, canvas: CanvasId, node: NodeId) -> VariationsLeft {
        self.left_of(canvas, node).map_or(VariationsLeft::All, |(left, _)| left)
    }

    fn left_of(&self, canvas: CanvasId, node: NodeId) -> Option<(VariationsLeft, bool)> {
        let at = self.left.cards.binary_search_by_key(&(canvas, node), |(card, ..)| *card).ok()?;
        self.left.cards.get(at).map(|(_, left, technique)| (*left, *technique))
    }

    /// Reads [`Runs::left`] again if a run or an edit may have changed it.
    fn read_left(&mut self, session: &Session, told: bool) {
        let at = (session.view_identity(), session.revision());
        if !told && self.left.at.as_ref().is_some_and(|(seen, revision)| Arc::ptr_eq(seen, &at.0) && *revision == at.1) {
            return;
        }
        let ended: BTreeSet<_> = self.failed.keys().chain(self.stopped.keys()).copied().collect();
        let kind = |(canvas, node): &(CanvasId, NodeId)| Some(session.document().canvases().get(canvas)?.nodes().get(node)?.kind.as_str());
        let left = |card: (CanvasId, NodeId)| (card, self.host.variations_left(session, card.0, card.1), kind(&card) == Some(nodecraft_nodes::technique::ID));
        let cards = ended.into_iter().map(left).collect();
        self.left = Left { cards, at: Some(at) };
    }

    /// Whether the run behind a card's [`Runs::failure`] made no job for it: the jobs listed for the
    /// card are from before that run.
    pub(super) fn failed_unsent(&self, canvas: CanvasId, node: NodeId) -> bool {
        self.failed.get(&(canvas, node)).is_some_and(|failure| failure.unsent)
    }

    /// The job behind a card's [`Runs::failure`], while the queue still lists it. A run that made no
    /// job for the card has none: what is listed failed earlier, for a reason of its own.
    pub(super) fn failed_job(&self, canvas: CanvasId, node: NodeId) -> Option<JobKey> {
        self.failed.get(&(canvas, node)).filter(|failure| !failure.unsent)?;
        let view = self.jobs.iter().rev().find(|view| view.canvas == canvas && view.node == node)?;
        matches!(view.state, JobState::Failed { .. }).then_some(view.key)
    }

    /// Forgets how runs ended, as after a restart.
    #[cfg(test)]
    pub(super) fn test_forget_ends(&mut self) {
        self.failed.clear();
        self.stopped.clear();
        self.clear_finished();
    }

    #[cfg(test)]
    pub(super) fn test_edit_jobs(&mut self, edit: impl FnOnce(&mut Vec<JobView>)) {
        edit(&mut self.jobs);
    }

    /// Replaces the held results shown until the host's are read again.
    #[cfg(test)]
    pub(super) fn test_edit_held(&mut self, edit: impl FnOnce(&mut Vec<HeldView>)) {
        edit(&mut self.held);
    }

    /// As if the last run of `node` failed for `reason`.
    #[cfg(test)]
    pub(super) fn test_failed(&mut self, canvas: CanvasId, node: NodeId, reason: &str) {
        self.failed.insert((canvas, node), Failure { reason: reason.to_owned(), unsent: false });
    }

    /// As if a run that `node` waited in was stopped before anything of it was sent.
    #[cfg(test)]
    pub(super) fn test_never_started(&mut self, canvas: CanvasId, node: NodeId) {
        self.stopped.insert((canvas, node), true);
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Runs {
    pub(super) fn shut_down(&mut self) {
        self.host.shut_down();
    }
}

impl Drop for Runs {
    fn drop(&mut self) {
        // on_exit cancels before the GPU drain; Drop also covers non-eframe owners such as
        // Harnesses, so keep this fallback even when shutdown was already requested.
        // With a journal, running jobs are saved and left at the provider for the next launch.
        self.host.shut_down();
        // Don't wait on a provider that is slow to answer a cancel: the window is closing.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(tokio) = self.tokio.take() {
            tokio.shutdown_background();
        }
    }
}

/// Milliseconds on a monotonic clock, for the adapters (ComfyUI's prompt bookkeeping).
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn monotonic_ms() -> Arc<dyn Fn() -> u64 + Send + Sync> {
    let start = Instant::now();
    Arc::new(move || u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX))
}
#[cfg(target_arch = "wasm32")]
pub(super) fn monotonic_ms() -> Arc<dyn Fn() -> u64 + Send + Sync> {
    Arc::new(browser::now_ms)
}

/// Wall-clock milliseconds since the Unix epoch, for the usage log.
#[cfg(not(target_arch = "wasm32"))]
fn wall_clock_ms() -> Arc<dyn Fn() -> u64 + Send + Sync> {
    Arc::new(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)))
}
#[cfg(target_arch = "wasm32")]
fn wall_clock_ms() -> Arc<dyn Fn() -> u64 + Send + Sync> {
    // `SystemTime::now` isn't there in the browser.
    Arc::new(|| browser::millis(js_sys::Date::now()))
}

/// The cards a run of the whole canvas covers (#965), as the engine's `pending` and `workflow`
/// modes pick them, for setting up their providers: generation, action and technique cards (and
/// ones of a kind not installed) whose result is stale or missing; with `workflow`, every
/// generation and technique card as well; then what they need upstream, and any card with work
/// between two of them. The engine plans the run itself.
pub(super) fn whole_roots(session: &Session, canvas: CanvasId, workflow: bool, stale: &BTreeSet<NodeId>, settings: &ProviderSettings) -> Vec<NodeId> {
    use nodecraft_nodes::Category;
    let Some(on) = session.document().canvases().get(&canvas) else {
        return Vec::new();
    };
    let category = |node: &nodecraft_graph::Node| session.kinds().get(&node.kind).map(|kind| kind.descriptor().category);
    let generative = |node: &nodecraft_graph::Node| node.kind == nodecraft_nodes::technique::ID || matches!(category(node), Ok(Category::Generation));
    let has_work = |node: &nodecraft_graph::Node| {
        (generative(node) || matches!(category(node), Ok(Category::Action) | Err(_))) && !nodecraft_nodes::bypass::is_on(on, session.kinds(), node)
    };
    let roots: Vec<NodeId> = on
        .nodes()
        .values()
        .filter(|node| has_work(node) && ((workflow && generative(node)) || stale.contains(&node.id) || !has_result(node)))
        .map(|node| node.id)
        .collect();
    let mut run = with_upstream(session, canvas, &roots, stale);
    // One that can't be read has nothing between; its quote says what is wrong with it.
    let links = Links::of(on, session.kinds()).ok();
    while let Some(between) = links.as_ref().map(|links| links.between(&run)).filter(|between| !between.is_empty()) {
        run.extend(between);
        let ids: Vec<NodeId> = run.iter().copied().collect();
        run = with_upstream(session, canvas, &ids, stale);
    }
    // What is after a chosen result (#1285) may be out of date only once a card before it took a cached one.
    if !workflow && on.nodes().values().any(|node| nodecraft_exec::chosen::under(session.kinds(), node).is_some()) {
        run.extend(nodecraft_engine::run_cmds::changed_steps(session, canvas, settings).unwrap_or_default());
    }
    run.into_iter().collect()
}

/// `ids` and every node upstream of them on `canvas` that a `with_upstream` run would run too.
fn with_upstream(session: &Session, canvas: CanvasId, ids: &[NodeId], stale: &BTreeSet<NodeId>) -> BTreeSet<NodeId> {
    let mut seen: BTreeSet<NodeId> = ids.iter().copied().collect();
    let Some(canvas) = session.document().canvases().get(&canvas) else {
        return seen;
    };
    let inputs = nodecraft_exec::routing::reads(canvas, session.kinds());
    // The graph may have cycles: the seen-set ends the walk.
    let mut next = ids.to_vec();
    while let Some(node) = next.pop() {
        for from in inputs.get(&node).into_iter().flatten() {
            // As the planner walks: a card with a current result is not run, and stops the walk.
            let runs = canvas.nodes().get(from).is_some_and(|up| stale.contains(from) || !has_result(up));
            if runs && seen.insert(*from) {
                next.push(*from);
            }
        }
    }
    // Those that a chosen result between two of them brings in (#1285). A canvas that can't be read has none.
    let more = nodecraft_exec::planner::taken_in_with(canvas, session.kinds(), &seen, stale).unwrap_or_default();
    seen.extend(more);
    seen
}

/// Whether a card has an active result to reuse.
fn has_result(node: &nodecraft_graph::Node) -> bool {
    node.active.is_some_and(|active| node.history.iter().any(|generation| generation.id == active))
}

/// The setup key each card with a catalog model on `canvas` runs on (its adapter, or the slot of
/// the ComfyUI server it uses, #864), and the technique node each inlined one runs for.
fn adapters_of(session: &Session, canvas: CanvasId, settings: &ProviderSettings) -> (BTreeMap<NodeId, String>, BTreeMap<NodeId, NodeId>) {
    let (Some(canvas), Ok(catalog)) = (session.document().canvases().get(&canvas), session.generation_catalog()) else {
        return Default::default();
    };
    let catalog = catalog.run_catalog();
    // Routes are per node, so the nodes a run inlines for its technique nodes (#94) need theirs;
    // their ids are derived, the same for the run as here. A canvas that can't be inlined runs
    // only its own nodes.
    let expanded = nodecraft_exec::technique::expand(session.document().canvases(), canvas, session.kinds())
        .unwrap_or_else(|_| nodecraft_exec::technique::Expanded::plain(canvas));
    let mut adapters = BTreeMap::new();
    for (id, node) in expanded.canvas.nodes() {
        if let Some(nodecraft_types::Value::Text(model)) = node.params.get(nodecraft_nodes::generation::MODEL)
            && let Some(descriptor) = catalog.catalog().get(model)
            && !nodecraft_nodes::bypass::is_on(&expanded.canvas, session.kinds(), node)
        {
            adapters.insert(*id, provider_setup::slot_for(&descriptor.provider, node, settings));
        }
    }
    (adapters, expanded.inner)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod plugin_maker_tests {
    use super::*;

    #[test]
    fn a_plugin_provider_runs_only_while_the_session_publishes_it() {
        let maker = PluginMaker::new(Board::default(), Grants::default());
        let keys = nodecraft_engine::secrets::MemoryStore::default();
        match maker.make("plugin.io.example.acme.acme", &keys) {
            Err(Readiness::NotSetUp(why)) => assert_eq!(why, "that plugin isn't enabled"),
            Err(other) => panic!("{other:?}"),
            Ok(_) => panic!("built a broker for a plugin nobody enabled"),
        }
    }

    /// #174: a job a plugin provider was running when the app quit waits until the plugin store
    /// has been read; if its plugin isn't granted then, it is given up and its charge settled as
    /// unresolved, without asking for a provider.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_restored_job_of_a_plugin_that_is_gone_is_given_up_once_the_store_is_read() {
        use nodecraft_engine::run_journal::{JOURNAL_VERSION, Journal, JournalStore, Submitted};
        use nodecraft_exec::cost::{Charge, UsageEntry};
        use nodecraft_types::{Currency, Money, ProjectId, ProviderTarget};
        const PLUGIN: &str = "plugin.io.example.acme.acme";
        const P: ProjectId = ProjectId::from_bytes([71; 16]);
        const C: CanvasId = CanvasId::from_bytes([72; 16]);
        const N: NodeId = NodeId::from_bytes([73; 16]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("runs.json");
        let cost = Money::new(Currency::USD, 40_000);
        let mut usage = UsageLog::default();
        usage
            .record(UsageEntry {
                at_ms: 0,
                session: "before".into(),
                node: N,
                provider: PLUGIN.into(),
                instance: None,
                model: format!("{PLUGIN}/v1"),
                cost,
                idempotency_key: nodecraft_engine::jobs::sent_key("k", 0),
                status: Charge::Estimate,
                project: Some(P),
                basis: None,
                quoted: None,
            })
            .unwrap();
        let job = Submitted {
            project: P,
            canvas: C,
            node: N,
            target: ProviderTarget::new(PLUGIN, None).unwrap(),
            key: "k".into(),
            generation: 0,
            handle: nodecraft_providers::JobHandle { remote_id: "job-1".into(), data: serde_json::Value::Null },
            model: format!("{PLUGIN}/v1"),
            estimate: Some(cost),
            priced: true,
            routes: Vec::new(),
            recipe: None,
            launches: 0,
            answered: 0,
            staged: None,
            stopped: false,
            ended: false,
            sent_with: None,
            elsewhere: false,
            plugin: None,
            request: None,
            technique: None,
        };
        let journal = nodecraft_engine::run_journal::FileJournal::at(path.clone());
        journal.save(&Journal { version: JOURNAL_VERSION, usage, submitted: vec![job] }).unwrap();

        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        let mut services = nodecraft_engine::commands::Services::default();
        let mut runs = Runs::with_inline_maker(
            &mut services,
            Box::new(move |adapter, _| {
                seen.lock().unwrap().push(adapter.to_owned());
                Err(Readiness::NotSetUp("not in this test".into()))
            }),
        )
        .unwrap();
        runs.open_journal(path);
        let mut project = nodecraft_graph::Project::new(P, "Plugin resume").unwrap();
        nodecraft_graph::Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
        let mut session = Session::new(project).unwrap().with_services(services);
        runs.install(&mut session);
        let settings = ProviderSettings::default();
        assert!(runs.has_waiting());

        // The store hasn't been read: an empty board says nothing yet.
        runs.set_plugins(&mut session, false).unwrap();
        runs.resume_waiting(&session, &settings);
        runs.tick(&mut session, C);
        assert!(runs.has_waiting(), "kept until the store is read");
        // A full read followed by one that wasn't (or whose plugins couldn't be published)
        // knows nothing again.
        runs.set_plugins(&mut session, true).unwrap();
        runs.set_plugins(&mut session, false).unwrap();
        runs.resume_waiting(&session, &settings);
        assert!(runs.has_waiting(), "kept while the last read is partial");
        // Read, and the plugin isn't there.
        runs.set_plugins(&mut session, true).unwrap();
        runs.resume_waiting(&session, &settings);
        assert!(!runs.has_waiting());
        let tick = runs.tick(&mut session, C);
        assert_eq!(
            tick.notice,
            Some((
                NoticeKind::Error,
                "A run failed: it couldn't be followed after a restart: its plugin is no longer enabled or granted; it may have been charged".to_owned()
            ))
        );
        // The card takes from this what it says about a bill: no job is listed after a restart.
        assert!(runs.failure(C, N).is_some_and(nodecraft_engine::run_jobs::says_may_be_billed));
        assert!(asked.lock().unwrap().is_empty(), "no provider was asked for: {:?}", asked.lock().unwrap());
        let saved = journal.load().unwrap().unwrap();
        assert!(saved.submitted.is_empty());
        assert_eq!(saved.usage.entries().map(|e| e.status).collect::<Vec<_>>(), [Charge::Unresolved], "it may have been billed");
    }
}

/// One notice for a frame's run events: the most severe says why, in its own kind (the first of
/// that kind), and the rest are on their cards. A failure after a placed result isn't told as a
/// success, nor a success in an error's kind.
pub(super) fn lead(told: &[(NoticeKind, String)]) -> Option<(NoticeKind, String)> {
    let kind = told.iter().map(|(kind, _)| *kind).max()?;
    let (_, first) = told.iter().find(|(each, _)| *each == kind)?;
    Some(match told.len().saturating_sub(1) {
        0 => (kind, first.clone()),
        more => (kind, format!("{first} (and {more} more)")),
    })
}
