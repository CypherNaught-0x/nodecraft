//! The one place that decides whether a job cost something: [`JobView::billed`]. The card, the queue,
//! "needs you", the sheet's bulk retry, `run.jobs` and the cancel commands all ask it, so no two of them
//! can say something else about the same job. The rules are in
//! `docs/decisions/2026-12-24-one-verdict-on-what-a-job-cost.md`.
//!
//! The usage log decides, where it has the job ([`JobView::charge`]): a person's decision, a settled
//! charge and a reservation that was let go are facts. How the job ended is only evidence, used where the
//! log says nothing, and what it leaves open stays open.
use super::{JobState, JobView, refusal};

/// What is known about whether a job was charged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Billed {
    /// Nothing was charged for it, and nothing will be: it is free, wasn't sent, was refused, uses a
    /// result paid for before, or a person found that it was never billed. Or a newer job has its charge.
    No,
    /// It may be charged, or may have been, and nobody knows yet.
    Maybe,
    /// It was charged.
    Yes,
}

impl JobView {
    /// Whether this job was charged for, as far as anybody knows.
    pub fn billed(&self) -> Billed {
        if self.skipped || self.paid_before || !self.priced {
            return Billed::No;
        }
        match self.charge {
            Some(charge) if charge.moved || charge.released => Billed::No,
            Some(charge) if charge.unresolved.is_some() => Billed::Maybe,
            Some(charge) if charge.settled.is_some() => Billed::Yes,
            _ => self.by_its_end(),
        }
    }

    /// What the way it went says, for a job the usage log says nothing of.
    fn by_its_end(&self) -> Billed {
        let maybe = |maybe| if maybe { Billed::Maybe } else { Billed::No };
        match &self.state {
            _ if self.arrived || self.state == JobState::Done && self.sent => Billed::Yes,
            JobState::Failed { cause, .. } => maybe(self.sent && (self.unrefused_attempt || self.reported_sent || !refusal(*cause))),
            _ => maybe(self.sent),
        }
    }

    /// Whether this ended job was charged, or may have been, with no result kept for it: it reached the
    /// provider and then ended for a reason that doesn't prove the provider refused it (a
    /// timeout, a lost connection, a provider-side failure, an unreadable reply, a cancel after
    /// it was sent). Running its row again sends new keys, so a bulk "retry failed" leaves such a
    /// row for the person to decide (#163). A create refused outright (blocked content,
    /// unsupported input, busy, rate limited, budget, API key) was not run, so it isn't. The same
    /// causes prove nothing about a job the provider took: a safety filter may withhold a result
    /// that was made and billed, and a refused status check says nothing about the job. Nor is one that
    /// is free, or that a person found was never billed. The usage log keeps a refused request's charge
    /// open until its provider proves the refusal: [`Self::billed`] says so, but there is no result
    /// that running it again would pay for twice.
    pub fn may_have_been_charged(&self) -> bool {
        let settled = self.charge.is_some_and(|charge| charge.settled.is_some());
        matches!(self.state, JobState::Failed { .. } | JobState::Cancelled) && self.billed() != Billed::No && (settled || self.by_its_end() != Billed::No)
    }

    /// Whether this job ended and nobody knows whether it was charged: what a person has to settle.
    pub fn is_open_charge(&self) -> bool {
        self.state.is_final() && self.billed() == Billed::Maybe
    }

    /// Whether stopping this job, which hasn't ended, can lose something that is billed all the same.
    pub fn may_still_be_billed(&self) -> bool {
        !self.state.is_final() && self.billed() == Billed::Maybe
    }
}

/// Words of a failure that leave open whether it was billed. The last is said of a job whose result couldn't
/// be fetched, which is still followed.
const DOUBTS: [&str; 6] = [
    "may have been charged",
    "may already have been charged",
    "may have been billed",
    "may still be billed",
    "may still finish it",
    "or it is followed when NodeCraft next starts",
];

/// Whether a failure reason itself says that the job may be billed: its provider may have taken it,
/// or may still finish it. [`JobView::billed`] goes by the cause alone where the usage log says nothing,
/// and an answer that names a refusal doesn't always prove that nothing was accepted.
pub fn says_may_be_billed(reason: &str) -> bool {
    DOUBTS.iter().any(|words| reason.contains(words))
}

/// Whether `text` says in so many words that something may be charged; the other doubts only imply it.
pub fn names_a_charge(text: &str) -> bool {
    DOUBTS.iter().filter(|words| words.ends_with("charged") || words.ends_with("billed")).any(|words| text.contains(words))
}

/// Why a job failed, with `note` on what is left of it. That it may be charged is said once: a reason that
/// says so already takes only the rest of the note.
pub(crate) fn with_note(reason: &str, note: &str) -> String {
    if !names_a_charge(reason) || !names_a_charge(note) {
        return format!("{reason}; {note}");
    }
    let rest = without(note, names_a_charge);
    match rest.chars().next() {
        _ if rest == note => reason.to_owned(),
        // It goes on as a sentence of its own, still a part of what is said about the charge.
        Some(first) if first.is_uppercase() => format!("{}. {rest}", reason.trim_end_matches('.')),
        _ => format!("{reason}; {rest}"),
    }
}

/// Whether `text` leaves open that something was or will be paid for, in whatever words its adapter has for
/// it: "may still run and spend credits", "billing remains uncertain". Wider than [`says_may_be_billed`], as it
/// only takes words back.
fn leaves_it_open(text: &str) -> bool {
    const TAKEN: [&str; 8] = ["billed", "charged", "spent", "spend", "running", "created", "processed", "unresolved"];
    let soon = |rest: &str| rest.split_whitespace().take(6).any(|word| TAKEN.contains(&word.trim_matches(|c: char| !c.is_alphanumeric())));
    let billing = ["billing may ", "billing remains "].iter().any(|words| text.contains(words));
    says_may_be_billed(text) || billing || text.match_indices("may ").any(|(at, _)| text.get(at..).is_some_and(soon))
}

/// What a sentence starts with that says what to do about a job whose charge is open.
const ADVICE: [&str; 5] = ["check ", "look for ", "refresh option lists ", "run this card again", "running this card again"];

/// `text` without what it says about a charge that is still open and about getting its result, for a job
/// whose charge was settled since. A text that says nothing else stays as it is.
///
/// What an adapter says of the cause, the doubt and the advice comes as one text, to which [`with_note`] adds
/// more advice. Every sentence that leaves the charge open goes, and all advice after the first of them:
/// what a text says to do before that is about the cause.
pub fn without_doubt(text: &str) -> String {
    let mut doubted = false;
    let mut said = String::new();
    for part in text.split("; ") {
        let mut new_part = true;
        let mut only_doubt = false;
        for (at, sentence) in part.split(". ").enumerate() {
            let kept = if leaves_it_open(sentence) {
                doubted = true;
                let cause = cause_beside(sentence);
                // What follows a note on the charge alone is advice on it.
                only_doubt = at == 0 && cause.is_none();
                cause
            } else {
                let start = sentence.to_lowercase();
                (!only_doubt && !(doubted && ADVICE.iter().any(|advice| start.starts_with(advice)))).then(|| sentence.to_owned())
            };
            if let Some(kept) = kept {
                if !said.is_empty() {
                    said.push_str(if new_part { "; " } else { ". " });
                }
                said.push_str(&kept);
                new_part = false;
            }
        }
    }
    if said.is_empty() {
        return text.to_owned();
    }
    // The doubt may have been the last thing in brackets.
    let open = |text: &str| text.matches('(').count().saturating_sub(text.matches(')').count());
    if open(&said) > open(text) {
        said.push(')');
    }
    if text.ends_with('.') && !said.ends_with('.') {
        said.push('.');
    }
    said
}

/// What a sentence that leaves a charge open says besides: "it has finished and may have been billed, but its
/// file is gone", "it hasn't ended, so it may still be billed".
fn cause_beside(sentence: &str) -> Option<String> {
    if let Some((doubt, cause)) = sentence.split_once(", but ").filter(|(doubt, cause)| leaves_it_open(doubt) && !leaves_it_open(cause)) {
        // The kind of failure stands before both.
        let kind = doubt.rsplit_once(": ").map(|(kind, _)| kind).filter(|kind| !leaves_it_open(kind));
        return Some(kind.map_or_else(|| cause.to_owned(), |kind| format!("{kind}: {cause}")));
    }
    let cause = |link| sentence.split_once(link).map(|(cause, _)| cause).filter(|cause| !leaves_it_open(cause));
    [", so ", ", because "].into_iter().find_map(cause).map(str::to_owned)
}

/// `text` without the sentences that `open` picks and the advice after a note that begins with one, for [`with_note`].
fn without(text: &str, open: impl Fn(&str) -> bool) -> String {
    let mut parts = Vec::new();
    for (at, part) in text.split("; ").enumerate() {
        let mut sentences = part.split(". ").peekable();
        // What follows such a note is advice on the same charge.
        if at > 0 && sentences.peek().is_some_and(|first| open(first)) {
            continue;
        }
        let kept: Vec<&str> = sentences.filter(|sentence| !open(sentence)).collect();
        if !kept.is_empty() {
            parts.push(kept.join(". "));
        }
    }
    if parts.is_empty() {
        return text.to_owned();
    }
    let mut said = parts.join("; ");
    if text.ends_with('.') && !said.ends_with('.') {
        said.push('.');
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run_jobs::{Cause, JobCharge};
    use nodecraft_types::{CanvasId, Currency, Money, NodeId};

    fn job(state: JobState) -> JobView {
        let view = JobView::fixture(CanvasId::from_bytes([1; 16]), NodeId::from_bytes([2; 16]), state);
        JobView { provider: Some("mock".into()), priced: true, sent: true, ..view }
    }
    fn lost() -> JobState {
        JobState::Failed { reason: "x".into(), cause: Some(Cause::Network) }
    }
    fn running() -> JobState {
        JobState::Running { attempt: 1, waiting: false, position: None, fraction: None, message: None, reconnecting: false }
    }

    #[test]
    fn the_usage_log_decides_over_how_the_job_ended() {
        let usd = Some(Money::new(Currency::USD, 5));
        let none = JobCharge::default();
        for (charge, billed) in [
            (JobCharge { released: true, ..none }, Billed::No),
            (JobCharge { moved: true, ..none }, Billed::No),
            (JobCharge { settled: usd, ..none }, Billed::Yes),
            (JobCharge { unresolved: usd, ..none }, Billed::Maybe),
            // An earlier try of it is still open.
            (JobCharge { settled: usd, unresolved: usd, ..none }, Billed::Maybe),
        ] {
            for state in [lost(), JobState::Cancelled, JobState::Done] {
                let view = JobView { charge: Some(charge), ..job(state.clone()) };
                assert_eq!(view.billed(), billed, "{state:?} {charge:?}");
                assert_eq!(view.may_have_been_charged(), billed != Billed::No && state != JobState::Done, "{state:?} {charge:?}");
                assert_eq!(view.is_open_charge(), billed == Billed::Maybe);
            }
        }
    }

    #[test]
    fn without_a_word_in_the_log_what_could_not_be_ruled_out_stays_open() {
        assert_eq!(job(lost()).billed(), Billed::Maybe);
        assert_eq!(job(JobState::Cancelled).billed(), Billed::Maybe);
        assert_eq!(job(JobState::Done).billed(), Billed::Yes);
        assert_eq!(JobView { arrived: true, ..job(lost()) }.billed(), Billed::Yes, "its result is there");
        assert_eq!(job(running()).billed(), Billed::Maybe);
        assert!(job(running()).may_still_be_billed() && !job(running()).may_have_been_charged() && !job(running()).is_open_charge());
        assert_eq!(job(JobState::Failed { reason: "x".into(), cause: Some(Cause::Auth) }).billed(), Billed::No, "refused outright");
        for state in [lost(), JobState::Cancelled, JobState::Queued, running()] {
            assert_eq!(JobView { sent: false, ..job(state) }.billed(), Billed::No, "never sent");
        }
    }

    /// The log says that a refusal's charge is open, and so does every place that speaks of its cost.
    /// But nothing was made that a second run would pay for twice.
    #[test]
    fn a_refusal_nobody_proved_is_an_open_charge_and_can_be_run_again() {
        let refused = JobState::Failed { reason: "x".into(), cause: Some(Cause::BlockedContent) };
        let open = JobCharge { unresolved: Some(Money::new(Currency::USD, 5)), ..JobCharge::default() };
        let view = JobView { charge: Some(open), ..job(refused) };
        assert!(view.is_open_charge() && !view.may_have_been_charged());
        // Its provider had taken it: then what it made may have been billed.
        assert!(JobView { reported_sent: true, ..view }.may_have_been_charged());
    }

    #[test]
    fn a_failure_and_the_note_on_it_say_once_that_it_may_be_charged() {
        let lost = "it may have been charged. Run this card again, unchanged, to get its result without paying twice";
        for (reason, note, said) in [
            ("no answer", lost, "no answer; it may have been charged. Run this card again, unchanged, to get its result without paying twice"),
            (
                "no answer; it may have been billed",
                lost,
                "no answer; it may have been billed. Run this card again, unchanged, to get its result without paying twice",
            ),
            ("no answer; it may have been billed", "it may have been charged; look for it there", "no answer; it may have been billed; look for it there"),
            // Another thing than its charge.
            ("no answer; it may have been billed", "the provider may still finish it", "no answer; it may have been billed; the provider may still finish it"),
            ("no answer; it may have been billed", "it may have been charged", "no answer; it may have been billed"),
        ] {
            assert_eq!(with_note(reason, note), said);
        }
    }

    #[test]
    fn free_work_and_a_result_paid_for_before_are_never_billed() {
        for state in [lost(), JobState::Cancelled, JobState::Done, running()] {
            assert_eq!(JobView { priced: false, ..job(state.clone()) }.billed(), Billed::No, "{state:?}");
            assert_eq!(JobView { paid_before: true, ..job(state.clone()) }.billed(), Billed::No, "{state:?}");
            assert_eq!(JobView { skipped: true, ..job(state) }.billed(), Billed::No);
        }
    }

    /// The string literals of a Rust source, without its comments and the tests at its end.
    fn literals(source: &str) -> Vec<String> {
        let source = source.replace("\r\n", "\n");
        // A module in a file of its own may be named anywhere.
        let own_tests = |at: &usize| source[*at..].lines().nth(1).is_some_and(|line| line.starts_with("mod ") && line.ends_with('{'));
        let end = source.match_indices("#[cfg(test)]\n").map(|(at, _)| at).find(own_tests).unwrap_or(source.len());
        let mut found = Vec::new();
        let mut rest = &source[..end];
        while let Some(at) = rest.find(['"', '/', '\'']) {
            let (before, from) = rest.split_at(at);
            if from.starts_with("//") {
                rest = from.split_once('\n').map_or("", |(_, next)| next);
            } else if let Some(next) = from.strip_prefix("'\"'").or_else(|| from.strip_prefix("'\\\"'")) {
                rest = next;
            } else if !from.starts_with('"') {
                rest = &from[1..];
            } else if before.ends_with("r#") {
                let (raw, next) = from[1..].split_once("\"#").expect("a raw string ends");
                found.push(raw.to_owned());
                rest = next;
            } else {
                let mut chars = from.char_indices().skip(1);
                let mut text = String::new();
                rest = loop {
                    match chars.next().expect("a string ends") {
                        (end, '"') => break &from[end + 1..],
                        (_, '\\') => text.extend(chars.next().map(|(_, escaped)| escaped)),
                        (_, c) => text.push(c),
                    }
                };
                // A line that ends in a backslash goes on without the break and the indent.
                found.push(text.split('\n').enumerate().map(|(line, words)| if line == 0 { words } else { words.trim_start() }).collect());
            }
        }
        found
    }

    /// The adapters each have their own words for a charge that is open. A new one that [`without_doubt`]
    /// doesn't know would leave a job a person settled saying that it may have been billed.
    #[test]
    fn every_doubt_about_a_charge_in_the_adapters_texts_is_known_here() {
        const MONEY: [&str; 5] = ["bill", "charge", "spend", "spent", "uncertain"];
        const OPEN: [&str; 5] = ["may", "might", "remain", "remains", "could"];
        let doubt = |text: &str| {
            let words: Vec<String> = text.split(|c: char| !c.is_alphanumeric()).map(str::to_lowercase).collect();
            words.iter().any(|word| MONEY.iter().any(|money| word.contains(money))) && words.iter().any(|word| OPEN.contains(&word.as_str()))
        };
        let (mut folders, mut doubts, mut missed) = (vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../providers/src")], 0, Vec::new());
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_stem().unwrap().to_string_lossy().into_owned();
                if name.ends_with("tests") {
                    continue;
                }
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    for text in literals(&std::fs::read_to_string(&path).unwrap()) {
                        let sentences = || text.split("; ").flat_map(|part| part.split(". "));
                        if !sentences().any(doubt) {
                            continue;
                        }
                        doubts += 1;
                        let left = without_doubt(&format!("it failed; {}", text.trim_start_matches("; ")));
                        if left.split("; ").flat_map(|part| part.split(". ")).any(doubt) {
                            missed.push(format!("{}: {text}\n    leaves: {left}", path.display()));
                        }
                    }
                }
            }
        }
        assert!(doubts > 40, "only {doubts} found: are the adapters still there?");
        missed.sort();
        assert!(missed.is_empty(), "leaves_it_open doesn't know these words:\n{}", missed.join("\n"));
    }

    #[test]
    fn a_source_gives_its_texts_whatever_its_line_ends() {
        let source = "#[cfg(test)]\nmod tests;\n// \"no\"\nlet a = \"it \\\n    said \\\"so\\\"\"; let q = '\"';\nf(r#\"a \"raw\" one\"#, 'x', \"last\");\n#[cfg(test)]\nmod tests {\n\"no\"\n}";
        for source in [source.to_owned(), source.replace('\n', "\r\n")] {
            assert_eq!(literals(&source), ["it said \"so\"", "a \"raw\" one", "last"]);
        }
    }

    #[test]
    fn a_settled_charge_takes_the_doubt_out_of_the_words() {
        assert_eq!(without_doubt("the reply was lost; it may have been charged"), "the reply was lost");
        assert_eq!(without_doubt("Run it again; it may already have been charged."), "Run it again.");
        assert_eq!(without_doubt("it may have been charged"), "it may have been charged", "nothing else to say");
        assert_eq!(without_doubt("a; b"), "a; b");
        let advice = "no answer; it may have been charged. Run this card again, unchanged, to get its result without paying twice";
        assert_eq!(without_doubt(advice), "no answer");
        assert_eq!(without_doubt("the image was withheld. It may have been billed"), "the image was withheld");
        let kept = "couldn't get its result from the provider (no route); run its card again to try now, or it is followed when NodeCraft next starts";
        assert!(says_may_be_billed(kept));
        assert_eq!(without_doubt(kept), "couldn't get its result from the provider (no route)");
        let closed = "couldn't get its result from the provider (no route; it may have been billed); run its card again to try now, or it is followed when NodeCraft next starts";
        assert_eq!(without_doubt(closed), "couldn't get its result from the provider (no route)");
        assert!(says_may_be_billed("it may already have been charged") && !says_may_be_billed("rate limited"));
        // Without a doubt nothing goes, advice neither.
        for whole in [
            "no such model. Check the settings; check your account. Run this card again.",
            "it was refused: links may expire (after an hour), so upload it again; look for it there",
        ] {
            assert_eq!(without_doubt(whole), whole);
        }
    }
}
