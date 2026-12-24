//! `variations` of `run.quote`, `run.start` and `run.estimate`: at most so many variations (#81) of a
//! card, for going on after a run that made only some of them (#1239). Without it a run makes all the
//! card asks for, and would buy those that were made again. They are new results: one the project has
//! already isn't reused for them (#91). It can only make a run smaller.
use super::{MAX_REQUESTED, ModeParam, RunParams, invalid};
use nodecraft_exec::variations::MAX_VARIATIONS;
use nodecraft_types::Error;

pub(super) fn check(p: &RunParams) -> Result<(), Error> {
    if p.variations.is_empty() {
        return Ok(());
    }
    if !matches!(p.mode, ModeParam::Selected | ModeParam::WithUpstream) {
        return Err(invalid("`variations` is only for a run of named nodes"));
    }
    if p.variations.len() > MAX_REQUESTED || p.variations.values().any(|most| !(1..=MAX_VARIATIONS).contains(most)) {
        return Err(invalid(format!("`variations` takes 1 to {MAX_VARIATIONS} for a node")));
    }
    let named: std::collections::BTreeSet<_> = p.nodes.iter().collect();
    if p.variations.keys().any(|node| !named.contains(node)) {
        return Err(invalid("`variations` names a node that isn't in `nodes`"));
    }
    Ok(())
}

/// What [`bind`] hashes, in bytes.
pub(super) fn binding_bytes(p: &RunParams) -> Option<usize> {
    p.variations.len().checked_mul(24)
}

/// Makes the quote's token one for these numbers alone. The last of what is hashed.
pub(super) fn bind(p: &RunParams, hash: &mut blake3::Hasher) {
    for (node, most) in &p.variations {
        hash.update(node.as_bytes());
        hash.update(&(*most as u64).to_le_bytes());
    }
}
