//! Running action jobs (#410): the host's [`ActionExecutor`] for the run executor. Each action
//! kind's visible parameters map onto the request of the matching operation in
//! `nodecraft-actions`; inputs come from the project's assets and text values. New images are
//! encoded as PNG and staged here; a later action in the same run reads them from here (chains),
//! and the host imports the staged assets ([`LocalActions::take_staged`]) before recording the
//! run, so a result never names an asset the project doesn't hold. A failed or cancelled run's
//! staged images are dropped with it. Nothing here touches the document.
//!
//! Image work is CPU work: the host runs action jobs off the UI thread (a worker runtime), and
//! the GPU path (#89) is a later step. A rendered timeline (#109) may be larger than the
//! project's resident limit, so it is staged on its own ([`LocalActions::staged_videos`]) and
//! the host streams it in.
//! Retained rendered media and in-flight read-back reservations share a 1 GiB, 4,096-result
//! budget for this run. A refusal tells the person to render fewer nodes or lower the quality.
use nodecraft_actions::image::{CpuExecutor, ImageLimits, ImageRequest, ImageResult, Raster};
use nodecraft_actions::text::{self, ConcatOptions, MatchMode, ReplaceOptions, SplitMode, TextRequest, TextResult};
use nodecraft_exec::run::{ActionExecutor, Watch};
use nodecraft_format::{AssetStore, PreviewAssetRead, PreviewReadError};
use nodecraft_nodes::JobSpec;
use nodecraft_types::{AssetRef, Blake3, MediaMeta, ParamValues, Value};
use serde_json::{Map, Value as Json, json};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Actions run against a snapshot of the project's assets.
pub struct LocalActions {
    assets: AssetStore,
    /// A later snapshot, once an action was given media that came after the first
    /// ([`Self::see_inputs`]).
    later: Mutex<AssetStore>,
    staged: Mutex<AssetStore>,
    /// Rendered videos, by content hash.
    videos: Mutex<video_staging::Videos>,
    /// ffmpeg and ffprobe, from the settings; renders refuse to run without them.
    video: Option<(PathBuf, PathBuf)>,
    /// For a drag preview (#88): input images larger than this, in pixels on their longer edge,
    /// are scaled down to it before an action works on them.
    preview_edge: Option<u32>,
    /// In a drag preview, how much smaller than its full-size self each staged image is, by
    /// content hash; one that isn't listed is full size.
    scales: Mutex<BTreeMap<Blake3, f64>>,
    /// Closing the owning live round or run stops later GPU views and queued captures.
    capture_cancel: Arc<AtomicBool>,
    work: Option<Arc<control::Work>>,
    #[cfg(not(target_arch = "wasm32"))]
    patience: storage::Patience,
}

impl LocalActions {
    /// Actions reading `assets` (a cheap clone of the session's store: buffers are shared).
    pub fn new(assets: AssetStore) -> Self {
        Self {
            assets,
            later: Mutex::default(),
            staged: Mutex::new(AssetStore::default()),
            videos: Mutex::default(),
            video: None,
            preview_edge: None,
            scales: Mutex::default(),
            capture_cancel: Arc::default(),
            work: None,
            #[cfg(not(target_arch = "wasm32"))]
            patience: Default::default(),
        }
    }

    /// Stops this owner's queued 3D captures and its current capture between views.
    pub fn cancel_captures(&self) {
        self.capture_cancel.store(true, Ordering::Release);
    }

    /// Works on input images scaled down to at most `edge` pixels on their longer edge: a quick,
    /// rough result for a drag preview (#88), never recorded.
    pub fn with_preview_edge(mut self, edge: u32) -> Self {
        self.preview_edge = Some(edge.max(1));
        self
    }

    /// Renders timelines with these tools (`[media]` in the settings; see
    /// `MediaSettings::tools`). Never take them from a project.
    pub fn with_video_tools(mut self, tools: Option<(PathBuf, PathBuf)>) -> Self {
        self.video = tools;
        self
    }

    /// Lets `work` read media that came to the project after these actions were made: what a model
    /// made for a card before it, in the same run. `now` are the project's assets.
    pub(crate) fn see_inputs(&self, work: &JobSpec, now: &AssetStore) {
        let JobSpec::Action { params, inputs, .. } = work else { return };
        let mut later = self.later.lock().unwrap_or_else(PoisonError::into_inner);
        let mut values: Vec<&Value> = params.values().chain(inputs).collect();
        while let Some(value) = values.pop() {
            match value {
                Value::Media(asset) if !self.assets.contains(&asset.hash) && !later.contains(&asset.hash) && now.contains(&asset.hash) => {
                    // Everything there is by now, so the next items of a batch find theirs in it.
                    *later = now.clone();
                    return;
                }
                Value::List(items) => values.extend(items),
                _ => {}
            }
        }
    }

    /// The bytes of a project asset that is in memory.
    fn resident(&self, hash: &Blake3) -> Option<Cow<'_, [u8]>> {
        if let Some(bytes) = self.assets.get(hash) {
            return Some(Cow::Borrowed(bytes));
        }
        self.later.lock().unwrap_or_else(PoisonError::into_inner).get(hash).map(|bytes| Cow::Owned(bytes.to_vec()))
    }

    /// A project asset, to be read from storage.
    fn stored(&self, asset: &AssetRef) -> Result<PreviewAssetRead, PreviewReadError> {
        match self.assets.preview_read(asset) {
            Err(PreviewReadError::Missing) => self.later.lock().unwrap_or_else(PoisonError::into_inner).preview_read(asset),
            read => read,
        }
    }

    /// The videos rendered so far, kept for later actions in the run, for the host to import
    /// by streaming (they may be over the resident limit).
    pub fn staged_videos(&self) -> Vec<(Blake3, Arc<[u8]>)> {
        self.videos.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|(hash, bytes)| (*hash, Arc::clone(bytes))).collect()
    }

    /// The images actions made since the last call, for the host to import.
    pub fn take_staged(&self) -> AssetStore {
        std::mem::take(&mut *self.staged.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The images staged so far, kept for later actions in the run (a cheap clone: buffers are
    /// shared). For a host that imports results step by step.
    pub fn staged(&self) -> AssetStore {
        self.staged.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

fn number(params: &ParamValues, name: &str) -> Result<f64, String> {
    match params.get(name) {
        Some(Value::Number(n)) => Ok(n.get()),
        _ => Err(format!("the {name} setting is missing")),
    }
}

fn whole(params: &ParamValues, name: &str) -> Result<u64, String> {
    match params.get(name) {
        Some(Value::Unsigned(n)) => Ok(n.0),
        _ => Err(format!("the {name} setting is missing")),
    }
}

fn word<'a>(params: &'a ParamValues, name: &str) -> Result<&'a str, String> {
    match params.get(name) {
        Some(Value::Text(t)) => Ok(t),
        _ => Err(format!("the {name} setting is missing")),
    }
}

fn flag(params: &ParamValues, name: &str) -> Result<bool, String> {
    match params.get(name) {
        Some(Value::Bool(b)) => Ok(*b),
        _ => Err(format!("the {name} setting is missing")),
    }
}

/// `#rrggbb` or `#rrggbbaa` as the actions' colour.
fn color(text: &str) -> Result<Json, String> {
    let hex =
        text.strip_prefix('#').filter(|h| matches!(h.len(), 6 | 8) && h.bytes().all(|b| b.is_ascii_hexdigit())).ok_or("a colour is #rrggbb or #rrggbbaa")?;
    let byte = |i: usize| hex.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok()).ok_or("a colour is #rrggbb or #rrggbbaa");
    let alpha = if hex.len() == 8 { byte(6)? } else { 255 };
    Ok(json!({"r": byte(0)?, "g": byte(2)?, "b": byte(4)?, "a": alpha}))
}

fn matcher(p: &ParamValues) -> Result<Json, String> {
    Ok(json!({"target": color(word(p, "target")?)?, "tolerance": number(p, "tolerance")?, "softness": number(p, "softness")?}))
}

/// A blur strength of `sigma` full-size pixels on an image at `scale`: weaker than the actions
/// accept is no blur.
fn scaled_sigma(sigma: f64, scale: f64) -> f64 {
    let scaled = sigma * scale;
    if scale < 1.0 && scaled < 1.0 / 256.0 { 0.0 } else { scaled }
}

/// The image request for action `action` with `params`, for an input at `scale`
/// ([`LocalActions::decode`]).
fn image_request(action: &str, p: &ParamValues, scale: f64) -> Result<ImageRequest, String> {
    let body = match action {
        "image.blur" => json!({"options": {"kind": "gaussian", "sigma": scaled_sigma(number(p, "sigma")?, scale)}}),
        "image.grade" => {
            json!({"options": {"warmth": number(p, "warmth")?, "contrast": number(p, "contrast")?, "saturation": number(p, "saturation")?, "brightness": number(p, "brightness")?}})
        }
        "image.filter" => json!({"options": {"preset": {"kind": word(p, "preset")?}, "intensity": number(p, "intensity")?}}),
        "image.tint" => json!({"options": {"color": color(word(p, "color")?)?, "intensity": number(p, "intensity")?, "blend": word(p, "blend")?}}),
        "image.flip" => json!({"axis": word(p, "axis")?}),
        "image.rotate" => {
            json!({"options": {"angle": number(p, "angle")?, "expand": flag(p, "expand")?, "background": {"r": 0, "g": 0, "b": 0, "a": 0}, "resampling": word(p, "resampling")?}})
        }
        "image.crop" => {
            // The crop stays inside the image: moving its corner shrinks what's left of it.
            let (x, y) = (number(p, "x")?.clamp(0.0, 0.99), number(p, "y")?.clamp(0.0, 0.99));
            json!({"options": {"kind": "normalized", "x": x, "y": y, "width": number(p, "width")?.min(1.0 - x), "height": number(p, "height")?.min(1.0 - y)}})
        }
        "image.key" => json!({"options": {"matcher": matcher(p)?, "mode": word(p, "mode")?}}),
        "image.replace_color" => {
            json!({"options": {"matcher": matcher(p)?, "replacement": color(word(p, "replacement")?)?, "replace_alpha": flag(p, "replace_alpha")?}})
        }
        "image.aspect" => {
            let mode = match word(p, "mode")? {
                // Shown only for Pad; black when the value hasn't been resolved with it visible.
                "pad" => json!({"kind": "pad", "padding": {"kind": "solid", "color": color(word(p, "padding").unwrap_or("#000000"))?}}),
                _ => json!({"kind": "crop"}),
            };
            json!({"options": {"ratio": {"kind": word(p, "ratio")?}, "mode": mode, "anchor": {"x": number(p, "x")?, "y": number(p, "y")?}}})
        }
        "image.overlay" => json!({"options": {
            "anchor": {"kind": word(p, "anchor")?}, "offset_x": 0, "offset_y": 0,
            "size": {"kind": "relative_width", "fraction": number(p, "size")?}, "opacity": number(p, "opacity")?, "resampling": "area"}}),
        "image.duplicate" => json!({"count": whole(p, "count")?}),
        "image.resize" => json!({"options": {"size": {"kind": "scale", "factor": number(p, "factor")?}, "resampling": word(p, "resampling")?}}),
        _ => return Err(format!("{action} isn't an image action this host runs")),
    };
    let mut body: Map<String, Json> = match body {
        Json::Object(map) => map,
        _ => Map::new(),
    };
    body.insert("action".into(), Json::String(action.into()));
    serde_json::from_value(Json::Object(body)).map_err(|_| "the action's settings are out of range".to_owned())
}

/// Every text value in `inputs`, in order: lists (a list port, a split's parts) are flattened,
/// at most three levels deep.
fn texts(inputs: &[Value]) -> Result<Vec<String>, String> {
    fn walk(values: &[Value], depth: usize, out: &mut Vec<String>) -> Result<(), String> {
        for value in values {
            match value {
                Value::Text(t) => out.push(t.clone()),
                Value::List(items) if depth < 3 => walk(items, depth + 1, out)?,
                Value::List(_) => return Err("lists are nested too deeply".into()),
                _ => return Err("a text action takes text".into()),
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(inputs, 0, &mut out)?;
    Ok(out)
}

fn text_request(action: &str, p: &ParamValues, inputs: &[Value]) -> Result<TextRequest, String> {
    let mut all = texts(inputs)?;
    let first = || all.first().cloned().ok_or_else(|| "connect a text input first".to_owned());
    Ok(match action {
        "text.split" => {
            let mode = match word(p, "mode")? {
                "separator" => match word(p, "separator")? {
                    "" => return Err("enter a separator to split by".into()),
                    separator => SplitMode::Separator(separator.to_owned()),
                },
                "regex" => SplitMode::Regex(word(p, "pattern")?.to_owned()),
                "lines" => SplitMode::Lines(usize::try_from(whole(p, "lines")?).map_err(|_| "too many lines per part")?),
                "chars" => SplitMode::Chars(usize::try_from(whole(p, "chars")?).map_err(|_| "too many characters per part")?),
                "paragraphs" => SplitMode::Paragraphs,
                _ => return Err("unknown split mode".into()),
            };
            let max_parts = usize::try_from(whole(p, "max_parts")?).map_err(|_| "too many parts")?;
            TextRequest::Split { input: first()?, mode, max_parts }
        }
        "text.replace" => {
            let find = word(p, "find")?.to_owned();
            let pattern = if flag(p, "regex")? { MatchMode::Regex(find) } else { MatchMode::Literal(find) };
            let options = ReplaceOptions {
                pattern,
                replacement: word(p, "replacement")?.to_owned(),
                case_sensitive: flag(p, "case_sensitive")?,
                whole_word: flag(p, "whole_word")?,
            };
            TextRequest::Replace { input: first()?, options }
        }
        "text.template" => {
            let fields = all.iter().enumerate().map(|(i, text)| ((i + 1).to_string(), text.clone())).collect();
            TextRequest::Template { template: word(p, "template")?.to_owned(), fields }
        }
        "text.concat" => {
            let options = ConcatOptions {
                separator: word(p, "separator")?.to_owned(),
                prefix: word(p, "prefix")?.to_owned(),
                suffix: word(p, "suffix")?.to_owned(),
                trim: flag(p, "trim")?,
                skip_empty: flag(p, "skip_empty")?,
            };
            TextRequest::Concat { inputs: std::mem::take(&mut all), options }
        }
        _ => return Err(format!("{action} isn't a text action this host runs")),
    })
}

/// An image as its file holds it, before a step takes its turn to decode it.
struct Encoded<'a> {
    source: &'a AssetRef,
    bytes: Cow<'a, [u8]>,
    /// The most pixels it decodes to; 0 for an SVG, which is drawn at the size asked for.
    pixels: u64,
}

impl LocalActions {
    /// The image `value` names, decoded within the actions' limits: one of the project's, or one
    /// an earlier action in this run made (chains).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    fn raster(&self, value: Option<&Value>, step: &Step<'_>) -> Result<Raster, String> {
        self.raster_within(value, None, ImageLimits::default(), step).map(|(raster, _)| raster)
    }

    /// [`Self::raster`] of a photo of up to 50 megapixels, for what makes it smaller first.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    fn large_raster(&self, value: Option<&Value>, step: &Step<'_>) -> Result<Raster, String> {
        self.raster_within(value, None, ImageLimits::large(), step).map(|(raster, _)| raster)
    }

    fn raster_within(&self, value: Option<&Value>, svg_edge: Option<u32>, actions: ImageLimits, step: &Step<'_>) -> Result<(Raster, f64), String> {
        self.decode(self.encoded(value, svg_edge.is_some(), actions, step)?, svg_edge, actions)
    }

    /// The file of the image `value` names, or with `svg` of the SVG, once the storage is free.
    /// Its size is within `actions`. Decode it with [`Self::decode`] and the same limits.
    fn encoded<'a>(&'a self, value: Option<&'a Value>, svg: bool, actions: ImageLimits, step: &Step<'_>) -> Result<Encoded<'a>, String> {
        self.check_work()?;
        let Some(Value::Media(source)) = value else { return Err("connect an image first".into()) };
        if svg && source.mime.essence() != nodecraft_media::svg::MIME {
            return Err("Rasterize SVG requires an SVG image".into());
        }
        if !svg && source.mime.essence() == nodecraft_media::svg::MIME {
            return Err("This tool needs a raster image; connect a Rasterize SVG action first".into());
        }
        let staged = self
            .staged
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&source.hash)
            .map(|bytes| {
                self.charge_work(u64::try_from(bytes.len()).unwrap_or(u64::MAX))?;
                Ok::<_, String>(bytes.to_vec())
            })
            .transpose()?;
        // This executes on the action worker. The same bounded image capability as card
        // previews pins native sources and authenticates encoded bytes before decoding.
        let bytes = if let Some(staged) = staged {
            Cow::Owned(staged)
        } else if let Some(resident) = self.resident(&source.hash) {
            self.charge_work(u64::try_from(resident.len()).unwrap_or(u64::MAX))?;
            resident
        } else {
            let input = self.stored(source).map_err(|error| match error {
                PreviewReadError::Missing => "the input image isn't in this project",
                _ => "the input image can't be read",
            })?;
            self.charge_work(input.byte_len())?;
            Cow::Owned(self.read_stored(&input, step).map_err(|unread| unread.reason(|_| "the input image can't be read".into()))?)
        };
        if svg {
            return Ok(Encoded { source, bytes, pixels: 0 });
        }
        // The size first, from the header alone and within what an import takes: the memory this
        // action may use would refuse a photo that is too large, or turned, without saying so.
        let meta = nodecraft_media::probe_image(&bytes, &Default::default()).map_err(|e| format!("the input image can't be read: {e}"))?;
        let pixels = u64::from(meta.width).saturating_mul(u64::from(meta.height));
        if pixels > actions.pixels {
            return Err(too_large(meta.width, meta.height, actions));
        }
        // A drag preview works on a smaller copy.
        let most = self.preview_edge.map_or(u64::MAX, |edge| u64::from(edge).saturating_mul(u64::from(edge)));
        Ok(Encoded { source, bytes, pixels: pixels.min(most) })
    }

    /// `image` within `actions`, or as an SVG drawn `svg_edge` across, and how many of its pixels
    /// stand for one of the full-size image: 1, or less in a drag preview that works on a smaller
    /// copy. Settings counted in pixels are multiplied by it, so the preview shows what the
    /// recorded result will.
    fn decode(&self, image: Encoded<'_>, svg_edge: Option<u32>, actions: ImageLimits) -> Result<(Raster, f64), String> {
        let (source, bytes) = (image.source, &*image.bytes);
        let limits = decode_limits(actions);
        if let Some(edge) = svg_edge {
            let svg = nodecraft_media::svg::render(bytes, edge, &limits).map_err(|e| format!("the SVG can't be rasterized: {e}"))?;
            self.check_work()?;
            let raster = Raster::new(svg.width, svg.height, svg.rgba, actions).map_err(|e| format!("the SVG can't be processed: {e}"))?;
            return Ok((raster, 1.0));
        }
        let (_, decoded) = nodecraft_format::decode_image(&source.meta, bytes, &limits).map_err(|e| format!("the input image can't be read: {e}"))?;
        let scale = self.scales.lock().unwrap_or_else(PoisonError::into_inner).get(&source.hash).copied().unwrap_or(1.0);
        let longer = decoded.width().max(decoded.height());
        if let Some(edge) = self.preview_edge.filter(|edge| longer > *edge) {
            let small = nodecraft_media::thumbnail(&decoded, edge).map_err(|e| format!("the input image can't be read: {e}"))?;
            let scale = scale * f64::from(small.width().max(small.height())) / f64::from(longer);
            let raster = Raster::new(small.width(), small.height(), small.into_rgba(), actions).map_err(|e| format!("the image can't be processed: {e}"))?;
            return Ok((raster, scale));
        }
        let rgba = decoded.into_rgba8();
        let raster = Raster::new(rgba.width(), rgba.height(), rgba.into_raw(), actions).map_err(|e| format!("the image can't be processed: {e}"))?;
        Ok((raster, scale))
    }

    /// Encodes `out` into staging; its reference. It is a PNG, or a JPEG where that would be
    /// larger than a project keeps and nothing in the image is transparent: a large photo.
    fn stage(&self, out: &Raster) -> Result<Value, String> {
        self.charge_work(u64::from(out.width()).saturating_mul(u64::from(out.height())))?;
        let most = nodecraft_format::MAX_ASSET_BYTES;
        let file = nodecraft_media::encode_within(out.width(), out.height(), out.pixels(), &decode_limits(ImageLimits::large()), most)
            .map_err(|e| format!("the result can't be encoded: {e}"))?
            .ok_or_else(|| format!("the result is larger than {} MiB; {SMALLER_FIRST} (Resize)", most / (1024 * 1024)))?;
        self.check_work()?;
        let hash = self.staged.lock().unwrap_or_else(PoisonError::into_inner).insert(&file.bytes).map_err(|e| e.message)?;
        let mime = file.mime.parse().map_err(|_| format!("{} isn't a media type", file.mime))?;
        Ok(Value::Media(AssetRef { hash, mime, meta: MediaMeta { width: Some(out.width()), height: Some(out.height()), ..MediaMeta::default() } }))
    }

    /// [`Self::stage`] for a result made from an image at `scale` ([`Self::decode`]), so an
    /// action after it scales its settings too.
    fn stage_scaled(&self, out: &Raster, scale: f64) -> Result<Value, String> {
        let staged = self.stage(out)?;
        if let Value::Media(asset) = &staged {
            let mut scales = self.scales.lock().unwrap_or_else(PoisonError::into_inner);
            if scale == 1.0 {
                scales.remove(&asset.hash);
            } else {
                scales.insert(asset.hash, scale);
            }
        }
        Ok(staged)
    }

    fn image(&self, action: &str, params: &ParamValues, inputs: &[Value], step: &Step<'_>) -> Result<Value, String> {
        if action == nodecraft_nodes::svg::RASTERIZE {
            let edge = u32::try_from(whole(params, "edge")?).ok().filter(|n| (1..=2048).contains(n)).ok_or("SVG raster edge must be 1 to 2048")?;
            if params.len() != 1 || inputs.len() != 1 {
                return Err("SVG rasterization requires one image and one edge setting".into());
            }
            let source = self.encoded(inputs.first(), true, ImageLimits::default(), step)?;
            let _turn = self.turn(step)?;
            return self.stage(&self.decode(source, Some(edge), ImageLimits::default())?.0);
        }
        // What an action takes doesn't depend on the scale of its input.
        let most = if image_request(action, params, 1.0).is_ok_and(|request| request.takes_large()) { ImageLimits::large() } else { ImageLimits::default() };
        let source = self.encoded(inputs.first(), false, most, step)?;
        let overlay = if action == "image.overlay" { Some(self.encoded(inputs.get(1), false, ImageLimits::default(), step)?) } else { None };
        let _turn = self.turn(step)?;
        let (source, scale) = self.decode(source, None, most)?;
        let limits = if ImageLimits::is_large(source.width(), source.height()) { most } else { ImageLimits::default() };
        let request = image_request(action, params, scale)?;
        let overlay = overlay.map(|overlay| self.decode(overlay, None, ImageLimits::default())).transpose()?.map(|(raster, _)| raster);
        let inputs = nodecraft_actions::image::ImageInputs { source: &source, overlay: overlay.as_ref() };
        // The GPU path keeps to the ordinary limits, so a larger photo goes to the CPU.
        let result = match self.image_on_gpu(&request, inputs)? {
            Some(result) => result,
            None => {
                let mut executor = CpuExecutor::serial().with_work_check(self.work_check());
                request.execute(inputs, &mut executor, limits).map_err(|e| self.control_error(format!("{action} failed: {e}")))?
            }
        };
        match result {
            ImageResult::Image(out) => self.stage_scaled(&out, scale),
            // Duplicate's copies are the same image: encode once, refer to it as often as asked.
            ImageResult::Images(all) => match all.first() {
                Some(first) if all.iter().all(|r| r.width() == first.width() && r.height() == first.height() && r.pixels() == first.pixels()) => {
                    let one = self.stage_scaled(first, scale)?;
                    Ok(Value::List(vec![one; all.len()]))
                }
                _ => all.iter().map(|out| self.stage_scaled(out, scale)).collect::<Result<Vec<_>, _>>().map(Value::List),
            },
        }
    }
}

impl LocalActions {
    /// `request` on the GPU, when the desktop app turned it on and one is there (#1058); `None`
    /// runs it on the CPU. A result is charged the work it would take on the CPU, so a live round's
    /// budget counts it the same way; one that falls back is charged by the CPU as it goes.
    #[cfg(not(target_arch = "wasm32"))]
    fn image_on_gpu(&self, request: &ImageRequest, inputs: nodecraft_actions::image::ImageInputs<'_>) -> Result<Option<ImageResult>, String> {
        if !image_gpu::enabled() {
            return Ok(None);
        }
        // A request the CPU would refuse is left to it, which says why.
        let Ok(work) = request.prepare(inputs, ImageLimits::default()).and_then(|prepared| prepared.reference_work()) else { return Ok(None) };
        self.check_work()?;
        let Some(result) = image_gpu::execute(request, inputs, ImageLimits::default(), &|| self.check_work().is_err()) else { return Ok(None) };
        self.charge_work(work)?;
        Ok(Some(result))
    }

    #[cfg(target_arch = "wasm32")]
    fn image_on_gpu(&self, _: &ImageRequest, _: nodecraft_actions::image::ImageInputs<'_>) -> Result<Option<ImageResult>, String> {
        Ok(None)
    }
}

const REDUCE_FIRST: &str = "reduce it first";
const SMALLER_FIRST: &str = "make it smaller first";
const SMALLER_ELSEWHERE: &str = "use a smaller copy made in another app";

/// Why an action refuses an image of this size, and what to do about it.
fn too_large(width: u32, height: u32, limits: ImageLimits) -> String {
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    let has = pixels as f64 / 1_000_000.0;
    let most = ImageLimits::large().pixels;
    if pixels > most {
        // No card takes it, the one that would reduce it included.
        return format!("the input image has {has:.1} megapixels, and NodeCraft works on at most {}; {SMALLER_ELSEWHERE}", most / 1_000_000);
    }
    format!("the input image has {has:.1} megapixels, and this takes at most {}; {REDUCE_FIRST}", limits.pixels / 1_000_000)
}

/// Whether an action failed for `reason` because a photo is too large for it, which `image.reduce`
/// puts right.
pub fn is_too_large(reason: &str) -> bool {
    reason.contains(REDUCE_FIRST) || reason.contains(SMALLER_FIRST)
}

/// Whether an action failed for `reason` because a photo is too large for every card here.
pub fn is_too_large_to_reduce(reason: &str) -> bool {
    reason.contains(SMALLER_ELSEWHERE)
}

const CONVERT_FIRST: &str = "convert it for editing first";

/// Whether an action failed for `reason` because a video has to be converted before it can be
/// edited, which `video.convert` puts right.
pub fn needs_conversion(reason: &str) -> bool {
    reason.contains(CONVERT_FIRST)
}

/// Decoding and encoding limits matching what `actions` accept: their edge, and their pixel
/// count at four bytes each plus the decoder's working copy.
pub(crate) fn decode_limits(actions: ImageLimits) -> nodecraft_media::Limits {
    nodecraft_media::Limits {
        max_width: actions.edge,
        max_height: actions.edge,
        max_alloc: actions.pixels.saturating_mul(8),
        ..nodecraft_media::Limits::default()
    }
}

impl LocalActions {
    /// A brush mask over its image, or an image on an expanded canvas (#102).
    fn mask(&self, action: &str, params: &ParamValues, inputs: &[Value], step: &Step<'_>) -> Result<Value, String> {
        use nodecraft_actions::mask::{self, Margins, MaskOptions, Strokes};
        let source = self.encoded(inputs.first(), false, ImageLimits::default(), step)?;
        let _turn = self.turn(step)?;
        let (source, scale) = self.decode(source, None, ImageLimits::default())?;
        let out = if action == "image.expand" {
            let side = |name| {
                let margin = whole(params, name).and_then(|v| u32::try_from(v).map_err(|_| format!("the {name} margin is too large")))?;
                Ok::<_, String>(if scale < 1.0 { (f64::from(margin) * scale).round() as u32 } else { margin })
            };
            let margins = Margins { left: side("left")?, top: side("top")?, right: side("right")?, bottom: side("bottom")? };
            mask::expand_controlled(&source, margins, ImageLimits::default(), self.work_check().as_ref())
        } else {
            let Some(Value::Text(json)) = params.get(nodecraft_nodes::mask::SPEC_PARAM) else { return Err("the mask is missing".into()) };
            let strokes = Strokes::parse(json).map_err(|e| format!("the mask can't be read: {e}"))?;
            let options = MaskOptions { transparent: flag(params, "transparent")?, invert: flag(params, "invert")? };
            mask::render_controlled(&strokes, options, &source, ImageLimits::default(), self.work_check().as_ref())
        }
        .map_err(|e| self.control_error(format!("{action} failed: {e}")))?;
        self.stage_scaled(&out, scale)
    }
}

mod capture_state;
#[cfg(not(target_arch = "wasm32"))]
pub use capture_state::{CLOSE_WAIT as CAPTURE_CLOSE_WAIT, Shutdown as CaptureShutdown, shutdown as shutdown_captures};
pub(crate) mod control;
mod document;
#[cfg(not(target_arch = "wasm32"))]
pub mod image_gpu;
pub(crate) mod layers;
mod mesh;
mod mesh_capture;
mod mesh_turntable;
mod shader_state;
mod storage;
use storage::Step;
pub use storage::{STORAGE_BUSY, is_storage_busy};
pub(crate) mod timeline;
mod video;
#[cfg(not(target_arch = "wasm32"))]
mod video_batch;
mod video_convert;
mod video_frames;
mod video_look;
#[cfg(not(target_arch = "wasm32"))]
mod video_progress;
mod video_split;
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod video_staging;

impl LocalActions {
    fn shader(&self, params: &ParamValues, inputs: &[Value], step: &Step<'_>) -> Result<Value, String> {
        let Some(Value::Text(json)) = params.get(nodecraft_nodes::shader::SPEC_PARAM) else { return Err("the shader is missing".into()) };
        let stored: nodecraft_nodes::shader::StoredShader = serde_json::from_str(json).map_err(|_| "the shader can't be read".to_owned())?;
        let valid = nodecraft_gpu::shader::validate(&crate::shader_cmds::spec(&stored)).map_err(|e| format!("the shader isn't valid: {e}"))?;
        let values: Vec<f32> = stored
            .params
            .iter()
            .map(|p| match params.get(&p.name) {
                Some(Value::Number(n)) => n.get() as f32,
                _ => p.default as f32,
            })
            .collect();
        let source = self.encoded(inputs.first(), false, ImageLimits::default(), step)?;
        let _turn = self.turn(step)?;
        let (source, scale) = self.decode(source, None, ImageLimits::default())?;
        shader_state::with(|gpu| {
            if gpu.as_ref().is_none_or(nodecraft_gpu::shader::ShaderRunner::is_lost) {
                *gpu = Some(nodecraft_gpu::shader::ShaderRunner::request().map_err(|_| "custom shaders need a GPU, and none is available".to_owned())?);
            }
            let runner = gpu.as_mut().ok_or("custom shaders need a GPU, and none is available")?;
            let pixels = match runner.run(&valid, &values, source.width(), source.height(), source.pixels()) {
                Ok(pixels) => pixels,
                Err(error) => {
                    // A runner that failed may be unusable: the next run starts on a fresh one.
                    if runner.is_lost() {
                        *gpu = None;
                    }
                    return Err(match error {
                        nodecraft_gpu::image::GpuImageError::Unsupported => "this GPU can't compile the shader; simplify it".to_owned(),
                        nodecraft_gpu::image::GpuImageError::Busy => {
                            format!("the shader took longer than {} seconds on the GPU", nodecraft_gpu::shader::TIMEOUT.as_secs())
                        }
                        nodecraft_gpu::image::GpuImageError::Resource => "the image is too large for the GPU".to_owned(),
                        _ => "the GPU failed while running the shader".to_owned(),
                    });
                }
            };
            let out =
                Raster::new(source.width(), source.height(), pixels, ImageLimits::default()).map_err(|e| format!("the shader's result can't be used: {e}"))?;
            self.stage_scaled(&out, scale)
        })
    }
}

impl ActionExecutor for LocalActions {
    /// Everything but text, which reads no file, and Duplicate, which only refers to its video:
    /// a step may have to wait for its files, and the runtime's few threads poll every other job.
    fn long_running(&self, action: &str) -> bool {
        !action.starts_with("text.") && action != nodecraft_nodes::video_look::DUPLICATE
    }

    fn execute_cancellable(&self, action: &str, params: &ParamValues, inputs: &[Value], cancelled: &dyn Fn() -> bool) -> Result<Value, String> {
        self.execute_watched(action, params, inputs, Watch::quiet(cancelled))
    }

    fn execute(&self, action: &str, params: &ParamValues, inputs: &[Value]) -> Result<Value, String> {
        self.execute_watched(action, params, inputs, Watch::quiet(&|| false))
    }

    fn execute_watched(&self, action: &str, params: &ParamValues, inputs: &[Value], watch: Watch<'_>) -> Result<Value, String> {
        let step = &Step::new(watch);
        self.check_step(step)?;
        if action == nodecraft_nodes::mesh::TURNTABLE {
            return self.turntable(params, inputs, step);
        }
        if action == nodecraft_nodes::mesh::PHOTO || action == nodecraft_nodes::mesh::VIEWS {
            return self.capture_mesh(action, params, inputs, step);
        }
        if action == nodecraft_nodes::timeline::ID {
            return self.timeline(params, inputs, step);
        }
        if nodecraft_nodes::video_edit::IDS.contains(&action) {
            return self.video_edit(action, params, inputs, step);
        }
        if nodecraft_nodes::video_frames::IDS.contains(&action) {
            return self.video_frames(action, params, inputs, step);
        }
        if nodecraft_nodes::video_look::IDS.contains(&action) || action == nodecraft_nodes::video_look::DUPLICATE {
            return self.video_look(action, params, inputs, step);
        }
        if nodecraft_nodes::video_split::IDS.contains(&action) {
            return self.video_split(action, params, inputs, step);
        }
        if action == nodecraft_nodes::video_convert::ID {
            return self.video_convert(params, inputs, step);
        }
        if action == nodecraft_nodes::shader::ID {
            return self.shader(params, inputs, step);
        }
        if action == nodecraft_nodes::mask::ID || action == "image.expand" {
            return self.mask(action, params, inputs, step);
        }
        if action == nodecraft_nodes::mesh::CONVERT {
            return self.convert_mesh(params, inputs, step);
        }
        if action == nodecraft_nodes::document::PAGES {
            return self.document_pages(params, inputs, step);
        }
        if action == nodecraft_nodes::document::TEXT {
            return self.document_text(params, inputs, step);
        }
        if action == nodecraft_nodes::layers::ID {
            return self.layers(params, inputs, step);
        }
        if action.starts_with("image.") {
            return self.image(action, params, inputs, step);
        }
        // A Replace node with nothing to find yet passes its text through.
        if action == "text.replace" && params.get("find").is_some_and(|f| *f == Value::Text(String::new())) {
            return texts(inputs)?.into_iter().next().map(Value::Text).ok_or_else(|| "connect a text input first".to_owned());
        }
        let request = text_request(action, params, inputs)?;
        match request.execute(text::Limits::default()).map_err(|e| format!("{action} failed: {e}"))? {
            TextResult::Text(t) => Ok(Value::Text(t)),
            TextResult::Parts(parts) => Ok(Value::List(parts.into_iter().map(Value::Text).collect())),
        }
    }
}

#[cfg(test)]
mod tests;
