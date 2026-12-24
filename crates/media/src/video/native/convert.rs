//! Turning a video NodeCraft doesn't edit into one it does.
use super::*;
use crate::video::foreign::{self, Colors, Foreign};
use crate::video::hdr;
use crate::video::timeline::Quality;

/// A video as its file has it, staged for [`VideoService::convert`].
#[derive(Clone)]
pub struct ForeignVideo {
    pin: Arc<Pin>,
    video: Arc<Foreign>,
    mov: bool,
}
impl ForeignVideo {
    /// What it is, for a person: "10-bit HEVC in HDR (HLG)".
    pub fn name(&self) -> &str {
        &self.video.name
    }
    /// The size it is converted to.
    pub fn size(&self) -> (u32, u32) {
        self.video.size
    }
    pub fn duration_us(&self) -> u64 {
        self.video.duration_us
    }
    pub fn has_audio(&self) -> bool {
        self.video.audio.is_some()
    }
}

impl VideoService {
    /// Stage any video the tools can decode, in a container they are let read, to convert it.
    pub fn import_foreign(&self, source: Arc<[u8]>) -> std::result::Result<VideoJob<ForeignVideo>, (VideoError, Arc<[u8]>)> {
        self.stage(source, STAGING, |ctx, bytes, cancel, deadline| {
            let mov = container(bytes)?;
            let (pin, path, _) = ctx.write_staged(bytes, &[], cancel, deadline)?;
            let report = ctx.report(&path, mov, false, cancel, deadline)?;
            Ok(ForeignVideo { pin, video: Arc::new(foreign::parse(&report)?), mov })
        })
    }
    /// The whole of `video` as a WebM like every other render: 8-bit BT.709, upright, square
    /// pixels, its frames at the times they had and its first ordinary sound in stereo, up to where
    /// the picture ends. HDR is tone-mapped.
    /// It shares the one render slot.
    pub fn convert(&self, video: &ForeignVideo, quality: Quality) -> Result<VideoJob<RenderedVideo>> {
        self.check_pin(&video.pin)?;
        let budget = compose::render_budget(video.video.size.0, video.video.size.1, video.video.fps, video.video.duration_us);
        let admission = self.admit()?;
        let video = video.clone();
        self.submit(budget, move |ctx, cancel, deadline| {
            let _admission = admission;
            ctx.convert(&video, quality, cancel, deadline)
        })
    }
}

/// Whether `bytes` are a QuickTime file, of the two kinds of container that are read.
pub(super) fn container(bytes: &[u8]) -> Result<bool> {
    match crate::sniff(bytes).map(|s| s.mime) {
        Some("video/mp4" | "video/quicktime") => Ok(true),
        Some("video/webm" | "video/x-matroska") => Ok(false),
        _ => Err(VideoError::Unsupported),
    }
}

impl Context {
    fn convert(&mut self, foreign: &ForeignVideo, quality: Quality, cancel: &Arc<AtomicBool>, deadline: Instant) -> Result<RenderedVideo> {
        let video = &foreign.video;
        let mut needs = vec![("filter=setparams", "Filter setparams")];
        needs.extend(video.interlaced.then_some(("filter=bwdif", "Filter bwdif")));
        // The table's file is kept until the encoder is done.
        let mut table = None;
        if let Colors::Hdr(curve) = video.colors {
            needs.push(("filter=lut3d", "Filter lut3d"));
            let text = hdr::cube(curve);
            let (pin, path) = self.record_as(u64::try_from(text.len()).map_err(|_| VideoError::Limit)?, ".cube")?;
            fs::write(&path, text).map_err(|_| VideoError::Io)?;
            table = Some((pin, path));
        }
        for (topic, required) in needs {
            if !self.offers(topic, required, cancel, deadline)? {
                return Err(VideoError::Unsupported);
            }
        }
        let output = self.output((VideoFormat::WebM, quality), video.size, video.fps, video.audio.is_some(), cancel, deadline)?;
        // The tool runs in the folder the table is in, so its generated name alone finds it.
        let name = table.as_ref().and_then(|(_, path)| path.file_name()).and_then(std::ffi::OsStr::to_str);
        let filter = foreign::filter(video, name);
        let quota = self.config.limits.output;
        let (pin, path) = self.record(quota.checked_add(64 * 1024 * 1024).ok_or(VideoError::Limit)?)?;
        let mut args = process::args(&["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-max_alloc", "268435456", "-filter_threads", "4"]);
        args.extend(probe::input_args(foreign.mov));
        let threads = thread::available_parallelism().map_or(2, std::num::NonZero::get).clamp(2, 8).to_string();
        args.extend(process::args(&["-threads", &threads, "-i"]));
        args.push(self.pin_path(&foreign.pin)?.into_os_string());
        args.extend(process::args(&["-map", &format!("0:{}", video.stream)]));
        if let Some(audio) = video.audio {
            args.extend(process::args(&["-map", &format!("0:{audio}"), "-af", &foreign::sound_filter(video)]));
        }
        args.extend(process::args(&["-sn", "-dn", "-vf", &filter]));
        args.extend(process::args(REPORT));
        args.extend(output.video.iter().map(Into::into));
        // Every frame keeps its own time, to the millisecond a WebM counts in: a phone's frames
        // don't come at a steady rate.
        args.extend(process::args(&["-fps_mode", "vfr", "-enc_time_base:v", "1/1000"]));
        args.extend(output.audio.iter().chain(&output.container).map(Into::into));
        // Without the random number a WebM otherwise gets, converting it again makes the same file.
        args.extend(process::args(&["-fflags", "+bitexact", "-fs", &quota.to_string()]));
        args.push(path.as_os_str().to_owned());
        self.encode(&args, &path, quota, None, (process::Unit::Micros, video.duration_us), cancel, deadline)?;
        drop(table);
        check_deadline(deadline)?;
        let size = fs::metadata(&path).map_err(|_| VideoError::Io)?.len();
        if size == 0 || size > quota {
            return Err(VideoError::Limit);
        }
        let metadata = self.probe(&path, false, ColorPolicy::RequireDeclared, true, cancel, deadline)?;
        let short = metadata.duration_us.abs_diff(video.duration_us) > 1_000_000 + video.duration_us / 50;
        // It stops writing a little before the quota.
        if short && size > quota / 10 * 9 {
            return Err(VideoError::Limit);
        }
        let frames = metadata.frames.and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0).ok_or(VideoError::Process)?;
        if short || (metadata.width, metadata.height) != video.size || metadata.has_audio() != video.audio.is_some() {
            self.status.explain(Some(format!(
                "The converted file isn't the whole video: {}×{} and {} ms long instead of {}×{} and {} ms.",
                metadata.width,
                metadata.height,
                metadata.duration_us / 1000,
                video.size.0,
                video.size.1,
                video.duration_us / 1000
            )));
            return Err(VideoError::Process);
        }
        let asset = self.seal(pin, &path, (metadata, false), size, cancel, deadline)?;
        Ok(RenderedVideo { asset, frames, bytes: size })
    }
}

#[cfg(test)]
mod tests;
