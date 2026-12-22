//! What adapters do the same way: read `Retry-After`, check a parameter, write a data URI, and
//! fetch a finished result. What a provider said, and a lost connection, go through
//! [`crate::reason`].
//!
//! A fix belongs here rather than in one adapter. `conformance_tests` holds every adapter to what
//! these promise, and a new adapter gets a row there.
use crate::{ErrorKind, Http, HttpRequest, HttpResponse, ProviderError};
use serde_json::Value;

/// The longest wait a provider may ask for. A longer one is treated as none.
const LONGEST_WAIT_MS: u64 = 3_600_000;

/// The wait a reply asked for, in milliseconds, when its `Retry-After` is a plain number of seconds
/// of at most an hour. Its date form is treated as absent.
pub(crate) fn retry_after(reply: &HttpResponse) -> Option<u64> {
    let value = reply.header("retry-after").filter(|value| value.len() <= 16)?;
    value.trim().parse::<u64>().ok()?.checked_mul(1000).filter(|ms| *ms <= LONGEST_WAIT_MS)
}

/// Why a parameter's value was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotAChoice {
    /// It isn't text.
    WrongType,
    /// It is text the model doesn't take.
    Unknown,
}
/// A parameter that takes one of `allowed`: `None` when it isn't set.
pub(crate) fn choice<'v>(value: Option<&'v Value>, allowed: &[&str]) -> Result<Option<&'v str>, NotAChoice> {
    let Some(value) = value else { return Ok(None) };
    let text = value.as_str().ok_or(NotAChoice::WrongType)?;
    if allowed.contains(&text) { Ok(Some(text)) } else { Err(NotAChoice::Unknown) }
}
/// [`choice`], or `default` when it isn't set. The default must be one the model takes too.
pub(crate) fn choice_or<'v>(value: Option<&'v Value>, default: &'v str, allowed: &[&str]) -> Result<&'v str, NotAChoice> {
    match choice(value, allowed)? {
        Some(text) => Ok(text),
        None if allowed.contains(&default) => Ok(default),
        None => Err(NotAChoice::Unknown),
    }
}
/// A whole number, or the text of one: a card's choice of `5` and `10` arrives as text.
pub(crate) fn count(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}

/// `data:<mime>;base64,…`, or `None` when the memory for it can't be had.
#[cfg(any(feature = "fal", feature = "meshy", feature = "replicate", feature = "runway", feature = "seedance"))]
pub(crate) fn data_uri(mime: &str, bytes: &[u8]) -> Option<String> {
    use base64::Engine as _;
    const MARK: &str = ";base64,";
    let encoded = bytes.len().div_ceil(3).checked_mul(4)?;
    let size = encoded.checked_add("data:".len())?.checked_add(mime.len())?.checked_add(MARK.len())?;
    let mut out = String::new();
    out.try_reserve_exact(size).ok()?;
    out.push_str("data:");
    out.push_str(mime);
    out.push_str(MARK);
    base64::engine::general_purpose::STANDARD.encode_string(bytes, &mut out);
    Some(out)
}

/// The error of a paid request that wasn't `refused` in a way the provider documents: it may have
/// made something all the same, and the person hears so (their run keeps its charge).
pub(crate) fn uncertain(mut error: ProviderError, refused: bool) -> ProviderError {
    if !refused && !error.message.contains("billed") {
        error.message.push_str("; it may have been billed");
    }
    error
}

/// A result's file that a storage host wouldn't hand over, with the wait it asked for.
///
/// Always worth another try, whatever the status: the job is paid for, links expire, and the next
/// poll reads a fresh one. `what` says which download failed and what became of the job.
pub(crate) fn undelivered(reply: &HttpResponse, what: String) -> ProviderError {
    ProviderError { kind: ErrorKind::Server, message: what, retry_after_ms: retry_after(reply) }
}
/// Fetches a finished result. The caller builds the request, so that a key never goes along by
/// accident. `lost` names the service when the connection failed, `failed` is the text for a status
/// that isn't a success (see [`undelivered`]).
pub(crate) async fn download(
    http: &dyn Http,
    request: HttpRequest,
    lost: impl FnOnce(ProviderError) -> ProviderError,
    failed: impl FnOnce(u16) -> String,
) -> Result<HttpResponse, ProviderError> {
    let reply = http.send_no_redirect(request).await.map_err(lost)?;
    if reply.is_success() { Ok(reply) } else { Err(undelivered(&reply, failed(reply.status))) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BoxFuture;
    use futures::executor::block_on;
    use serde_json::json;

    fn reply(status: u16, wait: Option<&str>) -> HttpResponse {
        HttpResponse { status, headers: wait.map(|wait| ("Retry-After".to_owned(), wait.to_owned())).into_iter().collect(), body: b"<Error/>".to_vec() }
    }

    #[test]
    fn a_wait_is_whole_seconds_up_to_an_hour() {
        for (wait, ms) in [
            ("0", Some(0)),
            ("7", Some(7_000)),
            (" 7 ", Some(7_000)),
            ("3600", Some(3_600_000)),
            ("3601", None),
            ("-1", None),
            ("1.5", None),
            ("", None),
            ("Wed, 21 Oct 2026 07:28:00 GMT", None),
            ("18446744073709551", None),
            ("00000000000000005", None),
        ] {
            assert_eq!(retry_after(&reply(429, Some(wait))), ms, "{wait:?}");
        }
        assert_eq!(retry_after(&reply(429, None)), None);
    }

    #[test]
    fn a_choice_is_one_the_model_takes() {
        let allowed = ["720p", "1080p"];
        let (good, other, number, null) = (json!("1080p"), json!("4k"), json!(1080), Value::Null);
        assert_eq!(choice(None, &allowed), Ok(None));
        assert_eq!(choice(Some(&good), &allowed), Ok(Some("1080p")));
        assert_eq!(choice(Some(&other), &allowed), Err(NotAChoice::Unknown));
        assert_eq!(choice(Some(&number), &allowed), Err(NotAChoice::WrongType));
        assert_eq!(choice(Some(&null), &allowed), Err(NotAChoice::WrongType));
        assert_eq!(choice_or(None, "720p", &allowed), Ok("720p"));
        assert_eq!(choice_or(Some(&good), "720p", &allowed), Ok("1080p"));
        assert_eq!(choice_or(None, "4k", &allowed), Err(NotAChoice::Unknown), "a default this model doesn't take");
    }

    #[test]
    fn a_count_is_a_whole_number_or_the_text_of_one() {
        for (value, n) in [
            (json!(5), Some(5)),
            (json!("10"), Some(10)),
            (json!("ten"), None),
            (json!(-1), None),
            (json!(1.5), None),
            (json!("99999999999999999999"), None),
            (json!(["5"]), None),
            (Value::Null, None),
        ] {
            assert_eq!(count(&value), n, "{value}");
        }
    }

    #[test]
    fn only_a_documented_refusal_leaves_out_that_it_may_be_billed() {
        let error = |message: &str| ProviderError::new(ErrorKind::Server, message);
        assert_eq!(uncertain(error("It failed"), false).message, "It failed; it may have been billed");
        assert_eq!(uncertain(error("The task may be billed"), false).message, "The task may be billed", "said once");
        assert_eq!(uncertain(error("The text is too long"), true).message, "The text is too long");
    }

    #[cfg(any(feature = "fal", feature = "meshy", feature = "replicate", feature = "runway", feature = "seedance"))]
    #[test]
    fn a_data_uri_holds_the_type_and_padded_base64() {
        for (bytes, uri) in [
            (&b""[..], "data:image/png;base64,"),
            (b"a", "data:image/png;base64,YQ=="),
            (b"ab", "data:image/png;base64,YWI="),
            (b"abc", "data:image/png;base64,YWJj"),
        ] {
            let made = data_uri("image/png", bytes).unwrap();
            assert_eq!(made, uri);
            assert!(made.capacity() >= uri.len());
        }
    }

    struct Host(HttpResponse);
    impl Http for Host {
        fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
            panic!("a result's link is never followed elsewhere")
        }
        fn send_no_redirect(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
            let reply = self.0.clone();
            Box::pin(async move { Ok(reply) })
        }
    }
    #[test]
    fn a_result_that_cant_be_fetched_is_worth_another_try_after_the_wait_it_asked_for() {
        let fetch =
            |reply| block_on(download(&Host(reply), HttpRequest::get("https://files.example.test/a"), |e| e, |status| format!("failed (HTTP {status})")));
        assert_eq!(fetch(reply(200, None)).unwrap().status, 200);
        for status in [302, 401, 403, 404, 410, 429, 500, 503] {
            let error = fetch(reply(status, Some("9"))).unwrap_err();
            assert!(error.kind.is_transient(), "HTTP {status}");
            assert_eq!((error.message, error.retry_after_ms), (format!("failed (HTTP {status})"), Some(9_000)));
        }
    }
}
