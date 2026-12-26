//! A result a person chose on a card that recomputes by itself (#1285): an older one, made from
//! something else than what the card reads. Such a card would otherwise go back to its own result at
//! once, so the card remembers which result was chosen and what it read then ([`CHOSEN_CONFIG`]).
//!
//! While that result is the active one and the card still reads the same, the card counts as up to date
//! ([`crate::staleness`]): it isn't marked, recomputed, or run again for the cards after it, which read
//! the chosen result as they read any other. Once it reads something else the entry means nothing. It is
//! no part of the input hash, and a value nobody can read counts as none.

use nodecraft_graph::Node;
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

/// The input hash under which the active result of `node` was chosen, if it was. A card that calls a
/// model never recomputes by itself, so there it means nothing.
pub fn under(kinds: &Registry, node: &Node) -> Option<Blake3> {
    let Value::Text(text) = node.config.get(CHOSEN_CONFIG)? else { return None };
    let (result, hash) = text.split_once(' ')?;
    let result: GenerationId = result.parse().ok()?;
    let hash = hash.parse().ok()?;
    let shown = node.active == Some(result) && node.history.iter().any(|made| made.id == result);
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
        node.history.remove(0);
        assert!(!holds(&kinds, &node, now), "a result that isn't there");
        assert!(clear(&mut node) && !clear(&mut node));
    }
}
