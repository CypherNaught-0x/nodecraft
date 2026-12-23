//! Cards `node.migrate` would change: a plugin card made with another version of its plugin (#173),
//! and a card that holds a choice its model's provider switched off (#1221).
use super::NodeCraftApp;
use crate::app::notices::NoticeKind;
use nodecraft_engine::Session;
use nodecraft_graph::Node;
use nodecraft_types::NodeId;
use serde_json::{Value, json};

/// Why `node` needs an update, when it does.
pub(super) fn outdated(session: &Session, node: &Node) -> Option<String> {
    if nodecraft_nodes::generation::is_generation(&node.kind) {
        return session.generation_catalog().ok()?.retired_value(node).map(|retired| retired.notice.clone());
    }
    let pending = nodecraft_engine::plugin_runtime::is_plugin(&node.kind)
        && session.kinds().get(&node.kind).ok().is_some_and(|kind| matches!(kind.prepare_migration(node), Ok(Some(_))));
    pending.then(|| "This card was made with another version of its plugin.".to_owned())
}

impl NodeCraftApp {
    /// Brings card `id` up to date, one undo step, and says what changed.
    pub(super) fn migrate_card(&mut self, id: NodeId) {
        self.notice = match self.session.dispatch("node.migrate", &json!({"canvas": self.canvas, "node": id})) {
            Ok(result) => {
                let warnings: Vec<&str> = result.get("warnings").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
                let said = if warnings.is_empty() { String::new() } else { format!("{} ", warnings.join(" ")) };
                // What the migration dropped makes it a warning rather than a success.
                let kind = if warnings.is_empty() { NoticeKind::Success } else { NoticeKind::Warning };
                self.notices.notify(kind, format!("Updated the card. {said}Undo to put it back."))
            }
            Err(error) => self.notices.error(error.message),
        };
    }
}
