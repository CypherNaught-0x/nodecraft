use super::*;
use crate::{HttpResponse, Output, Usage};
use nodecraft_types::{Currency, Money};
use serde::Deserialize;

/// A reply that isn't a success, such as a refused WebSocket handshake.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn refused(reply: &HttpResponse) -> ProviderError {
    let kind = crate::openai_error::refusal_kind(reply).unwrap_or_else(|| ProviderError::from_status(reply.status, b"").kind);
    ProviderError::new(kind, format!("OpenAI refused the connection (HTTP {}); check the key and the account", reply.status))
}

pub(super) fn parse(reply: HttpResponse, model: &str, key: &Secret) -> Result<Completed, ProviderError> {
    let cap = if model == SPEECH { OUTPUT_BYTES } else { TRANSCRIPT_BYTES };
    if reply.body.len() > cap {
        return Err(malformed("OpenAI audio reply exceeds its byte limit; the request may have been billed"));
    }
    if !reply.is_success() {
        let value: serde_json::Value = serde_json::from_slice(&reply.body).unwrap_or_default();
        let code = value.get("error").and_then(|e| e.get("code")).and_then(serde_json::Value::as_str);
        let kind = crate::openai_error::refusal_kind(&reply).unwrap_or_else(|| match (reply.status, code) {
            (401 | 403, _) => ErrorKind::Auth,
            (_, Some("content_policy_violation" | "content_filter")) => ErrorKind::BlockedContent,
            (429, Some("insufficient_quota")) => ErrorKind::Budget,
            _ => ProviderError::from_status(reply.status, b"").kind,
        });
        let message = if crate::openai_error::refusal_kind(&reply).is_some() {
            crate::reason::because(&format!("OpenAI refused the audio request (HTTP {})", reply.status), &crate::openai_error::why(&reply, key))
        } else {
            format!("OpenAI audio refused or failed (HTTP {}); check the model, input and account; it may have been billed", reply.status)
        };
        let mut error = ProviderError::new(kind, message);
        error.retry_after_ms = crate::common::retry_after(&reply);
        return Err(error);
    }
    if model == SPEECH {
        if nodecraft_media::sniff(&reply.body).map(|s| s.mime) != Some("audio/mpeg") {
            return Err(malformed("OpenAI speech did not return MP3 audio"));
        }
        return Ok(Completed {
            outputs: vec![Output::Bytes { mime: "audio/mpeg".into(), bytes: Arc::from(reply.body) }],
            usage: Usage::default(),
            notice: None,
            cut_short: None,
        });
    }
    #[derive(Deserialize)]
    struct Transcript {
        text: String,
        usage: Option<DurationUsage>,
    }
    #[derive(Deserialize)]
    struct DurationUsage {
        #[serde(rename = "type")]
        kind: String,
        seconds: Option<f64>,
    }
    let result: Transcript = serde_json::from_slice(&reply.body).map_err(|_| malformed("OpenAI transcription returned an invalid transcript"))?;
    // Current GPT-Transcribe is $0.0045/minute = 75 micro-USD/second (2026-10-24).
    // Missing/unknown usage stays unknown. A hostile duration never wraps into a small charge.
    let cost = result.usage.filter(|u| u.kind == "duration").and_then(|u| u.seconds).and_then(|seconds| {
        let micros = (seconds * 75.0).ceil();
        (seconds.is_finite() && seconds >= 0.0 && micros.is_finite() && micros >= 0.0 && micros < u64::MAX as f64)
            .then(|| Money::new(Currency::USD, micros as u64))
    });
    Ok(Completed { outputs: vec![Output::Text(result.text)], usage: Usage { cost, ..Usage::default() }, notice: None, cut_short: None })
}
