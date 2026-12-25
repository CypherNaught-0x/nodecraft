//! What the in-canvas agent's own chat model costs (#1264). The agent asks its model beside the runs, so
//! none of a run's accounting sees it: the host that sends the request tells what came of it here, and it
//! goes into the same log as everything else that was paid for, as a kind of its own.
use super::*;
use nodecraft_exec::cost::{Basis, UnpricedOutcome, UsageMetadata, agent_chat_model, format_money};

/// A request the agent's host sent to a provider that bills.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentChat {
    /// The provider's adapter id.
    pub provider: String,
    /// As the provider names it.
    pub model: String,
    /// The project that was open when it was sent.
    pub project: ProjectId,
    /// It went to an address the person set, whose word on what was used can't be checked (#960).
    pub custom_endpoint: bool,
}

/// What came of an [`AgentChat`].
#[derive(Clone, Copy, Debug)]
pub enum ChatEnd<'a> {
    Answered(&'a nodecraft_providers::Usage),
    /// `unsent`: it is proven that the provider took nothing.
    Failed {
        kind: nodecraft_providers::ErrorKind,
        unsent: bool,
    },
}

impl ChatEnd<'_> {
    /// Whether nothing was charged: it never got there, or was refused outright. An answer that a filter
    /// withheld was made, and one that didn't come may have been.
    fn cost_nothing(self) -> bool {
        use nodecraft_providers::ErrorKind as E;
        matches!(self, Self::Failed { kind, unsent } if unsent || kind == E::NotFound || kind != E::BlockedContent && crate::run_jobs::refusal(Some(kind)))
    }
}

impl RunHost {
    /// Why nothing more may be asked for money: a cap is used up. What an answer costs is known only once
    /// it is there, so the one that uses a cap up is still paid.
    pub fn agent_chat_refusal(&self, project: ProjectId) -> Option<String> {
        self.hear();
        let caps = lock(&self.budget.budgets).clone();
        let spent = self.spent(Some(project));
        let used = |limit: &nodecraft_types::Money, already: &BTreeMap<nodecraft_types::Currency, nodecraft_types::Money>| {
            already.get(&limit.currency).map_or(0, |spent| spent.micros) >= limit.micros
        };
        [
            ("`--max-total`", caps.launch, &spent.session),
            ("session", caps.session, &spent.session),
            ("total", caps.project, &spent.project),
            ("project", caps.this_project, &spent.this_project),
        ]
        .into_iter()
        .find_map(|(name, limit, already)| {
            let limit = limit.filter(|limit| used(limit, already))?;
            Some(format!("The {name} budget of {} is used up, and the agent's model costs money. Raise it in Budgets to go on.", format_money(limit)))
        })
    }

    /// Writes down what `chat` cost: what the provider says, else the tokens it counted at the catalog's
    /// rates, else that nobody knows. A request without an answer may have been charged, unless it was
    /// refused.
    pub fn charge_agent_chat(&mut self, session: &mut Session, chat: &AgentChat, end: ChatEnd<'_>) -> Result<(), Error> {
        if end.cost_nothing() {
            return Ok(());
        }
        let usage = match end {
            ChatEnd::Answered(usage) => Some(usage),
            ChatEnd::Failed { .. } => None,
        };
        let rates = session.resource::<crate::run_cmds::RunCatalog>().and_then(|catalog| rates(catalog.catalog(), chat));
        let cost = usage.and_then(|usage| {
            let reported = usage.cost.filter(|_| !chat.custom_endpoint).map(|cost| (cost, Some(Basis::Reported)));
            reported.or_else(|| {
                let cost = rates?.cost(usage.input_tokens?, usage.output_tokens?).ok()?;
                Some((cost, (!chat.custom_endpoint).then_some(Basis::Measured)))
            })
        });
        self.agent_chats = self.agent_chats.saturating_add(1);
        let key = format!("nodecraft:agent-{}:{}", self.budget.session, self.agent_chats);
        {
            let mut log = lock(&self.budget.log);
            let mut permit = log.reserve_metadata(UsageMetadata {
                at_ms: (self.budget.wall_clock_ms)(),
                session: &self.budget.session,
                project: Some(chat.project),
                // It belongs to no card.
                node: NodeId::from_bytes([0; 16]),
                provider: &chat.provider,
                instance: None,
                model: &agent_chat_model(&chat.model),
                idempotency_key: &key,
            })?;
            let priced = cost.is_some_and(|(cost, basis)| log.finalize_metadata_as(&mut permit, cost, basis).is_ok());
            if !priced {
                log.note_unpriced(&permit, if usage.is_some() { UnpricedOutcome::Finished } else { UnpricedOutcome::Unknown });
            }
        }
        // Saved, and told to the other programs, by the next pump or when the host shuts down.
        lock(&self.journal).changed = true;
        self.share_changed();
        self.refresh_budget(session);
        Ok(())
    }
}

/// The catalog's rates for the model `chat` was sent to.
fn rates<'a>(catalog: &'a nodecraft_catalog::Catalog, chat: &AgentChat) -> Option<&'a nodecraft_catalog::TokenRates> {
    catalog.models().find(|model| model.provider == chat.provider && model.provider_model == chat.model)?.usage.as_ref()
}

/// Whether what `chat` costs can be worked out from the tokens its provider counts.
pub fn agent_chat_has_price(session: &Session, provider: &str, model: &str) -> bool {
    let catalog = session.resource::<crate::run_cmds::RunCatalog>();
    catalog.is_some_and(|catalog| catalog.catalog().models().any(|known| known.provider == provider && known.provider_model == model && known.usage.is_some()))
}
