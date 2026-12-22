//! Lane limits counted across runs.
//!
//! Each run has its own [`Scheduler`](crate::scheduler::Scheduler), but a provider's cap on jobs
//! at once is one number for the whole account. Schedulers built with
//! [`Scheduler::sharing`](crate::scheduler::Scheduler::sharing) count their jobs on every lane
//! that sets a limit here, so two runs together stay within it.
//!
//! Slots are shared fairly: while another run waits for a lane and holds fewer of its slots, a
//! run can't take one more, so a long batch doesn't keep a short run waiting until it ends.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

#[derive(Debug, Default)]
struct Use {
    /// Slots taken, by the scheduler that holds them.
    taken: BTreeMap<u64, usize>,
    /// Schedulers with a job that could start if a slot were free.
    waiting: BTreeSet<u64>,
}

#[derive(Debug, Default)]
struct Counts {
    lanes: BTreeMap<Box<str>, Use>,
    next_share: u64,
    /// Goes up whenever something that could hold a job back has changed.
    version: u64,
    wakers: Vec<Waker>,
}

impl Counts {
    /// Notes a change; the caller wakes the returned tasks once the lock is released.
    #[must_use]
    fn changed(&mut self) -> Vec<Waker> {
        self.version = self.version.wrapping_add(1);
        self.lanes.retain(|_, lane| !lane.taken.is_empty() || !lane.waiting.is_empty());
        std::mem::take(&mut self.wakers)
    }
}

fn wake(wakers: Vec<Waker>) {
    for waker in wakers {
        waker.wake();
    }
}

/// How many jobs run on each limited lane, over every scheduler that shares it.
#[derive(Debug, Clone, Default)]
pub struct SharedLanes(Arc<Mutex<Counts>>);

impl SharedLanes {
    fn lock(&self) -> MutexGuard<'_, Counts> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One scheduler's part in the shared lanes.
    pub(crate) fn join(&self) -> Share {
        let mut counts = self.lock();
        let id = counts.next_share;
        counts.next_share = id.wrapping_add(1);
        Share { lanes: self.clone(), id }
    }
}

#[derive(Debug)]
pub(crate) struct Share {
    lanes: SharedLanes,
    id: u64,
}

impl Share {
    /// Changes so far; pass it to [`Self::changed_since`] to wait for the next one.
    pub(crate) fn version(&self) -> u64 {
        self.lanes.lock().version
    }

    /// A slot on `lane`, unless `limit` are taken or another scheduler's turn comes first.
    pub(crate) fn take(&self, lane: &str, limit: usize) -> Option<Permit> {
        let mut counts = self.lanes.lock();
        let used = counts.lanes.entry(lane.into()).or_default();
        let held = |id: &u64| used.taken.get(id).copied().unwrap_or(0);
        let mine = held(&self.id);
        let total = used.taken.values().fold(0usize, |sum, n| sum.saturating_add(*n));
        if total >= limit || used.waiting.iter().any(|other| *other != self.id && held(other) < mine) {
            return None;
        }
        *used.taken.entry(self.id).or_insert(0) += 1;
        // Others may have been held back only because this one had fewer: let them look again.
        let ahead = used.waiting.contains(&self.id) && used.waiting.len() > 1;
        let wakers = if ahead { counts.changed() } else { Vec::new() };
        drop(counts);
        wake(wakers);
        Some(Permit { lanes: self.lanes.clone(), id: self.id, lane: lane.into() })
    }

    /// Sets the lanes this scheduler is held back on, replacing the last set.
    pub(crate) fn wait_for(&self, waiting: &BTreeSet<Box<str>>) {
        let mut counts = self.lanes.lock();
        let mut gone = false;
        for (lane, used) in &mut counts.lanes {
            if !waiting.contains(lane) {
                gone |= used.waiting.remove(&self.id);
            }
        }
        for lane in waiting {
            counts.lanes.entry(lane.clone()).or_default().waiting.insert(self.id);
        }
        // One scheduler fewer ahead of the others. A new one holds nobody up, so waking for it
        // would only make two waiting schedulers wake each other for ever.
        let wakers = if gone { counts.changed() } else { Vec::new() };
        drop(counts);
        wake(wakers);
    }

    /// Resolves once anything changed after `version`.
    pub(crate) fn changed_since(&self, version: u64) -> Changed {
        Changed { lanes: self.lanes.clone(), version }
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.wait_for(&BTreeSet::new());
    }
}

/// A slot on a lane, free again when dropped.
#[derive(Debug)]
pub(crate) struct Permit {
    lanes: SharedLanes,
    id: u64,
    lane: Box<str>,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut counts = self.lanes.lock();
        if let Some(used) = counts.lanes.get_mut(&self.lane)
            && let Some(taken) = used.taken.get_mut(&self.id)
        {
            *taken = taken.saturating_sub(1);
            if *taken == 0 {
                used.taken.remove(&self.id);
            }
        }
        let wakers = counts.changed();
        drop(counts);
        wake(wakers);
    }
}

/// See [`Share::changed_since`].
#[derive(Debug)]
pub(crate) struct Changed {
    lanes: SharedLanes,
    version: u64,
}

impl Future for Changed {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut counts = self.lanes.lock();
        if counts.version != self.version {
            return Poll::Ready(());
        }
        if !counts.wakers.iter().any(|waker| waker.will_wake(cx.waker())) {
            counts.wakers.push(cx.waker().clone());
        }
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lanes(names: &[&str]) -> BTreeSet<Box<str>> {
        names.iter().map(|name| (*name).into()).collect()
    }

    #[test]
    fn a_limit_holds_over_every_share_and_a_dropped_slot_is_free_again() {
        let shared = SharedLanes::default();
        let (a, b) = (shared.join(), shared.join());
        let first = a.take("p", 2).unwrap();
        let _second = b.take("p", 2).unwrap();
        assert!(a.take("p", 2).is_none() && b.take("p", 2).is_none());
        assert!(a.take("q", 1).is_some(), "lanes are separate");
        let before = b.version();
        drop(first);
        assert_ne!(b.version(), before);
        assert!(b.take("p", 2).is_some());
        assert_eq!(shared.lock().lanes.len(), 1, "a lane nobody uses is forgotten");
    }

    #[test]
    fn the_run_that_holds_fewer_slots_goes_first() {
        let shared = SharedLanes::default();
        let (busy, new) = (shared.join(), shared.join());
        let mut held = vec![busy.take("p", 2).unwrap(), busy.take("p", 2).unwrap()];
        assert!(new.take("p", 2).is_none());
        new.wait_for(&lanes(&["p"]));
        held.pop();
        assert!(busy.take("p", 2).is_none(), "it already holds one, and the other holds none");
        let _slot = new.take("p", 2).unwrap();
        drop(held);
        assert!(busy.take("p", 2).is_some());
    }

    #[test]
    fn a_waiting_run_that_goes_away_holds_nobody_up() {
        let shared = SharedLanes::default();
        let (busy, gone) = (shared.join(), shared.join());
        let _held = busy.take("p", 2).unwrap();
        gone.wait_for(&lanes(&["p"]));
        assert!(busy.take("p", 2).is_none());
        let before = busy.version();
        drop(gone);
        assert_ne!(busy.version(), before, "the other run is woken");
        assert!(busy.take("p", 2).is_some());
    }

    #[test]
    fn a_run_held_back_by_one_with_fewer_slots_is_woken_when_that_one_catches_up() {
        let shared = SharedLanes::default();
        let (long, first, second) = (shared.join(), shared.join(), shared.join());
        let held: Vec<_> = (0..3).map(|_| long.take("p", 4).unwrap()).collect();
        let _own = first.take("p", 4).unwrap();
        first.wait_for(&lanes(&["p"]));
        second.wait_for(&lanes(&["p"]));
        drop(held);
        let before = first.version();
        assert!(first.take("p", 4).is_none(), "the other run has none yet");
        let _slots = [second.take("p", 4).unwrap(), second.take("p", 4).unwrap()];
        assert!(second.take("p", 4).is_none());
        second.wait_for(&lanes(&["p"]));
        assert_ne!(first.version(), before, "a slot is free and it is its turn");
        assert!(first.take("p", 4).is_some());
    }

    #[test]
    fn waiting_again_wakes_nobody() {
        let shared = SharedLanes::default();
        let (a, b) = (shared.join(), shared.join());
        a.wait_for(&lanes(&["p"]));
        let before = a.version();
        b.wait_for(&lanes(&["p"]));
        a.wait_for(&lanes(&["p"]));
        assert_eq!(a.version(), before);
    }
}
