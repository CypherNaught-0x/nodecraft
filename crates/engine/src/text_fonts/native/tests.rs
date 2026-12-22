use super::*;

static LATO: &[u8] = include_bytes!("../../../../../assets/fonts/Lato-Regular.ttf");

/// Lato under another family name of the same length, in every place its tables hold it.
fn renamed(to: &str) -> Vec<u8> {
    let mut bytes = LATO.to_vec();
    let wide = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    for (from, to) in [(wide("Lato"), wide(to)), (b"Lato".to_vec(), to.as_bytes().to_vec())] {
        let mut at = 0;
        while let Some(found) = bytes[at..].windows(from.len()).position(|w| w == from) {
            bytes[at + found..at + found + from.len()].copy_from_slice(&to);
            at += found + from.len();
        }
    }
    bytes
}

fn installed(files: &[(&str, &[u8])]) -> (tempfile::TempDir, SystemFonts) {
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in files {
        std::fs::write(dir.path().join(name), bytes).unwrap();
    }
    let mut db = Database::new();
    db.load_fonts_dir(dir.path());
    let fonts = SystemFonts::of(db);
    (dir, fonts)
}

#[test]
fn a_character_gets_the_same_installed_font_whatever_the_disk_lists_first() {
    // Named so the directory lists them in one order and their families sort in the other.
    let (zeta, beta) = (renamed("Zeta"), renamed("Beta"));
    let (_dir, fonts) = installed(&[("a.ttf", &zeta), ("b.ttf", &beta), ("broken.ttf", &LATO[..400]), ("not.ttf", b"no font")]);
    for _ in 0..2 {
        let found = fonts.find("\u{416}", "\u{416}").unwrap();
        assert_eq!((found.name.as_str(), found.index, found.data.len()), ("Beta", 0, LATO.len()));
    }
    assert!(fonts.find("\u{3053}", "\u{3053}").is_none(), "none has it");
    assert!(fonts.find("\u{3053}", "\u{3053}").is_none(), "and none is remembered");
    let (_dir, none) = installed(&[]);
    assert!(none.find("x", "x").is_none());
}

#[test]
fn a_font_removed_since_it_was_listed_is_a_missing_character_not_a_failure() {
    let (dir, fonts) = installed(&[("a.ttf", &renamed("Zeta"))]);
    drop(dir);
    assert!(fonts.find("\u{416}", "\u{416}").is_none());
}

#[test]
fn shared_characters_take_the_language_of_the_text_around_them() {
    assert_eq!(language("\u{6f22}", "\u{6f22}\u{5b57}"), "Hani");
    assert_eq!(language("\u{6f22}", "\u{6f22}\u{5b57}\u{3067}\u{3059}"), "Hira", "kana: Japanese");
    assert_eq!(language("\u{6f22}", "\u{d55c}\u{6f22}"), "Hang", "hangul: Korean");
    assert_eq!(language("\u{3002}", "\u{3053}\u{3002}"), "Hira", "its full stop too");
    assert_eq!(language("\u{30ab}", "\u{30ab}"), "Hira");
    assert_eq!(language("\u{628}", "x \u{628}"), "Arab");
    assert_eq!(language("\u{2192}", "a \u{2192} b"), "");
}

/// The real thing, on a system every CI run and every Mac has the fonts of.
#[cfg(target_os = "macos")]
#[test]
fn this_mac_draws_the_scripts_lato_lacks() {
    use nodecraft_actions::layers::{Fonts, string_report};
    let texts = [
        ("Arabic", "\u{645}\u{631}\u{62d}\u{628}\u{627}"),
        ("Hebrew", "\u{5e9}\u{5dc}\u{5d5}\u{5dd}"),
        ("Hindi", "\u{928}\u{92e}\u{938}\u{94d}\u{924}\u{947}"),
        ("Japanese", "\u{3053}\u{3093}\u{306b}\u{3061}\u{306f}\u{3001}\u{4e16}\u{754c}"),
        ("Korean", "\u{c548}\u{b155}"),
        ("Chinese", "\u{4f60}\u{597d}"),
        ("Thai", "\u{e2a}\u{e27}\u{e31}\u{e2a}\u{e14}\u{e35}"),
    ];
    let fonts = Fonts::default().with_fallback(Some(shared()));
    for (language, text) in texts {
        let report = string_report(text, "lato", &fonts).unwrap();
        assert!(report.missing.is_empty() && !report.fallback.is_empty(), "{language}: {report:?}");
    }
    // Colour emoji have no outlines to draw, so they are named rather than left blank unsaid.
    assert_eq!(string_report("\u{1f600}", "lato", &fonts).unwrap().missing, ["\u{1f600}"]);
    let width = |text: &str| {
        let style = nodecraft_actions::layers::Content::Text {
            text: text.into(),
            font: "lato".into(),
            size: 100.0,
            line_spacing: 1.0,
            tracking: 0.0,
            align: nodecraft_actions::layers::Align::Left,
            color: "#000000".into(),
        };
        let layer = serde_json::json!({"id": "t", "name": "t", "x": 0, "y": 0, "width": 1, "height": 1, "content": style});
        nodecraft_actions::layers::text_size(&serde_json::from_value(layer).unwrap(), &fonts).unwrap().0
    };
    // Nor is a private character, which means something else in every font.
    assert_eq!(string_report("\u{e123}\u{100000}", "lato", &fonts).unwrap().missing, ["\u{e123}", "\u{100000}"]);
    // Arabic letters join, which makes the word narrower than its letters apart; the Hindi
    // cluster ksha is one shape, narrower than its two letters.
    let apart: f64 = "\u{628}\u{62a}\u{62b}".chars().map(|c| width(&c.to_string())).sum();
    assert!(width("\u{628}\u{62a}\u{62b}") < apart * 0.8, "{} of {apart}", width("\u{628}\u{62a}\u{62b}"));
    assert!(width("\u{915}\u{94d}\u{937}") < (width("\u{915}") + width("\u{937}")) * 0.9);
}
