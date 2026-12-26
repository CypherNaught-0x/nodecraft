//! Provider API keys in the operating system's keychain.
//!
//! Keys live only in the keychain (macOS Keychain, Windows Credential Manager, the Secret Service
//! on Linux), under the service [`SERVICE`] with the provider's [`Account`] name. They never go
//! into project files, settings, logs or error messages. The value types and the store interface
//! live in `providers::secrets`, so adapters receive a [`Secret`]; this module adds the OS
//! keychain and the `keys` host service behind the `keys.*` commands.
//!
//! The browser build has no keychain: it keeps keys in the browser's storage for that origin only
//! ([`OriginStore`] over the host's `localStorage`), and the keys panel says so (#118).

use std::sync::{Arc, Mutex, PoisonError};

pub use nodecraft_providers::secrets::{Account, MAX_SECRET_BYTES, MemoryStore, Secret, SecretError, SecretStore};
use nodecraft_types::{Error, ErrorKind};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::commands::Services;

/// The keychain service name: the app id, so a dev build keeps its own keys and never reads the
/// release's.
pub const SERVICE: &str = crate::build_info::APP_ID;
/// The host-service capability the `keys.*` commands use.
pub const KEY_SERVICE: &str = "keys.store";

#[cfg(not(target_arch = "wasm32"))]
pub use keychain::KeyringStore;

#[cfg(not(target_arch = "wasm32"))]
mod keychain {
    use super::*;

    /// The operating system keychain, through the `keyring` crate.
    #[derive(Debug, Default)]
    pub struct KeyringStore;

    pub(super) fn map(e: keyring::Error) -> SecretError {
        use keyring::Error as E;
        match e {
            E::NoDefaultStore | E::NotSupportedByStore(_) => {
                // Keep the reason the keychain couldn't be opened; it is decided once per run.
                let reason = match keyring::Entry::store_status() {
                    Err(e) => e.to_string().chars().take(200).collect::<String>(),
                    Ok(()) => "not supported".into(),
                };
                let hint = if cfg!(target_os = "linux") {
                    "install or unlock a keyring (GNOME Keyring, KWallet), then restart NodeCraft"
                } else {
                    "restart NodeCraft"
                };
                SecretError::Unavailable(format!("{reason}; {hint}"))
            }
            E::NoStorageAccess(_) => SecretError::Denied("unlock the keychain and allow NodeCraft access".into()),
            // These carry the stored bytes: never echo them.
            E::BadEncoding(_) | E::BadDataFormat(..) => SecretError::Failed("the stored key can't be read; set it again".into()),
            E::Ambiguous(_) => SecretError::Failed("more than one key is stored under this name; remove and set it again".into()),
            E::TooLong(_, limit) => SecretError::Invalid(format!("the key is too long for this system's keychain (at most {limit})")),
            E::Invalid(..) => SecretError::Invalid("the keychain refused the key".into()),
            // Platform messages describe the failure, never the secret.
            other => SecretError::Failed(other.to_string().chars().take(300).collect()),
        }
    }

    fn entry(account: &Account) -> Result<keyring::Entry, SecretError> {
        keyring::Entry::new(SERVICE, account.as_str()).map_err(map)
    }

    impl SecretStore for KeyringStore {
        fn get(&self, account: &Account) -> Result<Option<Secret>, SecretError> {
            match entry(account)?.get_password() {
                // A value written by another tool or an older version that can't be sent: say so,
                // rather than pretending no key is set (which would surface later as a 401).
                Ok(v) => Secret::new(&v).map(Some).map_err(|_| SecretError::Failed("the stored key can't be used; set it again".into())),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(e) => Err(map(e)),
            }
        }
        fn set(&self, account: &Account, secret: &Secret) -> Result<(), SecretError> {
            entry(account)?.set_password(secret.expose()).map_err(map)
        }
        fn delete(&self, account: &Account) -> Result<bool, SecretError> {
            match entry(account)?.delete_credential() {
                Ok(()) => Ok(true),
                Err(keyring::Error::NoEntry) => Ok(false),
                Err(e) => Err(map(e)),
            }
        }
    }
}

fn to_error(e: SecretError) -> Error {
    let kind = match e {
        SecretError::Invalid(_) => ErrorKind::InvalidInput,
        SecretError::Unavailable(_) => ErrorKind::Unsupported,
        // "Unlock your keychain" is something the user can fix, unlike an internal failure.
        SecretError::Denied(_) => ErrorKind::Authentication,
        _ => ErrorKind::Internal,
    };
    Error::new(kind, e.to_string())
}

/// A request to the `keys` host service (built by the `keys.*` commands).
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum KeyRequest {
    Set { account: String, key: String },
    Remove { account: String },
    Status { account: String },
    Test { account: String },
}

/// A key request, checked: what to do to which account.
enum KeyOp {
    Set(Secret),
    Remove,
    Status,
    /// Check the stored key with the provider (`keys.test`, #237): needs a host with HTTP.
    Test,
}

/// Parses and checks a request without touching the keychain, so bad input fails at once.
fn parse(request: &Value) -> Result<(Account, KeyOp), Error> {
    let request: KeyRequest = serde_json::from_value(request.clone()).map_err(|_| Error::new(ErrorKind::InvalidInput, "malformed key request"))?;
    Ok(match request {
        KeyRequest::Set { account, key } => {
            // A Google Cloud service-account key file is too large for a keychain entry; only
            // what signing needs is kept (#742).
            let secret =
                if account == nodecraft_providers::google_cloud::ACCOUNT { nodecraft_providers::google_cloud::compact(&key) } else { Secret::new(&key) };
            (Account::new(&account).map_err(to_error)?, KeyOp::Set(secret.map_err(to_error)?))
        }
        KeyRequest::Remove { account } => (Account::new(&account).map_err(to_error)?, KeyOp::Remove),
        KeyRequest::Status { account } => (Account::new(&account).map_err(to_error)?, KeyOp::Status),
        KeyRequest::Test { account } => (Account::new(&account).map_err(to_error)?, KeyOp::Test),
    })
}

/// Runs a checked request against `store` (this is where a keychain prompt can block).
fn execute(store: &dyn SecretStore, account: &Account, op: &KeyOp) -> Result<Value, Error> {
    match op {
        KeyOp::Set(secret) => {
            store.set(account, secret).map_err(to_error)?;
            Ok(json!({ "stored": true, "masked": secret.masked() }))
        }
        KeyOp::Remove => Ok(json!({ "removed": store.delete(account).map_err(to_error)? })),
        KeyOp::Status => {
            let found = store.get(account).map_err(to_error)?;
            Ok(json!({ "stored": found.is_some(), "masked": found.map(|s| s.masked()) }))
        }
        // A check waits on the network; a synchronous service has nowhere to run it.
        KeyOp::Test => Err(no_test_host()),
    }
}

fn no_test_host() -> Error {
    Error::new(ErrorKind::Unsupported, "testing a key needs the desktop app's run host, which isn't running here; this host can't send the check")
}

/// Registers the `keys` host service on `services`, answering synchronously from `store`. For
/// headless hosts (CLI, MCP) where a keychain prompt may block the call; the app uses
/// [`register_key_worker`] so the window never freezes.
pub fn register_key_service(services: &mut Services, store: Arc<dyn SecretStore>) -> Result<(), Error> {
    let store = Mutex::new(store);
    services.register(KEY_SERVICE, move |request: &Value| {
        let (account, op) = parse(request)?;
        let store = store.lock().unwrap_or_else(PoisonError::into_inner);
        execute(store.as_ref(), &account, &op)
    })
}

/// String storage scoped to one web origin (the browser's `localStorage`), as [`OriginStore`]
/// needs it. The host provides it; this crate has no browser bindings.
pub trait OriginStorage: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>, SecretError>;
    fn set(&self, key: &str, value: &str) -> Result<(), SecretError>;
    fn remove(&self, key: &str) -> Result<(), SecretError>;
    /// Every key stored for the origin, NodeCraft's or not.
    fn keys(&self) -> Result<Vec<String>, SecretError>;
}

/// Where [`OriginStore`] puts a key: this prefix and the account name.
pub const ORIGIN_KEY_PREFIX: &str = "nodecraft.key.";

/// Keys kept per origin in the browser (#118): readable by anyone using that browser profile, so
/// the panel says so. Values are checked like a keychain's on the way out.
pub struct OriginStore<S>(S);

impl<S: OriginStorage> OriginStore<S> {
    pub fn new(storage: S) -> Self {
        Self(storage)
    }

    /// The accounts with a key stored here, for listing them in the panel (the browser build has
    /// no settings file to remember them in). Entries that aren't valid account names are skipped.
    pub fn accounts(&self) -> Result<Vec<Account>, SecretError> {
        let mut accounts: Vec<Account> =
            self.0.keys()?.iter().filter_map(|key| key.strip_prefix(ORIGIN_KEY_PREFIX)).filter_map(|name| Account::new(name).ok()).collect();
        accounts.sort();
        accounts.dedup();
        Ok(accounts)
    }
}

fn origin_key(account: &Account) -> String {
    format!("{ORIGIN_KEY_PREFIX}{}", account.as_str())
}

impl<S: OriginStorage> SecretStore for OriginStore<S> {
    fn get(&self, account: &Account) -> Result<Option<Secret>, SecretError> {
        match self.0.get(&origin_key(account))? {
            // Edited by hand or by another page script: never echo it.
            Some(value) => Secret::new(&value).map(Some).map_err(|_| SecretError::Failed("the stored key can't be used; set it again".into())),
            None => Ok(None),
        }
    }
    fn set(&self, account: &Account, secret: &Secret) -> Result<(), SecretError> {
        self.0.set(&origin_key(account), secret.expose())
    }
    fn delete(&self, account: &Account) -> Result<bool, SecretError> {
        let key = origin_key(account);
        if self.0.get(&key)?.is_none() {
            return Ok(false);
        }
        self.0.remove(&key)?;
        Ok(true)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use worker::{KeyOperation, KeyOutcome, KeyResults, KeyWorker, register_key_worker};

#[cfg(not(target_arch = "wasm32"))]
mod worker {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};

    use crate::key_test::KeyTestHost;

    /// Requests waiting for the keychain; more are refused as busy.
    const QUEUE: usize = 64;

    struct Job {
        id: u64,
        account: Account,
        op: KeyOp,
    }

    /// The kind of keychain request, without its secret or any other request payload.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum KeyOperation {
        Set,
        Remove,
        Status,
        Test,
    }

    /// The result of a request handed to the [`KeyWorker`].
    #[derive(Debug, Clone, PartialEq)]
    pub struct KeyOutcome {
        /// The `pending` id the service returned.
        pub id: u64,
        pub account: String,
        pub operation: KeyOperation,
        /// Same shape as the synchronous service's result; errors never contain the key.
        pub result: Result<Value, Error>,
    }

    /// Runs keychain calls on their own thread, so an unlock or access prompt never blocks the
    /// thread that dispatches commands (the UI). The submitting side; results go to the one
    /// [`KeyResults`] returned with it.
    pub struct KeyWorker {
        jobs: SyncSender<Job>,
        next: AtomicU64,
        /// Whether `keys.test` can run here (the worker was given a [`KeyTestHost`]).
        tests: bool,
    }

    /// Where a [`KeyWorker`]'s results arrive. There is exactly one, held by the host, which routes
    /// each outcome by its `pending` id to whoever asked (the keys panel, the in-app agent). Both
    /// queues are bounded: a host that stops reading makes new requests fail as busy.
    pub struct KeyResults(Receiver<KeyOutcome>);

    impl KeyResults {
        /// At most one result-queue's worth of outcomes may be returned by one drain.
        pub const MAX_BATCH: usize = QUEUE;

        /// Up to [`Self::MAX_BATCH`] available results, in request order (never blocks).
        /// Concurrently arriving results can join this batch, but cannot extend it past the
        /// bound. Remaining outcomes stay queued for later calls; none are skipped or dropped.
        pub fn drain(&self) -> Vec<KeyOutcome> {
            let outcomes = self.0.try_iter().take(Self::MAX_BATCH);
            #[cfg(test)]
            let outcomes = outcomes.inspect(|outcome| tests::after_receive(outcome.id));
            outcomes.collect()
        }
    }

    impl KeyWorker {
        /// Starts the worker thread over `store`. Once both halves are dropped, queued requests
        /// are discarded; a keychain call already running (for example waiting on a prompt)
        /// still finishes first, and its result is dropped.
        pub fn spawn(store: Arc<dyn SecretStore>) -> Result<(Arc<Self>, KeyResults), Error> {
            Self::spawn_with_tests(store, None)
        }

        /// [`Self::spawn`], also answering `keys.test` by sending checks through `host`. Without a
        /// host a test is refused at once as unsupported.
        pub fn spawn_with_tests(store: Arc<dyn SecretStore>, host: Option<KeyTestHost>) -> Result<(Arc<Self>, KeyResults), Error> {
            let tests = host.is_some();
            let (jobs, inbox) = sync_channel::<Job>(QUEUE);
            let (outbox, done) = sync_channel::<KeyOutcome>(QUEUE);
            std::thread::Builder::new()
                .name("nodecraft-keychain".into())
                .spawn(move || {
                    for job in inbox {
                        // A keychain backend that panics fails this request, not the worker.
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match (&job.op, &host) {
                            (KeyOp::Test, Some(host)) => test(store.as_ref(), &job.account, host),
                            _ => execute(store.as_ref(), &job.account, &job.op),
                        }))
                        .unwrap_or_else(|_| Err(Error::new(ErrorKind::Internal, "the keychain call failed unexpectedly")));
                        let operation = match job.op {
                            KeyOp::Set(_) => KeyOperation::Set,
                            KeyOp::Remove => KeyOperation::Remove,
                            KeyOp::Status => KeyOperation::Status,
                            KeyOp::Test => KeyOperation::Test,
                        };
                        if outbox.send(KeyOutcome { id: job.id, account: job.account.as_str().to_owned(), operation, result }).is_err() {
                            break;
                        }
                    }
                })
                .map_err(|e| Error::new(ErrorKind::Unsupported, format!("can't start the keychain worker: {e}")))?;
            Ok((Arc::new(Self { jobs, next: AtomicU64::new(1), tests }), KeyResults(done)))
        }

        fn submit(&self, account: Account, op: KeyOp) -> Result<u64, Error> {
            let id = self.next.fetch_add(1, Ordering::Relaxed);
            match self.jobs.try_send(Job { id, account, op }) {
                Ok(()) => Ok(id),
                Err(TrySendError::Full(_)) => Err(Error::new(ErrorKind::Busy, "the keychain is still answering earlier requests; try again")),
                Err(TrySendError::Disconnected(_)) => Err(Error::new(ErrorKind::Internal, "the keychain worker has stopped")),
            }
        }
    }

    /// Registers the `keys` host service so that it checks the request, queues it on `worker`
    /// and returns `{"pending": id}` at once; the result arrives through [`KeyResults::drain`]
    /// with the same id. So in the app, `keys.*` commands answer `{"pending": id}`; headless hosts
    /// (CLI, MCP) use [`register_key_service`] and answer directly.
    pub fn register_key_worker(services: &mut Services, worker: Arc<KeyWorker>) -> Result<(), Error> {
        services.register(KEY_SERVICE, move |request: &Value| {
            let (account, op) = parse(request)?;
            if matches!(op, KeyOp::Test) && !worker.tests {
                return Err(no_test_host());
            }
            let id = worker.submit(account, op)?;
            Ok(json!({ "pending": id }))
        })
    }
    /// Runs one `keys.test` on the worker thread: reads the key, sends the check on `host`'s
    /// runtime and waits for it there, so results keep their order and the queue its bound. That
    /// wait (at most 25 s) delays key requests queued behind it. The result carries the stored
    /// key's masked tail, as `keys.status` does, so the panel keeps showing which key it was.
    fn test(store: &dyn SecretStore, account: &Account, host: &KeyTestHost) -> Result<Value, Error> {
        let Some(key) = store.get(account).map_err(to_error)? else {
            return Err(Error::new(ErrorKind::NotFound, format!("no key is stored for {}", account.as_str())));
        };
        let masked = key.masked();
        // A key set up for a custom base URL is checked there, where runs send it (#962), or not
        // at all when there's no one place to check it.
        let custom = crate::key_test::redirected_to(host, account);
        if custom.is_none() && crate::key_test::redirected(host, account) {
            let mut answer = crate::key_test::KeyCheck::Unverifiable(crate::key_test::REDIRECTED).to_json();
            if let Some(fields) = answer.as_object_mut() {
                fields.insert("masked".into(), json!(masked));
            }
            return Ok(answer);
        }
        let (tx, rx) = sync_channel(1);
        let (account, http, host_view) = (account.clone(), Arc::clone(&host.http), host.clone());
        host.runtime.spawn(Box::pin(async move {
            let checked = match custom {
                _ if crate::key_test::is_comfy(&account) => crate::key_test::check_comfy(&account, &key, &host_view).await,
                Some(base) => crate::key_test::check_at(&account, &key, &base, http.as_ref()).await,
                None => crate::key_test::check(&account, &key, http.as_ref()).await,
            };
            let _ = tx.send(checked);
        }));
        let wait = std::time::Duration::from_millis(crate::key_test::TEST_TIMEOUT_MS.saturating_add(5_000));
        match rx.recv_timeout(wait) {
            Ok(result) => result.map(|check| {
                let mut answer = check.to_json();
                if let Some(fields) = answer.as_object_mut() {
                    fields.insert("masked".into(), json!(masked));
                }
                answer
            }),
            Err(RecvTimeoutError::Timeout) => Err(Error::new(ErrorKind::Timeout, "the provider didn't answer the key check in time")),
            Err(RecvTimeoutError::Disconnected) => Err(Error::new(ErrorKind::Internal, "the key check stopped before it finished")),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::{
            cell::RefCell,
            sync::atomic::AtomicUsize,
            sync::mpsc::{Sender, channel},
            time::Duration,
        };

        // A thread-local scheduling probe observes the real drain iterator. It has no runtime
        // counterpart and never receives secrets. The fake store controls all worker progress.
        type ReceiveProbe = Box<dyn Fn(u64)>;
        thread_local! {
            static AFTER_RECEIVE: RefCell<Option<ReceiveProbe>> = RefCell::new(None);
        }
        pub(super) fn after_receive(id: u64) {
            AFTER_RECEIVE.with(|probe| {
                if let Some(probe) = probe.borrow().as_ref() {
                    probe(id);
                }
            });
        }
        struct ClearProbe;
        impl Drop for ClearProbe {
            fn drop(&mut self) {
                AFTER_RECEIVE.with(|probe| *probe.borrow_mut() = None);
            }
        }
        struct GatedStore {
            entered: Sender<usize>,
            permit: Mutex<Receiver<()>>,
            calls: AtomicUsize,
        }
        impl SecretStore for GatedStore {
            fn get(&self, _: &Account) -> Result<Option<Secret>, SecretError> {
                let call = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
                self.entered.send(call).map_err(|_| SecretError::Failed("fixture closed".into()))?;
                self.permit.lock().unwrap().recv_timeout(Duration::from_secs(10)).map_err(|_| SecretError::Failed("fixture did not release call".into()))?;
                Ok(None)
            }
            fn set(&self, _: &Account, _: &Secret) -> Result<(), SecretError> {
                panic!("unexpected write in status-only fixture")
            }
            fn delete(&self, _: &Account) -> Result<bool, SecretError> {
                panic!("unexpected delete in status-only fixture")
            }
        }
        #[test]
        fn drain_stays_bounded_during_synchronized_refill_and_delivers_every_result_once() {
            let (entered, calls) = channel();
            let (permit, permits) = channel();
            let (worker, results) = KeyWorker::spawn(Arc::new(GatedStore { entered, permit: Mutex::new(permits), calls: AtomicUsize::new(0) })).unwrap();
            let account = Account::new("openai").unwrap();
            assert_eq!(worker.submit(account.clone(), KeyOp::Status).unwrap(), 1);
            assert_eq!(calls.recv_timeout(Duration::from_secs(10)).unwrap(), 1);
            // The first call is parked, so exactly QUEUE further requests fit the inbox.
            for expected in 2..=QUEUE as u64 + 1 {
                assert_eq!(worker.submit(account.clone(), KeyOp::Status).unwrap(), expected);
            }
            for call in 1..=QUEUE {
                if call != 1 {
                    assert_eq!(calls.recv_timeout(Duration::from_secs(10)).unwrap(), call);
                }
                permit.send(()).unwrap();
            }
            // Entering call65 proves64 outcomes were sent into the bounded result queue.
            assert_eq!(calls.recv_timeout(Duration::from_secs(10)).unwrap(), QUEUE + 1);
            assert_eq!(worker.submit(account, KeyOp::Status).unwrap(), QUEUE as u64 + 2);
            let refill = permit.clone();
            AFTER_RECEIVE.with(|probe| {
                *probe.borrow_mut() = Some(Box::new(move |id| {
                    if id == 1 {
                        refill.send(()).unwrap();
                        // Call66 cannot start before the worker sends result65. Thus result65
                        // is queued before the draining iterator resumes after its first receive.
                        assert_eq!(calls.recv_timeout(Duration::from_secs(10)).unwrap(), QUEUE + 2);
                    }
                }))
            });
            let reset = ClearProbe;
            let mut delivered = results.drain();
            drop(reset);
            assert_eq!(delivered.len(), KeyResults::MAX_BATCH, "refill must not extend one drain beyond its fixed batch");
            assert_eq!(delivered.iter().map(|outcome| outcome.id).collect::<Vec<_>>(), (1..=QUEUE as u64).collect::<Vec<_>>());
            // The result admitted during that drain is retained for the next call.
            let next = results.drain();
            assert_eq!(next.iter().map(|outcome| outcome.id).collect::<Vec<_>>(), [QUEUE as u64 + 1]);
            delivered.extend(next);
            assert!(results.drain().is_empty(), "the last fake call is still parked: empty drain doesn't wait");
            drop(worker); // Closing submission must still deliver the last running call.
            permit.send(()).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while delivered.len() < QUEUE + 2 {
                let batch = results.drain();
                assert!(batch.len() <= KeyResults::MAX_BATCH);
                delivered.extend(batch);
                assert!(std::time::Instant::now() < deadline, "the worker didn't finish its final result");
                std::thread::yield_now();
            }
            assert_eq!(
                delivered.iter().map(|outcome| outcome.id).collect::<Vec<_>>(),
                (1..=QUEUE as u64 + 2).collect::<Vec<_>>(),
                "ordered exactly-once delivery across batches"
            );
            assert!(delivered.iter().all(|outcome| outcome.account == "openai" && outcome.result == Ok(json!({"stored":false,"masked":null}))));
            // Waiting for disconnect is test-only; drain remains nonblocking on a closed queue.
            assert!(matches!(results.0.recv_timeout(Duration::from_secs(10)), Err(std::sync::mpsc::RecvTimeoutError::Disconnected)));
            assert!(results.drain().is_empty());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_service_round_trip_without_echoing_keys() {
        let mut services = Services::default();
        register_key_service(&mut services, Arc::new(MemoryStore::default())).unwrap();
        let set = services.invoke(KEY_SERVICE, &json!({"op": "set", "account": "openai", "key": "sk-proj-abcdefghij1234"})).unwrap();
        assert_eq!(set, json!({"stored": true, "masked": "…1234"}));
        assert!(!set.to_string().contains("abcdefghij"));
        let status = services.invoke(KEY_SERVICE, &json!({"op": "status", "account": "openai"})).unwrap();
        assert_eq!(status, json!({"stored": true, "masked": "…1234"}));
        let bad = services.invoke(KEY_SERVICE, &json!({"op": "set", "account": "openai", "key": "sk-secret with space"})).unwrap_err();
        assert!(!bad.to_string().contains("sk-secret"), "{bad}");
        assert_eq!(services.invoke(KEY_SERVICE, &json!({"op": "remove", "account": "openai"})).unwrap(), json!({"removed": true}));
        assert_eq!(services.invoke(KEY_SERVICE, &json!({"op": "status", "account": "openai"})).unwrap(), json!({"stored": false, "masked": null}));
        assert!(services.invoke(KEY_SERVICE, &json!({"op": "drop_all"})).is_err());
    }

    use std::collections::BTreeMap;

    /// `localStorage` as a map, with a switch that makes it refuse writes (a full quota).
    #[derive(Default)]
    struct Origin(Mutex<BTreeMap<String, String>>, std::sync::atomic::AtomicBool);

    impl OriginStorage for Origin {
        fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        fn set(&self, key: &str, value: &str) -> Result<(), SecretError> {
            if self.1.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(SecretError::Failed("this site's browser storage is full".into()));
            }
            self.0.lock().unwrap().insert(key.into(), value.into());
            Ok(())
        }
        fn remove(&self, key: &str) -> Result<(), SecretError> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
        fn keys(&self) -> Result<Vec<String>, SecretError> {
            Ok(self.0.lock().unwrap().keys().cloned().collect())
        }
    }

    #[test]
    fn origin_keys_round_trip_under_their_own_prefix() {
        let store = Arc::new(OriginStore::new(Origin::default()));
        let mut services = Services::default();
        register_key_service(&mut services, Arc::clone(&store) as Arc<dyn SecretStore>).unwrap();
        let set = services.invoke(KEY_SERVICE, &json!({"op": "set", "account": "openai", "key": "sk-proj-abcdefghij1234"})).unwrap();
        assert_eq!(set, json!({"stored": true, "masked": "…1234"}));
        assert_eq!(store.0.get("nodecraft.key.openai").unwrap().as_deref(), Some("sk-proj-abcdefghij1234"));
        services.invoke(KEY_SERVICE, &json!({"op": "set", "account": "comfyui:gpu-box:8188", "key": "tok-12345678"})).unwrap();
        // Other page data and names that aren't accounts are not listed.
        store.0.set("theme", "dark").unwrap();
        store.0.set("nodecraft.key.Not Valid", "x").unwrap();
        let names: Vec<String> = store.accounts().unwrap().iter().map(|a| a.as_str().to_owned()).collect();
        assert_eq!(names, ["comfyui:gpu-box:8188", "openai"]);
        assert_eq!(services.invoke(KEY_SERVICE, &json!({"op": "remove", "account": "openai"})).unwrap(), json!({"removed": true}));
        assert_eq!(services.invoke(KEY_SERVICE, &json!({"op": "remove", "account": "openai"})).unwrap(), json!({"removed": false}));
        assert_eq!(store.0.get("theme").unwrap().as_deref(), Some("dark"), "other entries are left alone");
    }

    #[test]
    fn a_damaged_or_refused_origin_key_says_so_without_echoing_it() {
        let store = OriginStore::new(Origin::default());
        let account = Account::new("openai").unwrap();
        store.0.set("nodecraft.key.openai", "sk-leaked with space").unwrap();
        let err = store.get(&account).unwrap_err();
        assert!(!err.to_string().contains("sk-leaked"), "{err}");
        store.0.1.store(true, std::sync::atomic::Ordering::Relaxed);
        let err = to_error(store.set(&account, &Secret::new("sk-proj-abcdefghij1234").unwrap()).unwrap_err());
        assert!(err.message.contains("full") && !err.message.contains("abcdefghij"), "{}", err.message);
    }

    /// A keychain that takes a while to answer (an unlock prompt).
    #[cfg(not(target_arch = "wasm32"))]
    struct Slow(MemoryStore, std::time::Duration);

    #[cfg(not(target_arch = "wasm32"))]
    impl SecretStore for Slow {
        fn get(&self, account: &Account) -> Result<Option<Secret>, SecretError> {
            std::thread::sleep(self.1);
            self.0.get(account)
        }
        fn set(&self, account: &Account, secret: &Secret) -> Result<(), SecretError> {
            std::thread::sleep(self.1);
            self.0.set(account, secret)
        }
        fn delete(&self, account: &Account) -> Result<bool, SecretError> {
            std::thread::sleep(self.1);
            self.0.delete(account)
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn wait(results: &KeyResults, id: u64) -> KeyOutcome {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let mut arrived = results.drain();
            assert!(arrived.iter().all(|o| o.id <= id), "results come in request order");
            if let Some(done) = arrived.iter().position(|o| o.id == id).map(|i| arrived.swap_remove(i)) {
                return done;
            }
            assert!(std::time::Instant::now() < deadline, "no result for {id}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_worker_answers_later_without_blocking_the_caller() {
        let (worker, results) = KeyWorker::spawn(Arc::new(Slow(MemoryStore::default(), std::time::Duration::from_millis(300)))).unwrap();
        let mut services = Services::default();
        register_key_worker(&mut services, Arc::clone(&worker)).unwrap();
        let pending = services.invoke(KEY_SERVICE, &json!({"op": "set", "account": "openai", "key": "sk-proj-abcdefghij1234"})).unwrap();
        assert!(results.drain().is_empty(), "the call returned before the keychain answered");
        let id = pending["pending"].as_u64().unwrap();
        let done = wait(&results, id);
        assert_eq!(done.result, Ok(json!({"stored": true, "masked": "…1234"})));
        assert_eq!(done.account, "openai");
        let status = services.invoke(KEY_SERVICE, &json!({"op": "status", "account": "openai"})).unwrap()["pending"].as_u64().unwrap();
        assert_eq!(wait(&results, status).result, Ok(json!({"stored": true, "masked": "…1234"})));
        // Bad input fails at once, without queueing, and never echoes the key.
        let bad = services.invoke(KEY_SERVICE, &json!({"op": "set", "account": "openai", "key": "sk-secret with space"})).unwrap_err();
        assert!(!bad.to_string().contains("sk-secret"));
        assert!(services.invoke(KEY_SERVICE, &json!({"op": "set", "account": "Not Valid", "key": "x"})).is_err());
    }

    /// Runs each spawned check on its own thread, like the app's tokio runtime.
    #[cfg(not(target_arch = "wasm32"))]
    struct Pool;
    #[cfg(not(target_arch = "wasm32"))]
    impl nodecraft_exec::driver::Runtime for Pool {
        fn spawn(&self, task: nodecraft_exec::driver::TaskFuture<()>) {
            std::thread::spawn(move || futures::executor::block_on(task));
        }
        fn sleep(&self, _: u64) -> nodecraft_exec::driver::TaskFuture<()> {
            Box::pin(async {})
        }
        fn now_ms(&self) -> u64 {
            0
        }
    }

    /// Answers every check with `status`, counting requests and the keys they carried.
    #[cfg(not(target_arch = "wasm32"))]
    struct Answer(u16, Mutex<Vec<String>>);
    #[cfg(not(target_arch = "wasm32"))]
    impl nodecraft_providers::http::Http for Answer {
        fn send(
            &self,
            _: nodecraft_providers::http::HttpRequest,
        ) -> nodecraft_providers::BoxFuture<'_, Result<nodecraft_providers::http::HttpResponse, nodecraft_providers::ProviderError>> {
            panic!("key checks never follow redirects")
        }
        fn send_no_redirect(
            &self,
            request: nodecraft_providers::http::HttpRequest,
        ) -> nodecraft_providers::BoxFuture<'_, Result<nodecraft_providers::http::HttpResponse, nodecraft_providers::ProviderError>> {
            self.1.lock().unwrap().extend(request.headers.into_iter().map(|(_, v)| v));
            let status = self.0;
            Box::pin(async move { Ok(nodecraft_providers::http::HttpResponse { status, headers: vec![], body: b"{}".to_vec() }) })
        }
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_key_test_runs_on_the_worker_and_is_unsupported_without_a_host() {
        let store = Arc::new(MemoryStore::default());
        store.set(&Account::new("openai").unwrap(), &Secret::new("sk-proj-abcdefghij1234").unwrap()).unwrap();
        let test = json!({"op": "test", "account": "openai"});
        // The synchronous service (CLI, MCP, browser) and a worker without a host refuse at once.
        let mut sync = Services::default();
        register_key_service(&mut sync, store.clone()).unwrap();
        assert_eq!(sync.invoke(KEY_SERVICE, &test).unwrap_err().kind, ErrorKind::Unsupported);
        let (worker, _results) = KeyWorker::spawn(store.clone()).unwrap();
        let mut bare = Services::default();
        register_key_worker(&mut bare, worker).unwrap();
        assert_eq!(bare.invoke(KEY_SERVICE, &test).unwrap_err().kind, ErrorKind::Unsupported);

        for (status, expected) in [(200, Ok(json!({"result": "verified", "masked": "…1234"}))), (401, Err(ErrorKind::Authentication))] {
            let http = Arc::new(Answer(status, Mutex::new(vec![])));
            let host = crate::key_test::KeyTestHost { runtime: Arc::new(Pool), http: http.clone(), providers: None };
            let (worker, results) = KeyWorker::spawn_with_tests(store.clone(), Some(host)).unwrap();
            let mut services = Services::default();
            register_key_worker(&mut services, worker).unwrap();
            let id = services.invoke(KEY_SERVICE, &test).unwrap()["pending"].as_u64().unwrap();
            let done = wait(&results, id);
            assert_eq!(done.operation, KeyOperation::Test);
            assert_eq!(done.result.map_err(|e| e.kind), expected);
            assert_eq!(http.1.lock().unwrap().as_slice(), ["Bearer sk-proj-abcdefghij1234"], "the stored key, in its one header");
            // No stored key: nothing is sent.
            let missing = services.invoke(KEY_SERVICE, &json!({"op": "test", "account": "anthropic"})).unwrap()["pending"].as_u64().unwrap();
            assert_eq!(wait(&results, missing).result.unwrap_err().kind, ErrorKind::NotFound);
            assert_eq!(http.1.lock().unwrap().len(), 1);
        }
        // A key set up for a custom base URL (#960) is never sent to the provider's own API: it is
        // checked at that server, where runs send it (#962).
        let gateway = |url: &str| {
            let mut custom = crate::settings::ProviderSettings::default();
            custom.base_urls.insert("openai".into(), url.into());
            custom
        };
        let tested = |views: Vec<crate::settings::ProviderSettings>| {
            let http = Arc::new(Answer(200, Mutex::new(vec![])));
            let host = crate::key_test::KeyTestHost { runtime: Arc::new(Pool), http: http.clone(), providers: Some(Arc::new(move || views.clone())) };
            let (worker, results) = KeyWorker::spawn_with_tests(store.clone(), Some(host)).unwrap();
            let mut services = Services::default();
            register_key_worker(&mut services, worker).unwrap();
            let id = services.invoke(KEY_SERVICE, &test).unwrap()["pending"].as_u64().unwrap();
            let answer = wait(&results, id).result.unwrap();
            let sent = http.1.lock().unwrap().clone();
            (answer, sent)
        };
        let (answer, sent) = tested(vec![gateway("https://gateway.example/v1"), gateway("https://gateway.example/v1/")]);
        assert_eq!(answer, json!({"result": "verified", "masked": "…1234"}));
        assert_eq!(sent, ["Bearer sk-proj-abcdefghij1234"], "the stored key, to the custom server");
        // Views naming different servers, or one naming none (runs may still use the provider's
        // own API): no one place to check it, so nothing is sent, in either order.
        for views in [
            vec![gateway("https://one.example/v1"), gateway("https://two.example/v1")],
            vec![crate::settings::ProviderSettings::default(), gateway("https://gateway.example/v1")],
            vec![gateway("https://gateway.example/v1"), crate::settings::ProviderSettings::default()],
        ] {
            let (answer, sent) = tested(views);
            assert_eq!(answer, json!({"result": "unverifiable", "reason": crate::key_test::REDIRECTED, "masked": "…1234"}));
            assert!(sent.is_empty(), "nothing is sent");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_full_queue_is_busy_and_a_panicking_keychain_fails_one_request() {
        struct Panics;
        impl SecretStore for Panics {
            fn get(&self, _: &Account) -> Result<Option<Secret>, SecretError> {
                panic!("backend bug")
            }
            fn set(&self, _: &Account, _: &Secret) -> Result<(), SecretError> {
                std::thread::sleep(std::time::Duration::from_millis(200));
                Ok(())
            }
            fn delete(&self, _: &Account) -> Result<bool, SecretError> {
                Ok(true)
            }
        }
        let (worker, results) = KeyWorker::spawn(Arc::new(Panics)).unwrap();
        let mut services = Services::default();
        register_key_worker(&mut services, Arc::clone(&worker)).unwrap();
        let first = services.invoke(KEY_SERVICE, &json!({"op": "status", "account": "openai"})).unwrap()["pending"].as_u64().unwrap();
        assert_eq!(wait(&results, first).result.unwrap_err().kind, ErrorKind::Internal);
        // The worker survived the panic.
        let next = services.invoke(KEY_SERVICE, &json!({"op": "remove", "account": "openai"})).unwrap()["pending"].as_u64().unwrap();
        assert_eq!(wait(&results, next).result, Ok(json!({"removed": true})));
        let mut busy = false;
        for _ in 0..200 {
            if let Err(e) = services.invoke(KEY_SERVICE, &json!({"op": "set", "account": "openai", "key": "sk-1234567890"})) {
                assert_eq!(e.kind, ErrorKind::Busy);
                busy = true;
                break;
            }
        }
        assert!(busy, "a slow keychain eventually refuses more work instead of queueing without bound");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn unread_results_make_requests_busy_and_dropping_the_worker_stops_it() {
        let (worker, results) = KeyWorker::spawn(Arc::new(MemoryStore::default())).unwrap();
        let mut services = Services::default();
        register_key_worker(&mut services, Arc::clone(&worker)).unwrap();
        // Nobody reads the results: both bounded queues fill, then requests are refused.
        let mut refused = false;
        for _ in 0..1000 {
            match services.invoke(KEY_SERVICE, &json!({"op": "status", "account": "openai"})) {
                Ok(_) => std::thread::sleep(std::time::Duration::from_millis(1)),
                Err(e) => {
                    assert_eq!(e.kind, ErrorKind::Busy);
                    refused = true;
                    break;
                }
            }
        }
        assert!(refused, "results can't pile up without bound");
        assert!(!results.drain().is_empty());
        // Without its results reader the thread stops, and new requests say so.
        drop(results);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match services.invoke(KEY_SERVICE, &json!({"op": "status", "account": "openai"})) {
                Err(e) if e.kind == ErrorKind::Internal => break,
                _ => {
                    assert!(std::time::Instant::now() < deadline, "the worker thread never stopped");
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        }
        drop(services);
        drop(worker);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn keychain_errors_never_echo_stored_bytes() {
        use keyring::Error as E;
        let secret = b"sk-live-secret-bytes".to_vec();
        let platform = || -> Box<dyn std::error::Error + Send + Sync> { Box::new(std::io::Error::other("platform said no")) };
        for e in [
            E::BadEncoding(secret.clone()),
            E::BadDataFormat(secret.clone(), platform()),
            E::TooLong("password".into(), 2560),
            E::Invalid("p".into(), "r".into()),
            E::PlatformFailure(platform()),
        ] {
            let msg = keychain::map(e).to_string();
            assert!(!msg.contains("sk-live"), "{msg}");
        }
        assert!(matches!(keychain::map(E::NoStorageAccess(platform())), SecretError::Denied(_)));
        assert!(keychain::map(E::TooLong("password".into(), 2560)).to_string().contains("2560"));
    }

    /// Opt-in: touches the real keychain (`NODECRAFT_LIVE_KEYCHAIN=1`); never in CI.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn live_keychain_round_trip() {
        if std::env::var("NODECRAFT_LIVE_KEYCHAIN").ok().as_deref() != Some("1") {
            return;
        }
        let store = KeyringStore;
        let acc = Account::new("nodecraft-live-test").unwrap();
        store.set(&acc, &Secret::new("test-value-123456").unwrap()).unwrap();
        assert_eq!(store.get(&acc).unwrap().map(|s| s.expose().to_owned()).as_deref(), Some("test-value-123456"));
        assert!(store.delete(&acc).unwrap());
        assert!(store.get(&acc).unwrap().is_none());
    }
}
