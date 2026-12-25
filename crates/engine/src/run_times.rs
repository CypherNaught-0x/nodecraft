//! How long runs of each model took, so a job whose provider reports no progress can say what is
//! usual: the median of this person's last runs, or the catalog's time hint before there are
//! enough of them.
//!
//! It is kept beside the run journal, in a file of its own: it is a convenience, so a damaged or
//! unwritable one is ignored, and it never puts the journal at risk.
use serde::{Deserialize, Serialize};

const VERSION: u32 = 1;
/// Models remembered; the one used longest ago is dropped first.
const MAX_MODELS: usize = 256;
/// Last runs remembered for each model.
const MAX_RUNS: usize = 9;
/// Runs of a model needed before their median replaces the catalog's hint.
const ENOUGH: usize = 3;
/// Longest provider or model name remembered.
const MAX_NAME: usize = 256;
/// Longest run remembered: a day.
const MAX_MS: u64 = 24 * 60 * 60 * 1000;
/// Largest file read back.
pub const MAX_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Model {
    provider: String,
    model: String,
    /// Oldest first.
    ms: Vec<u64>,
}

/// See the module docs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunTimes {
    version: u32,
    /// The one used last at the end.
    models: Vec<Model>,
}

impl RunTimes {
    /// Remembers that a run of `model` finished in `ms`.
    pub fn note(&mut self, provider: &str, model: &str, ms: u64) {
        if provider.len() > MAX_NAME || model.len() > MAX_NAME {
            return;
        }
        let known = self.models.iter().position(|known| known.provider == provider && known.model == model);
        let mut entry = match known {
            Some(at) => self.models.remove(at),
            None => Model { provider: provider.to_owned(), model: model.to_owned(), ms: Vec::new() },
        };
        entry.ms.push(ms.min(MAX_MS));
        self.models.push(entry);
        self.trim();
    }

    /// What a run of `model` usually takes, given the catalog's `hint_ms`.
    pub fn typical_ms(&self, provider: &str, model: &str, hint_ms: Option<u64>) -> Option<u64> {
        let runs = self.models.iter().find(|known| known.provider == provider && known.model == model).map(|known| known.ms.as_slice()).unwrap_or_default();
        if runs.len() < ENOUGH && hint_ms.is_some() {
            return hint_ms;
        }
        let mut sorted = runs.to_vec();
        sorted.sort_unstable();
        sorted.get(sorted.len() / 2).copied()
    }

    /// Reads a saved file. One that is damaged, too big or of another version counts as empty.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let read = (bytes.len() <= MAX_BYTES).then(|| serde_json::from_slice::<Self>(bytes).ok()).flatten();
        let mut times = read.filter(|times| times.version == VERSION).unwrap_or_default();
        times.models.retain(|known| known.provider.len() <= MAX_NAME && known.model.len() <= MAX_NAME);
        for known in &mut times.models {
            known.ms.iter_mut().for_each(|ms| *ms = (*ms).min(MAX_MS));
        }
        times.trim();
        times
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(&Self { version: VERSION, models: self.models.clone() }).unwrap_or_default()
    }

    fn trim(&mut self) {
        let extra = self.models.len().saturating_sub(MAX_MODELS);
        self.models.drain(..extra);
        for known in &mut self.models {
            let extra = known.ms.len().saturating_sub(MAX_RUNS);
            known.ms.drain(..extra);
        }
    }
}

/// `ms` as a clock shows it: `1:40`, or `1:02:05` past an hour.
pub(crate) fn clock(ms: u64) -> String {
    let seconds = ms / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

/// `ms` in round words: `20 s`, `2 min`, `3 h`.
pub(crate) fn round(ms: u64) -> String {
    let seconds = ms.saturating_add(999) / 1000;
    match seconds {
        0..=5 => "5 s".into(),
        6..=55 => format!("{} s", seconds.div_ceil(5) * 5),
        56..=5400 => format!("{} min", (seconds.saturating_add(30) / 60).max(1)),
        _ => format!("{} h", seconds.saturating_add(1800) / 3600),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_persons_own_runs_replace_the_catalogs_hint_once_there_are_enough() {
        let mut times = RunTimes::default();
        assert_eq!(times.typical_ms("fal", "wan", Some(30_000)), Some(30_000));
        assert_eq!(times.typical_ms("fal", "wan", None), None);
        times.note("fal", "wan", 180_000);
        assert_eq!(times.typical_ms("fal", "wan", Some(30_000)), Some(30_000), "one run may be an exception");
        assert_eq!(times.typical_ms("fal", "wan", None), Some(180_000), "better than nothing");
        times.note("fal", "wan", 170_000);
        times.note("fal", "wan", 900_000);
        assert_eq!(times.typical_ms("fal", "wan", Some(30_000)), Some(180_000), "the median ignores a slow one");
        assert_eq!(times.typical_ms("replicate", "wan", Some(5_000)), Some(5_000), "each provider for itself");
        for _ in 0..MAX_RUNS {
            times.note("fal", "wan", 60_000);
        }
        assert_eq!(times.typical_ms("fal", "wan", None), Some(60_000), "old runs are forgotten");
    }

    #[test]
    fn it_round_trips_and_stays_small_whatever_the_file_holds() {
        let mut times = RunTimes::default();
        for n in 0..=MAX_MODELS {
            times.note("p", &format!("m{n}"), 1000);
        }
        times.note("p", &"x".repeat(MAX_NAME + 1), 1000);
        assert_eq!(times.models.len(), MAX_MODELS);
        assert_eq!(times.typical_ms("p", "m0", None), None, "the oldest went first");
        let bytes = times.to_bytes();
        assert!(bytes.len() < MAX_BYTES);
        assert_eq!(RunTimes::from_bytes(&bytes).models, times.models);
        for damaged in [&b"{"[..], b"null", br#"{"version":2,"models":[{"provider":"p","model":"m","ms":[1]}]}"#, &vec![b' '; MAX_BYTES + 1]] {
            assert!(RunTimes::from_bytes(damaged).models.is_empty());
        }
        let hostile = br#"{"version":1,"models":[{"provider":"p","model":"m","ms":[18446744073709551615,1,2,3,4,5,6,7,8,9,18446744073709551615]}]}"#;
        assert_eq!(RunTimes::from_bytes(hostile).models[0].ms, [2, 3, 4, 5, 6, 7, 8, 9, MAX_MS]);
        assert_eq!(RunTimes::from_bytes(br#"{"version":1,"models":[{"provider":"p","model":"m","ms":[]}]}"#).typical_ms("p", "m", None), None);
    }

    #[test]
    fn times_read_naturally() {
        assert_eq!((clock(9_999), clock(100_000), clock(3_725_000)), ("0:09".into(), "1:40".into(), "1:02:05".into()));
        for (ms, said) in [(0, "5 s"), (12_000, "15 s"), (30_000, "30 s"), (58_000, "1 min"), (89_000, "1 min"), (100_000, "2 min"), (7_200_000, "2 h")] {
            assert_eq!(round(ms), said, "{ms}");
        }
        assert!(!round(u64::MAX).is_empty() && !clock(u64::MAX).is_empty());
    }
}
