//! Listening to a staged sound: its waveform, and decoded stretches of it to play.
use super::*;

/// The most mono samples a waveform decode keeps: 32 MiB of 16-bit samples.
const MAX_WAVEFORM_SAMPLES: u64 = 16 * 1024 * 1024;
/// The rate a waveform is decoded at, when the sound is short enough to allow it.
const WAVEFORM_RATE: u64 = 8_000;
/// Below this a waveform would miss too much; the sound's too long for one.
const MIN_WAVEFORM_RATE: u64 = 1_000;
/// The most `ffmpeg -h` answers remembered.
const MAX_PRESENT: usize = 64;
const PCM_FRAME_BYTES: usize = 2 * PCM_CHANNELS as usize;

impl VideoService {
    /// The loudest sample in each of `buckets` equal slices of `asset`.
    pub fn waveform(&self, asset: &AudioAsset, buckets: usize) -> Result<VideoJob<Waveform>> {
        self.check_pin(&asset.pin)?;
        if buckets == 0 || buckets > MAX_WAVEFORM_BUCKETS {
            return Err(VideoError::Invalid);
        }
        let rate = waveform_rate(asset.metadata.duration_us)?;
        // Decoding is quick, but an hour of a heavy codec on a slow machine takes a while.
        let budget = Duration::from_secs(30u64.saturating_add(asset.metadata.duration_us / 30_000_000));
        let asset = asset.clone();
        self.submit(budget, move |ctx, c, deadline| ctx.waveform(&asset, buckets, rate, c, deadline))
    }

    /// `length_us` of `asset` from `start_us`, decoded to [`PCM_RATE`] stereo: shorter (or
    /// empty) where the sound ends first.
    pub fn pcm(&self, asset: &AudioAsset, start_us: u64, length_us: u64) -> Result<VideoJob<PcmChunk>> {
        self.check_pin(&asset.pin)?;
        let frames = pcm_frames(length_us)?;
        let asset = asset.clone();
        self.submit(Duration::from_secs(10), move |ctx, c, deadline| ctx.pcm(&asset, start_us, length_us, frames, c, deadline))
    }
}

impl Context {
    fn waveform(&mut self, asset: &AudioAsset, buckets: usize, rate: u64, cancel: &Arc<AtomicBool>, deadline: Instant) -> Result<Waveform> {
        self.can_decode(asset, cancel, deadline)?;
        let expected = expected_samples(asset.metadata.duration_us, rate);
        // A little over what its length says, for sounds that run long; refused beyond.
        let shift = silent_samples(asset.metadata.lead, rate);
        let left_out = if shift < 0 { shift.unsigned_abs() } else { 0 };
        let cap = usize::try_from(expected.saturating_add(left_out).saturating_add(rate).saturating_mul(2)).map_err(|_| VideoError::Limit)?;
        let path = self.pin_path(&asset.pin)?;
        let args = waveform_args(asset.demuxer, &asset.metadata, &path, rate);
        let tool = self.config.tools.ffmpeg.clone();
        let bytes = self.run(&tool, &args, None, cap, cancel, deadline)?;
        check_deadline(deadline)?;
        peaks(&bytes, buckets, expected, shift)
    }

    fn pcm(&mut self, asset: &AudioAsset, start_us: u64, length_us: u64, frames: usize, cancel: &Arc<AtomicBool>, deadline: Instant) -> Result<PcmChunk> {
        // A VBR container's reported duration can be an underestimate. Probe decoded EOF,
        // within the same one-hour bound as accepted sound metadata, instead of truncating it.
        if start_us >= MAX_AUDIO_DURATION_US {
            return Ok(PcmChunk::new(start_us, Arc::from(Vec::new())));
        }
        self.can_decode(asset, cancel, deadline)?;
        let bytes = frames.checked_mul(PCM_FRAME_BYTES).ok_or(VideoError::Limit)?;
        let part = placed(asset.metadata.lead, start_us, length_us);
        if part.length_us == 0 {
            return Ok(PcmChunk::new(start_us, pcm_samples(&[], frames, frames)?));
        }
        let silent = usize::try_from(expected_samples(part.silence_us, u64::from(PCM_RATE))).map_err(|_| VideoError::Limit)?;
        // A few frames of slack: resampling may round up.
        let cap = bytes.checked_add(64 * PCM_FRAME_BYTES).ok_or(VideoError::Limit)?;
        let path = self.pin_path(&asset.pin)?;
        let args = pcm_args(asset.demuxer, &asset.metadata, &path, part.from_us, part.length_us);
        let tool = self.config.tools.ffmpeg.clone();
        let out = self.run(&tool, &args, None, cap, cancel, deadline)?;
        check_deadline(deadline)?;
        Ok(PcmChunk::new(start_us, pcm_samples(&out, silent, frames)?))
    }

    /// Refuses a sound the configured ffmpeg can't open or decode.
    fn can_decode(&mut self, asset: &AudioAsset, cancel: &Arc<AtomicBool>, deadline: Instant) -> Result<()> {
        let tool = self.config.tools.ffmpeg.clone();
        let (demuxer, codec) = (asset.demuxer, asset.metadata.codec);
        let mut needs = vec![(format!("demuxer={demuxer}"), format!("Demuxer {demuxer}")), (format!("decoder={codec}"), format!("Decoder {codec}"))];
        if asset.metadata.channels == 1 {
            needs.push(("filter=pan".to_owned(), "Filter pan".to_owned()));
        }
        for (topic, required) in needs {
            if self.present.lock().is_ok_and(|present| present.contains(&topic)) {
                continue;
            }
            let reply = self.run(&tool, &process::args(&["-hide_banner", "-h", &topic]), None, 65536, cancel, deadline)?;
            if !reply.windows(required.len()).any(|b| b == required.as_bytes()) {
                return Err(VideoError::Unsupported);
            }
            // Codec and demuxer names are few, but keep the set small whatever comes in.
            if let Ok(mut present) = self.present.lock()
                && present.len() < MAX_PRESENT
            {
                present.insert(topic);
            }
        }
        Ok(())
    }
}

/// The rate to decode a waveform of a `duration_us` sound at: as high as fits the sample cap.
pub(super) fn waveform_rate(duration_us: u64) -> Result<u64> {
    if duration_us > MAX_WAVEFORM_US {
        return Err(VideoError::Limit);
    }
    let seconds = duration_us.div_ceil(1_000_000).max(1);
    let rate = (MAX_WAVEFORM_SAMPLES / seconds).min(WAVEFORM_RATE);
    if rate < MIN_WAVEFORM_RATE { Err(VideoError::Limit) } else { Ok(rate) }
}

/// How many samples at `rate` a `duration_us` sound has.
fn expected_samples(duration_us: u64, rate: u64) -> u64 {
    u64::try_from(u128::from(duration_us).saturating_mul(u128::from(rate)) / 1_000_000).unwrap_or(u64::MAX)
}

/// The stereo frames in `length_us` at [`PCM_RATE`], refusing an empty or overlong request.
pub(super) fn pcm_frames(length_us: u64) -> Result<usize> {
    if length_us == 0 || length_us > MAX_PCM_US {
        return Err(VideoError::Invalid);
    }
    let frames = expected_samples(length_us, u64::from(PCM_RATE)).max(1);
    usize::try_from(frames).map_err(|_| VideoError::Limit)
}

/// What to read of a sound for a stretch of its own clock: silence first, then `length_us` of the
/// file's sound from `from_us` into it.
#[derive(Debug, PartialEq, Eq)]
struct Part {
    silence_us: u64,
    from_us: u64,
    length_us: u64,
}
/// Where the stretch of `length_us` from `start_us` is in a sound that starts `lead` after its clock.
fn placed(lead: i64, start_us: u64, length_us: u64) -> Part {
    let early = u64::try_from(lead).unwrap_or(0);
    let silence_us = early.saturating_sub(start_us).min(length_us);
    let from_us = if lead < 0 { start_us.saturating_add(lead.unsigned_abs()) } else { start_us.saturating_sub(early) };
    Part { silence_us, from_us, length_us: length_us.saturating_sub(silence_us) }
}
/// How many samples at `rate` of silence a sound starts with, or of its own to leave out (negative).
fn silent_samples(lead: i64, rate: u64) -> i64 {
    let samples = i64::try_from(expected_samples(lead.unsigned_abs(), rate)).unwrap_or(i64::MAX);
    if lead < 0 { samples.saturating_neg() } else { samples }
}

/// Where `start_us` into the sound is, in seconds from the file's start.
fn seek(m: &AudioMetadata, start_us: u64) -> String {
    let offset = u64::try_from(m.stream_start.saturating_sub(m.format_start)).unwrap_or(0);
    seconds(offset.saturating_add(start_us))
}

fn seconds(us: u64) -> String {
    format!("{}.{:06}", us / 1_000_000, us % 1_000_000)
}

fn common_args(demuxer: &'static str) -> Vec<std::ffi::OsString> {
    let mut args = process::args(&["-hide_banner", "-loglevel", "error", "-nostdin", "-max_alloc", "134217728"]);
    args.extend(probe::audio_input_args(demuxer));
    args
}

fn output_args(m: &AudioMetadata, channels: &[&str], rate: &str) -> Vec<std::ffi::OsString> {
    let map = format!("0:{}", m.stream);
    let mut args = process::args(&["-map", &map, "-vn", "-sn", "-dn"]);
    args.extend(process::args(channels));
    args.extend(process::args(&["-ar", rate, "-c:a", "pcm_s16le", "-f", "s16le", "pipe:1"]));
    args
}

pub(super) fn waveform_args(demuxer: &'static str, m: &AudioMetadata, path: &Path, rate: u64) -> Vec<std::ffi::OsString> {
    let mut args = common_args(demuxer);
    args.extend(process::args(&["-i"]));
    args.push(path.as_os_str().to_owned());
    // A pause in the sound is silence, at the waveform's own low rate: `aresample` holds what it
    // makes in memory, and that rate keeps a whole sound within it.
    let filled = format!("aresample={rate},aformat=channel_layouts=mono,aresample={rate}:async=1");
    args.extend(output_args(m, &["-af", &filled, "-ac", "1"], &rate.to_string()));
    args
}

pub(super) fn pcm_args(demuxer: &'static str, m: &AudioMetadata, path: &Path, start_us: u64, length_us: u64) -> Vec<std::ffi::OsString> {
    let mut args = common_args(demuxer);
    // Seeking an audio input decodes from just before and drops samples up to the time.
    args.extend(process::args(&["-ss", &seek(m, start_us), "-i"]));
    args.push(path.as_os_str().to_owned());
    args.extend(process::args(&["-t", &seconds(length_us)]));
    // A pause in the sound is silence, but no more than was asked for: whatever comes after the
    // stretch is moved to its end, where it is cut off, so a long pause isn't made in memory.
    let end = expected_samples(length_us, u64::from(PCM_RATE));
    let filled = format!("aresample={PCM_RATE},asetpts=min(PTS\\,{end}),aresample={PCM_RATE}:async=1:first_pts=0");
    // FFmpeg's own upmix plays a mono sound 3 dB quieter on each side: copy it to both instead.
    if m.channels == 1 {
        args.extend(output_args(m, &["-af", &format!("{filled},pan=stereo|c0=c0|c1=c0")], &PCM_RATE.to_string()));
    } else {
        args.extend(output_args(m, &["-af", &filled, "-ac", "2"], &PCM_RATE.to_string()));
    }
    args
}

/// The peak of each of `buckets` slices of mono s16le `bytes`, laid over at least
/// `expected` samples: a sound that decodes short leaves its last slices silent. The first sample
/// goes `shift` samples in, and those that would go before the start are left out.
pub(super) fn peaks(bytes: &[u8], buckets: usize, expected: u64, shift: i64) -> Result<Waveform> {
    if buckets == 0 || buckets > MAX_WAVEFORM_BUCKETS {
        return Err(VideoError::Invalid);
    }
    let mut peaks = vec![0u8; buckets];
    let count = u64::try_from(bytes.len() / 2).map_err(|_| VideoError::Limit)?;
    let total = count.saturating_add_signed(shift).max(expected).max(1);
    let slices = u64::try_from(buckets).map_err(|_| VideoError::Limit)?;
    for (i, sample) in (0u64..).zip(bytes.as_chunks::<2>().0) {
        let Some(i) = i.checked_add_signed(shift) else { continue };
        let level = loudness(i16::from_le_bytes(*sample));
        let bucket = usize::try_from(u128::from(i).saturating_mul(u128::from(slices)) / u128::from(total)).unwrap_or(usize::MAX);
        if let Some(peak) = peaks.get_mut(bucket) {
            *peak = (*peak).max(level);
        }
    }
    Ok(Waveform { peaks })
}

/// A sample's distance from silence, from 0 to 255; any sound at all is at least 1.
fn loudness(sample: i16) -> u8 {
    let level = u32::from(sample.unsigned_abs());
    u8::try_from((level * 255).div_ceil(32768)).unwrap_or(u8::MAX)
}

/// `silent` frames of silence and then the whole frames of s16le stereo `bytes`, no more than
/// `frames` in all.
pub(super) fn pcm_samples(bytes: &[u8], silent: usize, frames: usize) -> Result<Arc<[i16]>> {
    let silent = silent.min(frames);
    let whole = (bytes.len() / PCM_FRAME_BYTES).min(frames.saturating_sub(silent));
    let used = bytes.get(..whole.saturating_mul(PCM_FRAME_BYTES)).ok_or(VideoError::Process)?;
    let quiet = silent.saturating_mul(usize::from(PCM_CHANNELS));
    let mut samples = Vec::new();
    samples.try_reserve_exact(quiet.saturating_add(used.len() / 2)).map_err(|_| VideoError::Limit)?;
    samples.resize(quiet, 0);
    samples.extend(used.as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s)));
    Ok(Arc::from(samples))
}

#[cfg(test)]
mod tests;
