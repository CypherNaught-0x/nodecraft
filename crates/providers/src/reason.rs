//! What a provider said went wrong, made safe to show.
//!
//! A provider's words tell a person what to change, but they are untrusted: they may repeat the
//! key, a signed link or the request. Every adapter passes them through [`said`].
use serde_json::Value;

/// Shown in place of a message that may hold a credential or a link.
pub(crate) const WITHHELD: &str = "(message withheld)";
/// Most characters of a provider's message that are shown.
const MAX_CHARS: usize = 300;
/// Longest run of characters without a space. Nothing a person reads is this long; an encoded
/// file or a token is.
const MAX_WORD: usize = 100;
/// Most error-reply bytes read for a reason.
const MAX_BODY: usize = 64 * 1024;

/// `text` cleaned and shortened, or [`WITHHELD`] when it may hold a secret: `leaks` finds the
/// adapter's own credentials in it, or it has a link (whose query may be a signature), a token or
/// encoded data. The whole message is withheld, since cutting out part of it could miss some.
pub(crate) fn said(text: &str, leaks: impl Fn(&str) -> bool) -> String {
    let invisible = |c: char| matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}');
    let clean: String = text.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| !c.is_control() && !invisible(*c)).collect();
    // The cleaned text is checked too: a control character inside a key must not hide it.
    if leaks(text) || leaks(&clean) || holds_link_or_token(&clean) {
        return WITHHELD.into();
    }
    clean.trim().chars().take(MAX_CHARS).collect()
}
fn holds_link_or_token(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["://", "www.", "base64,", "bearer ", "signature=", "token=", "key=", "x-amz-", "x-goog-"].iter().any(|mark| lower.contains(mark))
        // The start of every signed web token.
        || text.contains("eyJ")
        // A link's query, even when the link leaves out its scheme.
        || text.split(' ').any(|word| word.chars().nth(MAX_WORD).is_some() || word.split_once('?').is_some_and(|(_, query)| query.contains('=')))
}
/// `what`, then the reason when there is one.
pub(crate) fn because(what: &str, why: &str) -> String {
    if why.is_empty() { what.to_owned() } else { format!("{what}: {why}") }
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
            "can't fetch HTTPS://cdn.example/x.png",
            "see www.example.test",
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
