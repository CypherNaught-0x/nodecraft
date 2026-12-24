//! What the in-canvas agent's own chat model cost (#1264). It belongs to no card, so it is a kind of its
//! own in the log: its model is written with [`PREFIX`] before it. Logs keep their format that way, and
//! what a card's jobs of the same model usually cost isn't mixed up with a conversation.
use super::*;

/// Before the model of a charge for the agent's chat, as in `agent-chat/claude-opus-5-5`.
const PREFIX: &str = "agent-chat/";

/// How the log names `model` when the agent asked it. One too long for the log is cut short.
pub fn agent_chat_model(model: &str) -> String {
    let mut end = model.len().min(MAX_TEXT - PREFIX.len());
    while !model.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    format!("{PREFIX}{}", model.get(..end).unwrap_or_default())
}

/// The model the agent asked, if that is what the log's `model` stands for.
pub fn agent_chat(model: &str) -> Option<&str> {
    model.strip_prefix(PREFIX)
}

impl Summary {
    /// The rows of the agent's chat added up, in a summary by model.
    pub fn agent_chat(&self) -> SummaryRow {
        let mut sum = SummaryRow::default();
        for (group, row) in &self.rows {
            if matches!(group, Group::Model { model, .. } if agent_chat(model).is_some()) {
                sum.add(row);
            }
        }
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_is_named_as_the_agents_and_read_back() {
        assert_eq!(agent_chat(&agent_chat_model("claude-opus-5-5")), Some("claude-opus-5-5"));
        assert_eq!(agent_chat("claude-opus-5-5"), None);
        let long = agent_chat_model(&"ä".repeat(MAX_TEXT));
        assert!(long.len() <= MAX_TEXT && long.ends_with('ä'));
    }
}
