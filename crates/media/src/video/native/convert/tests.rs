use super::super::tests::{service, wait};
use super::*;
use crate::video::FrameRequest;

/// A second of `picture` with a tone, encoded as `args` say, in a file ending in `suffix`.
fn clip(picture: &str, args: &[&str], suffix: &str) -> Arc<[u8]> {
    made(&[&["-f", "lavfi", "-i", picture, "-f", "lavfi", "-i", "sine=duration=1", "-shortest"], args].concat(), suffix)
}
/// What FFmpeg makes with `args`, in a file ending in `suffix`.
fn made(args: &[&str], suffix: &str) -> Arc<[u8]> {
    let id = SERVICE_ID.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("nodecraft-foreign-{}-{id}{suffix}", std::process::id()));
    let tool = crate::video_test_tool("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap();
    let output = std::process::Command::new(tool).args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]).args(args).arg(&path).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let bytes = fs::read(&path).unwrap();
    fs::remove_file(path).unwrap();
    bytes.into()
}
const BT709: &[&str] = &["-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709", "-color_range", "tv"];
fn x265<'a>(params: &'a str, tag: &'a str) -> Vec<&'a str> {
    vec!["-c:v", "libx265", "-preset", "ultrafast", "-x265-params", params, "-tag:v", tag, "-c:a", "aac"]
}
/// What an import says `bytes` are, then the converted video and the pixel in the middle of it.
fn converted(service: &VideoService, bytes: &Arc<[u8]>) -> (String, RenderedVideo, [u8; 4]) {
    let Ok(mut import) = service.import(Arc::clone(bytes), ColorPolicy::default()) else { panic!("not taken") };
    assert_eq!(wait(&mut import).err(), Some(VideoError::NeedsConversion));
    let name = import.detail().unwrap();
    let Ok(mut job) = service.import_foreign(Arc::clone(bytes)) else { panic!("not taken") };
    let foreign = wait(&mut job).unwrap();
    assert_eq!(foreign.name(), name);
    let mut job = service.convert(&foreign, Quality::Standard).unwrap();
    let video = wait(&mut job).unwrap_or_else(|e| panic!("{name}: {e} {:?}", job.detail()));
    assert_eq!(video.asset().metadata().has_audio(), foreign.has_audio());
    let pixel = middle(service, video.asset());
    (name, video, pixel)
}
fn middle(service: &VideoService, video: &VideoAsset) -> [u8; 4] {
    let (w, h) = (video.metadata().width, video.metadata().height);
    let frame = wait(&mut service.frame(video, FrameRequest::new(200_000, w, h).unwrap()).unwrap()).unwrap();
    let middle = usize::try_from((h / 2 * w + w / 2) * 4).unwrap();
    frame.pixels()[middle..middle + 4].try_into().unwrap()
}
fn near(pixel: [u8; 4], wanted: [u8; 4], tolerance: u8) {
    assert!(pixel.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= tolerance), "{pixel:?} instead of {wanted:?}");
}

#[test]
#[ignore = "requires explicitly configured user-installed tools; no download"]
fn ordinary_videos_keep_their_colors_whatever_their_codec() {
    let service = service();
    let color = "color=0x4080c0:size=320x180:rate=30:duration=1,scale=out_color_matrix=bt709:out_range=tv,setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709";
    // The same picture in a video that is taken as it is.
    let h264 = [&["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"], BT709].concat();
    let Ok(mut plain) = service.import(clip(color, &h264, ".mp4"), ColorPolicy::RequireDeclared) else { panic!("not taken") };
    let wanted_color = middle(&service, &wait(&mut plain).unwrap());
    let hevc = x265("log-level=error", "hvc1");
    for (codec, format, suffix, wanted) in [
        (hevc.as_slice(), "yuv420p", ".mp4", "HEVC"),
        (&["-c:v", "libsvtav1", "-preset", "12", "-c:a", "libopus"], "yuv420p10le", ".webm", "10-bit AV1"),
        (&["-c:v", "prores_ks", "-profile:v", "2", "-c:a", "pcm_s16le"], "yuv422p10le", ".mov", "10-bit ProRes"),
        (&["-c:v", "prores_ks", "-profile:v", "4", "-c:a", "pcm_s16le"], "yuva444p10le", ".mov", "10-bit ProRes"),
        (&["-c:v", "libvpx-vp9", "-deadline", "realtime", "-c:a", "libopus"], "yuv420p10le", ".webm", "10-bit VP9"),
    ] {
        let args: Vec<_> = codec.iter().chain(&["-pix_fmt", format]).chain(BT709).copied().collect();
        let (name, video, pixel) = converted(&service, &clip(color, &args, suffix));
        // FFmpeg reads 4444 ProRes as 12 bits whatever it was written from.
        assert!(name == wanted || (format.starts_with("yuva") && name == "12-bit ProRes"), "{name}");
        assert_eq!((video.asset().metadata().width, video.asset().metadata().height, video.frames()), (320, 180, 30), "{name}");
        assert!(video.asset().metadata().duration_us.abs_diff(1_000_000) < 40_000, "{name}");
        near(pixel, wanted_color, 3);
        // What came out is taken as it is.
        let bytes = wait(&mut service.read_chunk(video.asset(), 0, usize::try_from(video.bytes()).unwrap()).unwrap()).unwrap();
        let Ok(mut again) = service.import(bytes.bytes().into(), ColorPolicy::RequireDeclared) else { panic!("not taken") };
        wait(&mut again).unwrap();
    }
    let (name, _, pixel) = converted(
        &service,
        &clip(
            "color=0x4080c0:size=320x180:rate=30:duration=1",
            &["-pix_fmt", "gbrp", "-c:v", "libvpx-vp9", "-lossless", "1", "-deadline", "realtime"],
            ".webm",
        ),
    );
    assert_eq!(name, "RGB VP9");
    // Its numbers are the screen's own.
    near(pixel, [0x40, 0x80, 0xc0, 255], 4);
}

#[test]
#[ignore = "requires explicitly configured user-installed tools; no download"]
fn hdr_is_shown_as_an_ordinary_screen_would() {
    let service = service();
    // A grey of this much of the curve, in 10-bit video levels.
    let grey = |value: f64| format!("color=gray:size=320x180:rate=30:duration=1,format=yuv420p10le,lutyuv=y={}:u=512:v=512", (64.0 + 876.0 * value).round());
    let convert = |transfer: &str, value: f64| {
        let params = format!("log-level=error:colorprim=bt2020:transfer={transfer}:colormatrix=bt2020nc:range=limited");
        let mut args = x265(&params, "hvc1");
        args.extend(["-pix_fmt", "yuv420p10le", "-color_primaries", "bt2020", "-color_trc", transfer, "-colorspace", "bt2020nc", "-color_range", "tv"]);
        let (name, _, pixel) = converted(&service, &clip(&grey(value), &args, ".mov"));
        assert!(pixel[..3].iter().all(|v| v.abs_diff(pixel[0]) <= 3), "grey stays grey: {pixel:?}");
        (name, pixel[0])
    };
    // The reference white of both (203 cd/m²) is close to white, their darkest is black, and their brightest is white.
    for (transfer, name, white) in [("smpte2084", "10-bit HEVC in HDR (PQ)", 0.58), ("arib-std-b67", "10-bit HEVC in HDR (HLG)", 0.75)] {
        let (found, shown) = convert(transfer, white);
        assert_eq!(found, name);
        assert!((215..=252).contains(&shown), "{name}: white is {shown}");
        assert!(convert(transfer, 0.0).1 <= 2 && convert(transfer, 1.0).1 >= 252, "{name}");
        let (_, middle) = convert(transfer, white * 0.65);
        assert!((60..190).contains(&middle), "{name}: a darker grey is {middle}");
    }
}

#[test]
#[ignore = "requires explicitly configured user-installed tools; no download"]
fn turned_interlaced_odd_and_oblong_videos_come_out_upright_and_whole() {
    let service = service();
    let half = "color=red:size=320x180:rate=30:duration=1,drawbox=x=160:w=160:h=180:color=blue:t=fill";
    let id = SERVICE_ID.fetch_add(1, Ordering::Relaxed);
    let (from, to) = (
        std::env::temp_dir().join(format!("nodecraft-turn-{id}-{}-a.mp4", std::process::id())),
        std::env::temp_dir().join(format!("nodecraft-turn-{id}-{}-b.mp4", std::process::id())),
    );
    fs::write(&from, clip(half, &[x265("log-level=error", "hvc1").as_slice(), BT709].concat(), ".mp4")).unwrap();
    let tool = crate::video_test_tool("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap();
    let turned = std::process::Command::new(tool)
        .args(["-v", "error", "-y", "-display_rotation", "90", "-i"])
        .arg(&from)
        .args(["-c", "copy"])
        .arg(&to)
        .status()
        .unwrap();
    assert!(turned.success());
    let bytes: Arc<[u8]> = fs::read(&to).unwrap().into();
    fs::remove_file(from).unwrap();
    fs::remove_file(to).unwrap();
    let (_, video, _) = converted(&service, &bytes);
    assert_eq!((video.asset().metadata().width, video.asset().metadata().height), (180, 320));
    let frame = wait(&mut service.frame(video.asset(), FrameRequest::new(0, 180, 320).unwrap()).unwrap()).unwrap();
    let at = |y: usize| frame.pixels()[(y * 180 + 90) * 4..][..3].to_vec();
    let (top, bottom) = (at(40), at(280));
    assert!(top[2] > 200 && bottom[0] > 200, "turned counterclockwise: {top:?} above {bottom:?}");

    let interlaced =
        [&["-vf", "setfield=tff", "-c:v", "libx264", "-preset", "ultrafast", "-flags", "+ildct+ilme", "-pix_fmt", "yuv420p", "-c:a", "aac"], BT709].concat();
    let (name, video, _) = converted(&service, &clip(half, &interlaced, ".mp4"));
    assert_eq!((name.as_str(), video.frames()), ("interlaced H.264", 30));

    let odd = [&["-vf", "scale=321:181,setsar=1", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv444p", "-an"], BT709].concat();
    let (name, video, _) = converted(&service, &clip(half, &odd, ".mp4"));
    assert_eq!((name.as_str(), video.asset().metadata().width, video.asset().metadata().height), ("321×181 H.264", 320, 180));
}

/// The sound and the picture of a file seldom end together, and in some they don't start together.
#[test]
#[ignore = "requires explicitly configured user-installed tools; no download"]
fn a_video_is_whole_whatever_its_sound_does() {
    let service = service();
    let (picture, long, short) = ("testsrc2=size=320x180:rate=30:duration=3", "sine=duration=6", "sine=duration=1");
    let hevc = [x265("log-level=error", "hvc1").as_slice(), BT709, &["-pix_fmt", "yuv420p"]].concat();
    let inputs = |sound| ["-f", "lavfi", "-i", picture, "-f", "lavfi", "-i", sound];
    let late = |sound| [&["-itsoffset", "2"], &inputs(sound)[..]].concat();
    // Two sounds, of which the longer isn't kept.
    let two = [&inputs(short)[..], &["-f", "lavfi", "-i", long, "-map", "0", "-map", "1", "-map", "2"]].concat();
    for (what, args, suffix, seconds) in [
        ("sound outlasts the picture", inputs(long).to_vec(), ".mov", 3),
        ("sound outlasts the picture, in a file that says so in a tag", inputs(long).to_vec(), ".mkv", 3),
        ("the picture outlasts the sound", inputs(short).to_vec(), ".mov", 3),
        ("the picture starts late", late(long), ".mkv", 4),
        ("the picture starts late and ends last", late(short), ".mkv", 3),
        ("the picture starts late in a file that says how long it is", late(long), ".mov", 3),
        ("a sound that isn't kept is the longest", two, ".mkv", 3),
    ] {
        let (_, video, _) = converted(&service, &made(&[&args, hevc.as_slice()].concat(), suffix));
        assert_eq!(video.frames(), 90, "{what}");
        let length = video.asset().metadata().duration_us;
        assert!(length.abs_diff(seconds * 1_000_000) < 100_000, "{what}: {length}");
    }
}

#[test]
#[ignore = "requires explicitly configured user-installed tools; no download"]
fn a_file_cut_off_in_the_middle_is_not_a_whole_video() {
    let service = service();
    let args = [&["-f", "lavfi", "-i", "testsrc2=size=320x180:rate=30:duration=6"], x265("log-level=error:keyint=30", "hvc1").as_slice(), BT709].concat();
    for (more, suffix) in [(&["-pix_fmt", "yuv420p", "-movflags", "+faststart"][..], ".mov"), (&["-pix_fmt", "yuv420p"], ".mkv")] {
        let whole = made(&[&args, more].concat(), suffix);
        let part: Arc<[u8]> = whole[..whole.len() / 2].into();
        let Ok(mut job) = service.import_foreign(part) else { panic!("not taken") };
        let foreign = wait(&mut job).unwrap();
        let mut job = service.convert(&foreign, Quality::Draft).unwrap();
        assert_eq!(wait(&mut job).err(), Some(VideoError::Process), "{suffix}");
    }
}

#[test]
#[ignore = "requires explicitly configured user-installed tools; no download"]
fn a_conversion_can_be_stopped_and_one_runs_at_a_time() {
    let service = service();
    let long =
        clip("testsrc2=size=1280x720:rate=60:duration=1", &[x265("log-level=error", "hvc1").as_slice(), BT709, &["-pix_fmt", "yuv420p"]].concat(), ".mp4");
    let Ok(mut job) = service.import_foreign(Arc::clone(&long)) else { panic!("not taken") };
    let foreign = wait(&mut job).unwrap();
    assert_eq!((foreign.size(), foreign.has_audio()), ((1280, 720), true));
    let mut first = service.convert(&foreign, Quality::High).unwrap();
    assert_eq!(service.convert(&foreign, Quality::High).err(), Some(VideoError::Busy));
    first.cancel();
    assert_eq!(wait(&mut first).err(), Some(VideoError::Cancelled));
    drop(first);
    // The slot is free again as soon as the first has stopped.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut second = loop {
        match service.convert(&foreign, Quality::Draft) {
            Err(VideoError::Busy) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
            other => break other.unwrap(),
        }
    };
    assert_eq!(wait(&mut second).unwrap().frames(), 60);
    // Neither sound nor something that isn't a video is one to convert.
    for bytes in [&b"RIFF\0\0\0\0WAVEfmt "[..], b"nothing"] {
        if let Ok(mut job) = service.import_foreign(bytes.into()) {
            assert!(wait(&mut job).is_err());
        }
    }
}
