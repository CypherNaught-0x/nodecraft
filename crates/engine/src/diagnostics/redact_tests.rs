use super::*;

/// A person's Mac with NodeCraft's settings where they usually are.
fn mac() -> Redactor {
    Redactor::new(Some(Path::new("/Users/maria.k/Library/Application Support/nodecraft")), Some(Path::new("/Users/maria.k")))
}

fn redacted(text: &str) -> String {
    mac().redact(text).as_str().to_owned()
}

/// Made up, in the shape the services issue. In pieces, so that scanners for leaked keys don't
/// report this file.
fn secrets() -> Vec<(&'static str, String)> {
    vec![
        ("OpenAI", ["sk-", "proj-", "Qm7xT2vLr9KpZ4bWn8YcA1sD3fG5hJ7kL9"].concat()),
        ("Anthropic", ["sk-", "ant-", "api03-Rt5yUi8oPa2sDf4gHj6kLz_xCv-bNm0QwE"].concat()),
        ("Google", ["AIza", "SyD3kF9mQ2xR7tV1wZ5bN8cL4hJ6gP0aE"].concat()),
        ("Google OAuth", ["ya29.", "a0AfB_byC9kQ2mR7tX4wZ1vN8bL5"].concat()),
        ("fal", ["6f1c2d3e-8a4b-4c5d-9e6f-7a8b9c0d1e2f:", "a1b2c3d4e5f60718293a4b5c6d7e8f90"].concat()),
        ("Replicate", ["r8_", "Kx3Lm9Pq2Rt7Vw4Yz1Bd6Fh8Jn5Qs0Uc"].concat()),
        ("ElevenLabs", ["sk_", "9b7e5d3c1a0f8e6d4c2b0a9f8e7d6c5b4a3f2e1d"].concat()),
        ("Hugging Face", ["hf_", "QwErTyUiOpAsDfGhJkLzXcVbNmQwErTyUi"].concat()),
        ("AWS id", ["AKIA", "IOSFODNN7EXAMPLE"].concat()),
        ("AWS secret", ["wJalrXUtnFEMI/", "K7MDENG/bPxRfiCYEXAMPLEKEY"].concat()),
        ("ModelArk", "3f8a1c5e-7b2d-4e9f-a6c4-0d1b2e3f4a5b".into()),
        ("MCP token", "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08".into()),
        ("web token", ["eyJhbGciOiJIUzI1NiJ9.", "eyJzdWIiOiIxMjM0NTY3ODkwIn0.", "dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U"].concat()),
        ("card number", "4242424242424242".into()),
    ]
}

/// No eight characters of `secret` that hold anything secret are in `text`.
fn assert_gone(text: &str, secret: &str, what: &str) {
    let secret: Vec<char> = secret.chars().collect();
    for piece in secret.windows(8) {
        let piece: String = piece.iter().collect();
        assert!(!text.contains(&piece), "{what}: {piece:?} is left in {text:?}");
    }
}

#[test]
fn keys_never_get_through_however_a_message_carries_them() {
    for (name, secret) in secrets() {
        for (before, after) in [
            ("", ""),
            ("Incorrect API key provided: ", ". You can find your key in the settings"),
            ("Authorization: Bearer ", ""),
            ("invalid credential ", " for this project"),
            ("HTTP 401 from https://api.example.com/v1/images?api_key=", ""),
            ("can't reach https://user:", "@api.example.com/v1"),
            ("{\"headers\":{\"x-api-key\":\"", "\"}}"),
            ("Header { name: x-api-key, value: ", " }"),
            ("run failed (", ")"),
            ("run failed [", "]: try again"),
            ("the service said ", "\nand then more"),
            ("token=", "&expires=1"),
            ("/Users/maria.k/", "/config.toml: not found"),
            ("(", "),"),
            ("key\u{200B}", ""),
        ] {
            let text = format!("{before}{secret}{after}");
            assert_gone(&redacted(&text), &secret, &format!("{name} in {text:?}"));
        }
        // Split by characters nobody sees.
        let split: String = secret.chars().flat_map(|c| [c, '\u{200B}']).collect();
        assert_gone(&redacted(&format!("refused {split}")), &secret, name);
        // Cut off by the length limit.
        assert_gone(&redacted(&format!("{} {secret}", "word ".repeat(MAX_CHARS / 5))), &secret, name);
        assert_gone(&redacted(&format!("{}{secret}", " ".repeat(MAX_INPUT - 20))), &secret, name);
    }
}

#[test]
fn a_message_that_names_a_credential_next_to_a_value_is_left_out_whole() {
    for text in [
        "login failed: password=hunter2",
        "login failed: password: hunter2",
        "Cookie: session=abc",
        "Authorization: Basic bWFyaWE6cGFzcw==",
        "refused secret = correct horse battery",
        "client_secret=x y z",
        "got image/png;base64,iVBORw0KGgo=",
        "https%3A%2F%2Fcdn.example%2Fx.png and token%3Dabc",
        "prompt: a red fox in the snow",
        "negative_prompt=blurry, low quality",
        // The value on the next line, as a service's text or a dump of a request puts it.
        "refused this prompt:\na red fox in the snow",
        "request was\nprompt =\n\n  a red fox\nseed 4",
        "password:\r\nhunter2",
        // The name in another form.
        "prompts: a red fox, a blue fox",
        "prompt_text=a red fox",
        "prompts[0]: a red fox",
        "input.prompt.value = a red fox",
        "secrets: hunter2",
        "token_value: hunter2",
    ] {
        assert_eq!(redacted(text), WITHHELD, "{text:?}");
    }
    // These only talk about them.
    for text in [
        "API keys unavailable: the keychain is locked",
        "the relay's access token isn't kept: permission denied",
        "the prompt is too long",
        "keyframes: 3 kept, keyboard: unchanged, the tokenizer: missing",
    ] {
        assert_eq!(redacted(text), text);
    }
}

#[test]
fn a_link_keeps_only_its_scheme_and_host() {
    let signed = "https://bucket.s3.eu-central-1.amazonaws.com/maria/fox.png?X-Amz-Credential=AKIAIOSFODNN7EXAMPLE%2F20261222&X-Amz-Signature=fe5f80f77d5fa3be";
    assert_eq!(redacted(&format!("can't fetch {signed}: timed out")), "can't fetch https://bucket.s3.eu-central-1.amazonaws.com/… timed out");
    for (text, want) in [
        ("GET https://api.example.com/v1/jobs/42 failed", "GET https://api.example.com/… failed"),
        ("server at http://127.0.0.1:8188.", "server at http://127.0.0.1:8188."),
        ("server at http://[::1]:8188/prompt is off", "server at http://[::1]:8188/… is off"),
        ("(see https://nodecraft.example)", "(see https://nodecraft.example)"),
        ("https://maria:pa/ss@files.example.com/x", "https://<hidden>/…"),
        ("https://q7Zk2Lm9Xw4T.trycloudflare.example/x", "https://<hidden>/…"),
        ("join wss://relay.example.com/room#Qm7xT2vLr9KpZ4", "join wss://relay.example.com/…"),
        ("open file:///Users/maria.k/fox.png", "open <path>"),
        ("blob cdn.example.net/maria/fox.png?sv=1&se=2 is gone", "blob <link> is gone"),
        ("www.example.com/maria", "<link>"),
        ("got data:image/png;base64,iVBORw0KGgo=", "got <link>"),
        (r"at https:\/\/cdn.example.net\/maria.png", "at <link>"),
        ("at https%3A%2F%2Fcdn.example.net%2Fmaria.png", "at <link>"),
    ] {
        assert_eq!(redacted(text), want, "{text:?}");
    }
}

#[test]
fn what_stands_in_quotes_is_never_kept() {
    let prompt = "a red fox in the \"snow\", `dawn` light, it's cold";
    // As Rust reports a slice that splits a character, with the text in it.
    let sliced = std::panic::catch_unwind(|| {
        let text = "naïve fox in the snow";
        text.split_at(3).0.len()
    })
    .unwrap_err();
    let sliced = sliced.downcast_ref::<String>().cloned().unwrap_or_default();
    let parsed = serde_json::from_value::<u32>(serde_json::json!(prompt)).unwrap_err().to_string();
    for text in [
        format!("the prompt {prompt:?} was refused"),
        format!("the prompt \"{prompt}\" was refused"),
        format!("the prompt “{prompt}” was refused"),
        format!("the prompt „{prompt}“ was refused"),
        format!("the prompt «{prompt}» was refused"),
        format!("the prompt `{prompt}` was refused"),
        format!("the prompt '{prompt}' was refused"),
        // Cut off before its closing quote.
        format!("the prompt \"{prompt}"),
        format!("the prompt '{prompt}"),
        format!("the prompt \"{}\nsecond line fox\" was refused", prompt.replace('"', "")),
        parsed,
        sliced,
        format!("assertion `left == right` failed\n  left: {prompt:?}\n right: \"\""),
    ] {
        let out = redacted(&text);
        for word in ["fox", "snow", "dawn", "cold"] {
            assert!(!out.contains(word), "{word} is left of {text:?} in {out:?}");
        }
    }
    assert_eq!(redacted("can't open “Shoot for Acme”: disk full"), "can't open “…”: disk full");
    assert_eq!(redacted("it can't and won't"), "it can't and won't", "apostrophes aren't quotes");
}

#[test]
fn a_parser_s_copy_of_a_file_is_left_out() {
    let toml = "TOML parse error at line 2, column 8\n  |\n2 | relay = studio-of-maria\n  |        ^^^\ninvalid string";
    assert_eq!(redacted(toml), "TOML parse error at line 2, column 8 | invalid string");
    let joined = toml.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(
        redacted(&format!("settings section [share] was invalid: {joined}")),
        "settings section [share] was invalid: TOML parse error at line 2, column 8"
    );
}

#[test]
fn paths_go_but_nodecraft_s_own_folder_stays_readable() {
    for (text, want) in [
        (
            "recovery: kept the journal as /Users/maria.k/Library/Application Support/nodecraft/recovery/kept-1.journal",
            "recovery: kept the journal as <app-folder>/recovery/kept-1.journal",
        ),
        // A folder beside it isn't it.
        ("moved to /Users/maria.k/Library/Application Support/nodecraft-old/a b/c", "moved to <path>"),
        ("couldn't move /Users/maria.k/Client X/Fox Shoot.ncraft back to /Volumes/Work Disk/b: permission denied", "couldn't move <path>: permission denied"),
        ("saved /home/jo/Projects/fox.ncraft; 2 files", "saved <path>; 2 files"),
        (r"can't open C:\Users\Maria K\Client X\fox.ncraft: in use", "can't open <path>: in use"),
        ("can't open d:/work/fox.ncraft", "can't open <path>"),
        (r"can't open \\studio-nas\clients\Acme\fox.ncraft", "can't open <path>"),
        ("can't open ~/Client X/fox.ncraft", "can't open <path>"),
        ("can't open ../Acme/fox.ncraft", "can't open <path>"),
        ("can't open Acme/fox.ncraft now", "can't open <path> now"),
        ("file:/Users/maria.k/x", "<path>"),
        // A folder with `: ` in its name ends the first path early; the rest is still a path.
        ("can't open /srv/Acme: 2026/fox.ncraft", "can't open <path>: <path>"),
        ("no access for maria.k here", "no access for <user> here"),
        ("no access for maria.k.", "no access for <user>."),
        ("(Maria.K), maria.k-2, maria.k", "(<user>), <user>-2, <user>"),
        ("maria.kay, annamaria.k and mariaxk", "maria.kay, annamaria.k and mariaxk"),
        ("write to maria@example.com or <jo@example.org>", "write to <email> or <email>"),
    ] {
        assert_eq!(redacted(text), want, "{text:?}");
    }
}

#[test]
fn an_account_name_with_a_space_goes_too() {
    let named = |name: &str| Redactor::new(None, Some(&Path::new("/Users").join(name)));
    let maria = named("Maria Kowalski");
    for (text, want) in [
        ("no access for Maria Kowalski here", "no access for <user> here"),
        ("no access for maria kowalski.", "no access for <user>."),
        ("Maria Kowalski", "<user>"),
        ("owner=Maria Kowalski;Maria Kowalskis", "owner=<user>;Maria Kowalskis"),
        ("Maria", "Maria"),
    ] {
        assert_eq!(maria.redact(text).as_str(), want, "{text:?}");
    }
    assert_eq!(named("Jürgen Müller").redact("kein Zugriff für JÜRGEN MÜLLER, sorry").as_str(), "kein Zugriff für <user>, sorry");
    assert_eq!(named("anna-lena").redact("no access for anna-lena- or anna-lena").as_str(), "no access for <user>- or <user>");
}

#[test]
fn an_account_name_that_looks_random_or_is_cut_by_another_rule_goes_whole() {
    for name in ["john.smith1985", "john-smith1985", "john_smith1985", "j.smith-1985ab_x", "maria.1985-12-22a", "jsmith1985"] {
        let rules = Redactor::new(None, Some(&Path::new("/Users").join(name)));
        for (text, want) in [
            ("no access for NAME here", "no access for <user> here"),
            ("no access for NAME.", "no access for <user>."),
            ("owner=NAME, NAME-macbook", "owner=<user>, <user>-macbook"),
            ("home_NAME_2", "home_<user>_2"),
            ("write to NAME@example.com", "write to <email>"),
            ("can't open NAME/Client.ncraft", "can't open <path>"),
        ] {
            assert_eq!(rules.redact(&text.replace("NAME", name)).as_str(), want, "{name}: {text:?}");
            assert_eq!(rules.redact(&text.replace("NAME", &name.to_uppercase())).as_str(), want, "{name}: {text:?}");
        }
    }
    let spaced = Redactor::new(None, Some(Path::new("/Users/Maria Kowalski1985")));
    for (text, want) in [
        ("no access for Maria Kowalski1985 here", "no access for <user> here"),
        ("can't open Maria Kowalski1985/Client.ncraft", "can't open <path>"),
        ("can't open Acme/shoot.Maria Kowalski1985", "can't open <path>"),
        ("can't copy Maria Kowalski1985/shoot.obj,/srv/shoot.obj", "can't copy <path>"),
        ("moved Maria Kowalski1985/fox.png=/srv/fox.png: denied", "moved <path>: denied"),
        (r"moved Maria Kowalski1985\fox.png,//nas/fox.png", "moved <path>"),
        ("moved /data/Maria Kowalski1985/fox.png", "moved <path>"),
        ("write to Maria Kowalski1985@example.com", "write to <email>"),
    ] {
        assert_eq!(spaced.redact(text).as_str(), want, "{text:?}");
    }
}

#[test]
fn an_account_name_inside_a_key_doesn_t_save_the_rest_of_the_key() {
    let rules = Redactor::new(None, Some(Path::new("/Users/maria")));
    for key in ["sk-maria-1234", "ab12cd3-maria-ef45ab6", "maria/ab12cd3+ef45ab6"] {
        assert_eq!(rules.redact(&format!("refused {key} today")).as_str(), "refused <hidden> today", "{key}");
    }
    // The digits in the name count too, but only next to something else that looks like a key.
    for (name, key) in [
        ("maria85", "ab12cd3-maria85-ef45ab"),
        ("jsmith1985", "jsmith1985-a1b2c3"),
        ("jsmith1985", "wJaLrXUt/JSMITH1985"),
        ("maria.k85", "ab12cd3-maria.k85-ef45ab"),
    ] {
        let rules = Redactor::new(None, Some(&Path::new("/Users").join(name)));
        assert_eq!(rules.redact(&format!("refused {key} today")).as_str(), "refused <hidden> today", "{key}");
        assert_eq!(rules.redact(&format!("seen {name}-macbook today")).as_str(), "seen <user>-macbook today", "{name}");
    }
    assert_eq!(rules.redact("a \u{E000} b").as_str(), "a  b", "nothing else passes for the name");
}

/// A rule that takes out a whole word on another computer does so on the person's own too, where
/// their name is a part of that word.
#[test]
fn an_account_name_inside_an_address_or_a_path_doesn_t_save_the_rest_of_it() {
    for (name, text, want) in [
        ("kowalski", "no access for anna@kowalski.de", "no access for <email>"),
        ("smith", "no access for info@smith-design.com.", "no access for <email>"),
        ("smith", "no access for smith@smith.example", "no access for <email>"),
        ("smith", "no access for info@mail.smith.example", "no access for <email>"),
        ("anna_", "no access for anna_@example.com", "no access for <email>"),
        ("max", "can't open Acme/shoot.max", "can't open <path>"),
        ("max", "can't open Acme/shoot.max: in use", "can't open <path> in use"),
        ("j.max", r"can't open Acme\shoot.j.max now", "can't open <path> now"),
        ("max", "can't open max/shoot.obj", "can't open <path>"),
        ("max", "can't open //nas/max/Client X/a.ncraft", "can't open <path>"),
    ] {
        let rules = Redactor::new(None, Some(&Path::new("/Users").join(name)));
        assert_eq!(rules.redact(text).as_str(), want, "{name}: {text:?}");
        // The same where the name says nothing.
        let elsewhere = Redactor::new(None, Some(Path::new("/Users/somebody")));
        assert_eq!(elsewhere.redact(text).as_str(), want, "{text:?}");
    }
    // A name that ends in a sign ends a word as the sign does.
    let anna = Redactor::new(None, Some(Path::new("/Users/anna_")));
    assert_eq!(anna.redact(r"moved anna_\\nas\Client X").as_str(), "moved <user><path>");
}

#[test]
fn a_network_folder_written_with_slashes_goes_whole() {
    for (text, want) in [
        ("can't open //nas/Team Share/Client X/a.ncraft", "can't open <path>"),
        ("can't open //nas/Team Share/Client X: in use", "can't open <path>: in use"),
        ("(//nas/Team Share/Client X", "(<path>"),
        ("can't open ///nas/Team Share/Client X", "can't open <path>"),
        ("folder=//nas/Team Share/Client X", "folder=<path>"),
        ("can't open //nas.local/Team Share/Client X", "can't open <path>"),
        ("can't open //192.168.1.5/Team Share/Client X: in use", "can't open <path>: in use"),
        ("can't open smb://jo:pw@nas/Team Share/Client X: denied", "can't open <path>: denied"),
        ("can't open FILE://nas/Team Share/Client X", "can't open <path>"),
        ("can't open file:///Volumes/Team Share/Client X; skipped", "can't open <path>; skipped"),
        // Joined to what stands before it, which may be a path too.
        ("can't copy Acme/shoot.obj,//nas/share/shoot.obj", "can't copy <path>"),
        ("can't copy Acme/shoot.obj,/srv/shoot.obj", "can't copy <path>"),
        (r"moved Acme\Fox\shoot.obj(C:\Team Share\x)", "moved <path>"),
        ("moved Acme/Fox/shoot.obj=~/x; 2 files", "moved <path>; 2 files"),
        ("images,//nas/share/x", "images,<path>"),
        // Whatever stands before it.
        ("image \"fox\"->//cdn.example.com/maria/private.png?sv=1 failed", "image \"…\"-><path>"),
        ("\"fox\")//cdn.example.com/maria/private.png", "\"…\")<path>"),
        ("…//cdn.example.com/maria/private.png", "…<path>"),
        ("//…/maria/private.png", "<path>"),
        ("<!--//cdn.example.com/maria/fox.png-->", "<!--<path>"),
        ("*//https://example.com/maria/private?sv=1 failed", "*<path>"),
        // A scheme that is only spoken of, or stands in a link to somewhere else.
        ("the file:// scheme is not supported here", "the file:// scheme is not supported here"),
        ("get https://x.example.com/?u=file:///a failed twice", "get https://x.example.com/… failed twice"),
        ("see profile://default and go on", "see profile://default and go on"),
        // Not a folder: a link, and two slashes alone.
        ("GET https://api.example.com/v1 failed", "GET https://api.example.com/… failed"),
        ("GET https://api.example.com failed", "GET https://api.example.com failed"),
        ("line 3 // see below", "line 3 <path> see below"),
    ] {
        assert_eq!(redacted(text), want, "{text:?}");
    }
}

#[test]
fn a_person_s_files_in_nodecraft_s_folder_are_left_out() {
    // `NODECRAFT_CONFIG_DIR` may name a folder that holds more than settings.
    let shared = Redactor::new(Some(Path::new("/Users/maria.k")), Some(Path::new("/Users/maria.k")));
    for (text, want) in [
        ("saved /Users/maria.k/Client X/Fox Shoot.ncraft: disk full", "saved <path>: disk full"),
        ("saved /Users/maria.k/Client.ncraft", "saved <path>"),
        ("saved /Users/maria.k/recovery of Client X/fox.ncraft; 2 files", "saved <path>; 2 files"),
        ("kept /Users/maria.k/recovery/kept-1.journal", "kept <app-folder>/recovery/kept-1.journal"),
        ("moved to /Users/maria.k/config.toml.bak", "moved to <app-folder>/config.toml.bak"),
        ("settings: /Users/maria.k/config.toml (variable)", "settings: <app-folder>/config.toml (variable)"),
        ("settings folder /Users/maria.k: not writable", "settings folder <app-folder>: not writable"),
        ("settings folder /Users/maria.k/", "settings folder <app-folder>/"),
    ] {
        assert_eq!(shared.redact(text).as_str(), want, "{text:?}");
    }
    let elsewhere = Redactor::new(Some(Path::new("/srv/work")), None);
    assert_eq!(elsewhere.redact("saved /srv/work/Client X/a.ncraft, then /srv/work/logs/x").as_str(), "saved <path>");
}

#[test]
fn what_other_crates_say_about_a_person_s_fonts_names_no_file() {
    // As fontdb and fontconfig-parser write it while they list this computer's fonts.
    for (text, want) in [
        ("Failed to load '/Users/maria.k/Library/Fonts/Client X's Brand.ttf' cause malformed font.", "Failed to load '…' cause malformed font."),
        (
            r"Failed to load a font face 2 from 'C:\Users\Maria K\Fonts\Brand.ttc' cause unnamed font.",
            "Failed to load a font face 2 from '…' cause unnamed font.",
        ),
        ("Failed to include /home/maria/.config/fontconfig/client.conf: No such file or directory", "Failed to include <path>: No such file or directory"),
    ] {
        assert_eq!(redacted(text), want, "{text:?}");
    }
}

#[test]
fn ordinary_messages_stay_readable() {
    for text in [
        "NodeCraft 0.6.0 started",
        "settings not saved, will retry: Input/output error (os error 5)",
        "update check failed: HTTP 503",
        "3D capture close deadline expired with 2 captures still running",
        "can't resume jobs on fal: the adapter flux-1.1-pro-ultra isn't available",
        "image/png and image/svg+xml are read, and/or video/mp4",
        "Surface error InvalidSurface in GPUDevice after 1766412191000 ms, 1920x1080 at 59.94 Hz",
        "recovery: recovered 12 changes from the journal of 2026-12-22 14:03",
        "Das Übergrößenänderungsverfahren schlug fehl; 画像を読み込めませんでした",
        "option lists: 3 installed, 0 refused",
    ] {
        assert_eq!(redacted(text), text);
    }
}

#[test]
fn long_messages_are_cut_between_characters() {
    let long = redacted(&"é ".repeat(20_000));
    assert_eq!(long.chars().count(), MAX_CHARS + 1);
    assert!(long.ends_with('…'));
    let lines = redacted(&(0..20).map(|n| format!("line {n}\n")).collect::<String>());
    assert_eq!(lines, "line 0 | line 1 | line 2 | line 3 | line 4 | line 5 (and 14 more lines)");
    assert_eq!(redacted(""), "");
    assert_eq!(redacted("\u{7}\r\n \u{202E}x"), "x");
}

#[test]
fn a_system_name_keeps_its_model_number_and_nothing_else_passes_as_one() {
    for name in ["Apple M4 Pro (Metal)", "Snapdragon(R) X Elite - X1E80100 (Dx12)", "llvmpipe (LLVM 19.1.7, 256 bits) (Vulkan)"] {
        assert_eq!(Redacted::system_name(name).unwrap().as_str(), name);
    }
    for (name, secret) in secrets().into_iter().filter(|(_, secret)| secret.len() > 32) {
        assert_eq!(Redacted::system_name(&secret), None, "{name}");
    }
    for bad in ["", "  ", "/Users/maria.k/x", "a@b", "x?key=1"] {
        assert_eq!(Redacted::system_name(bad), None, "{bad:?}");
    }
}

#[test]
fn a_short_or_ordinary_home_folder_changes_no_words() {
    let root = Redactor::new(Some(Path::new("/")), Some(Path::new("/root")));
    assert_eq!(root.redact("the root node / its children").as_str(), "the root node / its children");
    let none = Redactor::default();
    assert_eq!(none.redact("can't open /home/jo/x").as_str(), "can't open <path>");
}

proptest::proptest! {
    #[test]
    fn knowing_the_account_name_never_lets_more_through(
        name in "[a-z]{3,7}( [a-z]{3,7})?",
        parts in proptest::collection::vec(
            proptest::prop_oneof![proptest::strategy::Just("NAME".to_owned()), "[a-z0-9]{1,7}", "[-_./@+ ]", "[-_./@+,=( ]", proptest::strategy::Just("//".to_owned())],
            1..16,
        ),
    ) {
        let text = parts.concat().replace("NAME", &name);
        let knows = Redactor::new(None, Some(&Path::new("/Users").join(&name))).redact(&text);
        let guesses = Redactor::default().redact(&text);
        // What stands in for something says nothing itself.
        let kept = [USER, PATH, EMAIL, HIDDEN, LINK].iter().fold(knows.as_str().to_owned(), |text, mark| text.replace(mark, " "));
        let mut left: Vec<&str> = guesses.as_str().split(|c: char| !c.is_alphanumeric()).collect();
        for piece in kept.split(|c: char| !c.is_alphanumeric()).filter(|piece| !piece.is_empty()) {
            let at = left.iter().position(|other| *other == piece);
            proptest::prop_assert!(at.is_some(), "{piece:?} stays of {text:?}: {knows} / {guesses}");
            at.map(|at| left.swap_remove(at));
        }
    }

    #[test]
    fn any_text_is_taken_and_a_path_in_it_never_stays(before in ".{0,60}", name in "[A-Za-z]{4,12}", after in ".{0,60}") {
        let text = format!("{before} /Users/{name}/Fox {name}/{name}.ncraft");
        let out = redacted(&text);
        // Whatever stands before it, unless the same letters were there already.
        if !before.contains(&name) {
            proptest::prop_assert!(!out.contains(&format!("{name}.ncraft")), "{out:?}");
            proptest::prop_assert!(!out.contains(&format!("/{name}")), "{out:?}");
        }
        redacted(&after);
        redacted(&format!("{after}\n{before}'\"{after}"));
    }
}
