//! How a finished video is written: the reproducible WebM every machine makes alike, or an MP4
//! from whichever H.264 encoder the person's own FFmpeg has working.
use super::*;
use crate::video::timeline::{Quality, VideoFormat};

/// The H.264 encoders tried, in order: the computer's own video hardware first, as it is many
/// times faster, then the software ones.
pub(super) const H264: [H264Encoder; 7] = [
    H264Encoder { name: "h264_videotoolbox", options: &["-profile:v", "high", "-allow_sw", "0"], pixels: "yuv420p", upload: false },
    H264Encoder { name: "h264_nvenc", options: &["-profile:v", "high", "-preset", "p5", "-rc", "vbr"], pixels: "yuv420p", upload: false },
    H264Encoder { name: "h264_qsv", options: &["-profile:v", "high", "-preset", "medium"], pixels: "nv12", upload: false },
    H264Encoder { name: "h264_vaapi", options: &["-profile:v", "high"], pixels: "vaapi", upload: true },
    H264Encoder { name: "h264_mf", options: &["-hw_encoding", "1"], pixels: "nv12", upload: false },
    H264Encoder { name: "libx264", options: &["-profile:v", "high", "-preset", "medium"], pixels: "yuv420p", upload: false },
    H264Encoder { name: "libopenh264", options: &["-allow_skip_frames", "0"], pixels: "yuv420p", upload: false },
];
/// The AAC encoders tried, in order: FFmpeg's own, then the operating systems'.
const AAC: [&str; 3] = ["aac", "aac_at", "aac_mf"];
/// The graphics device VA-API encodes on.
const VAAPI_DEVICE: &str = "/dev/dri/renderD128";
/// How many pictures the trial of an encoder writes: enough to get it going.
const TRIAL_FRAMES: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct H264Encoder {
    name: &'static str,
    options: &'static [&'static str],
    pixels: &'static str,
    /// The pictures have to be handed to the graphics card first.
    upload: bool,
}
impl H264Encoder {
    /// The options for a `width`×`height` picture at `fps`. The rate follows the picture's size,
    /// as the hardware has no constant quality that means the same on all of it.
    fn options(self, quality: Quality, (width, height): (u32, u32), fps: (u32, u32)) -> Vec<String> {
        let rate = h264_rate(quality, (width, height), fps);
        let mut args: Vec<String> = ["-c:v", self.name].iter().chain(self.options).map(|a| (*a).to_owned()).collect();
        let mut set = |name: &str, value: String| args.extend([name.to_owned(), value]);
        set("-b:v", rate.to_string());
        set("-maxrate", rate.saturating_mul(2).to_string());
        set("-bufsize", rate.saturating_mul(4).to_string());
        set("-g", "120".to_owned());
        set("-bf", "0".to_owned());
        set("-pix_fmt", self.pixels.to_owned());
        args
    }
    fn device(self) -> Vec<String> {
        if self.upload { vec!["-vaapi_device".to_owned(), VAAPI_DEVICE.to_owned()] } else { Vec::new() }
    }
    fn filter(self) -> Option<&'static str> {
        self.upload.then_some("format=nv12,hwupload")
    }
}

/// The bits a second H.264 may average, by how many pixels a second shows.
fn h264_rate(quality: Quality, (width, height): (u32, u32), fps: (u32, u32)) -> u64 {
    let thousandths: u128 = match quality {
        Quality::Draft => 60,
        Quality::Standard => 120,
        Quality::High => 240,
    };
    let pixels = (u128::from(width) * u128::from(height)).saturating_mul(u128::from(fps.0)) / u128::from(fps.1.max(1));
    u64::try_from(pixels.saturating_mul(thousandths) / 1000).unwrap_or(u64::MAX).clamp(300_000, 100_000_000)
}

/// The arguments one output is written with.
pub(super) struct Output {
    /// Before any input.
    pub device: Vec<String>,
    /// What the finished pictures go through on their way to the encoder.
    pub filter: Option<&'static str>,
    pub video: Vec<String>,
    /// Empty for a video without sound.
    pub audio: Vec<String>,
    /// The tags and the container, after everything else.
    pub container: Vec<String>,
    pub format: VideoFormat,
}
impl Output {
    pub fn webm(quality: Quality, width: u32, sound: Vec<String>) -> Self {
        let video = compose::encoding(quality, width).iter().chain(COLOR).map(|a| (*a).to_owned()).collect();
        Self { device: Vec::new(), filter: None, video, audio: sound, container: container(VideoFormat::WebM), format: VideoFormat::WebM }
    }
    pub fn mp4(encoder: H264Encoder, sound: Vec<String>, quality: Quality, size: (u32, u32), fps: (u32, u32)) -> Self {
        let mut video = encoder.options(quality, size, fps);
        video.extend(owned(COLOR));
        Self { device: encoder.device(), filter: encoder.filter(), video, audio: sound, container: container(VideoFormat::Mp4), format: VideoFormat::Mp4 }
    }
    pub fn mov(&self) -> bool {
        self.format == VideoFormat::Mp4
    }
}
/// The file itself. An MP4's index comes first, so a website can start playing it before it has
/// all of it.
pub(super) fn container(format: VideoFormat) -> Vec<String> {
    let muxer: &[&str] = match format {
        VideoFormat::WebM => &["-f", "webm"],
        VideoFormat::Mp4 => &["-movflags", "+faststart", "-f", "mp4"],
    };
    METADATA.iter().chain(muxer).map(|a| (*a).to_owned()).collect()
}
/// Stereo sound at 48 kHz from `encoder`.
pub(super) fn stereo(encoder: &str, rate: &str) -> Vec<String> {
    owned(&["-c:a", encoder, "-b:a", rate, "-ar", "48000", "-ac", "2"])
}
fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_owned()).collect()
}

impl Context {
    /// How to write a `size` video at `fps` as `format`, with stereo sound when `sound`. An MP4
    /// needs an encoder that works on this computer, found by trying each once at this size.
    pub(super) fn output(
        &mut self,
        (format, quality): (VideoFormat, Quality),
        size: (u32, u32),
        fps: (u32, u32),
        sound: bool,
        cancel: &Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<Output> {
        let audio = if sound { self.sound_encoder(format, cancel, deadline)? } else { Vec::new() };
        if format == VideoFormat::WebM {
            return Ok(Output::webm(quality, size.0, audio));
        }
        if !self.offers("muxer=mp4", "Muxer mp4", cancel, deadline)? {
            return Err(VideoError::NoEncoder);
        }
        let encoder = self.h264(size, cancel, deadline)?;
        Ok(Output::mp4(encoder, audio, quality, size, fps))
    }

    /// How a `format` file's sound is written.
    pub(super) fn sound_encoder(&mut self, format: VideoFormat, cancel: &Arc<AtomicBool>, deadline: Instant) -> Result<Vec<String>> {
        if format == VideoFormat::WebM {
            let found = self.offers("encoder=libopus", "Encoder libopus", cancel, deadline)?;
            return if found { Ok(stereo("libopus", "128000")) } else { Err(VideoError::Unsupported) };
        }
        for name in AAC {
            if self.offers(&format!("encoder={name}"), &format!("Encoder {name} "), cancel, deadline)? {
                return Ok(stereo(name, "192000"));
            }
        }
        Err(VideoError::NoEncoder)
    }

    /// The first H.264 encoder that this FFmpeg has and that writes a `size` picture here: one it
    /// was built with may still find no hardware, or refuse the size.
    pub(super) fn h264(&mut self, size: (u32, u32), cancel: &Arc<AtomicBool>, deadline: Instant) -> Result<H264Encoder> {
        for encoder in H264 {
            if !self.offers(&format!("encoder={}", encoder.name), &format!("Encoder {} ", encoder.name), cancel, deadline)? {
                continue;
            }
            let key = format!("{} {}x{}", encoder.name, size.0, size.1);
            if self.known(&key) {
                return Ok(encoder);
            }
            // A trial that hangs in a driver mustn't use up the whole job's time.
            let until = deadline.min(deadline_after(READING)?);
            match self.try_h264(encoder, size, cancel, until) {
                Ok(()) => {
                    self.remember(key);
                    return Ok(encoder);
                }
                Err(VideoError::Process | VideoError::Timeout) => {}
                Err(error) => return Err(error),
            }
        }
        check_deadline(deadline)?;
        Err(VideoError::NoEncoder)
    }

    /// Encodes a few black pictures to nowhere.
    pub(super) fn try_h264(&mut self, encoder: H264Encoder, (width, height): (u32, u32), cancel: &Arc<AtomicBool>, deadline: Instant) -> Result<()> {
        let mut args = process::args(&["-hide_banner", "-loglevel", "error", "-nostdin", "-max_alloc", "134217728"]);
        args.extend(encoder.device().iter().map(Into::into));
        let size = format!("{width}x{height}");
        args.extend(process::args(&["-f", "rawvideo", "-pixel_format", "yuv420p", "-video_size", &size, "-framerate", "30", "-i", "pipe:0"]));
        if let Some(filter) = encoder.filter() {
            args.extend(process::args(&["-vf", filter]));
        }
        args.extend(encoder.options(Quality::Standard, (width, height), (30, 1)).iter().map(Into::into));
        args.extend(process::args(&["-f", "null", "-"]));
        // 4:2:0 with even sides: half as much again as the brightness.
        let luma = usize::try_from(u64::from(width) * u64::from(height)).map_err(|_| VideoError::Limit)?;
        let input = process::Input {
            stop: Arc::new(AtomicBool::new(false)),
            write: Box::new(move |out| {
                for _ in 0..TRIAL_FRAMES {
                    for (value, mut left) in [(16u8, luma), (128, luma / 2)] {
                        let block = [value; 16384];
                        while left > 0 {
                            let part = block.get(..left.min(block.len())).ok_or(VideoError::Io)?;
                            // An encoder that gave up stops reading; its exit says so.
                            if out.write_all(part).is_err() {
                                return Ok(());
                            }
                            left -= part.len();
                        }
                    }
                }
                Ok(())
            }),
        };
        let tool = self.config.tools.ffmpeg.clone();
        self.run(&tool, &args, Some(input), 4096, cancel, deadline).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_is_tried_before_software_and_the_rate_follows_the_picture() {
        let names: Vec<_> = H264.iter().map(|e| e.name).collect();
        let first_software = names.iter().position(|n| n.starts_with("lib")).unwrap();
        assert!(names[first_software..].iter().all(|n| n.starts_with("lib")), "{names:?}");
        let hd = h264_rate(Quality::Standard, (1280, 720), (30, 1));
        assert!((3_000_000..4_000_000).contains(&hd), "{hd}");
        assert!(h264_rate(Quality::Draft, (1280, 720), (30, 1)) < hd && hd < h264_rate(Quality::High, (1280, 720), (30, 1)));
        // Never nothing, never beyond what a player takes, whatever the rate says.
        assert_eq!(h264_rate(Quality::Draft, (16, 16), (1, 0)), 300_000);
        assert_eq!(h264_rate(Quality::High, (u32::MAX, u32::MAX), (u32::MAX, 1)), 100_000_000);
    }

    #[test]
    fn only_the_graphics_card_encoder_that_needs_it_gets_a_device() {
        for encoder in H264 {
            assert_eq!(encoder.device().is_empty(), encoder.name != "h264_vaapi");
            assert_eq!(encoder.filter().is_none(), encoder.name != "h264_vaapi");
            let options = encoder.options(Quality::High, (640, 360), (25, 1));
            // Every picture has to come out, and in order.
            assert!(options.windows(2).any(|w| w == ["-bf", "0"]), "{options:?}");
        }
    }
}
