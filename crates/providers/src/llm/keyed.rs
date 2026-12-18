//! More chat providers that need only an API key (#1152), each spoken in `rig-core`'s own dialect
//! for it, as DeepSeek, Mistral, Groq and xAI are (#1122):
//! - on Chat Completions ([`super::openai`]): Together AI, Moonshot (Kimi), Z.AI (GLM) and MiniMax,
//!   with tools; Perplexity (Sonar), Hyperbolic and Mira as text-only models;
//! - Cohere on its own native chat API ([`super::cohere`]).
//!
//! Every request goes to our own URL (the endpoint's base URL here, not the dialect's), with the
//! key added by the transport, and through the shared body fix and stream guard.

use rig_core::providers::openai::wire::{Dialect as RigDialect, HYPERBOLIC, MINIMAX, MIRA, MOONSHOT, PERPLEXITY, TOGETHER, ZAI};

use super::{ApiKey, ChatRequest, Dialect, Endpoint, Part};
use crate::{ErrorKind, ProviderError};

/// Endpoint ids, which are also the keychain accounts and the catalog's provider ids.
pub(super) const TOGETHER_ID: &str = "together";
pub(super) const MOONSHOT_ID: &str = "moonshot";
pub(super) const ZAI_ID: &str = "zai";
pub(super) const MINIMAX_ID: &str = "minimax";
pub(super) const PERPLEXITY_ID: &str = "perplexity";
pub(super) const HYPERBOLIC_ID: &str = "hyperbolic";
pub(super) const MIRA_ID: &str = "mira";
pub(super) const COHERE_ID: &str = "cohere";

/// `dialect`, sending each earlier assistant turn's kept reasoning back as `reasoning_content`.
const fn keeping_reasoning(dialect: RigDialect) -> RigDialect {
    let mut quirks = dialect.quirks;
    quirks.reasoning_field = Some("reasoning_content");
    dialect.with_quirks(quirks)
}

/// Kimi K3 and K3.1 Pro always think and want "the complete assistant message returned by the
/// API back in `messages` as-is", `reasoning_content` included, in multi-turn conversations and
/// tool calls (https://platform.kimi.ai/docs/guide/use-thinking-models.md, read 2026-12-18).
const MOONSHOT_KEEPING: RigDialect = keeping_reasoning(MOONSHOT);
/// GLM-5.x always thinks; with tools, "thinking blocks should be explicitly preserved and
/// returned with the tool results" (https://docs.z.ai/guides/capabilities/thinking-mode, read
/// 2026-12-18).
const ZAI_KEEPING: RigDialect = keeping_reasoning(ZAI);
/// MiniMax returns its thinking in `reasoning_content` and, for multi-turn function calling,
/// wants the complete message back, `reasoning_content` included
/// (https://platform.minimax.io/docs/api-reference/text-openai-api, read 2026-12-18).
const MINIMAX_KEEPING: RigDialect = keeping_reasoning(MINIMAX);

/// rig's dialect for one of these providers, or `None` for any other endpoint.
pub(super) fn dialect(id: &str) -> Option<RigDialect> {
    Some(match id {
        TOGETHER_ID => TOGETHER,
        MOONSHOT_ID => MOONSHOT_KEEPING,
        ZAI_ID => ZAI_KEEPING,
        MINIMAX_ID => MINIMAX_KEEPING,
        PERPLEXITY_ID => PERPLEXITY,
        HYPERBOLIC_ID => HYPERBOLIC,
        MIRA_ID => MIRA,
        _ => return None,
    })
}

/// Whether the endpoint's replies keep their reasoning, to send back in later turns.
pub(super) fn keeps_reasoning(id: &str) -> bool {
    matches!(id, MOONSHOT_ID | ZAI_ID | MINIMAX_ID)
}

/// The provider's name, when its models are spoken to as text-only: rig's dialects for these
/// take no tools (they would be dropped with a warning), and Mira's flattens every content array
/// to a string, so an image or PDF would be lost without a word.
fn text_only(id: &str) -> Option<&'static str> {
    match id {
        PERPLEXITY_ID => Some("Perplexity"),
        HYPERBOLIC_ID => Some("Hyperbolic"),
        MIRA_ID => Some("Mira"),
        _ => None,
    }
}

/// Refuses, before anything is sent (or billed), what these providers' dialects would drop: tools
/// and tool turns on a text-only provider, and media Cohere's chat isn't checked for here.
pub(super) fn check(id: &str, req: &ChatRequest) -> Result<(), ProviderError> {
    let bad = |m: String| Err(ProviderError::new(ErrorKind::UnsupportedInput, m));
    let parts = || req.messages.iter().flat_map(|m| &m.parts);
    if let Some(name) = text_only(id) {
        if !req.tools.is_empty() || parts().any(|p| matches!(p, Part::ToolUse { .. } | Part::ToolResult { .. })) {
            return bad(format!(
                "{name}'s models here are text-only and can't call tools; remove the tools, or use a provider with tool calling such as Together AI or Mistral"
            ));
        }
        if parts().any(|p| matches!(p, Part::Image { .. } | Part::Document { .. })) {
            return bad(format!("{name}'s models here are text-only; send text, or use a model that reads images or PDFs"));
        }
    }
    if id == COHERE_ID && parts().any(|p| matches!(p, Part::Image { .. } | Part::Document { .. })) {
        return bad("Cohere's chat models here take text only; send text, or use a model that reads images or PDFs".into());
    }
    Ok(())
}

impl Endpoint {
    fn keyed(id: &str, dialect: Dialect, base_url: &str, key: ApiKey) -> Self {
        Self { id: id.into(), dialect, base_url: base_url.into(), key: Some(key) }
    }

    /// Together AI's serverless Chat Completions, in rig's Together dialect (#1152).
    pub fn together(key: ApiKey) -> Self {
        Self::keyed(TOGETHER_ID, Dialect::OpenAi, "https://api.together.xyz/v1", key)
    }

    /// Moonshot's Kimi API (global), in rig's Moonshot dialect, keeping reasoning (#1152).
    pub fn moonshot(key: ApiKey) -> Self {
        Self::keyed(MOONSHOT_ID, Dialect::OpenAi, "https://api.moonshot.ai/v1", key)
    }

    /// Z.AI's general API (GLM), in rig's Z.AI dialect, keeping reasoning (#1152).
    pub fn zai(key: ApiKey) -> Self {
        Self::keyed(ZAI_ID, Dialect::OpenAi, "https://api.z.ai/api/paas/v4", key)
    }

    /// MiniMax's OpenAI-format text API (global), in rig's MiniMax dialect, keeping reasoning
    /// (#1152).
    pub fn minimax(key: ApiKey) -> Self {
        Self::keyed(MINIMAX_ID, Dialect::OpenAi, "https://api.minimax.io/v1", key)
    }

    /// Perplexity's Sonar Chat Completions, in rig's Perplexity dialect: text only (#1152).
    pub fn perplexity(key: ApiKey) -> Self {
        Self::keyed(PERPLEXITY_ID, Dialect::OpenAi, "https://api.perplexity.ai", key)
    }

    /// Hyperbolic's serverless inference, in rig's Hyperbolic dialect: text only (#1152).
    pub fn hyperbolic(key: ApiKey) -> Self {
        Self::keyed(HYPERBOLIC_ID, Dialect::OpenAi, "https://api.hyperbolic.ai/inference/v1", key)
    }

    /// Mira's inference service, in rig's Mira dialect: text only (#1152).
    pub fn mira(key: ApiKey) -> Self {
        Self::keyed(MIRA_ID, Dialect::OpenAi, "https://console.mira.network/inference/v1", key)
    }

    /// Cohere's native chat API (`POST /v2/chat`), on rig's Cohere chat wire (#1152).
    pub fn cohere(key: ApiKey) -> Self {
        Self::keyed(COHERE_ID, Dialect::Cohere, "https://api.cohere.com/v2", key)
    }
}
