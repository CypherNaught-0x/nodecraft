//! Google Cloud's error body, `{"error": {"status", "message"}}`, and which of them prove that
//! nothing ran.
use crate::HttpResponse;
use serde::Deserialize;

#[derive(Deserialize)]
struct Status {
    status: Option<String>,
    message: Option<String>,
}
#[derive(Deserialize)]
struct Failure {
    error: Status,
}

/// Google's `error.status` and `error.message`, when the body has that shape.
pub(super) fn status(body: &[u8]) -> Option<(String, String)> {
    let failure: Failure = serde_json::from_slice(body).ok()?;
    Some((failure.error.status?, failure.error.message.unwrap_or_default()))
}

/// Whether the reply is one of Google's canonical refusals, which a request gets before anything
/// runs: a malformed request, a rejected token or permission, an unknown model or voice, or a
/// quota. Anything else, a 5xx or an unparsed body included, stays possibly billed.
pub(super) fn refused(r: &HttpResponse) -> bool {
    let expected = match r.status {
        400 => "INVALID_ARGUMENT",
        401 => "UNAUTHENTICATED",
        403 => "PERMISSION_DENIED",
        404 => "NOT_FOUND",
        429 => "RESOURCE_EXHAUSTED",
        _ => return false,
    };
    status(&r.body).is_some_and(|(s, _)| s == expected)
}

/// Google's own words about a refused request, safe to show: what to change, or which limit was
/// met. Empty when it gave none, and for a refused token, whose remedy the adapter knows better.
pub(super) fn why(r: &HttpResponse, bearer: &str) -> String {
    let message = match r.status {
        400 | 403 | 404 | 429 => status(&r.body).map(|(_, message)| message).unwrap_or_default(),
        _ => String::new(),
    };
    crate::reason::said(&message, |text| !bearer.is_empty() && text.contains(bearer))
}
