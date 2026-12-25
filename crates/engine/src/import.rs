//! Files from the operating system (#197): dropped on the canvas, or pasted as image data. Each
//! file is recognised from its bytes (never its name), media goes into the project's asset store,
//! and every file that can be held becomes a source node, all added as one undo step through
//! `canvas.paste`. Files that can't are reported with a reason instead of failing the rest. A
//! ComfyUI workflow file becomes the card that runs it once the server's nodes have been read.
//!
//! Eligibility and unique retained capacity are planned before one Session-bound import batch.
//! The candidate store and all nodes publish together through `canvas.paste`; refusing a drop
//! never logically removes unrelated staged assets. Private cleanup debt can still require retry.
use crate::Session;
use nodecraft_format::{MAX_ASSET_BYTES, MAX_ASSETS, MAX_TOTAL_ASSET_BYTES};
use nodecraft_graph::Position;
use nodecraft_media::{DocumentLimits, Limits, MediaKind, MeshLimits, Sniffed, probe_document, probe_image, probe_mesh, sniff};
use nodecraft_types::{CanvasId, Error, MediaMeta, Mime, NodeId};

/// Most files one drop adds; the rest are reported as skipped.
pub const MAX_FILES: usize = 32;
/// Per-file limit for this bounded byte/drop adapter; native stream APIs support larger assets.
pub const MAX_MEDIA_BYTES: usize = MAX_ASSET_BYTES;
/// Buffered UI drop acquisition envelope, independent of native retained-project capacity.
pub const MAX_PROJECT_MEDIA_BYTES: usize = MAX_TOTAL_ASSET_BYTES;
/// Most text one drop adds, across all its files. A paste is one command, and a command's
/// strings share a 1 MiB budget; this leaves room for the ids, kinds and media types beside it.
pub const MAX_DROP_TEXT_BYTES: usize = 960 * 1024;

/// The most files of one drop whose recipe or workflow is kept to offer rebuilding it.
pub const MAX_OFFERS: usize = 8;

/// One file to add: a name for messages (never trusted for its type) and its bytes.
pub struct Incoming<'a> {
    pub name: &'a str,
    pub bytes: &'a [u8],
}

/// Metadata obtained by the native video service for exactly these immutable file bytes.
/// It cannot be supplied through command JSON or constructed from untrusted metadata alone.
#[derive(Clone, Debug)]
pub struct ProbedMovie {
    hash: nodecraft_types::Blake3,
    meta: MediaMeta,
}

impl ProbedMovie {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_video(asset: &nodecraft_media::video::VideoAsset) -> Self {
        let movie = asset.metadata();
        let duration_ms = movie.duration_us.div_ceil(1000);
        Self {
            hash: nodecraft_types::Blake3::from_bytes(asset.hash().0),
            meta: MediaMeta { duration_ms: Some(duration_ms), width: Some(movie.width), height: Some(movie.height), ..MediaMeta::default() },
        }
    }
}

fn enrich_movie(hash: nodecraft_types::Blake3, mime: &Mime, meta: &mut MediaMeta, movies: &[ProbedMovie]) {
    if mime.essence().starts_with("video/")
        && let Some(movie) = movies.iter().take(MAX_FILES).find(|movie| movie.hash == hash)
    {
        meta.duration_ms = meta.duration_ms.or(movie.meta.duration_ms);
        meta.width = meta.width.or(movie.meta.width);
        meta.height = meta.height.or(movie.meta.height);
    }
}

/// What a drop did: the nodes it added, and why each other file was left out.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub nodes: Vec<NodeId>,
    pub skipped: Vec<(String, String)>,
    /// What the files said about how they were made, for the first [`MAX_OFFERS`] that did.
    pub offers: Vec<crate::recipe::Offer>,
    /// How many more pictures did, after those. They were added like any picture.
    pub unoffered: usize,
}

impl Imported {
    /// A one-line notice for anything left out, if anything was.
    pub fn notice(&self) -> Option<String> {
        match self.skipped.as_slice() {
            [] => None,
            [(name, why)] => Some(format!("{name} wasn't added: {why}.")),
            [(name, why), rest @ ..] => Some(format!("{name} wasn't added: {why} (and {} more files weren't).", rest.len())),
        }
    }
}

fn too_much_text() -> String {
    format!("at most {} KiB of text can be added at once", MAX_DROP_TEXT_BYTES / 1024)
}

/// Text from a file's bytes, at most `limit` bytes of UTF-8: UTF-8, or UTF-16 with a byte-order
/// mark (an odd trailing byte is refused, not dropped). Control characters anywhere, not only in
/// the first KiB that sniffing looks at, mean the file isn't text.
fn text_of(bytes: &[u8], mime: &str, limit: usize) -> Result<String, String> {
    let utf16 = |big: bool| -> Result<String, String> {
        let (pairs, rest) = bytes.get(2..).unwrap_or(&[]).as_chunks::<2>();
        if !rest.is_empty() {
            return Err("the UTF-16 text ends in half a character".into());
        }
        let mut text = String::new();
        for unit in char::decode_utf16(pairs.iter().map(|pair| if big { u16::from_be_bytes(*pair) } else { u16::from_le_bytes(*pair) })) {
            text.push(unit.map_err(|_| "the text isn't valid UTF-16".to_owned())?);
            if text.len() > limit {
                return Err(too_much_text());
            }
        }
        Ok(text)
    };
    let text = match mime {
        "text/plain; charset=utf-16le" => utf16(false)?,
        "text/plain; charset=utf-16be" => utf16(true)?,
        _ => {
            let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
            if body.len() > limit {
                return Err(too_much_text());
            }
            std::str::from_utf8(body).map_err(|_| "the text isn't valid UTF-8".to_owned())?.to_owned()
        }
    };
    if text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\x0C')) {
        return Err("the file has binary data in it, so it isn't text".into());
    }
    Ok(text)
}

/// What one file will become, decided before anything is stored.
enum Plan<'a> {
    Text(String),
    Media {
        kind: &'static str,
        mime: Mime,
        meta: MediaMeta,
        bytes: &'a [u8],
    },
    /// A ComfyUI workflow file, as the card that runs it (#9).
    Card(Box<nodecraft_graph::Node>),
}

/// Images NodeCraft can store but not yet decode (common camera formats): kept without a size.
fn decodes_later(sniffed: &Sniffed) -> bool {
    matches!(sniffed.mime, "image/heic" | "image/heif" | "image/avif")
}

/// What a sound's or a movie's headers state: its length (#179, #608), and a sound's sample rate
/// and channels or a movie's frame size. A model priced per second of source can then quote it,
/// and one with source limits check it, before anything is paid. Headers that can't be read
/// leave the fields unknown: the file still imports, and the provider checks it.
pub(crate) fn timed_meta(mime: &str, bytes: &[u8]) -> MediaMeta {
    let mut meta = MediaMeta::default();
    if mime.starts_with("audio/") {
        let sound = nodecraft_media::probe_sound(bytes);
        (meta.duration_ms, meta.sample_rate, meta.channels) = (sound.duration_ms, sound.sample_rate, sound.channels);
    } else if mime.starts_with("video/")
        && let Ok(movie) = nodecraft_media::probe_movie(bytes)
    {
        (meta.duration_ms, meta.width, meta.height) = (movie.duration_ms, movie.width, movie.height);
    }
    meta
}

/// The plan for one file, given the text still allowed in this drop.
fn plan<'a>(file: &Incoming<'a>, text_left: usize) -> Result<Plan<'a>, String> {
    let Some(sniffed) = sniff(file.bytes) else {
        return Err(if file.bytes.is_empty() { "the file is empty".into() } else { "NodeCraft doesn't recognise this kind of file".into() });
    };
    if matches!(sniffed.mime, "image/x-exr" | "image/vnd.radiance") {
        return Err("HDR images can't be added yet; convert to PNG or JPEG first".into());
    }
    let kind = match sniffed.kind {
        MediaKind::Text => return text_of(file.bytes, sniffed.mime, text_left).map(Plan::Text),
        MediaKind::Image => "source.image",
        MediaKind::Video => "source.video",
        MediaKind::Audio => "source.audio",
        MediaKind::Model3d => "source.mesh",
        MediaKind::Document => "source.document",
        MediaKind::Style => return Err("a style stays on the card that trained it; wire that card instead".into()),
    };
    if file.bytes.len() > MAX_ASSET_BYTES {
        return Err(format!("media over {} MiB can't be added to a project yet", MAX_ASSET_BYTES / (1024 * 1024)));
    }
    let mut meta = MediaMeta::default();
    if sniffed.kind == MediaKind::Image {
        if sniffed.mime == nodecraft_media::svg::MIME {
            let info = nodecraft_media::svg::probe(file.bytes, &Limits::default()).map_err(|_| "the SVG is unsafe or exceeds its limits".to_owned())?;
            meta.width = Some(info.width);
            meta.height = Some(info.height);
        } else {
            match probe_image(file.bytes, &Limits::default()) {
                // Everything the header proves travels with the asset (#393), and is checked again
                // whenever the reference is written.
                Ok(probed) => {
                    meta = nodecraft_format::image_header_meta(&probed);
                    // Its colours are converted from its profile wherever it is used from now on; one
                    // that can't be is recorded as looked at, so that no card offers to use it.
                    let embeds = meta.color_space == Some(nodecraft_types::ColorSpace::IccProfile);
                    let unusable = embeds.then_some(nodecraft_types::ColorProfile::Unsupported);
                    meta.color_profile = nodecraft_format::image_color_profile(file.bytes).or(unusable);
                }
                Err(_) if decodes_later(&sniffed) => {}
                Err(_) => return Err("the image can't be read".into()),
            }
        }
    }
    if matches!(sniffed.kind, MediaKind::Video | MediaKind::Audio) {
        meta = timed_meta(sniffed.mime, file.bytes);
    }
    if sniffed.kind == MediaKind::Model3d {
        // Read the whole model now, so a file that can't be shown (an external buffer, Draco
        // compression, past the limits) is refused with its reason instead of landing broken.
        let info = probe_mesh(file.bytes, &MeshLimits::default()).map_err(|error| format!("the 3D model can't be read: {error}"))?;
        meta.vertices = u32::try_from(info.vertices).ok();
        meta.triangles = u32::try_from(info.triangles).ok();
    }
    if sniffed.kind == MediaKind::Document {
        // Open it now, so a damaged or password-protected PDF is refused with its reason.
        let info = probe_document(file.bytes, &DocumentLimits::default()).map_err(|error| format!("the PDF can't be read: {error}"))?;
        if info.pages == 0 {
            return Err("the PDF has no pages".into());
        }
        meta.page_count = Some(info.pages);
    }
    let mime = sniffed.mime.parse().map_err(|_| "the file type isn't supported".to_owned())?;
    Ok(Plan::Media { kind, mime, meta, bytes: file.bytes })
}

/// The type and header facts of a media file, recognised from its bytes as a dropped file is;
/// why not, for text and what a source card can't hold. My library uses it to rebuild a
/// damaged index from the files it kept (#96).
pub(crate) fn describe_media(bytes: &[u8]) -> Result<(Mime, MediaMeta), String> {
    match plan(&Incoming { name: "", bytes }, 0)? {
        Plan::Media { mime, meta, .. } => Ok((mime, meta)),
        Plan::Text(_) | Plan::Card(_) => Err("it is text, not media".into()),
    }
}

/// One media file stored on its own, for a caller that references it in its next edit (App
/// mode's form, #95). It is recognised from its bytes as a drop is; text and what a source node
/// can't hold are refused. Until an edit references it, the asset is collected as any other.
pub fn import_media(session: &mut Session, file: &Incoming<'_>) -> Result<nodecraft_types::AssetRef, Error> {
    import_media_with_movie(session, file, None)
}

/// As [`import_media`], optionally filling unknown header fields from a matching native probe.
pub fn import_media_with_movie(session: &mut Session, file: &Incoming<'_>, movie: Option<&ProbedMovie>) -> Result<nodecraft_types::AssetRef, Error> {
    let refused =
        |why: String| Error::new(nodecraft_types::ErrorKind::InvalidInput, format!("{} can't be used: {why}.", file.name.chars().take(80).collect::<String>()));
    if sniff(file.bytes).is_some_and(|sniffed| sniffed.kind == MediaKind::Text) {
        return Err(refused("it is text, not media".into()));
    }
    match plan(file, 0).map_err(refused)? {
        Plan::Media { mime, mut meta, bytes, .. } => {
            let hash = session.import_asset(bytes)?;
            enrich_movie(hash, &mime, &mut meta, movie.map(std::slice::from_ref).unwrap_or_default());
            Ok(nodecraft_types::AssetRef { hash, mime, meta })
        }
        Plan::Text(_) | Plan::Card(_) => Err(refused("it is text, not media".into())),
    }
}

/// Adds source nodes through one candidate-store transaction and one undo step. Ineligible
/// files are skipped in input order; a rejected transaction preserves existing staged assets.
/// At most 32 node/source plans are admitted, but skipped bookkeeping is O(files.len()).
pub fn import_files(session: &mut Session, canvas: CanvasId, at: Position, step: f32, files: &[Incoming<'_>], ids: &[NodeId]) -> Result<Imported, Error> {
    import_files_with_movies(session, canvas, at, step, files, ids, &[])
}

/// As [`import_files`], preserving one atomic edit while filling unknown video header fields.
/// Callers obtain probes asynchronously before publication; no tool executes in this function.
pub fn import_files_with_movies(
    session: &mut Session,
    canvas: CanvasId,
    at: Position,
    step: f32,
    files: &[Incoming<'_>],
    ids: &[NodeId],
    movies: &[ProbedMovie],
) -> Result<Imported, Error> {
    import_files_positioned(session, canvas, at, step, files, ids, movies, &|node, _| node.pos)
}

/// As [`import_files_with_movies`], with pure placement of each fully resolved payload before
/// the existing single paste/import transaction. Headless callers retain top-left semantics.
#[allow(clippy::too_many_arguments)]
pub fn import_files_positioned(
    session: &mut Session,
    canvas: CanvasId,
    at: Position,
    step: f32,
    files: &[Incoming<'_>],
    ids: &[NodeId],
    movies: &[ProbedMovie],
    position: &dyn Fn(&nodecraft_graph::Node, &nodecraft_nodes::Registry) -> Position,
) -> Result<Imported, Error> {
    import_titled(session, canvas, at, step, files, ids, movies, position, &[], &[])
}

/// As [`import_files_positioned`], titling each media card with the matching entry of `titles`
/// and using `hashes[i]` as file `i`'s BLAKE3 when given (the store verifies it before publishing).
#[allow(clippy::too_many_arguments)]
pub(crate) fn import_titled(
    session: &mut Session,
    canvas: CanvasId,
    at: Position,
    step: f32,
    files: &[Incoming<'_>],
    ids: &[NodeId],
    movies: &[ProbedMovie],
    position: &dyn Fn(&nodecraft_graph::Node, &nodecraft_nodes::Registry) -> Position,
    titles: &[String],
    hashes: &[nodecraft_types::Blake3],
) -> Result<Imported, Error> {
    let result = crate::session::guard(|| staged::run(session, canvas, at, step, files, ids, movies, position, titles, hashes));
    match result {
        Ok(imported) => Ok(imported),
        Err(mut error) => {
            // The candidate has ended before maintenance. This never retains/removes logical
            // entries or turns successful publication into a refusal. Debt remains charged.
            if crate::session::guard(|| session.assets().collect_garbage()).is_err() {
                error.message.push_str(" Asset maintenance also failed; retry maintenance before importing again.");
            }
            Err(error)
        }
    }
}

mod folder;
mod library;
mod staged;
pub use folder::{FolderImported, FolderTarget, import_folder};
pub use library::{FileState, LibraryFile, LibraryImported, MAX_NAME_CHARS, import_library, public_name};
#[cfg(test)]
mod tests;
