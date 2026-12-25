//! Native, bounded video decoding and encoding through explicitly configured external tools.
//! No FFmpeg binary is downloaded or bundled. See `docs/media-video.md` for trust and limits.
// The browser retains typed configuration validation, but has no native consumer for its fields.
#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports))]
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::Duration,
};

#[cfg(not(target_arch = "wasm32"))]
mod foreign;
#[cfg(not(target_arch = "wasm32"))]
mod hdr;
#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
mod probe;
mod timeline;
pub use timeline::{
    ComposeCaption, ComposeClip, ComposeSpec, Effect, Key, Look, MAX_BLUR, MAX_CAPTIONS, MAX_CLIPS, MAX_DURATION_US, MAX_PLACED_SIDE, MAX_SPEED, MAX_VOLUME,
    MIN_SPEED, MIN_TRANSITION_US, Placement, Quality, Source, VideoFormat, layer_room_us,
};
#[cfg(not(target_arch = "wasm32"))]
mod process;
mod quota;
#[cfg(not(target_arch = "wasm32"))]
mod version;
use quota::Lease;
#[cfg(not(target_arch = "wasm32"))]
pub use version::{Tool, tool_version};

/// Public-safe errors; tool stderr, paths and input metadata are never included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum VideoError {
    Invalid,
    Limit,
    Busy,
    Unavailable,
    Unsupported,
    InvalidMetadata,
    /// The tools can decode this video, but it isn't one of the kinds that are edited: it has to
    /// be converted first. The job's detail names what it is.
    NeedsConversion,
    /// No encoder for the asked-for output format works on this computer.
    NoEncoder,
    NoFrame,
    Cancelled,
    Timeout,
    Process,
    Io,
    Consumed,
    Closed,
}
impl std::fmt::Display for VideoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "invalid video request",
            Self::Limit => "video service limit exceeded",
            Self::Busy => "video service is busy",
            Self::Unavailable => "configured video tools are unavailable",
            Self::Unsupported => "video capability is unsupported",
            Self::InvalidMetadata => "video metadata is invalid or unsupported",
            Self::NeedsConversion => "video needs converting before it can be edited",
            Self::NoEncoder => "no working encoder for this video format",
            Self::NoFrame => "no video frame at this time",
            Self::Cancelled => "video operation cancelled",
            Self::Timeout => "video operation timed out",
            Self::Process => "video tool failed",
            Self::Io => "video storage failed",
            Self::Consumed => "video result already consumed",
            Self::Closed => "video service is closed",
        })
    }
}
impl std::error::Error for VideoError {}
type Result<T> = std::result::Result<T, VideoError>;

/// Lower-only service limits. These are logical retained extents, not process RSS.
#[derive(Clone, Copy, Debug)]
pub struct VideoLimits {
    pub(crate) retained: usize,
    pub(crate) disk: u64,
    pub(crate) cache: usize,
    pub(crate) jobs: usize,
    pub(crate) records: usize,
    pub(crate) input: usize,
    pub(crate) output: u64,
    pub(crate) preview_pixels: u64,
}
impl Default for VideoLimits {
    fn default() -> Self {
        Self {
            retained: 512 * 1024 * 1024,
            disk: 1024 * 1024 * 1024,
            cache: 64 * 1024 * 1024,
            jobs: 32,
            records: 1024,
            input: 256 * 1024 * 1024,
            output: 512 * 1024 * 1024,
            preview_pixels: 4_194_304,
        }
    }
}
impl VideoLimits {
    pub fn lower_retained(mut self, bytes: usize) -> Result<Self> {
        if bytes == 0 || bytes > self.retained {
            return Err(VideoError::Invalid);
        }
        self.retained = bytes;
        Ok(self)
    }
    pub fn lower_disk(mut self, bytes: u64) -> Result<Self> {
        if bytes == 0 || bytes > self.disk {
            return Err(VideoError::Invalid);
        }
        self.disk = bytes;
        Ok(self)
    }
    pub fn lower_jobs(mut self, count: usize) -> Result<Self> {
        if count == 0 || count > self.jobs {
            return Err(VideoError::Invalid);
        }
        self.jobs = count;
        Ok(self)
    }
    pub fn lower_input(mut self, bytes: usize) -> Result<Self> {
        if bytes == 0 || bytes > self.input {
            return Err(VideoError::Invalid);
        }
        self.input = bytes;
        Ok(self)
    }
    /// Caps each rendered file, so an encode stops once it outgrows what the caller keeps.
    pub fn lower_output(mut self, bytes: u64) -> Result<Self> {
        if bytes == 0 || bytes > self.output {
            return Err(VideoError::Invalid);
        }
        self.output = bytes;
        Ok(self)
    }
}
#[derive(Clone, Debug)]
pub struct ToolPaths {
    pub(crate) ffmpeg: PathBuf,
    pub(crate) ffprobe: PathBuf,
}
impl ToolPaths {
    pub fn new(ffmpeg: PathBuf, ffprobe: PathBuf) -> Result<Self> {
        for p in [&ffmpeg, &ffprobe] {
            if !p.is_absolute() || (p.as_os_str().len() > 4096 || p.as_os_str().as_encoded_bytes().contains(&0)) {
                return Err(VideoError::Invalid);
            }
        }
        Ok(Self { ffmpeg, ffprobe })
    }
}
#[derive(Clone, Debug)]
pub struct ServiceConfig {
    pub(crate) tools: ToolPaths,
    pub(crate) scratch: PathBuf,
    pub(crate) limits: VideoLimits,
}
impl ServiceConfig {
    pub fn new(tools: ToolPaths, scratch_parent: PathBuf, limits: VideoLimits) -> Result<Self> {
        if !scratch_parent.is_absolute() || scratch_parent.as_os_str().len() > 4096 {
            return Err(VideoError::Invalid);
        }
        Ok(Self { tools, scratch: scratch_parent, limits })
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorPolicy {
    RequireDeclared,
    #[default]
    AssumeBt709ForUnspecified,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorProfile {
    Bt709,
    Smpte170m,
    Bt470bg,
}
#[derive(Clone, Debug)]
pub struct VideoColorInfo {
    pub original: [Option<String>; 4],
    pub profile: ColorProfile,
    pub full_range: bool,
    pub assumed_fields: u8,
}
#[derive(Clone, Debug)]
pub struct VideoMetadata {
    pub width: u32,
    pub height: u32,
    pub duration_us: u64,
    pub stream: u32,
    pub rotation: u16,
    pub sar: (u32, u32),
    pub frame_rate: Option<(u64, u64)>,
    pub color: VideoColorInfo,
    pub(crate) format_start: i128,
    pub(crate) stream_start: i128,
    pub(crate) timebase: (u64, u64),
    pub(crate) frames: Option<u64>,
    /// First decodable audio stream: its index and FFmpeg decoder name.
    pub(crate) audio: Option<(u32, &'static str)>,
}
impl VideoMetadata {
    pub fn has_audio(&self) -> bool {
        self.audio.is_some()
    }
}
/// A sound-only file's first decodable audio stream.
#[derive(Clone, Debug)]
pub struct AudioMetadata {
    pub duration_us: u64,
    pub(crate) stream: u32,
    /// FFmpeg decoder name.
    pub(crate) codec: &'static str,
    pub(crate) format_start: i128,
    pub(crate) stream_start: i128,
    /// How long after the file's picture the sound starts, in microseconds: 0 unless it was
    /// staged as a video's sound track, whose time 0 is the picture's first frame.
    pub(crate) lead: i64,
    /// Samples per second, 8000..=384000.
    pub sample_rate: u32,
    /// 1..=8.
    pub channels: u32,
}
/// Maximum accepted/replayed sound duration, including decoding beyond a container's hint.
pub const MAX_AUDIO_DURATION_US: u64 = 3_600_000_000;
/// The most slices a [`Waveform`] may have.
pub const MAX_WAVEFORM_BUCKETS: usize = 4096;
/// The longest sound a [`Waveform`] is made for: a few hours.
pub const MAX_WAVEFORM_US: u64 = 4 * 3600 * 1_000_000;
/// The rate [`PcmChunk`]s are decoded at, in frames per second.
pub const PCM_RATE: u32 = 48_000;
/// The channels of a [`PcmChunk`]: stereo, interleaved left then right.
pub const PCM_CHANNELS: u16 = 2;
/// The longest [`PcmChunk`] one request decodes.
pub const MAX_PCM_US: u64 = 4_000_000;

/// A sound's loudness at a glance: the largest absolute sample of each of its equal slices,
/// on a scale from silence (0) to full scale (255).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waveform {
    pub peaks: Vec<u8>,
}

/// Interleaved stereo signed 16-bit samples at [`PCM_RATE`], from `start_us` into a sound.
#[derive(Clone, Debug)]
pub struct PcmChunk {
    pub start_us: u64,
    samples: Arc<[i16]>,
}
impl PcmChunk {
    pub(crate) fn new(start_us: u64, samples: Arc<[i16]>) -> Self {
        Self { start_us, samples }
    }
    /// Left, right, left, right, …: always whole frames.
    pub fn samples(&self) -> &[i16] {
        &self.samples
    }
    /// How many stereo frames it holds.
    pub fn frames(&self) -> usize {
        self.samples.len() / usize::from(PCM_CHANNELS)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameRequest {
    pub(crate) time_us: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) upscale: bool,
}
impl FrameRequest {
    pub fn new(time_us: u64, width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0 || width > 2048 || height > 2048 {
            return Err(VideoError::Invalid);
        }
        Ok(Self { time_us, width, height, upscale: false })
    }
    pub fn with_upscale(mut self, upscale: bool) -> Self {
        self.upscale = upscale;
        self
    }
}
/// Most times one [`FramesRequest`] names.
pub const MAX_FRAMES_REQUEST: usize = 64;
/// Several frames of one video, at times in order, each fitted within a size.
#[derive(Clone, Debug)]
pub struct FramesRequest {
    pub(crate) times: Vec<u64>,
    pub(crate) width: u32,
    pub(crate) height: u32,
}
impl FramesRequest {
    pub fn new(times: Vec<u64>, width: u32, height: u32) -> Result<Self> {
        if times.is_empty() || times.len() > MAX_FRAMES_REQUEST || !times.is_sorted() || width == 0 || height == 0 || width > 2048 || height > 2048 {
            return Err(VideoError::Invalid);
        }
        Ok(Self { times, width, height })
    }
}
/// The longest sound played backwards: all of it is held in memory meanwhile.
pub const MAX_REVERSED_SOUND_US: u64 = 1200 * 1_000_000;
/// How a video of `count` frames at `fps` is played: last frame to first or, with `there_first`,
/// first to last and back without showing either end twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Backwards {
    count: u32,
    fps: (u32, u32),
    pub(crate) there_first: bool,
}
impl Backwards {
    pub fn new(count: u32, fps: (u32, u32), there_first: bool) -> Result<Self> {
        if count == 0 || fps.0 == 0 || fps.1 == 0 {
            return Err(VideoError::Invalid);
        }
        Ok(Self { count, fps, there_first })
    }
    fn at(self, frame: u32) -> u64 {
        u64::try_from(u128::from(frame) * u128::from(self.fps.1) * 1_000_000 / u128::from(self.fps.0)).unwrap_or(u64::MAX)
    }
    /// How long the video is, once.
    pub(crate) fn shown_us(self) -> u64 {
        self.at(self.count)
    }
    /// The part played on the way back, after it was played forwards.
    pub(crate) fn back_us(self) -> (u64, u64) {
        (self.at(1), self.at(self.count.saturating_sub(1)))
    }
    /// How long it is played in all.
    pub(crate) fn total_us(self) -> u64 {
        if self.there_first { self.at(self.count.saturating_add(self.count.saturating_sub(2))) } else { self.shown_us() }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct RenderSpec {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) fps: (u32, u32),
    pub(crate) count: u32,
    pub(crate) background: [u8; 3],
    pub(crate) quality: Quality,
    pub(crate) format: VideoFormat,
}
impl RenderSpec {
    pub fn new(width: u32, height: u32, fps: (u32, u32), count: u32, background: [u8; 3]) -> Result<Self> {
        if width == 0
            || height == 0
            || !width.is_multiple_of(2)
            || !height.is_multiple_of(2)
            || width > 4096
            || height > 4096
            || u64::from(width) * u64::from(height) > 16_777_216
            || fps.0 == 0
            || fps.0 > 120000
            || fps.1 == 0
            || fps.1 > 1001
            || u64::from(fps.0) * 10 < u64::from(fps.1)
            || u64::from(fps.0) > 120 * u64::from(fps.1)
            || count == 0
            || count > 432000
            || u64::from(count) * u64::from(fps.1) > 3600 * u64::from(fps.0)
        {
            return Err(VideoError::Invalid);
        }
        Ok(Self { width, height, fps, count, background, quality: Quality::default(), format: VideoFormat::default() })
    }
    pub fn with_quality(mut self, quality: Quality) -> Self {
        self.quality = quality;
        self
    }
    pub fn with_format(mut self, format: VideoFormat) -> Self {
        self.format = format;
        self
    }
    pub(crate) fn bytes(self) -> Result<usize> {
        usize::try_from(u64::from(self.width) * u64::from(self.height) * 4).map_err(|_| VideoError::Limit)
    }
}

/// How far a job has got, and what its tool said when it failed. Shared by the job's handle,
/// the worker and the threads reading the tool.
#[derive(Default)]
pub(crate) struct JobStatus {
    started: AtomicBool,
    /// Millionths of the work done.
    done: AtomicU64,
    /// Counts signs of life, so a tool that has stopped getting anywhere is noticed.
    beats: AtomicU64,
    detail: Mutex<Option<String>>,
}
impl JobStatus {
    fn start(&self) {
        self.started.store(true, Ordering::Release);
    }
    /// The work is alive, though not further along.
    fn touch(&self) {
        self.beats.fetch_add(1, Ordering::AcqRel);
    }
    /// `done` of `total` is finished. The work is alive only when that is news.
    fn advance(&self, done: u64, total: u64) {
        let share = u64::try_from(u128::from(done).saturating_mul(1_000_000) / u128::from(total.max(1))).unwrap_or(u64::MAX).min(1_000_000);
        self.done.fetch_max(share, Ordering::AcqRel);
        self.touch();
    }
    fn beats(&self) -> u64 {
        self.beats.load(Ordering::Acquire)
    }
    /// Why it failed, in a few words with no paths in them.
    fn explain(&self, detail: Option<String>) {
        *self.detail.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = detail;
    }
}

/// Pollable one-shot; Drop requests cancellation, never joins or touches the filesystem.
pub struct VideoJob<T> {
    rx: Receiver<Result<T>>,
    pub(crate) cancel: Arc<AtomicBool>,
    status: Arc<JobStatus>,
    consumed: bool,
    _slot: Arc<Lease>,
}
impl<T> VideoJob<T> {
    pub fn try_result(&mut self) -> Result<Option<T>> {
        if self.consumed {
            return Err(VideoError::Consumed);
        }
        match self.rx.try_recv() {
            Ok(r) => {
                self.consumed = true;
                r.map(Some)
            }
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => {
                self.consumed = true;
                Err(VideoError::Closed)
            }
        }
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release)
    }
    /// How much of the work is done, from 0 to 1; `None` while it waits for other video work.
    /// Only renders and sound extraction report steps in between.
    pub fn progress(&self) -> Option<f32> {
        self.status.started.load(Ordering::Acquire).then(|| self.status.done.load(Ordering::Acquire) as f32 / 1_000_000.0)
    }
    /// What the video tool said when this job failed: a line or two, without paths. `None` when
    /// it said nothing, or something else went wrong.
    pub fn detail(&self) -> Option<String> {
        self.status.detail.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }
}
impl<T> Drop for VideoJob<T> {
    fn drop(&mut self) {
        self.cancel()
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub use native::{
    AudioAsset, ForeignVideo, FramePacket, FrameSender, FrameStream, NextFrame, RenderedAudio, RenderedVideo, ScrubSession, ShutdownReport, ShutdownTicket,
    ShutdownWaitError, StillAsset, TrySendFrameError, VideoAsset, VideoChunk, VideoFrame, VideoOpening, VideoService,
};
#[cfg(target_arch = "wasm32")]
mod unsupported;
#[cfg(target_arch = "wasm32")]
pub use unsupported::*;
