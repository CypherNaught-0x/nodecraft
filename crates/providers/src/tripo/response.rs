//! Tripo's replies: the `{code, data}` envelope, its error codes, task status and the GLB result.
use super::*;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Envelope {
    code: i64,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    data: Option<Value>,
}
fn envelope(body: &[u8]) -> Result<Envelope, ProviderError> {
    serde_json::from_slice(body).map_err(|_| malformed("Tripo reply isn't the expected JSON"))
}
/// Tripo's own message, safe to show.
fn said(message: Option<&str>, key: &Secret) -> String {
    crate::reason::said(message.unwrap_or_default(), |text| crate::reason::repeats(text, key.expose()))
}
fn kind(code: i64, status: u16) -> ErrorKind {
    match code {
        2 | 1002 | 1005 => ErrorKind::Auth,
        1007 | 2000 => ErrorKind::RateLimited,
        2001 | 2019 => ErrorKind::NotFound,
        2008 => ErrorKind::BlockedContent,
        2010 => ErrorKind::Budget,
        1000 | 1001 => ErrorKind::Server,
        1008 => ErrorKind::Busy,
        1003 | 1004 | 2002..=2007 | 2009 | 2011..=2018 => ErrorKind::UnsupportedInput,
        _ => ProviderError::from_status(status, b"").kind,
    }
}
/// Whether a task create was refused before any task existed, by a code from Tripo's documented
/// error table with its documented status (#631,
/// <https://developers.tripo3d.ai/en/docs/error-handling>): authentication, a malformed request or
/// parameter, an input it can't use, its content policy, a version it switched off, a rate or
/// generation limit, too little credit "to create this task", or an address it doesn't have.
/// Anything else, a 5xx, an unparsed body or a reply that names a task included, stays possibly
/// billed.
pub(super) fn refused_create(r: &HttpResponse) -> bool {
    let Ok(envelope) = envelope(&r.body) else { return false };
    envelope.data.as_ref().and_then(|data| data.get("task_id")).is_none()
        && matches!(
            (r.status, envelope.code),
            (401, 2 | 1002) | (400, 1003 | 1004 | 2002 | 2003 | 2004 | 2008 | 2015) | (403, 2010) | (404, 4001) | (429, 1007 | 2000)
        )
}
/// What happened and what to do, for the refusals of a create a person can act on.
fn advice(code: i64) -> Option<(&'static str, &'static str)> {
    Some(match code {
        2008 => ("Tripo refused this under its content policy", "change the prompt or the image, then run again"),
        2010 => ("the Tripo account doesn't have enough credits for this", "add credits at Tripo, then run again"),
        2015 => ("Tripo has switched off this model version", "choose another model version on the card, then run again"),
        _ => return None,
    })
}
/// A reply that fits the limit, with a failing status or nonzero code turned into an error.
/// `about` is the request it answers.
pub(super) fn check(r: &HttpResponse, l: Limits, key: &Secret, about: About) -> Result<(), ProviderError> {
    if r.body.len() > l.response_bytes {
        return Err(malformed("Tripo reply exceeds the size limit"));
    }
    let parsed = envelope(&r.body).ok();
    let code = parsed.as_ref().map_or(0, |e| e.code);
    if r.is_success() && code == 0 {
        return Ok(());
    }
    let message = said(parsed.as_ref().and_then(|e| e.message.as_deref()), key);
    let why = if code == 0 { message.clone() } else { crate::reason::because(&format!("code {code}"), &message) };
    let text = about.refused("Tripo", r.status, &why).unwrap_or_else(|| {
        let refused = refused_create(r);
        if let Some((what, fix)) = advice(code).filter(|_| about == About::Create && refused) {
            return format!("{what} ({why}); {fix}. Nothing was charged");
        }
        let billed = if about == About::Create && !refused { "; the task may have been created and billed" } else { "" };
        format!("{}{billed}", crate::reason::because(&format!("Tripo refused the request (HTTP {}, code {code})", r.status), &message))
    });
    let mut error = ProviderError::new(kind(code, r.status), text);
    error.retry_after_ms = crate::common::retry_after(r);
    Err(error)
}
fn data(body: &[u8]) -> Result<Value, ProviderError> {
    envelope(body)?.data.ok_or_else(|| malformed("Tripo reply has no data"))
}
pub(super) fn upload_token(body: &[u8], key: &Secret) -> Result<String, ProviderError> {
    let token = data(body)?.get("file_token").and_then(Value::as_str).map(str::to_owned).ok_or_else(|| malformed("Tripo upload gave no token"))?;
    if token.is_empty() || token.len() > 256 || !token.bytes().all(|b| b.is_ascii_graphic()) || token.contains(key.expose()) {
        return Err(malformed("Tripo upload token refused"));
    }
    Ok(token)
}
pub(super) fn created(body: &[u8], key: &Secret) -> Result<String, ProviderError> {
    let id = data(body)?.get("task_id").and_then(Value::as_str).map(str::to_owned).ok_or_else(|| malformed("Tripo created no task id"))?;
    task_id(&id, key)?;
    Ok(id)
}
pub(super) enum Status {
    Progress(JobProgress),
    /// Finished: the link to download, and what Tripo says it cost.
    Done {
        url: String,
        usage: Usage,
    },
}
pub(super) fn status(body: &[u8], api: Api, id: &str, key: &Secret) -> Result<Status, ProviderError> {
    let data = data(body)?;
    if data.get("task_id").and_then(Value::as_str) != Some(id) {
        return Err(malformed("Tripo status is for another task"));
    }
    // Why a task failed, which only version 3 says. Its `error_code` has its own numbers, not those
    // of a refused request, and is left out.
    let why = if api == Api::V3 { said(data.get("error_message").and_then(Value::as_str), key) } else { String::new() };
    let failed = |kind, message: &str| Ok(Status::Progress(JobProgress::Failed(ProviderError::new(kind, crate::reason::because(message, &why)))));
    match data.get("status").and_then(Value::as_str).ok_or_else(|| malformed("Tripo status missing"))? {
        "queued" => {
            let position = data.get("queuing_num").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok());
            Ok(Status::Progress(JobProgress::Queued { position }))
        }
        "running" => {
            let fraction = data.get("progress").and_then(Value::as_f64).filter(|p| p.is_finite()).map(|p| (p.clamp(0.0, 100.0) / 100.0) as f32);
            Ok(Status::Progress(JobProgress::Running { fraction, message: None, partial: None }))
        }
        // Asking again gives nothing back: the job is over.
        "success" if api == Api::V3 && data.get("files_expired").and_then(Value::as_bool) == Some(true) => failed(
            ErrorKind::JobFailed,
            "Tripo finished this model but has deleted it: it keeps files for 7 days. The task was billed; run again to make a new model, which is billed again",
        ),
        "success" => {
            let output = data.get("output").ok_or_else(|| malformed("Tripo finished without output"))?;
            // Version 2 names the PBR model when there is one, else the textured one, else the bare
            // shape; version 3 has one link.
            let names: &[&str] = match api {
                Api::V2 => &["pbr_model", "model", "base_model"],
                Api::V3 => &["model_url"],
            };
            let url = names
                .iter()
                .find_map(|name| output.get(name).and_then(Value::as_str).filter(|s| !s.is_empty()))
                .ok_or_else(|| malformed("Tripo finished without a model"))?;
            if url.contains(key.expose()) {
                return Err(malformed("Tripo result link refused"));
            }
            // What the task cost, final once it succeeded, at $0.01 a credit
            // (https://developers.tripo3d.ai/en/docs/billing, read 2026-12-23).
            let cost = crate::billed::cents(data.get(match api {
                Api::V2 => "consumed_credit",
                Api::V3 => "credits_consumed",
            }));
            Ok(Status::Done { url: crate::model_file::public_link(url, "Tripo")?, usage: Usage { cost, ..Usage::default() } })
        }
        "banned" => failed(ErrorKind::BlockedContent, "Tripo refused the input under its content policy"),
        "cancelled" => failed(ErrorKind::Cancelled, "the Tripo task was cancelled"),
        "expired" => failed(ErrorKind::JobFailed, "the Tripo task expired before it finished"),
        "failed" => failed(ErrorKind::JobFailed, "Tripo couldn't make the model"),
        "unknown" if api == Api::V2 => failed(ErrorKind::JobFailed, "Tripo couldn't make the model"),
        // Version 3 may say `unknown` or something newer, which means neither success nor failure:
        // keep asking, as long as the run waits for any job.
        _ if api == Api::V3 => Ok(Status::Progress(JobProgress::Running { fraction: None, message: None, partial: None })),
        _ => Err(malformed("Tripo reported an unknown status")),
    }
}
pub(super) fn glb(bytes: &[u8]) -> Result<(), ProviderError> {
    crate::model_file::glb(bytes, "Tripo")
}
