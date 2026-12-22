//! How many assets are asked for at once. A project may use thousands; asked for all together
//! they would pile up at the relay, which lets go of a peer with too much waiting. So a few are
//! asked for at a time and the rest wait their turn, more at a time while they are small.
use std::collections::BTreeSet;

use nodecraft_types::Blake3;

/// How many are asked for at once to begin with, and after a large one came. This many of the
/// largest sent whole are less than a relay keeps waiting for one peer.
pub(super) const AT_ONCE: usize = 4;
/// The most at once, however small they are.
const MOST_AT_ONCE: usize = 64;
/// An asset up to this size is small.
const SMALL: usize = 256 << 10;
/// How many calls of [`Asks::quiet`] in a row, some two seconds apart, before what is on its way
/// no longer keeps the rest waiting: nobody in the room may have it.
const QUIET: u32 = 10;

pub(super) struct Asks {
    /// Not asked for yet.
    queued: BTreeSet<Blake3>,
    /// Asked for and counted against `at_once`.
    on_way: BTreeSet<Blake3>,
    at_once: usize,
    quiet: u32,
}

impl Default for Asks {
    fn default() -> Self {
        Self { queued: BTreeSet::new(), on_way: BTreeSet::new(), at_once: AT_ONCE, quiet: 0 }
    }
}

impl Asks {
    /// The assets to ask for in turn, in place of those that waited, while the cards still wait
    /// for all of `missing`.
    pub(super) fn queue(&mut self, queued: BTreeSet<Blake3>, missing: &BTreeSet<Blake3>) {
        self.on_way.retain(|hash| missing.contains(hash));
        self.queued = queued;
    }

    /// The next to ask for, if there is room for one more; one that `begun` says is partly here
    /// goes first.
    pub(super) fn next(&mut self, begun: impl Fn(&Blake3) -> bool) -> Option<Blake3> {
        if self.on_way.len() >= self.at_once {
            return None;
        }
        let hash = self.queued.iter().find(|hash| begun(hash)).or_else(|| self.queued.first()).copied()?;
        self.queued.remove(&hash);
        self.on_way.insert(hash);
        Some(hash)
    }

    /// `hash` is asked for again in the turn it had.
    pub(super) fn again(&mut self, hash: Blake3) {
        self.on_way.insert(hash);
    }

    /// `hash` has come, or won't: the next may be asked for.
    pub(super) fn landed(&mut self, hash: &Blake3) {
        self.on_way.remove(hash);
    }

    /// Bytes of an asset that was asked for came: `whole` in one frame, or a part.
    pub(super) fn heard(&mut self, whole: Option<usize>) {
        self.quiet = 0;
        self.at_once = match whole {
            Some(bytes) if bytes <= SMALL => self.at_once.saturating_add(1).min(MOST_AT_ONCE),
            _ => AT_ONCE,
        };
    }

    pub(super) fn waiting(&self) -> usize {
        self.queued.len()
    }

    /// Called every couple of seconds while some wait. Whether nothing has come for so long that
    /// more should be asked for: what is on its way may still come, but holds up nothing.
    pub(super) fn quiet(&mut self) -> bool {
        if self.queued.is_empty() {
            self.quiet = 0;
            return false;
        }
        self.quiet = self.quiet.saturating_add(1);
        if self.quiet < QUIET {
            return false;
        }
        self.quiet = 0;
        self.on_way.clear();
        // Many may be gone from the room for good; this gets past them.
        self.at_once = self.at_once.saturating_mul(2).min(MOST_AT_ONCE);
        true
    }
}
