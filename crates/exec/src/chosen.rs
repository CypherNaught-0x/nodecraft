//! A result a person chose on a card that recomputes by itself (#1285): an older one, made from
//! something else than what the card reads. Such a card would otherwise go back to its own result at
//! once, so the card remembers which result was chosen and what it read then ([`CHOSEN_CONFIG`]).
//!
//! While that result is the active one and the card still reads the same, the card counts as up to date
//! ([`crate::staleness`]): it isn't marked, recomputed, or run again for the cards after it, which read
//! the chosen result as they read any other. Once it reads something else the entry means nothing. It is
//! no part of the input hash, and a value nobody can read counts as none. A result that the cards after it
//! couldn't use ([`usable`]) isn't kept either: a run would have to make it again.
//!
//! A run ends the choice on a card that it names alone or starts from (`run_cmds::reuse` in the engine).

use nodecraft_graph::{Generation, Node};
use nodecraft_nodes::{Category, Registry, technique};
use nodecraft_types::{Blake3, GenerationId, Value};

/// The node `config` key of the choice: the text `<result> <input hash of the card when it was chosen>`.
pub const CHOSEN_CONFIG: &str = "nodecraft.chosen";

/// What [`CHOSEN_CONFIG`] holds once `result` was chosen on a card that reads what `now` stands for.
pub fn entry(result: GenerationId, now: Blake3) -> Value {
    Value::Text(format!("{result} {now}"))
}

/// Forgets the choice on `node`; whether there was one.
pub fn clear(node: &mut Node) -> bool {
    node.config.remove(CHOSEN_CONFIG).is_some()
}

/// Whether the cards after `node` can read `made` from it, as a plan sees it: it lacks nothing, and has as
/// many outputs as the card.
pub fn usable(node: &Node, made: &Generation) -> bool {
    made.outputs.len() == node.outputs.len() && !made.is_partial()
}

/// Whether `node` is made again without a model: an action, or a Technique whose result says that it called
/// none.
pub(crate) fn free(kinds: &Registry, node: &Node) -> bool {
    if node.kind == technique::ID {
        let shown = node.history.iter().find(|made| Some(made.id) == node.active);
        return shown.and_then(|made| made.job_keys.as_ref()).is_some_and(Vec::is_empty);
    }
    kinds.get(&node.kind).is_ok_and(|kind| kind.descriptor().category == Category::Action)
}

/// The input hash under which the active result of `node` was chosen, if it was. A card that calls a
/// model never recomputes by itself, so there it means nothing.
pub fn under(kinds: &Registry, node: &Node) -> Option<Blake3> {
    let Value::Text(text) = node.config.get(CHOSEN_CONFIG)? else { return None };
    let (result, hash) = text.split_once(' ')?;
    let result: GenerationId = result.parse().ok()?;
    let hash = hash.parse().ok()?;
    let shown = node.active == Some(result) && node.history.iter().any(|made| made.id == result && usable(node, made));
    let local = || node.kind == technique::ID || kinds.get(&node.kind).is_ok_and(|kind| kind.descriptor().category == Category::Action);
    (shown && local()).then_some(hash)
}

/// Whether `node`, which reads what `now` stands for, keeps showing the result chosen on it.
pub fn holds(kinds: &Registry, node: &Node, now: Blake3) -> bool {
    under(kinds, node) == Some(now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_graph::Generation;
    use nodecraft_types::NodeId;

    #[test]
    fn only_a_readable_choice_of_the_active_result_counts() {
        let kinds = Registry::builtins().unwrap();
        let (chosen, other) = (GenerationId::from_bytes([1; 16]), GenerationId::from_bytes([2; 16]));
        let (now, later) = (Blake3::from_bytes([3; 32]), Blake3::from_bytes([4; 32]));
        let mut node = Node::new(NodeId::from_bytes([9; 16]), "image.blur");
        node.history = vec![Generation::new(chosen, Vec::new()), Generation::new(other, Vec::new())];
        node.active = Some(chosen);
        assert!(!holds(&kinds, &node, now));
        node.config.insert(CHOSEN_CONFIG.into(), entry(chosen, now));
        assert!(holds(&kinds, &node, now));
        assert!(!holds(&kinds, &node, later), "it reads something else");
        node.active = Some(other);
        assert!(!holds(&kinds, &node, now), "another result is shown");
        node.active = Some(chosen);
        node.kind = "generation.image".into();
        assert!(!holds(&kinds, &node, now), "a model card has no choice to keep");
        node.kind = "image.blur".into();
        let good = format!("{chosen} {now}");
        let bad = ["", " ", "a b", "é é", &format!("{chosen}"), &format!("{now} {chosen}"), &format!("{good} more"), &format!(" {good}")]
            .map(|text| Value::Text(text.into()));
        for value in bad.into_iter().chain([Value::Bool(true), Value::List(vec![entry(chosen, now)])]) {
            node.config.insert(CHOSEN_CONFIG.into(), value.clone());
            assert!(!holds(&kinds, &node, now), "{value:?}");
        }
        node.config.insert(CHOSEN_CONFIG.into(), entry(chosen, now));
        node.history[0].incomplete = Some(nodecraft_graph::Incomplete { missing: Vec::new() });
        assert!(!holds(&kinds, &node, now), "a result that lacks an item");
        node.history[0].incomplete = None;
        node.history[0].outputs.push(Value::Bool(true));
        assert!(!holds(&kinds, &node, now), "a result with other outputs than the card");
        node.history[0].outputs.clear();
        assert!(holds(&kinds, &node, now));
        node.history.remove(0);
        assert!(!holds(&kinds, &node, now), "a result that isn't there");
        assert!(clear(&mut node) && !clear(&mut node));
    }

    #[test]
    fn a_technique_is_made_again_for_nothing_only_when_it_says_so() {
        let kinds = Registry::builtins().unwrap();
        let mut node = Node::new(NodeId::from_bytes([9; 16]), technique::ID);
        assert!(!free(&kinds, &node), "nothing says what it runs");
        let made = GenerationId::from_bytes([1; 16]);
        node.history = vec![Generation::new(made, Vec::new())];
        node.active = Some(made);
        for (keys, is) in [(None, false), (Some(vec!["key".to_owned()]), false), (Some(Vec::new()), true)] {
            node.history[0].job_keys = keys;
            assert_eq!(free(&kinds, &node), is);
        }
        for (kind, is) in [("image.blur", true), ("generation.image", false), ("structure.batch", false), ("not.there", false)] {
            node.kind = kind.into();
            assert_eq!(free(&kinds, &node), is, "{kind}");
        }
    }
}
