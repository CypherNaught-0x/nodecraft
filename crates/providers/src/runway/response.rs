use super::*;
use crate::Usage;
use serde::Deserialize;

#[derive(Deserialize)]
struct Receipt {
    id: String,
}
pub(super) fn created(bytes: &[u8], key: &Secret) -> Result<String, ProviderError> {
    let receipt: Receipt =
        serde_json::from_slice(bytes).map_err(|_| malformed("Runway create reply is unreadable; a task may have been created and billed"))?;
    task_id(&receipt.id, key)?;
    Ok(receipt.id)
}
/// Whether a create was refused before a task existed (#631): the replies Runway documents for a
/// request it rejects (400), a key it doesn't know (401) or a used-up quota (429), with its
/// `{"error"}` body. Over the concurrency limit Runway takes the task and holds it instead. A 5xx,
/// a redirect or any other body stays possibly billed.
pub(super) fn refused_create(reply: &HttpResponse, limits: Limits) -> bool {
    matches!(reply.status, 400 | 401 | 429)
        && reply.body.len() <= limits.response_bytes
        && crate::reason::json(&reply.body).is_some_and(|body| crate::reason::text(&body, &["error"]).is_some())
}
/// Runway's reason for a rejected request: its message, or its first field error.
fn rejected(body: &serde_json::Value) -> Option<String> {
    let issue = body
        .get("issues")
        .and_then(serde_json::Value::as_array)
        .and_then(|issues| issues.first())
        .and_then(|issue| crate::reason::field_error(&serde_json::json!({"loc": issue.get("path"), "msg": issue.get("message")})));
    issue.or_else(|| crate::reason::text(body, &["error"]).map(str::to_owned))
}
/// An API reply's error with Runway's own reason, when its body gives one. `create` is whether the
/// reply answers the paid request: a task already accepted may still run and be billed whatever a
/// later status check or cancel is told.
pub(super) fn check(reply: &HttpResponse, limits: Limits, key: &Secret, create: bool) -> Result<(), ProviderError> {
    if reply.body.len() > limits.response_bytes {
        return Err(malformed("Runway reply exceeds its size limit"));
    }
    if reply.is_success() {
        return Ok(());
    }
    let mut error = ProviderError::from_status(reply.status, b"");
    let body = crate::reason::json(&reply.body).unwrap_or_default();
    let why = crate::reason::said(&rejected(&body).unwrap_or_default(), |text| crate::reason::repeats(text, key.expose()));
    let failed = crate::reason::because(&format!("Runway request failed (HTTP {})", reply.status), &why);
    error.message = format!("{failed}; an accepted task may still run and be billed");
    if create && refused_create(reply, limits) {
        let code = body.get("reason").and_then(serde_json::Value::as_str).unwrap_or_default();
        let what = match reply.status {
            401 => "Runway doesn't know this key",
            429 => "Runway's limit for new videos is used up for now; it frees up as the last day's videos age out",
            _ => "Runway refused the request",
        };
        if reply.status == 400 {
            if unsafe_input(code) {
                error.kind = ErrorKind::BlockedContent;
            } else if why.to_ascii_lowercase().contains("enough credits") {
                error.kind = ErrorKind::Budget;
            }
        }
        error.message = crate::reason::because(what, &why);
    }
    error.retry_after_ms =
        reply.header("retry-after").filter(|s| s.len() <= 10).and_then(|s| s.parse::<u64>().ok()).and_then(|v| v.checked_mul(1000)).filter(|v| *v <= 3_600_000);
    Err(error)
}
fn unsafe_input(code: &str) -> bool {
    code.starts_with("SAFETY.") || code.starts_with("INPUT_PREPROCESSING.SAFETY")
}
/// What a failed task's code means, in NodeCraft's words: Runway asks apps not to show its own
/// failure text as it is.
fn failure(code: &str) -> (ErrorKind, &'static str) {
    if code.starts_with("SAFETY.OUTPUT") {
        return (ErrorKind::BlockedContent, "Runway's content filter withheld the finished video; change the prompt or image, or try again");
    }
    if unsafe_input(code) {
        return (ErrorKind::BlockedContent, "Runway's content filter refused the prompt or image; it may still be billed");
    }
    if code == "ASSET.INVALID" {
        return (ErrorKind::UnsupportedInput, "Runway couldn't use the image; check its format, size and shape");
    }
    let what = if code.starts_with("INTERNAL.BAD_OUTPUT") {
        "the video Runway made wasn't good enough to return; try another prompt or image"
    } else if code.starts_with("INPUT_VALIDATION") || code == "INPUT_PREPROCESSING.VALIDATION" {
        "Runway couldn't use the prompt or image"
    } else if code.starts_with("THIRD_PARTY") {
        "a service Runway relies on failed; try again later"
    } else {
        "Runway could not generate the video; try again"
    };
    (ErrorKind::JobFailed, what)
}
#[derive(Deserialize)]
struct Cost {
    credits: i64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Task {
    id: String,
    status: String,
    #[serde(default)]
    progress: Option<f64>,
    #[serde(default)]
    output: Option<Vec<String>>,
    #[serde(default)]
    failure_code: Option<String>,
    #[serde(default)]
    cost: Option<Cost>,
}
pub(super) enum Status {
    Progress(JobProgress),
    Done { url: String, usage: Usage },
}
fn link(raw: &str, key: &Secret) -> Result<String, ProviderError> {
    if raw.len() > 8192 || raw.contains(key.expose()) {
        return Err(malformed("Runway result link refused"));
    }
    let url = url::Url::parse(raw).map_err(|_| malformed("Runway result link refused"))?;
    let allowed = url.host_str().is_some_and(|h| h.ends_with(".cloudfront.net") && h.len() > ".cloudfront.net".len());
    if url.scheme() != "https" || !allowed || !url.username().is_empty() || url.password().is_some() || url.port().is_some() || url.fragment().is_some() {
        return Err(malformed("Runway output must be a public CloudFront HTTPS link without credentials or redirects"));
    }
    Ok(raw.into())
}
pub(super) fn status(bytes: &[u8], expected: &str, key: &Secret) -> Result<Status, ProviderError> {
    let task: Task = serde_json::from_slice(bytes).map_err(|_| malformed("Runway task reply is unreadable"))?;
    if task.id != expected {
        return Err(malformed("Runway reply belongs to another task"));
    }
    match task.status.as_str() {
        "PENDING" | "THROTTLED" => Ok(Status::Progress(JobProgress::Queued { position: None })),
        "RUNNING" => {
            let progress =
                task.progress.filter(|n| n.is_finite() && (0.0..=1.0).contains(n)).ok_or_else(|| malformed("Runway progress must be between zero and one"))?;
            Ok(Status::Progress(JobProgress::Running { fraction: Some(progress as f32), message: Some("Runway is making the video".into()), partial: None }))
        }
        "SUCCEEDED" => {
            let urls = task.output.filter(|v| v.len() == 1).ok_or_else(|| malformed("Runway must return exactly one MP4 output"))?;
            let raw = urls.first().ok_or_else(|| malformed("Runway returned no video"))?;
            // The API permits signed credit adjustments. Money cannot represent a refund or
            // an overflowing conversion; keep usage unknown without discarding a paid output.
            let cost = task
                .cost
                .and_then(|c| u64::try_from(c.credits).ok())
                .and_then(|n| n.checked_mul(10_000))
                .map(|micros| nodecraft_types::Money::new(nodecraft_types::Currency::USD, micros));
            Ok(Status::Done { url: link(raw, key)?, usage: Usage { cost, ..Usage::default() } })
        }
        "FAILED" => {
            let code = task.failure_code.as_deref().unwrap_or_default();
            let (kind, what) = failure(code);
            // The code is what Runway's support asks for; it is shown only when it looks like one.
            let plain = (1..=64).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_'));
            let message = if plain && !code.contains(key.expose()) { format!("{what} ({code})") } else { what.to_owned() };
            Ok(Status::Progress(JobProgress::Failed(ProviderError::new(kind, message))))
        }
        "CANCELLED" => Ok(Status::Progress(JobProgress::Failed(ProviderError::new(ErrorKind::Cancelled, "Runway task was cancelled")))),
        _ => Err(malformed("Runway reported an unknown task state")),
    }
}
pub(super) fn video(bytes: Vec<u8>, limits: Limits) -> Result<Arc<[u8]>, ProviderError> {
    if bytes.len() > limits.output_bytes || nodecraft_media::sniff(&bytes).map(|s| s.mime) != Some("video/mp4") {
        return Err(malformed("Runway output is not a bounded MP4 video"));
    }
    let meta = nodecraft_media::probe_movie(&bytes).map_err(|_| malformed("Runway MP4 headers are damaged"))?;
    if !meta.width.is_some_and(|n| n > 0 && n <= 4096)
        || !meta.height.is_some_and(|n| n > 0 && n <= 4096)
        || !meta.duration_ms.is_some_and(|n| n > 0 && n <= 60_000)
    {
        return Err(malformed("Runway MP4 geometry or duration exceeds its limit"));
    }
    Ok(Arc::from(bytes))
}
