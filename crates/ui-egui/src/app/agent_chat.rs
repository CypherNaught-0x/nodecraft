//! What the in-canvas agent's own chat model costs (#1264), for the shell that has the agent's sidebar:
//! it sends the requests, and the run host of this window keeps the books.
use super::*;
use nodecraft_engine::run_host::{AgentChat, ChatEnd, agent_chat_has_price};

impl NodeCraftApp {
    /// Why the agent may ask nothing more that costs money: a budget is used up.
    pub fn agent_chat_refusal(&self) -> Option<String> {
        self.runs.as_ref()?.agent_chat_refusal(self.session.document().id())
    }

    /// Writes down what a request of the agent cost, or that it may have cost something.
    pub fn charge_agent_chat(&mut self, chat: &AgentChat, end: ChatEnd<'_>) {
        let Some(runs) = &mut self.runs else { return };
        if let Err(error) = runs.charge_agent_chat(&mut self.session, chat, end) {
            self.notice = self.notices.error(format!("What the agent's model cost isn't in Spending: {}", error.message));
        }
    }

    /// Whether Spending can say what `model` costs the agent.
    pub fn agent_chat_has_price(&self, provider: &str, model: &str) -> bool {
        agent_chat_has_price(&self.session, provider, model)
    }
}
