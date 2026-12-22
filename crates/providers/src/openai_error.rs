//! OpenAI's error replies, `{"error": {"code", "type", "message"}}`: one table for the speech,
//! transcription and image adapters.
use crate::{ErrorKind, HttpResponse, secrets::Secret};
use serde_json::Value;

/// The largest reply read as an error.
const MAX_BODY: usize = 4 * 1024 * 1024;

/// Only parsed, bounded refusals can clear the paid-send evidence. Unknown bodies, redirects,
/// 5xx and transport failures remain uncertain even if they mention one of these error codes.
/// https://developers.openai.com/api/docs/guides/error-codes (checked 2026-10-24).
pub(crate) fn refusal_kind(reply: &HttpResponse) -> Option<ErrorKind> {
    if reply.body.len() > MAX_BODY {
        return None;
    }
    let value: Value = serde_json::from_slice(&reply.body).ok()?;
    let error = value.get("error")?.as_object()?;
    let code = error.get("code").and_then(Value::as_str);
    let kind = error.get("type").and_then(Value::as_str);
    match reply.status {
        401 | 403 if code.is_some_and(|s| !s.is_empty()) || kind.is_some_and(|s| !s.is_empty()) => Some(ErrorKind::Auth),
        400 if kind == Some("invalid_request_error") && !matches!(code, Some("content_policy_violation" | "content_filter" | "moderation_blocked")) => {
            Some(ErrorKind::UnsupportedInput)
        }
        429 => code_kind(code.unwrap_or_default(), kind.unwrap_or_default()).filter(|kind| matches!(kind, ErrorKind::Budget | ErrorKind::RateLimited)),
        _ => None,
    }
}

/// The kind of a documented refusal that made nothing, by its error code and type: the same words
/// over HTTP and in a Realtime `error` event.
pub(crate) fn code_kind(code: &str, kind: &str) -> Option<ErrorKind> {
    match (code, kind) {
        ("content_policy_violation" | "content_filter" | "moderation_blocked", _) => None,
        (
            "insufficient_quota"
            | "credit_balance_exhausted"
            | "organization_spend_limit_exceeded"
            | "project_spend_limit_exceeded"
            | "organization_usage_limit_exceeded",
            _,
        )
        | (_, "insufficient_quota") => Some(ErrorKind::Budget),
        ("rate_limit_exceeded" | "slow_down", _) | (_, "rate_limit_error") => Some(ErrorKind::RateLimited),
        ("invalid_api_key", _) | (_, "authentication_error") => Some(ErrorKind::Auth),
        (_, "invalid_request_error") => Some(ErrorKind::UnsupportedInput),
        _ => None,
    }
}

/// OpenAI's own words about a refused request, safe to show. Empty when it gave none.
pub(crate) fn why(reply: &HttpResponse, key: &Secret) -> String {
    let body = crate::reason::json(&reply.body);
    let message = body.as_ref().and_then(|body| body.get("error")).and_then(|error| crate::reason::text(error, &["message"])).unwrap_or_default();
    crate::reason::said(message, |text| crate::reason::repeats(text, key.expose()))
}
