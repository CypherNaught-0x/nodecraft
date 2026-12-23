//! What a card says about its result, in words.
use nodecraft_graph::Node;
use nodecraft_nodes::{Category, NodeDescriptor};

/// What a card that makes a result says while it has none, and once it has one. It may have run
/// all the same, and failed or been stopped: the status under the card says so.
pub const NO_RESULT: &str = "No result yet";
pub const HAS_RESULT: &str = "Has a result";

/// Whether a card that makes something has made it; `None` for a source, a note and the like.
pub(super) fn state(node: &Node, descriptor: Option<&NodeDescriptor>) -> Option<&'static str> {
    let makes = node.kind == nodecraft_nodes::technique::ID || descriptor.is_some_and(|d| matches!(d.category, Category::Generation | Category::Action));
    makes.then_some(if node.active.is_some() { HAS_RESULT } else { NO_RESULT })
}
