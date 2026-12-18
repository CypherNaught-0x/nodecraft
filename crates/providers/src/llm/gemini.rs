//! Google's Gemini `generateContent` dialect, as Vertex AI serves it (#1151).
//!
//! Spoken through `rig-core`'s GenerateContent wire over NodeCraft's own [`crate::Http`]
//! ([`RigHttp`]), as the other chat dialects are (docs/decisions/2026-11-06-llm-layer-rig.md):
//! the crate builds the REST request and reads the reply, whole or streamed (`alt=sse`). The URL
//! is ours (the crate builds the Gemini API's, with its key in the query), and so is the
//! credential: a Google Cloud service account's access token, added by the transport as a secret
//! `Authorization: Bearer` header. Neither the token nor the account's key ever reaches the crate.
//!
//! Vertex AI's `v1beta1` REST shape is the Gemini API's (docs/decisions/2026-12-18-vertex-chat.md
//! records what was checked); the few differences are smoothed in [`fix`].
//!
//! Gemini signs its reasoning: a `thoughtSignature` on a text or function-call part must come
//! back on that part in later turns (Gemini 3 refuses a function call without its signature). The
//! reply keeps it as an opaque part right after the part it signs ([`signature_of`]), so the
//! conversation stays in NodeCraft's terms, and it goes back on that part.

use std::collections::HashMap;
use std::sync::Arc;

use rig_core::Model;
use rig_core::completion::{CompletionRequest, CompletionResponse, FinishReason, ToolDefinition};
use rig_core::message::{
    Api, AssistantContent, AssistantMessage, CallId, Document, DocumentData, DocumentMediaType, DocumentSourceKind, Image, ImageMediaType,
    Message as RigMessage, MimeType as _, Opaque, Origin, Text, ToolCall as RigCall, ToolFunction, ToolName, ToolResult, ToolResultContent, UserContent,
};
use rig_core::providers::gemini::GeminiConfig;
use rig_core::providers::gemini::completion::{GenerateContent, PROVIDER_NAME};
use serde_json::{Map, Value, json};

use super::{ChatRequest, ChatResponse, Dialect, LlmClient, MAX_REPLY_BLOCKS, Part, Role, StopReason, base64, rig_chat};
use crate::provider::Usage;
use crate::rig_http::RigHttp;
use crate::{ErrorKind, ProviderError};

/// The API the crate's GenerateContent wire names its turns by.
const API: &str = "gemini.generate_content";

/// The key of an opaque part that holds the signature of the part just before it.
const SIGNATURE: &str = "signature_of_previous_part";

/// Longest model id accepted in the URL path.
const MAX_MODEL_ID: usize = 128;

/// Image types Gemini reads (it reads no GIF); HEIC and HEIF aren't NodeCraft image types.
pub(super) const IMAGE_TYPES: &[&str] = &["image/png", "image/jpeg", "image/webp"];

/// The signature an opaque part carries for the part before it, when it is such a part.
fn signature_of(block: &Value) -> Option<&str> {
    let fields = block.as_object().filter(|f| f.len() == 1)?;
    fields.get(SIGNATURE)?.as_str().filter(|s| !s.is_empty())
}

/// A model id that is one plain path segment, such as `gemini-3.8-flash` or
/// `gemini-2.5-flash-001`. Errors never echo the value.
fn check_model(model: &str) -> Result<(), ProviderError> {
    let ok = !model.is_empty() && model.len() <= MAX_MODEL_ID && model.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._@".contains(&b));
    if ok && !model.starts_with('.') {
        Ok(())
    } else {
        Err(ProviderError::new(ErrorKind::UnsupportedInput, "a Vertex AI model id is letters, digits, '-', '.', '_' and '@', such as gemini-3.8-flash"))
    }
}

fn tool_name(name: &str) -> Result<ToolName, ProviderError> {
    ToolName::new(name).map_err(|_| ProviderError::new(ErrorKind::UnsupportedInput, "a tool call has no name"))
}

/// The request in the crate's terms.
fn request(req: &ChatRequest) -> Result<CompletionRequest, ProviderError> {
    let mut history = Vec::new();
    if let Some(system) = &req.system {
        history.push(RigMessage::System { content: system.clone() });
    }
    let mut names: HashMap<&str, &str> = HashMap::new();
    for m in &req.messages {
        match m.role {
            Role::User => {
                // Tool results first, then the user's parts in order: Gemini takes function
                // responses in a content of their own, which the wire makes of them.
                let mut content = Vec::new();
                for p in &m.parts {
                    if let Part::ToolResult { id, content: text, is_error } = p {
                        content.push(UserContent::ToolResult(ToolResult {
                            call: CallId::from_wire(id.clone()),
                            name: tool_name(names.get(id.as_str()).copied().unwrap_or("tool"))?,
                            content: vec![ToolResultContent::Text(Text::new(text.clone()))],
                            is_error: *is_error,
                        }));
                    }
                }
                for p in &m.parts {
                    content.push(match p {
                        Part::Text(t) => UserContent::text(t.clone()),
                        Part::Image { mime, bytes } => UserContent::Image(Image {
                            data: DocumentSourceKind::Base64(base64(bytes)),
                            media_type: ImageMediaType::from_mime_type(mime),
                            ..Image::default()
                        }),
                        Part::Document { bytes, .. } => UserContent::Document(Document {
                            data: DocumentData::File(DocumentSourceKind::Base64(base64(bytes))),
                            media_type: Some(DocumentMediaType::PDF),
                            additional_params: None,
                        }),
                        _ => continue,
                    });
                }
                if !content.is_empty() {
                    history.push(RigMessage::User { content });
                }
            }
            Role::Assistant => {
                let mut content = Vec::new();
                let mut parts = m.parts.iter().peekable();
                while let Some(p) = parts.next() {
                    let signature = match parts.peek() {
                        Some(Part::Opaque { block, .. }) => signature_of(block).map(str::to_owned),
                        _ => None,
                    };
                    content.push(match p {
                        Part::Text(t) => {
                            let text = AssistantContent::text(t.clone());
                            match signature {
                                // The part as Gemini sent it, so its signature goes back on it.
                                Some(s) => text.with_native(json!({ "text": t, "thoughtSignature": s })),
                                None => text,
                            }
                        }
                        Part::ToolUse { id, name, input } => {
                            names.insert(id, name);
                            // Gemini's own calls always carry an object; arguments from another
                            // server that weren't one go as `{}`.
                            let input = if input.is_object() { input.clone() } else { json!({}) };
                            let call = RigCall::new(CallId::from_wire(id.clone()), ToolFunction::new(tool_name(name)?, input.clone()));
                            let call = AssistantContent::ToolCall(call);
                            match signature {
                                // The wire spells the call's id into this item, or leaves it out
                                // for a model that takes no ids.
                                Some(s) => call.with_native(json!({ "functionCall": { "name": name, "args": input, "id": id }, "thoughtSignature": s })),
                                None => call,
                            }
                        }
                        // A signature went with the part before it; one with no part is dropped.
                        Part::Opaque { block, .. } if signature_of(block).is_some() => continue,
                        // Thoughts and other parts go back exactly as Gemini sent them.
                        Part::Opaque { block, .. } => AssistantContent::Opaque(Opaque { item: block.clone(), replay: true }),
                        _ => continue,
                    });
                }
                if !content.is_empty() {
                    // Named as this wire's own turn, so the crate keeps the parts as they came:
                    // it rebuilds every part of another model's turn.
                    let mut turn = AssistantMessage::new(content);
                    turn.origin = Some(Origin::new(Api::from_static(API), PROVIDER_NAME, req.model.as_str()));
                    history.push(RigMessage::Assistant(turn));
                }
            }
        }
    }
    let mut out = CompletionRequest::new("");
    out.chat_history = history.into_iter().map(Arc::new).collect();
    out.max_tokens = req.max_tokens.map(u64::from);
    out.temperature = rig_chat::temperature(req.temperature);
    // Gemini has no strict mode: the schema goes as `parametersJsonSchema` either way.
    out.tools = req
        .tools
        .iter()
        .map(|t| Ok(Arc::new(ToolDefinition::new(tool_name(&t.name)?, t.description.clone(), t.input_schema.clone()))))
        .collect::<Result<_, ProviderError>>()?;
    out.accept_unknown_finish_reasons = true;
    Ok(out)
}

/// The request in the shape Vertex AI documents, where the wire writes it for the Gemini API:
/// - fields the wire spells as `null` (`safetySettings`, `toolConfig`, an unset
///   `generationConfig` or `systemInstruction`, a tool's `codeExecution`) are left out;
/// - the system instruction names no role (Vertex AI ignores it there);
/// - parts say `"thought": false` nowhere: it is the default;
/// - in a turn whose calls Gemini signed, the calls after the signed one go back unsigned, as
///   they came (Gemini signs only the first of parallel calls; the wire gives every unsigned call
///   of a Gemini 3 turn Google's placeholder, which only a turn from another model needs).
fn fix(body: &mut Value) {
    let Some(body) = body.as_object_mut() else { return };
    body.retain(|_, v| !v.is_null());
    if let Some(system) = body.get_mut("systemInstruction").and_then(Value::as_object_mut) {
        system.remove("role");
    }
    for tool in body.get_mut("tools").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
        tool.retain(|_, v| !v.is_null());
    }
    let unmark = |content: &mut Value| {
        for part in content.get_mut("parts").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
            if part.get("thought") == Some(&Value::Bool(false)) {
                part.remove("thought");
            }
        }
    };
    if let Some(system) = body.get_mut("systemInstruction") {
        unmark(system);
    }
    body.get_mut("contents").and_then(Value::as_array_mut).into_iter().flatten().for_each(unmark);
    for content in body.get_mut("contents").and_then(Value::as_array_mut).into_iter().flatten() {
        let Some(parts) = content.get_mut("parts").and_then(Value::as_array_mut) else { continue };
        if !parts.iter().any(|p| call_signature(p).is_some_and(|s| s != PLACEHOLDER_SIGNATURE)) {
            continue;
        }
        for part in parts.iter_mut() {
            if call_signature(part) == Some(PLACEHOLDER_SIGNATURE)
                && let Some(part) = part.as_object_mut()
            {
                part.remove("thoughtSignature");
            }
        }
    }
}

/// The signature of a function-call part.
fn call_signature(part: &Value) -> Option<&str> {
    part.get("functionCall")?;
    part.get("thoughtSignature").and_then(Value::as_str)
}

/// What the wire sends as the signature of a call Gemini didn't sign, which Gemini 3 accepts.
const PLACEHOLDER_SIGNATURE: &str = "skip_thought_signature_validator";

/// Checks a streamed reply's events before the wire reads them: the request never asks for more
/// than one candidate, and the wire keeps one entry per candidate index it sees (found by a linear
/// search), so an event with another candidate, or with an index other than 0, is refused.
fn guard() -> crate::rig_http::events::Guard {
    Box::new(|data| {
        let Ok(event) = serde_json::from_str::<Value>(data) else { return Ok(None) };
        let Some(candidates) = event.get("candidates") else { return Ok(None) };
        let Some(candidates) = candidates.as_array() else { return Err(malformed("the reply's candidates aren't a list")) };
        let only = match candidates.as_slice() {
            [] => true,
            [candidate] => candidate.get("index").is_none_or(|index| index.as_u64() == Some(0)),
            _ => false,
        };
        if only { Ok(None) } else { Err(malformed("the reply has more than the one candidate asked for")) }
    })
}

fn malformed(what: &str) -> ProviderError {
    ProviderError::new(ErrorKind::Malformed, what.to_owned())
}

/// The provider item a block was decoded from: the part as Gemini sent it.
fn item(block: &AssistantContent) -> Option<&Value> {
    block.native_item()
}

/// The non-empty `thoughtSignature` of a part.
fn signature(part: Option<&Value>) -> Option<&str> {
    part.and_then(|p| p.get("thoughtSignature")).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// A signature as the opaque part that follows the part it signs.
fn signature_part(signature: &str) -> Part {
    let mut block = Map::new();
    block.insert(SIGNATURE.into(), Value::String(signature.to_owned()));
    Part::Opaque { dialect: Dialect::Gemini, block: Value::Object(block) }
}

/// The crate's reply as ours, part by part as Gemini sent them: text and function calls are
/// understood (each followed by its signature, when it has one); thoughts and anything else are
/// kept as they came, to go back unchanged.
fn reply(response: &CompletionResponse) -> Result<ChatResponse, ProviderError> {
    let stop = match response.finish_reason() {
        None | Some(FinishReason::Stop) => StopReason::EndTurn,
        Some(FinishReason::Length) => StopReason::MaxTokens,
        Some(FinishReason::ToolCalls) => StopReason::ToolUse,
        Some(FinishReason::ContentFilter) => {
            return Err(ProviderError::new(ErrorKind::BlockedContent, "Google withheld the reply under its safety settings"));
        }
        Some(FinishReason::Other(other)) => match other.as_str() {
            "RECITATION" => return Err(ProviderError::new(ErrorKind::BlockedContent, "Google withheld the reply as a recitation of its training data")),
            "MALFORMED_FUNCTION_CALL" | "UNEXPECTED_TOOL_CALL" => return Err(malformed("Gemini wrote a tool call it couldn't finish")),
            _ => StopReason::Other(other),
        },
        Some(other) => StopReason::Other(format!("{other:?}")),
    };
    if response.choice.len() > MAX_REPLY_BLOCKS {
        return Err(malformed("the reply has too many parts"));
    }
    let mut parts = Vec::new();
    for block in &response.choice {
        match block {
            AssistantContent::Text(t) => {
                let signed = signature(item(block));
                if t.text.trim().is_empty() {
                    // An empty (or blank) signed part keeps its signature, as it came: a blank
                    // text part is dropped from a later turn, which would move its signature
                    // onto whatever part came before it.
                    parts.extend(item(block).filter(|_| signed.is_some()).map(|p| Part::Opaque { dialect: Dialect::Gemini, block: p.clone() }));
                    continue;
                }
                parts.push(Part::Text(t.text.clone()));
                parts.extend(signed.map(signature_part));
            }
            AssistantContent::ToolCall(call) => {
                // Arguments that weren't a JSON object stay text, which fails any object schema.
                let input = match &call.function.invalid_arguments {
                    Some(text) => Value::String(text.clone()),
                    None => call.function.arguments_value(),
                };
                parts.push(Part::ToolUse { id: call.id.wire().into_owned(), name: call.function.name.as_str().to_owned(), input });
                parts.extend(signature(item(block)).map(signature_part));
            }
            AssistantContent::Opaque(o) if !o.replay => {}
            AssistantContent::Opaque(o) => parts.push(Part::Opaque { dialect: Dialect::Gemini, block: o.item.clone() }),
            // Thoughts (and an image, which no text model here writes) go back as Gemini sent them.
            other => parts.extend(item(other).map(|p| Part::Opaque { dialect: Dialect::Gemini, block: p.clone() })),
        }
    }
    // Rig counts the prompt with the tool-use prompt as input, and the reply with its thoughts
    // as output: what Google bills at each rate.
    let usage =
        Usage { input_tokens: response.usage.input_tokens, output_tokens: response.usage.output_tokens, cost: None, billable_units: None, execution_ms: None };
    Ok(ChatResponse::new(parts, stop, usage))
}

/// How this dialect reads its errors.
const RULES: rig_chat::Rules = rig_chat::Rules {
    status: |status, _, body| error(status, body),
    event: event_error,
    unended: "generateContent reply without a finish reason",
    wire: Some(blocked),
};

fn event_error(err: &Value) -> ProviderError {
    error_from(err, None)
}

/// A prompt Google blocked: the crate's wire raises it from the 200 reply's `promptFeedback`,
/// with the block reason as its code.
fn blocked(error: &rig_core::ProviderError) -> Option<ProviderError> {
    let response = error.provider_response()?;
    let body = response.body.as_str();
    if response.status.is_some_and(|s| !s.is_success()) {
        return None;
    }
    // Only the wire's own blocked-prompt error: other coded errors keep their usual mapping.
    let rest = body.strip_prefix("Gemini blocked the prompt")?;
    // The wire states the reason as the error's code, and in its message.
    let stated = rest.split("block_reason=").nth(1).map(|r| r.split([',', ' ']).next().unwrap_or(r));
    let reason = response.code.as_deref().or(stated)?;
    let reason: String = reason.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(64).collect();
    Some(ProviderError::new(ErrorKind::BlockedContent, format!("Google blocked the prompt ({reason})")))
}

impl LlmClient {
    /// Sends `req` to Gemini on Vertex AI, streamed when `on_text` takes the pieces, through the
    /// runner's delivery scope when there is one.
    pub(super) async fn gemini_chat(
        &self,
        req: &ChatRequest,
        on_text: Option<&mut (dyn FnMut(&str) + Send)>,
        context: Option<&crate::SubmitContext>,
    ) -> Result<ChatResponse, ProviderError> {
        let req = self.validated(req)?;
        check_model(&req.model)?;
        if self.endpoint.key.is_some() {
            // Vertex AI express-mode keys aren't supported (docs/decisions/2026-12-18-vertex-chat.md).
            return Err(ProviderError::new(ErrorKind::Auth, "Vertex AI chat signs in with a Google Cloud service account, not an API key"));
        }
        let tokens = self.tokens.as_ref().ok_or_else(|| ProviderError::new(ErrorKind::Auth, "Vertex AI chat needs a Google Cloud service account"))?;
        let streamed = on_text.is_some();
        let (cap, timeout) = self.limits(&req, streamed);
        let request = request(&req)?;
        let verb = if streamed { "streamGenerateContent?alt=sse" } else { "generateContent" };
        // The token exchange is free and sends nothing billable; a refused one ends here.
        let bearer = tokens.bearer().await?;
        // Our own URL: the crate's is the Gemini API's, with its key in the query.
        let transport = RigHttp::new(Arc::clone(&self.http), timeout, cap)
            .with_delivery(context.map(crate::SubmitContext::link))
            .with_url(self.endpoint.url(&format!("{}:{verb}", req.model)))
            .with_fix(Box::new(fix))
            .with_guard(guard)
            .with_secret("Authorization", format!("Bearer {bearer}"));
        // The token goes with the transport, never through the crate.
        let wire = GenerateContent::new(GeminiConfig::new(String::new()).with_base_url(self.endpoint.base_url.as_str()), req.model.as_str());
        // No idle timeout of the crate's: the stream's own timeout and size cap bound it.
        let model = Model::new(wire, transport.clone()).with_idle_timeout(None);
        let sent = rig_chat::send(model, &transport, request, on_text, &RULES).await;
        let response = sent.map_err(|mut e| {
            if matches!(transport.exchange(), crate::rig_http::Exchange::Answered { status: 401, .. }) {
                // A refused token is not used again.
                tokens.forget();
            }
            // Google doesn't echo the token; should anything, it never leaves here.
            if e.message.contains(bearer.as_str()) {
                e.message = e.message.replace(bearer.as_str(), "…");
            }
            e
        })?;
        reply(&response)
    }
}

/// Google's error envelope: a status name such as `RESOURCE_EXHAUSTED` decides, the HTTP status
/// otherwise.
fn error_from(err: &Value, status: Option<u16>) -> ProviderError {
    let message = crate::error::excerpt(err.get("message").and_then(Value::as_str).unwrap_or("request failed").as_bytes());
    let kind = match err.get("status").and_then(Value::as_str).unwrap_or_default() {
        "INVALID_ARGUMENT" | "FAILED_PRECONDITION" | "OUT_OF_RANGE" => ErrorKind::UnsupportedInput,
        "UNAUTHENTICATED" | "PERMISSION_DENIED" => ErrorKind::Auth,
        "NOT_FOUND" => ErrorKind::NotFound,
        "RESOURCE_EXHAUSTED" => ErrorKind::RateLimited,
        "UNAVAILABLE" => ErrorKind::Busy,
        "DEADLINE_EXCEEDED" => ErrorKind::Timeout,
        "INTERNAL" | "UNKNOWN" => ErrorKind::Server,
        _ => match status {
            Some(s) => ProviderError::from_status(s, b"").kind,
            None => ErrorKind::Server,
        },
    };
    // Gemini names a prompt past the context window only in its message.
    let lower = message.to_ascii_lowercase();
    if kind == ErrorKind::UnsupportedInput && lower.contains("token count") && lower.contains("exceeds") {
        return ProviderError::context_limit(&message);
    }
    ProviderError::new(kind, message)
}

/// An error reply: `{"error": …}`, or a list of them (as `streamGenerateContent` answers without
/// `alt=sse`).
pub(super) fn error(status: u16, body: &[u8]) -> ProviderError {
    let envelope = serde_json::from_slice::<Value>(body).ok().and_then(|v| match v {
        Value::Array(items) => items.into_iter().next(),
        v => Some(v),
    });
    match envelope.and_then(|v| v.get("error").cloned()) {
        Some(err) => error_from(&err, Some(status)),
        None => ProviderError::from_status(status, body),
    }
}

#[cfg(test)]
mod tests;
