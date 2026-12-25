//! The technique library (#96): published technique versions kept outside any project, so one
//! can be placed in every project (`docs/decisions/2026-10-20-technique-library.md`).
//!
//! The library is one file of version canvases ([`Library`]) in the host's data folder
//! ([`FileLibrary`]); the browser keeps it in memory ([`MemoryLibrary`]). The host's `library`
//! service ([`install`]) reads and writes it, re-reading before every change so two windows (or
//! the app and the CLI) never lose each other's additions, and keeps the last copy it read on the session's
//! [`Shelf`], which `library.place` reads without touching storage.
use crate::session::Session;
use nodecraft_graph::{Canvas, Technique};
use nodecraft_types::{Error, ErrorKind, NodeId, TechniqueId, Value};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// The host service the `library.*` commands ask.
pub const LIBRARY_SERVICE: &str = "library.store";
/// The library file's format version.
pub const LIBRARY_VERSION: u32 = 1;
/// That of a file with a version holding a bypassed card (#1258). NodeCraft 0.6.0 would run and bill the
/// card, so the file gets a number it refuses; any other library stays one it reads.
pub const BYPASS_LIBRARY_VERSION: u32 = 2;
/// Largest library file read back or written.
pub const MAX_LIBRARY_BYTES: usize = 64 * 1024 * 1024;
/// Most versions the library holds.
pub const MAX_LIBRARY_VERSIONS: usize = 1024;
/// How many wires away [`content`] looks to tell two cards that look alike apart.
const MAX_WIRES_APART: usize = 32;
/// Largest version, as JSON, that a command hands to the service.
pub const MAX_ENTRY_BYTES: usize = 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LibraryFile {
    version: u32,
    #[serde(default)]
    techniques: Vec<Canvas>,
}

/// The versions in the library, one per technique and version number.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Library {
    versions: BTreeMap<(TechniqueId, u32), Canvas>,
}

fn invalid(message: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

impl Library {
    /// A library file, checked: every version is a whole published version, once.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_LIBRARY_BYTES {
            return Err(invalid("the technique library file is too large"));
        }
        let file: LibraryFile = serde_json::from_slice(bytes).map_err(|_| invalid("the technique library file is damaged"))?;
        if !matches!(file.version, LIBRARY_VERSION | BYPASS_LIBRARY_VERSION) {
            return Err(Error::new(ErrorKind::Unsupported, "the technique library was written by a newer NodeCraft"));
        }
        if file.techniques.len() > MAX_LIBRARY_VERSIONS {
            return Err(invalid("the technique library holds too many versions"));
        }
        let mut library = Self::default();
        for canvas in file.techniques {
            if !library.insert(checked(canvas)?) {
                return Err(invalid("the technique library holds one version twice"));
            }
        }
        Ok(library)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, Error> {
        let bypassed = self.versions.values().flat_map(|canvas| canvas.nodes().values()).any(nodecraft_graph::Node::bypass_switch);
        let version = if bypassed { BYPASS_LIBRARY_VERSION } else { LIBRARY_VERSION };
        let file = LibraryFile { version, techniques: self.versions.values().cloned().collect() };
        let bytes = serde_json::to_vec(&file).map_err(|_| Error::new(ErrorKind::Internal, "the technique library couldn't be written"))?;
        if bytes.len() > MAX_LIBRARY_BYTES {
            return Err(Error::new(ErrorKind::InvalidInput, "the technique library would be too large; remove versions you no longer use"));
        }
        Ok(bytes)
    }

    pub fn get(&self, technique: TechniqueId, version: u32) -> Option<&Canvas> {
        self.versions.get(&(technique, version))
    }

    /// Every version, by technique and then version number.
    pub fn versions(&self) -> impl Iterator<Item = &Canvas> {
        self.versions.values()
    }

    /// Adds `canvas` unless its version is already there; whether it was added.
    fn insert(&mut self, canvas: Canvas) -> bool {
        let Some(key) = canvas.technique_info().map(|info| (info.id, info.version)) else { return false };
        if self.versions.contains_key(&key) {
            return false;
        }
        self.versions.insert(key, canvas);
        true
    }
}

/// `canvas` if it is a published version that isn't removed and keeps the library's rules (see
/// [`entry`]), so a file edited by hand or by another build can't bring in what adding refuses.
fn checked(canvas: Canvas) -> Result<Canvas, Error> {
    let info = canvas.technique_info().filter(|info| !info.retired).ok_or_else(|| invalid("only a published technique version goes in the library"))?;
    if info.source.is_some() {
        return Err(invalid("a library version doesn't name the canvas it was published from"));
    }
    for node in canvas.nodes().values() {
        if node.kind == nodecraft_nodes::technique::ID {
            return Err(nested());
        }
        if node.params.values().chain(node.config.values()).any(holds_media) {
            return Err(media());
        }
        let input = info.inputs.iter().any(|input| input.node == node.id);
        let example = match node.history.as_slice() {
            [] => node.active.is_none(),
            [kept] => input && node.active == Some(kept.id) && kept.settings.is_empty(),
            _ => false,
        };
        if !example {
            return Err(invalid("a library version keeps only its inputs' examples"));
        }
        if node.history.iter().flat_map(|kept| &kept.outputs).any(holds_media) {
            return Err(media());
        }
    }
    // Rebuilt through the constructor, which checks the version as a whole.
    Canvas::technique(canvas.id(), canvas.title(), info.clone(), canvas.nodes().values().cloned().collect(), canvas.edges().values().cloned().collect())
}

fn holds_media(value: &Value) -> bool {
    match value {
        Value::Media(_) => true,
        Value::List(items) => items.iter().any(holds_media),
        _ => false,
    }
}

fn media() -> Error {
    Error::new(ErrorKind::Unsupported, "a version holding images, video or other media can't go in the library yet")
}

fn nested() -> Error {
    Error::new(ErrorKind::Unsupported, "a version that runs other techniques can't go in the library yet")
}

/// The copy of a project's version that goes in the library. The canvas it was published from
/// and its nodes' results stay in the project, except each input's example, which a placed node
/// uses while nothing feeds that input (without the settings it was made with). A version holding
/// media can't go yet, as its files belong to the project; nor can one running other techniques,
/// whose versions would have to come along.
pub fn entry(canvas: &Canvas) -> Result<Canvas, Error> {
    let info = canvas.technique_info().filter(|info| !info.retired).ok_or_else(|| invalid("that canvas isn't a published technique version"))?;
    let mut nodes = Vec::with_capacity(canvas.nodes().len());
    for node in canvas.nodes().values() {
        let mut node = node.clone();
        let example = info
            .inputs
            .iter()
            .any(|input| input.node == node.id)
            .then(|| node.active.and_then(|active| node.history.iter().find(|g| g.id == active).cloned()))
            .flatten();
        node.history = example
            .map(|mut kept| {
                kept.settings.clear();
                kept.without_charges()
            })
            .into_iter()
            .collect();
        node.active = node.history.first().map(|kept| kept.id);
        nodes.push(node);
    }
    let info = Technique { source: None, ..info.clone() };
    checked(Canvas::technique(canvas.id(), canvas.title(), info, nodes, canvas.edges().values().cloned().collect())?)
}

/// What a version says and does, as one hash without its ids, which a copy in another project has of its
/// own. Examples and where its cards stand are left out. Two versions with one number can be two things
/// (see `docs/decisions/2026-12-22-publishing-a-technique.md`); this tells them apart.
pub fn content(canvas: &Canvas) -> String {
    let hash = |said: Json| blake3::hash(said.to_string().as_bytes()).to_hex().to_string();
    // What each card is exposed as: that alone may tell two apart that are the same and wired the same.
    let mut exposed: BTreeMap<NodeId, Vec<[&str; 3]>> = BTreeMap::new();
    if let Some(info) = canvas.technique_info() {
        let ports = [("in", &info.inputs), ("out", &info.outputs)].into_iter().flat_map(|(as_a, ports)| ports.iter().map(move |port| (as_a, port)));
        let ports = ports.map(|(as_a, port)| (port.node, [as_a, port.port.as_str(), port.name.as_str()]));
        let params = info.params.iter().map(|param| (param.node, ["param", param.param.as_str(), param.name.as_str()]));
        for (node, said) in ports.chain(params) {
            exposed.entry(node).or_default().push(said);
        }
    }
    let first = |node: &nodecraft_graph::Node| {
        let mut exposed = exposed.get(&node.id).cloned().unwrap_or_default();
        exposed.sort_unstable();
        (node.id, hash(json!([node.kind, node.title, node.params, node.config, exposed])))
    };
    let mut cards: BTreeMap<NodeId, String> = canvas.nodes().values().map(first).collect();
    let distinct = |cards: &BTreeMap<NodeId, String>| cards.values().collect::<BTreeSet<_>>().len();
    // Cards that look alike are told apart by what they are wired to, one wire further each time.
    for _ in 0..MAX_WIRES_APART {
        let known = distinct(&cards);
        if known == cards.len() {
            break;
        }
        let mut wires: BTreeMap<NodeId, Vec<String>> = BTreeMap::new();
        let name = |id: &NodeId| cards.get(id).map(String::as_str).unwrap_or_default();
        for edge in canvas.edges().values() {
            let (from, to) = (&edge.from, &edge.to);
            wires.entry(to.node).or_default().push(json!(["in", to.port, name(&from.node), from.port, edge.order]).to_string());
            wires.entry(from.node).or_default().push(json!(["out", from.port, name(&to.node), to.port, edge.order]).to_string());
        }
        let next = cards.iter().map(|(id, card)| {
            let mut wires = wires.remove(id).unwrap_or_default();
            wires.sort();
            (*id, hash(json!([card, wires])))
        });
        let next: BTreeMap<_, _> = next.collect();
        if distinct(&next) == known {
            break;
        }
        cards = next;
    }
    let card = |id: &NodeId| cards.get(id).map(String::as_str).unwrap_or_default();
    let mut edges: Vec<String> =
        canvas.edges().values().map(|e| json!([card(&e.from.node), e.from.port, card(&e.to.node), e.to.port, e.order]).to_string()).collect();
    edges.sort();
    let mut all: Vec<&String> = cards.values().collect();
    all.sort();
    let interface = canvas.technique_info().map(|info| {
        let ports = |ports: &[nodecraft_graph::TechniquePort]| -> Vec<Json> {
            ports.iter().map(|port| json!([port.name, port.description, card(&port.node), port.port, port.port_type, port.key])).collect()
        };
        let params: Vec<Json> = info.params.iter().map(|param| json!([param.name, param.description, card(&param.node), param.param, param.key])).collect();
        json!([info.name, info.description, info.category, info.tags, ports(&info.inputs), ports(&info.outputs), params])
    });
    hash(json!([all, edges, interface]))
}

/// What the library says about one version.
pub fn summary(canvas: &Canvas) -> Json {
    let Some(info) = canvas.technique_info() else { return Json::Null };
    let names = |ports: &[nodecraft_graph::TechniquePort]| ports.iter().map(|port| port.name.clone()).collect::<Vec<_>>();
    json!({"technique": info.id, "version": info.version, "name": info.name, "description": info.description, "category": info.category,
        "content": content(canvas), "tags": info.tags, "inputs": names(&info.inputs), "outputs": names(&info.outputs), "nodes": canvas.nodes().len(),
        // Cards naming a Soul ID keep it, but it runs only on the Higgsfield account that trained it.
        "account_bound": crate::soul_ids::canvas_handles(canvas).uses})
}

/// Where a host keeps its library.
pub trait LibraryStore {
    /// The library file's bytes, or `None` when there is none yet.
    fn load(&self) -> Result<Option<Vec<u8>>, Error>;
    fn save(&self, bytes: &[u8]) -> Result<(), Error>;
    /// Held while a change reads, edits and writes the library, so another process's change
    /// can't be lost between them. Busy while another holds it.
    fn lock(&self) -> Result<Box<dyn std::any::Any>, Error> {
        Ok(Box::new(()))
    }
}

/// A library in memory: tests, and the browser, where it lasts for the session.
#[derive(Clone, Default)]
pub struct MemoryLibrary(Rc<RefCell<Option<Vec<u8>>>>);

impl MemoryLibrary {
    /// The library as last saved.
    pub fn saved(&self) -> Option<Library> {
        self.0.try_borrow().ok()?.as_deref().and_then(|bytes| Library::from_bytes(bytes).ok())
    }
}

impl LibraryStore for MemoryLibrary {
    fn load(&self) -> Result<Option<Vec<u8>>, Error> {
        Ok(self.0.try_borrow().map_err(|_| busy())?.clone())
    }
    fn save(&self, bytes: &[u8]) -> Result<(), Error> {
        *self.0.try_borrow_mut().map_err(|_| busy())? = Some(bytes.to_vec());
        Ok(())
    }
}

fn busy() -> Error {
    Error::new(ErrorKind::Busy, "the library is busy; try again")
}

/// The library as `techniques.json` in a folder, replaced atomically so a crash or a full disk
/// keeps the last whole file; `.lock` beside it orders changes between processes. Other
/// libraries (the shader library, #90) keep their own file the same way ([`FileLibrary::file`]).
#[cfg(not(target_arch = "wasm32"))]
pub struct FileLibrary {
    dir: std::path::PathBuf,
    file: &'static str,
    /// What the library is called in messages.
    what: &'static str,
    max_bytes: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileLibrary {
    pub fn new(dir: std::path::PathBuf) -> Self {
        Self::file(dir, "techniques.json", "technique library", MAX_LIBRARY_BYTES)
    }

    /// The library kept as `file` in `dir`, read back up to `max_bytes`.
    pub fn file(dir: std::path::PathBuf, file: &'static str, what: &'static str, max_bytes: usize) -> Self {
        Self { dir, file, what, max_bytes }
    }

    fn failed(&self, what: &str) -> Error {
        Error::new(ErrorKind::Internal, format!("the {}{what}", self.what))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl LibraryStore for FileLibrary {
    fn load(&self) -> Result<Option<Vec<u8>>, Error> {
        use std::io::Read;
        let file = match std::fs::File::open(self.dir.join(self.file)) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(self.failed(" can't be read")),
        };
        let mut bytes = Vec::new();
        let cap = u64::try_from(self.max_bytes).unwrap_or(u64::MAX).saturating_add(1);
        file.take(cap).read_to_end(&mut bytes).map_err(|_| self.failed(" can't be read"))?;
        Ok(Some(bytes))
    }
    fn save(&self, bytes: &[u8]) -> Result<(), Error> {
        std::fs::create_dir_all(&self.dir).map_err(|_| self.failed("'s folder can't be made"))?;
        craft_atomic::atomic_write(&self.dir.join(self.file), bytes).map_err(|_| self.failed(" couldn't be saved (is the disk full?)"))
    }
    fn lock(&self) -> Result<Box<dyn std::any::Any>, Error> {
        std::fs::create_dir_all(&self.dir).map_err(|_| self.failed("'s folder can't be made"))?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.dir.join(".lock"))
            .map_err(|_| self.failed("'s lock can't be opened"))?;
        file.try_lock().map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => Error::new(ErrorKind::Busy, format!("the {} is busy; try again", self.what)),
            std::fs::TryLockError::Error(_) => self.failed("'s lock failed"),
        })?;
        Ok(Box::new(file))
    }
}

/// The library as the service last read it, for `library.place`; why it couldn't be read, if it
/// couldn't.
#[derive(Clone)]
pub struct Shelf(Rc<RefCell<Result<Library, Error>>>);

impl Shelf {
    /// Calls `f` with the library last read.
    pub fn with<T>(&self, f: impl FnOnce(&Library) -> Result<T, Error>) -> Result<T, Error> {
        let shelved = self.0.try_borrow().map_err(|_| busy())?;
        match &*shelved {
            Ok(library) => f(library),
            Err(error) => Err(Error::new(error.kind, format!("the technique library isn't available: {}", error.message))),
        }
    }

    fn put(&self, read: Result<Library, Error>) {
        if let Ok(mut shelved) = self.0.try_borrow_mut() {
            *shelved = read;
        }
    }
}

fn read(store: &dyn LibraryStore) -> Result<Library, Error> {
    store.load()?.map_or_else(|| Ok(Library::default()), |bytes| Library::from_bytes(&bytes))
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    List {},
    /// `canvas` is the version's JSON, as [`entry`] made it.
    Add {
        canvas: String,
    },
    Remove {
        technique: TechniqueId,
        version: u32,
    },
}

/// Answers one `library` service request against `store`, and shelves what it read.
pub fn handle(store: &dyn LibraryStore, shelf: &Shelf, request: &Json) -> Result<Json, Error> {
    let request: Request = serde_json::from_value(request.clone()).map_err(|_| invalid("malformed technique library request"))?;
    if let Request::List {} = request {
        let read = read(store);
        shelf.put(read.clone());
        let library = read?;
        return Ok(json!({"techniques": library.versions().map(summary).collect::<Vec<_>>()}));
    }
    let _lock = store.lock()?;
    let mut library = read(store);
    shelf.put(library.clone());
    let library = library.as_mut().map_err(|e| e.clone())?;
    let result = match request {
        Request::List {} => return Err(Error::new(ErrorKind::Internal, "listing doesn't change the library")),
        Request::Add { canvas } => {
            if canvas.len() > MAX_ENTRY_BYTES {
                return Err(invalid("that version is too large for the library"));
            }
            let canvas: Canvas = serde_json::from_str(&canvas).map_err(|_| invalid("malformed technique version"))?;
            let canvas = checked(canvas)?;
            let described = summary(&canvas);
            // Undoing, going back to an earlier version of the project or publishing from a copy of
            // it frees a number, so the one here can be of something else. It is never replaced.
            if let Some(info) = canvas.technique_info()
                && let Some(here) = library.get(info.id, info.version)
                && content(here) != content(&canvas)
            {
                let message = format!(
                    "your library already has another version {} of “{}”. Publish these cards again to give them the next number, then add that.",
                    info.version, info.name
                );
                return Err(Error::new(ErrorKind::Conflict, message));
            }
            let full = library.versions.len() >= MAX_LIBRARY_VERSIONS;
            if !library.insert(canvas) {
                // The one already there is this one.
                return Ok(json!({"added": false, "technique": described}));
            }
            if full {
                return Err(invalid("the technique library is full; remove versions you no longer use"));
            }
            json!({"added": true, "technique": described})
        }
        Request::Remove { technique, version } => {
            let removed = library.versions.remove(&(technique, version)).ok_or_else(|| Error::new(ErrorKind::NotFound, "that version isn't in the library"))?;
            json!({"removed": summary(&removed)})
        }
    };
    store.save(&library.to_bytes()?)?;
    shelf.put(Ok(library.clone()));
    Ok(result)
}

/// Adds the versions in the library file `bytes`, from a backup, that `store` lacks. Two computers
/// can each have published a version of one number. Cards name a technique by its number, so the one
/// here stays, and the other is named as [`Merged::different`](crate::backup::Merged::different). A copy
/// of the one here is the same version, whatever its ids and its inputs' examples.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn restore(store: &dyn LibraryStore, bytes: &[u8]) -> Result<crate::backup::Merged, Error> {
    let theirs = Library::from_bytes(bytes)?;
    let _lock = store.lock()?;
    let mut library = read(store)?;
    let mut merged = crate::backup::Merged::default();
    for ((technique, version), canvas) in theirs.versions {
        if library.get(technique, version).is_some_and(|here| content(here) != content(&canvas)) {
            let name = canvas.technique_info().map(|info| info.name.as_str()).unwrap_or_default();
            merged.different.push(format!("{name} (version {version})"));
        } else if library.insert(canvas) {
            merged.added = merged.added.saturating_add(1);
        } else {
            merged.kept = merged.kept.saturating_add(1);
        }
    }
    if library.versions.len() > MAX_LIBRARY_VERSIONS {
        return Err(invalid("the technique library has no room for the backup's; remove versions you no longer use and restore again"));
    }
    if merged.added > 0 {
        store.save(&library.to_bytes()?)?;
    }
    Ok(merged)
}

/// Gives `session` the library in `store`: the `library` service, and the shelf
/// `library.place` reads, filled now.
pub fn install(session: &mut Session, store: Box<dyn LibraryStore>) -> Result<(), Error> {
    let shelf = Shelf(Rc::new(RefCell::new(read(store.as_ref()))));
    let service = shelf.clone();
    session.register_host_service(LIBRARY_SERVICE, move |request| handle(store.as_ref(), &service, request))?;
    session.swap_resource(Some(shelf));
    Ok(())
}

#[cfg(test)]
mod tests;
