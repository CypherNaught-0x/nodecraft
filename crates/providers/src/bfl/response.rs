use super::*;
use serde::Deserialize;
use url::Url;

#[derive(Deserialize)]
pub(super) struct Receipt {
    pub id: String,
    pub polling_url: String,
}
#[derive(Deserialize)]
struct StatusReply {
    id: String,
    status: String,
    result: Option<Box<serde_json::value::RawValue>>,
    #[serde(default)]
    details: Option<serde_json::Value>,
}
#[derive(Deserialize)]
struct ImageResult {
    sample: String,
}
pub(super) enum Status {
    Progress(JobProgress),
    Ready(String),
}

pub(super) fn task_id(id: &str, key: &Secret) -> Result<(), ProviderError> {
    if id.is_empty() || id.len() > 128 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) || id.contains(key.expose()) {
        return Err(malformed("Black Forest Labs task identifier refused"));
    }
    Ok(())
}
fn url(value: &str, key: &Secret) -> Result<Url, ProviderError> {
    if value.len() > 4096 || value.contains(key.expose()) || value.bytes().any(|b| b.is_ascii_control() || b == b'\\') {
        return Err(malformed("Black Forest Labs URL refused"));
    }
    let url = Url::parse(value).map_err(|_| malformed("Black Forest Labs URL is invalid"))?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() || url.port().is_some() || url.fragment().is_some() {
        return Err(malformed("Black Forest Labs URL origin refused"));
    }
    Ok(url)
}
// BFL documents distributed cluster endpoints. A single DNS label may vary; the
// exact BFL-owned suffix and service prefix remain mandatory, with redirects disabled.
fn cluster(host: &str, service: &str) -> bool {
    host.strip_prefix(service).and_then(|s| s.strip_prefix('.')).and_then(|s| s.strip_suffix(".bfl.ai")).is_some_and(|region| {
        !region.is_empty()
            && region.len() <= 63
            && !region.starts_with('-')
            && !region.ends_with('-')
            && region.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}
pub(super) fn poll_url(value: &str, id: &str, key: &Secret) -> Result<(), ProviderError> {
    let parsed = url(value, key)?;
    let host = parsed.host_str().unwrap_or_default();
    let mut query = parsed.query_pairs();
    if !(host == "api.bfl.ai" || cluster(host, "api"))
        || parsed.path() != "/v1/get_result"
        || !query.next().is_some_and(|(name, value)| name == "id" && value == id)
        || query.next().is_some()
    {
        return Err(malformed("Black Forest Labs polling URL does not identify this task on a trusted API cluster"));
    }
    Ok(())
}
fn delivery_url(value: &str, key: &Secret) -> Result<(), ProviderError> {
    let parsed = url(value, key)?;
    if !cluster(parsed.host_str().unwrap_or_default(), "delivery") || parsed.path() == "/" {
        return Err(malformed("Black Forest Labs image URL is outside its delivery service"));
    }
    Ok(())
}
/// Black Forest Labs' own reason in an error reply: `detail`, a message or a list of field errors,
/// or a plain `error` or `message`.
fn reason(body: &[u8]) -> Option<String> {
    let reply = crate::reason::json(body)?;
    crate::reason::detail(&reply).or_else(|| crate::reason::text(&reply, &["error", "message"]).map(str::to_owned))
}
/// Whether a create was refused before a task existed (#631): one of the statuses Black Forest
/// Labs documents for a request it doesn't take (bad input, no credits, a key without access, too
/// many active tasks), with a readable reason. A 5xx, a redirect or any other body stays possibly
/// billed.
pub(super) fn refused_create(reply: &HttpResponse) -> bool {
    matches!(reply.status, 400 | 401 | 402 | 403 | 422 | 429) && reply.body.len() <= METADATA_BYTES && reason(&reply.body).is_some()
}
/// An API reply's error with Black Forest Labs' own reason, when its body gives one. Only a refused
/// create says what to do before running again: a task already taken may still run whatever a
/// status check is told.
pub(super) fn check(reply: &HttpResponse, key: &Secret, about: About) -> Result<(), ProviderError> {
    if reply.body.len() > METADATA_BYTES {
        return Err(malformed("Black Forest Labs metadata exceeds 64 KiB"));
    }
    if reply.status == 200 {
        return Ok(());
    }
    let refused = about == About::Create && refused_create(reply);
    let what = match reply.status {
        _ if !refused => "the Black Forest Labs request failed",
        401 | 403 => "Black Forest Labs refused the key",
        402 => "the Black Forest Labs account is out of credits; add credits, then run again",
        429 => "Black Forest Labs is already running as many tasks as this account may have",
        400 | 422 => "Black Forest Labs refused the prompt, image or settings",
        _ => "the Black Forest Labs request failed",
    };
    let why = crate::reason::said(&reason(&reply.body).unwrap_or_default(), |text| crate::reason::repeats(text, key.expose()));
    let message = about.refused("Black Forest Labs", reply.status, &why).unwrap_or_else(|| {
        let billed = if refused { "" } else { "; it may have been billed" };
        format!("{}{billed}", crate::reason::because(&format!("{what} (HTTP {})", reply.status), &why))
    });
    let mut error = ProviderError::new(ProviderError::from_status(reply.status, b"").kind, message);
    error.retry_after_ms = reply
        .header("retry-after")
        .filter(|s| s.len() <= 10)
        .and_then(|s| s.parse::<u64>().ok())
        .and_then(|s| s.checked_mul(1000))
        .filter(|ms| *ms <= 3_600_000);
    Err(error)
}
/// Which rules a moderated request broke, as Black Forest Labs lists them.
fn moderation(details: Option<&serde_json::Value>, key: &Secret) -> String {
    let listed = details.and_then(|d| d.get("Moderation Reasons")).and_then(serde_json::Value::as_array);
    let names: Vec<&str> = listed.into_iter().flatten().take(8).filter_map(serde_json::Value::as_str).collect();
    crate::reason::said(&names.join(", "), |text| crate::reason::repeats(text, key.expose()))
}
pub(super) fn status(body: &[u8], id: &str, key: &Secret) -> Result<Status, ProviderError> {
    let reply: StatusReply = serde_json::from_slice(body).map_err(|_| malformed("Black Forest Labs task status is invalid"))?;
    if reply.id != id {
        return Err(malformed("Black Forest Labs returned another task's status"));
    }
    let failed = |kind, message: &str| Ok(Status::Progress(JobProgress::Failed(ProviderError::new(kind, message))));
    match reply.status.as_str() {
        "Pending" => Ok(Status::Progress(JobProgress::Queued { position: None })),
        "Reasoning" | "Generating" => Ok(Status::Progress(JobProgress::Running { fraction: None, message: None, partial: None })),
        "Ready" => {
            let result = reply.result.ok_or_else(|| malformed("Black Forest Labs finished without an image"))?;
            let result: ImageResult = serde_json::from_str(result.get()).map_err(|_| malformed("Black Forest Labs image result is invalid"))?;
            delivery_url(&result.sample, key)?;
            Ok(Status::Ready(result.sample))
        }
        "Request Moderated" => failed(
            ErrorKind::BlockedContent,
            &crate::reason::because("Black Forest Labs refused the prompt or image under its content policy", &moderation(reply.details.as_ref(), key)),
        ),
        "Content Moderated" => failed(
            ErrorKind::BlockedContent,
            &crate::reason::because("Black Forest Labs withheld the finished image under its content policy", &moderation(reply.details.as_ref(), key)),
        ),
        "Task not found" => failed(ErrorKind::NotFound, "Black Forest Labs no longer has this task"),
        "No Card Generated" | "Error" | "Failed" => failed(ErrorKind::JobFailed, "Black Forest Labs could not generate the image"),
        _ => Err(malformed("Black Forest Labs task status is unknown")),
    }
}
