use super::*;
use crate::action_exec::LocalActions;
use nodecraft_exec::run::ActionExecutor;
use nodecraft_format::AssetStore;
use nodecraft_nodes::Registry;
use nodecraft_nodes::timeline::Input;
use nodecraft_types::{AssetRef, Blake3, MediaMeta, NodeId, Unsigned};

/// A Timeline node's planned parameters, with `clips` stored and one source per input.
fn planned(clips: &str, sources: &[&str]) -> ParamValues {
    let kinds = Registry::builtins().unwrap();
    let kind = kinds.get(nodecraft_nodes::timeline::ID).unwrap();
    let node = kind.instantiate_instance(NodeId::from_bytes([1; 16]), Default::default(), &Default::default()).unwrap();
    let mut params = kind.validate_instance(&node, true).unwrap().into_visible_values();
    params.insert(nodecraft_nodes::timeline::SPEC_PARAM.into(), Value::Text(clips.into()));
    params.insert(nodecraft_nodes::timeline::SOURCES_PARAM.into(), Value::List(sources.iter().map(|s| Value::Text((*s).into())).collect()));
    params
}

/// [`planned`] with each input's port.
fn planned_on(clips: &str, wires: &[(&str, &str)]) -> ParamValues {
    let mut params = planned(clips, &wires.iter().map(|(_, origin)| *origin).collect::<Vec<_>>());
    params.insert(nodecraft_nodes::timeline::PORTS_PARAM.into(), Value::List(wires.iter().map(|(port, _)| Value::Text((*port).into())).collect()));
    params
}

#[test]
fn the_frame_comes_from_the_parameters_and_is_checked() {
    let mut params = planned(nodecraft_nodes::timeline::EMPTY, &[]);
    assert_eq!(frame(&params).unwrap(), Frame { width: 1280, height: 720, fps: (30, 1), background: [0, 0, 0] });
    params.insert("background".into(), Value::Text("#ff8000".into()));
    params.insert("fps".into(), Value::Text("25".into()));
    assert_eq!(frame(&params).map(|f| (f.fps, f.background)).unwrap(), ((25, 1), [255, 128, 0]));
    for (name, bad) in [
        ("width", Value::Unsigned(Unsigned(641))),
        ("width", Value::Unsigned(Unsigned(8))),
        ("height", Value::Unsigned(Unsigned(8192))),
        ("fps", Value::Text("29.97".into())),
        ("background", Value::Text("red".into())),
    ] {
        let mut params = params.clone();
        params.insert(name.into(), bad);
        assert!(frame(&params).is_err(), "{name}");
    }
}

#[test]
fn sources_and_clips_are_read_from_the_plan() {
    let mut params = planned(r#"{"clips":[{"id":"a","origin":"n1","out_us":1000000}]}"#, &["n1", "n2"]);
    // A job planned before #576 carries no ports: every input is a video.
    assert_eq!(wires(&params, 3), [Wire::video("n1"), Wire::video("n2"), Wire::video("")]);
    let ports = [nodecraft_nodes::timeline::AUDIO_INPUT, "elsewhere"].map(|p| Value::Text(p.into()));
    params.insert(nodecraft_nodes::timeline::PORTS_PARAM.into(), Value::List(ports.into()));
    assert_eq!(wires(&params, 2), [Wire::new(Input::Audio, "n1"), Wire::video("n2")]);
    assert_eq!(clips(&params).unwrap().clips.len(), 1);
    assert!(clips(&planned("{", &[])).is_err());
    let mut params = ParamValues::new();
    assert!(wires(&params, 0).is_empty() && clips(&params).unwrap().clips.is_empty());
    params.insert(nodecraft_nodes::timeline::SPEC_PARAM.into(), Value::Bool(true));
    assert!(clips(&params).is_err());
}

#[test]
fn a_timeline_without_tools_or_clips_says_what_to_do() {
    let actions = LocalActions::new(AssetStore::default());
    let video = Value::Media(AssetRef { hash: Blake3::from_bytes([7; 32]), mime: "video/mp4".parse().unwrap(), meta: MediaMeta::default() });
    let empty = actions.execute(nodecraft_nodes::timeline::ID, &planned(nodecraft_nodes::timeline::EMPTY, &[]), &[]).unwrap_err();
    assert!(empty.contains("no clips"), "{empty}");
    let disabled = r#"{"clips":[{"id":"n1-0","origin":"n1","enabled":false}]}"#;
    let off = actions.execute(nodecraft_nodes::timeline::ID, &planned(disabled, &["n1"]), std::slice::from_ref(&video)).unwrap_err();
    assert!(off.contains("no clips"), "{off}");
    let untooled = actions.execute(nodecraft_nodes::timeline::ID, &planned(nodecraft_nodes::timeline::EMPTY, &["n1"]), &[video]).unwrap_err();
    #[cfg(not(target_arch = "wasm32"))]
    assert!(untooled.contains("[media]"), "{untooled}");
    #[cfg(target_arch = "wasm32")]
    assert!(untooled.contains("desktop"), "{untooled}");
    // A sound alone has no picture to play under.
    let sound = Value::Media(AssetRef { hash: Blake3::from_bytes([8; 32]), mime: "audio/wav".parse().unwrap(), meta: MediaMeta::default() });
    let params = planned_on(nodecraft_nodes::timeline::EMPTY, &[(nodecraft_nodes::timeline::AUDIO_INPUT, "n1")]);
    let silent = actions.execute(nodecraft_nodes::timeline::ID, &params, &[sound]).unwrap_err();
    assert!(silent.contains("main track"), "{silent}");
    assert!(actions.staged_videos().is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_caption_no_font_can_draw_is_refused_before_anything_is_rendered() {
    let actions = LocalActions::new(AssetStore::default());
    let video = Value::Media(AssetRef { hash: Blake3::from_bytes([7; 32]), mime: "video/mp4".parse().unwrap(), meta: MediaMeta::default() });
    let run = |text: &str, enabled: bool| {
        let clips = serde_json::json!({"clips": [], "captions": [
            {"id": "one", "text": "Hello \u{416}\u{e9}", "start_us": 0, "end_us": 1000},
            {"id": "two", "text": text, "start_us": 0, "end_us": 1000, "enabled": enabled},
        ]});
        actions.execute(nodecraft_nodes::timeline::ID, &planned(&clips.to_string(), &["n1"]), std::slice::from_ref(&video)).unwrap_err()
    };
    let refused = run("Hi \u{3053}\u{3093}", true);
    assert!(refused.contains("caption 2") && refused.contains("\u{3053}") && refused.contains("U+3093") && refused.contains("add a font"), "{refused}");
    // Said before the missing ffmpeg is, so before any of its work.
    assert!(!refused.contains("[media]"), "{refused}");
    for fine in [run("Hi \u{3053}\u{3093}", false), run("Hi", true)] {
        assert!(fine.contains("[media]"), "{fine}");
    }
}

/// `font`, a Lato, with a character map of its own that has only \u{3053} and \u{3093}.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn with_kana(font: &[u8]) -> Vec<u8> {
    let mut cmap: Vec<u8> = [0u16, 1, 3, 10].iter().flat_map(|v| v.to_be_bytes()).collect();
    cmap.extend(12u32.to_be_bytes());
    cmap.extend([12u16, 0].iter().flat_map(|v| v.to_be_bytes()));
    // Any two glyphs with something in them do.
    cmap.extend([40u32, 0, 2, 0x3053, 0x3053, 40, 0x3093, 0x3093, 41].iter().flat_map(|v| v.to_be_bytes()));
    let mut font = font.to_vec();
    let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let record = (0..tables).map(|i| 12 + 16 * i).find(|at| &font[*at..*at + 4] == b"cmap").unwrap();
    let start = u32::try_from(font.len()).unwrap();
    font[record + 8..record + 12].copy_from_slice(&start.to_be_bytes());
    font[record + 12..record + 16].copy_from_slice(&u32::try_from(cmap.len()).unwrap().to_be_bytes());
    font.extend(cmap);
    assert!(["\u{3053}", "\u{3093}"].iter().all(|c| nodecraft_actions::layers::font_draws(&font, 0, c)));
    font
}

/// The node's own plan is what runs, so this fails if the plan drops the fonts the card holds or
/// the render doesn't draw with them.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn captions_render_with_the_fonts_the_card_holds() {
    use nodecraft_nodes::{InputValue, JobSpec, PlanCtx};
    let mut assets = AssetStore::default();
    let hash = assets.insert(&with_kana(include_bytes!("../../../../../assets/fonts/Lato-Regular.ttf"))).unwrap();
    let actions = LocalActions::new(assets);
    let kinds = Registry::builtins().unwrap();
    let kind = kinds.get(nodecraft_nodes::timeline::ID).unwrap();
    let mut node = kind.instantiate_instance(NodeId::from_bytes([1; 16]), Default::default(), &Default::default()).unwrap();
    let captions = serde_json::json!({"clips": [], "captions": [{"id": "one", "text": "\u{3053}\u{3093}", "font": "Kana", "start_us": 0, "end_us": 1000}]});
    node.config.insert(nodecraft_nodes::timeline::CONFIG.into(), Value::Text(captions.to_string()));
    let video = Value::Media(AssetRef { hash: Blake3::from_bytes([7; 32]), mime: "video/mp4".parse().unwrap(), meta: MediaMeta::default() });
    let run = |node: &nodecraft_graph::Node| {
        let port = &node.inputs[0];
        let input = InputValue { port: port.name.clone(), port_type: port.port_type, value: video.clone(), origins: vec![NodeId::from_bytes([2; 16])] };
        let jobs = kind.plan(&PlanCtx { node, inputs: &[input], targets: &nodecraft_types::EMPTY_TARGET_SELECTION }).unwrap();
        let [JobSpec::Action { action, params, inputs, .. }] = jobs.as_slice() else { panic!("{jobs:?}") };
        actions.execute(action, params, inputs).unwrap_err()
    };
    let refused = run(&node);
    assert!(refused.contains("caption 1") && refused.contains("U+3053"), "{refused}");
    let font = Value::Media(AssetRef { hash, mime: "font/ttf".parse().unwrap(), meta: MediaMeta::default() });
    node.config.insert(nodecraft_nodes::layers::FONTS_CONFIG.into(), Value::List(vec![Value::List(vec![Value::Text("Kana".into()), font])]));
    // Past the captions: the next thing it needs is ffmpeg.
    let drawn = run(&node);
    assert!(drawn.contains("[media]"), "{drawn}");
}

/// A small test-pattern MP4 with a tone, made by the ffmpeg under test.
#[cfg(not(target_arch = "wasm32"))]
fn clip(ffmpeg: &std::path::Path, seconds: u32) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("in.mp4");
    let length = seconds.to_string();
    let status = std::process::Command::new(ffmpeg)
        .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", "testsrc=size=64x48:rate=10", "-f", "lavfi", "-i", "sine=frequency=440"])
        .args(["-t", &length, "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::read(path).unwrap()
}

/// Opt in with NODECRAFT_VIDEO_TEST_FFMPEG and NODECRAFT_VIDEO_TEST_FFPROBE (absolute paths).
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "runs a real ffmpeg"]
fn a_timeline_renders_its_clips_into_one_webm() {
    let ffmpeg = std::path::PathBuf::from(std::env::var_os("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap());
    let ffprobe = std::path::PathBuf::from(std::env::var_os("NODECRAFT_VIDEO_TEST_FFPROBE").unwrap());
    let mut assets = AssetStore::default();
    let (one, two) = (assets.insert(&clip(&ffmpeg, 2)).unwrap(), assets.insert(&clip(&ffmpeg, 1)).unwrap());
    let video = |hash| Value::Media(AssetRef { hash, mime: "video/mp4".parse().unwrap(), meta: MediaMeta::default() });
    let actions = LocalActions::new(assets).with_video_tools(Some((ffmpeg, ffprobe)));
    let clips = r#"{"clips":[{"id":"a","origin":"n1","in_us":500000,"fade_in_us":200000,"transition_us":300000},{"id":"b","origin":"n2","volume":500}]}"#;
    let mut params = planned(clips, &["n1", "n2"]);
    params.insert("width".into(), Value::Unsigned(Unsigned(64)));
    params.insert("height".into(), Value::Unsigned(Unsigned(48)));
    let out = actions.execute(nodecraft_nodes::timeline::ID, &params, &[video(one), video(two)]).unwrap();
    let Value::Media(asset) = out else { panic!("{out:?}") };
    assert_eq!((asset.mime.essence(), asset.meta.width, asset.meta.height), ("video/webm", Some(64), Some(48)));
    // 1.5 s and 1 s, overlapping by 0.3 s.
    assert_eq!(asset.meta.duration_ms, Some(2200));
    let staged = actions.staged_videos();
    let [(hash, bytes)] = staged.as_slice() else { panic!("{} staged", staged.len()) };
    assert_eq!(*hash, asset.hash);
    assert_eq!(bytes.get(..4), Some([0x1a, 0x45, 0xdf, 0xa3].as_slice()), "a Matroska/WebM file");

    // A clip past its video's end says which clip and how long the video is.
    let long = r#"{"clips":[{"id":"n2-0","origin":"n2","out_us":5000000}]}"#;
    let error = actions.execute(nodecraft_nodes::timeline::ID, &planned(long, &["n1", "n2"]), &[video(one), video(two)]).unwrap_err();
    assert!(error.contains("clip 1 ends after its video does (1.0 s)"), "{error}");
}

/// Opt in with NODECRAFT_VIDEO_TEST_FFMPEG and NODECRAFT_VIDEO_TEST_FFPROBE (absolute paths).
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "runs a real ffmpeg"]
fn sounds_and_pictures_play_on_their_own_tracks() {
    use nodecraft_nodes::timeline::{AUDIO_INPUT, INPUT, STILLS_INPUT};
    let ffmpeg = std::path::PathBuf::from(std::env::var_os("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap());
    let ffprobe = std::path::PathBuf::from(std::env::var_os("NODECRAFT_VIDEO_TEST_FFPROBE").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("tone.wav");
    let status = std::process::Command::new(&ffmpeg)
        .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", "sine=frequency=1000:duration=1", "-c:a", "pcm_s16le"])
        .arg(&wav)
        .status()
        .unwrap();
    assert!(status.success());
    let png = nodecraft_media::encode_png(8, 6, &[255; 8 * 6 * 4], &Default::default()).unwrap();
    let mut assets = AssetStore::default();
    let (film, tone, logo) = (assets.insert(&clip(&ffmpeg, 2)).unwrap(), assets.insert(&std::fs::read(wav).unwrap()).unwrap(), assets.insert(&png).unwrap());
    let clear = assets.insert(&nodecraft_media::encode_png(8, 6, &[0; 8 * 6 * 4], &Default::default()).unwrap()).unwrap();
    let media = |hash, mime: &str| Value::Media(AssetRef { hash, mime: mime.parse().unwrap(), meta: MediaMeta::default() });
    let actions = LocalActions::new(assets).with_video_tools(Some((ffmpeg, ffprobe)));
    // The sound starts at 1.5 s, past the main track's 2 s, so the output runs to 2.5 s.
    let clips = r#"{"clips":[{"id":"logo","origin":"n3","input":"stills","track":2,"at_us":500000,"out_us":1000000,"fade_in_us":200000}],"tracks":[{"kind":"audio"},{"kind":"video"}]}"#;
    let mut params = planned_on(clips, &[(INPUT, "n1"), (AUDIO_INPUT, "n2"), (STILLS_INPUT, "n3")]);
    params.insert("width".into(), Value::Unsigned(Unsigned(64)));
    params.insert("height".into(), Value::Unsigned(Unsigned(48)));
    let mut stored = super::clips(&params).unwrap();
    stored
        .clips
        .push(nodecraft_nodes::timeline::Clip { at_us: 1_500_000, ..nodecraft_nodes::timeline::Clip::wired("tone".into(), Input::Audio, "n2".into(), 0, 1) });
    params.insert(nodecraft_nodes::timeline::SPEC_PARAM.into(), Value::Text(stored.encode().unwrap()));
    let inputs = [media(film, "video/mp4"), media(tone, "audio/wav"), media(logo, "image/png")];
    let out = actions.execute(nodecraft_nodes::timeline::ID, &params, &inputs).unwrap();
    let Value::Media(asset) = out else { panic!("{out:?}") };
    assert_eq!((asset.mime.essence(), asset.meta.duration_ms), ("video/webm", Some(2500)));

    // A picture wired into the clips input isn't a video.
    let wrong = planned_on(nodecraft_nodes::timeline::EMPTY, &[(INPUT, "n3")]);
    let error = actions.execute(nodecraft_nodes::timeline::ID, &wrong, &[media(logo, "image/png")]).unwrap_err();
    assert!(error.contains("clips input"), "{error}");

    // A see-through picture alone on the main track renders over the background.
    let alone = planned_on(nodecraft_nodes::timeline::EMPTY, &[(STILLS_INPUT, "n3")]);
    let out = actions.execute(nodecraft_nodes::timeline::ID, &alone, &[media(clear, "image/png")]).unwrap();
    let Value::Media(asset) = out else { panic!("{out:?}") };
    assert_eq!(asset.meta.duration_ms, Some(3000));
    // A picture that isn't there says so about the picture, not an "input image".
    let missing = media(Blake3::from_bytes([9; 32]), "image/png");
    let error = actions.execute(nodecraft_nodes::timeline::ID, &alone, &[missing]).unwrap_err();
    assert!(error.contains("a connected picture"), "{error}");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_picture_is_staged_no_larger_than_its_clips_show_it() {
    use super::native::staged_size;
    use nodecraft_media::video::Placement;
    let photo = (4032, 3024);
    let full_hd = (1920, 1080);
    let one = |placement| staged_size(photo, [placement].into_iter(), full_hd);
    let whole = Placement::IDENTITY;
    assert_eq!(one(whole), (1440, 1080), "fitted to the frame");
    assert_eq!(one(Placement { scale: 500, ..whole }), (720, 540));
    assert_eq!(one(Placement { scale: 2000, ..whole }), (2880, 2160), "shown at twice the size");
    assert_eq!(one(Placement { crop: [250, 250, 250, 250], ..whole }), (2880, 2160), "half of it fills the frame");
    assert_eq!(one(Placement { crop: [0, 700, 0, 200], ..whole }), (1920, 1440), "a strip is fitted by its width");
    // The clip that shows it largest decides, and it is never made larger than it is.
    let small = Placement { scale: 100, ..whole };
    assert_eq!(staged_size(photo, [small, whole, small].into_iter(), full_hd), (1440, 1080));
    assert_eq!(one(Placement { scale: u16::MAX, ..whole }), photo);
    assert_eq!(staged_size((8, 6), [whole].into_iter(), full_hd), (8, 6));
    assert_eq!(staged_size((8192, 1), [whole].into_iter(), (16, 16)), (16, 1));
    assert_eq!(staged_size((u32::MAX, 0), [Placement { crop: [u16::MAX; 4], ..whole }].into_iter(), (0, 0)), (1, 1));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_input_that_cannot_be_taken_in_is_not_blamed_on_the_output() {
    use super::native::{input_message, message, read_back_message};
    use nodecraft_media::video::VideoError;
    assert!(input_message(VideoError::Limit).contains("use fewer or smaller ones"));
    for error in [VideoError::Limit, VideoError::Timeout, VideoError::Process] {
        let said = input_message(error);
        assert!(!said.contains("render") && !said.contains("output"), "{said}");
        assert_ne!(said, message(error));
    }
    assert_eq!(input_message(VideoError::Cancelled), message(VideoError::Cancelled));
    // Nor is a frame, or a finished render, that took too long to read.
    let frame = crate::action_exec::video_frames::native::frame_message(VideoError::Timeout, 2_500_000);
    assert_eq!(frame, "reading the frame at 2.5 s took too long; try again when the computer is less busy");
    assert!(read_back_message(VideoError::Timeout).starts_with("the result was made, but reading it back took too long"));
    assert_eq!(read_back_message(VideoError::Cancelled), message(VideoError::Cancelled));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_render_waits_for_its_turn_until_it_comes_or_is_cancelled() {
    use super::native::{begin, message};
    use crate::action_exec::video_progress::Meter;
    use nodecraft_exec::run::{Report, Watch};
    use nodecraft_media::video::VideoError;
    use std::cell::{Cell, RefCell};
    let heard = RefCell::new(Vec::new());
    let report = |r| heard.borrow_mut().push(r);
    let stop = Cell::new(false);
    let cancelled = || stop.get();
    let mut meter = Meter::new(Watch { cancelled: &cancelled, report: &report });
    let mut tries = 0;
    let mut start = |until: u32| {
        tries += 1;
        if tries < until { Err(VideoError::Busy) } else { Ok(tries) }
    };
    assert_eq!(begin(|| start(4), &mut meter), Ok(4));
    let waiting = Report::Progress { fraction: None, message: "Waiting for another video to finish rendering".into() };
    assert_eq!(*heard.borrow(), vec![waiting]);
    let refused = begin(|| Err::<(), _>(VideoError::Unsupported), &mut meter);
    assert_eq!(refused, Err(message(VideoError::Unsupported)));
    let ended = begin(
        || {
            stop.set(true);
            Err::<(), _>(VideoError::Busy)
        },
        &mut meter,
    );
    assert_eq!(ended, Err(message(VideoError::Cancelled)), "not a failure to wait long enough");
}

/// Opt in with NODECRAFT_VIDEO_TEST_FFMPEG and NODECRAFT_VIDEO_TEST_FFPROBE (absolute paths).
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "runs a real ffmpeg"]
fn a_slideshow_of_phone_photos_fits_and_says_how_far_it_is() {
    use nodecraft_exec::run::{Report, Watch};
    use nodecraft_nodes::timeline::STILLS_INPUT;
    const PHOTOS: usize = 18;
    let ffmpeg = std::path::PathBuf::from(std::env::var_os("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap());
    let ffprobe = std::path::PathBuf::from(std::env::var_os("NODECRAFT_VIDEO_TEST_FFPROBE").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(&ffmpeg)
        .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", "testsrc2=s=4032x3024:r=1", "-frames:v", &PHOTOS.to_string()])
        .arg(dir.path().join("%02d.jpg"))
        .status()
        .unwrap();
    assert!(status.success());
    let mut assets = AssetStore::default();
    let photos: Vec<Value> = (1..=PHOTOS)
        .map(|n| {
            let hash = assets.insert(&std::fs::read(dir.path().join(format!("{n:02}.jpg"))).unwrap()).unwrap();
            Value::Media(AssetRef { hash, mime: "image/jpeg".parse().unwrap(), meta: MediaMeta::default() })
        })
        .collect();
    let actions = LocalActions::new(assets).with_video_tools(Some((ffmpeg, ffprobe)));
    let names: Vec<String> = (0..PHOTOS).map(|n| format!("n{n}")).collect();
    let wires: Vec<(&str, &str)> = names.iter().map(|n| (STILLS_INPUT, n.as_str())).collect();
    let mut params = planned_on(nodecraft_nodes::timeline::EMPTY, &wires);
    params.insert("width".into(), Value::Unsigned(Unsigned(1920)));
    params.insert("height".into(), Value::Unsigned(Unsigned(1080)));
    let said = std::sync::Mutex::new(Vec::new());
    let watch = Watch { cancelled: &|| false, report: &|report| said.lock().unwrap().push(report) };
    let out = actions.execute_watched(nodecraft_nodes::timeline::ID, &params, &photos, watch).unwrap();
    let Value::Media(asset) = out else { panic!("{out:?}") };
    assert_eq!(asset.meta.duration_ms, Some(3000 * PHOTOS as u64));
    let said = said.into_inner().unwrap();
    assert!(said.iter().any(|r| matches!(r, Report::Progress { fraction: Some(f), message } if *f > 0.0 && message.contains("left"))), "{said:?}");

    // A damaged video says what the tool said, without a path.
    let mut assets = AssetStore::default();
    let mut broken = clip(&std::path::PathBuf::from(std::env::var_os("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap()), 1);
    broken.truncate(broken.len() / 2);
    let hash = assets.insert(&broken).unwrap();
    let tools = ["NODECRAFT_VIDEO_TEST_FFMPEG", "NODECRAFT_VIDEO_TEST_FFPROBE"].map(|name| std::path::PathBuf::from(std::env::var_os(name).unwrap()));
    let [ffmpeg, ffprobe] = tools;
    let actions = LocalActions::new(assets).with_video_tools(Some((ffmpeg, ffprobe)));
    let video = Value::Media(AssetRef { hash, mime: "video/mp4".parse().unwrap(), meta: MediaMeta::default() });
    let said = std::sync::Mutex::new(Vec::new());
    let watch = Watch { cancelled: &|| false, report: &|report| said.lock().unwrap().push(report) };
    let error = actions.execute_watched(nodecraft_nodes::timeline::ID, &planned(nodecraft_nodes::timeline::EMPTY, &["n1"]), &[video], watch).unwrap_err();
    assert!(error.contains("damaged or incomplete"), "{error}");
    let said = said.into_inner().unwrap();
    assert!(said.iter().any(|r| matches!(r, Report::Detail(d) if d.contains("moov atom not found") && !d.contains('/'))), "{said:?}");
}
