//! One adapter over the changes of its key (#1264). A run holds the adapters it began with, and an
//! adapter holds its key, so a run used to go on with a key that a person had replaced: with one that
//! no longer works every later job failed, and with one that still does, the old account paid.
//!
//! Whoever builds adapters says that a key changed ([`Keyed::replaced`]) and hands over the adapter that
//! has the new one ([`Keyed::renewed`]). A request that wasn't sent yet waits for that, and isn't sent at
//! all where there is none. A job the provider has is followed with the key it was sent with, and with the
//! others once that one is refused: which of them the provider takes isn't known here.
use crate::key_marks::{KeyMark, Made, Whose};
use crate::provider_setup;
use crate::secrets::Account;
use crate::settings::ProviderSettings;
use nodecraft_providers::{CancelSignal, Clock, Completed, ErrorKind, Provider, RunFailure, RunLimits, RunUpdate};
use std::{
    future::poll_fn,
    sync::{Arc, Mutex, PoisonError},
    task::{Poll, Waker},
};

/// Whether the adapter built for `slot` with `settings` has a key of `account`. A plugin's isn't known
/// here ([`crate::plugin_providers::PluginProvider::key_account`]).
pub fn uses_account(slot: &str, settings: &ProviderSettings, account: &str) -> bool {
    let server = match provider_setup::comfy_slot_server(slot) {
        Some(name) => settings.comfy_server(name),
        None if slot == "comfyui" => settings.default_comfy(),
        // Its AWS credentials are several entries.
        None if slot == "bedrock" => return account == slot || account.strip_prefix(slot).is_some_and(|rest| rest.starts_with(':')),
        None => {
            return match crate::named_keys::split_slot(slot) {
                Some((adapter, name)) => provider_setup::key_account(adapter).is_some_and(|own| crate::named_keys::account_of(own, name) == account),
                None => provider_setup::key_account(slot).unwrap_or(slot) == account,
            };
        }
    };
    server.is_some_and(|server| {
        let hosted = server.is_cloud() || server.send_comfy_key;
        hosted && account == "comfy-cloud" || Account::server("comfyui", server.url.trim()).is_ok_and(|own| own.as_str() == account)
    })
}

/// Most adapters kept to follow jobs with. A job that is being followed holds its own as well.
const MAX_KEYS: usize = 8;

#[derive(Default)]
enum Now {
    #[default]
    Ready,
    /// The key changed, and the adapter that has the new one is being built.
    Renewing(Vec<Waker>),
    /// It couldn't be built, and why: its key was removed, say.
    Gone(String),
}

struct Inner {
    /// Newest last, never empty.
    adapters: Vec<Made>,
    now: Now,
    /// How often the key changed: an adapter built before the last time is out of date.
    changes: u64,
}

/// See the module docs.
pub struct Keyed(Mutex<Inner>);

impl std::fmt::Debug for Keyed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Keyed").finish_non_exhaustive()
    }
}

impl Keyed {
    pub fn new(adapter: impl Into<Made>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Inner { adapters: vec![adapter.into()], now: Now::Ready, changes: 0 })))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The adapter with the newest key there is.
    pub fn newest(&self) -> Option<Arc<dyn Provider>> {
        self.lock().adapters.last().map(|made| Arc::clone(&made.provider))
    }

    /// The mark of the key that holds now; none while it is being read, and where there is no key.
    pub(crate) fn mark(&self) -> Option<KeyMark> {
        let inner = self.lock();
        inner.adapters.last().filter(|_| matches!(inner.now, Now::Ready)).and_then(|made| made.key)
    }

    /// The mark of the key that `adapter`, one of those here, has.
    pub(crate) fn mark_of(&self, adapter: &Arc<dyn Provider>) -> Option<KeyMark> {
        self.lock().adapters.iter().find(|made| Arc::ptr_eq(&made.provider, adapter)).and_then(|made| made.key)
    }

    /// The newest adapter that can be asked for a request sent with the key `sent_with`, although its reply
    /// was lost: one with that very key, or of a server that knows its jobs whatever the key.
    pub(crate) fn that_sent(&self, sent_with: Option<KeyMark>) -> Option<Arc<dyn Provider>> {
        let same = |made: &&Made| Whose::of(sent_with, made.key) == Whose::Same;
        self.lock().adapters.iter().rev().find(same).map(|made| Arc::clone(&made.provider))
    }

    /// Its key changed: nothing more is sent until [`Self::renewed`] is told the number this returns.
    pub fn replaced(&self) -> u64 {
        let mut inner = self.lock();
        inner.changes = inner.changes.saturating_add(1);
        if !matches!(inner.now, Now::Renewing(_)) {
            inner.now = Now::Renewing(Vec::new());
        }
        inner.changes
    }

    /// The adapter built after change number `change`, or why there is none. One for an earlier change
    /// than the last is out of date already.
    pub fn renewed(&self, change: u64, adapter: Result<impl Into<Made>, String>) {
        let mut inner = self.lock();
        if inner.changes != change {
            return;
        }
        let now = match adapter {
            Ok(adapter) => {
                let mut adapter = adapter.into();
                // The key changed, and nobody here knows from what to what.
                adapter.key = adapter.key.filter(|key| *key != KeyMark::NONE);
                inner.adapters.push(adapter);
                if inner.adapters.len() > MAX_KEYS {
                    inner.adapters.remove(0);
                }
                Now::Ready
            }
            Err(reason) => Now::Gone(reason),
        };
        if let Now::Renewing(waiting) = std::mem::replace(&mut inner.now, now) {
            drop(inner);
            waiting.into_iter().for_each(Waker::wake);
        }
    }

    /// The adapter to send something new with, once it has the key that holds now. `None` when
    /// cancelled meanwhile. `Err` says why there is none.
    pub(crate) async fn to_send(&self, cancel: &dyn CancelSignal) -> Option<Result<Arc<dyn Provider>, String>> {
        let mut cancelled = cancel.cancelled();
        poll_fn(|cx| {
            {
                let mut inner = self.lock();
                match &mut inner.now {
                    Now::Ready => return Poll::Ready(inner.adapters.last().map(|made| Ok(Arc::clone(&made.provider)))),
                    Now::Gone(reason) => return Poll::Ready(Some(Err(reason.clone()))),
                    Now::Renewing(waiting) => {
                        if !waiting.iter().any(|waker| waker.will_wake(cx.waker())) {
                            waiting.push(cx.waker().clone());
                        }
                    }
                }
            }
            cancelled.as_mut().poll(cx).map(|()| None)
        })
        .await
    }

    /// Goes on with a job the provider has, after it `refused` the key it was sent with and asked with:
    /// that key was replaced since. The others there are are asked, the newest first; `refused` is the
    /// answer where none of them knows the job, for then nothing is learned about it. One that was asked to
    /// stop it, and says that it ended, is believed that far: the job counts as cancelled, and may have
    /// been charged all the same.
    pub(crate) async fn follow(
        &self,
        asked: &Arc<dyn Provider>,
        refused: RunFailure,
        cancel: &dyn CancelSignal,
        clock: &dyn Clock,
        limits: RunLimits,
        mut on_update: impl FnMut(RunUpdate),
    ) -> Result<Completed, RunFailure> {
        let Some(handle) = refused.unfinished().filter(|_| refused.error.kind == ErrorKind::Auth).cloned() else { return Err(refused) };
        let _ = self.to_send(cancel).await;
        let others: Vec<_> = self.lock().adapters.iter().rev().map(|made| Arc::clone(&made.provider)).filter(|adapter| !Arc::ptr_eq(adapter, asked)).collect();
        let mut stopped = None;
        for adapter in others {
            // Whether this one said that the job waits or runs: another account may call it failed or
            // stopped, only because it never had it.
            let mut known = false;
            let watch = |update: RunUpdate| {
                known |= matches!(update, RunUpdate::Progress(_));
                on_update(update);
            };
            match nodecraft_providers::resume(adapter.as_ref(), &handle, cancel, clock, limits, watch).await {
                Err(failure) if !known && !failure.is_transient() => {
                    if failure.stopped && failure.error.kind == ErrorKind::Cancelled {
                        stopped.get_or_insert(failure);
                    }
                }
                followed => return followed,
            }
        }
        Err(stopped.unwrap_or(refused))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_key_concerns_only_the_adapters_that_have_it() {
        let mut settings = ProviderSettings::default();
        assert!(uses_account("openai-images", &settings, "openai") && uses_account("replicate", &settings, "replicate"));
        assert!(!uses_account("replicate", &settings, "openai") && !uses_account("comfyui", &settings, "comfy-cloud"));
        for account in ["bedrock", "bedrock:aws-session-token"] {
            assert!(uses_account("bedrock", &settings, account), "{account}");
        }
        assert!(uses_account("mock", &settings, "mock") && !uses_account("mock", &settings, "openai"));
        assert!(!uses_account("bedrock", &settings, "bedrocks"));
        let server = crate::settings::ComfyServer { name: "Studio".into(), url: "http://127.0.0.1:8188".into(), ..Default::default() };
        let own = Account::server("comfyui", &server.url).unwrap();
        settings.comfyui.push(server);
        let slot = provider_setup::comfy_slot("Studio");
        assert!(uses_account(&slot, &settings, own.as_str()) && !uses_account(&slot, &settings, "comfy-cloud"));
        settings.comfyui[0].send_comfy_key = true;
        assert!(uses_account(&slot, &settings, "comfy-cloud"));
        assert!(!uses_account(&provider_setup::comfy_slot("Gone"), &settings, own.as_str()));
    }
}
