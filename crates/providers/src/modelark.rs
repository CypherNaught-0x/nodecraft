//! ModelArk's error replies, `{"error": {"code", "message"}}`: one table for the Seedream image
//! and Seedance video adapters.
use crate::{ErrorKind, HttpResponse, ProviderError, secrets::Secret};
use serde_json::Value;

/// The error's code and ModelArk's own message, safe to show; empty when the body has neither.
pub(crate) fn error(body: &[u8], key: &Secret) -> (String, String) {
    let parsed = crate::reason::json(body);
    let error = parsed.as_ref().and_then(|v| v.get("error"));
    let text = |name: &str| error.and_then(|e| e.get(name)).and_then(Value::as_str).unwrap_or_default();
    let leaks = |text: &str| crate::reason::repeats(text, key.expose());
    let code = text("code");
    // A code is a dotted name; anything else is not shown as one.
    let plain = code.len() <= 96 && !leaks(code) && code.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    (if plain { code.to_owned() } else { String::new() }, crate::reason::said(text("message"), leaks))
}
pub(crate) fn kind(code: &str, status: u16) -> ErrorKind {
    if code.contains("SensitiveContentDetected") {
        return ErrorKind::BlockedContent;
    }
    match code {
        "AuthenticationError" | "InvalidAccountStatus" | "AccessDenied" | "OperationDenied.PermissionDenied" => ErrorKind::Auth,
        "AccountOverdueError" | "OperationDenied.ServiceOverdue" | "SetLimitExceeded" => ErrorKind::Budget,
        "ModelNotOpen" | "OperationDenied.ServiceNotOpen" | "InvalidEndpointOrModel.NotFound" => ErrorKind::Auth,
        "ServerOverloaded" => ErrorKind::Busy,
        _ if status == 429 => ErrorKind::RateLimited,
        _ if status == 400 => ErrorKind::UnsupportedInput,
        _ => ProviderError::from_status(status, b"").kind,
    }
}
/// Whether a create was refused before anything ran: a code from ModelArk's error table at the
/// status it documents for it. A withheld result, a 5xx, a lost reply, an unreadable body or a code the table
/// doesn't list may still hide work that was billed.
pub(crate) fn refused_create(r: &HttpResponse) -> bool {
    let reply = crate::reason::json(&r.body);
    let Some(code) = reply.as_ref().and_then(|v| v.get("error")?.get("code")?.as_str()) else { return false };
    let starts = |prefixes: &[&str]| prefixes.iter().any(|p| code.starts_with(p));
    match r.status {
        400 => {
            // `Input…SensitiveContentDetected` refuses the prompt or a reference. The `Output…` codes
            // are the filter's verdict on something the model already made.
            (code.contains("SensitiveContentDetected") && !code.starts_with("Output"))
                || starts(&["InvalidParameter", "MissingParameter", "InvalidArgumentError", "InvalidImageURL", "InvalidPayload", "InvalidEndpoint."])
        }
        401 => matches!(code, "AuthenticationError" | "InvalidAccountStatus" | "MissingHeader"),
        403 => matches!(code, "AccessDenied" | "AccountOverdueError") || code.starts_with("OperationDenied"),
        404 => {
            matches!(code, "ModelNotOpen" | "UnsupportedModel" | "NotFound." | "PathNotFound" | "ResourceNotFound")
                || code.starts_with("InvalidEndpointOrModel.")
        }
        429 => {
            code.contains("RateLimitExceeded")
                || matches!(code, "QuotaExceeded" | "SetLimitExceeded" | "ServerOverloaded" | "RequestBurstTooFast" | "InflightBatchsizeExceeded")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_blocked_input_was_refused_before_the_model_ran() {
        for (code, refused) in [
            ("InputTextSensitiveContentDetected", true),
            ("InputImageSensitiveContentDetected.PrivacyInformation", true),
            ("SensitiveContentDetected", true),
            ("OutputImageSensitiveContentDetected", false),
            ("OutputVideoSensitiveContentDetected.PolicyViolation", false),
            ("OutputTextSensitiveContentDetected", false),
        ] {
            let body = serde_json::json!({"error": {"code": code, "message": "blocked"}}).to_string().into_bytes();
            assert_eq!(refused_create(&HttpResponse { status: 400, headers: vec![], body }), refused, "{code}");
            assert_eq!(kind(code, 400), ErrorKind::BlockedContent, "{code}");
        }
    }
}
