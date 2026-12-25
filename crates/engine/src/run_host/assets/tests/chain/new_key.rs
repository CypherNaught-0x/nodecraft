//! The provider's key is replaced while a run goes on (#1264): what wasn't sent yet goes out with the
//! new key or not at all, and a job that was sent is followed with whichever key the provider takes.
use super::*;
use crate::provider_keys::Keyed;
use nodecraft_providers::ErrorKind;
use std::collections::BTreeSet;

/// A provider with several accounts, each of which knows only its own jobs and keys.
#[derive(Default)]
struct Accounts {
    revoked: Mutex<BTreeSet<&'static str>>,
    /// What was sent: with which key, to which account, under which idempotency key.
    sent: Mutex<Vec<(&'static str, char, String)>>,
    /// Jobs end only while this is set.
    open: AtomicBool,
    /// The next request's reply comes only once this is unset, and is lost then.
    lose: AtomicBool,
    /// The first key is revoked as soon as a job is to be stopped with it.
    revoke_on_cancel: AtomicBool,
    /// The jobs that were stopped.
    stopped: Mutex<BTreeSet<String>>,
}

/// It with one key, to one account.
struct Door(&'static str, char, Arc<Accounts>);

impl Door {
    fn let_in(&self) -> Result<(), ProviderError> {
        let refused = self.2.revoked.lock().unwrap().contains(self.0);
        if refused { Err(ProviderError::new(ErrorKind::Auth, "the key was revoked")) } else { Ok(()) }
    }
}

impl Provider for Door {
    fn id(&self) -> &str {
        "mock"
    }
    fn poll_interval_ms(&self, _: &JobProgress) -> u64 {
        1
    }
    fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        Box::pin(async move {
            self.let_in()?;
            let nth = {
                let mut sent = self.2.sent.lock().unwrap();
                sent.push((self.0, self.1, job.idempotency_key.clone()));
                sent.len()
            };
            if self.2.lose.load(Ordering::SeqCst) {
                while self.2.lose.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                return Err(ProviderError::new(ErrorKind::Network, "the connection was lost"));
            }
            Ok(Submission::Queued(JobHandle { remote_id: format!("{}{nth}", self.1), data: json!(null) }))
        })
    }
    fn poll<'a>(&'a self, handle: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        Box::pin(async move {
            self.let_in()?;
            if !handle.remote_id.starts_with(self.1) {
                return Err(ProviderError::new(ErrorKind::NotFound, "no such job"));
            }
            if self.2.stopped.lock().unwrap().contains(&handle.remote_id) {
                return Ok(JobProgress::Failed(ProviderError::new(ErrorKind::Cancelled, "it was stopped")));
            }
            if !self.2.open.load(Ordering::SeqCst) {
                return Ok(JobProgress::Queued { position: None });
            }
            let png = nodecraft_media::encode_png(8, 6, &[90, 80, 160, 255].repeat(48), &Default::default()).unwrap();
            let mut made = Completed::new(vec![Output::Bytes { mime: "image/png".into(), bytes: png.into() }]);
            made.usage.cost = Some(Money::new(Currency::USD, PRICE));
            Ok(JobProgress::Done(made))
        })
    }
    fn cancel<'a>(&'a self, handle: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async {
            if self.2.revoke_on_cancel.load(Ordering::SeqCst) {
                self.2.revoked.lock().unwrap().insert("first");
            }
            self.let_in()?;
            if handle.remote_id.starts_with(self.1) {
                self.2.stopped.lock().unwrap().insert(handle.remote_id.clone());
            }
            Ok(())
        })
    }
}

/// [`FIRST`] and, from its picture, [`SECOND`], with the first key of account A.
fn going(accounts: &Arc<Accounts>) -> (Chain, Arc<Keyed>) {
    let mut f = chain(PRICED);
    f.remove(&[LOCAL]);
    f.wire(50, (FIRST, "out"), (SECOND, "image"));
    let door: Arc<dyn Provider> = Arc::new(Door("first", 'A', Arc::clone(accounts)));
    let keys = Keyed::new(Arc::clone(&door));
    let mut routing = ProviderRouting::new();
    let binding = routing.bind(RegisteredProvider::default_instance(door).unwrap().with_keys(Arc::clone(&keys))).unwrap();
    for node in [FIRST, SECOND] {
        routing.select(node, "mock", binding.target()).unwrap();
    }
    f.session.set_provider_routing(routing).unwrap();
    f.start("selected", &[FIRST, SECOND], 2);
    f.until(|_| accounts.sent.lock().unwrap().len() == 1);
    (f, keys)
}

fn door(key: &'static str, account: char, accounts: &Arc<Accounts>) -> Result<Arc<dyn Provider>, String> {
    Ok(Arc::new(Door(key, account, Arc::clone(accounts))))
}

fn replace(keys: &Keyed, key: &'static str, account: char, accounts: &Arc<Accounts>) {
    keys.renewed(keys.replaced(), door(key, account, accounts));
}

fn sent(accounts: &Accounts) -> Vec<(&'static str, char)> {
    accounts.sent.lock().unwrap().iter().map(|(key, account, _)| (*key, *account)).collect()
}

fn spent(f: &Chain) -> u64 {
    let log = f.budget.log.lock().unwrap();
    log.entries().filter(|entry| entry.status == Charge::Actual).map(|entry| entry.cost.micros).sum()
}

#[test]
fn a_later_step_of_a_run_waits_for_the_new_key_and_goes_out_with_it() {
    let accounts = Arc::new(Accounts::default());
    let (mut f, keys) = going(&accounts);
    let earlier = keys.replaced();
    let change = keys.replaced();
    accounts.open.store(true, Ordering::SeqCst);
    f.until(|f| f.results([FIRST]) == [1]);
    keys.renewed(earlier, door("between", 'A', &accounts));
    for _ in 0..50 {
        f.notices.extend(f.host.pump(&mut f.session));
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(sent(&accounts), [("first", 'A')], "nothing goes out while the new key is read");
    keys.renewed(change, door("second", 'B', &accounts));
    f.done();
    assert_eq!(sent(&accounts), [("first", 'A'), ("second", 'B')]);
    assert_eq!((f.results([FIRST, SECOND]), spent(&f)), ([1, 1], 2 * PRICE), "{:?}", f.notices);
}

#[test]
fn a_job_that_was_sent_is_followed_with_whichever_key_the_provider_takes() {
    // The old key goes on working, or it was revoked and the new one is of the same account.
    for (account, revoked) in [('B', false), ('A', false), ('A', true)] {
        let accounts = Arc::new(Accounts::default());
        let (mut f, keys) = going(&accounts);
        if revoked {
            accounts.revoked.lock().unwrap().insert("first");
        }
        replace(&keys, "second", account, &accounts);
        accounts.open.store(true, Ordering::SeqCst);
        f.done();
        assert_eq!(sent(&accounts), [("first", 'A'), ("second", account)], "{account} {revoked}");
        assert_eq!((f.results([FIRST, SECOND]), spent(&f)), ([1, 1], 2 * PRICE), "{account} {revoked}: {:?}", f.notices);
    }
}

/// The new key is another account's, which never had the job. That it doesn't know it says nothing of
/// what became of it.
#[test]
fn a_job_no_key_can_ask_about_any_more_may_still_have_been_charged() {
    let accounts = Arc::new(Accounts::default());
    let (mut f, keys) = going(&accounts);
    accounts.revoked.lock().unwrap().insert("first");
    replace(&keys, "second", 'B', &accounts);
    f.done();
    assert_eq!(sent(&accounts), [("first", 'A')]);
    let job = f.host.jobs().into_iter().find(|job| job.node == FIRST).unwrap();
    assert!(job.may_have_been_charged(), "{job:?}");
    assert!(f.why(FIRST).contains("the key was revoked"), "{}", f.why(FIRST));
    assert_eq!(f.budget.log.lock().unwrap().entries().filter(|entry| entry.status == Charge::Unresolved).count(), 1);
}

/// The old key is refused as the job is cancelled, and the new one stops it: it was cancelled, whichever
/// account the new key is of, what it cost until then stays open, and the next run doesn't ask for it.
#[test]
fn a_job_cancelled_with_the_new_key_ends_as_cancelled() {
    for account in ['A', 'B'] {
        let accounts = Arc::new(Accounts::default());
        accounts.revoke_on_cancel.store(true, Ordering::SeqCst);
        let (mut f, keys) = going(&accounts);
        // It has the provider's handle by now, so there is something to stop.
        f.until(|f| f.host.jobs().iter().any(|job| job.node == FIRST && job.reported_sent));
        replace(&keys, "second", account, &accounts);
        f.session.dispatch("run.cancel_all", &json!({"accept_loss": true})).unwrap();
        f.done();
        let job = f.host.jobs().into_iter().find(|job| job.node == FIRST).unwrap();
        assert_eq!(job.state, crate::run_jobs::JobState::Cancelled, "{account}: {job:?}");
        assert_eq!(accounts.stopped.lock().unwrap().len(), usize::from(account == 'A'));
        assert!(job.may_have_been_charged(), "{account}: {job:?}");
        assert_eq!((sent(&accounts).len(), spent(&f)), (1, 0), "{account}");
        assert_eq!(f.budget.log.lock().unwrap().entries().filter(|entry| entry.status == Charge::Unresolved).count(), 1, "{account}");
        // It is over, so there is nothing to follow: the card's next run is a new job.
        accounts.open.store(true, Ordering::SeqCst);
        f.start("selected", &[FIRST], 1);
        f.done();
        assert_eq!((sent(&accounts), f.results([FIRST])), (vec![("first", 'A'), ("second", account)], [1]), "{account}: {:?}", f.notices);
    }
}

/// Its reply was lost, so it may be there. Only the account it was sent to knows its idempotency key.
#[test]
fn a_request_that_may_have_been_taken_is_sent_again_to_the_same_account() {
    let accounts = Arc::new(Accounts::default());
    accounts.lose.store(true, Ordering::SeqCst);
    accounts.open.store(true, Ordering::SeqCst);
    let (mut f, keys) = going(&accounts);
    replace(&keys, "second", 'B', &accounts);
    accounts.lose.store(false, Ordering::SeqCst);
    f.done();
    assert_eq!(sent(&accounts), [("first", 'A'), ("first", 'A'), ("second", 'B')], "{:?}", f.notices);
    let keys: Vec<_> = accounts.sent.lock().unwrap().iter().map(|(.., key)| key.clone()).collect();
    assert!(keys[0] == keys[1] && keys[1] != keys[2], "{keys:?}");
}

#[test]
fn a_removed_key_sends_nothing_more_and_costs_nothing_more() {
    let accounts = Arc::new(Accounts::default());
    let (mut f, keys) = going(&accounts);
    keys.renewed(keys.replaced(), Err::<Arc<dyn Provider>, _>("Mock needs an API key".into()));
    accounts.open.store(true, Ordering::SeqCst);
    f.done();
    assert_eq!((sent(&accounts), f.results([FIRST, SECOND]), spent(&f)), (vec![("first", 'A')], [1, 0], PRICE), "{:?}", f.notices);
    assert!(f.why(SECOND).contains("Mock needs an API key"), "{}", f.why(SECOND));
    let job = f.host.jobs().into_iter().find(|job| job.node == SECOND).unwrap();
    assert!(!job.may_have_been_charged(), "{job:?}");
    assert_eq!(f.budget.log.lock().unwrap().pending().count(), 0);
}

#[test]
fn a_run_can_be_cancelled_while_it_waits_for_the_new_key() {
    let accounts = Arc::new(Accounts::default());
    let (mut f, keys) = going(&accounts);
    keys.replaced();
    accounts.open.store(true, Ordering::SeqCst);
    f.until(|f| f.results([FIRST]) == [1] && f.host.jobs().iter().any(|job| job.node == SECOND));
    f.session.dispatch("run.cancel_all", &json!({"accept_loss": true})).unwrap();
    f.done();
    assert_eq!((sent(&accounts).len(), spent(&f)), (1, PRICE), "{:?}", f.notices);
}
