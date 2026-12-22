//! Makes text safe to keep in the log and to show in a bug report.
//!
//! [`Redacted`] is the only kind of text the log and the diagnostics report take, and
//! [`Redactor::redact`] is the only way to make one from text a message was built with, so nothing
//! reaches either without passing the rules here. They look at the shape of the text, since a
//! logger can't know what a message holds, and they rather leave out too much than too little:
//!
//! - text in quotes or backticks: a name, a prompt, a value read from a file;
//! - a link's path, query and account (its scheme and host stay);
//! - file paths, except those NodeCraft makes in its own folder, which start with `<app-folder>`
//!   then;
//! - e-mail addresses and the account name on this computer;
//! - words that look like a key, a hash or an id;
//! - the whole message when it names a credential or a prompt before a value (`key=…`,
//!   `Authorization: …`), or holds encoded data. Cutting out part of such a message could leave
//!   the rest of a secret.
//!
//! What no rule can find is a secret or a prompt written as plain words with nothing around it.
//! A log message that names something a person wrote therefore quotes it (`{:?}`), which
//! `CONTRIBUTING.md` asks for.
use std::path::Path;

/// Longest text looked at; the rest is dropped first.
const MAX_INPUT: usize = 8 * 1024;
/// Most characters kept of one message.
const MAX_CHARS: usize = 600;
/// Most lines kept of one message.
const MAX_LINES: usize = 6;

/// Stands in for NodeCraft's settings folder.
const APP_FOLDER: &str = "<app-folder>";
/// What NodeCraft makes there and messages name. Anything else may be the person's: they can choose
/// a folder that holds their projects too. `config.toml` also has copies, such as `config.toml.bak`.
const APP_FILES: [&str; 6] = ["config.toml", "control", "logs", "plugins", "recovery", "updates"];
/// The start of a link to a folder, which is a path like any other and may hold spaces.
const FOLDER_SCHEMES: [&str; 5] = ["file", "smb", "afp", "nfs", "cifs"];
const PATH: &str = "<path>";
const LINK: &str = "<link>";
const HIDDEN: &str = "<hidden>";
const EMAIL: &str = "<email>";
const USER: &str = "<user>";
/// Holds the place of [`USER`] while the later rules run, so that a key with the name in it is
/// still one word to them. A character for private use: no message has a reason to hold it.
const USER_MARK: char = '\u{E000}';
/// Stands in for a message that may hold a credential or a prompt.
pub(crate) const WITHHELD: &str = "(message left out: it may hold a key or a prompt)";

/// Text that has been through [`Redactor::redact`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Redacted(String);

impl Redacted {
    /// NodeCraft's own words, fixed when it was built.
    pub(crate) fn fixed(text: &'static str) -> Self {
        Self(text.to_owned())
    }

    /// NodeCraft's own words with values it knows to be safe in them: a count, a version, text
    /// that is redacted already.
    pub(super) fn own(text: String) -> Self {
        Self(text)
    }

    /// What the system says about itself, such as `NVIDIA GeForce RTX 4090 (Vulkan)`: a model
    /// number isn't a key. `None` for anything that could be more than a name.
    pub(crate) fn system_name(text: &str) -> Option<Self> {
        let name = clean(head(text, 160));
        let plain = name.chars().all(|c| c.is_alphanumeric() || " -_.,:()[]+®™".contains(c));
        (plain && !name.trim().is_empty() && name.split(' ').all(|word| word.chars().count() <= 32)).then(|| Self(name.trim().to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Redacted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The rules, and what they know about this computer.
#[derive(Clone, Debug, Default)]
pub struct Redactor {
    /// NodeCraft's settings folder, as messages may spell it, longest first.
    app_folder: Vec<String>,
    /// The person's home folder, also with [`USER_MARK`] for their name.
    home: Vec<String>,
    /// The person's account name.
    user: Option<String>,
}

impl Redactor {
    /// Rules for a computer where NodeCraft keeps its settings in `app_folder` and the person's
    /// home folder is `home`.
    pub fn new(app_folder: Option<&Path>, home: Option<&Path>) -> Self {
        // A folder this short would match inside unrelated text.
        let named = |path: &Path| path.components().count() > 2;
        // `has_root`, not `is_absolute`: on Windows that wants a drive too, and `HOME` may be a
        // folder of a Unix-like shell there, such as `/home/maria`.
        let mut folders: Vec<String> = app_folder
            .filter(|path| path.has_root() && named(path))
            .into_iter()
            .flat_map(|path| [Some(path.to_path_buf()), std::fs::canonicalize(path).ok()])
            .flatten()
            .map(|path| path.to_string_lossy().trim_end_matches(is_separator).to_owned())
            .collect();
        folders.sort_by_key(|folder| std::cmp::Reverse(folder.len()));
        folders.dedup();
        let home = home.filter(|path| path.has_root());
        // Names that are also ordinary words say nothing about the person.
        let ordinary = ["root", "user", "admin", "home", "test", "runner", "nodecraft", "default", "public"];
        let user = home
            .and_then(Path::file_name)
            .map(|name| clean(&name.to_string_lossy()))
            .filter(|name| name.chars().count() > 2 && !ordinary.contains(&name.to_ascii_lowercase().as_str()));
        let home = home.filter(|path| named(path)).map(|path| path.to_string_lossy().into_owned());
        let marked = home.as_deref().zip(user.as_deref()).map(|(home, user)| without_name(home, user));
        Self { app_folder: folders, home: home.into_iter().chain(marked).collect(), user }
    }

    /// [`Self::new`] with the home folder the environment names.
    pub fn for_this_computer(app_folder: Option<&Path>) -> Self {
        let home = std::env::var_os("HOME").filter(|home| !home.is_empty()).or_else(|| std::env::var_os("USERPROFILE"));
        Self::new(app_folder, home.as_deref().map(Path::new))
    }

    /// `text` with everything the module's rules name left out, shortened to a few lines.
    pub fn redact(&self, text: &str) -> Redacted {
        let mut text = clean(whole_words(text));
        for folder in &self.app_folder {
            text = without_folder(&text, folder);
        }
        let text = without_quoted(&text);
        let kept = text.split('\n').map(|line| without_snippet(line).trim()).filter(|line| !line.is_empty());
        let kept: Vec<String> = kept.map(|line| words(line, link)).collect();
        // Over all lines together: the value may stand on the line after its name.
        if names_a_secret(&kept.join("\n")) {
            return Redacted::fixed(WITHHELD);
        }
        let mut lines = Vec::new();
        for line in &kept {
            // Before the rules below: they could take out a part of the name and leave the rest.
            let line = match &self.user {
                Some(user) => without_name(line, user),
                None => line.clone(),
            };
            let line = self.without_paths(&line);
            // A rule may need the name to see what a word is: its digits count in a key, and it may
            // be a file's ending. So each looks at the word both ways.
            let named = |word: &str| self.user.as_deref().filter(|_| word.contains(USER_MARK)).map(|user| word.replace(USER_MARK, user));
            let address = |word: &str| relative_path(word).or_else(|| email(word));
            let line = words(&line, |word| address(word).or_else(|| named(word).and_then(|word| address(&word).or_else(|| word.split(' ').find_map(address)))));
            let in_key = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '+' | '/' | '=' | '~' | USER_MARK);
            let random = |token: &str| {
                // `maria85-macbook` is no key: something beside the name has to look like one.
                looks_random(token) || randomness(token) > 0 && named(token).is_some_and(|token| looks_random(&token))
            };
            let line = runs(&line, in_key, |token| random(token).then_some(HIDDEN));
            lines.push(line.replace(USER_MARK, USER));
        }
        let more = lines.len().saturating_sub(MAX_LINES);
        lines.truncate(MAX_LINES);
        let mut out = lines.join(" | ");
        if let Some((at, _)) = out.char_indices().nth(MAX_CHARS) {
            out.truncate(at);
            out.push('…');
        }
        if more > 0 {
            out.push_str(&format!(" (and {more} more lines)"));
        }
        Redacted(out)
    }

    /// `line` with [`PATH`] for every absolute path. A path may hold spaces, so it runs to where
    /// the message goes on after it: `: ` or `; `, or the end of the line. A path that is joined to
    /// its front, as in `Acme/a.png,/srv/b.png`, goes with it.
    fn without_paths(&self, line: &str) -> String {
        let mut out = String::with_capacity(line.len());
        let mut rest = line;
        while let Some(at) = self.path_start(rest) {
            let word = word_start(rest, at);
            let joined = rest.get(word..at).is_some_and(|front| front.contains(is_separator));
            let Some((before, path)) = rest.split_at_checked(if joined { word } else { at }) else { break };
            out.push_str(before);
            out.push_str(PATH);
            let end = [": ", "; "].iter().filter_map(|mark| path.find(mark)).min().unwrap_or(path.len());
            rest = path.get(end..).unwrap_or_default();
        }
        out.push_str(rest);
        out
    }

    /// Where the first absolute path in `line` starts.
    fn path_start(&self, line: &str) -> Option<usize> {
        let mut previous = None;
        let mut start = None;
        for (at, c) in line.char_indices() {
            let mut next = line.get(at..).unwrap_or_default().chars().skip(1);
            let (second, third) = (next.next(), next.next());
            let begins = previous.is_none_or(|p: char| !p.is_alphanumeric());
            let found = match c {
                // A folder on the network, unless a link's scheme stands before it.
                '/' if second == Some('/') => {
                    begins
                        && !matches!(previous, Some(':' | '/' | '\\'))
                        && line.get(at..).unwrap_or_default().trim_start_matches('/').starts_with(|n: char| !n.is_whitespace())
                }
                // Not the slash in `and/or`, in a link that was already cut, or in `<app-folder>/x`.
                '/' => {
                    begins
                        && !matches!(previous, Some('/' | '\\' | '.' | '_' | '-' | '~' | '>' | ')' | ']' | '…' | '*'))
                        && second.is_some_and(|n| !n.is_whitespace() && n != '…')
                }
                '\\' => begins && second == Some('\\'),
                '~' => begins && second.is_some_and(is_separator),
                '.' => begins && previous != Some('.') && (second.is_some_and(is_separator) || second == Some('.') && third.is_some_and(is_separator)),
                c => begins && c.is_ascii_alphabetic() && second == Some(':') && third.is_some_and(is_separator),
            };
            if found {
                start = Some(at);
                break;
            }
            // The account name ends as it does without its mark.
            previous = self.user.as_deref().filter(|_| c == USER_MARK).map_or(Some(c), |user| user.chars().next_back());
        }
        // Folders of people, wherever they stand in a word. One in a later word than `start` changes
        // nothing, and to look for it each time would take long in a message full of paths.
        let end = start.and_then(|at| line.get(at..)?.find(' ').map(|space| at.saturating_add(space))).unwrap_or(line.len());
        let lower = line.get(..end).unwrap_or(line).to_ascii_lowercase();
        let people = ["/users/", "/home/", r"\users\"].into_iter().filter_map(|mark| lower.find(mark));
        let home = self.home.iter().filter_map(|home| line.get(..end.saturating_add(home.len())).unwrap_or(line).find(home));
        let people = people.chain(folder_link(&lower));
        people.chain(home).map(|at| word_start(line, at)).chain(start).min()
    }
}

/// Whether `c` belongs to a word: a letter, a digit, or the account name.
fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == USER_MARK
}

/// Where the first link to a folder in `lower` starts: one of [`FOLDER_SCHEMES`] as a whole word,
/// with something after it.
fn folder_link(lower: &str) -> Option<usize> {
    lower.match_indices("://").find_map(|(at, mark)| {
        let before = lower.get(..at)?;
        let scheme = FOLDER_SCHEMES.iter().find(|scheme| before.ends_with(**scheme))?;
        let start = before.len().saturating_sub(scheme.len());
        let whole = before.get(..start)?.chars().next_back().is_none_or(|c| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')));
        let more = lower.get(at.saturating_add(mark.len())..)?.starts_with(|c: char| !c.is_whitespace());
        (whole && more).then_some(start)
    })
}

fn is_separator(c: char) -> bool {
    matches!(c, '/' | '\\')
}

/// At most the first `max` bytes of `text`, ending between characters.
fn head(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or_default()
}

/// At most the first [`MAX_INPUT`] bytes of `text`. A word that would be cut is left out: half a key
/// may not look like one any more.
fn whole_words(text: &str) -> &str {
    let kept = head(text, MAX_INPUT);
    if kept.len() == text.len() { kept } else { kept.rfind(char::is_whitespace).and_then(|at| kept.get(..at)).unwrap_or_default() }
}

/// `text` with one kind of space, and without control characters and the invisible ones that
/// could split a word or turn the text around, or pass for [`USER_MARK`].
fn clean(text: &str) -> String {
    let invisible = |c: char| matches!(c, '\u{AD}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}' | USER_MARK);
    text.chars()
        .filter_map(|c| match c {
            '\n' => Some('\n'),
            c if c.is_whitespace() => Some(' '),
            c if c.is_control() || invisible(c) => None,
            c => Some(c),
        })
        .collect()
}

/// `line` with [`USER_MARK`] for each `name` in it that isn't part of a longer word. The name may hold
/// spaces and punctuation, so what stands around it decides.
fn without_name(line: &str, name: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    let mut in_word = false;
    while let Some(c) = rest.chars().next() {
        let after = if in_word { None } else { after_name(rest, name) };
        if let Some(after) = after.filter(|after| !after.starts_with(char::is_alphanumeric)) {
            out.push(USER_MARK);
            rest = after;
            continue;
        }
        out.push(c);
        in_word = c.is_alphanumeric();
        rest = rest.get(c.len_utf8()..).unwrap_or_default();
    }
    out
}

/// What follows `name` at the start of `text`, in capitals or not.
fn after_name<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    if name.is_empty() {
        return None;
    }
    let mut rest = text.chars();
    let found = name.chars().all(|want| rest.next().is_some_and(|c| c == want || c.to_lowercase().eq(want.to_lowercase())));
    found.then_some(rest.as_str())
}

/// Whether `rest`, what follows NodeCraft's folder in a path, names something of [`APP_FILES`], or
/// nothing more.
fn is_app_file(rest: &str) -> bool {
    let Some(inside) = rest.strip_prefix(is_separator) else { return true };
    let first = inside.split(|c: char| is_separator(c) || matches!(c, ':' | ';' | ',' | ')')).next().unwrap_or_default();
    first.is_empty() || first.starts_with("config.toml") || APP_FILES.contains(&first)
}

/// `text` with [`APP_FOLDER`] for each `folder` that stands as a whole folder name, and before
/// something of the person's in it.
fn without_folder(text: &str, folder: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, found)) = rest.find(folder).and_then(|at| rest.split_at_checked(at)) {
        let after = found.get(folder.len()..).unwrap_or_default();
        // A folder beside it may be called the same and more: "nodecraft-old", "nodecraft 2".
        let whole = after.chars().next().is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ')));
        out.push_str(before);
        // Left as it is, the path rules take it out whole.
        out.push_str(if whole && is_app_file(after) { APP_FOLDER } else { folder });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `text` with `…` for what stands in quotes: from the first quote of a kind to its last, since
/// the quoted text may hold that quote itself, and to the end when one of them isn't closed.
fn without_quoted(text: &str) -> String {
    let mut text = text.to_owned();
    for (open, close) in [('"', '"'), ('`', '`'), ('“', '”'), ('„', '“'), ('«', '»'), ('‹', '›'), ('‘', '’')] {
        if let Some((before, rest)) = text.split_once(open) {
            let unclosed = if open == close { !text.matches(open).count().is_multiple_of(2) } else { text.matches(open).count() > text.matches(close).count() };
            let after = rest.rsplit_once(close).filter(|_| !unclosed).map_or("", |(_, after)| after);
            text = format!("{before}{open}…{close}{after}");
        }
    }
    let Some(open) = apostrophes(&text, true).next() else { return text };
    let after = apostrophes(&text, false).filter(|at| *at > open).last().and_then(|close| text.get(close.saturating_add(1)..)).unwrap_or_default();
    format!("{}'…'{after}", text.get(..open).unwrap_or_default())
}

/// The apostrophes in `text` that can open (or close) a quote: those at the edge of a word, not
/// the one in "can't".
fn apostrophes(text: &str, opening: bool) -> impl Iterator<Item = usize> {
    text.match_indices('\'').map(|(at, _)| at).filter(move |at| {
        let before = text.get(..*at).and_then(|t| t.chars().next_back());
        let after = text.get(at.saturating_add(1)..).and_then(|t| t.chars().next());
        let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
        if opening { edge(before) && after.is_some_and(|c| !c.is_whitespace()) } else { edge(after) }
    })
}

/// `line` without the lines of a file a parser quotes in its message (`3 | name = value`),
/// also when they were joined into one line.
fn without_snippet(line: &str) -> &str {
    let numbered = |text: &str| {
        let text = text.trim_start();
        let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
        rest.trim_start().starts_with('|')
    };
    if numbered(line) {
        return "";
    }
    line.match_indices(" | ")
        .find(|(at, mark)| line.get(at.saturating_add(mark.len())..).is_some_and(numbered))
        .and_then(|(at, _)| line.get(..at))
        .unwrap_or(line)
}

/// `line` with each word between spaces replaced where `change` says so.
fn words(line: &str, change: impl Fn(&str) -> Option<String>) -> String {
    line.split(' ').map(|word| change(word).unwrap_or_else(|| word.to_owned())).collect::<Vec<_>>().join(" ")
}

/// `line` with each run of `inside` characters replaced where `change` says so.
fn runs(line: &str, inside: impl Fn(char) -> bool, change: impl Fn(&str) -> Option<&'static str>) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while !rest.is_empty() {
        let (between, tail) = rest.split_at_checked(rest.find(&inside).unwrap_or(rest.len())).unwrap_or((rest, ""));
        let (token, after) = tail.split_at_checked(tail.find(|c| !inside(c)).unwrap_or(tail.len())).unwrap_or((tail, ""));
        out.push_str(between);
        out.push_str(change(token).unwrap_or(token));
        rest = after;
    }
    out
}

/// Where the word around `at` starts.
fn word_start(line: &str, at: usize) -> usize {
    line.get(..at).and_then(|before| before.rfind(' ')).map_or(0, |space| space.saturating_add(1))
}

/// A word with a link in it: the link's scheme and host stay, and nothing after them. `None` for
/// any other word, and for a folder's, which the path rules take out with the words after it.
fn link(word: &str) -> Option<String> {
    let lower = word.to_ascii_lowercase();
    // `//nas.local/Team` looks like a link without its scheme.
    if lower.split_once("//").is_some_and(|(front, _)| !front.contains(|c: char| in_word(c) || matches!(c, ':' | '/' | '\\'))) {
        return None;
    }
    let Some((before, after)) = word.split_once("://") else {
        let escaped = lower.contains("%3a%2f%2f") || lower.contains(r":\/\/") || lower.contains("%3a//");
        let query = lower.split_once('?').is_some_and(|(_, query)| query.contains('='));
        return (escaped || query || lower.starts_with("www.") || lower.starts_with("data:") || starts_with_host(&lower)).then(|| LINK.to_owned());
    };
    let scheme_start = before.rfind(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))).map_or(0, |at| {
        // The character there ends before the scheme starts; it may be longer than a byte.
        before.get(at..).and_then(|rest| rest.chars().next()).map_or(at, |c| at.saturating_add(c.len_utf8()))
    });
    let (lead, scheme) = before.split_at_checked(scheme_start).unwrap_or(("", before));
    if !after.is_empty() && FOLDER_SCHEMES.iter().any(|folder| scheme.eq_ignore_ascii_case(folder)) {
        return None;
    }
    // What stands before the link may be one too, or the end of one.
    let lead = if lead.chars().any(char::is_alphanumeric) { "" } else { lead };
    if scheme.is_empty() || scheme.len() > 20 || looks_random(scheme) {
        return Some(LINK.to_owned());
    }
    let ends = |c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '[' | ']'));
    // An account comes before an `@`, and a password in it may hold any character.
    let (host, tail) = if after.contains('@') {
        (HIDDEN, "/")
    } else {
        let host = after.get(..after.find(ends).unwrap_or(after.len())).unwrap_or(after).trim_end_matches([':', '.']);
        let host = if host.contains('[') { host } else { host.trim_end_matches(']') };
        (host, after.get(host.len()..).unwrap_or_default())
    };
    let host = if host.len() > 100 || host.split(['.', ':', '[', ']']).any(looks_random) { HIDDEN } else { host };
    // Punctuation after a bare host belongs to the sentence.
    let more = tail.chars().any(|c| c.is_alphanumeric() || is_separator(c));
    Some(format!("{lead}{scheme}://{host}{}", if more { "/…" } else { tail }))
}

/// Whether `lower` starts with a host's name and a path, such as `cdn.example.test/a/b.png`.
fn starts_with_host(lower: &str) -> bool {
    let word = lower.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
    let Some((host, _)) = word.split_once('/') else { return false };
    let host = host.split_once(':').map_or(host, |(host, _)| host);
    let last = host.rsplit('.').next().unwrap_or_default();
    host.contains('.')
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && (last.len() > 1 && last.bytes().all(|b| b.is_ascii_alphabetic()) || host.split('.').count() == 4)
}

/// Whether `text` holds a credential's name or a prompt's before a value, or encoded data.
fn names_a_secret(text: &str) -> bool {
    // A link inside a link has its `=` escaped.
    let lower = text.to_ascii_lowercase().replace("%3d", "=").replace("%3a", ":");
    const MARKS: [&str; 10] = ["base64,", "bearer ", "sig=", "signature=", "x-amz-", "x-goog-", "-----begin", "private key-", "pwd=", "auth="];
    // `eyJ` starts every signed web token.
    if MARKS.iter().any(|mark| lower.contains(mark)) || text.contains("eyJ") {
        return true;
    }
    const NAMES: [&str; 10] = ["authorization", "password", "passwd", "passphrase", "secret", "token", "key", "credential", "cookie", "prompt"];
    NAMES.iter().any(|name| {
        lower.match_indices(name).any(|(at, name)| {
            let after = lower.get(at.saturating_add(name.len())..).unwrap_or_default();
            // The rest of the name: `keys`, `prompt_text`, `prompts[0]`, but not `keyframes`.
            let after = after.strip_prefix('s').unwrap_or(after);
            let after = if after.starts_with(['_', '-', '[', '.']) {
                after.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '[' | ']' | '.'))
            } else {
                after
            };
            let after = after.trim_start_matches([' ', '\n', '"', '\'']);
            // `key: x` and `key = x`, not `keys unavailable: x`.
            after.strip_prefix([':', '=']).is_some_and(|value| value.chars().any(char::is_alphanumeric))
        })
    })
}

/// [`PATH`] for a word that names a file by its folders without starting at the top:
/// `Client/shoot.ncraft`. `None` for `image/png`, `and/or` and what is already cut.
fn relative_path(word: &str) -> Option<String> {
    if word.contains("://") || word.contains('<') || word.contains('…') {
        return None;
    }
    // Where a panic happened: a file of the program itself.
    if word.split_once(".rs").is_some_and(|(_, line)| line.bytes().all(|b| b.is_ascii_digit() || matches!(b, b':' | b',' | b')'))) {
        return None;
    }
    let (_, last) = word.rsplit_once(is_separator)?;
    let named = last.rsplit_once('.').is_some_and(|(_, kind)| {
        let kind = kind.trim_end_matches(|c: char| !c.is_alphanumeric());
        (1..=8).contains(&kind.len()) && kind.chars().all(char::is_alphanumeric)
    });
    (named || word.matches(is_separator).count() > 1).then(|| PATH.to_owned())
}

/// [`EMAIL`] for a word with an address in it.
fn email(word: &str) -> Option<String> {
    let (name, host) = word.split_once('@')?;
    // The name may end with a sign: `anna_@example.com`.
    (name.contains(in_word) && host.starts_with(in_word)).then(|| EMAIL.to_owned())
}

/// Whether `token` looks made by a machine: a key, a hash, an id. Ordinary words, versions,
/// numbers and names such as `flux-1-pro` or `InvalidSurface` don't.
fn looks_random(token: &str) -> bool {
    /// Parts that are no names each, and come to this many characters together.
    const TOGETHER: usize = 14;
    randomness(token) >= TOGETHER
}

/// How many characters of `token` are in parts that are no names; [`usize::MAX`] when one of them
/// is enough to tell.
fn randomness(token: &str) -> usize {
    /// A run of letters and digits this long isn't a name.
    const RUN: usize = 8;
    /// How the keys of well-known services start, so that a short one is seen too.
    const KEYS: [&str; 12] = ["sk-", "sk_", "r8_", "hf_", "gsk_", "xai-", "ghp_", "gho_", "github_pat_", "AIza", "ya29", "AKIA"];
    if KEYS.iter().any(|start| token.strip_prefix(start).is_some_and(|rest| rest.len() >= 4)) {
        return usize::MAX;
    }
    let mut together = 0usize;
    for part in token.split(|c: char| !c.is_alphanumeric()).filter(|part| !part.is_empty()) {
        let length = part.chars().count();
        let digits = part.chars().filter(char::is_ascii_digit).count();
        let ascii = part.is_ascii();
        if digits == length {
            // A card's or an account's number; a time in milliseconds has 13 digits.
            if length > 15 {
                return usize::MAX;
            }
            continue;
        }
        // `1920x1080`
        let size =
            part.split_once('x').is_some_and(|sides| [sides.0, sides.1].iter().all(|n| (1..=5).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())));
        if size {
            continue;
        }
        if digits > 0 {
            if length >= RUN {
                return usize::MAX;
            }
            if length > 2 {
                together = together.saturating_add(length);
            }
            continue;
        }
        // Letters alone. Scripts without spaces make long words, so only ASCII counts.
        if ascii && (length > 31 || jumbled(part)) {
            together = together.saturating_add(length);
        }
    }
    together
}

/// Whether the letters of `part` change case as no name's do: `wJalrXUtnFEMI`, not
/// `InvalidSurface` or `GPUDevice`.
fn jumbled(part: &str) -> bool {
    let mut changes = 0usize;
    let mut humps = 0usize;
    let mut run = false;
    let mut previous: Option<bool> = None;
    for c in part.chars() {
        let upper = c.is_ascii_uppercase();
        if upper && previous != Some(true) {
            humps = humps.saturating_add(1);
        }
        run |= upper && previous == Some(true);
        changes = changes.saturating_add(usize::from(previous.is_some_and(|p| p != upper)));
        previous = Some(upper);
    }
    let named = !run && part.len() >= humps.saturating_mul(3);
    part.len() >= 6 && changes >= 4 && !named
}

#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;
