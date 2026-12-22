//! ModelArk's replies: its `{error: {code, message}}` body, the task receipt and status, and the
//! finished video.
use super::*;
pub(super) use crate::modelark::refused_create;
use crate::modelark::{error, kind};
use serde_json::Value;

fn json(body: &[u8]) -> Result<Value, ProviderError> {
    serde_json::from_slice(body).map_err(|_| malformed("Seedance reply isn't the expected JSON"))
}
/// A reply that fits the limit, with a failing status turned into an error. `about` is
/// the request it answers.
pub(super) fn check(r: &HttpResponse, l: Limits, key: &Secret, about: About) -> Result<(), ProviderError> {
    if r.body.len() > l.response_bytes {
        return Err(malformed("Seedance reply exceeds the size limit"));
    }
    if r.is_success() {
        return Ok(());
    }
    let (code, message) = error(&r.body, key);
    let why = if code.is_empty() { message.clone() } else { crate::reason::because(&code, &message) };
    let text = about.refused("Seedance", r.status, &why).unwrap_or_else(|| {
        let billed = if refused_create(r) { "" } else { "; the task may have been created and billed once it succeeds" };
        format!("Seedance refused the request (HTTP {}, {code}): {message}{billed}", r.status)
    });
    let mut e = ProviderError::new(kind(&code, r.status), text);
    e.retry_after_ms = r
        .header("retry-after")
        .filter(|v| v.len() <= 16)
        .and_then(|v| v.trim().parse::<u64>().ok())
        .and_then(|s| s.checked_mul(1000))
        .filter(|ms| *ms <= 3_600_000);
    Err(e)
}
pub(super) fn created(body: &[u8], key: &Secret) -> Result<String, ProviderError> {
    let id = json(body)?.get("id").and_then(Value::as_str).map(str::to_owned).ok_or_else(|| malformed("Seedance created no task id"))?;
    task_id(&id, key)?;
    Ok(id)
}
pub(super) enum Status {
    Progress(JobProgress),
    /// Succeeded: the link to download and the tokens billed.
    Done {
        url: String,
        tokens: Option<u64>,
    },
}
pub(super) fn status(body: &[u8], id: &str, key: &Secret) -> Result<Status, ProviderError> {
    let task = json(body)?;
    if task.get("id").and_then(Value::as_str) != Some(id) {
        return Err(malformed("Seedance status is for another task"));
    }
    let failed = |kind, message: String| Ok(Status::Progress(JobProgress::Failed(ProviderError::new(kind, message))));
    match task.get("status").and_then(Value::as_str).ok_or_else(|| malformed("Seedance status missing"))? {
        "queued" => Ok(Status::Progress(JobProgress::Queued { position: None })),
        "running" => Ok(Status::Progress(JobProgress::Running { fraction: None, message: Some("Seedance is making the video".into()), partial: None })),
        "succeeded" => {
            let url = task
                .pointer("/content/video_url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| malformed("Seedance finished without a video"))?;
            if url.contains(key.expose()) {
                return Err(malformed("Seedance result link refused"));
            }
            let tokens = task.pointer("/usage/completion_tokens").and_then(Value::as_u64);
            Ok(Status::Done { url: crate::model_file::public_link(url, "Seedance")?, tokens })
        }
        "failed" => {
            let (code, message) = error(body, key);
            let kind = if code.contains("SensitiveContentDetected") { ErrorKind::BlockedContent } else { ErrorKind::JobFailed };
            failed(kind, format!("Seedance couldn't make the video ({code}): {message}; a failed task isn't billed"))
        }
        "cancelled" => failed(ErrorKind::Cancelled, "the Seedance task was cancelled".into()),
        "expired" => failed(ErrorKind::JobFailed, "the Seedance task expired before it finished; it isn't billed".into()),
        _ => Err(malformed("Seedance reported an unknown status")),
    }
}
pub(super) fn video(bytes: Vec<u8>, l: Limits) -> Result<Arc<[u8]>, ProviderError> {
    if bytes.len() > l.output_bytes {
        return Err(malformed("the Seedance video exceeds the download limit"));
    }
    if nodecraft_media::sniff(&bytes).map(|s| s.mime) != Some(MP4) {
        return Err(malformed("the Seedance video isn't an MP4 file"));
    }
    Ok(Arc::from(bytes))
}
