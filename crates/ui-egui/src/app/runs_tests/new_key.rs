//! A key is saved, removed or changed elsewhere while a run goes on (#1264); how a run sends and
//! follows its jobs then is tested in the engine.
use super::*;
use crate::keys::AccountChange;

/// The scene of two cards in a row, the first of them sent with the old key. The maker reads the key
/// that holds: `None` when there is none.
struct Going {
    h: Harness<'static, NodeCraftApp>,
    old: Stubborn,
    new: Stubborn,
    key: Arc<Mutex<Option<bool>>>,
    built: Arc<AtomicUsize>,
}

fn going() -> Going {
    let (old, new) = (stubborn(), stubborn());
    let key = Arc::new(Mutex::new(Some(false)));
    let built = Arc::new(AtomicUsize::new(0));
    let (of_old, of_new, holds, count) = (old.clone(), new.clone(), Arc::clone(&key), Arc::clone(&built));
    let h = chain_running(Box::new(move |_, _| {
        count.fetch_add(1, Ordering::SeqCst);
        match *holds.lock().unwrap() {
            Some(false) => Ok(Arc::new(of_old.clone())),
            Some(true) => Ok(Arc::new(of_new.clone())),
            None => Err(Readiness::NeedsKey { account: "mock".into() }),
        }
    }));
    new.go.store(true, Ordering::SeqCst);
    Going { h, old, new, key, built }
}

impl Going {
    /// Lets the first card finish, and the run with it; how many jobs went out with each key.
    fn finish(&mut self) -> (usize, usize) {
        self.old.go.store(true, Ordering::SeqCst);
        frames_until(&mut self.h, idle);
        (self.old.mock.requests().len(), self.new.mock.requests().len())
    }
}

fn account(name: &str) -> Account {
    Account::new(name).unwrap()
}

#[test]
fn a_run_goes_on_with_the_key_that_was_saved_for_a_listed_account() {
    let mut f = going();
    *f.key.lock().unwrap() = Some(true);
    // Its account is in the list already: only the key is new.
    f.h.state_mut().save_accounts(vec![AccountChange::Remember(account("mock"))]);
    assert_eq!(f.finish(), (1, 1));
    assert_eq!(node(f.h.state()).history.len(), 1, "the job that was sent before is followed");
}

/// In the browser a key is saved by the command itself, from the keys panel or not: a run reads its own again,
/// and another provider's changes nothing for it, as on the desktop.
#[test]
fn a_run_goes_on_with_the_key_that_was_saved_in_the_browser_if_it_is_its_own() {
    for (name, with_each) in [("mock", (1, 1)), ("replicate", (2, 0))] {
        for panel in [false, true] {
            let mut f = going();
            *f.key.lock().unwrap() = Some(name == "mock");
            let changed = Arc::new(key_changes::KeyChanges::default());
            let store = key_changes::ObservedStore::new(Arc::new(MemoryStore::default()), Arc::clone(&changed));
            store.set(&account(name), &Secret::new(NEW_KEY).unwrap()).unwrap();
            f.h.state_mut().key_changes = Some(changed);
            if panel {
                f.h.state_mut().save_accounts(vec![AccountChange::Remember(account(name))]);
            }
            assert_eq!(f.finish(), with_each, "{name}, panel {panel}");
        }
    }
}

#[test]
fn another_providers_key_changes_nothing_for_a_run() {
    let mut f = going();
    let built = f.built.load(Ordering::SeqCst);
    f.h.state_mut().save_accounts(vec![AccountChange::Remember(account("replicate")), AccountChange::Found(account("mock"))]);
    assert_eq!(f.finish(), (2, 0));
    assert_eq!(f.built.load(Ordering::SeqCst), built);
}

#[test]
fn a_removed_key_ends_a_run_before_its_next_job_is_sent_and_says_so() {
    let mut f = going();
    *f.key.lock().unwrap() = None;
    f.h.state_mut().save_accounts(vec![AccountChange::Forget(account("mock"))]);
    assert_eq!(f.finish(), (1, 0));
    let said = f.h.state().notices.visible().map(|notice| notice.text.clone()).collect::<Vec<_>>().join(" | ");
    assert!(said.contains("needs an API key"), "{said}");
    assert_eq!(node(f.h.state()).history.len(), 1);
}

/// Its provider's address was changed since, and then the key: the new key is that server's, so it must not
/// go to the one this run was started with.
#[test]
fn a_run_gets_no_key_that_was_saved_for_another_address() {
    let mut f = going();
    let dir = tempfile::tempdir().unwrap();
    let (mut store, _) = nodecraft_engine::settings::open(nodecraft_engine::settings::Location::Dir(dir.path().to_path_buf()));
    store.update(|settings| {
        settings.providers.base_urls.insert("mock".into(), "https://other.example".to_owned().into());
    });
    f.h.state_mut().store = Some(store);
    *f.key.lock().unwrap() = Some(true);
    f.h.state_mut().save_accounts(vec![AccountChange::Remember(account("mock"))]);
    assert_eq!(f.finish(), (1, 0));
    let said = f.h.state().notices.visible().map(|notice| notice.text.clone()).collect::<Vec<_>>().join(" | ");
    assert!(said.contains("address and key changed"), "{said}");
    assert_eq!(node(f.h.state()).history.len(), 1, "the job that was sent before is followed");
}
