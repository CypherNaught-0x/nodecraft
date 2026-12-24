//! Converting a video for editing: its picture and sound decoded by the person's own ffmpeg and
//! written as the WebM every other video action makes and takes. Natively only: browsers have no
//! video service.
use super::{LocalActions, Step};
use nodecraft_types::{ParamValues, Value};

const UNCONNECTED: &str = "connect a video first";

#[cfg(target_arch = "wasm32")]
impl LocalActions {
    pub(super) fn video_convert(&self, _: &ParamValues, inputs: &[Value], _: &Step<'_>) -> Result<Value, String> {
        if inputs.is_empty() {
            return Err(UNCONNECTED.into());
        }
        Err("converting videos needs the desktop app".into())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl LocalActions {
    pub(super) fn video_convert(&self, params: &ParamValues, inputs: &[Value], step: &Step<'_>) -> Result<Value, String> {
        use super::timeline::native::{begin, follow, message, service, staged};
        use nodecraft_media::video::VideoError;
        let watch = step.watch;
        let quality = super::video::quality(params)?;
        let bytes = self.video_bytes(inputs.first(), false, UNCONNECTED, step)?;
        let tools = self.video.as_ref().ok_or("set ffmpeg and ffprobe under [media] in settings to convert videos")?;
        let service = service(tools, watch.cancelled)?;
        let video = staged(service.import_foreign(bytes).map_err(|(error, _)| error), watch)?;
        let mut meter = super::video_progress::Meter::new(watch);
        let job = begin(|| service.convert(&video, quality), &mut meter)?;
        let converted = follow(job, &mut meter).map_err(|error| match error {
            VideoError::Unsupported => {
                "this ffmpeg can't convert videos: it needs the VP9 and Opus encoders and the colorspace, lut3d and bwdif filters".to_owned()
            }
            VideoError::Process => format!("the video ({}) couldn't be converted; your ffmpeg may not decode it, or the file is damaged", video.name()),
            VideoError::Limit => "the converted video is too large; use a lower quality or a shorter video".to_owned(),
            VideoError::Timeout => "the conversion stopped getting anywhere, or took far too long".to_owned(),
            VideoError::Cancelled => "the conversion was cancelled".to_owned(),
            other => message(other),
        })?;
        let length = converted.asset().metadata().duration_us;
        self.keep(&service, &converted, video.size(), length, video.has_audio(), watch.cancelled)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
