//! Many frames of a video from one FFmpeg run, and the sound of one played backwards.
use super::*;
use crate::video::timeline;

/// What `ffprobe` may say about a video's packets: a line each.
const PACKETS: usize = 4 * 1024 * 1024;
/// Most keyframes kept.
const MAX_KEYFRAMES: usize = 65_536;
/// Decoded frames waiting to be taken. The tool waits once they are full.
const WAITING: usize = 2;

/// What a [`FrameStream`] has for its caller.
pub enum NextFrame {
    Frame(VideoFrame),
    /// Nothing yet: look again a little later.
    Wait,
    /// That was all. There can be fewer frames than times were asked for, at the video's end.
    End,
}
/// The frames of one [`FramesRequest`], in the order of its times. Dropping it stops the tool.
pub struct FrameStream {
    rx: Receiver<VideoFrame>,
    job: VideoJob<()>,
    done: bool,
}
impl FrameStream {
    pub fn try_next(&mut self) -> Result<NextFrame> {
        if let Ok(frame) = self.rx.try_recv() {
            return Ok(NextFrame::Frame(frame));
        }
        if !self.done {
            if self.job.try_result()?.is_none() {
                return Ok(NextFrame::Wait);
            }
            self.done = true;
        }
        // The last frames were queued before the job ended.
        Ok(self.rx.try_recv().map_or(NextFrame::End, NextFrame::Frame))
    }
}

impl VideoService {
    /// The first frame at or after each of the request's times, decoded in one run: what
    /// [`VideoService::frame`] gives for each, without starting the tool and finding the keyframe
    /// again for every one. It reads everything between the first time and the last, so it suits
    /// times that are close together.
    pub fn frames(&self, asset: &VideoAsset, request: FramesRequest) -> Result<FrameStream> {
        self.check(asset)?;
        let count = u32::try_from(request.times.len()).map_err(|_| VideoError::Limit)?;
        // What asking for each on its own would be given.
        let budget = READING.saturating_mul(count);
        let (tx, rx) = mpsc::sync_channel(WAITING);
        let asset = asset.clone();
        let job = self.submit(budget, move |ctx, cancel, deadline| ctx.frames(&asset, &request, tx, cancel, deadline))?;
        Ok(FrameStream { rx, job, done: false })
    }

    /// When the frames of `asset` that decode on their own start, in microseconds, in order.
    pub fn keyframes(&self, asset: &VideoAsset) -> Result<VideoJob<Vec<u64>>> {
        self.check(asset)?;
        let asset = asset.clone();
        self.submit(Duration::from_secs(30), move |ctx, cancel, deadline| ctx.keyframes(&asset, cancel, deadline))
    }

    /// `video`, a rendering of `source` played in `order`, with the sound of `source` played the
    /// same way. The pictures are copied as they are.
    pub fn with_sound(&self, video: &RenderedVideo, source: &VideoAsset, order: Backwards) -> Result<VideoJob<RenderedVideo>> {
        self.check(source)?;
        self.check(video.asset())?;
        if source.metadata.audio.is_none() || order.shown_us() > MAX_REVERSED_SOUND_US {
            return Err(VideoError::Invalid);
        }
        let budget = 60u64.saturating_add(order.total_us().div_ceil(1_000_000));
        let (video, source) = (video.clone(), source.clone());
        self.submit(Duration::from_secs(budget), move |ctx, cancel, deadline| ctx.with_sound(&video, &source, order, cancel, deadline))
    }
}

impl Context {
    fn frames(&mut self, asset: &VideoAsset, request: &FramesRequest, tx: SyncSender<VideoFrame>, cancel: &Arc<AtomicBool>, deadline: Instant) -> Result<()> {
        let m = &asset.metadata;
        let first = *request.times.first().ok_or(VideoError::Invalid)?;
        if request.times.last().is_none_or(|last| *last >= m.duration_us) {
            return Err(VideoError::NoFrame);
        }
        for (topic, required) in [("filter=setpts", "Filter setpts"), ("filter=fps", "Filter fps")] {
            if !self.offers(topic, required, cancel, deadline)? {
                return Err(VideoError::Unsupported);
            }
        }
        let (width, height) = fitted(m, FrameRequest::new(first, request.width, request.height)?, self.config.limits.preview_pixels)?;
        let bytes = usize::try_from(u64::from(width) * u64::from(height) * 4).map_err(|_| VideoError::Limit)?;
        let offset = m.stream_start - m.format_start;
        let mut args = process::args(FRAME_ARGS);
        args.extend(probe::input_args(asset.mov));
        args.extend(process::args(&["-ss", &plain_seconds(offset + i128::from(first)), "-i"]));
        args.push(self.path(asset)?.into_os_string());
        let filter = format!("{},{}", at_times(&request.times, offset), probe::filter(m, width, height));
        let (map, count) = (format!("0:{}", m.stream), request.times.len().to_string());
        args.extend(process::args(&["-map", &map, "-frames:v", &count, "-an", "-sn", "-dn", "-vf", &filter]));
        args.extend(process::args(&["-fps_mode", "passthrough", "-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"]));

        let (times, control, stopped, status) = (request.times.clone(), Arc::clone(&self.control), Arc::clone(cancel), Arc::clone(&self.status));
        let sink: process::Sink = Box::new(move |out| {
            for time in times {
                let lease = control.budget.reserve(Usage { bytes: bytes.saturating_add(128), ..Usage::default() })?;
                let mut pixels = Vec::new();
                pixels.try_reserve_exact(bytes).map_err(|_| VideoError::Limit)?;
                let expected = u64::try_from(bytes).map_err(|_| VideoError::Limit)?;
                let read = Read::take(&mut *out, expected).read_to_end(&mut pixels).map_err(|_| VideoError::Io)?;
                if read == 0 {
                    return Ok(());
                }
                if read != bytes {
                    return Err(VideoError::Process);
                }
                status.touch();
                let mut frame = VideoFrame { data: Arc::new(FrameData { pixels, _lease: lease }), width, height, requested_time_us: time };
                loop {
                    match tx.try_send(frame) {
                        Ok(()) => break,
                        Err(TrySendError::Disconnected(_)) => return Err(VideoError::Cancelled),
                        Err(TrySendError::Full(back)) => frame = back,
                    }
                    if stopped.load(Ordering::Acquire) || control.closed.load(Ordering::Acquire) {
                        return Err(VideoError::Cancelled);
                    }
                    check_deadline(deadline)?;
                    thread::sleep(Duration::from_millis(1));
                }
            }
            // It was told how many to write.
            if out.read(&mut [0]).map_err(|_| VideoError::Io)? == 0 { Ok(()) } else { Err(VideoError::Process) }
        });
        let tool = self.config.tools.ffmpeg.clone();
        self.hand(&tool, &args, sink, cancel, deadline)
    }

    fn keyframes(&mut self, asset: &VideoAsset, cancel: &Arc<AtomicBool>, deadline: Instant) -> Result<Vec<u64>> {
        let mut args = process::args(&["-v", "error", "-max_alloc", "134217728"]);
        args.extend(probe::input_args(asset.mov));
        let stream = asset.metadata.stream.to_string();
        args.extend(process::args(&["-select_streams", &stream, "-show_entries", "packet=pts_time,flags", "-of", "csv=p=0", "-i"]));
        args.push(self.path(asset)?.into_os_string());
        let tool = self.config.tools.ffprobe.clone();
        let report = self.run(&tool, &args, None, PACKETS, cancel, deadline)?;
        Ok(parse_keyframes(&report, asset.metadata.stream_start, asset.metadata.duration_us))
    }

    fn with_sound(
        &mut self,
        video: &RenderedVideo,
        source: &VideoAsset,
        order: Backwards,
        cancel: &Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<RenderedVideo> {
        let (stream, codec) = source.metadata.audio.ok_or(VideoError::Invalid)?;
        for (topic, required) in [(format!("decoder={codec}"), format!("Decoder {codec}")), ("filter=areverse".to_owned(), "Filter areverse".to_owned())] {
            if !self.offers(&topic, &required, cancel, deadline)? {
                return Err(VideoError::Unsupported);
            }
        }
        let format = video.format();
        let sound = self.sound_encoder(format, cancel, deadline)?;
        let graph = timeline::backwards(source.metadata(), stream, order)?;
        let quota = self.config.limits.output;
        let mut args = process::args(&["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-max_alloc", "134217728"]);
        args.extend(probe::input_args(video.asset.mov));
        args.push("-i".into());
        args.push(self.path(&video.asset)?.into_os_string());
        args.extend(probe::input_args(source.mov));
        args.extend(process::args(&["-ss", &timeline::picture_start(source.metadata()), "-i"]));
        args.push(self.path(source)?.into_os_string());
        args.extend(process::args(&["-filter_complex", &graph, "-map", "0:v:0", "-map", "[aout]", "-sn", "-dn", "-c:v", "copy"]));
        args.extend(process::args(REPORT));
        args.extend(sound.iter().map(Into::into));
        args.extend(output::container(format).iter().map(Into::into));
        args.extend(process::args(&["-fs", &quota.to_string()]));
        let (pin, path) = self.record(quota.checked_add(64 * 1024 * 1024).ok_or(VideoError::Limit)?)?;
        args.push(path.as_os_str().to_owned());
        self.encode(&args, &path, quota, None, (process::Unit::Micros, order.total_us()), cancel, deadline)?;
        check_deadline(deadline)?;
        let size = fs::metadata(&path).map_err(|_| VideoError::Io)?.len();
        if size == 0 || size > quota {
            return Err(VideoError::Limit);
        }
        let metadata = self.probe(&path, video.asset.mov, ColorPolicy::RequireDeclared, true, cancel, deadline)?;
        let before = video.asset.metadata();
        if metadata.audio.is_none() || metadata.frames != Some(u64::from(video.frames)) || (metadata.width, metadata.height) != (before.width, before.height) {
            self.status.explain(Some(unexpected(&metadata, u64::from(video.frames), (before.width, before.height))));
            return Err(VideoError::Process);
        }
        let asset = self.seal(pin, &path, (metadata, video.asset.mov), size, cancel, deadline)?;
        Ok(RenderedVideo { asset, frames: video.frames, bytes: size })
    }
}

/// `us` as seconds, for an option that takes them.
pub(super) fn plain_seconds(us: i128) -> String {
    let us = us.max(0);
    format!("{}.{:06}", us / 1_000_000, us % 1_000_000)
}

/// The filters that let through, for each of `times`, the first frame at or after it, as often as
/// there are times it is the first for. A frame is given the number of times that the frame before
/// it had already reached; kept at one a second, the last one with a number is that time's frame.
/// Times are compared as `-ss` does, to the nearest tick of the stream's clock.
fn at_times(times: &[u64], offset: i128) -> String {
    let reached: Vec<String> = times.iter().map(|t| format!("gt(PREV_INPTS*TB+TB/2\\,{})", plain_seconds(offset + i128::from(*t)))).collect();
    format!("setpts=({})/TB,fps=fps=1:round=near", reached.join("+"))
}

/// The times in `report`, a `seconds,flags` line a packet, of packets flagged as keyframes: from
/// the picture's start, inside the video, sorted. A line that makes no sense is passed over: these
/// only say where decoding is cheapest to begin.
fn parse_keyframes(report: &[u8], stream_start: i128, duration: u64) -> Vec<u64> {
    let mut times: Vec<u64> = report
        .split(|b| *b == b'\n')
        .filter_map(|line| {
            let (time, flags) = std::str::from_utf8(line).ok()?.trim().split_once(',')?;
            let time = probe::micros(time).ok()?.checked_sub(stream_start)?;
            flags.starts_with('K').then(|| u64::try_from(time).ok()).flatten().filter(|t| *t < duration)
        })
        .take(MAX_KEYFRAMES)
        .collect();
    times.sort_unstable();
    times.dedup();
    times
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyframes_are_read_from_the_report_and_nonsense_is_passed_over() {
        let report = b"5.000000,K__\n5.100000,___\n7.000000,K__\nN/A,K__\n6.0,K_D\r\n\xff,K\n99.0,K__\n4.0,K__\n,\n1e9,K\n";
        assert_eq!(parse_keyframes(report, 5_000_000, 10_000_000), vec![0, 1_000_000, 2_000_000]);
        assert!(parse_keyframes(b"", 0, 1).is_empty());
        assert!(parse_keyframes(b"1.0,K", i128::MIN, 1).is_empty());
    }

    #[test]
    fn a_batch_is_counted_from_the_streams_own_start() {
        let filter = at_times(&[0, 250_000], 1_500_000);
        assert_eq!(filter, "setpts=(gt(PREV_INPTS*TB+TB/2\\,1.500000)+gt(PREV_INPTS*TB+TB/2\\,1.750000))/TB,fps=fps=1:round=near");
    }
}
