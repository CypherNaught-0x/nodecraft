//! Bounded fal queue adapter for explicitly selected live model aliases.
//! No remote deduplication guarantee; accepted handles resume, ambiguous creates never replay.
#[cfg(test)]
mod alibaba_tests;
#[cfg(test)]
mod grok_tests;
#[cfg(test)]
mod heygen_tests;
#[cfg(test)]
mod hunyuan_tests;
#[cfg(test)]
mod ideogram_tests;
mod json;
mod limits;
#[cfg(test)]
mod ltx_tests;
#[cfg(test)]
mod luma_tests;
mod media;
#[cfg(test)]
mod minimax_tests;
#[cfg(all(test, feature = "http", not(target_arch = "wasm32")))]
mod native_tests;
#[cfg(test)]
mod pika_tests;
#[cfg(test)]
mod recraft_tests;
mod request;
mod response;
#[cfg(test)]
mod rodin_tests;
#[cfg(test)]
mod style_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod topaz_tests;
use crate::secrets::Secret;
use crate::{
    BoxFuture, Completed, ErrorKind, Http, HttpMethod, HttpRequest, HttpResponse, JobHandle, JobProgress, Output, Provider, ProviderError, ProviderJob,
    Submission,
};
pub use limits::Limits;
use limits::reserve;
use nodecraft_types::BillableUnits;
use std::sync::Arc;
/// xAI Grok Imagine through fal’s saved queue (#31).
pub const GROK_IMAGE: &str = "xai/grok-imagine-image/v2.0/text-to-image";
pub const GROK_EDIT: &str = "xai/grok-imagine-image/v2.0/edit";
pub const GROK_VIDEO: &str = "xai/grok-imagine-video/v1.5/text-to-video";
pub const GROK_I2V: &str = "xai/grok-imagine-video/v1.5/image-to-video";
/// Alibaba Qwen-Image 3 and Wan 3.0 through fal (#32).
pub const QWEN_IMAGE: &str = "alibaba/qwen-image-3/text-to-image";
pub const QWEN_EDIT: &str = "alibaba/qwen-image-3/edit";
pub const WAN3_VIDEO: &str = "alibaba/wan-3.0/text-to-video";
pub const WAN3_I2V: &str = "alibaba/wan-3.0/image-to-video";
/// Hyper3D Rodin V2.5 through fal (#41).
pub const RODIN_TEXT: &str = "fal-ai/hyper3d/rodin/v2.5/text-to-3d";
pub const RODIN_IMAGES: &str = "fal-ai/hyper3d/rodin/v2.5";
pub const RODIN_FAST_TEXT: &str = "fal-ai/hyper3d/rodin/v2.5/text-to-3d/fast";
pub const RODIN_FAST_IMAGES: &str = "fal-ai/hyper3d/rodin/v2.5/fast";
/// Hunyuan3D V3 through the same fal queue (#42).
pub const HUNYUAN_TEXT: &str = "fal-ai/hunyuan3d-v3/text-to-3d";
pub const HUNYUAN_IMAGE: &str = "fal-ai/hunyuan3d-v3/image-to-3d";
pub const HUNYUAN_SKETCH: &str = "fal-ai/hunyuan3d-v3/sketch-to-3d";
pub const FLUX: &str = "fal-ai/flux/schnell";
/// Luma Ray 3.2 and Photon through fal's existing queue (#26).
pub const LUMA_RAY: &str = "luma/agent/ray/v3.2/text-to-video";
pub const LUMA_RAY_I2V: &str = "luma/agent/ray/v3.2/image-to-video";
pub const LUMA_PHOTON: &str = "fal-ai/luma-photon";
/// Ideogram V3 text-to-image, one Balanced image through fal's queue (#34).
pub const IDEOGRAM: &str = "fal-ai/ideogram/v3";
/// MiniMax video, speech and music through fal (#27).
pub const MINIMAX_VIDEO: &str = "minimax/h3/text-to-video";
pub const MINIMAX_I2V: &str = "minimax/h3/image-to-video";
pub const MINIMAX_SPEECH: &str = "fal-ai/minimax/speech-2.8-hd";
pub const MINIMAX_MUSIC: &str = "minimax/music-3";
/// Current Pika2.5 image-to-video through fal (#29).
pub const PIKA_I2V: &str = "fal-ai/pika/v2.5/image-to-video";
/// Current Pika 2.5 keyframes (Pikaframes) through fal (#1061): 2 to 5 frames, a transition
/// between each pair.
pub const PIKA_FRAMES: &str = "fal-ai/pika/v2.5/pikaframes";
/// HeyGen supplied-audio Photo Avatar4 and video lip sync through fal (#43).
pub const HEYGEN_AVATAR: &str = "fal-ai/heygen/avatar4/image-to-video";
pub const HEYGEN_SPEED: &str = "fal-ai/heygen/v3/lipsync/speed";
pub const HEYGEN_PRECISION: &str = "fal-ai/heygen/v3/lipsync/precision";
/// Topaz Precision Standard V2 image enhancement through fal (#37).
pub const TOPAZ_IMAGE: &str = "topaz/upscale/image/precision";
/// Recraft V4.1 raster and original SVG through fal (#35).
pub const RECRAFT_IMAGE: &str = "fal-ai/recraft/v4.1/text-to-image";
pub const RECRAFT_VECTOR: &str = "fal-ai/recraft/v4.1/text-to-vector";
/// LTX 2.3 Pro through fal's saved queue (#30).
pub const LTX: &str = "fal-ai/ltx-2.3/text-to-video";
pub const LTX_I2V: &str = "fal-ai/ltx-2.3/image-to-video";
pub const WAN: &str = "fal-ai/wan/v2.2-a14b/text-to-video";
/// Wan 2.2 from a first frame, with an optional last frame (#607).
pub const WAN_I2V: &str = "fal-ai/wan/v2.2-a14b/image-to-video";
/// Wan 2.2 from a portrait and speech (#607).
pub const WAN_S2V: &str = "fal-ai/wan/v2.2-14b/speech-to-video";
pub const KOKORO: &str = "fal-ai/kokoro/american-english";
pub const TRELLIS: &str = "fal-ai/trellis-2";
pub const ESRGAN: &str = "fal-ai/esrgan";
/// Bria RMBG 2.0, image-only background removal (#749).
pub const BRIA_REMOVE: &str = "fal-ai/bria/background/remove";
/// FLUX.1 [dev] LoRA training from a few images (#167); its result is a style descriptor.
pub const FLUX_LORA_TRAINER: &str = "fal-ai/flux-lora-fast-training";
/// FLUX.1 [dev] with a trained style (#167).
pub const FLUX_LORA: &str = "fal-ai/flux-lora";
/// The base-model family both train for and take, as their catalog entries name it.
pub const STYLE_FAMILY: &str = "flux-1";
const ORIGIN: &str = "https://queue.fal.run";
fn invalid(s: &'static str) -> ProviderError {
    ProviderError::new(ErrorKind::UnsupportedInput, s)
}
fn malformed(s: &'static str) -> ProviderError {
    ProviderError::new(ErrorKind::Malformed, s)
}
fn transport(e: ProviderError) -> ProviderError {
    ProviderError {
        kind: e.kind,
        message: "fal transport failed; prior processing or billing may be uncertain".into(),
        retry_after_ms: e.retry_after_ms.filter(|n| *n <= 3_600_000),
    }
}
fn response_bounds(r: &HttpResponse, cap: usize) -> Result<(), ProviderError> {
    if r.body.len() > cap {
        return Err(malformed("fal response exceeds admitted body limit"));
    }
    if r.headers.len() > 128 {
        return Err(malformed("fal HTTP metadata exceeds limit"));
    }
    let mut content_length = None;
    let mut header_bytes = 0usize;
    for (name, value) in &r.headers {
        header_bytes = header_bytes
            .checked_add(name.len())
            .and_then(|n| n.checked_add(value.len()))
            .filter(|n| *n <= 256 * 1024)
            .ok_or_else(|| malformed("fal HTTP metadata exceeds limit"))?;
        if name.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() || value.len() > 20 || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(malformed("fal invalid Content-Length"));
            }
            content_length = Some(value.parse::<usize>().map_err(|_| malformed("fal Content-Length overflow"))?);
        }
    }
    if content_length.is_some_and(|n| n != r.body.len()) {
        return Err(malformed("fal Content-Length disagrees with received bytes"));
    }
    Ok(())
}
fn status(r: &HttpResponse, cap: usize) -> Result<(), ProviderError> {
    response_bounds(r, cap)?;
    if r.is_success() {
        return Ok(());
    }
    let kind = crate::ProviderError::from_status(r.status, b"").kind;
    let mut error = ProviderError::new(kind, format!("the fal request failed (HTTP {}); it may have been billed", r.status));
    error.retry_after_ms = retry_after(r);
    Err(error)
}
/// The wait fal asked for, in milliseconds, when it is a plain number of seconds up to an hour.
fn retry_after(r: &HttpResponse) -> Option<u64> {
    r.header("retry-after")
        .filter(|value| value.len() <= 16)
        .and_then(|value| value.trim().parse::<u64>().ok())
        .and_then(|seconds| seconds.checked_mul(1000))
        .filter(|millis| *millis <= 3_600_000)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Model {
    MiniMaxText,
    MiniMaxFrames,
    MiniMaxSpeech,
    MiniMaxMusic,
    RecraftImage,
    RecraftVector,
    RodinText,
    RodinImages,
    RodinFastText,
    RodinFastImages,
    QwenImage,
    QwenEdit,
    Wan3Text,
    Wan3Frames,
    HunyuanText,
    HunyuanImage,
    HunyuanSketch,
    GrokImage,
    GrokEdit,
    GrokText,
    GrokFrames,
    LtxText,
    LtxFrames,
    RayText,
    RayFrames,
    Photon,
    Ideogram,
    Topaz,
    Pika,
    PikaFrames,
    HeygenAvatar,
    HeygenSpeed,
    HeygenPrecision,
    Image,
    Video,
    /// Image to video: a first frame and an optional last frame.
    Frames,
    /// Speech to video: a portrait and a speech track.
    Speech,
    Audio,
    Mesh,
    Upscale,
    RemoveBackground,
    /// Trains a style from images; the weights stay with fal.
    Train,
    /// Text to image with a style fal trained.
    Styled,
}
impl Model {
    fn read(s: &str) -> Result<Self, ProviderError> {
        match s {
            MINIMAX_VIDEO => Ok(Self::MiniMaxText),
            MINIMAX_I2V => Ok(Self::MiniMaxFrames),
            MINIMAX_SPEECH => Ok(Self::MiniMaxSpeech),
            MINIMAX_MUSIC => Ok(Self::MiniMaxMusic),
            RECRAFT_IMAGE => Ok(Self::RecraftImage),
            RECRAFT_VECTOR => Ok(Self::RecraftVector),
            RODIN_TEXT => Ok(Self::RodinText),
            RODIN_IMAGES => Ok(Self::RodinImages),
            RODIN_FAST_TEXT => Ok(Self::RodinFastText),
            RODIN_FAST_IMAGES => Ok(Self::RodinFastImages),
            QWEN_IMAGE => Ok(Self::QwenImage),
            QWEN_EDIT => Ok(Self::QwenEdit),
            WAN3_VIDEO => Ok(Self::Wan3Text),
            WAN3_I2V => Ok(Self::Wan3Frames),
            HUNYUAN_TEXT => Ok(Self::HunyuanText),
            HUNYUAN_IMAGE => Ok(Self::HunyuanImage),
            HUNYUAN_SKETCH => Ok(Self::HunyuanSketch),
            GROK_IMAGE => Ok(Self::GrokImage),
            GROK_EDIT => Ok(Self::GrokEdit),
            GROK_VIDEO => Ok(Self::GrokText),
            GROK_I2V => Ok(Self::GrokFrames),
            LTX => Ok(Self::LtxText),
            LTX_I2V => Ok(Self::LtxFrames),
            LUMA_RAY => Ok(Self::RayText),
            LUMA_RAY_I2V => Ok(Self::RayFrames),
            LUMA_PHOTON => Ok(Self::Photon),
            IDEOGRAM => Ok(Self::Ideogram),
            TOPAZ_IMAGE => Ok(Self::Topaz),
            PIKA_I2V => Ok(Self::Pika),
            PIKA_FRAMES => Ok(Self::PikaFrames),
            HEYGEN_AVATAR => Ok(Self::HeygenAvatar),
            HEYGEN_SPEED => Ok(Self::HeygenSpeed),
            HEYGEN_PRECISION => Ok(Self::HeygenPrecision),
            FLUX => Ok(Self::Image),
            WAN => Ok(Self::Video),
            WAN_I2V => Ok(Self::Frames),
            WAN_S2V => Ok(Self::Speech),
            KOKORO => Ok(Self::Audio),
            TRELLIS => Ok(Self::Mesh),
            ESRGAN => Ok(Self::Upscale),
            BRIA_REMOVE => Ok(Self::RemoveBackground),
            FLUX_LORA_TRAINER => Ok(Self::Train),
            FLUX_LORA => Ok(Self::Styled),
            _ => Err(invalid("choose a supported fal model")),
        }
    }
    fn wire(self) -> &'static str {
        match self {
            Self::MiniMaxText => MINIMAX_VIDEO,
            Self::MiniMaxFrames => MINIMAX_I2V,
            Self::MiniMaxSpeech => MINIMAX_SPEECH,
            Self::MiniMaxMusic => MINIMAX_MUSIC,
            Self::RecraftImage => RECRAFT_IMAGE,
            Self::RecraftVector => RECRAFT_VECTOR,
            Self::RodinText => RODIN_TEXT,
            Self::RodinImages => RODIN_IMAGES,
            Self::RodinFastText => RODIN_FAST_TEXT,
            Self::RodinFastImages => RODIN_FAST_IMAGES,
            Self::QwenImage => QWEN_IMAGE,
            Self::QwenEdit => QWEN_EDIT,
            Self::Wan3Text => WAN3_VIDEO,
            Self::Wan3Frames => WAN3_I2V,
            Self::HunyuanText => HUNYUAN_TEXT,
            Self::HunyuanImage => HUNYUAN_IMAGE,
            Self::HunyuanSketch => HUNYUAN_SKETCH,
            Self::GrokImage => GROK_IMAGE,
            Self::GrokEdit => GROK_EDIT,
            Self::GrokText => GROK_VIDEO,
            Self::GrokFrames => GROK_I2V,
            Self::LtxText => LTX,
            Self::LtxFrames => LTX_I2V,
            Self::RayText => LUMA_RAY,
            Self::RayFrames => LUMA_RAY_I2V,
            Self::Photon => LUMA_PHOTON,
            Self::Ideogram => IDEOGRAM,
            Self::Topaz => TOPAZ_IMAGE,
            Self::Pika => PIKA_I2V,
            Self::PikaFrames => PIKA_FRAMES,
            Self::HeygenAvatar => HEYGEN_AVATAR,
            Self::HeygenSpeed => HEYGEN_SPEED,
            Self::HeygenPrecision => HEYGEN_PRECISION,
            Self::Image => FLUX,
            Self::Video => WAN,
            Self::Frames => WAN_I2V,
            Self::Speech => WAN_S2V,
            Self::Audio => KOKORO,
            Self::Mesh => TRELLIS,
            Self::Upscale => ESRGAN,
            Self::RemoveBackground => BRIA_REMOVE,
            Self::Train => FLUX_LORA_TRAINER,
            Self::Styled => FLUX_LORA,
        }
    }
    /// Whether the model makes one MP4 clip.
    fn video(self) -> bool {
        matches!(
            self,
            Self::HeygenAvatar
                | Self::HeygenSpeed
                | Self::HeygenPrecision
                | Self::MiniMaxText
                | Self::MiniMaxFrames
                | Self::Pika
                | Self::PikaFrames
                | Self::Wan3Text
                | Self::Wan3Frames
                | Self::GrokText
                | Self::GrokFrames
                | Self::Video
                | Self::Frames
                | Self::Speech
                | Self::RayText
                | Self::RayFrames
                | Self::LtxText
                | Self::LtxFrames
        )
    }
    /// Pika's models, which share its delivery bucket and result policy.
    fn pika(self) -> bool {
        matches!(self, Self::Pika | Self::PikaFrames)
    }
    fn heygen(self) -> bool {
        matches!(self, Self::HeygenAvatar | Self::HeygenSpeed | Self::HeygenPrecision)
    }
    fn minimax(self) -> bool {
        matches!(self, Self::MiniMaxText | Self::MiniMaxFrames | Self::MiniMaxSpeech | Self::MiniMaxMusic)
    }
    fn rodin(self) -> bool {
        matches!(self, Self::RodinText | Self::RodinImages | Self::RodinFastText | Self::RodinFastImages)
    }
    fn alibaba(self) -> bool {
        matches!(self, Self::QwenImage | Self::QwenEdit | Self::Wan3Text | Self::Wan3Frames)
    }
    fn grok(self) -> bool {
        matches!(self, Self::GrokImage | Self::GrokEdit | Self::GrokText | Self::GrokFrames)
    }
    fn hunyuan(self) -> bool {
        matches!(self, Self::HunyuanText | Self::HunyuanImage | Self::HunyuanSketch)
    }
    fn recraft(self) -> bool {
        matches!(self, Self::RecraftImage | Self::RecraftVector)
    }
    fn root(self) -> &'static str {
        match self {
            Self::MiniMaxText | Self::MiniMaxFrames => "minimax/h3",
            Self::MiniMaxSpeech => "fal-ai/minimax",
            Self::MiniMaxMusic => "minimax/music-3",
            Self::RecraftImage | Self::RecraftVector => "fal-ai/recraft",
            Self::RodinText | Self::RodinImages | Self::RodinFastText | Self::RodinFastImages => "fal-ai/hyper3d",
            Self::QwenImage | Self::QwenEdit => "alibaba/qwen-image-3",
            Self::Wan3Text | Self::Wan3Frames => "alibaba/wan-3.0",
            Self::HunyuanText | Self::HunyuanImage | Self::HunyuanSketch => "fal-ai/hunyuan3d-v3",
            Self::GrokImage | Self::GrokEdit => "xai/grok-imagine-image",
            Self::GrokText | Self::GrokFrames => "xai/grok-imagine-video",
            Self::LtxText | Self::LtxFrames => "fal-ai/ltx-2.3",
            Self::RayText | Self::RayFrames => "luma/agent",
            Self::Photon => LUMA_PHOTON,
            Self::Ideogram => "fal-ai/ideogram",
            Self::Topaz => "topaz/upscale",
            Self::Pika | Self::PikaFrames => "fal-ai/pika",
            Self::HeygenAvatar | Self::HeygenSpeed | Self::HeygenPrecision => "fal-ai/heygen",
            Self::Image => "fal-ai/flux",
            Self::Video | Self::Frames | Self::Speech => "fal-ai/wan",
            Self::Audio => "fal-ai/kokoro",
            Self::Mesh => TRELLIS,
            Self::Upscale => ESRGAN,
            Self::RemoveBackground => "fal-ai/bria",
            Self::Train => FLUX_LORA_TRAINER,
            Self::Styled => FLUX_LORA,
        }
    }
    /// Whether fal lists this model's images under `images`.
    fn images(self) -> bool {
        matches!(
            self,
            Self::RecraftImage
                | Self::RecraftVector
                | Self::QwenImage
                | Self::QwenEdit
                | Self::GrokImage
                | Self::GrokEdit
                | Self::Image
                | Self::Styled
                | Self::Photon
                | Self::Ideogram
        )
    }
}
#[derive(Clone, Copy)]
struct Record {
    model: Model,
    requested: u8,
    width: u32,
    height: u32,
    /// New MiniMax requests retain their admitted time bound across restart. Legacy handles omit it.
    duration_ms: u32,
}
struct Routes<'a> {
    status: std::borrow::Cow<'a, str>,
    result: std::borrow::Cow<'a, str>,
    cancel: std::borrow::Cow<'a, str>,
}
fn id(s: &str, key: &Secret) -> Result<(), ProviderError> {
    if s.is_empty() || s.len() > 128 || !s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) || s.contains(key.expose()) {
        return Err(malformed("fal request identity refused or redacted"));
    }
    Ok(())
}
fn routes(model: Model, id: &str, r: &Routes<'_>, key: &Secret) -> Result<(), ProviderError> {
    // Raw string equality with literal origins rejects :443, percent aliases, dot segments,
    // backslashes, credentials, queries and URL normalization BEFORE any URL parser can erase them.
    for value in [&r.status, &r.result, &r.cancel] {
        if value.len() > 4096 || value.contains(key.expose()) {
            return Err(malformed("fal route refused or redacted"));
        }
    }
    let root = format!("{ORIGIN}/{}/requests/{id}", model.root());
    let short = r.status == format!("{root}/status") && r.result == root && r.cancel == format!("{root}/cancel");
    let full = if model == Model::Image {
        let root = format!("{ORIGIN}/{FLUX}/requests/{id}");
        r.status == format!("{root}/status") && (r.result == root || r.result == format!("{root}/response")) && r.cancel == format!("{root}/cancel")
    } else {
        false
    };
    if !short && !full {
        return Err(malformed("fal receipt routes do not match the selected model and request"));
    }
    Ok(())
}
impl Record {
    /// A training's handle also keeps its trigger word, which fal's result doesn't repeat but its
    /// style descriptor needs.
    fn handle(self, id: &str, r: &Routes<'_>, trigger: &str) -> JobHandle {
        let mut data = serde_json::json!({"v":1,"model":self.model.wire(),"requested":self.requested,"width":self.width,"height":self.height,"status_url":r.status,"response_url":r.result,"cancel_url":r.cancel});
        if self.model.minimax()
            && let Some(o) = data.as_object_mut()
        {
            o.insert("duration_ms".into(), self.duration_ms.into());
        }
        if self.model == Model::Train
            && let Some(o) = data.as_object_mut()
        {
            o.insert("trigger".into(), trigger.into());
        }
        JobHandle { remote_id: id.into(), data }
    }
    fn read<'a>(h: &'a JobHandle, key: &Secret) -> Result<(Self, Routes<'a>, &'a str), ProviderError> {
        id(&h.remote_id, key)?;
        let train = h.data.get("model").and_then(|v| v.as_str()) == Some(FLUX_LORA_TRAINER);
        let minimax = h.data.get("model").and_then(|v| v.as_str()).and_then(|m| Model::read(m).ok()).is_some_and(Model::minimax);
        let o = h.data.as_object().filter(|o| o.len() == 8 + usize::from(train) + usize::from(minimax)).ok_or_else(|| invalid("fal invalid handle record"))?;
        let text = |k: &str| o.get(k).and_then(|v| v.as_str()).ok_or_else(|| invalid("fal invalid handle field"));
        if o.get("v").and_then(|v| v.as_u64()) != Some(1) {
            return Err(invalid("fal unsupported handle version"));
        }
        let model = Model::read(text("model")?)?;
        let num = |k: &str| o.get(k).and_then(|v| v.as_u64()).and_then(|n| u32::try_from(n).ok()).ok_or_else(|| invalid("fal invalid handle dimensions/count"));
        let record = Self {
            model,
            requested: u8::try_from(num("requested")?).map_err(|_| invalid("fal invalid handle count"))?,
            width: num("width")?,
            height: num("height")?,
            duration_ms: if minimax { num("duration_ms")? } else { 0 },
        };
        if !(1..=if matches!(model, Model::GrokImage | Model::GrokEdit) {
            10
        } else if matches!(model, Model::QwenImage | Model::QwenEdit) {
            6
        } else if matches!(model, Model::Image | Model::Styled) {
            4
        } else {
            1
        })
            .contains(&record.requested)
            || (model == Model::Upscale
                && (record.width == 0
                    || record.height == 0
                    || record.width > 2048
                    || record.height > 2048
                    || !record.width.is_multiple_of(2)
                    || !record.height.is_multiple_of(2)))
            || (model == Model::RemoveBackground && (record.width == 0 || record.height == 0 || record.width > 1024 || record.height > 1024))
            || (model == Model::Topaz && (record.width == 0 || record.height == 0 || record.width > 4096 || record.height > 4096))
            || (!matches!(model, Model::Upscale | Model::RemoveBackground | Model::Topaz) && (record.width != 0 || record.height != 0))
        {
            return Err(invalid("fal handle output contract refused"));
        }
        if model.minimax() && !request::minimax::valid_duration(model, record.duration_ms) {
            return Err(invalid("MiniMax saved duration contract refused"));
        }
        let r = Routes { status: text("status_url")?.into(), result: text("response_url")?.into(), cancel: text("cancel_url")?.into() };
        routes(model, &h.remote_id, &r, key)?;
        let trigger = if train { text("trigger")? } else { "" };
        if !request::trigger_word(trigger) {
            return Err(invalid("fal invalid handle trigger"));
        }
        Ok((record, r, trigger))
    }
}
#[derive(Debug, PartialEq, Eq)]
enum CancelDisposition {
    CancelledQueued,
    Requested,
    AlreadyCompleted,
    NotFound,
}
impl CancelDisposition {
    fn label(&self) -> &'static str {
        match self {
            Self::CancelledQueued => "cancelled_queued",
            Self::Requested => "cancellation_requested",
            Self::AlreadyCompleted => "already_completed",
            Self::NotFound => "not_found",
        }
    }
}
/// Host-injected credential and trusted bounded HTTP implementation; constructor performs no I/O.
pub struct Fal {
    key: Secret,
    http: Arc<dyn Http>,
    limits: Limits,
}
impl Fal {
    pub fn new(key: Secret, http: Arc<dyn Http>) -> Self {
        Self { key, http, limits: Limits::default() }
    }
    pub fn with_limits(key: Secret, http: Arc<dyn Http>, limits: Limits) -> Result<Self, ProviderError> {
        Ok(Self { key, http, limits: limits.validate()? })
    }
    fn auth(&self, r: HttpRequest) -> HttpRequest {
        r.secret_header("Authorization", format!("Key {}", self.key.expose()))
    }
    /// [`status`] with fal's own reason, when its error body gives one. `create` is whether the
    /// reply answers the paid request.
    fn check(&self, r: &HttpResponse, create: bool) -> Result<(), ProviderError> {
        let Err(mut error) = status(r, self.limits.response_bytes) else { return Ok(()) };
        if r.is_success() || r.body.len() > self.limits.response_bytes {
            return Err(error);
        }
        if let Some(reason) = response::reason(r, &self.key) {
            error.kind = reason.kind.unwrap_or(error.kind);
            error.message = crate::reason::because(&format!("fal refused the request (HTTP {})", r.status), &reason.text);
        }
        if !(create && response::refused_create(r)) && !error.message.ends_with("billed") {
            error.message.push_str("; it may have been billed");
        }
        Err(error)
    }
    async fn cancel_route(&self, url: &str) -> Result<CancelDisposition, ProviderError> {
        let r = self
            .http
            .send_no_redirect(
                self.auth(HttpRequest { method: HttpMethod::Put, ..HttpRequest::get(url).max_response_bytes(self.limits.response_bytes).timeout_ms(15_000) }),
            )
            .await
            .map_err(transport)?;
        response_bounds(&r, self.limits.response_bytes)?;
        if !matches!(r.status, 200 | 202 | 400 | 404) {
            status(&r, self.limits.response_bytes)?;
            return Err(malformed("fal unexpected cancellation HTTP status"));
        }
        let body = json::parse(&r.body, self.limits)?;
        if body.get("error").is_some_and(|value| value.get() != "null") {
            return Err(malformed("fal contradictory cancellation response"));
        }
        match (r.status, body.text("status")?.as_ref()) {
            (200, "OK") => Ok(CancelDisposition::CancelledQueued),
            (202, "CANCELLATION_REQUESTED") => Ok(CancelDisposition::Requested),
            (400, "ALREADY_COMPLETED") => Ok(CancelDisposition::AlreadyCompleted),
            (404, "NOT_FOUND") => Ok(CancelDisposition::NotFound),
            _ => Err(malformed("fal cancellation status disagrees with HTTP response")),
        }
    }
    async fn create(&self, j: &ProviderJob, context: Option<&crate::SubmitContext>) -> Result<Submission, ProviderError> {
        let (record, body) = request::prepare(j, self.limits)?;
        let trigger = request::trigger(j)?;
        let request = self.auth(HttpRequest {
            method: HttpMethod::Post,
            body,
            ..HttpRequest::get(format!("{ORIGIN}/{}", record.model.wire()))
                .max_response_bytes(self.limits.response_bytes)
                .header("Content-Type", "application/json")
                .header("X-Fal-No-Retry", "1")
                .header("x-app-fal-disable-fallback", "true")
        });
        // All local preparation is complete. The transport constructor itself may have
        // effects, so uncertainty must precede invocation, not merely future polling.
        if let Some(context) = context {
            context.paid();
        }
        let r = self.http.send_no_redirect(request).await.map_err(transport)?;
        if response::refused_create(&r)
            && let Some(context) = context
        {
            context.refused();
        }
        self.check(&r, true)?;
        // A second bounded receipt pass can recover cleanup authority after a LOWER application
        // metadata cap fails. It still validates complete JSON and the same hard representation cap.
        let receipt = json::parse(&r.body, Limits { metadata_bytes: Limits::HARD.metadata_bytes, ..self.limits }).and_then(|o| {
            let i = o.text("request_id")?;
            id(&i, &self.key)?;
            // Identity-only authority permits cleanup on a local canonical route, never on
            // a response-provided URL that may be precisely what admission refused.
            Ok(i)
        });
        let admitted = json::parse(&r.body, self.limits).and_then(|o| {
            let s = o.optional_text("status")?;
            if s.as_deref().is_some_and(|s| !matches!(s, "IN_QUEUE" | "IN_PROGRESS" | "COMPLETED")) {
                return Err(malformed("fal unknown accepted status"));
            }
            if let Some(n) = o.optional_u64("queue_position")?
                && u32::try_from(n).is_err()
            {
                return Err(malformed("fal invalid queue position"));
            }
            let i = o.text("request_id")?;
            id(&i, &self.key)?;
            let urls = Routes { status: o.text("status_url")?, result: o.text("response_url")?, cancel: o.text("cancel_url")? };
            routes(record.model, &i, &urls, &self.key)?;
            Ok(urls)
        });
        match (receipt, admitted) {
            (Ok(i), Ok(urls)) => Ok(Submission::Queued(record.handle(&i, &urls, trigger))),
            (Ok(i), Err(mut e)) => {
                // fal took the request, and the cleanup below is another one this scope sends.
                if let Some(context) = context {
                    context.unknown();
                }
                let cancel = format!("{ORIGIN}/{}/requests/{i}/cancel", record.model.root());
                let outcome = match self.cancel_route(&cancel).await {
                    Ok(disposition) => disposition.label(),
                    Err(error) => match error.kind {
                        ErrorKind::Auth => "failed_auth",
                        ErrorKind::RateLimited | ErrorKind::Busy => "failed_busy",
                        ErrorKind::Network | ErrorKind::Timeout => "failed_transport",
                        ErrorKind::Malformed => "failed_response_validation",
                        _ => "failed_remote",
                    },
                };
                e.message.push_str(&format!("; accepted request {i}; cancel outcome {outcome}; billing remains uncertain"));
                Err(e)
            }
            (Err(e), _) => Err(e),
        }
    }
    async fn progress(&self, h: &JobHandle) -> Result<JobProgress, ProviderError> {
        let (record, urls, trigger) = Record::read(h, &self.key)?;
        let r = self
            .http
            .send_no_redirect(self.auth(HttpRequest::get(urls.status.as_ref()).max_response_bytes(self.limits.response_bytes)))
            .await
            .map_err(transport)?;
        self.check(&r, false)?;
        let o = json::parse(&r.body, self.limits)?;
        if o.optional_text("request_id")?.is_some_and(|s| s != h.remote_id) {
            return Err(malformed("fal status identity mismatch"));
        }
        if o.optional_text("response_url")?.is_some_and(|s| s != urls.result) {
            return Err(malformed("fal result route changed"));
        }
        match o.text("status")?.as_ref() {
            "IN_QUEUE" => Ok(JobProgress::Queued {
                position: o.optional_u64("queue_position")?.map(u32::try_from).transpose().map_err(|_| malformed("fal invalid queue position"))?,
            }),
            "IN_PROGRESS" => Ok(JobProgress::Running { fraction: None, message: None, partial: None }),
            "COMPLETED" => {
                let error = o.optional_text("error")?;
                let kind = o.optional_text("error_type")?;
                if error.as_ref().is_some_and(|s| !s.is_empty()) || kind.as_ref().is_some_and(|s| !s.is_empty()) {
                    return Ok(JobProgress::Failed(response::failed(error.as_deref().unwrap_or_default(), kind.as_deref().unwrap_or_default(), &self.key)));
                }
                drop(o);
                drop(r);
                match self.download(record, &urls.result, trigger).await {
                    // The content filter's verdict is the job's end, not a poll worth repeating.
                    Err(error) if error.kind == ErrorKind::BlockedContent => Ok(JobProgress::Failed(error)),
                    result => result.map(JobProgress::Done),
                }
            }
            _ => Err(malformed("fal unknown queue status")),
        }
    }
    async fn download(&self, record: Record, url: &str, trigger: &str) -> Result<Completed, ProviderError> {
        // Derive from the admitted handle too, so resuming a paid Ray task has the same cap.
        let limits = self.limits.for_model(record.model);
        let r = self.http.send_no_redirect(self.auth(HttpRequest::get(url).max_response_bytes(self.limits.response_bytes))).await.map_err(transport)?;
        self.check(&r, false)?;
        let files = response::outputs(&r.body, record, limits, &self.key)?;
        let billable_units = response::billable_units(&r);
        drop(r);
        if record.model == Model::Train {
            // The weights stay with fal: the result is the descriptor naming them, never the file.
            let weights = files.into_iter().next().ok_or_else(|| malformed("fal trained weights missing"))?;
            let style = nodecraft_media::style::Style {
                provider: "fal".into(),
                trainer: FLUX_LORA_TRAINER.into(),
                family: STYLE_FAMILY.into(),
                trigger: trigger.into(),
                weights: weights.url,
            };
            let bytes = nodecraft_media::style::encode(&style).map_err(|_| malformed("fal trained weights link refused"))?;
            let mut done = Completed::new(vec![Output::Bytes { mime: nodecraft_media::style::MIME.into(), bytes: Arc::from(bytes) }]);
            done.usage.billable_units = billable_units;
            return Ok(done);
        }
        let mut outputs = Vec::new();
        reserve(&mut outputs, files.len())?;
        let mut remaining = limits.total_output_bytes;
        let mut pixels = 0u64;
        for f in files {
            let cap = remaining.min(limits.output_bytes);
            if cap == 0 {
                return Err(malformed("fal aggregate output capacity exhausted"));
            }
            let reply = self.http.send_no_redirect(HttpRequest::get(&f.url).max_response_bytes(cap)).await.map_err(transport)?;
            if reply.body.len() > cap {
                return Err(malformed("fal output exceeds remaining byte capacity"));
            }
            // Always retryable: the request is billed and its result can be read again with fresh
            // links, so one failed fetch never gives it up.
            if !reply.is_success() {
                response_bounds(&reply, limits.output_bytes)?;
                let mut error =
                    ProviderError::new(ErrorKind::Server, format!("the fal result download failed (HTTP {}); the request was billed", reply.status));
                error.retry_after_ms = retry_after(&reply);
                return Err(error);
            }
            status(&reply, limits.output_bytes)?;
            if reply.body.is_empty() || f.size.is_some_and(|n| usize::try_from(n).ok() != Some(reply.body.len())) {
                return Err(malformed("fal output size disagrees with body"));
            }
            // SVG admission and declared geometry share one complete probe. Its preview
            // capability does not decide whether a safe paid original is retained.
            let vector = (record.model == Model::RecraftVector).then(|| media::vector(&reply.body, limits, &mut pixels)).transpose()?;
            let timed = record.model.minimax().then(|| media::minimax::validate(&reply.body, record, limits)).transpose()?;
            if let Some(proof) = timed.as_ref()
                && (f.duration_ms.is_some_and(|declared| declared.abs_diff(proof.duration_ms) > 1000)
                    || f.width.is_some_and(|w| proof.width != Some(w))
                    || f.height.is_some_and(|h| proof.height != Some(h)))
            {
                return Err(malformed("MiniMax result metadata disagrees with the complete media"));
            }
            let mime = if let Some(proof) = timed {
                proof.mime
            } else if vector.is_some() {
                nodecraft_media::svg::MIME
            } else {
                media::validate(&reply.body, record, limits, &mut pixels)?
            };
            if f.mime.as_deref().is_some_and(|m| m != mime) {
                return Err(malformed("fal output MIME disagrees with actual bytes"));
            }
            if let Some(info) = vector
                && (f.width.is_some_and(|w| w != u64::from(info.width)) || f.height.is_some_and(|h| h != u64::from(info.height)))
            {
                return Err(malformed("fal declared geometry disagrees with actual SVG"));
            }
            if matches!(
                record.model,
                Model::RecraftImage
                    | Model::GrokImage
                    | Model::GrokEdit
                    | Model::Image
                    | Model::Styled
                    | Model::Upscale
                    | Model::RemoveBackground
                    | Model::Photon
                    | Model::Ideogram
                    | Model::Topaz
            ) && (f.width.is_some() || f.height.is_some())
            {
                let meta = nodecraft_media::probe_image(&reply.body, &limits.image(false)).map_err(|_| malformed("fal invalid declared image dimensions"))?;
                if f.width.is_some_and(|w| w != u64::from(meta.width)) || f.height.is_some_and(|h| h != u64::from(meta.height)) {
                    return Err(malformed("fal declared geometry disagrees with actual image"));
                }
            }
            if record.model.heygen() && (f.width.is_some() || f.height.is_some()) {
                let info = media::heygen::output(&reply.body, limits)?;
                if f.width.is_some_and(|n| n != u64::from(info.0)) || f.height.is_some_and(|n| n != u64::from(info.1)) {
                    return Err(malformed("HeyGen declared geometry disagrees with actual video"));
                }
            }
            if record.model.pika() && (f.width.is_some() || f.height.is_some()) {
                let info = media::pika::probe(&reply.body, limits, record.model)?;
                if f.width.is_some_and(|n| n != u64::from(info.0)) || f.height.is_some_and(|n| n != u64::from(info.1)) {
                    return Err(malformed("Pika declared geometry disagrees with actual video"));
                }
            }
            remaining = remaining.checked_sub(reply.body.len()).ok_or_else(|| malformed("fal output byte overflow"))?;
            outputs.push(Output::Bytes { mime: mime.into(), bytes: Arc::from(reply.body) });
        }
        let mut done = Completed::new(outputs);
        done.usage.billable_units = billable_units;
        Ok(done)
    }
}
impl Provider for Fal {
    fn id(&self) -> &str {
        "fal"
    }
    fn retry_ambiguous_submit(&self) -> bool {
        false
    }
    fn submit<'a>(&'a self, j: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        Box::pin(self.create(j, None))
    }
    fn submit_with_delivery<'a>(&'a self, j: &'a ProviderJob, context: &'a crate::SubmitContext) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        // This constructor is pure; create marks uncertainty before any transport call.
        context.arm();
        Box::pin(self.create(j, Some(context)))
    }
    fn poll<'a>(&'a self, h: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        Box::pin(self.progress(h))
    }
    fn cancel<'a>(&'a self, h: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async move {
            let (_, r, _) = Record::read(h, &self.key)?;
            self.cancel_route(&r.cancel).await.map(|_| ())
        })
    }
    fn poll_interval_ms(&self, _: &JobProgress) -> u64 {
        2_000
    }
}
fn observe(_stage: usize) {
    #[cfg(test)]
    tests::observe(_stage);
}
