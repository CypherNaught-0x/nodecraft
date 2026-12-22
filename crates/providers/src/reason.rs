//! What a provider said went wrong, made safe to show.
//!
//! A provider's words tell a person what to change, but they are untrusted: they may repeat the
//! key, a signed link or the request. Every adapter passes them through [`said`].
use crate::ProviderError;
use crate::http::Lost;
use serde_json::Value;

/// Shown in place of a message that may hold a credential.
pub(crate) const WITHHELD: &str = "(message withheld)";
/// Most characters of a provider's message that are shown.
const MAX_CHARS: usize = 300;
/// Longest run of plain ASCII without a space. Nothing a person reads is this long; an encoded file
/// or a token is. Scripts written without spaces, such as Chinese, aren't encoded data.
const MAX_WORD: usize = 100;
/// Most error-reply bytes read for a reason.
const MAX_BODY: usize = 64 * 1024;

/// `text` cleaned and shortened, or [`WITHHELD`] when it may hold a secret: `leaks` finds the
/// adapter's own credentials in it, or it has a token, a signature or encoded data. The whole message
/// is withheld then, since cutting out part of it could miss some. Any other link is replaced with
/// `(link)`, so that a message pointing to a help page still says what is wrong.
pub(crate) fn said(text: &str, leaks: impl Fn(&str) -> bool) -> String {
    let invisible = |c: char| matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}');
    let clean: String = text.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| !c.is_control() && !invisible(*c)).collect();
    // The cleaned text is checked too: a control character inside a key must not hide it.
    if leaks(text) || leaks(&clean) || holds_token(&clean) {
        return WITHHELD.into();
    }
    let clean = without_links(&clean);
    if clean.split(|c: char| !c.is_ascii_graphic()).any(|run| run.len() > MAX_WORD) {
        return WITHHELD.into();
    }
    clean.trim().chars().take(MAX_CHARS).collect()
}
fn holds_token(text: &str) -> bool {
    // A link inside a link has its `=` escaped.
    let lower = text.to_ascii_lowercase().replace("%3d", "=");
    ["base64,", "bearer ", "signature=", "sig=", "token=", "key=", "x-amz-", "x-goog-"].iter().any(|mark| lower.contains(mark))
        // The start of every signed web token.
        || text.contains("eyJ")
}
/// `text` with `(link)` for every link in it.
fn without_links(text: &str) -> String {
    let ends = |c: char| c == ' ' || matches!(c, '\u{3001}' | '\u{3002}' | '\u{FF01}' | '\u{FF0C}' | '\u{FF1B}' | '\u{FF1F}');
    let mut out = String::with_capacity(text.len());
    for word in text.split_inclusive(ends) {
        let Some((before, link)) = link_start(word).and_then(|at| word.split_at_checked(at)) else {
            out.push_str(word);
            continue;
        };
        // The punctuation after a link belongs to the sentence.
        let core = link.trim_end_matches(|c: char| ends(c) || matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '"' | '\''));
        out.push_str(before);
        out.push_str("(link)");
        out.push_str(link.strip_prefix(core).unwrap_or_default());
    }
    out
}
/// Where the first link in `word` starts: at its scheme, at `www.`, or, for one with neither but
/// with a query, at the first character that could belong to it.
fn link_start(word: &str) -> Option<usize> {
    let lower = word.to_ascii_lowercase();
    // The start of the run of `inside` characters that ends at `end`.
    let run = |end: usize, inside: fn(char) -> bool| {
        lower.get(..end).unwrap_or_default().char_indices().rev().find(|(_, c)| !inside(*c)).map_or(0, |(at, c)| at.saturating_add(c.len_utf8()))
    };
    let scheme = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.');
    let schemes = ["://", r":\/\/", "%3a%2f%2f"].into_iter().filter_map(|mark| lower.find(mark)).map(|at| (at, run(at, scheme)));
    let query = lower.find('?').filter(|at| lower.get(*at..).is_some_and(|query| query.contains('=')));
    let marks = schemes.chain(lower.find("www.").map(|at| (at, at))).chain(query.map(|at| (at, run(at, |c| c.is_ascii()))));
    marks.min().map(|(_, start)| start)
}
/// A failed exchange with `service` as an adapter reports it: how the connection failed when the
/// transport said so in its own words, which name only the host, then `billed`. Any other text
/// could quote a link or a key, so it is left out.
pub(crate) fn lost(error: ProviderError, service: &str, billed: &str) -> ProviderError {
    let what = if Lost::said(&error.message) { error.message } else { format!("{service} transport failed") };
    let message = if billed.is_empty() { what } else { format!("{what}; {billed}") };
    ProviderError { kind: error.kind, message, retry_after_ms: error.retry_after_ms.filter(|ms| *ms <= 3_600_000) }
}
/// `what`, then the reason when there is one.
pub(crate) fn because(what: &str, why: &str) -> String {
    if why.is_empty() { what.to_owned() } else { format!("{what}: {why}") }
}
/// What is still true of a job the provider took when a later request about it fails.
pub(crate) const TAKEN: &str = "a submitted generation may still run and be billed";
/// What a request is about, which decides what its failure says about money.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum About {
    /// The paid create.
    Create,
    /// How a job the provider already took is doing.
    Status,
    /// Stopping a job the provider already took.
    Cancel,
    /// Nothing paid: an upload, a list or an estimate.
    Free,
}
impl About {
    /// What to add when a request is lost and its reply unknown: `create` for a lost create.
    pub(crate) fn lost(self, create: &'static str) -> &'static str {
        match self {
            Self::Create => create,
            Self::Status | Self::Cancel => TAKEN,
            Self::Free => "",
        }
    }
    /// What to say when `service` refused a request about a job it already took; `None` for any
    /// other request. The words for a refused create ("add credits, then run again") would be
    /// wrong here: the reply is about this request, the job may go on, and running it again could
    /// buy it twice.
    pub(crate) fn refused(self, service: &str, status: u16, why: &str) -> Option<String> {
        let what = match self {
            Self::Status => "status check",
            Self::Cancel => "cancel request",
            Self::Create | Self::Free => return None,
        };
        Some(format!("{}; {TAKEN}", because(&format!("the {service} {what} failed (HTTP {status})"), why)))
    }
}
/// An error reply's JSON, when it is small enough to be one.
pub(crate) fn json(body: &[u8]) -> Option<Value> {
    if body.len() > MAX_BODY { None } else { serde_json::from_slice(body).ok() }
}
/// The first text under one of `names` in an error reply that isn't blank.
pub(crate) fn text<'v>(reply: &'v Value, names: &[&str]) -> Option<&'v str> {
    names.iter().filter_map(|name| reply.get(name)?.as_str()).find(|text| !text.trim().is_empty())
}
/// One entry of a FastAPI validation list (`{"loc": ["body", "prompt"], "msg": "…"}`) as the
/// field's name and what is wrong with it.
pub(crate) fn field_error(entry: &Value) -> Option<String> {
    let message = text(entry, &["msg"])?;
    let mut path = String::new();
    for part in entry.get("loc").and_then(Value::as_array).into_iter().flatten().take(6) {
        let part = match part {
            Value::String(name) => name.clone(),
            Value::Number(index) => index.to_string(),
            _ => continue,
        };
        // `body` is where the request was, not a field a person set.
        if part == "body" || part.len() > 64 || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            continue;
        }
        if !path.is_empty() {
            path.push('.');
        }
        path.push_str(&part);
    }
    Some(if path.is_empty() { message.to_owned() } else { format!("{path}: {message}") })
}
/// A `detail` that is a message or a FastAPI validation list, whose first entry is read.
pub(crate) fn detail(reply: &Value) -> Option<String> {
    match reply.get("detail")? {
        Value::Array(entries) => field_error(entries.first()?),
        _ => text(reply, &["detail"]).map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorKind;
    use serde_json::json;

    #[test]
    fn a_plain_reason_is_cleaned_and_shortened() {
        let said = |text: &str| super::said(text, |t| t.contains("key-1234"));
        assert_eq!(said("  The image is too small:\n64 x 64\u{7}  "), "The image is too small: 64 x 64");
        assert_eq!(said("a\u{202E}b"), "ab", "no text direction tricks");
        assert_eq!(said(&"word ".repeat(200)).chars().count(), MAX_CHARS);
        assert_eq!(said(&"é ".repeat(400)).chars().count(), MAX_CHARS, "shortened between characters");
        assert_eq!(said(""), "");
    }

    #[test]
    fn a_reason_that_may_hold_a_secret_is_withheld_whole() {
        let said = |text: &str| super::said(text, |t| t.contains("key-1234"));
        for text in [
            "bad key key-1234",
            "bad key key-\u{0}1234",
            "can't fetch https://cdn.example/x.png?X-Amz-Signature=abc",
            "can't fetch https://cdn.example/x.png?sv=1&sig=abc",
            "can't fetch https://cdn.example/x.png?Expires=1&\nSignature=abc",
            "can't fetch https%3A%2F%2Fcdn.example%2Fx.png%3FSignature%3Dabc",
            "can't fetch cdn.example.test/x.png?sig=abc",
            "bad api_key=abc",
            "got data:image/png;base64,AAAA",
            "Authorization: Bearer abcdef",
            "Signature=abcdef",
            "token eyJhbGciOi.x.y",
            &format!("input {}", "A".repeat(101)),
        ] {
            assert_eq!(said(text), WITHHELD, "{text:?}");
        }
    }

    #[test]
    fn a_link_is_taken_out_and_the_rest_of_the_reason_kept() {
        let said = |text: &str| super::said(text, |t| t.contains("key-1234"));
        for (text, shown) in [
            ("Voice is not supported. See https://docs.example.test/voices for the list.", "Voice is not supported. See (link) for the list."),
            ("Out of credit (HTTPS://example.test/billing?plan=pro).", "Out of credit ((link))."),
            ("see [the docs](https://docs.example.test/a), then retry", "see [the docs]((link)), then retry"),
            ("see www.example.test/a.", "see (link)."),
            ("can't fetch cdn.example.test/x.png?t=private", "can't fetch (link)"),
            ("url=https:\\/\\/cdn.example.test\\/private", "url=(link)"),
            ("a https://a.test/x b https://b.test/y", "a (link) b (link)"),
            ("请参阅https://docs.example.test/声音?t=private。再试一次", "请参阅(link)。再试一次"),
            (&format!("see https://docs.example.test/{} first", "a".repeat(200)), "see (link) first"),
            ("What is 1 + 1? Nobody knows", "What is 1 + 1? Nobody knows"),
        ] {
            assert_eq!(said(text), shown, "{text:?}");
        }
    }

    #[test]
    fn a_long_message_without_spaces_is_shown_when_it_is_not_encoded_data() {
        let said = |text: &str| super::said(text, |_| false);
        let text = "提示词过长请缩短后重试".repeat(15);
        assert_eq!(said(&text), text);
        assert_eq!(said(&format!("{text}{}", "A".repeat(101))), WITHHELD);
    }

    #[test]
    fn a_lost_exchange_names_the_host_but_quotes_nothing_else() {
        let lost = |message: &str, billed: &str| super::lost(ProviderError::new(ErrorKind::Network, message), "Example", billed).message;
        for way in Lost::ALL {
            let said = way.at("api.example.test:8443");
            assert_eq!(lost(&said, ""), said);
            assert_eq!(lost(&said, "it may have been billed"), format!("{said}; it may have been billed"));
        }
        for hidden in ["key-1234", "can't reach https://a.test/x?token=b", "can't reach a.test/x", "can't reach ", "HTTP client: key-1234"] {
            assert_eq!(lost(hidden, "it may have been billed"), "Example transport failed; it may have been billed", "{hidden:?}");
        }
    }

    #[test]
    fn validation_lists_name_the_field() {
        assert_eq!(field_error(&json!({"loc": ["body", "image_size", "width"], "msg": "too large"})).unwrap(), "image_size.width: too large");
        assert_eq!(field_error(&json!({"loc": ["body", 0, "../x"], "msg": "bad"})).unwrap(), "0: bad");
        assert_eq!(field_error(&json!({"msg": "bad"})).unwrap(), "bad");
        assert!(field_error(&json!({"loc": ["body"]})).is_none());
        assert!(field_error(&json!("bad")).is_none());
        assert_eq!(detail(&json!({"detail": [{"loc": ["body", "seed"], "msg": "not a number"}]})).unwrap(), "seed: not a number");
        assert_eq!(detail(&json!({"detail": "slow down"})).unwrap(), "slow down");
        for nothing in [json!({"detail": []}), json!({"detail": " "}), json!({"detail": 7}), json!([]), json!(null)] {
            assert!(detail(&nothing).is_none(), "{nothing}");
        }
        assert!(json(&vec![b' '; MAX_BODY + 1]).is_none());
    }
}
