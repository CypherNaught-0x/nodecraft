//! Random seeds (#162): a seed parameter whose effective setting is `random_seed` is drawn when
//! its step's jobs are handed out, after catalog admission has matched the job to the source's
//! submission. The draw is a pure function of the run, the node, the job's place in its step and
//! the parameter, so a retried job sends the same seed whatever order steps ran in, and the
//! result records exactly what was sent.
//!
//! A ComfyUI workflow card says itself how each of its seeds changes from run to run
//! ([`draw_card`]): drawn the same way, or counted on from the last one it sent ([`SeedCounts`]).
use nodecraft_graph::{Canvas, Node};
use nodecraft_nodes::JobSpec;
use nodecraft_nodes::comfy_workflow::{self, Counted, RunSeed, SeedMode, SentSeed};
use nodecraft_types::{CanvasId, Error, NodeId, ParamValues, Unsigned, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::admission::{Usage, Witness, measure};

/// Adds the drawn seeds to `job`, job `index` of `node`'s step, charging them to the step.
pub(super) fn draw(witness: &Witness, usage: &mut Usage, run: &[u8; 16], node: NodeId, index: usize, job: &mut JobSpec) -> Result<(), Error> {
    let seeds = witness.seeds(node, job)?;
    if seeds.is_empty() {
        return Ok(());
    }
    let index = job_index(index)?;
    let drawn: ParamValues = seeds.iter().map(|(name, max)| (name.clone(), Value::Unsigned(seed(run, node, index, name, *max)))).collect();
    let JobSpec::Generate { params, .. } = job else { return Ok(()) };
    if drawn.keys().any(|name| params.contains_key(name)) {
        return Err(Error::new(nodecraft_types::ErrorKind::InvalidInput, "a drawn seed is already set"));
    }
    usage.reserve(node, measure::params(&drawn)?)?;
    params.extend(drawn);
    Ok(())
}

/// Most counting seeds a [`SeedCounts`] remembers; past it, the first is forgotten and goes on
/// from its card's results again.
const MAX_COUNTS: usize = 4096;

/// The last number each counting seed (Add 1, Subtract 1) sent. A host shares one among its runs,
/// so runs of the same card that overlap don't send the same number twice, and a card inside a
/// technique, whose own results aren't kept, counts on too.
#[derive(Clone, Default)]
pub struct SeedCounts(Arc<Mutex<BTreeMap<SeedKey, Counted>>>);

/// The canvas, the node and the seed parameter.
type SeedKey = (CanvasId, NodeId, String);

impl SeedCounts {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<SeedKey, Counted>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes up the counting seeds of `nodes`, as they are to run, from their results on `live`,
    /// the document's canvas: a run's own copy has only the active one. A number sent after them
    /// stands.
    pub(crate) fn take_up<'a>(&self, canvas: CanvasId, nodes: impl Iterator<Item = &'a Node>, live: &Canvas) {
        for node in nodes {
            // A card that can't be read fails its own step, with the reason.
            for seed in comfy_workflow::run_seeds(node).unwrap_or_default().iter().filter(|seed| seed.mode != SeedMode::Randomise) {
                let Some(mut counted) = live.nodes().get(&node.id).and_then(|node| seed.counted(&node.history)) else { continue };
                let key = (canvas, node.id, seed.name.clone());
                let mut counts = self.lock();
                if let Some(known) = counts.get(&key) {
                    // Another starting number, which undo may have brought back with its results.
                    if known.start == seed.start && known.sent.order >= counted.sent.order {
                        continue;
                    }
                    counted.sent.order = counted.sent.order.max(known.sent.order);
                }
                set(&mut counts, key, counted);
            }
        }
    }
}

fn set(counts: &mut BTreeMap<SeedKey, Counted>, key: SeedKey, count: Counted) {
    if counts.len() >= MAX_COUNTS && !counts.contains_key(&key) {
        counts.pop_first();
    }
    counts.insert(key, count);
}

/// Sets the seeds of workflow card `node`, on `canvas`, on each of its step's `jobs`, charging
/// them to the step.
pub(super) fn draw_card(usage: &mut Usage, run: &[u8; 16], counts: &SeedCounts, canvas: CanvasId, node: &Node, jobs: &mut [JobSpec]) -> Result<(), Error> {
    let seeds = comfy_workflow::run_seeds(node)?;
    if seeds.is_empty() {
        return Ok(());
    }
    // Held until the numbers are taken, so a run starting beside this one gets the next.
    let mut counts = counts.lock();
    let key = |seed: &RunSeed| (canvas, node.id, seed.name.clone());
    let known: Vec<Option<Counted>> = seeds.iter().map(|seed| counts.get(&key(seed)).copied()).collect();
    let mut sent = Vec::new();
    for (index, job) in jobs.iter_mut().enumerate() {
        let index = job_index(index)?;
        let used = |(s, known): (&RunSeed, &Option<Counted>)| {
            let sent = match s.mode {
                SeedMode::Randomise => SentSeed { number: s.random(seed(run, node.id, index, &s.name, None).0), order: 0 },
                _ => SentSeed {
                    number: s.stepped(known.filter(|known| known.start == s.start).map(|known| known.sent.number), index),
                    order: known.map_or(0, |known| known.sent.order).saturating_add(index).saturating_add(1),
                },
            };
            (s.clone(), sent)
        };
        let used: Vec<(RunSeed, SentSeed)> = seeds.iter().zip(&known).map(used).collect();
        let before = measure::job(job, None)?;
        comfy_workflow::apply_seeds(job, &used)?;
        usage.reserve(node.id, measure::job(job, None)?.saturating_sub(before))?;
        sent = used;
    }
    for (seed, last) in sent.into_iter().filter(|(seed, _)| seed.mode != SeedMode::Randomise) {
        set(&mut counts, key(&seed), Counted { start: seed.start, sent: last });
    }
    Ok(())
}

fn job_index(index: usize) -> Result<u64, Error> {
    u64::try_from(index).map_err(|_| Error::new(nodecraft_types::ErrorKind::Overflow, "a step has too many jobs to seed"))
}

fn seed(run: &[u8; 16], node: NodeId, index: u64, name: &str, max: Option<Unsigned>) -> Unsigned {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"nodecraft.run.seed");
    hasher.update(run);
    hasher.update(node.as_bytes());
    hasher.update(&index.to_le_bytes());
    hasher.update(name.as_bytes());
    let mut bytes = [0u8; 8];
    if let Some(head) = hasher.finalize().as_bytes().get(..8) {
        bytes.copy_from_slice(head);
    }
    let raw = u64::from_le_bytes(bytes);
    Unsigned(match max {
        Some(Unsigned(max)) => max.checked_add(1).map_or(raw, |span| raw % span),
        None => raw,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seed_is_fixed_by_its_run_node_job_and_name_and_stays_within_its_bound() {
        let node = NodeId::from_bytes([1; 16]);
        let a = seed(&[1; 16], node, 1, "seed", None);
        assert_eq!(a, seed(&[1; 16], node, 1, "seed", None), "a retry draws the same seed");
        for other in [
            seed(&[2; 16], node, 1, "seed", None),
            seed(&[1; 16], NodeId::from_bytes([2; 16]), 1, "seed", None),
            seed(&[1; 16], node, 2, "seed", None),
            seed(&[1; 16], node, 1, "noise", None),
        ] {
            assert_ne!(a, other);
        }
        for id in 0..256 {
            assert!(seed(&[1; 16], node, id, "seed", Some(Unsigned(9))).0 <= 9);
        }
        assert_eq!(seed(&[1; 16], node, 1, "seed", Some(Unsigned(0))), Unsigned(0));
        assert_eq!(seed(&[1; 16], node, 1, "seed", Some(Unsigned(u64::MAX))), a, "the full range needs no reduction");
    }
}
