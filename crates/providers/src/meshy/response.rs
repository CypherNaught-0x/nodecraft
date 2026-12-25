//! Meshy's replies: HTTP status errors with a `message`, the `{result}` receipt, task status and
//! the GLB link.
use super::*;
use serde_json::Value;

/// Meshy's own message, safe to show.
fn said(message: Option<&str>, key: &Secret) -> String {
    crate::reason::said(message.unwrap_or_default(), |text| crate::reason::repeats(text, key.expose()))
}
/// Whether a task create was refused before any task existed (#631): a status Meshy documents for
/// a request it doesn't take (bad input, a wrong key, no credits, too many requests or waiting
/// tasks) with its `{"message"}` body. A 5xx or any other body stays possibly billed.
pub(super) fn refused_create(r: &HttpResponse, l: Limits) -> bool {
    matches!(r.status, 400 | 401 | 402 | 403 | 422 | 429)
        && r.body.len() <= l.response_bytes
        && crate::reason::json(&r.body).is_some_and(|body| crate::reason::text(&body, &["message"]).is_some())
}
/// A reply that fits the limit, with a failing status turned into an error. `about` is
/// the request it answers.
pub(super) fn check(r: &HttpResponse, l: Limits, key: &Secret, about: About) -> Result<(), ProviderError> {
    if r.body.len() > l.response_bytes {
        return Err(malformed("Meshy reply exceeds the size limit"));
    }
    if r.is_success() {
        return Ok(());
    }
    let kind = ProviderError::from_status(r.status, b"").kind;
    let body = crate::reason::json(&r.body);
    let why = said(body.as_ref().and_then(|b| crate::reason::text(b, &["message"])), key);
    let message = about.refused("Meshy", r.status, &why).unwrap_or_else(|| {
        let billed = if refused_create(r, l) { "" } else { "; the task may have been created and billed" };
        format!("{}{billed}", crate::reason::because(&format!("Meshy refused the request (HTTP {})", r.status), &why))
    });
    let mut error = ProviderError::new(kind, message);
    error.retry_after_ms = crate::common::retry_after(r);
    Err(error)
}
fn json(body: &[u8]) -> Result<Value, ProviderError> {
    serde_json::from_slice(body).map_err(|_| malformed("Meshy reply isn't the expected JSON"))
}
pub(super) fn created(body: &[u8], key: &Secret) -> Result<String, ProviderError> {
    let id = json(body)?.get("result").and_then(Value::as_str).map(str::to_owned).ok_or_else(|| malformed("Meshy created no task id"))?;
    task_id(&id, key)?;
    Ok(id)
}
pub(super) enum Status {
    Progress(JobProgress),
    /// Finished: the link to download, and the credits Meshy says it used.
    Done {
        url: String,
        usage: Usage,
    },
}
pub(super) fn status(body: &[u8], id: &str, key: &Secret) -> Result<Status, ProviderError> {
    let task = json(body)?;
    if task.get("id").and_then(Value::as_str) != Some(id) {
        return Err(malformed("Meshy status is for another task"));
    }
    match task.get("status").and_then(Value::as_str).ok_or_else(|| malformed("Meshy status missing"))? {
        "PENDING" => {
            let position = task.get("preceding_tasks").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok());
            Ok(Status::Progress(JobProgress::Queued { position }))
        }
        "IN_PROGRESS" => {
            let fraction = task.get("progress").and_then(Value::as_f64).filter(|p| p.is_finite()).map(|p| (p.clamp(0.0, 100.0) / 100.0) as f32);
            Ok(Status::Progress(JobProgress::Running { fraction, message: None, partial: None }))
        }
        "SUCCEEDED" => {
            let url = task
                .get("model_urls")
                .and_then(|urls| urls.get("glb"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| malformed("Meshy finished without a GLB model"))?;
            if url.contains(key.expose()) {
                return Err(malformed("Meshy result link refused"));
            }
            // "Number of credits the task used" (https://docs.meshy.ai/en/api/text-to-3d, read
            // 2026-12-23). What a credit costs depends on the plan, so this is never money.
            let billable_units = crate::billed::units(task.get("consumed_credits"));
            Ok(Status::Done { url: crate::model_file::public_link(url, "Meshy")?, usage: Usage { billable_units, ..Usage::default() } })
        }
        "FAILED" => {
            let detail = said(task.get("task_error").and_then(|e| e.get("message")).and_then(Value::as_str), key);
            let message = crate::reason::because("Meshy couldn't make the model", &detail);
            Ok(Status::Progress(JobProgress::Failed(ProviderError::new(ErrorKind::JobFailed, message))))
        }
        "CANCELED" => Ok(Status::Progress(JobProgress::Failed(ProviderError::new(ErrorKind::Cancelled, "the Meshy task was cancelled")))),
        _ => Err(malformed("Meshy reported an unknown status")),
    }
}
