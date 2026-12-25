//! `deck.export` (#692): draws a Deck card's slides at its frame size, as the presenter lays them
//! out, and writes one slide as a PNG or the slides as one PDF. `deck.export_images` writes each
//! slide as a PNG of its own in a folder. Either captures every slide it was asked for at once, so
//! an edit made while they are drawn is in none of them. The command looks up what each
//! source layer shows; drawing waits for the export itself, which is native only. A source whose
//! node shows nothing, or whose image is missing, damaged or too large, draws as an empty box and
//! is reported, so an export never fails over one. A picture or font the project's storage is only
//! too busy for is waited for, and is an error if that takes too long: it is never left out.
use crate::commands::{CommandSpec, Context, Effect, invalid, params};
use crate::deck_cmds;
#[cfg(not(target_arch = "wasm32"))]
use crate::{export::Wait, export_job::ExportProgress, recipe::store};
use nodecraft_actions::deck::{self, Drawable};
use nodecraft_actions::layers::Frame;
#[cfg(not(target_arch = "wasm32"))]
use nodecraft_format::export::OldRecipe;
use nodecraft_types::{AssetRef, CanvasId, Error, ErrorKind, NodeId};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::path::PathBuf;

/// Most pixel bytes one PDF export draws, across its slides (each held until the file is
/// written).
pub const MAX_PDF_PIXEL_BYTES: u64 = 1 << 30;
/// Largest file an export writes.
pub const MAX_EXPORT_BYTES: usize = 1 << 30;
/// Longest name the images of a folder export share, in bytes.
pub const MAX_IMAGE_NAME_BYTES: usize = 200;
/// Most taken numbers one image of a folder export steps past.
const MAX_NUMBERS: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlideFormat {
    Png,
    Pdf,
}

/// The slides an export draws, each with what its sources show as the export was asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct SlidesExport {
    pub frame: Frame,
    pub format: SlideFormat,
    /// Each slide's id and what it draws.
    pub slides: Vec<(String, Drawable<AssetRef>)>,
    /// Each source whose node shows nothing, as (slide id, layer id).
    pub missing: Vec<(String, String)>,
    /// The card's bounded collection of imported fonts.
    pub fonts: Vec<(String, AssetRef)>,
}

impl SlidesExport {
    /// The export's result once `bytes` are written, with what drawing the slides found.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn result(&self, bytes: u64, drawn: &Rendered) -> Json {
        self.noted(json!({"bytes": bytes, "slides": self.slides.len()}), drawn, |_| true)
    }

    /// `result` with what drawing the slides found, for those that were `written`.
    #[cfg(not(target_arch = "wasm32"))]
    fn noted(&self, mut result: Json, drawn: &Rendered, written: impl Fn(&str) -> bool) -> Json {
        let Rendered { unreadable, font_fallbacks, missing_characters, .. } = drawn;
        let missing = self.missing.iter().filter(|(slide, _)| written(slide)).chain(unreadable).map(|(slide, layer)| json!({"slide": slide, "layer": layer}));
        if let Some(result) = result.as_object_mut() {
            result.insert("missing".into(), missing.collect());
        }
        if !font_fallbacks.is_empty()
            && let Some(result) = result.as_object_mut()
        {
            result.insert(
                "font_fallbacks".into(),
                json!(
                    font_fallbacks
                        .iter()
                        .map(|(slide, layer, font)| json!({"slide": slide, "layer": layer, "font": font, "resolved": "lato"}))
                        .collect::<Vec<_>>()
                ),
            );
        }
        if !missing_characters.is_empty()
            && let Some(result) = result.as_object_mut()
        {
            let entries = missing_characters.iter().map(|(slide, layer, characters)| json!({"slide": slide, "layer": layer, "characters": characters}));
            result.insert("missing_characters".into(), entries.collect());
        }
        result
    }
}

/// An export's bytes, and the image sources drawn as empty boxes because their image couldn't
/// be used.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(crate) struct Rendered {
    pub bytes: Vec<u8>,
    pub unreadable: Vec<(String, String)>,
    pub font_fallbacks: Vec<(String, String, String)>,
    /// The characters no font here has, drawn as spaces, by slide and text layer.
    pub missing_characters: Vec<(String, String, Vec<String>)>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportParams {
    canvas: CanvasId,
    id: NodeId,
    format: SlideFormat,
    /// The one slide to export; a PNG needs it, a PDF without it has every slide.
    #[serde(default)]
    slide: Option<String>,
    path: PathBuf,
    #[serde(default)]
    overwrite: bool,
    /// Draws and writes on the export worker; the reply is a receipt for `export.status`.
    #[serde(default)]
    background: bool,
}

/// The deck's slides as they are now: those `wanted`, in that order, or all of them.
fn capture(c: &Context<'_>, canvas: CanvasId, id: NodeId, format: SlideFormat, wanted: Option<&[String]>) -> Result<SlidesExport, Error> {
    let node = deck_cmds::card(c, canvas, id)?;
    let on = deck_cmds::canvas(c, canvas)?;
    let stored = deck_cmds::stored(node)?;
    let frame = deck_cmds::frame(c, node)?;
    let named = |id: &String| stored.index_of(id).and_then(|at| stored.slides.get(at)).ok_or_else(|| Error::new(ErrorKind::NotFound, "slide does not exist"));
    let chosen: Vec<&deck::Slide> = match wanted {
        Some(wanted) => wanted.iter().map(named).collect::<Result<_, _>>()?,
        None => stored.slides.iter().collect(),
    };
    if chosen.is_empty() {
        return Err(invalid("the deck has no slides to export"));
    }
    let mut slides = Vec::with_capacity(chosen.len());
    let mut missing = Vec::new();
    for slide in chosen {
        let drawn = deck::drawable(slide, frame, |origin, nth| deck_cmds::shown(on, origin, nth));
        missing.extend(drawn.missing.iter().map(|layer| (slide.id.clone(), layer.clone())));
        slides.push((slide.id.clone(), drawn));
    }
    Ok(SlidesExport { frame, format, slides, missing, fonts: deck_cmds::fonts::held(node) })
}

fn export(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: ExportParams = params(value)?;
    crate::export::check(&p.path)?;
    if p.slide.is_none() && p.format == SlideFormat::Png {
        return Err(invalid("a PNG holds one slide; name it with slide"));
    }
    let what = capture(c, p.canvas, p.id, p.format, p.slide.as_ref().map(std::slice::from_ref))?;
    let pixels = u64::from(what.frame.width).saturating_mul(u64::from(what.frame.height)).saturating_mul(4);
    if pixels.saturating_mul(what.slides.len() as u64) > MAX_PDF_PIXEL_BYTES {
        return Err(invalid("the deck is too large to export as one PDF; export fewer slides, or make the deck smaller"));
    }
    Ok(Effect::Export { what: crate::export::Exported::Slides(Box::new(what)), path: p.path, overwrite: p.overwrite, background: p.background })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImagesParams {
    canvas: CanvasId,
    id: NodeId,
    /// The slides to export, in this order; every slide without it.
    #[serde(default)]
    slides: Option<Vec<String>>,
    folder: PathBuf,
    /// What each file is called, before its number.
    name: String,
    #[serde(default)]
    background: bool,
}

fn export_images(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: ImagesParams = params(value)?;
    if p.slides.as_ref().is_some_and(|slides| slides.len() > deck::MAX_SLIDES) {
        return Err(Error::new(ErrorKind::InvalidInput, format!("at most {} slides can be exported at once", deck::MAX_SLIDES)));
    }
    let unusable = |c: char| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
    if p.name.trim().is_empty() || p.name.len() > MAX_IMAGE_NAME_BYTES || p.name.starts_with('.') || p.name.contains(unusable) {
        return Err(invalid("name is what each file is called before its number: up to 200 bytes, with no / \\ : * ? \" < > | and no dot in front"));
    }
    crate::export::check(&p.folder.join(image_name(&p.name, MAX_NUMBERS)))?;
    let slides = Box::new(capture(c, p.canvas, p.id, SlideFormat::Png, p.slides.as_deref())?);
    // Never over a file that is already there: a taken number is stepped past.
    Ok(Effect::Export { what: crate::export::Exported::SlideImages { slides, name: p.name }, path: p.folder, overwrite: false, background: p.background })
}

fn image_name(name: &str, number: usize) -> String {
    format!("{name}-{number}.png")
}

fn enabled(c: &Context<'_>, value: &Json) -> Result<(), Error> {
    export(c, value).map(|_| ())
}

fn images_enabled(c: &Context<'_>, value: &Json) -> Result<(), Error> {
    export_images(c, value).map(|_| ())
}

/// The card's fonts that can be read, checked and bounded as the editor does.
#[cfg(not(target_arch = "wasm32"))]
fn payloads(assets: &nodecraft_format::AssetStore, what: &SlidesExport, wait: &Wait<'_>) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let mut payloads = Vec::new();
    for (name, asset) in what.fonts.iter().take(nodecraft_actions::layers::MAX_FONTS) {
        match wait.read(|| crate::layer_cmds::fonts::bytes(assets, asset)) {
            Ok(bytes) if nodecraft_actions::layers::font_info(&bytes).is_ok() => payloads.push((name.clone(), bytes)),
            Err(error) if passing(&error) => return Err(error),
            Ok(_) | Err(_) => {}
        }
    }
    Ok(payloads)
}

/// Whether `error` says nothing about the picture or font itself: the storage stayed busy, or the
/// export was cancelled.
#[cfg(not(target_arch = "wasm32"))]
fn passing(error: &Error) -> bool {
    error.kind == ErrorKind::Busy || nodecraft_format::asset_source::TransferCancel::is_cancellation(error)
}

/// The file's bytes: the one slide as a PNG, or every slide as a page of a PDF. `step` is told how
/// many slides are drawn before each one and before the file is put together, and may refuse;
/// `wait` says how long it waits for busy storage, and its cancel also stops a slide part-way.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn render(
    assets: &nodecraft_format::AssetStore,
    what: &SlidesExport,
    wait: &Wait<'_>,
    step: &dyn Fn(usize) -> Result<(), Error>,
) -> Result<Rendered, Error> {
    let payloads = payloads(assets, what, wait)?;
    let fonts = crate::action_exec::layers::drawable(&payloads);
    let mut pages = Vec::new();
    let mut found = Rendered::default();
    for (at, (slide, drawn)) in what.slides.iter().enumerate() {
        step(at)?;
        pages.push(page(assets, what.frame, slide, drawn, &fonts, wait, &mut found)?);
    }
    step(pages.len())?;
    found.bytes = match (what.format, pages.as_slice()) {
        (SlideFormat::Png, [page]) => png(page)?,
        (SlideFormat::Png, _) => return Err(invalid("a PNG holds one slide")),
        (SlideFormat::Pdf, _) => nodecraft_media::images_to_pdf(pages).map_err(|e| Error::new(ErrorKind::Internal, e.to_string()))?,
    };
    if found.bytes.len() > MAX_EXPORT_BYTES {
        return Err(Error::new(ErrorKind::InvalidInput, "the export is too large to write; export fewer slides, or make the deck smaller"));
    }
    Ok(found)
}

#[cfg(not(target_arch = "wasm32"))]
fn png(page: &nodecraft_media::PageImage) -> Result<Vec<u8>, Error> {
    nodecraft_media::encode_png(page.width, page.height, &page.rgba, &crate::action_exec::decode_limits(nodecraft_actions::image::ImageLimits::default()))
        .map_err(|e| Error::new(ErrorKind::Internal, format!("the slide can't be encoded: {e}")))
}

/// Slide `slide` drawn at the frame's size, with what couldn't be drawn as asked added to `found`.
#[cfg(not(target_arch = "wasm32"))]
fn page(
    assets: &nodecraft_format::AssetStore,
    frame: Frame,
    slide: &str,
    drawn: &Drawable<AssetRef>,
    fonts: &nodecraft_actions::layers::Fonts<'_>,
    wait: &Wait<'_>,
    found: &mut Rendered,
) -> Result<nodecraft_media::PageImage, Error> {
    use nodecraft_actions::layers::{Content, text_report};
    for layer in &drawn.layers {
        if layer.visible
            && layer.opacity > 0.0
            && let Content::Text { font, .. } = &layer.content
        {
            if !fonts.has(font) {
                found.font_fallbacks.push((slide.to_owned(), layer.id.clone(), font.clone()));
            }
            // A font too damaged to look through fails the drawing below, which says so.
            let missing = text_report(layer, fonts).map(|report| report.missing).unwrap_or_default();
            if !missing.is_empty() {
                found.missing_characters.push((slide.to_owned(), layer.id.clone(), missing));
            }
        }
    }
    let (raster, boxed) = draw(assets, frame, drawn, fonts, Default::default(), wait)?;
    found.unreadable.extend(boxed.into_iter().map(|layer| (slide.to_owned(), layer)));
    Ok(nodecraft_media::PageImage { width: raster.width(), height: raster.height(), rgba: raster.pixels().to_vec() })
}

/// Draws each slide and writes it into `folder` before the next, as `name` and the next number no
/// file there has. A slide that can't be drawn is reported and the rest go on; a file that can't
/// be written ends the export, since the next one couldn't be either. Files already written stay,
/// after a cancel too. With none written the first reason is the error.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_images(
    assets: &nodecraft_format::AssetStore,
    what: &SlidesExport,
    name: &str,
    folder: &std::path::Path,
    control: Option<&crate::export_job::Control>,
) -> Result<Json, Error> {
    write_images_with(assets, what, name, folder, control, &png, &|path, bytes| craft_atomic::write_new(path, bytes))
}

/// How a slide becomes a file: its picture encoded, then the bytes written to a new file. Passed
/// in so a test can act between the two.
#[cfg(not(target_arch = "wasm32"))]
type Encode<'a> = &'a dyn Fn(&nodecraft_media::PageImage) -> Result<Vec<u8>, Error>;
#[cfg(not(target_arch = "wasm32"))]
type WriteNew<'a> = &'a dyn Fn(&std::path::Path, &[u8]) -> std::io::Result<()>;

#[cfg(not(target_arch = "wasm32"))]
fn write_images_with(
    assets: &nodecraft_format::AssetStore,
    what: &SlidesExport,
    name: &str,
    folder: &std::path::Path,
    control: Option<&crate::export_job::Control>,
    encode: Encode<'_>,
    write_new: WriteNew<'_>,
) -> Result<Json, Error> {
    if !folder.is_dir() {
        return Err(Error::new(ErrorKind::NotFound, "the export folder doesn't exist"));
    }
    let cancel = control.map(|control| control.cancel.clone()).unwrap_or_default();
    let wait = if control.is_some() { Wait::worker(&cancel) } else { Wait::caller(&cancel) };
    let payloads = payloads(assets, what, &wait)?;
    let fonts = crate::action_exec::layers::drawable(&payloads);
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let total = count(what.slides.len());
    let mut found = Rendered::default();
    // Each slide written, its file and what became of a recipe file already there under its name.
    let mut files: Vec<(&str, String, Option<OldRecipe>)> = Vec::new();
    let mut failed: Vec<(&str, usize, Error)> = Vec::new();
    let (mut bytes, mut next) = (0u64, 1usize);
    for (at, (slide, drawn)) in what.slides.iter().enumerate() {
        let progress = |completed: usize, files: &[(&str, String, Option<OldRecipe>)], failed: usize| ExportProgress {
            completed: count(completed),
            total,
            written: count(files.len()),
            failed: count(failed),
            recipes_left: count(files.iter().filter(|(.., old)| old.is_some()).count()),
        };
        if let Some(control) = control {
            control.drawing(progress(at, &files, failed.len()))?;
        }
        // Said as soon as it is so: after a cancel nothing else would.
        let settled = |files: &[(&str, String, Option<OldRecipe>)], failed: usize| {
            if let Some(control) = control {
                control.drawn(progress(files.len().saturating_add(failed), files, failed));
            }
        };
        let mut notes = Rendered::default();
        let image = page(assets, what.frame, slide, drawn, &fonts, &wait, &mut notes).and_then(|page| encode(&page));
        // The last moment a cancel keeps this file from being written.
        cancel.check()?;
        let image = match image {
            Ok(image) => image,
            Err(error) => {
                failed.push((slide, at.saturating_add(1), error));
                settled(&files, failed.len());
                continue;
            }
        };
        match write_numbered(folder, name, &mut next, &image, write_new) {
            Ok(file) => {
                // A slide has no recipe and never replaces a file, so one there is another picture's.
                let old = store::clear_old(&folder.join(&file), None, false);
                files.push((slide, file, old));
                settled(&files, failed.len());
            }
            Err(error) => {
                failed.push((slide, at.saturating_add(1), error));
                settled(&files, failed.len());
                break;
            }
        }
        bytes = bytes.saturating_add(image.len() as u64);
        found.unreadable.append(&mut notes.unreadable);
        found.font_fallbacks.append(&mut notes.font_fallbacks);
        found.missing_characters.append(&mut notes.missing_characters);
    }
    if let Some(control) = control {
        control.phase(crate::export_job::ExportPhase::Finishing)?;
    }
    if files.is_empty()
        && let Some((_, _, error)) = failed.first()
    {
        return Err(error.clone());
    }
    let mut result = json!({"bytes": bytes, "slides": what.slides.len(),
        "files": files.iter().map(|(slide, file, old)| match old {
            Some(old) => json!({"slide": slide, "file": file, "old_recipe": old}),
            None => json!({"slide": slide, "file": file}),
        }).collect::<Vec<_>>()});
    if !failed.is_empty()
        && let Some(result) = result.as_object_mut()
    {
        let entries = failed.iter().map(|(slide, number, error)| json!({"slide": slide, "number": number, "message": error.message}));
        result.insert("failed".into(), entries.collect());
    }
    Ok(what.noted(result, &found, |slide| files.iter().any(|(written, ..)| *written == slide)))
}

/// Writes `bytes` as the first `name-N.png` from `next` on that isn't there yet, and returns its
/// name. `next` moves past it.
#[cfg(not(target_arch = "wasm32"))]
fn write_numbered(folder: &std::path::Path, name: &str, next: &mut usize, bytes: &[u8], write_new: WriteNew<'_>) -> Result<String, Error> {
    for _ in 0..MAX_NUMBERS {
        let file = image_name(name, *next);
        *next = next.saturating_add(1);
        let path = folder.join(&file);
        if path.symlink_metadata().is_ok() {
            continue;
        }
        match write_new(&path, bytes) {
            Ok(()) => return Ok(file),
            // It appeared since the check above.
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(crate::export::io_error(error.kind())),
        }
    }
    Err(Error::new(ErrorKind::Conflict, "no free number was left for a file; choose another folder"))
}

/// One slide drawn at its frame size, and the image layers it drew as empty boxes because their
/// image couldn't be used. A source with nothing to show is an empty grey box too.
#[cfg(not(target_arch = "wasm32"))]
fn draw(
    assets: &nodecraft_format::AssetStore,
    frame: Frame,
    drawn: &Drawable<AssetRef>,
    fonts: &nodecraft_actions::layers::Fonts<'_>,
    limits: nodecraft_actions::image::ImageLimits,
    wait: &Wait<'_>,
) -> Result<(nodecraft_actions::image::Raster, Vec<String>), Error> {
    use nodecraft_actions::layers::{self, Content, Layer, Layers, ShapeKind};
    let mut images = Vec::with_capacity(drawn.images.len());
    let mut decoded = 0u64;
    for asset in &drawn.images {
        wait.cancel.check()?;
        // An image that can't be used is an empty box, as the presenter shows it.
        let image = match wait.read(|| raster(assets, asset, limits)) {
            Ok(image) => image,
            Err(error) if passing(&error) => return Err(error),
            Err(_) => {
                images.push(None);
                continue;
            }
        };
        decoded = decoded.saturating_add(image.pixels().len() as u64);
        if decoded > limits.working_bytes {
            return Err(Error::new(ErrorKind::InvalidInput, "a slide's images are too large to draw together; make some smaller first (Resize)"));
        }
        images.push(Some(image));
    }
    let mut unreadable = Vec::new();
    let empty = |layer: &Layer| Layer {
        content: Content::Shape { shape: ShapeKind::Rectangle, fill: None, stroke: Some(EMPTY_BOX.into()), stroke_width: 2.0 },
        ..layer.clone()
    };
    let scene: Vec<Layer> = drawn
        .layers
        .iter()
        .map(|layer| match layer.content {
            Content::Source { .. } => empty(layer),
            Content::Image { input, .. } if images.get(input as usize).is_none_or(Option::is_none) => {
                unreadable.push(layer.id.clone());
                empty(layer)
            }
            _ => layer.clone(),
        })
        .collect();
    let raster = layers::composite_controlled(frame, &Layers { layers: scene }, &images, fonts, 1.0, limits, &|_| wait.cancel.check().is_err())
        .map_err(|e| wait.cancel.check().err().unwrap_or_else(|| Error::new(ErrorKind::InvalidInput, format!("the slide can't be drawn: {e}"))))?;
    Ok((raster, unreadable))
}

/// The outline a source with nothing to show draws as: a plain grey outline on the slide, where
/// the editor's stage draws its own placeholder.
#[cfg(not(target_arch = "wasm32"))]
const EMPTY_BOX: &str = "#9a9a9a";

/// An image asset decoded through the same verified, bounded path as the image actions.
#[cfg(not(target_arch = "wasm32"))]
fn raster(
    assets: &nodecraft_format::AssetStore,
    asset: &AssetRef,
    limits: nodecraft_actions::image::ImageLimits,
) -> Result<nodecraft_actions::image::Raster, Error> {
    let unreadable = || Error::new(ErrorKind::InvalidInput, "an image on a slide can't be read");
    assets.validate_reference(asset)?;
    let native = if assets.get(&asset.hash).is_none() {
        let read = assets.preview_read(asset).map_err(|error| match error {
            nodecraft_format::PreviewReadError::Missing => Error::new(ErrorKind::NotFound, "an image on a slide isn't in this project"),
            _ => unreadable(),
        })?;
        Some(read.read_verified(&Default::default(), &Default::default()).map_err(|error| match error {
            nodecraft_format::PreviewReadError::Busy => crate::export::storage_busy(),
            _ => unreadable(),
        })?)
    } else {
        None
    };
    let bytes = native.as_deref().or_else(|| assets.get(&asset.hash)).ok_or_else(unreadable)?;
    let decode = crate::action_exec::decode_limits(nodecraft_actions::image::ImageLimits::default());
    let meta = nodecraft_media::probe_image(bytes, &decode).map_err(|_| unreadable())?;
    if u64::from(meta.width).saturating_mul(u64::from(meta.height)) > limits.pixels {
        return Err(Error::new(ErrorKind::InvalidInput, format!("an image on a slide is larger than {} megapixels", limits.pixels / 1_000_000)));
    }
    let (_, decoded) = nodecraft_format::decode_image(&asset.meta, bytes, &decode).map_err(|_| unreadable())?;
    let rgba = decoded.into_rgba8();
    nodecraft_actions::image::Raster::new(rgba.width(), rgba.height(), rgba.into_raw(), limits).map_err(|_| unreadable())
}

fn schema() -> Json {
    let uuid = json!({"type": "string", "format": "uuid"});
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false,
        "required": ["canvas", "id", "format", "path"],
        "properties": {"canvas": uuid, "id": uuid, "format": {"enum": ["png", "pdf"]},
            "slide": {"type": "string", "pattern": "^[A-Za-z0-9_-]{1,64}$"},
            "path": {"type": "string", "minLength": 1, "maxLength": crate::export::MAX_PATH_BYTES},
            "overwrite": {"type": "boolean"}, "background": {"type": "boolean", "default": false}}})
}

fn images_schema() -> Json {
    let uuid = json!({"type": "string", "format": "uuid"});
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false,
        "required": ["canvas", "id", "folder", "name"],
        "properties": {"canvas": uuid, "id": uuid,
            "slides": {"type": "array", "minItems": 1, "maxItems": deck::MAX_SLIDES, "items": {"type": "string", "pattern": "^[A-Za-z0-9_-]{1,64}$"}},
            "folder": {"type": "string", "minLength": 1, "maxLength": crate::export::MAX_PATH_BYTES},
            "name": {"type": "string", "minLength": 1, "maxLength": MAX_IMAGE_NAME_BYTES},
            "background": {"type": "boolean", "default": false}}})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "deck.export",
            label: "Export slides…",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: schema,
            params_doc: "{canvas, id: Deck NodeId, format: \"png\" | \"pdf\", slide?: slide id (required for png), path: absolute file path, overwrite?: bool (default false), background?: bool (default false)} -> {bytes, slides, missing: [{slide, layer}], font_fallbacks?: [{slide, layer, font, resolved: \"lato\"}], missing_characters?: [{slide, layer, characters: [text]}], old_recipe?} or {pending: id}; draws slides at the deck's size, as the presenter shows them, and writes one slide as a PNG, or the named slide or every slide as the pages of one PDF. A source layer whose node shows nothing, or whose image is missing, damaged or too large, draws as an empty box and is listed in missing. Imported deck fonts draw as in the presenter; missing or unreadable fonts use Lato and each visible affected text layer is listed in font_fallbacks. Characters a layer's font and Lato lack draw with one of this computer's fonts; those no font here has are left as spaces and listed in missing_characters. Slides carry no recipe: a NodeCraft recipe file beside a picture that `overwrite` replaced is removed with it (old_recipe is removed, or kept when that failed), and one already there when no file was replaced stays (left) and may describe another image. Refuses a file that's already there unless `overwrite`, a missing folder, a full disk, and a PDF over 1 GiB of pixels, leaving nothing half written. background:true needs an export runner and draws on the export worker: export.status then counts the slides drawn and ends with {state: exported} and the same fields, and export.cancel stops it between slides. Desktop only.",
            enabled,
            run: export,
        },
        CommandSpec {
            id: "deck.export_images",
            label: "Export slides as images…",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: images_schema,
            params_doc: "{canvas, id: Deck NodeId, slides?: [slide id] (default: every slide), folder: absolute path of a folder that exists, name: what each file is called before its number, background?: bool (default false)} -> {bytes, slides, files: [{slide, file, old_recipe?}], failed?: [{slide, number, message}], missing, font_fallbacks?, missing_characters?} or {pending: id}; draws each slide at the deck's size and writes it as <name>-1.png, <name>-2.png and so on, stepping past files already there and never replacing one. Every slide is captured when the command runs, so later edits are in none of the files. A slide that can't be drawn is listed in failed with its place in the export and the rest are still written; a file that can't be written ends the export. slides counts those asked for. old_recipe is left when a NodeCraft recipe file was already there under the new file's name: it stays, and may describe another image. missing, font_fallbacks and missing_characters are as in deck.export. background:true needs an export runner: export.status then counts the slides drawn and the files written, and export.cancel stops it between slides, keeping the files already written. Desktop only.",
            enabled: images_enabled,
            run: export_images,
        },
    ]
}

#[cfg(test)]
mod tests;
