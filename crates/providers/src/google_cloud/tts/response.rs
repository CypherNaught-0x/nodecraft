//! Cloud Text-to-Speech replies: the MP3 inline on success, Google's error body otherwise.
pub(super) use super::super::refusal::refused;
use super::super::refusal::why;
use super::*;
use crate::{HttpResponse, Output, Usage};
use base64::Engine as _;
use nodecraft_types::BillableUnits;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Synthesized {
    audio_content: String,
}

fn failure(r: &HttpResponse, project: &str, bearer: &str) -> ProviderError {
    let kind = match r.status {
        300..=399 => ErrorKind::Malformed,
        400 | 413 | 415 | 422 => ErrorKind::UnsupportedInput,
        401 | 403 => ErrorKind::Auth,
        404 | 410 => ErrorKind::NotFound,
        408 | 504 => ErrorKind::Timeout,
        429 => ErrorKind::RateLimited,
        503 => ErrorKind::Busy,
        _ => ErrorKind::Server,
    };
    let message = match r.status {
        400 => "Google TTS refused the request".into(),
        401 => "Google Cloud refused the service account's token".into(),
        403 => format!(
            "Google Cloud refused the service account: check that the Cloud Text-to-Speech API is enabled in project {project} (Gemini voices also need the Vertex AI User role)"
        ),
        404 => "Google TTS has no such voice or model".into(),
        429 => "Google Cloud's Text-to-Speech quota is used up for now; try again shortly".into(),
        _ => "the Google TTS request failed".into(),
    };
    let billed = if refused(r) { "" } else { "; it may have been billed" };
    let what = crate::reason::because(&format!("{message} (HTTP {})", r.status), &why(r, bearer));
    let mut error = ProviderError::new(kind, format!("{what}{billed}"));
    error.retry_after_ms = crate::common::retry_after(r);
    error
}

/// The MP3 the request made, with the characters it billed when that's how it's priced.
pub(super) fn parse(r: &HttpResponse, l: Limits, project: &str, bearer: &str, characters: Option<u64>) -> Result<Completed, ProviderError> {
    if r.body.len() > l.response_bytes {
        return Err(malformed("the Google TTS reply exceeds its byte limit; the speech may have been billed"));
    }
    if !r.is_success() {
        return Err(failure(r, project, bearer));
    }
    let reply: Synthesized = serde_json::from_slice(&r.body).map_err(|_| malformed("the Google TTS reply can't be read; the speech may have been billed"))?;
    // Base64 is four characters for every three bytes.
    if reply.audio_content.len() / 4 * 3 > l.output_bytes {
        return Err(malformed("Google TTS audio exceeds the size limit"));
    }
    let bytes =
        base64::engine::general_purpose::STANDARD.decode(reply.audio_content.as_bytes()).map_err(|_| malformed("Google TTS audio isn't valid base64"))?;
    if bytes.is_empty() || nodecraft_media::sniff(&bytes).map(|s| s.mime) != Some(MP3) {
        return Err(malformed("Google TTS reply isn't MP3 audio"));
    }
    let usage = Usage { billable_units: characters.and_then(|n| n.checked_mul(1_000_000)).and_then(BillableUnits::from_millionths), ..Usage::default() };
    Ok(Completed { outputs: vec![Output::Bytes { mime: MP3.into(), bytes: Arc::from(bytes) }], usage, notice: None, cut_short: None })
}
