//! Writing a backup's file, and reading one back.
//!
//! A restore reads and checks the whole backup into a folder of its own before anything it holds
//! appears anywhere: a wrong passphrase, a damaged file, a full disk or a cancel changes nothing.
//! Entry paths never become file paths. Each is recognised as one of the places a backup has, or
//! passed over.
use super::{Backup, EXTENSION, Merged, Passphrase, Restore};
use crate::asset_library::{self, AssetLibraryStore, FileAssetLibrary};
use crate::element_library::{self, ElementStore, FileElements};
use crate::export_job::{Control, ExportPhase};
use crate::library::{self, FileLibrary, LibraryStore};
use crate::shader_library;
use crate::skills::{self, FileSkills, SkillStore};
use nodecraft_format::asset_source::{StreamMetrics, TransferCancel};
use nodecraft_format::backup::{BackupEntry, BackupHeader, BackupManifest, BackupReader, BackupWriter, KdfParams, MAX_BACKUP_ENTRIES, Protection};
use nodecraft_format::interchange::Progress;
use nodecraft_format::{ArchivePlan, MAX_ASSET_BYTES};
use nodecraft_types::{Blake3, Error, ErrorKind};
use serde_json::{Map, Value as Json, json};
use std::collections::BTreeMap;
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

const PROJECTS: &str = "projects/";
const TECHNIQUES: &str = "library/techniques.json";
const ASSETS: &str = "assets/library.json";
const ASSET_MEDIA: &str = "assets/media/";
const ELEMENTS: &str = "elements/elements.json";
const ELEMENT_MEDIA: &str = "elements/element-media/";
const SHADERS: &str = "shaders/shaders.json";
const SKILLS: &str = "skills/skills.json";

fn invalid(message: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

/// The libraries in a settings folder, where the app keeps them.
struct Libraries {
    techniques: FileLibrary,
    assets: FileAssetLibrary,
    elements: FileElements,
    shaders: FileLibrary,
    skills: FileSkills,
}
impl Libraries {
    fn of(folder: &Path) -> Self {
        Self {
            techniques: FileLibrary::new(folder.join("library")),
            assets: FileAssetLibrary::new(folder.join("assets")),
            elements: FileElements::new(folder.join("elements")),
            shaders: shader_library::file_store(folder.join("shaders")),
            skills: FileSkills::new(folder.join("skills")),
        }
    }
}

/// One entry's bytes, or where they are.
enum Part {
    Project(ArchivePlan),
    Bytes(Vec<u8>),
    Asset(Blake3),
    Element(Blake3),
}

/// A backup whose contents are listed and checked, ready to be written.
pub(crate) struct Prepared {
    manifest: BackupManifest,
    parts: Vec<Part>,
    libraries: Option<Libraries>,
    result: Json,
}

/// Lists `what` with `project` as its archive. A library that can't be read, and media that is
/// missing or damaged, is left out and said so: the rest is still worth keeping.
pub(crate) fn prepare(what: &Backup, project: Option<ArchivePlan>, cancel: &TransferCancel) -> Result<Prepared, Error> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let mut list = Listing::default();
    let has_project = project.is_some();
    if let Some(plan) = project {
        let entry = BackupEntry { path: format!("{PROJECTS}{}.ncraft", ascii(&what.name)), size: plan.byte_len(), blake3: plan.digest().hash.to_string() };
        list.push(entry, Part::Project(plan));
    }
    let libraries = what.libraries.as_deref().map(Libraries::of);
    if let Some(from) = &libraries {
        list.index("techniques", TECHNIQUES, from.techniques.load(), |bytes| {
            library::Library::from_bytes(bytes).map(|library| (library.versions().count(), Default::default()))
        });
        let media = list.index("assets", ASSETS, from.assets.load(), asset_library::contents);
        for hash in media {
            cancel.check()?;
            list.media(ASSET_MEDIA, hash, from.assets.media(&hash), Part::Asset);
        }
        let media = list.index("elements", ELEMENTS, from.elements.load(), element_library::contents);
        for hash in media {
            cancel.check()?;
            list.media(ELEMENT_MEDIA, hash, from.elements.media(&hash), Part::Element);
        }
        list.index("shaders", SHADERS, from.shaders.load(), |bytes| {
            shader_library::ShaderLibrary::from_bytes(bytes).map(|library| (library.entries().count(), Default::default()))
        });
        list.index("skills", SKILLS, from.skills.load(), |bytes| skills::from_bytes(bytes).map(|skills| (skills.len(), Default::default())));
    }
    if list.entries.is_empty() {
        return Err(Error::new(
            ErrorKind::NotFound,
            match list.skipped.first() {
                Some((library, reason)) => format!("nothing could be backed up: {library}: {reason}"),
                None => "your libraries are empty, so there is nothing to back up".to_owned(),
            },
        ));
    }
    let skipped: Vec<Json> = list.skipped.iter().map(|(library, reason)| json!({"library": library, "reason": reason})).collect();
    let result = json!({"project": has_project, "libraries": list.counts, "missing_media": list.missing, "skipped": skipped});
    let label = one_line(&what.name, 160);
    let manifest = BackupManifest { label, created_ms: u64::try_from(now.as_millis()).unwrap_or(u64::MAX), entries: list.entries };
    Ok(Prepared { manifest, parts: list.parts, libraries, result })
}

#[derive(Default)]
struct Listing {
    entries: Vec<BackupEntry>,
    parts: Vec<Part>,
    counts: Map<String, Json>,
    skipped: Vec<(&'static str, String)>,
    missing: usize,
}
impl Listing {
    fn push(&mut self, entry: BackupEntry, part: Part) {
        self.entries.push(entry);
        self.parts.push(part);
    }

    /// Lists a library's own file, counted by `contents`; the files it names.
    fn index(
        &mut self,
        library: &'static str,
        path: &str,
        read: Result<Option<Vec<u8>>, Error>,
        contents: impl FnOnce(&[u8]) -> Result<(usize, std::collections::BTreeSet<Blake3>), Error>,
    ) -> std::collections::BTreeSet<Blake3> {
        let read = read.and_then(|bytes| bytes.map(|bytes| contents(&bytes).map(|held| (bytes, held))).transpose());
        match read {
            Ok(Some((bytes, (count, media)))) => {
                self.counts.insert(library.into(), json!(count));
                let entry = BackupEntry { path: path.into(), size: bytes.len() as u64, blake3: blake3::hash(&bytes).to_hex().to_string() };
                self.push(entry, Part::Bytes(bytes));
                media
            }
            Ok(None) => {
                self.counts.insert(library.into(), json!(0));
                Default::default()
            }
            Err(error) => {
                self.skipped.push((library, error.message));
                Default::default()
            }
        }
    }

    fn media(&mut self, folder: &str, hash: Blake3, read: Result<Option<Vec<u8>>, Error>, part: impl FnOnce(Blake3) -> Part) {
        match read {
            Ok(Some(bytes))
                if bytes.len() <= MAX_ASSET_BYTES && blake3::hash(&bytes).as_bytes() == hash.as_bytes() && self.entries.len() < MAX_BACKUP_ENTRIES =>
            {
                self.push(BackupEntry { path: format!("{folder}{hash}"), size: bytes.len() as u64, blake3: hash.to_string() }, part(hash));
            }
            _ => self.missing = self.missing.saturating_add(1),
        }
    }
}

impl Prepared {
    /// What the command answers, beside how large the file is.
    pub(crate) fn result(&self) -> Json {
        self.result.clone()
    }

    /// Writes the backup to `out`; how many bytes it is.
    pub(crate) fn write_to(
        &self,
        out: &mut dyn Write,
        passphrase: Option<&Passphrase>,
        cancel: &TransferCancel,
        mut progress: impl FnMut(Progress),
    ) -> Result<u64, Error> {
        let protection = match passphrase {
            None => Protection::Unencrypted,
            Some(passphrase) => {
                let mut salt = [0; 16];
                getrandom::fill(&mut salt).map_err(|_| Error::new(ErrorKind::Internal, "this computer gave no random numbers to encrypt with; try again"))?;
                Protection::Passphrase { passphrase: passphrase.text(), kdf: KdfParams::RECOMMENDED, salt }
            }
        };
        let mut counted = Counted { out: BufWriter::new(out), bytes: 0 };
        let mut writer = BackupWriter::create(&mut counted, protection, &self.manifest)?;
        let mut done = Progress { total_media: self.parts.len() as u64, total_bytes: self.manifest.total_bytes(), ..Default::default() };
        for (part, entry) in self.parts.iter().zip(&self.manifest.entries) {
            cancel.check()?;
            progress(done);
            match part {
                Part::Project(plan) => writer.write_entry_with(|mut out| plan.write_to(&mut out, cancel, &StreamMetrics::default()))?,
                Part::Bytes(bytes) => writer.write_entry(&mut bytes.as_slice())?,
                Part::Asset(hash) => writer.write_entry(&mut self.media(|from| from.assets.media(hash))?.as_slice())?,
                Part::Element(hash) => writer.write_entry(&mut self.media(|from| from.elements.media(hash))?.as_slice())?,
            }
            done.completed_media = done.completed_media.saturating_add(1);
            done.copied_bytes = done.copied_bytes.saturating_add(entry.size);
        }
        progress(done);
        writer.finish()?;
        Ok(counted.bytes)
    }

    fn media(&self, read: impl FnOnce(&Libraries) -> Result<Option<Vec<u8>>, Error>) -> Result<Vec<u8>, Error> {
        let bytes = self.libraries.as_ref().map(read).transpose()?.flatten();
        bytes.ok_or_else(|| Error::new(ErrorKind::Conflict, "a library changed while it was being backed up; back up again"))
    }
}

struct Counted<W> {
    out: W,
    bytes: u64,
}
impl<W: Write> Write for Counted<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let written = self.out.write(bytes)?;
        self.bytes = self.bytes.saturating_add(written as u64);
        Ok(written)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// What an entry's path says it is.
enum Place {
    /// A project file, and what the entry calls it.
    Project(String),
    /// A library's own file.
    Index(&'static str),
    Asset(Blake3),
    Element(Blake3),
    /// Something a newer NodeCraft put in, or nothing NodeCraft made.
    Unknown,
}
impl Place {
    fn of(entry: &BackupEntry) -> Self {
        let media = |folder: &str| -> Option<Blake3> {
            let hash = entry.path.strip_prefix(folder)?.parse().ok()?;
            (entry.blake3 == entry.path.get(folder.len()..)? && entry.size <= MAX_ASSET_BYTES as u64).then_some(hash)
        };
        if let Some(name) = entry.path.strip_prefix(PROJECTS).and_then(|name| name.strip_suffix(".ncraft")).filter(|name| !name.contains('/')) {
            return Self::Project(name.to_owned());
        }
        for (path, cap) in [
            (TECHNIQUES, library::MAX_LIBRARY_BYTES),
            (ASSETS, asset_library::MAX_INDEX_BYTES),
            (ELEMENTS, element_library::MAX_ELEMENTS_BYTES),
            (SHADERS, shader_library::MAX_SHADERS_BYTES),
            (SKILLS, skills::MAX_SKILLS_FILE_BYTES),
        ] {
            if entry.path == path && entry.size <= cap as u64 {
                return Self::Index(path);
            }
        }
        media(ASSET_MEDIA).map(Self::Asset).or_else(|| media(ELEMENT_MEDIA).map(Self::Element)).unwrap_or(Self::Unknown)
    }
}

fn library_name(path: &str) -> &'static str {
    match path {
        TECHNIQUES => "techniques",
        ASSETS => "assets",
        ELEMENTS => "elements",
        SHADERS => "shaders",
        _ => "skills",
    }
}

type Reader = BackupReader<BufReader<std::fs::File>>;

/// The header, and the file read up to behind it.
fn header(path: &Path) -> Result<(BackupHeader, Vec<u8>, BufReader<std::fs::File>), Error> {
    // A stat never blocks on a special file; only a regular file is opened.
    match std::fs::metadata(path) {
        Ok(found) if found.is_file() => {}
        Ok(_) => return Err(invalid("that isn't a backup file")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(Error::new(ErrorKind::NotFound, "the backup isn't there any more")),
        Err(_) => return Err(Error::new(ErrorKind::Internal, "the backup can't be read")),
    }
    let file = std::fs::File::open(path).map_err(|_| Error::new(ErrorKind::Internal, "the backup can't be read; check that you may open it"))?;
    let mut input = BufReader::new(file);
    let (header, bytes) = BackupHeader::read(&mut input)?;
    Ok((header, bytes, input))
}

fn open(path: &Path, passphrase: Option<&Passphrase>) -> Result<Reader, Error> {
    let (header, bytes, input) = header(path)?;
    BackupReader::open(input, &header, bytes, passphrase.map(Passphrase::text))
}

/// `backup.inspect`.
pub(crate) fn inspect(path: &Path, passphrase: Option<&Passphrase>) -> Result<Json, Error> {
    let (header, ..) = header(path)?;
    let encrypted = header.encryption.is_some();
    if encrypted && passphrase.is_none() {
        return Ok(json!({"encrypted": true}));
    }
    let reader = open(path, passphrase)?;
    let manifest = reader.manifest();
    let (mut projects, mut libraries) = (Vec::new(), Vec::new());
    for entry in &manifest.entries {
        match Place::of(entry) {
            Place::Project(name) => projects.push(name),
            Place::Index(path) => libraries.push(library_name(path)),
            _ => {}
        }
    }
    // The label keeps the letters an entry's path can't have.
    if let [only] = projects.as_mut_slice() {
        *only = file_stem(&manifest.label, only);
    }
    Ok(json!({"encrypted": encrypted, "name": one_line(&manifest.label, 160), "created_ms": manifest.created_ms, "bytes": manifest.total_bytes(),
        "projects": projects, "libraries": libraries}))
}

/// Fails a copy once the restore is cancelled.
struct Cancellable<'a, W> {
    out: W,
    cancel: &'a TransferCancel,
}
impl<W: Write> Write for Cancellable<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.cancel.check().map_err(|_| std::io::Error::other("cancelled"))?;
        self.out.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// Takes everything the backup holds out of it, as `Restore` asks.
pub(crate) fn restore(what: &Restore, control: &Control) -> Result<Json, Error> {
    let cancel = &control.cancel;
    control.phase(ExportPhase::Checking)?;
    if what.folder.as_ref().is_some_and(|folder| !folder.is_dir()) {
        return Err(Error::new(ErrorKind::NotFound, "the folder for the restored project doesn't exist"));
    }
    let mut reader = open(&what.path, what.passphrase.as_ref())?;
    let manifest = reader.manifest().clone();

    // Beside where the project goes, so publishing it is a rename.
    let Some(beside) = what.folder.as_ref().or(what.libraries.as_ref()) else { return Err(invalid("nothing to restore")) };
    let unwritable = || Error::new(ErrorKind::Internal, "the backup can't be unpacked there; choose a folder you may write to");
    if what.folder.is_none() {
        std::fs::create_dir_all(beside).map_err(|_| unwritable())?;
    }
    let staged = tempfile::Builder::new().prefix(".nodecraft-restore-").tempdir_in(beside).map_err(|_| unwritable())?;
    let mut found = Found::default();
    let mut done = Progress { total_media: manifest.entries.len() as u64, total_bytes: manifest.total_bytes(), ..Default::default() };
    for (index, entry) in manifest.entries.iter().enumerate() {
        cancel.check()?;
        control.archive_progress(done);
        // Named by its place in the list: nothing the backup says becomes a path.
        let at = staged.path().join(index.to_string());
        if found.sort(Place::of(entry), &at, what) {
            let file = std::fs::File::create_new(&at).map_err(|_| unwritable())?;
            let mut out = Cancellable { out: &file, cancel };
            let copied = reader.next_entry(&mut out).map(|_| ());
            cancel.check()?;
            copied?;
            file.sync_all().map_err(|_| Error::new(ErrorKind::Busy, "the restored files couldn't be written; the disk may be full"))?;
        } else {
            let copied = reader.next_entry(&mut Cancellable { out: std::io::sink(), cancel }).map(|_| ());
            cancel.check()?;
            copied?;
        }
        done.completed_media = done.completed_media.saturating_add(1);
        done.copied_bytes = done.copied_bytes.saturating_add(entry.size);
    }
    reader.finish()?;

    // The whole backup is here and checked. From now on it is put in place, which can't be cancelled.
    control.phase(ExportPhase::Finishing)?;
    let mut projects = Vec::new();
    if let Some(folder) = &what.folder {
        let single = found.projects.len() == 1;
        for (name, at) in std::mem::take(&mut found.projects) {
            let stem = if single { file_stem(&manifest.label, &name) } else { file_stem(&name, "Project") };
            match publish(at, folder, &stem) {
                Ok(name) => projects.push(name),
                Err(error) => return Err(taken_back(error, folder, projects)),
            }
        }
    }
    let (merged, failed) = what.libraries.as_deref().map(|folder| found.merge(folder)).unwrap_or_default();
    Ok(json!({"bytes": manifest.total_bytes(), "projects": projects, "libraries": merged, "failed": failed, "unknown": found.unknown}))
}

/// Where the parts of a backup were unpacked.
#[derive(Default)]
struct Found {
    projects: Vec<(String, PathBuf)>,
    indexes: BTreeMap<&'static str, PathBuf>,
    assets: BTreeMap<Blake3, PathBuf>,
    elements: BTreeMap<Blake3, PathBuf>,
    unknown: usize,
}
impl Found {
    /// Whether what is at `place` is wanted; remembers that it will be at `at`.
    fn sort(&mut self, place: Place, at: &Path, what: &Restore) -> bool {
        let at = at.to_owned();
        match place {
            Place::Project(name) if what.folder.is_some() => self.projects.push((name, at)),
            Place::Index(path) if what.libraries.is_some() => drop(self.indexes.insert(path, at)),
            Place::Asset(hash) if what.libraries.is_some() => drop(self.assets.insert(hash, at)),
            Place::Element(hash) if what.libraries.is_some() => drop(self.elements.insert(hash, at)),
            Place::Unknown => {
                self.unknown = self.unknown.saturating_add(1);
                return false;
            }
            _ => return false,
        }
        true
    }

    /// Adds each library found to the one in `folder`. One that can't take it leaves the others be,
    /// and is as it was: restoring the backup again adds only what is still missing.
    fn merge(&self, folder: &Path) -> (Map<String, Json>, Vec<Json>) {
        let here = Libraries::of(folder);
        let unpacked = || Error::new(ErrorKind::Internal, "the unpacked backup can't be read");
        let media = |from: &BTreeMap<Blake3, PathBuf>, hash: &Blake3| from.get(hash).map(|at| std::fs::read(at).map_err(|_| unpacked())).transpose();
        let (mut merged, mut failed) = (Map::new(), Vec::new());
        for (path, at) in &self.indexes {
            let restored: Result<Merged, Error> = std::fs::read(at).map_err(|_| unpacked()).and_then(|bytes| match *path {
                TECHNIQUES => library::restore(&here.techniques, &bytes),
                ASSETS => asset_library::restore(&here.assets, &bytes, &|hash| media(&self.assets, hash)),
                ELEMENTS => element_library::restore(&here.elements, &bytes, &|hash| media(&self.elements, hash)),
                SHADERS => shader_library::restore(&here.shaders, &bytes),
                _ => skills::restore(&here.skills, &bytes),
            });
            match restored {
                Ok(counts) => drop(merged.insert(library_name(path).into(), json!(counts))),
                Err(error) => failed.push(json!({"library": library_name(path), "reason": error.message})),
            }
        }
        (merged, failed)
    }
}

/// `error`, after taking the `projects` this restore has already put into `folder` out again, so that
/// restoring once more doesn't make second ones. Names those that couldn't be.
fn taken_back(error: Error, folder: &Path, projects: Vec<String>) -> Error {
    let left: Vec<String> = projects.into_iter().filter(|name| std::fs::remove_file(folder.join(name)).is_err()).collect();
    let rest = if left.is_empty() { "nothing was restored".to_owned() } else { format!("only {} was restored", left.join(", ")) };
    Error::new(error.kind, format!("{}; {rest}", error.message))
}

/// Moves the project unpacked at `at` into `folder` under the first free name; that name.
fn publish(at: PathBuf, folder: &Path, stem: &str) -> Result<String, Error> {
    let mut at = tempfile::TempPath::try_from_path(at).map_err(|_| Error::new(ErrorKind::Internal, "the unpacked backup can't be read"))?;
    for n in 1..=1000_u32 {
        let name = if n == 1 { format!("{stem}.ncraft") } else { format!("{stem} {n}.ncraft") };
        match at.persist_noclobber(folder.join(&name)) {
            Ok(()) => return Ok(name),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => at = error.path,
            // Some disks (exFAT) can't refuse to replace a file as they rename: look first there.
            Err(error) if folder.join(&name).symlink_metadata().is_err() => {
                let moved = error.path.persist(folder.join(&name));
                moved.map_err(|_| Error::new(ErrorKind::Internal, "the restored project couldn't be put into the folder"))?;
                return Ok(name);
            }
            Err(error) => at = error.path,
        }
    }
    Err(Error::new(ErrorKind::Conflict, "the folder has too many projects of that name; choose another"))
}

/// `text` on one line, at most `max` characters.
fn one_line(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().to_owned()
}

/// `name` as an entry's path can have it.
fn ascii(name: &str) -> String {
    let plain: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || "-_".contains(c) { c } else { ' ' }).take(80).collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if plain.is_empty() || reserved(&plain) { "Project".into() } else { plain }
}

/// `name` as a file can be called on any computer, or `other` when nothing of it can.
fn file_stem(name: &str, other: &str) -> String {
    // A name on disk has at most 255 bytes, of which " backup.ncbackup" or a number and ".ncraft" need some.
    let mut room = 200_usize;
    let fits = |c: &char| room.checked_sub(c.len_utf8()).map(|left| room = left).is_some();
    let plain: String = name.chars().map(|c| if c.is_alphanumeric() || " -_.()".contains(c) { c } else { ' ' }).take(80).take_while(fits).collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let plain = plain.trim_matches(['.', ' ']);
    if plain.is_empty() || reserved(plain) { ascii(other) } else { plain.to_owned() }
}

/// Whether Windows keeps the name for a device.
fn reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim().to_ascii_lowercase();
    let numbered = |device: &str| stem.strip_prefix(device).is_some_and(|rest| rest.chars().count() == 1);
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul") || numbered("com") || numbered("lpt")
}

/// The file name to suggest for a backup of `name`.
pub fn suggested_name(name: &str) -> String {
    format!("{} backup.{EXTENSION}", file_stem(name, "NodeCraft"))
}
