//! The Gemini API's error replies, `{"error": {"code" or "status", "message"}}`: one table for the
//! image and video adapters.
use crate::{HttpResponse, secrets::Secret};

/// Whether a generate request was refused before anything was made (#631): an error code from
/// the Interactions API's table at the status it documents for it, or the canonical status the
/// Gemini API's older error body carries. Google bills no request that ends in a 4xx; a 5xx, a
/// lost reply or an unreadable body stays possibly billed all the same.
pub(crate) fn refused_create(reply: &HttpResponse) -> bool {
    let body = crate::reason::json(&reply.body);
    let Some(error) = body.as_ref().and_then(|b| b.get("error")) else { return false };
    let named = |names: &[&str]| ["code", "status"].iter().filter_map(|key| error.get(key)?.as_str()).any(|name| names.contains(&name));
    match reply.status {
        400 => named(&["invalid_request", "failed_precondition", "parameter_unknown", "INVALID_ARGUMENT", "FAILED_PRECONDITION"]),
        401 => named(&["authentication", "UNAUTHENTICATED"]),
        402 => named(&["payment_required"]),
        403 => named(&["permission_denied", "PERMISSION_DENIED"]),
        404 => named(&["not_found", "model_not_found", "NOT_FOUND"]),
        429 => named(&["rate_limit_exceeded", "quota_exceeded", "too_many_requests", "RESOURCE_EXHAUSTED"]),
        _ => false,
    }
}
/// Google's own words about a refused request, safe to show. Empty when it gave none.
pub(crate) fn why(reply: &HttpResponse, key: &Secret) -> String {
    let body = crate::reason::json(&reply.body);
    let message = body.as_ref().and_then(|body| body.get("error")).and_then(|error| crate::reason::text(error, &["message"])).unwrap_or_default();
    crate::reason::said(message, |text| crate::reason::repeats(text, key.expose()))
}
