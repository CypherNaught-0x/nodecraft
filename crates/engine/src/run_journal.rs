//! What the run host keeps across a restart (#508): the usage log, and the provider handle of
//! every paid job that was submitted and hasn't ended.
//!
//! The host saves the journal whenever either changes ([`crate::run_host::RunHost::open_journal`]),
//! so a crash loses at most what changed since the last pump. On the next launch the log comes
//! back with its open reservations, each submitted job is resumed (polled, never sent again) and
//! its charge settled when it ends, and an open reservation with no handle (its submit may or may
//! not have reached the provider) is charged as unresolved, unless its adapter staged the request
//! before sending it (#664): that one is sent again byte for byte under the same key, so the
//! provider answers with the request it may already have accepted. One that was stopped is not
//! sent again.
use crate::jobs::sent_key;
use crate::key_marks::{KeyMark, Whose};
use crate::run_times::RunTimes;
#[cfg(not(target_arch = "wasm32"))]
use nodecraft_exec::cost::UsageEntry;
use nodecraft_exec::cost::UsageLog;
use nodecraft_exec::run::{JobRequest, ResumeRecipe};
use nodecraft_nodes::GenerateOutput;
use nodecraft_providers::{JobHandle, StagedSubmit};
use nodecraft_types::{CanvasId, Error, ErrorKind, Money, NodeId, ProjectId, ProviderTarget};
use serde::{Deserialize, Serialize};

/// The journal's format version.
pub const JOURNAL_VERSION: u32 = 1;
/// Largest journal file read back; a bigger one is refused rather than loaded, and never
/// written. Room for a usage log at its own bounds (listed text, pending and retired charges)
/// with every submitted job.
pub const MAX_JOURNAL_BYTES: usize = 256 * 1024 * 1024;
/// Most submitted jobs a journal holds; admission bounds what a host runs at once far below it.
pub const MAX_SUBMITTED: usize = 4096;
/// Launches a submitted job waits for its project to be open again, or for its provider to be
/// reached, before it is given up on and its charge settled as unresolved.
pub const MAX_PARKED_LAUNCHES: u32 = 30;
/// Times a job's provider may answer without giving its result (a refused key, a download link
/// that expired) before NodeCraft stops asking for that job. Not reaching the provider at all
/// doesn't count, nor does its putting us off (a rate limit, an overload).
pub const MAX_ANSWERS: u32 = 5;

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// See the module docs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    pub version: u32,
    pub usage: UsageLog,
    #[serde(default)]
    pub submitted: Vec<Submitted>,
}

/// A paid job the provider accepted and that hasn't ended: enough to poll it again, settle its
/// charge, and record its result on its card. Or one whose request was staged and may have been
/// sent, with no handle back yet (#664): its handle is empty, and `staged` is sent again exactly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submitted {
    pub project: ProjectId,
    pub canvas: CanvasId,
    pub node: NodeId,
    pub target: ProviderTarget,
    /// The scheduler's idempotency key; the key sent is `sent_key(key, generation)`.
    pub key: String,
    pub generation: u32,
    pub handle: JobHandle,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate: Option<Money>,
    /// Whether it is charged: a free job has no reservation to settle.
    #[serde(default)]
    pub priced: bool,
    /// Where its outputs go on the card.
    pub routes: Vec<GenerateOutput>,
    /// The generation to record; `None` for a job whose step needs other jobs too (fanned out or
    /// several jobs), which is followed to its end so its charge settles, but not recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<ResumeRecipe>,
    /// Launches it has come back at without ending (see [`MAX_PARKED_LAUNCHES`]). A stopped request
    /// that a launch looked at, and kept for its card's next run, counts from there again.
    #[serde(default)]
    pub launches: u32,
    /// How often its provider was asked for the result, answered, and gave none (see
    /// [`MAX_ANSWERS`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub answered: u32,
    /// The request its adapter staged before sending it, while no handle is known (#664).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<StagedSubmit>,
    /// A person stopped it, or its card, before it ended: after a restart the provider is asked
    /// to stop it again, and a request that may not have been sent yet isn't sent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    /// It ended here without its result, and was shown so. It is kept for its card's next run, and a
    /// launch that doesn't follow it says nothing more about it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
    /// The mark of the key it was sent with, while no handle is known: whoever asks for it again compares
    /// it with the key in use then ([`crate::key_marks`]). `None` in entries of earlier versions, and where
    /// the key couldn't be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_with: Option<KeyMark>,
    /// Whether that was another key than the one in use when it was last looked at, or nobody could tell:
    /// a launch then doesn't wait for its provider and its project to look again, only its card's next run
    /// does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub elsewhere: bool,
    /// For a plugin provider's job, the grant it was sent under (#174): after a restart it is
    /// followed only if that same grant still stands. A plugin job saved without one (by an
    /// earlier NodeCraft) is given up rather than followed under whatever grant stands now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<PluginGrant>,
    /// What it asked for, so that a run asking for the same follows it rather than sending
    /// another, once it failed here without the provider saying it is over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<JobRequest>,
    /// Set for a job of a card inside a technique, whose next run takes its result up if it can't go
    /// on the card. `None` for any other card's, and in entries saved before NodeCraft noted it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub technique: Option<InTechnique>,
}

/// What a job of a card inside a technique made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InTechnique {
    /// The batch item it was for; none outside a batch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<u32>,
}

impl Submitted {
    /// Whether it costs something, or may: what may be said to be paid for.
    pub(crate) fn is_paid(&self) -> bool {
        self.priced && crate::run_jobs::costs(self.estimate)
    }

    /// Whether the reply to it was lost, or it may not have been sent yet: there is no handle to ask by.
    pub(crate) fn is_lost(&self) -> bool {
        self.handle.remote_id.is_empty()
    }

    /// Whether it can be asked for with the key `now`. Sent again under its idempotency key to another
    /// account it would be a new job there, bought under the entry of the usage log that stands for this
    /// one: so it isn't, neither by a launch nor by its card's next run. One with a handle is only
    /// followed, whichever key works.
    pub(crate) fn whose(&self, now: Option<KeyMark>) -> Whose {
        if self.is_lost() { Whose::of(self.sent_with, now) } else { Whose::Same }
    }
}

/// Which grant of which package version a plugin job was sent under.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginGrant {
    pub package: String,
    pub digest: String,
    pub epoch: u64,
}

impl PluginGrant {
    pub fn of(stamp: &crate::plugin_runtime::PluginStamp) -> Self {
        Self { package: stamp.package.as_str().to_owned(), digest: stamp.digest.to_string(), epoch: stamp.epoch }
    }
}

impl Submitted {
    /// The key the provider got, which its charge is logged under.
    pub fn sent_key(&self) -> String {
        sent_key(&self.key, self.generation)
    }
}

impl Journal {
    /// Reads a saved journal, refusing one that is too big, of a newer version, or malformed.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_JOURNAL_BYTES {
            return Err(Error::new(ErrorKind::InvalidInput, "the run journal is too large to read"));
        }
        let journal: Self = serde_json::from_slice(bytes).map_err(|e| Error::new(ErrorKind::InvalidInput, format!("the run journal is damaged: {e}")))?;
        if journal.version != JOURNAL_VERSION {
            return Err(Error::new(ErrorKind::Unsupported, format!("the run journal has version {}, which this NodeCraft can't read", journal.version)));
        }
        if journal.submitted.len() > MAX_SUBMITTED {
            return Err(Error::new(ErrorKind::InvalidInput, "the run journal lists too many jobs"));
        }
        Ok(journal)
    }

    /// The journal as saved, refusing one [`Self::from_bytes`] would refuse.
    pub fn to_bytes(&self) -> Result<Vec<u8>, Error> {
        if self.submitted.len() > MAX_SUBMITTED {
            return Err(Error::new(ErrorKind::Busy, "too many jobs are waiting to be followed to save them all"));
        }
        let bytes = serde_json::to_vec(self).map_err(|e| Error::new(ErrorKind::Internal, format!("the run journal can't be written: {e}")))?;
        if bytes.len() > MAX_JOURNAL_BYTES {
            return Err(Error::new(ErrorKind::Busy, "the run journal is too large to save"));
        }
        Ok(bytes)
    }

    /// This journal with `before` in it: an earlier release couldn't read that one, moved it away and
    /// began this one, empty. `None` when they can't be put together without losing a charge.
    #[cfg(not(target_arch = "wasm32"))]
    fn joined(self, before: Self) -> Option<Self> {
        let known = |entry: &UsageEntry| {
            let target = ProviderTarget::new(&entry.provider, entry.instance);
            target.is_ok_and(|target| self.usage.charge_target(&target, &entry.idempotency_key).is_some())
        };
        // It is in here already, and was only not removed: what is known since stands.
        if before.usage.entries().chain(before.usage.pending()).any(known) {
            return Some(self);
        }
        let usage = if before.usage.is_empty() {
            self.usage.clone()
        } else {
            // Its job is in one of the two and goes on: its charge isn't for a person to decide.
            let followed = |entry: &UsageEntry| {
                let is = |job: &Submitted| {
                    job.target.adapter() == entry.provider && job.target.instance() == entry.instance && job.sent_key() == entry.idempotency_key
                };
                before.submitted.iter().chain(&self.submitted).any(is)
            };
            // A log that let old charges go can only be the one that takes over.
            let taken = |mut into: UsageLog, other: &UsageLog| into.take_over_with(other, followed).is_ok().then_some(into);
            taken(before.usage.clone(), &self.usage).or_else(|| taken(self.usage.clone(), &before.usage))?
        };
        let mut submitted = before.submitted;
        submitted.retain(|job| !self.submitted.iter().any(|mine| mine.target == job.target && mine.sent_key() == job.sent_key()));
        submitted.extend(self.submitted);
        (submitted.len() <= MAX_SUBMITTED).then_some(Self { version: JOURNAL_VERSION, usage, submitted })
    }
}

/// `kept`: a place on disk to keep a host's journal, held results or shared spending in. In the
/// browser there is none and nothing ever sets one, which the compiler can't see: read through this,
/// the code that only fills such a place stays out of the browser build.
pub(crate) fn on_disk<T>(kept: Option<T>) -> Option<T> {
    if cfg!(target_arch = "wasm32") { None } else { kept }
}

/// Where a host keeps its journal.
pub trait JournalStore: Send {
    /// The saved journal, or `None` when there is none yet.
    fn load(&self) -> Result<Option<Journal>, Error>;
    fn save(&self, journal: &Journal) -> Result<(), Error>;
    /// Moves a journal that couldn't be read out of the way, so the next save doesn't replace
    /// what someone may still recover from it.
    fn set_aside(&self) -> Result<(), Error> {
        Ok(())
    }
    /// How long earlier runs took. Only a hint, so what can't be read is empty.
    fn load_times(&self) -> RunTimes {
        RunTimes::default()
    }
    /// Keeps the run times; one that can't be saved is only forgotten.
    fn save_times(&self, _: &RunTimes) {}
}

/// A journal in memory: for tests, and hosts with nowhere to save (it doesn't survive the process).
#[derive(Clone, Default)]
pub struct MemoryJournal(std::sync::Arc<std::sync::Mutex<Option<Vec<u8>>>>);

impl MemoryJournal {
    fn bytes(&self) -> std::sync::MutexGuard<'_, Option<Vec<u8>>> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    /// The journal as last saved.
    pub fn saved(&self) -> Option<Journal> {
        self.bytes().as_deref().and_then(|bytes| Journal::from_bytes(bytes).ok())
    }
}

impl JournalStore for MemoryJournal {
    fn load(&self) -> Result<Option<Journal>, Error> {
        self.bytes().as_deref().map(Journal::from_bytes).transpose()
    }
    fn save(&self, journal: &Journal) -> Result<(), Error> {
        *self.bytes() = Some(journal.to_bytes()?);
        Ok(())
    }
}

/// A journal in a file, replaced atomically on every save so a crash mid-write keeps the last one.
///
/// An earlier release that can't read it moves it aside and begins another, so that going back to one
/// for a while would lose what was spent and the jobs that are followed. Loading puts what was moved
/// aside and can be read back in, and the next save lets that file go.
#[cfg(not(target_arch = "wasm32"))]
pub struct FileJournal {
    path: std::path::PathBuf,
    /// The files moved aside whose journals are in what was loaded.
    back: std::sync::Mutex<Vec<std::path::PathBuf>>,
}

/// Most journals moved aside that are kept; past it the last is replaced.
#[cfg(not(target_arch = "wasm32"))]
const MAX_ASIDE: u32 = 16;

#[cfg(not(target_arch = "wasm32"))]
impl FileJournal {
    /// A journal in `path`. One process at a time may use a path: the desktop keeps it beside
    /// its recovery journal, whose lock it holds.
    pub fn at(path: std::path::PathBuf) -> Self {
        Self { path, back: Default::default() }
    }
    /// The names of journals moved aside, in order; every release uses the first.
    fn aside(&self) -> impl Iterator<Item = std::path::PathBuf> {
        (0..MAX_ASIDE).map(|n| self.path.with_extension(if n == 0 { "json.damaged".into() } else { format!("json.damaged-{n}") }))
    }
    fn read(path: &std::path::Path) -> Result<Option<Journal>, Error> {
        use std::io::Read;
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::new(ErrorKind::Internal, format!("the run journal can't be read: {e}"))),
        };
        let mut bytes = Vec::new();
        let cap = u64::try_from(MAX_JOURNAL_BYTES).unwrap_or(u64::MAX).saturating_add(1);
        file.take(cap).read_to_end(&mut bytes).map_err(|e| Error::new(ErrorKind::Internal, format!("the run journal can't be read: {e}")))?;
        Journal::from_bytes(&bytes).map(Some)
    }
    /// The run times' file, beside the journal.
    fn times(&self) -> std::path::PathBuf {
        self.path.with_file_name("run-times.json")
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl JournalStore for FileJournal {
    fn load(&self) -> Result<Option<Journal>, Error> {
        let mut journal = Self::read(&self.path)?;
        let mut back = Vec::new();
        for path in self.aside() {
            let Ok(Some(before)) = Self::read(&path) else { continue };
            let joined = match journal.clone() {
                Some(journal) => journal.joined(before),
                None => Some(before),
            };
            if joined.is_some() {
                (journal, _) = (joined, back.push(path));
            } else {
                log::warn!("a run journal that was moved aside can't be put back: {}", path.display());
            }
        }
        *self.back.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = back;
        Ok(journal)
    }
    fn save(&self, journal: &Journal) -> Result<(), Error> {
        let bytes = journal.to_bytes()?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::new(ErrorKind::Internal, format!("the run journal's folder can't be made: {e}")))?;
        }
        craft_atomic::atomic_write(&self.path, &bytes).map_err(|e| Error::new(ErrorKind::Internal, format!("the run journal can't be saved: {e}")))?;
        for path in self.back.lock().unwrap_or_else(std::sync::PoisonError::into_inner).drain(..) {
            // One that stays is known to be in here by its charges.
            let _ = std::fs::remove_file(path);
        }
        Ok(())
    }
    fn load_times(&self) -> RunTimes {
        use std::io::Read;
        let mut bytes = Vec::new();
        let cap = u64::try_from(crate::run_times::MAX_BYTES).unwrap_or(u64::MAX).saturating_add(1);
        match std::fs::File::open(self.times()).and_then(|file| file.take(cap).read_to_end(&mut bytes)) {
            Ok(_) => RunTimes::from_bytes(&bytes),
            Err(_) => RunTimes::default(),
        }
    }
    fn save_times(&self, times: &RunTimes) {
        let _ = craft_atomic::atomic_write(&self.times(), &times.to_bytes());
    }
    fn set_aside(&self) -> Result<(), Error> {
        // Never over one that may be read again.
        let Some(aside) = self.aside().find(|path| !path.exists()).or_else(|| self.aside().last()) else { return Ok(()) };
        match std::fs::rename(&self.path, aside) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Error::new(ErrorKind::Internal, format!("the damaged run journal can't be moved aside: {e}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_journal_round_trips_and_hostile_files_are_refused() {
        let journal = Journal { version: JOURNAL_VERSION, ..Journal::default() };
        assert_eq!(Journal::from_bytes(&journal.to_bytes().unwrap()).unwrap(), journal);
        assert!(Journal::from_bytes(b"{").is_err());
        assert!(Journal::from_bytes(br#"{"version":2,"usage":{}}"#).is_err());
        assert!(Journal::from_bytes(br#"{"version":1,"usage":{},"extra":1}"#).is_err());
        assert!(Journal::from_bytes(&vec![b' '; MAX_JOURNAL_BYTES + 1]).is_err());
    }

    #[test]
    fn a_journal_that_couldnt_be_read_back_is_never_written() {
        let entry: Submitted = serde_json::from_value(serde_json::json!({
            "project": ProjectId::from_bytes([1; 16]), "canvas": CanvasId::from_bytes([2; 16]), "node": NodeId::from_bytes([3; 16]),
            "target": {"adapter": "mock"}, "key": "k", "generation": 0,
            "handle": {"remote_id": "r"}, "model": "m", "routes": []
        }))
        .unwrap();
        let journal = Journal { version: JOURNAL_VERSION, submitted: vec![entry; MAX_SUBMITTED + 1], ..Journal::default() };
        assert!(journal.to_bytes().is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn joining_two_journals_leaves_the_charges_of_jobs_that_go_on_open() {
        let job = |key: &str| -> Submitted {
            serde_json::from_value(serde_json::json!({
                "project": ProjectId::from_bytes([1; 16]), "canvas": CanvasId::from_bytes([2; 16]), "node": NodeId::from_bytes([3; 16]),
                "target": {"adapter": "mock"}, "key": key, "generation": 0, "priced": true,
                "handle": {"remote_id": key}, "model": "m", "routes": []
            }))
            .unwrap()
        };
        let journal = |followed: &str, lost: &str| {
            let mut usage = UsageLog::default();
            for key in [followed, lost] {
                let entry = UsageEntry {
                    at_ms: 1,
                    session: "app".into(),
                    node: NodeId::from_bytes([3; 16]),
                    provider: "mock".into(),
                    instance: None,
                    project: None,
                    model: "m".into(),
                    cost: Money::new(nodecraft_types::Currency::USD, 10),
                    idempotency_key: sent_key(key, 0),
                    status: nodecraft_exec::cost::Charge::Estimate,
                    basis: None,
                    quoted: None,
                };
                usage.record(entry).unwrap();
            }
            Journal { version: JOURNAL_VERSION, usage, submitted: vec![job(followed)] }
        };
        let joined = journal("since", "since, lost").joined(journal("before", "before, lost")).unwrap();
        let status = |key: &str| joined.usage.charge("mock", &sent_key(key, 0)).unwrap().status;
        assert_eq!(joined.submitted.len(), 2);
        assert_eq!([status("since"), status("before")], [nodecraft_exec::cost::Charge::Estimate; 2], "their jobs are followed");
        assert_eq!(status("since, lost"), nodecraft_exec::cost::Charge::Unresolved, "nobody follows it, and it may have been billed");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_file_journal_is_none_until_saved() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileJournal::at(dir.path().join("nested").join("runs.json"));
        assert_eq!(store.load().unwrap(), None);
        let journal = Journal { version: JOURNAL_VERSION, ..Journal::default() };
        store.save(&journal).unwrap();
        assert_eq!(store.load().unwrap(), Some(journal.clone()));
        assert_eq!(store.load_times(), RunTimes::default());
        let mut times = RunTimes::default();
        times.note("fal", "wan", 90_000);
        store.save_times(&times);
        assert_eq!(store.load_times().typical_ms("fal", "wan", None), Some(90_000));
        std::fs::write(dir.path().join("nested").join("run-times.json"), b"{").unwrap();
        assert_eq!(store.load_times(), RunTimes::default(), "a damaged file is only forgotten");
        std::fs::write(dir.path().join("nested").join("runs.json"), b"{").unwrap();
        assert!(store.load().is_err());
        store.set_aside().unwrap();
        assert_eq!(store.load().unwrap(), None, "a damaged journal is moved aside, not overwritten");
        assert!(dir.path().join("nested").join("runs.json.damaged").exists());
    }
}
