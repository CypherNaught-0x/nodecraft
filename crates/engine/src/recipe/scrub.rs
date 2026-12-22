//! Takes web addresses, file paths, email addresses and keys out of text a recipe stores. The
//! prompt is the one free text a recipe needs, and people paste into prompts.

/// What stands where something was taken out.
const GONE: &str = "[removed]";
/// The shortest run of key characters taken for a key when it doesn't start like one.
const KEY_LENGTH: usize = 28;
/// How the keys of common services begin.
const KEY_STARTS: [&str; 14] = ["sk-", "sk_", "pk_", "rk_", "hf_", "r8_", "ghp_", "gho_", "github_pat_", "xai-", "AIza", "AKIA", "ya29.", "eyJ"];

/// `text` with every word that looks like an address, a path or a key replaced, and whether any
/// was. Everything else, spacing included, stays as it is.
pub(super) fn text(text: &str) -> (String, bool) {
    let mut out = String::with_capacity(text.len());
    let mut found = false;
    // How many more words may still belong to a path with spaces in it.
    let mut in_path = 0u8;
    for piece in text.split_inclusive(edge) {
        let word = piece.trim_end_matches(edge);
        let rest = piece.get(word.len()..).unwrap_or_default();
        let path = path(word);
        let more = in_path > 0 && word.contains(['/', '\\']);
        if path || more {
            in_path = 3;
        } else if !word.is_empty() {
            in_path = in_path.saturating_sub(1);
        }
        if path || more || address(word) || key(word) {
            found = true;
            out.push_str(GONE);
        } else {
            out.push_str(word);
        }
        out.push_str(rest);
    }
    (out, found)
}

/// Where a word ends: spaces, and the marks that surround an address in a sentence.
fn edge(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(c, '"' | '\'' | '`' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '|' | '=' | '\u{201c}' | '\u{201d}')
}

fn address(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    let mail = lower.split_once('@').is_some_and(|(user, host)| !user.is_empty() && host.contains('.'));
    let port = lower.rsplit_once(':').is_some_and(|(host, port)| {
        // A ratio (2.39:1) has a dot and a colon too.
        let named = host.contains('.') && host.bytes().any(|b| b.is_ascii_alphabetic());
        (host == "localhost" || named || host.matches('.').count() == 3)
            && port.split('/').next().is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    });
    lower.contains("://")
        || lower.starts_with("www.")
        || (lower.starts_with("data:") && lower.contains('/'))
        || lower.starts_with("mailto:")
        || mail
        || port
        || domain(&lower)
}

/// `name.tld/path`: an address written without its scheme.
fn domain(word: &str) -> bool {
    let Some((host, _)) = word.split_once('/') else { return false };
    let mut parts = host.rsplit('.');
    let top = parts.next().unwrap_or_default();
    (2..=24).contains(&top.len())
        && top.bytes().all(|b| b.is_ascii_lowercase())
        && parts.next().is_some_and(|name| name.len() > 1 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

fn path(word: &str) -> bool {
    let drive = matches!(word.as_bytes(), [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic());
    let absolute = word.starts_with('/') && word.get(1..).is_some_and(|rest| rest.contains('/'));
    let named = ["~/", "~\\", "\\\\", "../", "..\\", "file:", "%USERPROFILE%", "$HOME"].iter().any(|start| word.starts_with(start));
    drive || absolute || named
}

fn key(word: &str) -> bool {
    // A checkpoint's file name is long and full of digits.
    if [".safetensors", ".ckpt", ".sft", ".gguf", ".pth", ".pt"].iter().any(|end| word.ends_with(end)) {
        return false;
    }
    let word = word.trim_end_matches(['.', ':', '!', '?']);
    if KEY_STARTS.iter().any(|start| word.starts_with(start)) && word.len() >= 16 {
        return true;
    }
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
        ] {
            assert_eq!(text(good), (good.to_owned(), false));
        }
    }
}
