//! Cohere's native chat API (`POST /v2/chat`, `Authorization: Bearer`), #1152.
//!
//! Spoken through `rig-core`'s Cohere chat wire ([`NativeChat`]) over NodeCraft's own
//! [`crate::Http`] ([`RigHttp`]), as the other dialects are (docs/decisions/2026-11-06-llm-layer-rig.md):
//! the crate builds the request and reads the reply, whole or streamed. The native API, not
//! Cohere's OpenAI Compatibility API, because only it states what a reply is billed for:
//! `usage.billed_units`, which leaves out the tokens Cohere adds itself and doesn't charge
//! (https://docs.cohere.com/reference/chat, read 2026-12-18). Replies settle on it.
//!
//! The conversation is built as for Chat Completions ([`openai::request`]); the native body has
//! the same message and tool call shapes, brought back to the shape Cohere documents ([`fix`]).
//! A tool plan and thinking the model writes are not kept: the API doesn't need them back.
//! Text only for now: images and PDFs are refused before sending ([`super::keyed::check`]).

use std::collections::HashMap;
use std::sync::Arc;

use rig_core::Model;
use rig_core::completion::{CompletionResponse, FinishReason};
use rig_core::message::{AssistantContent, CallId, ToolCall as RigCall};
use rig_core::providers::cohere::{CohereConfig, NativeChat};
use serde_json::Value;

use super::{ChatRequest, ChatResponse, LlmClient, MAX_REPLY_BLOCKS, Part, StopReason, openai, rig_chat};
use crate::provider::Usage;
use crate::rig_http::{Exchange, RigHttp};
use crate::{ErrorKind, ProviderError};

fn malformed(what: &str) -> ProviderError {
    ProviderError::new(ErrorKind::Malformed, what.to_owned())
}

/// The body in the shape Cohere documents for `/v2/chat`, where the shared request differs:
/// - text-only content is one string, as Cohere's examples send it;
/// - tools go without the per-tool `strict` flag Chat Completions takes; Cohere's own
///   `strict_tools` holds every tool to its schema, so it is asked for only when every tool is;
/// - tool arguments that weren't a JSON object go back as they came, not as `{}`.
fn fix(body: &mut Value, raw: &HashMap<String, String>) {
    if let Some(tools) = body.get_mut("tools").and_then(Value::as_array_mut) {
        let mut strict = !tools.is_empty();
        for tool in tools.iter_mut() {
            let removed = tool.get_mut("function").and_then(Value::as_object_mut).and_then(|f| f.remove("strict"));
            strict &= removed == Some(Value::Bool(true));
        }
        if strict && let Some(body) = body.as_object_mut() {
            body.insert("strict_tools".into(), Value::Bool(true));
        }
    }
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else { return };
    for message in messages {
        if let Some(content) = message.get_mut("content")
            && let Some(parts) = content.as_array().filter(|p| !p.is_empty() && p.iter().all(|p| p.get("type").and_then(Value::as_str) == Some("text")))
        {
            let text: Vec<&str> = parts.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).collect();
            *content = Value::String(text.join("\n\n"));
        }
        for call in message.get_mut("tool_calls").and_then(Value::as_array_mut).into_iter().flatten() {
            let id = call.get("id").and_then(Value::as_str).map(str::to_owned);
            if let (Some(text), Some(function)) = (id.and_then(|id| raw.get(&id)), call.get_mut("function").and_then(Value::as_object_mut)) {
                function.insert("arguments".into(), Value::String(text.clone()));
            }
        }
    }
}

/// Checks a streamed reply's events before the wire reads them: a content part or tool call
/// index past the reply's limit is refused (stricter than the wire's own bound).
fn guard() -> crate::rig_http::events::Guard {
    Box::new(|data| {
        let Ok(event) = serde_json::from_str::<Value>(data) else { return Ok(None) };
        if let Some(index) = event.get("index")
            && !index.as_u64().is_some_and(|i| i < MAX_REPLY_BLOCKS as u64)
        {
            return Err(malformed("the reply has too many parts"));
        }
        Ok(None)
    })
}

/// The tokens to settle: `billed_units`, what Cohere charges for, where the reply states them;
/// otherwise the `tokens` the model read and wrote, which include tokens Cohere doesn't bill
/// (an upper bound). A count the reply leaves out stays unknown.
fn usage(usage: Option<&Value>) -> Usage {
    let count = |pointer: &str| usage.and_then(|u| u.pointer(pointer)).and_then(Value::as_u64);
    let tokens = |what: &str| count(&format!("/billed_units/{what}")).or_else(|| count(&format!("/tokens/{what}")));
    Usage { input_tokens: tokens("input_tokens"), output_tokens: tokens("output_tokens"), cost: None, billable_units: None, execution_ms: None }
}

/// The crate's reply as ours: its text, then its tool calls in order.
fn reply(response: &CompletionResponse) -> Result<ChatResponse, ProviderError> {
    // The wire leaves out a call that never names its tool; here such a reply is malformed, as
    // the agent can't answer the call.
    let calls = response.raw.pointer("/message/tool_calls").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    if calls.len() > MAX_REPLY_BLOCKS {
        return Err(malformed("the reply has too many tool calls"));
    }
    if calls.iter().filter(|c| c.is_object()).any(|c| c.pointer("/function/name").and_then(Value::as_str).is_none_or(str::is_empty)) {
        return Err(malformed("a tool call without a name"));
    }
    let stop = match response.finish_reason() {
        None | Some(FinishReason::Stop) => StopReason::EndTurn,
        Some(FinishReason::Length) => StopReason::MaxTokens,
        Some(FinishReason::ToolCalls) => StopReason::ToolUse,
        Some(FinishReason::ContentFilter) => {
            return Err(ProviderError::new(ErrorKind::BlockedContent, "the reply was withheld by the provider's content filter"));
        }
        // `ERROR` and `TIMEOUT` end a reply that failed on Cohere's side.
        Some(FinishReason::Other(other)) if other == "ERROR" => return Err(ProviderError::new(ErrorKind::Server, "Cohere ended the reply with an error")),
        Some(FinishReason::Other(other)) if other == "TIMEOUT" => return Err(ProviderError::new(ErrorKind::Timeout, "Cohere timed out writing the reply")),
        Some(FinishReason::Other(other)) => StopReason::Other(other),
        Some(other) => StopReason::Other(format!("{other:?}")),
    };
    let mut parts = Vec::new();
    let text: String = response.choice.iter().filter_map(|c| if let AssistantContent::Text(t) = c { Some(t.text()) } else { None }).collect();
    if !text.is_empty() {
        parts.push(Part::Text(text));
    }
    let calls: Vec<&RigCall> = response.choice.iter().filter_map(|c| if let AssistantContent::ToolCall(call) = c { Some(call) } else { None }).collect();
    if calls.len() > MAX_REPLY_BLOCKS {
        return Err(malformed("the reply has too many tool calls"));
    }
    for (i, call) in calls.into_iter().enumerate() {
        let name = call.function.name.as_str();
        if name.is_empty() {
            return Err(malformed("a tool call without a name"));
        }
        let id = match &call.id {
            CallId::Provider(id) => id.as_str().to_owned(),
            CallId::Local(_) => format!("call_{i}"),
        };
        // Arguments that weren't a JSON object stay text, which fails any object schema.
        let input = match &call.function.invalid_arguments {
            Some(text) => Value::String(text.clone()),
            None => call.function.arguments_value(),
        };
        parts.push(Part::ToolUse { id, name: name.to_owned(), input });
    }
    Ok(ChatResponse::new(parts, stop, usage(response.raw.get("usage"))))
}

/// How this dialect reads its errors.
const RULES: rig_chat::Rules =
    rig_chat::Rules { status: |status, _, body| error(status, body), event: event_error, unended: "chat reply without a message", wire: None };

fn event_error(err: &Value) -> ProviderError {
    error_from(None, err)
}

impl LlmClient {
    /// Sends `req` to Cohere's native chat API, streamed when `on_text` takes the pieces, through
    /// the runner's delivery scope when there is one.
    pub(super) async fn cohere_chat(
        &self,
        req: &ChatRequest,
        on_text: Option<&mut (dyn FnMut(&str) + Send)>,
        context: Option<&crate::SubmitContext>,
    ) -> Result<ChatResponse, ProviderError> {
        let req = self.validated(req)?;
        let (cap, timeout) = self.limits(&req, on_text.is_some());
        let (request, raw) = openai::request(&req, false, false)?;
        // Our own URL: the crate's path is always `/v2/chat` under its root.
        let mut transport = RigHttp::new(Arc::clone(&self.http), timeout, cap)
            .with_delivery(context.map(crate::SubmitContext::link))
            .with_url(self.endpoint.url("chat"))
            .with_fix(Box::new(move |body| fix(body, &raw)))
            .with_guard(guard);
        if let Some(key) = &self.endpoint.key {
            transport = transport.with_secret("Authorization", format!("Bearer {}", key.expose()));
        }
        // The key goes with the transport, never through the crate.
        let config = CohereConfig::new("").with_base_url(self.endpoint.base_url.as_str());
        // No idle timeout of the crate's: the stream's own timeout and size cap bound it.
        let model = Model::new(NativeChat::new(config, req.model.as_str()), transport.clone()).with_idle_timeout(None);
        let response = rig_chat::send(model, &transport, request, on_text, &RULES).await?;
        let mut reply = reply(&response)?;
        if let Exchange::Answered { headers, .. } = transport.exchange() {
            reply.usage.cost = self.reported_cost(&headers);
        }
        Ok(reply)
    }
}

/// Cohere's error body (`{"id": …, "message": …}`, https://docs.cohere.com/reference/errors) or an
/// error event's: the status decides the kind, and the message is kept, bounded.
fn error_from(status: Option<u16>, err: &Value) -> ProviderError {
    let raw = err.get("message").and_then(Value::as_str).or_else(|| err.as_str()).unwrap_or("request failed");
    let message = crate::error::excerpt(raw.as_bytes());
    let kind = match status {
        // Cohere's "invalid token": the key isn't valid.
        Some(498) => ErrorKind::Auth,
        Some(status) => ProviderError::from_status(status, b"").kind,
        None => ErrorKind::Server,
    };
    if kind == ErrorKind::UnsupportedInput && raw.to_ascii_lowercase().contains("too many tokens") {
        return ProviderError::context_limit(&message);
    }
    ProviderError::new(kind, message)
}

pub(super) fn error(status: u16, body: &[u8]) -> ProviderError {
    match serde_json::from_slice::<Value>(body).ok().filter(|v| v.get("message").is_some_and(Value::is_string)) {
        Some(err) => error_from(Some(status), &err),
        None => ProviderError::from_status(status, body),
    }
}
