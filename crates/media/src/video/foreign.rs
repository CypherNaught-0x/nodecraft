//! Reading what a video is that NodeCraft doesn't edit as it is, but FFmpeg can decode: enough to
//! name it for a person, and to convert it.
use super::hdr::Curve;
use super::probe::{micros, number, preflight_json, ratio, text};
use super::{Result, VideoError};
use serde_json::Value;

/// The longest side of a converted video, and the most pixels, as for any other video.
const LONGEST: u64 = 4096;
const MAX_SECONDS: i128 = 3600;

/// How the colors of a video become BT.709.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Colors {
    /// High dynamic range: tone-mapped with a table.
    Hdr(Curve),
    /// An ordinary range in other primaries, or more bits: the names FFmpeg's `colorspace` takes.
    Sdr { matrix: &'static str, primaries: &'static str, transfer: &'static str },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Foreign {
    /// What a person would call it: "10-bit HEVC in HDR (HLG)".
    pub name: String,
    pub stream: u32,
    /// Upright, with square pixels, even, and within what a video may measure.
    pub size: (u32, u32),
    /// How long the picture is; its file's length where it doesn't say, which may be longer.
    pub duration_us: u64,
    /// When the picture ends, from the start of the file: sound after it has nothing to go with.
    pub end_us: u64,
    pub fps: (u32, u32),
    pub colors: Colors,
    pub rgb: bool,
    pub full_range: bool,
    pub interlaced: bool,
    /// The sound stream to keep.
    pub audio: Option<u32>,
}

/// The codecs taken, with the names people know them by. FFmpeg reads many more; the rest are
/// refused as before.
fn codec(name: &str) -> Option<&'static str> {
    Some(match name {
        "hevc" => "HEVC",
        "av1" => "AV1",
        "prores" => "ProRes",
        "h264" => "H.264",
        "vp9" => "VP9",
        "vp8" => "VP8",
        "mpeg4" => "MPEG-4",
        "mpeg2video" => "MPEG-2",
        "mjpeg" => "Motion JPEG",
        "dnxhd" => "DNxHD",
        "cfhd" => "CineForm",
        "qtrle" => "QuickTime Animation",
        "ffv1" => "FFV1",
        _ => return None,
    })
}
/// Sound codecs FFmpeg decodes itself. A phone may add a spatial track it doesn't know after an
/// ordinary one, so the first of these is the one kept.
fn sound(name: &str) -> bool {
    name.starts_with("pcm_") || matches!(name, "aac" | "opus" | "vorbis" | "mp3" | "flac" | "ac3" | "eac3" | "alac" | "mp2")
}
/// The bits a channel of a pixel format has.
fn bits(format: &str) -> u32 {
    let format = format.trim_end_matches("le").trim_end_matches("be");
    let depth = format.rsplit_once('p').and_then(|(_, bits)| bits.parse().ok());
    depth.filter(|bits| (9..=16).contains(bits)).unwrap_or(8)
}
fn matrix(name: &str) -> Option<&'static str> {
    ["bt709", "fcc", "bt470bg", "smpte170m", "smpte240m", "ycgco", "bt2020nc"].into_iter().find(|n| *n == name)
}
fn primaries(name: &str) -> Option<&'static str> {
    ["bt709", "bt470m", "bt470bg", "smpte170m", "smpte240m", "film", "smpte431", "smpte432", "bt2020"].into_iter().find(|n| *n == name)
}
fn transfer(name: &str) -> Option<&'static str> {
    let known = ["bt709", "bt470m", "bt470bg", "smpte170m", "smpte240m", "linear", "iec61966-2-1", "bt2020-10", "bt2020-12"];
    known.into_iter().find(|n| *n == name)
}
fn colors(s: &Value, rgb: bool) -> Result<Colors> {
    let tag = |key| text(s, key).filter(|v| !matches!(*v, "unknown" | "unspecified" | "reserved"));
    match tag("color_transfer") {
        Some("smpte2084") => return Ok(Colors::Hdr(Curve::Pq)),
        Some("arib-std-b67") => return Ok(Colors::Hdr(Curve::Hlg)),
        _ => {}
    }
    // Untagged is BT.709, as it is for every other video here; untagged RGB is what screens show.
    let named = |key, names: fn(&str) -> Option<&'static str>, other| tag(key).map_or(Ok(other), |v| names(v).ok_or(VideoError::Unsupported));
    let matrix = if rgb { "bt709" } else { named("color_space", matrix, "bt709")? };
    let wide = matrix == "bt2020nc";
    Ok(Colors::Sdr {
        matrix,
        primaries: named("color_primaries", primaries, if wide { "bt2020" } else { "bt709" })?,
        transfer: named("color_transfer", transfer, if rgb { "iec61966-2-1" } else { "bt709" })?,
    })
}
/// The microseconds in "01:02:03.5".
fn clock(time: &str) -> Option<i128> {
    let (hours, rest) = time.split_once(':')?;
    let (minutes, seconds) = rest.split_once(':')?;
    let minutes = i128::from(hours.parse::<u16>().ok()?) * 60 + i128::from(minutes.parse::<u8>().ok()?);
    micros(seconds).ok().filter(|us| *us >= 0).map(|us| minutes * 60_000_000 + us)
}
/// The size to make a `width`×`height` picture whose pixels measure `sar`, turned on its side or not.
fn upright(width: u64, height: u64, sar: (u64, u64), sideways: bool) -> Result<(u32, u32)> {
    let wide = width.checked_mul(sar.0).ok_or(VideoError::Limit)? / sar.1.max(1);
    let (w, h) = if sideways { (height, wide) } else { (wide, height) };
    let (w, h) = (w.max(1), h.max(1));
    let longest = w.max(h);
    let side = |v: u64| {
        let v = if longest > LONGEST { v.checked_mul(LONGEST).ok_or(VideoError::Limit)? / longest } else { v };
        u32::try_from((v & !1).clamp(16, LONGEST)).map_err(|_| VideoError::Limit)
    };
    Ok((side(w)?, side(h)?))
}

pub(super) fn parse(bytes: &[u8]) -> Result<Foreign> {
    if bytes.len() > 262_144 {
        return Err(VideoError::Limit);
    }
    preflight_json(bytes)?;
    let v: Value = serde_json::from_slice(bytes).map_err(|_| VideoError::InvalidMetadata)?;
    let streams = v.get("streams").and_then(Value::as_array).ok_or(VideoError::InvalidMetadata)?;
    let s = streams.iter().find(|s| text(s, "codec_type") == Some("video")).ok_or(VideoError::Unsupported)?;
    let codec = text(s, "codec_name").and_then(codec).ok_or(VideoError::Unsupported)?;
    let pixels = text(s, "pix_fmt").filter(|f| f.len() <= 32).ok_or(VideoError::Unsupported)?;
    let side: &[Value] = s.get("side_data_list").and_then(Value::as_array).map_or(&[], Vec::as_slice);
    // Dolby Vision's own colors, with nothing under them an ordinary decoder can show.
    if side.iter().any(|d| d.get("dv_profile").and_then(Value::as_u64) == Some(5)) {
        return Err(VideoError::Unsupported);
    }
    let (width, height) = (number(s, "width")?, number(s, "height")?);
    if width == 0 || height == 0 || width > 8192 || height > 8192 {
        return Err(VideoError::Limit);
    }
    let sar = text(s, "sample_aspect_ratio").and_then(|r| ratio(r, ':', 65_535).ok()).unwrap_or((1, 1));
    let turn = side.iter().find_map(|d| d.get("rotation").and_then(Value::as_i64)).unwrap_or(0);
    let format = v.get("format").unwrap_or(&Value::Null);
    // How long after the file's start the picture comes in. Its own length leaves that out, the file's doesn't.
    let start = |of: &Value| text(of, "start_time").and_then(|t| micros(t).ok()).filter(|t| t.abs() <= MAX_SECONDS * 1_000_000);
    let lead = start(s).zip(start(format)).map_or(0, |(picture, file)| (picture - file).max(0));
    let duration = match text(s, "duration").and_then(|d| micros(d).ok()) {
        Some(duration) => duration,
        // A Matroska file says how long all of it is, and usually its picture in a tag, which some
        // writers count from the start of the file as well.
        None => {
            let file = micros(text(format, "duration").ok_or(VideoError::Unsupported)?)?.saturating_sub(lead);
            s.get("tags").and_then(|tags| clock(text(tags, "DURATION")?)).filter(|own| *own > 0).map_or(file, |own| own.min(file))
        }
    };
    if duration <= 0 || duration > MAX_SECONDS * 1_000_000 {
        return Err(VideoError::Limit);
    }
    let rgb = ["gbr", "rgb", "bgr", "argb", "abgr"].iter().any(|order| pixels.starts_with(order));
    let colors = colors(s, rgb)?;
    let interlaced = matches!(text(s, "field_order"), Some("tt" | "bb" | "tb" | "bt"));
    let depth = match bits(pixels) {
        8 => String::new(),
        bits => format!("{bits}-bit "),
    };
    let hdr = match colors {
        Colors::Hdr(Curve::Pq) => " in HDR (PQ)",
        Colors::Hdr(Curve::Hlg) => " in HDR (HLG)",
        Colors::Sdr { .. } => "",
    };
    let interlaced_name = if interlaced { "interlaced " } else { "" };
    let mut name = format!("{interlaced_name}{depth}{codec}{hdr}");
    // Of a codec that is edited, so say what else it is that isn't.
    if matches!(name.as_str(), "H.264" | "VP8" | "VP9") {
        name = if rgb {
            format!("RGB {name}")
        } else if width.max(height) > LONGEST || width * height > LONGEST * LONGEST || width % 2 == 1 || height % 2 == 1 {
            format!("{width}×{height} {name}")
        } else {
            format!("{name} in an unusual form")
        };
    }
    let fps = text(s, "avg_frame_rate").and_then(|r| ratio(r, '/', 1_000_000_000).ok()).unwrap_or((30, 1));
    let index = |s: &Value| number(s, "index").ok().and_then(|i| u32::try_from(i).ok());
    Ok(Foreign {
        name,
        stream: index(s).ok_or(VideoError::InvalidMetadata)?,
        size: upright(width, height, sar, turn.rem_euclid(180) == 90)?,
        duration_us: u64::try_from(duration).map_err(|_| VideoError::InvalidMetadata)?,
        end_us: u64::try_from(duration.saturating_add(lead)).map_err(|_| VideoError::InvalidMetadata)?,
        fps: (u32::try_from(fps.0.div_ceil(fps.1)).unwrap_or(120).clamp(1, 240), 1),
        colors,
        rgb,
        full_range: rgb || pixels.starts_with("yuvj") || text(s, "color_range") == Some("pc"),
        interlaced,
        audio: streams.iter().filter(|s| text(s, "codec_type") == Some("audio")).find(|s| text(s, "codec_name").is_some_and(sound)).and_then(index),
    })
}

/// The filter that ends the sound of `video` with its picture. A recorder may keep the microphone on
/// for seconds longer, which would make the converted video that much longer than the original.
pub(super) fn sound_filter(video: &Foreign) -> String {
    format!("atrim=end={}.{:06}", video.end_us / 1_000_000, video.end_us % 1_000_000)
}

/// The filters that make `video` an ordinary BT.709 picture of its size. `table` is the file with
/// the colors of an HDR one.
pub(super) fn filter(video: &Foreign, table: Option<&str>) -> String {
    let (w, h) = video.size;
    let range = if video.full_range { "pc" } else { "tv" };
    let deinterlace = if video.interlaced { "bwdif=mode=send_frame:deint=all," } else { "" };
    let colors = match &video.colors {
        Colors::Sdr { matrix, primaries, transfer } => format!(
            "scale=w={w}:h={h}:flags=bicubic:in_range={range}:out_range=tv{},format=yuv420p10le,\
             colorspace=ispace={matrix}:iprimaries={primaries}:itrc={transfer}:irange=tv:all=bt709:range=tv:format=yuv420p:dither=fsb",
            if video.rgb { ":out_color_matrix=bt709" } else { "" }
        ),
        Colors::Hdr(_) => format!(
            "scale=w={w}:h={h}:flags=bicubic:in_color_matrix=bt2020:in_range={range}:out_range=pc,format=gbrp16le,\
             lut3d=file={}:interp=tetrahedral,scale=flags=bicubic:out_color_matrix=bt709:out_range=tv,format=yuv420p",
            table.unwrap_or_default()
        ),
    };
    format!("{deinterlace}{colors},setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709,setsar=1")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn video(change: Value) -> Result<Foreign> {
        let mut stream = json!({"index": 0, "codec_type": "video", "codec_name": "hevc", "pix_fmt": "yuv420p10le", "width": 3840, "height": 2160,
            "color_space": "bt2020nc", "color_primaries": "bt2020", "color_transfer": "arib-std-b67", "color_range": "tv", "field_order": "progressive",
            "sample_aspect_ratio": "1:1", "avg_frame_rate": "30000/1001", "duration": "2.5"});
        for (key, value) in change.as_object().unwrap() {
            stream[key] = value.clone();
        }
        let sounds = json!([{"index": 1, "codec_type": "audio", "codec_name": "apac"}, {"index": 2, "codec_type": "audio", "codec_name": "aac"}]);
        let streams: Vec<Value> = std::iter::once(stream).chain(sounds.as_array().unwrap().iter().cloned()).collect();
        parse(&serde_json::to_vec(&json!({"streams": streams, "format": {"start_time": "0", "duration": "2.6"}})).unwrap())
    }

    #[test]
    fn a_video_is_named_as_a_person_would() {
        let named = |change| video(change).map(|v| v.name);
        let plain = |codec: &str, format: &str| json!({"codec_name": codec, "pix_fmt": format, "color_space": "bt709", "color_primaries": "bt709", "color_transfer": "bt709"});
        assert_eq!(named(json!({})).unwrap(), "10-bit HEVC in HDR (HLG)");
        assert_eq!(named(json!({"codec_name": "av1", "color_transfer": "smpte2084"})).unwrap(), "10-bit AV1 in HDR (PQ)");
        for (codec, format, name) in [
            ("hevc", "yuv420p", "HEVC"),
            ("av1", "yuv420p", "AV1"),
            ("prores", "yuv422p10le", "10-bit ProRes"),
            ("prores", "yuva444p12le", "12-bit ProRes"),
            ("h264", "yuv420p10le", "10-bit H.264"),
            ("vp9", "gbrp", "RGB VP9"),
            ("h264", "yuv420p", "H.264 in an unusual form"),
        ] {
            assert_eq!(named(plain(codec, format)).unwrap(), name);
        }
        let mut interlaced = plain("h264", "yuv420p");
        interlaced["field_order"] = "tt".into();
        assert_eq!(named(interlaced).unwrap(), "interlaced H.264");
        let mut large = plain("h264", "yuv420p");
        large["width"] = 5120.into();
        assert_eq!(named(large).unwrap(), "5120×2160 H.264");
    }

    #[test]
    fn what_cannot_be_converted_is_refused_and_nothing_read_from_a_file_is_trusted() {
        for change in [
            json!({"codec_name": "wmv3"}),
            json!({"codec_name": "x\"y"}),
            json!({"pix_fmt": null}),
            json!({"color_transfer": "log"}),
            json!({"width": 0}),
            json!({"height": 9000}),
            json!({"duration": "4000"}),
            json!({"duration": "0"}),
            json!({"side_data_list": [{"dv_profile": 5}]}),
        ] {
            assert!(video(change.clone()).is_err(), "{change}");
        }
        assert!(parse(b"{}").is_err() && parse(b"").is_err() && parse(&vec![b' '; 300_000]).is_err());
        // Odd numbers that don't matter to a conversion are put right instead.
        let odd = video(json!({"sample_aspect_ratio": "0:1", "avg_frame_rate": "0/0", "duration": "x", "side_data_list": [{"rotation": i64::MIN}]})).unwrap();
        assert_eq!((odd.size, odd.fps, odd.duration_us), ((3840, 2160), (30, 1), 2_600_000));
    }

    /// A Matroska file only says how long all of it is, from its start; a QuickTime one has the
    /// picture's own length.
    #[test]
    fn a_picture_that_starts_late_is_as_long_as_it_is_and_the_sound_ends_with_it() {
        let times = |change| video(change).map(|v| (v.duration_us, v.end_us, sound_filter(&v)));
        assert_eq!(times(json!({"start_time": "1.5"})).unwrap(), (2_500_000, 4_000_000, "atrim=end=4.000000".to_owned()));
        assert_eq!(times(json!({"start_time": "1.5", "duration": null})).unwrap(), (1_100_000, 2_600_000, "atrim=end=2.600000".to_owned()));
        assert_eq!(times(json!({})).unwrap().1, 2_500_000);
        // Its tag says so when something else in the file is longer, and nothing else it says is taken.
        let tagged = |tag: &str| times(json!({"start_time": "0.5", "duration": null, "tags": {"DURATION": tag}})).unwrap();
        assert_eq!((tagged("00:00:01.250000000").0, tagged("00:00:01.250000000").1), (1_250_000, 1_750_000));
        for tag in ["00:01:00.0", "99999:00:00", "00:00:-1", "00:00:00", "1.5", "a:b:c", "é:é:é"] {
            assert_eq!(tagged(tag).0, 2_100_000, "{tag}");
        }
        // A start that can't be is no start, and one after the end leaves no picture.
        for start in ["-3", "x", "99999999999", ""] {
            assert_eq!(times(json!({"start_time": start})).unwrap().1, 2_500_000, "{start}");
        }
        assert_eq!(times(json!({"start_time": "3", "duration": null})), Err(VideoError::Limit));
    }

    #[test]
    fn the_result_is_upright_square_even_and_not_too_large() {
        let size = |change| video(change).unwrap().size;
        assert_eq!(size(json!({"side_data_list": [{"rotation": -90}]})), (2160, 3840));
        assert_eq!(size(json!({"width": 7680, "height": 4320})), (4096, 2304));
        assert_eq!(size(json!({"width": 1440, "height": 1080, "sample_aspect_ratio": "4:3"})), (1920, 1080));
        assert_eq!(size(json!({"width": 641, "height": 1})), (640, 16));
        assert_eq!(video(json!({})).unwrap().audio, Some(2), "the ordinary track, not the spatial one before it");
    }

    #[test]
    fn colors_go_through_a_table_or_the_colorspace_filter() {
        let hdr = filter(&video(json!({})).unwrap(), Some("asset-7.cube"));
        assert!(hdr.contains("lut3d=file=asset-7.cube") && hdr.contains("in_color_matrix=bt2020:in_range=tv"), "{hdr}");
        let phone = json!({"color_space": "bt709", "color_primaries": "smpte432", "color_transfer": "bt709", "color_range": "pc", "field_order": "bb"});
        let phone = filter(&video(phone).unwrap(), None);
        assert!(phone.starts_with("bwdif=") && phone.contains("in_range=pc:out_range=tv,") && phone.contains("iprimaries=smpte432"), "{phone}");
    }
}
