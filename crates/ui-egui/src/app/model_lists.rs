//! Reading the models LiteLLM servers list (#1270, #1282): the `models.catalog_fetch` service, which
//! `models.catalog_refresh` asks for.
//!
//! The service only queues the request and answers `{pending: id}`. Each frame
//! [`NodeCraftApp::tick_model_lists`] hands a queued request, with the settings in force, to the fetch
//! thread, and publishes each server's answer with `model_catalogs::finish` as it comes, so one that is
//! slow keeps nobody waiting for the others. One read of them all runs at a time; asking while one runs
//! queues one more, so a key or address changed meanwhile is read too.
//!
//! The app asks by itself when a server or a named LiteLLM key is added or changed (at start from none,
//! in the API keys panel, in another window) and when the key of one does. Those reads tell only what went wrong; the panel
//! shows what they found.
use super::NodeCraftApp;
use super::notices::NoticeKind;
use nodecraft_engine::model_catalogs::{self, Fetched, Listing, Read, SERVICE, Source};
use nodecraft_engine::provider_setup::HostEnv;
use nodecraft_engine::settings::ProviderSettings;
use nodecraft_engine::{Session, commands::Services};
use nodecraft_types::{Error, ErrorKind};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};

/// Reads the lists for the given settings and tells each one's answer; the app's reads the network, tests
/// pass a fixture.
pub(super) type Fetch = Box<dyn FnMut(&ProviderSettings, &mut dyn FnMut(Read)) + Send>;
/// The `models.catalog_fetch` handler.
pub(super) type Service = Box<dyn FnMut(&Value) -> Result<Value, Error>>;

const STOPPED: &str = "Reading LiteLLM's models stopped working; restart NodeCraft to read them again.";

/// Answers that may wait for a frame.
const ANSWERS: usize = 64;

/// What some of the servers answered to a request.
struct Part {
    id: u64,
    fetched: Fetched,
    /// All of them have.
    last: bool,
}

#[derive(Default)]
struct Asked {
    next: u64,
    queued: Option<u64>,
    running: Option<u64>,
    /// Somebody asked, rather than the app: what comes of it is told.
    tell: bool,
}

pub(super) struct ListFetcher {
    asked: Rc<RefCell<Asked>>,
    asks: SyncSender<(u64, ProviderSettings)>,
    done: Receiver<Part>,
    /// The servers whose models were last asked for.
    sources: Vec<Source>,
    /// Those the read in progress asks.
    reading: Vec<Source>,
}

impl ListFetcher {
    /// The fetch thread, over its own runtime and HTTP client, registered as `models.catalog_fetch`.
    pub(super) fn new(services: &mut Services) -> Result<Self, Error> {
        let failed = |e: String| Error::new(ErrorKind::Unsupported, format!("can't start the model list thread: {e}"));
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| failed(e.to_string()))?;
        let http: Arc<dyn nodecraft_providers::http::Http> = Arc::new(nodecraft_providers::http::ReqwestHttp::new().map_err(|e| failed(e.message))?);
        let now_ms = super::runs::monotonic_ms();
        let (fetcher, mut service) = Self::spawn(Box::new(move |settings, tell| {
            let env = HostEnv { keys: &nodecraft_engine::secrets::KeyringStore, http: http.clone(), settings, now_ms: now_ms.clone(), progress: None };
            runtime.block_on(model_catalogs::fetch_each(&env, tell));
        }))?;
        services.register(SERVICE, move |request| service(request))?;
        Ok(fetcher)
    }

    pub(super) fn spawn(mut fetch: Fetch) -> Result<(Self, Service), Error> {
        let (asks, inbox) = sync_channel::<(u64, ProviderSettings)>(1);
        let (outbox, done) = sync_channel::<Part>(ANSWERS);
        std::thread::Builder::new()
            .name("nodecraft-model-lists".into())
            .spawn(move || {
                for (id, settings) in inbox {
                    let sources = model_catalogs::sources(&settings);
                    let mut rest = sources.clone();
                    // A keychain backend that panics fails this read, not the thread.
                    let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        fetch(&settings, &mut |read| {
                            rest.retain(|source| *source != read.source);
                            // Nobody listens once the app is closing; the last part ends the thread.
                            let _ = outbox.send(Part { id, fetched: Fetched { sources: sources.clone(), read: vec![read] }, last: false });
                        });
                    }));
                    if read.is_err() {
                        log::warn!("reading LiteLLM's models failed unexpectedly");
                    }
                    let failed = || Listing::Failed(Error::new(ErrorKind::Internal, "reading the model list failed unexpectedly"));
                    let read = rest.into_iter().map(|source| Read { source, listing: failed() }).collect();
                    if outbox.send(Part { id, fetched: Fetched { sources, read }, last: true }).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| Error::new(ErrorKind::Unsupported, format!("can't start the model list thread: {e}")))?;
        let asked = Rc::new(RefCell::new(Asked::default()));
        let queue = asked.clone();
        let service = move |_: &Value| {
            let mut asked = queue.borrow_mut();
            asked.tell = true;
            Ok(json!({"pending": asked.queue()}))
        };
        Ok((Self { asked, asks, done, sources: Vec::new(), reading: Vec::new() }, Box::new(service)))
    }

    pub(super) fn is_waiting(&self) -> bool {
        let asked = self.asked.borrow();
        asked.queued.is_some() || asked.running.is_some()
    }

    /// The servers the read in progress asks. It may not have fetched their keys yet.
    pub(super) fn reading(&self) -> &[Source] {
        &self.reading
    }

    /// Reads the lists again without telling when it went well.
    pub(super) fn refresh(&self) {
        self.asked.borrow_mut().queue();
    }

    /// Publishes what was read and, unless `hold`, starts a queued read. Returns what to tell.
    fn tick(&mut self, session: &mut Session, settings: &ProviderSettings, hold: bool) -> Option<(NoticeKind, String)> {
        let sources = model_catalogs::sources(settings);
        if self.sources != sources {
            self.sources.clone_from(&sources);
            // The models of a server before must not run on another one, or with another key.
            model_catalogs::sources_changed(session, settings);
            self.refresh();
        }
        let mut asked = self.asked.borrow_mut();
        let mut told = None;
        loop {
            match self.done.try_recv() {
                Ok(Part { id, fetched, last }) => {
                    if last {
                        asked.running = None;
                        self.reading.clear();
                    }
                    // An answer from before a server changed says nothing; the next read is queued.
                    if fetched.sources != sources {
                        continue;
                    }
                    let report = model_catalogs::finish(session, id, fetched);
                    if last {
                        let tell = asked.queued.is_none() && std::mem::take(&mut asked.tell);
                        told = match &report.error {
                            Some(_) => Some((NoticeKind::Error, report.summary())),
                            None => tell.then(|| (NoticeKind::Success, report.summary())),
                        };
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.reading.clear();
                    if asked.running.take().is_some() {
                        told = Some((NoticeKind::Error, STOPPED.into()));
                    }
                    break;
                }
            }
        }
        if asked.running.is_none()
            && !hold
            && let Some(id) = asked.queued.take()
        {
            match self.asks.try_send((id, settings.clone())) {
                Ok(()) => {
                    asked.running = Some(id);
                    self.reading = sources;
                }
                Err(_) => told = Some((NoticeKind::Error, STOPPED.into())),
            }
        }
        told
    }
}

impl Asked {
    /// The id of the queued read; one that waits reads what is in force when it starts, so it is shared.
    fn queue(&mut self) -> u64 {
        if let Some(id) = self.queued {
            return id;
        }
        self.next = self.next.saturating_add(1);
        self.queued = Some(self.next);
        self.next
    }
}

impl NodeCraftApp {
    pub(super) fn tick_model_lists(&mut self, ctx: &egui::Context) {
        // While a new address waits for its key none is set, and what was read before stays. So for a
        // named key.
        if self.model_lists.is_none() || self.keys.litellm_waits() {
            return;
        }
        let settings = self.provider_settings();
        // A key saved with the address belongs to it: the one before isn't sent there.
        let hold = self.keys.is_saving_litellm();
        let Some(lists) = &mut self.model_lists else { return };
        if let Some((kind, says)) = lists.tick(&mut self.session, &settings, hold) {
            self.notice = self.notices.notify(kind, says);
        }
        if lists.is_waiting() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
