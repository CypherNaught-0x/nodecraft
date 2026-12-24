//! Where held results (#369) are kept across a restart (#614).
//!
//! Each held result is one record, written once when it is held and removed when it is placed,
//! recorded or discarded, so large media are never rewritten (the run journal, by contrast, is
//! rewritten on every usage change). A record is a magic line, two JSON headers, each after its
//! length, and the bytes of the outputs, back to back. The first header only says the version, in a
//! form that every NodeCraft reads; the second says where the result goes, what recording it needs,
//! and its outputs with the length of each one's bytes.
//!
//! All the records together are bounded by [`MAX_HELD_STORE_BYTES`]: a result that would go over
//! is still held, in memory only, and the queue panel says it won't survive a restart. A record
//! that can't be read is set aside, never overwritten.
use crate::run_journal::PluginGrant;
use nodecraft_exec::run::{JobRequest, ResumeRecipe};
use nodecraft_nodes::GenerateOutput;
use nodecraft_providers::{Completed, Output, Usage};
use nodecraft_types::{BillableUnits, CanvasId, Error, ErrorKind, Money, NodeId, ProjectId, ProviderTarget};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The record format's version. Version 1 has one header, and is still read.
pub const HELD_RECORD_VERSION: u32 = 2;
/// What stands before the header since version 2. NodeCraft 0.6.0 takes a header with a field it doesn't
/// know for damage, and only then looks at the version: this one it can read, so it sees that a newer
/// NodeCraft wrote the record and leaves it where it is. A later version changes the number alone.
const FIRST_HEADER: &[u8] = br#"{"version":2,"project":"00000000-0000-0000-0000-000000000000","canvas":"00000000-0000-0000-0000-000000000000","node":"00000000-0000-0000-0000-000000000000","provider":"","model":"","reason":"","routes":[],"outputs":[]}"#;
/// Most bytes all the saved records may take together; a single record is refused past it too.
pub const MAX_HELD_STORE_BYTES: u64 = 1024 * 1024 * 1024;
/// Most outputs a record lists.
const MAX_OUTPUTS: usize = 4096;
/// Most record files a store lists; a folder with more is read only this far.
pub const MAX_LISTED: usize = 1024;
/// What every record starts with.
const MAGIC: &[u8; 8] = b"NCHELD1\n";

/// A held result as saved: where it goes, what recording it needs, and what the provider returned.
#[derive(Clone, Debug, PartialEq)]
pub struct HeldRecord {
    pub project: ProjectId,
    pub canvas: CanvasId,
    pub node: NodeId,
    pub provider: String,
    pub model: String,
    pub reason: String,
    pub completed: Completed,
    pub routes: Vec<GenerateOutput>,
    pub recipe: Option<ResumeRecipe>,
    /// For the results of several items of one batch (#1239), in the order of `completed`'s outputs:
    /// what recording each needs. Empty for any other result.
    pub items: Vec<HeldItem>,
    /// Set on one job's result saved while the rest of its step was still running: which step it
    /// is part of, so the step's results come back together.
    pub part: Option<HeldPart>,
    /// The keys the provider got for the jobs it came from, so one that is also followed after a
    /// restart isn't held twice. Empty in records saved before NodeCraft kept them.
    pub sent: Vec<String>,
    /// Its jobs cost nothing. Not known for records saved before NodeCraft noted it, which count
    /// as paid for.
    pub free: bool,
    /// For what a card inside a technique made (#1239): the jobs it came from, in the order of
    /// `completed`'s outputs, by which a later run of the technique takes it up. Empty for any other
    /// result, and in records saved before NodeCraft kept them.
    pub jobs: Vec<HeldJob>,
}

/// One job of a held result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeldJob {
    /// How many outputs it returned.
    pub outputs: u32,
    /// The key its provider got.
    pub key: String,
    /// The batch item it was made for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billable_units: Option<BillableUnits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_ms: Option<u64>,
    /// What it asked for. `None` when its result isn't to be used again without being looked at:
    /// some of it is missing, or it couldn't be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<HeldAsked>,
}

/// What a job asked for, and whom: one that asks for the same can have its result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeldAsked {
    pub target: ProviderTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<PluginGrant>,
    pub request: JobRequest,
}

/// One batch item of a held result: its recipe, and which of the outputs are its.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeldItem {
    pub recipe: ResumeRecipe,
    /// How many outputs its job returned.
    pub outputs: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billable_units: Option<BillableUnits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_ms: Option<u64>,
}

/// The step a saved result is one job's part of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeldPart {
    /// The run's id, in hexadecimal.
    pub run: String,
    pub step: NodeId,
    /// The job's number in its run: a step's results are put back in this order.
    pub job: u64,
}

#[derive(Deserialize)]
struct Versioned {
    version: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    version: u32,
    project: ProjectId,
    canvas: CanvasId,
    node: NodeId,
    provider: String,
    model: String,
    reason: String,
    routes: Vec<GenerateOutput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recipe: Option<ResumeRecipe>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    items: Vec<HeldItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    part: Option<HeldPart>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sent: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    free: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    jobs: Vec<HeldJob>,
    #[serde(default)]
    usage: StoredUsage,
    outputs: Vec<StoredOutput>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cost: Option<Money>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    billable_units: Option<BillableUnits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    execution_ms: Option<u64>,
}

/// An output; inline bytes are listed by length and follow the header.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum StoredOutput {
    Text { text: String },
    Bytes { mime: String, len: u64 },
    Url { url: String, mime: Option<String> },
}

fn damaged(why: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, format!("the held result is damaged: {why}"))
}

/// The header `bytes` begin with, after its length, and what follows it.
fn header_of(bytes: &[u8]) -> Result<(&[u8], &[u8]), Error> {
    let (len, rest) = bytes.split_first_chunk::<4>().ok_or_else(|| damaged("it is cut short"))?;
    let len = usize::try_from(u32::from_le_bytes(*len)).map_err(|_| damaged("its header is too large"))?;
    rest.split_at_checked(len).ok_or_else(|| damaged("it is cut short"))
}

impl HeldRecord {
    /// The record as saved, refusing one bigger than [`MAX_HELD_STORE_BYTES`].
    pub fn to_bytes(&self) -> Result<Vec<u8>, Error> {
        let too_big = || Error::new(ErrorKind::Busy, "the held result is too large to save");
        let mut payload: u64 = 0;
        let outputs = self
            .completed
            .outputs
            .iter()
            .map(|output| match output {
                Output::Text(text) => StoredOutput::Text { text: text.clone() },
                Output::Bytes { mime, bytes } => {
                    let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                    payload = payload.saturating_add(len);
                    StoredOutput::Bytes { mime: mime.clone(), len }
                }
                Output::Url { url, mime } => StoredOutput::Url { url: url.clone(), mime: mime.clone() },
            })
            .collect();
        if payload > MAX_HELD_STORE_BYTES || self.completed.outputs.len() > MAX_OUTPUTS {
            return Err(too_big());
        }
        let usage = &self.completed.usage;
        let header = Header {
            version: HELD_RECORD_VERSION,
            project: self.project,
            canvas: self.canvas,
            node: self.node,
            provider: self.provider.clone(),
            model: self.model.clone(),
            reason: self.reason.clone(),
            routes: self.routes.clone(),
            recipe: self.recipe.clone(),
            items: self.items.clone(),
            part: self.part.clone(),
            sent: self.sent.clone(),
            free: self.free,
            jobs: self.jobs.clone(),
            usage: StoredUsage {
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cost: usage.cost,
                billable_units: usage.billable_units,
                execution_ms: usage.execution_ms,
            },
            outputs,
        };
        let header = serde_json::to_vec(&header).map_err(|e| Error::new(ErrorKind::Internal, format!("the held result can't be written: {e}")))?;
        let headers = [FIRST_HEADER, &header];
        let sizes = headers.iter().fold(MAGIC.len(), |size, header| size.saturating_add(4).saturating_add(header.len()));
        let total = u64::try_from(sizes).unwrap_or(u64::MAX).saturating_add(payload);
        if total > MAX_HELD_STORE_BYTES {
            return Err(too_big());
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(usize::try_from(total).map_err(|_| too_big())?).map_err(|_| too_big())?;
        bytes.extend_from_slice(MAGIC);
        for header in headers {
            bytes.extend_from_slice(&u32::try_from(header.len()).map_err(|_| too_big())?.to_le_bytes());
            bytes.extend_from_slice(header);
        }
        for output in &self.completed.outputs {
            if let Output::Bytes { bytes: data, .. } = output {
                bytes.extend_from_slice(data);
            }
        }
        Ok(bytes)
    }

    /// Reads a saved record, refusing one that is too big, of another version, or malformed.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_HELD_STORE_BYTES {
            return Err(damaged("it is too large to read"));
        }
        let rest = bytes.strip_prefix(MAGIC.as_slice()).ok_or_else(|| damaged("it isn't a held result"))?;
        let (mut header, mut payload) = header_of(rest)?;
        // Read on its own first: a newer version's header may have fields this one doesn't know,
        // and its record is to be left alone, not taken for a damaged one.
        let Versioned { version } = serde_json::from_slice(header).map_err(|e| damaged(&e.to_string()))?;
        match version {
            1 => {}
            HELD_RECORD_VERSION => (header, payload) = header_of(payload)?,
            _ => return Err(Error::new(ErrorKind::Unsupported, format!("the held result has version {version}, which this NodeCraft can't read"))),
        }
        let header: Header = serde_json::from_slice(header).map_err(|e| damaged(&e.to_string()))?;
        if header.outputs.len() > MAX_OUTPUTS {
            return Err(damaged("it lists too many outputs"));
        }
        let mut outputs = Vec::new();
        outputs.try_reserve_exact(header.outputs.len()).map_err(|_| damaged("it lists too many outputs"))?;
        for output in header.outputs {
            outputs.push(match output {
                StoredOutput::Text { text } => Output::Text(text),
                StoredOutput::Url { url, mime } => Output::Url { url, mime },
                StoredOutput::Bytes { mime, len } => {
                    let len = usize::try_from(len).map_err(|_| damaged("an output is too large"))?;
                    let (data, rest) = payload.split_at_checked(len).ok_or_else(|| damaged("an output is cut short"))?;
                    payload = rest;
                    Output::Bytes { mime, bytes: Arc::from(data) }
                }
            });
        }
        if !payload.is_empty() {
            return Err(damaged("it has bytes no output lists"));
        }
        let mut usage = Usage::default();
        usage.input_tokens = header.usage.input_tokens;
        usage.output_tokens = header.usage.output_tokens;
        usage.cost = header.usage.cost;
        usage.billable_units = header.usage.billable_units;
        usage.execution_ms = header.usage.execution_ms;
        Ok(Self {
            project: header.project,
            canvas: header.canvas,
            node: header.node,
            provider: header.provider,
            model: header.model,
            reason: header.reason,
            completed: Completed { outputs, usage, notice: None, cut_short: None },
            routes: header.routes,
            recipe: header.recipe,
            items: header.items,
            part: header.part,
            sent: header.sent,
            free: header.free,
            jobs: header.jobs,
        })
    }
}

/// What a store holds: its records' numbers and sizes, lowest first (at most [`MAX_LISTED`]),
/// the bytes of all of them, listed or not, and the highest number any record has had, set
/// aside ones included, so a new record never takes an old one's number.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub records: Vec<(u64, u64)>,
    pub bytes: u64,
    pub highest: u64,
}

/// Where a host keeps its held results, one record per result, named by a number the host picks.
/// The host writes records outside its own lock, so a store is shared between threads.
pub trait HeldStore: Send + Sync {
    fn list(&self) -> Result<Listing, Error>;
    /// Record `id`'s bytes, refusing more than [`MAX_HELD_STORE_BYTES`].
    fn read(&self, id: u64) -> Result<Vec<u8>, Error>;
    /// Saves record `id`, whole or not at all.
    fn write(&self, id: u64, bytes: &[u8]) -> Result<(), Error>;
    /// Removes record `id`; one that isn't there is already removed.
    fn remove(&self, id: u64) -> Result<(), Error>;
    /// Moves record `id`, which couldn't be read, out of the way, so it is neither listed again
    /// nor replaced.
    fn set_aside(&self, id: u64) -> Result<(), Error>;
    /// Most bytes all its records may take together; past [`MAX_HELD_STORE_BYTES`] it counts as that.
    fn capacity(&self) -> u64 {
        MAX_HELD_STORE_BYTES
    }
}

/// A record in memory, and whether it was set aside.
type MemoryRecord = (Vec<u8>, bool);

/// Records in memory: for tests, and hosts with nowhere to save (they don't survive the process).
#[derive(Clone, Default)]
pub struct MemoryHeld(Arc<std::sync::Mutex<std::collections::BTreeMap<u64, MemoryRecord>>>);

impl MemoryHeld {
    fn records(&self) -> std::sync::MutexGuard<'_, std::collections::BTreeMap<u64, MemoryRecord>> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    /// Replaces record `id` with `bytes` as they are, as a damaged file would be.
    pub fn put_raw(&self, id: u64, bytes: Vec<u8>) {
        self.records().insert(id, (bytes, false));
    }
    /// The numbers of the records set aside.
    pub fn set_aside_records(&self) -> Vec<u64> {
        self.records().iter().filter(|(_, (_, aside))| *aside).map(|(id, _)| *id).collect()
    }
}

fn size(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).unwrap_or(u64::MAX)
}

impl HeldStore for MemoryHeld {
    fn list(&self) -> Result<Listing, Error> {
        let records = self.records();
        let live = records.iter().filter(|(_, (_, aside))| !aside);
        Ok(Listing {
            records: live.clone().take(MAX_LISTED).map(|(id, (bytes, _))| (*id, size(bytes))).collect(),
            bytes: live.map(|(_, (bytes, _))| size(bytes)).fold(0, u64::saturating_add),
            highest: records.keys().next_back().copied().unwrap_or(0),
        })
    }
    fn read(&self, id: u64) -> Result<Vec<u8>, Error> {
        self.records()
            .get(&id)
            .filter(|(_, aside)| !aside)
            .map(|(bytes, _)| bytes.clone())
            .ok_or_else(|| Error::new(ErrorKind::NotFound, format!("no held result {id} is saved")))
    }
    fn write(&self, id: u64, bytes: &[u8]) -> Result<(), Error> {
        self.records().insert(id, (bytes.to_vec(), false));
        Ok(())
    }
    fn remove(&self, id: u64) -> Result<(), Error> {
        self.records().remove(&id);
        Ok(())
    }
    fn set_aside(&self, id: u64) -> Result<(), Error> {
        if let Some((_, aside)) = self.records().get_mut(&id) {
            *aside = true;
        }
        Ok(())
    }
}

/// Records as files `<id>.held` in a folder, each written atomically. One process at a time may
/// use a folder: the desktop keeps it beside its run journal, whose lock it holds.
#[cfg(not(target_arch = "wasm32"))]
pub struct FileHeld {
    dir: std::path::PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileHeld {
    pub fn at(dir: std::path::PathBuf) -> Self {
        Self { dir }
    }
    fn path(&self, id: u64) -> std::path::PathBuf {
        self.dir.join(format!("{id}.held"))
    }
}

/// The number in a record's file name (`<n>.held`), and whether it was set aside
/// (`<n>.held.damaged`, or `<n>.held.damaged-<k>`). Only the canonical form of `n` counts, so
/// every number listed names a file [`FileHeld`] can open.
#[cfg(not(target_arch = "wasm32"))]
fn record_name(name: &str) -> Option<(u64, bool)> {
    let (stem, aside) = match name.split_once(".held") {
        Some((stem, "")) => (stem, false),
        Some((stem, rest)) if rest.starts_with(".damaged") => (stem, true),
        _ => return None,
    };
    let id = stem.parse::<u64>().ok()?;
    (id.to_string() == stem).then_some((id, aside))
}

#[cfg(not(target_arch = "wasm32"))]
fn io_error(what: &str, e: &std::io::Error) -> Error {
    Error::new(ErrorKind::Internal, format!("{what}: {e}"))
}

#[cfg(not(target_arch = "wasm32"))]
impl HeldStore for FileHeld {
    fn list(&self) -> Result<Listing, Error> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Listing::default()),
            Err(e) => return Err(io_error("the held results' folder can't be read", &e)),
        };
        let mut listing = Listing::default();
        for entry in entries {
            let entry = entry.map_err(|e| io_error("the held results' folder can't be read", &e))?;
            let Some((id, aside)) = entry.file_name().to_str().and_then(record_name) else { continue };
            listing.highest = listing.highest.max(id);
            if aside {
                continue;
            }
            let len = entry.metadata().map_err(|e| io_error("a held result can't be read", &e))?.len();
            listing.bytes = listing.bytes.saturating_add(len);
            // Keep the lowest numbers only, so a hostile folder can't grow the list.
            listing.records.push((id, len));
            if listing.records.len() > MAX_LISTED.saturating_mul(2) {
                listing.records.sort_unstable();
                listing.records.truncate(MAX_LISTED);
            }
        }
        listing.records.sort_unstable();
        listing.records.truncate(MAX_LISTED);
        Ok(listing)
    }
    fn read(&self, id: u64) -> Result<Vec<u8>, Error> {
        use std::io::Read;
        let file = std::fs::File::open(self.path(id)).map_err(|e| io_error("a held result can't be read", &e))?;
        let mut bytes = Vec::new();
        file.take(MAX_HELD_STORE_BYTES.saturating_add(1)).read_to_end(&mut bytes).map_err(|e| io_error("a held result can't be read", &e))?;
        Ok(bytes)
    }
    fn write(&self, id: u64, bytes: &[u8]) -> Result<(), Error> {
        std::fs::create_dir_all(&self.dir).map_err(|e| io_error("the held results' folder can't be made", &e))?;
        craft_atomic::atomic_write(&self.path(id), bytes).map_err(|e| io_error("a held result can't be saved", &e))
    }
    fn remove(&self, id: u64) -> Result<(), Error> {
        match std::fs::remove_file(self.path(id)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_error("a held result can't be removed", &e)),
        }
    }
    fn set_aside(&self, id: u64) -> Result<(), Error> {
        let path = self.path(id);
        // Never over an earlier damaged record of the same number.
        let aside = (0..64u32)
            .map(|k| if k == 0 { self.dir.join(format!("{id}.held.damaged")) } else { self.dir.join(format!("{id}.held.damaged-{k}")) })
            .find(|aside| !aside.exists())
            .ok_or_else(|| Error::new(ErrorKind::Internal, "a damaged held result can't be moved aside: too many damaged copies"))?;
        match std::fs::rename(&path, aside) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_error("a damaged held result can't be moved aside", &e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> HeldRecord {
        let mut usage = Usage::default();
        usage.input_tokens = Some(7);
        usage.execution_ms = Some(1234);
        usage.billable_units = BillableUnits::from_millionths(1_500_000);
        HeldRecord {
            project: ProjectId::from_bytes([1; 16]),
            canvas: CanvasId::from_bytes([2; 16]),
            node: NodeId::from_bytes([3; 16]),
            provider: "mock".into(),
            model: "painter".into(),
            reason: "its card is gone".into(),
            completed: Completed {
                outputs: vec![
                    Output::Bytes { mime: "image/png".into(), bytes: Arc::from(&[1u8, 2, 3][..]) },
                    Output::Text("a caption".into()),
                    Output::Url { url: "https://example.invalid/a.mp4".into(), mime: None },
                    Output::Bytes { mime: "audio/wav".into(), bytes: Arc::from(&[][..]) },
                    Output::Bytes { mime: "image/png".into(), bytes: Arc::from(&[9u8; 5][..]) },
                ],
                usage,
                notice: None,
                cut_short: None,
            },
            routes: Vec::new(),
            recipe: None,
            items: Vec::new(),
            part: Some(HeldPart { run: "ab".repeat(16), step: NodeId::from_bytes([3; 16]), job: 4 }),
            sent: vec!["nodecraft:run:4".into()],
            free: false,
            jobs: Vec::new(),
        }
    }

    #[test]
    fn a_record_round_trips() {
        let record = record();
        let bytes = record.to_bytes().unwrap();
        assert_eq!(HeldRecord::from_bytes(&bytes).unwrap(), record);
        let free = HeldRecord { free: true, ..record };
        assert_eq!(HeldRecord::from_bytes(&free.to_bytes().unwrap()).unwrap(), free);
        assert!(!String::from_utf8_lossy(&bytes).contains("\"items\""));
        let recipe = ResumeRecipe {
            node: NodeId::from_bytes([3; 16]),
            generation: nodecraft_types::GenerationId::from_bytes([4; 16]),
            input_hash: None,
            settings: None,
            ports: vec![nodecraft_exec::run::RecipePort { name: "text".into(), many: false, from: Some("out".into()) }],
            later: Vec::new(),
            item: Some(nodecraft_exec::run::RecipeItem { index: 2, items: nodecraft_types::Blake3::from_bytes([5; 32]) }),
            technique: Some(false),
            others: None,
            variations: None,
        };
        let batch = HeldRecord { items: vec![HeldItem { recipe, outputs: 5, billable_units: None, execution_ms: Some(9) }], ..free };
        assert_eq!(HeldRecord::from_bytes(&batch.to_bytes().unwrap()).unwrap(), batch);
        assert!(!String::from_utf8_lossy(&bytes).contains("\"jobs\""));
        let request =
            JobRequest { digest: nodecraft_types::Blake3::from_bytes([6; 32]), drawn: [("seed".into(), nodecraft_types::Value::Text("7".into()))].into() };
        let asked = Some(HeldAsked { target: ProviderTarget::default_instance("mock").unwrap(), plugin: None, request });
        let jobs = vec![HeldJob { outputs: 5, key: "nodecraft:run:4".into(), item: Some(1), billable_units: None, execution_ms: Some(9), asked }];
        let of_technique = HeldRecord { jobs, ..batch };
        assert_eq!(HeldRecord::from_bytes(&of_technique.to_bytes().unwrap()).unwrap(), of_technique);
    }

    #[test]
    fn hostile_records_are_refused() {
        let bytes = record().to_bytes().unwrap();
        // Every truncation, and every extra byte.
        for cut in 0..bytes.len() {
            assert!(HeldRecord::from_bytes(&bytes[..cut]).is_err(), "cut at {cut}");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(HeldRecord::from_bytes(&longer).is_err());
        // A header claiming more than there is, or a huge output.
        let mut lying = bytes.clone();
        lying[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(HeldRecord::from_bytes(&lying).is_err());
        let header = br#"{"version":1,"project":"01010101-0101-0101-0101-010101010101","canvas":"02020202-0202-0202-0202-020202020202","node":"03030303-0303-0303-0303-030303030303","provider":"p","model":"m","reason":"r","routes":[],"outputs":[{"bytes":{"mime":"x","len":18446744073709551615}}]}"#;
        let mut huge = MAGIC.to_vec();
        huge.extend_from_slice(&u32::try_from(header.len()).unwrap().to_le_bytes());
        huge.extend_from_slice(header);
        assert!(HeldRecord::from_bytes(&huge).is_err());
        let read = |header: &str| {
            let mut bytes = MAGIC.to_vec();
            bytes.extend_from_slice(&u32::try_from(header.len()).unwrap().to_le_bytes());
            bytes.extend_from_slice(header.as_bytes());
            HeldRecord::from_bytes(&bytes)
        };
        let earlier = String::from_utf8(header.to_vec()).unwrap().replace("18446744073709551615", "0");
        let record = read(&earlier).unwrap();
        assert!(record.part.is_none() && record.sent.is_empty(), "a record saved before these were kept");
        // A newer version is told from damage, whatever fields it has.
        let newer = earlier.replace(r#""version":1"#, r#""version":3,"added":true"#);
        assert_eq!(read(&newer).unwrap_err().kind, ErrorKind::Unsupported);
        assert_eq!(read(&earlier.replace(r#""version":1"#, r#""version":1,"added":true"#)).unwrap_err().kind, ErrorKind::InvalidInput);
        assert!(HeldRecord::from_bytes(b"not a record at all").is_err());
    }

    /// NodeCraft 0.6.0 reads the whole header before its version, and sets a record aside whose header
    /// has a field it doesn't know. One it takes for a newer version's it leaves where it is.
    #[test]
    fn the_release_before_this_leaves_records_where_they_are() {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct Header060 {
            version: u32,
            project: ProjectId,
            canvas: CanvasId,
            node: NodeId,
            provider: String,
            model: String,
            reason: String,
            routes: Vec<GenerateOutput>,
            #[serde(default)]
            recipe: Option<serde::de::IgnoredAny>,
            #[serde(default)]
            usage: Option<serde::de::IgnoredAny>,
            outputs: Vec<StoredOutput>,
        }
        let bytes = record().to_bytes().unwrap();
        let rest = bytes.strip_prefix(MAGIC.as_slice()).unwrap();
        let (len, rest) = rest.split_first_chunk::<4>().unwrap();
        let header = &rest[..usize::try_from(u32::from_le_bytes(*len)).unwrap()];
        let read = serde_json::from_slice::<Header060>(header).unwrap();
        assert!(read.version > 1, "it reads the header, and that the record isn't one of its own");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_file_store_lists_reads_removes_and_sets_aside() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileHeld::at(dir.path().join("held"));
        assert_eq!(store.list().unwrap(), Listing::default(), "no folder yet");
        store.write(12, b"twelve").unwrap();
        store.write(3, b"three").unwrap();
        for ignored in ["notes.txt", "007.held", "+7.held", "7.helder"] {
            std::fs::write(dir.path().join("held").join(ignored), b"ignored").unwrap();
        }
        assert_eq!(store.list().unwrap(), Listing { records: vec![(3, 5), (12, 6)], bytes: 11, highest: 12 });
        assert_eq!(store.read(12).unwrap(), b"twelve");
        store.set_aside(12).unwrap();
        assert_eq!(store.list().unwrap(), Listing { records: vec![(3, 5)], bytes: 5, highest: 12 }, "a damaged record isn't listed, but keeps its number");
        assert!(dir.path().join("held/12.held.damaged").exists(), "and isn't deleted");
        store.write(12, b"again").unwrap();
        store.set_aside(12).unwrap();
        assert!(dir.path().join("held/12.held.damaged").exists() && dir.path().join("held/12.held.damaged-1").exists(), "nor replaced");
        store.remove(3).unwrap();
        store.remove(3).unwrap();
        assert_eq!(store.list().unwrap(), Listing { records: Vec::new(), bytes: 0, highest: 12 });
    }
}
