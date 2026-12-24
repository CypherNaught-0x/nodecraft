//! Which results the run that last told how a card fared put on it ([`super::RunHost::made`]). A run
//! that a restart cut off goes on being one run: what its jobs still bring, and what comes back of its
//! finished ones, is told as made by it.
use nodecraft_exec::run::run_of_key;
use nodecraft_types::{CanvasId, GenerationId, NodeId};
use std::collections::BTreeMap;

struct Last {
    /// Its number in this launch, 0 for one of an earlier launch.
    seq: u64,
    /// Its id, as the keys of its jobs have it.
    id: Option<String>,
    results: Vec<GenerationId>,
}

#[derive(Default)]
pub(super) struct Made(BTreeMap<(CanvasId, NodeId), Last>);

/// How a result came to its card without its run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Came {
    /// Its job, followed since a restart, ended: that tells how the card fared.
    Followed,
    /// It had been held or saved.
    Kept,
}

impl Made {
    pub(super) fn of(&self, canvas: CanvasId, node: NodeId) -> Option<(u64, &[GenerationId])> {
        self.0.get(&(canvas, node)).map(|last| (last.seq, last.results.as_slice()))
    }

    /// Run `seq` of this launch told how `card` fared, having put `results` on it since the last time.
    pub(super) fn told(&mut self, card: (CanvasId, NodeId), seq: u64, id: &str, results: Vec<GenerationId>) {
        match self.0.get_mut(&card).filter(|last| last.seq == seq) {
            Some(last) => last.results.extend(results),
            None => drop(self.0.insert(card, Last { seq, id: Some(id.to_owned()), results })),
        }
    }

    /// The job sent under `key` ended by itself, or its result was put on `card` by itself: as `result`,
    /// if it is there. What a later run told isn't replaced by what was kept from before it.
    pub(super) fn came(&mut self, card: (CanvasId, NodeId), key: Option<&str>, how: Came, result: Option<GenerationId>) {
        let id = key.filter(|key| run_of_key(key).is_some()).and_then(|key| key.split(':').nth(1));
        let last = self.0.get_mut(&card);
        match last {
            Some(last) if (id.is_some() && last.id.as_deref() == id) || result.is_some_and(|result| last.results.contains(&result)) => {
                last.results.extend(result)
            }
            Some(_) if how == Came::Kept => {}
            _ => drop(self.0.insert(card, Last { seq: super::resume::RESUMED_RUN, id: id.map(str::to_owned), results: result.into_iter().collect() })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: (CanvasId, NodeId) = (CanvasId::from_bytes([1; 16]), NodeId::from_bytes([2; 16]));

    fn result(n: u8) -> GenerationId {
        GenerationId::from_bytes([n; 16])
    }
    fn id(run: u8) -> String {
        format!("{run:02x}").repeat(16)
    }
    fn key(run: u8, job: u8) -> String {
        format!("nodecraft:{}:{job}", id(run))
    }

    #[test]
    fn a_run_cut_off_by_a_restart_is_still_one_run() {
        let mut made = Made::default();
        let of = |made: &Made| made.of(CARD.0, CARD.1).map(|(seq, results)| (seq, results.to_vec()));
        assert_eq!(of(&made), None);
        made.came(CARD, Some(&key(7, 1)), Came::Kept, Some(result(1)));
        assert_eq!(of(&made), Some((0, vec![result(1)])));
        made.came(CARD, Some(&key(7, 2)), Came::Followed, None);
        assert_eq!(of(&made), Some((0, vec![result(1)])), "another job of it failed");
        made.came(CARD, Some(&key(8, 1)), Came::Followed, None);
        assert_eq!(of(&made), Some((0, vec![])), "and one of another run");
        // What a run of this launch told stands, whatever is kept from before it.
        made.told(CARD, 3, &id(9), vec![result(3)]);
        made.told(CARD, 3, &id(9), vec![result(4)]);
        made.came(CARD, Some(&key(7, 1)), Came::Kept, Some(result(1)));
        assert_eq!(of(&made), Some((3, vec![result(3), result(4)])));
        made.came(CARD, Some(&key(9, 5)), Came::Kept, Some(result(5)));
        assert_eq!(of(&made), Some((3, vec![result(3), result(4), result(5)])), "its own, kept later");
        made.told(CARD, 4, &id(10), Vec::new());
        assert_eq!(of(&made), Some((4, vec![])));
        made.came(CARD, None, Came::Followed, None);
        assert_eq!(of(&made), Some((0, vec![])));
    }
}
