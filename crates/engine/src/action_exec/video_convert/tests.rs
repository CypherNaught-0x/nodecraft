use super::super::{LocalActions, needs_conversion};
use nodecraft_exec::run::{ActionExecutor, Watch};
use nodecraft_format::AssetStore;
use nodecraft_types::{AssetRef, MediaMeta, ParamValues, Value};

fn text(value: &str) -> Value {
    Value::Text(value.into())
}

#[test]
fn it_says_what_is_missing_before_it_starts() {
    let actions = LocalActions::new(AssetStore::default());
    let convert = |params: ParamValues, inputs: &[Value]| actions.execute("video.convert", &params, inputs).unwrap_err();
    let high = || ParamValues::from([("quality".to_owned(), text("high"))]);
    assert_eq!(convert(high(), &[]), "connect a video first");
    assert_eq!(convert(high(), &[text("clip.mov")]), "connect a video first");
    assert!(convert(ParamValues::from([("quality".to_owned(), text("best"))]), &[]).contains("quality"));
}

#[test]
#[ignore = "runs a real ffmpeg"]
fn a_phone_video_is_refused_by_name_and_edited_once_converted() {
    let ffmpeg = nodecraft_media::video_test_tool("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap();
    let ffprobe = nodecraft_media::video_test_tool("NODECRAFT_VIDEO_TEST_FFPROBE").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("phone.mov");
    let hlg = "log-level=error:colorprim=bt2020:transfer=arib-std-b67:colormatrix=bt2020nc";
    let status = std::process::Command::new(&ffmpeg)
        .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", "testsrc2=size=128x72:rate=30:duration=1", "-f", "lavfi", "-i", "sine=duration=1"])
        .args(["-c:v", "libx265", "-pix_fmt", "yuv420p10le", "-x265-params", hlg, "-tag:v", "hvc1", "-c:a", "aac"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    let mut assets = AssetStore::default();
    let hash = assets.insert(&std::fs::read(&path).unwrap()).unwrap();
    let phone = Value::Media(AssetRef { hash, mime: "video/quicktime".parse().unwrap(), meta: MediaMeta::default() });
    let actions = LocalActions::new(assets).with_video_tools(Some((ffmpeg, ffprobe)));
    let trim = ParamValues::from([
        ("start".to_owned(), Value::Number(nodecraft_types::Number::new(0.0).unwrap())),
        ("end".to_owned(), Value::Number(nodecraft_types::Number::new(0.5).unwrap())),
    ]);
    let refused = actions.execute("video.trim", &trim, std::slice::from_ref(&phone)).unwrap_err();
    assert_eq!(refused, "a connected video is 10-bit HEVC in HDR (HLG), which can't be edited as it is; convert it for editing first");
    assert!(needs_conversion(&refused));

    let said = std::sync::Mutex::new(Vec::new());
    let watch = Watch { cancelled: &|| false, report: &|report| said.lock().unwrap().push(format!("{report:?}")) };
    let high = ParamValues::from([("quality".to_owned(), text("high"))]);
    let made = actions.execute_watched("video.convert", &high, std::slice::from_ref(&phone), watch).unwrap();
    let Value::Media(video) = &made else { panic!("{made:?}") };
    assert_eq!((video.mime.essence(), video.meta.width, video.meta.height, video.meta.sample_rate), ("video/webm", Some(128), Some(72), Some(48_000)));
    assert!(video.meta.duration_ms.is_some_and(|ms| ms.abs_diff(1000) < 50), "{:?}", video.meta);
    let short = actions.execute("video.trim", &trim, std::slice::from_ref(&made)).unwrap();
    assert!(matches!(&short, Value::Media(asset) if asset.meta.duration_ms == Some(500)), "{short:?}");
    // A second one is the same file, so nothing made from it goes out of date.
    assert_eq!(actions.execute("video.convert", &high, &[phone]).unwrap(), made);
}
