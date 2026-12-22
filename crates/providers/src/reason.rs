//! What a provider said went wrong, made safe to show.
//!
//! A provider's words tell a person what to change, but they are untrusted: they may repeat the
//! key, a signed link or the request. Every adapter passes them through [`said`].
use crate::http::Lost;
use crate::{ErrorKind, ProviderError};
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
    if clean.split(|c: char| !c.is_ascii_graphic()).any(|run| run.len() > MAX_WORD) || wrapped_data(&clean) {
        return WITHHELD.into();
    }
    clean.trim().chars().take(MAX_CHARS).collect()
}
/// Whether `text` has encoded data broken into lines, as base64 often is: words that each fit
/// [`MAX_WORD`] but follow one another and are longer than it together.
fn wrapped_data(text: &str) -> bool {
    let encodes = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '-' | '_');
    let mut run = 0usize;
    for word in text.split_whitespace() {
        let word = word.trim_matches(|c| !encodes(c));
        run = if word.len() >= 20 && word.chars().all(encodes) { run.saturating_add(word.len()) } else { 0 };
        if run > MAX_WORD {
            return true;
        }
    }
    false
}
/// Whether `text` repeats `secret`: whole, a piece of it, or shortened the way services echo a key
/// they refuse (`sk-ab***wxyz`, "the key ending in wxyz").
pub(crate) fn repeats(text: &str, secret: &str) -> bool {
    /// Characters of a piece that can't be there by chance.
    const PIECE: usize = 8;
    if secret.is_empty() {
        return false;
    }
    if text.contains(secret) {
        return true;
    }
    // A piece of a short secret could be an ordinary word.
    if secret.len() < 2 * PIECE {
        return false;
    }
    // Issuers start their keys with public words such as `sk-ant-api03-`, which a message may name.
    let public = secret.bytes().take(16).rposition(|b| matches!(b, b'-' | b'_')).map_or(0, |at| at.saturating_add(1));
    let random = |piece: &[u8]| piece.iter().any(|b| b.is_ascii_digit() || b.is_ascii_uppercase());
    let pieces: std::collections::HashSet<&[u8]> = secret.as_bytes().get(public..).unwrap_or_default().windows(PIECE).filter(|piece| random(piece)).collect();
    if text.as_bytes().windows(PIECE).any(|piece| pieces.contains(piece)) {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    let about_a_key = ["key", "token", "secret", "credential"].iter().any(|word| lower.contains(word));
    // A run of `x` hides characters as stars do.
    let text = text.replace("xxxx", "****").replace("XXXX", "****");
    let hides = |c: Option<char>, next: Option<char>| match c {
        Some('…' | '•' | '●') => true,
        Some('*' | '.') => c == next,
        _ => false,
    };
    let mut rest = text.as_str();
    while let Some(at) = rest.find(is_key_char) {
        let (before, tail) = rest.split_at_checked(at).unwrap_or_default();
        let (word, after) = tail.split_at_checked(tail.find(|c| !is_key_char(c)).unwrap_or(tail.len())).unwrap_or_default();
        rest = after;
        let (mut before, mut after) = (before.chars().rev(), after.chars());
        let shown = if hides(after.next(), after.next()) { 1 } else { 4 };
        if secret.starts_with(word) && word.len() >= public.saturating_add(shown) && (shown == 1 || about_a_key) {
            return true;
        }
        // What is left of a run of `x` whose length isn't a multiple of four.
        let word = word.trim_start_matches(['x', 'X']);
        let shown = if hides(before.next(), before.next()) { 2 } else { 4 };
        if secret.ends_with(word) && word.len() >= shown && (shown == 2 || about_a_key) {
            return true;
        }
    }
    false
}
fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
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
/// Where the first link in `word` starts: at its scheme, at `www.`, at its host's name when a path
/// follows it, or, for one with only a query, at the first character that could belong to it.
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
    marks.min().map(|(_, start)| start).into_iter().chain(host_start(&lower)).min()
}
/// Where a link without a scheme starts in `lower`: a host's name with a path after it, such as
/// `cdn.example.test/private/x.png`. `image/png`, `and/or` and `1.5/2` name no host.
fn host_start(lower: &str) -> Option<usize> {
    let name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    let start = |end: usize| lower.get(..end).map(|before| before.trim_end_matches(name).len());
    let slashes = lower.match_indices('/').chain(lower.match_indices("%2f"));
    slashes
        .filter_map(|(slash, mark)| {
            let path = lower.get(slash.checked_add(mark.len())?..)?;
            // JSON may escape a slash.
            let mut end = lower.get(..slash)?.trim_end_matches('\\').len();
            let mut at = start(end)?;
            if lower.get(at..end)?.bytes().all(|b| b.is_ascii_digit()) && lower.get(..at)?.ends_with(':') {
                // That was a port.
                end = at.checked_sub(1)?;
                at = start(end)?;
            }
            is_host(lower.get(at..end)?, path).then_some(at)
        })
        .min()
}
/// Whether `host` before `/path` is one: `localhost`, an address, or labels ending in letters.
fn is_host(host: &str, path: &str) -> bool {
    if !path.starts_with(|c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~' | '%')) {
        return false;
    }
    let labels = host.split('.').count();
    let last = host.rsplit('.').next().unwrap_or_default();
    if host == "localhost" || labels == 4 && host.split('.').all(|part| part.parse::<u8>().is_ok()) {
        return true;
    }
    if labels < 2 || host.split('.').any(str::is_empty) || last.len() < 2 || !(last.bytes().all(|b| b.is_ascii_alphabetic()) || last.starts_with("xn--")) {
        return false;
    }
    // `node.js/python` looks like a host too, so two labels before a plain word need a well-known end.
    let word = path.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
    labels > 2
        || !word.bytes().all(|b| b.is_ascii_alphabetic())
        || matches!(last, "com" | "net" | "org" | "io" | "ai" | "app" | "dev" | "co" | "cloud" | "example" | "test")
}
/// A failed exchange with `service` as an adapter reports it: how the connection failed when the
/// transport said so in its own words, which name only the host, then `billed`. Any other text
/// could quote a link or a key, so it is left out.
pub(crate) fn lost(error: ProviderError, service: &str, billed: &str) -> ProviderError {
    let what = if Lost::said(&error.message) {
        error.message
    } else if error.kind == ErrorKind::TooLarge {
        format!("the reply from {service} is larger than NodeCraft reads")
    } else {
        format!("{service} transport failed")
    };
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
    fn encoded_data_broken_into_lines_is_withheld() {
        let said = |text: &str| super::said(text, |_| false);
        // 76 columns is MIME's width, 64 is PEM's.
        for width in [76, 64, 40] {
            let line = "iVBORw0KGgoAAAANSUhEUgAA+/8B".repeat(4).get(..width).unwrap().to_owned();
            for (open, end) in [("", "\n"), ("", "\r\n"), ("\"", " ")] {
                let text = format!("can't read image {open}{}", [line.as_str(); 4].join(end));
                assert_eq!(said(&text), WITHHELD, "{width} {end:?}");
            }
        }
        // Long names and one checksum are ordinary.
        for text in [
            "black-forest-labs/flux-1.1-pro-ultra-finetuned doesn't support negative_prompt_strength_multiplier",
            "checksum 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08 doesn't match the file",
        ] {
            assert_eq!(said(text), text);
        }
    }

    #[test]
    fn a_shortened_key_is_found_and_ordinary_words_are_not() {
        let key = "sk-ant-api03-Qm7xT2vLr9KpZ4bWn8Yc";
        for text in [
            "Incorrect API key provided: sk-ant-api03-Qm7***8Yc.",
            "Incorrect API key provided: sk-ant-api03-Q*****************Yc",
            "bad key sk-ant-api03-Qm...n8Yc",
            "bad key sk-ant-api03-Qm…",
            "bad key …8Yc",
            "bad key ••••8Yc",
            "bad key sk-ant-api03-QmXXXXXXXXXn8Yc",
            "bad key sk-ant-api03-Qmxxxxxxn8Yc",
            "no such key: sk-ant-api03-Qm7x",
            "the key ending in n8Yc is disabled",
            "bad key sk-ant-api03-Qm7xT2vLr9Kp",
            "bad value T2vLr9Kp",
            key,
        ] {
            assert!(repeats(text, key), "{text:?}");
            assert_eq!(super::said(text, |t| repeats(t, key)), WITHHELD);
        }
        for text in [
            "Use a key that starts with sk-ant-api03-.",
            "Anthropic keys look like sk-ant-api03-...",
            "Invalid API key provided",
            "The image is too large... try again",
            "width must be a multiple of 8, got 1023",
            "",
        ] {
            assert!(!repeats(text, key), "{text:?}");
            assert_eq!(super::said(text, |t| repeats(t, key)), text);
        }
        // Words a person chose, and secrets too short to have telling pieces, only count whole.
        assert!(!repeats("the production server is down", "my-company-production-secret"));
        assert!(!repeats("wrong password", "password1"));
        assert!(repeats("wrong password1", "password1"));
        assert!(!repeats("anything", ""));
        for odd in ["…", "é***ü", "sk-ant-api03-é", "****", "xxxx", "\u{1F511}…\u{1F511}"] {
            assert!(!repeats(odd, key), "{odd:?}");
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
            ("can't fetch cdn.example.test/private/x.png.", "can't fetch (link)."),
            ("can't fetch \"storage.googleapis.com/bucket/x.png\"", "can't fetch \"(link)\""),
            ("image_url:cdn.example.test:8443/private", "image_url:(link)"),
            ("can't fetch cdn.example.test\\/private", "can't fetch (link)"),
            ("can't fetch cdn.example.test%2Fprivate%2Fx.png", "can't fetch (link)"),
            ("can't fetch 10.0.0.5:8188/view, sorry", "can't fetch (link), sorry"),
            ("can't fetch localhost:8188/view", "can't fetch (link)"),
            ("see example.com/billing", "see (link)"),
        ] {
            assert_eq!(said(text), shown, "{text:?}");
        }
    }

    #[test]
    fn words_with_slashes_and_dots_are_not_links() {
        let said = |text: &str| super::said(text, |_| false);
        for text in [
            "image/png isn't supported; use image/jpeg and/or image/webp",
            "size must be 1024/1024 or 16:9/9:16, got 1.5/2.0",
            "fal-ai/flux-pro/v1.1 has no such input",
            "body.input.image: must be a PNG, e.g. a.png",
            "publishers/google/models/veo-3.1-generate-001 wasn't found",
            "messages.0.content.1/image: too large",
            "use the Node.js/Python client",
            "step 3/10 failed: n/a",
            "api.example.test is down",
        ] {
            assert_eq!(said(text), text);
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
        // The connection was fine; the reply was too much to read.
        let large = super::lost(ProviderError::new(ErrorKind::TooLarge, "key-1234"), "Example", "it may have been billed");
        assert_eq!(large.to_string(), "too large: the reply from Example is larger than NodeCraft reads; it may have been billed");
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
