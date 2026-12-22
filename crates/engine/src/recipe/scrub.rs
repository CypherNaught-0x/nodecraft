//! Takes web addresses, file paths, email addresses and keys out of text a recipe stores. The
//! prompt is the one free text a recipe needs, and people paste into prompts.
//!
//! This goes by how such things look, so it can't promise to catch every one; the preview shows
//! what is left. Where it is in doubt it takes out more: an address or a path goes as a whole,
//! with everything up to the next space, because what follows it (a query, a signature, the rest
//! of a file name) is the part that must not travel. Everything here is linear in the text.

/// What stands where something was taken out.
const GONE: &str = "[removed]";
/// The shortest run of key characters taken for a key when it doesn't start like one.
const KEY_LENGTH: usize = 28;
/// How the keys of common services begin.
const KEY_STARTS: [&str; 14] = ["sk-", "sk_", "pk_", "rk_", "hf_", "r8_", "ghp_", "gho_", "github_pat_", "xai-", "AIza", "AKIA", "ya29.", "eyJ"];
/// The shortest key that starts like one.
const SHORT_KEY: usize = 16;
/// How names end whose value is a secret, written `name=value`, with `_` and `-` left out. Not
/// `key` alone: that is a light.
const SECRET_NAMES: [&str; 13] = [
    "apikey",
    "accesskey",
    "secretkey",
    "privatekey",
    "subscriptionkey",
    "accountkey",
    "token",
    "password",
    "passwd",
    "pwd",
    "secret",
    "signature",
    "credential",
];
/// Endings that make a bare `name.end` a web address or a machine on someone's network. Not `dev`
/// or `ai`, which end the names of models.
const DOMAINS: [&str; 14] = ["com", "org", "net", "edu", "gov", "io", "info", "de", "uk", "eu", "cloud", "local", "internal", "lan"];
/// Endings of the files people point at. A model's file name isn't one: a recipe needs those.
const FILES: [&str; 26] = [
    "png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "heic", "avif", "svg", "psd", "exr", "mp4", "mov", "webm", "mkv", "wav", "mp3", "flac", "txt",
    "json", "pdf", "obj", "glb", "zip",
];
/// Endings of the files models are kept in.
const MODELS: [&str; 6] = ["safetensors", "ckpt", "sft", "gguf", "pth", "pt"];
/// Addresses of files, whose names have spaces like those of any other path.
const FILE_SCHEMES: [&str; 4] = ["file:", "smb:", "afp:", "nfs:"];
/// How many words after a path may still belong to it: a folder's name can have spaces.
const PATH_WORDS: usize = 3;
/// The same for a path that hasn't come to a file yet, when a word further on can only be more of
/// a path ([`goes_on`]), and for one that was opened with a quote, up to the one that closes it.
const LONG_WORDS: usize = 12;

/// `text` with every word that looks like an address, a path or a key replaced, and whether any
/// was. Everything else, spacing included, stays as it is.
pub(super) fn text(text: &str) -> (String, bool) {
    let space = |c: char| c.is_whitespace() || c.is_control();
    let words: Vec<(&str, &str)> = text
        .split_inclusive(space)
        .map(|piece| {
            let word = piece.trim_end_matches(space);
            (word, piece.get(word.len()..).unwrap_or_default())
        })
        .collect();
    let mut out = String::with_capacity(text.len());
    let mut found = false;
    // Words before this one belong to a path that started earlier.
    let mut path_end = 0usize;
    for (at, (word, gap)) in words.iter().enumerate() {
        let start = if at < path_end { Some(Start { at: 0, path: true }) } else { start(word) };
        let cut = start.and_then(|start| Some((start, word.get(..start.at)?, core(word.get(start.at..)?)))).filter(|(_, _, gone)| !gone.is_empty());
        if let Some((start, before, gone)) = cut {
            found = true;
            keys(before, &mut out);
            out.push_str(GONE);
            out.push_str(word.get(before.len().saturating_add(gone.len())..).unwrap_or_default());
            if start.path && at >= path_end {
                path_end = rest_of_path(&words, at, before.chars().next_back());
            }
        } else {
            found |= keys(word, &mut out);
        }
        out.push_str(gap);
    }
    (out, found)
}

/// Where something to take out starts in a word. It goes on to the word's end.
#[derive(Clone, Copy)]
struct Start {
    at: usize,
    path: bool,
}

/// The first word after the path in word `at` that isn't part of it.
fn rest_of_path(words: &[(&str, &str)], at: usize, before: Option<char>) -> usize {
    let mut end = at.saturating_add(1);
    let closer = before.and_then(closer);
    let first = words.get(at).map_or("", |(word, _)| *word);
    // The word that opened the quote closes it too: the path has no spaces.
    if closer.is_some_and(|closer| first.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']']).ends_with(closer)) {
        return end;
    }
    let mut last = first;
    let mut passed = 0usize;
    let mut open = closer;
    // After a mark that closes the quote unless a surer one follows.
    let mut maybe = None;
    let after = end;
    for next in after..words.len() {
        // A path stays on its line.
        if words.get(next.saturating_sub(1)).is_none_or(|(_, gap)| gap.contains(['\n', '\r'])) {
            break;
        }
        let Some((word, _)) = words.get(next) else { break };
        passed = passed.saturating_add(1);
        match open.map_or(Closes::No, |closer| closes(word, closer)) {
            Closes::Yes => return next.saturating_add(1),
            Closes::Maybe if maybe.is_none() => maybe = Some(next.saturating_add(1)),
            _ => {}
        }
        if passed >= LONG_WORDS {
            // No closing quote: as if there were none.
            open = None;
        }
        let near = passed <= PATH_WORDS;
        if open.is_none() && !near && (passed > LONG_WORDS || file(last)) {
            break;
        }
        // `/Users/jane/my cat.png`: the path isn't finished before a file's name.
        if (near && (word.contains(['/', '\\']) || (!file(last) && file(word)))) || (!near && !file(last) && goes_on(word)) {
            end = next.saturating_add(1);
            last = word;
            passed = 0;
        }
    }
    maybe.map_or(end, |maybe| end.max(maybe))
}

/// Whether a word closes a quote.
enum Closes {
    Yes,
    /// If nothing after it does: `24"x36` can be inches, `2020"as` the end of the quote.
    Maybe,
    No,
}

/// Whether `word` holds a mark that closes a quote, and not an apostrophe inside a word. Only the
/// marks that are also apostrophes can be that: `Corp"as` ends the quote.
fn closes(word: &str, closer: &[char]) -> Closes {
    let mut found = Closes::No;
    for (at, mark) in word.match_indices(closer) {
        let goes_on = word.get(at.saturating_add(mark.len())..).is_some_and(|rest| rest.starts_with(joins));
        let number = word.get(..at).is_some_and(|before| before.ends_with(|c: char| c.is_ascii_digit()));
        match mark {
            "'" | "\u{2019}" | "\u{2018}" if goes_on => {}
            "\"" | "\u{201d}" if goes_on && number => found = Closes::Maybe,
            _ => return Closes::Yes,
        }
    }
    found
}

/// Whether `word`, some words after a path, is more of it: `Corp/cat.png`, `Corp/Final`, `Corp/` or
/// a file people point at. `black/white`, `1/2` and `w/` are how prompts are written, and a word
/// that starts a path or an address of its own says nothing about the words before it.
fn goes_on(word: &str) -> bool {
    let word = core(word);
    if word.contains("://") || own_root(word) {
        return false;
    }
    if !word.contains(['/', '\\']) {
        let end = word.rsplit_once('.').filter(|(name, _)| !name.is_empty()).map(|(_, end)| end.to_ascii_lowercase());
        return end.is_some_and(|end| FILES.contains(&end.as_str()) || MODELS.contains(&end.as_str()));
    }
    let folder = |name: &str| name.chars().count() > 2;
    let named = word.split(['/', '\\']).any(|name| folder(name) && name.starts_with(char::is_uppercase));
    file(word) || named || word.strip_suffix(['/', '\\']).is_some_and(folder)
}

/// Whether a path starts in `word` at its root, at the first slash or before it.
fn own_root(word: &str) -> bool {
    let slash = word.find(['/', '\\']).unwrap_or(word.len());
    let mut before = None;
    for (at, c) in word.char_indices().take_while(|(at, _)| *at <= slash) {
        // `(Corp)/a/b` goes on after the bracket.
        let starts = !before.is_some_and(|c| joins(c) || matches!(c, ')' | ']' | '}'));
        if starts && root(word.get(at..).unwrap_or_default(), c, before) {
            return true;
        }
        before = Some(c);
    }
    false
}

/// Whether `word` ends like a file's name. Punctuation after it means a sentence went on.
fn file(word: &str) -> bool {
    let word = core(word);
    word.rsplit_once('.').is_some_and(|(name, end)| {
        !name.is_empty()
            && (2..=11).contains(&end.len())
            && end.bytes().all(|b| b.is_ascii_alphanumeric())
            && end.starts_with(|c: char| c.is_ascii_alphabetic())
    })
}

/// `word` without the marks that close a sentence or a quote.
fn core(word: &str) -> &str {
    word.trim_end_matches([
        ')', ']', '}', '>', '"', '\'', '`', ',', ';', '.', '!', '?', ':', '*', '|', '\u{201d}', '\u{201c}', '\u{2019}', '\u{2018}', '\u{bb}', '\u{ab}',
        '\u{2026}', '\u{3001}', '\u{3002}', '\u{300d}', '\u{300f}', '\u{ff09}', '\u{ff0c}',
    ])
}

/// What closes a quote. German closes with the marks that open one in English.
fn closer(open: char) -> Option<&'static [char]> {
    Some(match open {
        '"' => &['"'],
        '\'' => &['\''],
        '`' => &['`'],
        '\u{201c}' | '\u{201d}' => &['\u{201d}'],
        '\u{201e}' => &['\u{201c}', '\u{201d}'],
        '\u{2018}' | '\u{2019}' => &['\u{2019}'],
        '\u{201a}' => &['\u{2018}', '\u{2019}'],
        '\u{ab}' => &['\u{bb}'],
        '\u{bb}' => &['\u{ab}'],
        '\u{300c}' => &['\u{300d}'],
        '\u{300e}' => &['\u{300f}'],
        _ => return None,
    })
}

/// Whether `c` continues a word written in letters. Scripts without upper and lower case don't
/// put spaces between words, so an address can stand right after one of their letters.
fn joins(c: char) -> bool {
    c.is_numeric() || c.is_lowercase() || c.is_uppercase()
}

/// The first address or path in `word`.
fn start(word: &str) -> Option<Start> {
    // An address wins at the same place: a path goes on over spaces, an address doesn't, unless it
    // is a file's.
    let address = address(word).map(|at| {
        let lower = word.get(at..).unwrap_or_default().chars().take(5).collect::<String>().to_ascii_lowercase();
        Start { at, path: FILE_SCHEMES.iter().any(|scheme| lower.starts_with(scheme)) }
    });
    [address, path(word).map(|at| Start { at, path: true })].into_iter().flatten().min_by_key(|start| start.at)
}

fn address(word: &str) -> Option<usize> {
    let scheme = word.find("://").map(|at| {
        let name = word.get(..at).unwrap_or_default();
        name.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')).len()
    });
    [scheme, named(word), mail(word), host(word), secret(word)].into_iter().flatten().min()
}

/// Addresses that say so without `://`.
fn named(word: &str) -> Option<usize> {
    let slash = word.rfind('/');
    let lower = word.to_ascii_lowercase();
    ["www.", "data:", "mailto:"].iter().filter_map(|name| starts(&lower, name).find(|at| *name != "data:" || slash.is_some_and(|slash| slash > *at))).min()
}

/// Every place `what` stands in `word` without a letter or digit right before it.
fn starts<'a>(word: &'a str, what: &'a str) -> impl Iterator<Item = usize> + 'a {
    word.match_indices(what).map(|(at, _)| at).filter(|at| !word.get(..*at).and_then(|before| before.chars().next_back()).is_some_and(joins))
}

/// `name@host.end`, and a name and password before a host.
fn mail(word: &str) -> Option<usize> {
    let mut from = 0usize;
    for token in word.split_inclusive(edge) {
        let end = from.saturating_add(token.len());
        let user = token.strip_suffix('@').filter(|user| !user.is_empty());
        let host = word.get(end..).unwrap_or_default().split(edge).next().unwrap_or_default();
        let named = host.split_once('.').is_some_and(|(name, rest)| !name.is_empty() && !rest.is_empty());
        if user.is_some() && (named || host.to_ascii_lowercase().starts_with("localhost")) {
            return Some(from);
        }
        from = end;
    }
    None
}

/// `name=value` where the name says the value is secret: where the value starts.
fn secret(word: &str) -> Option<usize> {
    word.match_indices('=').map(|(at, _)| at).find_map(|at| {
        let before = word.get(..at)?;
        let name = before.rsplit(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-')).next()?;
        let name = name.replace(['_', '-'], "").to_ascii_lowercase();
        (name == "sig" || SECRET_NAMES.iter().any(|end| name.ends_with(end))).then(|| at.saturating_add(1))
    })
}

/// A machine's name or number, with a port, a page or an ending that makes it an address.
fn host(word: &str) -> Option<usize> {
    let part = |c: char| joins(c) || matches!(c, '.' | '-');
    let query = word.rfind('=');
    let mut from = 0usize;
    for run in word.split_inclusive(|c| !part(c)) {
        let end = from.saturating_add(run.trim_end_matches(|c| !part(c)).len());
        let name = word.get(from..end).unwrap_or_default();
        let after = word.get(end..).unwrap_or_default();
        let at = from.saturating_add(name.len().saturating_sub(name.trim_start_matches(['.', '-']).len()));
        from = from.saturating_add(run.len());
        if is_host(name.trim_matches(['.', '-']), after, query.is_some_and(|query| query > end)) {
            return Some(at);
        }
    }
    // An address of the newer kind, in the brackets it is written in or alone.
    let mut from = 0usize;
    for token in word.split_inclusive(edge) {
        let number = token.trim_end_matches(edge).split(['/', '%']).next().unwrap_or_default();
        let many = number.bytes().filter(|b| *b == b':').count() > 2 || number.to_ascii_lowercase().starts_with("fe80:");
        if many && number.parse::<std::net::Ipv6Addr>().is_ok() {
            return Some(from);
        }
        from = from.saturating_add(token.len());
    }
    None
}

fn is_host(name: &str, after: &str, query: bool) -> bool {
    let numbers = |name: &str| name.split('.').count() == 4 && name.split('.').all(|n| (1..=3).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()));
    if name.split('-').any(numbers) {
        return true;
    }
    // How many digits stand after a colon, unless they are the start of a number like 1.2.
    let port = after.strip_prefix(':').map_or(0, |rest| {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let next = rest.get(digits..).unwrap_or_default();
        let number = next.strip_prefix('.').is_some_and(|next| next.starts_with(|c: char| c.is_ascii_digit()));
        if number || next.starts_with(joins) { 0 } else { digits }
    });
    let page = after.starts_with('/');
    if name.eq_ignore_ascii_case("localhost") {
        return port > 0 || page;
    }
    let Some((rest, top)) = name.rsplit_once('.') else {
        // `render-box:8188/view`: one word needs a port that can't be a weight or a ratio.
        return port >= 4 && !name.is_empty() && after.get(port.saturating_add(1)..).is_some_and(|page| page.starts_with('/'));
    };
    let label = rest.rsplit('.').next().unwrap_or_default();
    if label.is_empty() || !(2..=24).contains(&top.len()) || !top.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    let known = DOMAINS.contains(&top.to_ascii_lowercase().as_str());
    known || port > 1 || page || (after.starts_with('?') && query)
}

/// Where a file's path starts: at a root, a drive, a home folder or a server's name.
fn path(word: &str) -> Option<usize> {
    let mut before = None;
    let mut first = None;
    for (at, c) in word.char_indices() {
        let rest = word.get(at..).unwrap_or_default();
        if !before.is_some_and(joins) && root(rest, c, before) {
            first = Some(at);
            break;
        }
        before = Some(c);
    }
    // `renders/jane/cat.png`: some folders and a file. Two words with a slash are too common.
    let folders = |token: &str| token.contains('\\') || token.bytes().filter(|b| *b == b'/').count() > 1;
    let mut from = 0usize;
    for token in word.split_inclusive(edge) {
        let name = core(token.trim_end_matches(edge));
        let end = name.rsplit_once('.').map(|(_, end)| end.to_ascii_lowercase());
        let escaped = ["%2f", "%5c"].iter().any(|slash| name.to_ascii_lowercase().contains(slash));
        if escaped || (folders(name) && end.is_some_and(|end| FILES.contains(&end.as_str()))) {
            // A label before the root stays: `ref:/Users/jane/cat.png`.
            let labelled = first.filter(|first| !word.get(from..*first).is_some_and(|label| label.contains(['/', '\\'])));
            return labelled.or(Some(from));
        }
        from = from.saturating_add(token.len());
    }
    first
}

/// Whether `rest`, which starts with `c` and follows `before`, starts at the root of a path.
fn root(rest: &str, c: char, before: Option<char>) -> bool {
    // A folder's name of at least `long` bytes, up to the next slash of the same kind.
    let folder = |slash: char, long: usize| {
        rest.get(1..).and_then(|rest| rest.split_once(slash)).is_some_and(|(name, _)| {
            // Right after a letter of a script without spaces, only a plain name counts.
            let plain = before.is_none_or(|c| !c.is_alphabetic()) || name.is_ascii();
            plain && name.len() >= long && name.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '~' | '$' | '%' | '@'))
        })
    };
    match c {
        '/' => folder('/', 1),
        // `\n\n` is how a line break is written, not a folder.
        '\\' => folder('\\', 2) || rest.strip_prefix("\\\\").is_some_and(|rest| rest.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '?' | '.'))),
        '~' => {
            let name = rest.get(1..).unwrap_or_default();
            let after = name.trim_start_matches(|c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
            after.starts_with(['/', '\\']) && !name.starts_with(|c: char| c.is_numeric())
        }
        '.' => rest.starts_with("../") || rest.starts_with("..\\"),
        '%' => {
            let name = rest.get(1..).unwrap_or_default();
            let after = name.trim_start_matches(|c: char| c.is_ascii_uppercase() || c == '_');
            after.len() < name.len() && after.starts_with('%')
        }
        '$' => ["$HOME", "${HOME", "$env:"].iter().any(|start| rest.starts_with(start)),
        _ => {
            let bytes = rest.as_bytes();
            let named = matches!(bytes, [b'f' | b'F', b'i' | b'I', b'l' | b'L', b'e' | b'E', b':', b'/' | b'\\', ..]);
            named || matches!(bytes, [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic())
        }
    }
}

/// The marks that end a key or stand between the parts of an address.
fn edge(c: char) -> bool {
    matches!(c, '"' | '\'' | '`' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '|' | '=' | '&' | '*' | '@' | '#')
        || matches!(c, '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{ab}' | '\u{bb}')
        || matches!(c, '\u{3001}' | '\u{3002}' | '\u{300c}' | '\u{300d}' | '\u{300e}' | '\u{300f}' | '\u{ff08}' | '\u{ff09}' | '\u{ff0c}' | '\u{ff1a}')
}

/// Appends `text` with its keys taken out, and says whether there were any.
fn keys(text: &str, out: &mut String) -> bool {
    let mut found = false;
    for piece in text.split_inclusive(edge) {
        let word = piece.trim_end_matches(edge);
        let from = if key(word) {
            Some(0)
        } else {
            KEY_STARTS.iter().flat_map(|start| starts(word, start)).filter(|at| word.len().saturating_sub(*at) >= SHORT_KEY).min()
        };
        match from.and_then(|from| word.get(..from)) {
            Some(before) => {
                found = true;
                out.push_str(before);
                out.push_str(GONE);
                out.push_str(word.get(core(word).len()..).unwrap_or_default());
            }
            None => out.push_str(word),
        }
        out.push_str(piece.get(word.len()..).unwrap_or_default());
    }
    found
}

/// A long run of letters and digits.
fn key(word: &str) -> bool {
    // A checkpoint's file name is long and full of digits.
    if word.rsplit_once('.').is_some_and(|(_, end)| MODELS.contains(&end)) {
        return false;
    }
    let word = word.trim_end_matches(['.', ':', '!', '?']);
    let plain = word.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'+' | b'/'));
    word.len() >= KEY_LENGTH && plain && word.bytes().filter(u8::is_ascii_digit).count() >= 3 && word.bytes().any(|b| b.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_paths_and_keys_are_taken_out_wherever_they_stand() {
        // Built here, so no scanner takes the test for a leaked key.
        let secret = format!("{}{}", "sk-", "a1b2c3d4".repeat(4));
        let service = format!("0f8fad5b-d9cb-469f-a165-70867728950e:{}", "9c".repeat(16));
        for bad in [
            "https://example.com/a?b=c",
            "HTTP://EXAMPLE.COM",
            "www.example.com",
            "example.com/private/pic.png",
            "localhost:8188",
            "192.168.1.20:8188/view",
            "data:image/png;base64",
            "jane.doe@example.com",
            "/Users/jane/Pictures/cat.png",
            "~/secret.png",
            "../up.png",
            "C:\\Users\\jane\\cat.png",
            "d:/work/cat.png",
            "\\\\server\\share\\cat.png",
            "file:///tmp/x",
            secret.as_str(),
            service.as_str(),
        ] {
            for (before, after) in [("", ""), ("a cat like ", ", at night"), ("(", ")"), ("\"", "\"\nand a dog"), ("ref=", "")] {
                let (text, found) = text(&format!("{before}{bad}{after}"));
                assert!(found, "{bad}");
                assert!(text.starts_with(&format!("{before}{GONE}")), "{bad}: {text}");
                assert!(!text.contains("jane") && !text.contains("example") && !text.contains(&secret) && !text.contains("9c9c"), "{text}");
            }
        }
        assert_eq!(text("see /Users/jane doe/my pics/cat.png please").0, "see [removed] [removed] [removed] please");
    }

    #[test]
    fn ordinary_prompts_stay_exactly_as_written() {
        for good in [
            "",
            "a red chair, 35mm photo; black/white, 1/2 light (soft)",
            "Tilt 3:4 — größe \u{1f600}\n\n  /imagine nothing",
            "ratio 16:9 and/or 21:9, f/1.8, 24fps.",
            "a sign that says \"Hello, World!\" at 10:30",
            "supercalifragilisticexpialidocious-looking creature v2.0",
            "<lora:detail:0.8> (masterpiece:1.2), [bad:good:0.5]",
            "email me @ noon",
            "anamorphic 2.39:1 frame",
            "sd_xl_base_1.0_0.9vae_fp16_2024.safetensors",
            "SDXL/sd_xl_base_1.0.safetensors",
            "flux.dev look, FLUX.1-dev, hot dog::2 face::1",
            "<lora:add.detail:1> (soft.light:1.2) (secret:1.3)",
            "key=soft, ~3/4 view, w/ hat, e.g. a 3.5mm lens",
            "a fox,\\n\\na dog \\(standing\\)",
            "on 22.12.2026 at 100%, @someone #fox",
            "red/green/blue \u{8d64}/\u{9752}/\u{767d} gro\u{df}/klein/x",
        ] {
            assert_eq!(text(good), (good.to_owned(), false));
        }
    }

    /// The secret part of an address comes last: the whole output is compared, so nothing of it can
    /// stay behind unseen.
    #[test]
    fn an_address_goes_with_everything_attached_to_it() {
        for (written, kept) in [
            ("see https://host.example/share?user=jane&token=hunter2 now", "see [removed] now"),
            ("https://f.example/a.png?sig=Zm9vYmFy&exp=1", "[removed]"),
            ("https://example.com/a?b=c", "[removed]"),
            ("like (https://h.example/a_(1),b;c?q=(x)&t=1), at night", "like ([removed]), at night"),
            ("ref:https://h.example/?t=1", "ref:[removed]"),
            ("[fox](https://h.example/?t=1).", "[fox]([removed])."),
            ("\"https://h.example/?a=\"b\"c\"", "\"[removed]\""),
            ("\u{732b}https://h.example/?t=1 \u{732b}", "\u{732b}[removed] \u{732b}"),
            ("//cdn.h.example/a?t=1", "/[removed]"),
            ("www.h.example?u=jane&t=1", "[removed]"),
            ("h.example/a?u=jane,doe&t=1", "[removed]"),
            ("h.example?u=jane&t=1", "[removed]"),
            ("see example.com, or Example.ORG.", "see [removed], or [removed]."),
            ("nas.local", "[removed]"),
            ("localhost:8188/view?filename=a.png&t=1", "[removed]"),
            ("http=localhost/view?t=1", "http=[removed]"),
            ("render-box:8188/view?t=1", "[removed]"),
            ("192.168.1.20", "[removed]"),
            ("on 192.168.1.20.", "on [removed]."),
            ("ip:10.0.0.7:8188/view?t=1", "ip:[removed]"),
            ("[2001:db8:0:1::7]:8188/a?t=1", "[[removed]"),
            ("fe80::1", "[removed]"),
            ("data:image/png;base64,iVBORw0KGgo=", "[removed]"),
            ("mail jane.doe@h.example?subject=a=b!", "mail [removed]!"),
            ("ssh://jane:pw@h.example:22/x,y", "[removed]"),
            ("jane:pw@localhost", "[removed]"),
            ("https%3A%2F%2Fh.example%2F%3Ft%3D1", "[removed]"),
            ("?user=x&access_token=hunter2&y=1", "?user=x&access_token=[removed]"),
            ("API_KEY=hunter2", "API_KEY=[removed]"),
            ("X-Amz-Signature=ab,c", "X-Amz-Signature=[removed]"),
        ] {
            assert_eq!(text(written), (kept.to_owned(), true), "{written}");
        }
    }

    #[test]
    fn a_path_is_found_behind_a_label_a_mark_or_a_quote() {
        for (written, kept) in [
            ("ref:/Users/jane/cat.png", "ref:[removed]"),
            ("image:C:\\Users\\jane\\cat.png", "image:[removed]"),
            ("@/Users/jane/cat.png", "@[removed]"),
            ("#/Users/jane/cat.png", "#[removed]"),
            ("**/Users/jane/cat.png**", "**[removed]**"),
            ("\u{2018}/Users/jane/cat.png\u{2019}", "\u{2018}[removed]\u{2019}"),
            ("\u{ab}/Users/jane/cat.png\u{bb} here", "\u{ab}[removed]\u{bb} here"),
            ("\u{753b}\u{50cf}/Users/jane/cat.png", "\u{753b}\u{50cf}[removed]"),
            ("\u{753b}\u{50cf}\u{ff1a}C:\\jane\\cat.png", "\u{753b}\u{50cf}\u{ff1a}[removed]"),
            ("/Users/jane/a=b,c(1).png", "[removed]"),
            ("ref:~/jane.png", "ref:[removed]"),
            ("~jane/cat.png", "[removed]"),
            ("ref:../jane.png", "ref:[removed]"),
            ("./jane/cat.png", ".[removed]"),
            ("ref:\\\\server\\jane", "ref:[removed]"),
            ("\\Users\\jane", "[removed]"),
            ("file:/jane", "[removed]"),
            ("%APPDATA%\\jane", "[removed]"),
            ("${HOME}/jane", "[removed]"),
            ("Users\\jane\\cat.png", "[removed]"),
            ("Users/jane/cat.PNG", "[removed]"),
            ("path=%2FUsers%2Fjane", "path=[removed]"),
            // A name with spaces, up to where the path must have ended.
            ("/Users/jane/My Cats of Jane/a.png, at night", "[removed] [removed] [removed] [removed], at night"),
            ("/Users/jane/my cat.png at night", "[removed] [removed] at night"),
            ("\"/Users/jane/my secret project\" at night", "\"[removed] [removed] [removed]\" at night"),
            ("'/Users/jane/cat.png' and 'my dog'", "'[removed]' and 'my dog'"),
            ("\"/Users/jane/Acme Corp\"as a poster", "\"[removed] [removed] a poster"),
            ("\u{201c}/Users/jane/Acme Corp\u{201d}as a poster", "\u{201c}[removed] [removed] a poster"),
            // German closes with the mark that opens in English.
            ("\u{201e}/Users/jane/Acme Corp\u{201c} als Poster", "\u{201e}[removed] [removed]\u{201c} als Poster"),
            ("\u{201a}/Users/jane/Acme Corp\u{2018} als Poster", "\u{201a}[removed] [removed]\u{2018} als Poster"),
            // What may be an inch mark in a folder's name closes the quote only if nothing after it does.
            ("\"/Users/jane/Acme Corp 2020\"as a poster", "\"[removed] [removed] [removed] a poster"),
            ("\u{201c}/Users/jane/Acme Corp 2020\u{201d}as a poster", "\u{201c}[removed] [removed] [removed] a poster"),
            ("\"/Users/jane/Print 24\"x36 Acme Corp/secret.png\" as a poster", "\"[removed] [removed] [removed] [removed]\" as a poster"),
            ("'/Users/jane/Jane's cats of 2020' at night", "'[removed] [removed] [removed] [removed]' at night"),
            ("\"/Users/jane/x and a dog\nat night, 1/2 light", "\"[removed] and a dog\nat night, 1/2 light"),
        ] {
            assert_eq!(text(written), (kept.to_owned(), true), "{written}");
        }
    }

    /// Folder and file names of many words, and the addresses of files.
    #[test]
    fn a_path_goes_to_its_end_over_many_spaces() {
        let gone = |words: usize| vec![GONE; words].join(" ");
        for (written, words, after) in [
            ("file:///Users/jane/Acme Corp/cat.png", 2, ""),
            ("FILE://nas/Acme Corp/my cat.png, at night", 3, ", at night"),
            ("smb://nas/Client Work for Acme Corp/cat.png at night", 5, " at night"),
            ("/Users/jane/Client Work for Acme Corp/cat.png at night", 5, " at night"),
            ("/Users/jane/Client Work for Acme Corp/Final Renders/cat.png at night", 6, " at night"),
            ("/Users/jane/Client Work for Acme Corp/Final at night", 5, " at night"),
            ("/Users/jane/Client Work for Acme Corp/ at night", 5, " at night"),
            ("/Users/jane/work for the acme corp/cat.png at night", 5, " at night"),
            ("C:\\Users\\jane\\Client Work for Acme Corp\\cat.png at night", 5, " at night"),
            ("/Users/jane/my very best holiday cat picture.png at night", 6, " at night"),
            ("/models/the secret model of Acme Corp.safetensors, soft light", 6, ", soft light"),
            ("/Users/jane/The Work for (Acme)/a/cat.png at night", 4, " at night"),
            // A path that has come to its file is over, and what comes next is the prompt again.
            ("/Users/jane/cat.png as a poster for the Black/White film fox.png", 1, " as a poster for the Black/White film fox.png"),
            // Ordinary slashes after a folder.
            ("/Users/jane/refs as a soft black/white photo, 1/2 light, w/ hat", 1, " as a soft black/white photo, 1/2 light, w/ hat"),
            ("/Users/jane/refs is where the moody B/W light comes from", 1, " is where the moody B/W light comes from"),
        ] {
            assert_eq!(text(written), (format!("{}{after}", gone(words)), true), "{written}");
        }
        for (written, kept) in [
            ("\"file:///Users/jane/my secret project\" at night", "\"[removed] [removed] [removed]\" at night"),
            ("'/Users/jane/Acme Corp's work/for them' at night", "'[removed] [removed] [removed] [removed]' at night"),
            // Another path further on is taken out by itself, not with all the words between.
            ("/Users/jane/refs is where the fox comes from, not /Users/bob/dog.png", "[removed] is where the fox comes from, not [removed]"),
            ("/Users/jane/refs is where the fox comes from, not https://h.example/dog.png", "[removed] is where the fox comes from, not [removed]"),
        ] {
            assert_eq!(text(written), (kept.to_owned(), true), "{written}");
        }
    }

    #[test]
    fn a_key_is_found_behind_a_label() {
        let short = format!("{}{}", "sk-", "a1b2c3d4e5f6g7");
        assert_eq!(text(&format!("key:{short}, a fox")), ("key:[removed], a fox".to_owned(), true));
        assert_eq!(text(&format!("({short}).")), ("([removed]).".to_owned(), true));
        assert_eq!(text(&format!("x&k={}.", "a1".repeat(20))), ("x&k=[removed].".to_owned(), true));
    }

    /// A long prompt of nothing but beginnings must not take long: each is looked at once, so four
    /// times the text takes about four times as long, and never sixteen. Both times are taken one
    /// after the other, and again when they don't fit, so that a busy computer doesn't decide.
    #[test]
    fn long_and_odd_text_is_an_answer_at_once() {
        let time = |part: &str, times: usize| {
            let long = part.repeat(times);
            let begun = std::time::Instant::now();
            let _ = text(&long);
            begun.elapsed()
        };
        for part in [
            "~",
            "/",
            "\\",
            "/a/b ",
            "/a/b x ",
            "/a/b x x x X/a",
            "a.",
            "a@",
            "@",
            "=",
            "data:",
            "www",
            "://",
            "/a",
            "%A",
            "$",
            ":",
            "\"/a/b ",
            "a:",
            ".",
            "..",
            "token=",
            "1.",
            "\u{732b}",
            "\u{0}",
        ] {
            let mut taken = Vec::new();
            let linear = (0..4).any(|_| {
                let (short, long) = (time(part, 25_000), time(part, 100_000));
                taken.push((short, long));
                long < short * 10 && long < std::time::Duration::from_secs(20)
            });
            assert!(linear, "{part:?}: {taken:?}");
        }
    }
}
