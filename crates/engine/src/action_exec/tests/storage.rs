//! Steps while the project's storage is in use (#1256): each waits for it, a Stop ends the wait, and
//! one that waited in vain says so.
use super::super::storage::{Patience, TURNS};
use super::*;
use crate::export::busy::Hold;
use nodecraft_exec::run::Report;
use nodecraft_format::{NativeStorage, ProjectStorage};
use nodecraft_nodes::{JobSpec, layers, mesh, timeline};
use std::cell::{Cell, RefCell};
use std::time::Duration;

const SILENT: Patience = Patience { most: Duration::from_secs(60), silent: Duration::ZERO };

/// Media kept on disk, as a project's are.
struct Disk {
    assets: AssetStore,
    _dir: tempfile::TempDir,
}

impl Disk {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let storage = NativeStorage::new(dir.path().join("recovery")).unwrap();
        Self { assets: AssetStore::with_context(storage.asset_context().unwrap()), _dir: dir }
    }
    fn add(&mut self, bytes: &[u8], mime: &str) -> Value {
        let hash = self.assets.import_reader(&mut std::io::Cursor::new(bytes.to_vec()), &Default::default(), &Default::default()).unwrap();
        assert!(self.assets.get(&hash).is_none(), "it is on disk");
        Value::Media(AssetRef { hash, mime: mime.parse().unwrap(), meta: MediaMeta::default() })
    }
    fn actions(&self, patience: Patience) -> LocalActions {
        LocalActions { patience, ..LocalActions::new(self.assets.clone()) }
    }
    /// Runs `action` with the storage in use from before it starts until it says that it waits.
    fn freed_when_waiting(&self, actions: &LocalActions, action: &str, params: &ParamValues, inputs: &[Value]) -> Result<Value, String> {
        let hold = RefCell::new(Some(Hold::new(&self.assets)));
        let report = |said| {
            if matches!(said, Report::Waiting(_)) {
                drop(hold.take());
            }
        };
        let made = actions.execute_watched(action, params, inputs, Watch { cancelled: &|| false, report: &report });
        assert!(hold.borrow().is_none(), "{action} never waited: {made:?}");
        made
    }
}

/// Every kind of step that takes a file and needs no video tool, ready to run.
fn steps(disk: &mut Disk) -> Vec<(String, ParamValues, Vec<Value>)> {
    let kinds = Registry::builtins().unwrap();
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="6"><rect width="8" height="6" fill="#aa44cc"/></svg>"##;
    let (image, svg) = (disk.add(&png(8, 6), "image/png"), disk.add(svg, "image/svg+xml"));
    let (model, document) = (disk.add(OBJ, "model/obj"), disk.add(&nodecraft_media::pdf_fixture::pdf(&[PAGE]), "application/pdf"));
    let mut steps = Vec::new();
    for descriptor in kinds.descriptors().filter(|d| d.category == Category::Action) {
        let id = descriptor.id.as_str();
        let input = match id {
            nodecraft_nodes::svg::RASTERIZE => &svg,
            mesh::TURNTABLE | nodecraft_nodes::element::ID => continue,
            // Its picture has to be placed on a layer; see the tests of its fonts.
            layers::ID => continue,
            _ if id.starts_with("image.") => &image,
            _ if id.starts_with("mesh.") => &model,
            _ if id.starts_with("document.") => &document,
            _ => continue,
        };
        let mut params = defaults(&kinds, id);
        if id == nodecraft_nodes::shader::ID {
            params.insert(nodecraft_nodes::shader::SPEC_PARAM.into(), nodecraft_nodes::shader::config_value(&Default::default()).unwrap());
        }
        steps.push((id.to_owned(), params, vec![input.clone(); descriptor.inputs.len()]));
    }
    for id in ["image.resize", "image.mask", "image.shader", mesh::CONVERT, mesh::PHOTO, mesh::VIEWS, nodecraft_nodes::document::TEXT] {
        assert!(steps.iter().any(|(step, ..)| step == id), "{id}");
    }
    steps
}

/// A Layer Editor's parameters for one text in `fonts`' own font.
fn lettering(fonts: &[Value]) -> ParamValues {
    let mut params = defaults(&Registry::builtins().unwrap(), layers::ID);
    let text = r##"{"layers":[{"id":"t","name":"T","x":200,"y":200,"width":360,"height":200,"content":{"kind":"text","text":"Hi","font":"Display","size":40,"color":"#000000"}}]}"##;
    params.insert(layers::SPEC_PARAM.into(), Value::Text(text.into()));
    params.insert(layers::FONTS_PARAM.into(), held(fonts));
    params
}

fn held(fonts: &[Value]) -> Value {
    Value::List(fonts.iter().map(|font| Value::List(vec![Value::Text("Display".into()), font.clone()])).collect())
}

/// A Timeline's parameters, with a caption in `font`.
fn captioned(font: &Value) -> ParamValues {
    let mut params = defaults(&Registry::builtins().unwrap(), timeline::ID);
    params.insert(timeline::SPEC_PARAM.into(), Value::Text(timeline::EMPTY.into()));
    params.insert(timeline::SOURCES_PARAM.into(), Value::List(vec![Value::Text("n1".into())]));
    params.insert(timeline::PORTS_PARAM.into(), Value::List(vec![Value::Text(timeline::STILLS_INPUT.into())]));
    params.insert(layers::FONTS_PARAM.into(), held(std::slice::from_ref(font)));
    params
}

#[test]
fn each_kind_of_step_finishes_once_the_storage_is_free() {
    let mut disk = Disk::new();
    for (id, params, inputs) in steps(&mut disk) {
        let actions = disk.actions(SILENT);
        let made = disk.freed_when_waiting(&actions, &id, &params, &inputs);
        // These draw on the GPU, which a test machine may not have.
        let on_gpu = [nodecraft_nodes::shader::ID, mesh::PHOTO, mesh::VIEWS].contains(&id.as_str());
        assert!(made.is_ok() || on_gpu && made.as_ref().is_err_and(|error| error.contains("GPU")), "{id}: {made:?}");
    }
}

/// The font is read before anything is drawn. It used to be left out while the storage was in use,
/// and the text drawn with Lato.
#[test]
fn text_is_drawn_in_its_own_font_or_not_at_all() {
    let mut disk = Disk::new();
    let font = disk.add(&big_lato(), "font/ttf");
    let own = disk.actions(SILENT).execute(layers::ID, &lettering(std::slice::from_ref(&font)), &[]).unwrap();
    assert_ne!(own, disk.actions(SILENT).execute(layers::ID, &lettering(&[]), &[]).unwrap(), "Lato looks different");
    assert_eq!(disk.freed_when_waiting(&disk.actions(SILENT), layers::ID, &lettering(std::slice::from_ref(&font)), &[]), Ok(own));
    // The Timeline gets as far as it can without video tools.
    let picture = disk.add(&png(8, 6), "image/png");
    let error = disk.freed_when_waiting(&disk.actions(SILENT), timeline::ID, &captioned(&font), std::slice::from_ref(&picture)).unwrap_err();
    assert!(error.contains("[media]"), "{error}");

    let hold = Hold::new(&disk.assets);
    let hasty = disk.actions(Patience { most: Duration::from_millis(40), ..SILENT });
    for (id, params, inputs) in [(layers::ID, lettering(std::slice::from_ref(&font)), vec![]), (timeline::ID, captioned(&font), vec![picture])] {
        let error = hasty.execute(id, &params, &inputs).unwrap_err();
        assert!(is_storage_busy(&error), "{id}: {error}");
    }
    assert!(hasty.take_staged().is_empty());
    drop(hold);
}

#[test]
fn storage_that_stays_busy_fails_each_kind_of_step_and_says_so() {
    let mut disk = Disk::new();
    let steps = steps(&mut disk);
    let video = disk.add(b"not looked at", "video/mp4");
    let actions = disk.actions(Patience { most: Duration::from_millis(40), ..SILENT });
    let _hold = Hold::new(&disk.assets);
    for (id, params, inputs) in &steps {
        let error = actions.execute(id, params, inputs).unwrap_err();
        assert!(is_storage_busy(&error) && error.contains("run the card again"), "{id}: {error}");
    }
    // What every video step reads its videos and sounds with.
    let error = actions.video_bytes(Some(&video), false, "", &Step::new(Watch::quiet(&|| false))).unwrap_err();
    assert!(is_storage_busy(&error), "{error}");
}

/// A Stop, a quit and a newer live preview each end the wait, with the storage still in use.
#[test]
fn a_waiting_step_ends_when_it_is_stopped() {
    let mut disk = Disk::new();
    let mut steps = steps(&mut disk);
    let (font, picture, video) = (disk.add(&big_lato(), "font/ttf"), disk.add(&png(8, 6), "image/png"), disk.add(b"not looked at", "video/mp4"));
    steps.push((layers::ID.into(), lettering(std::slice::from_ref(&font)), vec![]));
    // Its font is read first, and all of it before a video tool is looked for.
    steps.push((timeline::ID.into(), captioned(&font), vec![picture]));
    let _hold = Hold::new(&disk.assets);
    for closing in [false, true] {
        for (id, params, inputs) in &steps {
            let actions = disk.actions(SILENT);
            let stopped = Cell::new(false);
            let report = |said| {
                assert!(matches!(said, Report::Waiting(_)), "{said:?}");
                if closing { actions.cancel_captures() } else { stopped.set(true) }
            };
            let error = actions.execute_watched(id, params, inputs, Watch { cancelled: &|| stopped.get(), report: &report }).unwrap_err();
            assert!(error.contains("cancelled"), "{id}: {error}");
        }
        // What every video step reads its videos and sounds with.
        let actions = disk.actions(SILENT);
        let stopped = Cell::new(false);
        let report = |_| if closing { actions.cancel_captures() } else { stopped.set(true) };
        let cancelled = || stopped.get();
        let step = Step::new(Watch { cancelled: &cancelled, report: &report });
        let error = actions.video_bytes(Some(&video), false, "", &step).unwrap_err();
        assert!(error.contains("cancelled"), "{error}");
    }
}

/// Held by a test that takes every turn there is. Tests that share a process share the turns too, and
/// two that had one each would wait for each other.
static ALL_TURNS: Mutex<()> = Mutex::new(());

/// Every step has a thread of its own, so its turn is what bounds the memory decoded photos take.
#[test]
fn only_so_many_steps_work_at_once_in_the_whole_app() {
    let _alone = ALL_TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut disk = Disk::new();
    let mut steps = steps(&mut disk);
    // These have a turn of their own.
    steps.retain(|(id, ..)| ![mesh::PHOTO, mesh::VIEWS].contains(&id.as_str()));
    let font = disk.add(&big_lato(), "font/ttf");
    steps.push((layers::ID.into(), lettering(std::slice::from_ref(&font)), vec![]));
    // Another run's.
    let others = disk.actions(SILENT);
    let quiet = Step::new(Watch::quiet(&|| false));
    let mut taken: Vec<_> = (0..TURNS).map(|_| others.turn(&quiet).unwrap()).collect();
    for (id, params, inputs) in &steps {
        // It looks once or twice for each file it reads, and goes on looking only while it waits.
        let looks = Cell::new(0);
        let cancelled = || looks.replace(looks.get() + 1) > 8;
        let error = disk.actions(SILENT).execute_cancellable(id, params, inputs, &cancelled).unwrap_err();
        assert!(error.contains("cancelled"), "{id}: {error}");
    }
    // A drag preview doesn't wait behind them.
    let (id, params, inputs) = steps.iter().find(|(id, ..)| id == "image.resize").unwrap();
    let live = disk.actions(SILENT).with_live_control(Default::default(), control::LIVE_WORK_UNITS);
    live.execute(id, params, inputs).unwrap();
    // One that ends lets the next begin, and that one gives its turn back.
    taken.pop();
    for _ in 0..=TURNS {
        disk.actions(SILENT).execute(id, params, inputs).unwrap();
    }
}

/// So a large import keeps no step from working that has what it needs.
#[test]
fn a_step_that_waits_for_storage_has_not_taken_its_turn() {
    let _alone = ALL_TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut disk = Disk::new();
    let mut steps = steps(&mut disk);
    let font = disk.add(&big_lato(), "font/ttf");
    steps.push((layers::ID.into(), lettering(std::slice::from_ref(&font)), vec![]));
    let _hold = Hold::new(&disk.assets);
    for (id, params, mut inputs) in steps {
        let actions = disk.actions(SILENT);
        if id == "image.overlay" {
            // An earlier step made the first picture; the one over it has to be waited for.
            let hash = actions.staged.lock().unwrap().insert(&png(9, 9)).unwrap();
            inputs[0] = Value::Media(AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta::default() });
        }
        let report = |_| {
            // Waits only for tests that run beside this one.
            let looks = Cell::new(0);
            let cancelled = || looks.replace(looks.get() + 1) > 1000;
            let step = Step::new(Watch::quiet(&cancelled));
            let others = disk.actions(SILENT);
            let turns: Vec<_> = (0..TURNS).map(|_| others.turn(&step)).collect();
            assert!(turns.iter().all(Result::is_ok), "{id} holds a turn");
            actions.cancel_captures();
        };
        let error = actions.execute_watched(&id, &params, &inputs, Watch { cancelled: &|| false, report: &report }).unwrap_err();
        assert!(error.contains("cancelled"), "{id}: {error}");
    }
}

/// The steps of a live round run one after another: once one has waited in vain, the rest don't.
#[test]
fn the_steps_of_a_live_round_share_one_wait() {
    let mut disk = Disk::new();
    let steps = steps(&mut disk);
    let actions = LocalActions::new(disk.assets.clone()).with_live_control(Default::default(), control::LIVE_WORK_UNITS);
    assert!(actions.patience.most <= Duration::from_secs(2), "nothing in the round shows until it ends");
    let actions = LocalActions { patience: Patience { most: Duration::from_millis(40), ..SILENT }, ..actions };
    let _hold = Hold::new(&disk.assets);
    let waited = Cell::new(0);
    let report = |_| waited.set(waited.get() + 1);
    for (id, params, inputs) in &steps {
        let error = actions.execute_watched(id, params, inputs, Watch { cancelled: &|| false, report: &report }).unwrap_err();
        assert!(is_storage_busy(&error), "{id}: {error}");
        assert_eq!(waited.get(), 1, "{id}: only the first waits");
    }
}

#[test]
fn everything_a_step_reads_shares_one_wait() {
    let mut disk = Disk::new();
    let (first, second) = (disk.add(&png(8, 6), "image/png"), disk.add(&png(6, 8), "image/png"));
    let actions = disk.actions(Patience { most: Duration::from_millis(40), ..SILENT });
    let _hold = Hold::new(&disk.assets);
    let looks = Cell::new(0);
    let cancelled = || {
        looks.set(looks.get() + 1);
        false
    };
    let step = Step::new(Watch::quiet(&cancelled));
    assert!(is_storage_busy(&actions.raster(Some(&first), &step).unwrap_err()));
    let before = looks.replace(0);
    assert!(before > 1, "it waited");
    assert!(is_storage_busy(&actions.raster(Some(&second), &step).unwrap_err()));
    assert_eq!(looks.get(), 1, "the second read looks once");
}

/// Storage in use doesn't hide that a file isn't there at all: nothing is waited for.
#[test]
fn a_file_that_is_gone_is_said_at_once() {
    let mut disk = Disk::new();
    let steps = steps(&mut disk);
    let actions = disk.actions(SILENT);
    let _hold = Hold::new(&disk.assets);
    let report = |said| panic!("{said:?}");
    for (id, params, inputs) in &steps {
        let gone: Vec<_> = inputs
            .iter()
            .map(|input| {
                let Value::Media(asset) = input else { panic!("{input:?}") };
                Value::Media(AssetRef { hash: Blake3::from_bytes([7; 32]), ..asset.clone() })
            })
            .collect();
        let error = actions.execute_watched(id, params, &gone, Watch { cancelled: &|| false, report: &report }).unwrap_err();
        assert!(error.contains("isn't in this project"), "{id}: {error}");
    }
}

/// 3D captures take turns in the whole app, and a turn is timed: neither starts before the model
/// is read.
#[test]
fn a_capture_waits_for_its_model_before_its_turn() {
    let mut disk = Disk::new();
    let model = disk.add(OBJ, "model/obj");
    let tools = std::env::temp_dir().join("no-such-tool");
    for id in [mesh::PHOTO, mesh::VIEWS, mesh::TURNTABLE] {
        let actions = disk.actions(SILENT).with_video_tools(Some((tools.clone(), tools.clone())));
        let stopped = Cell::new(false);
        let _hold = Hold::new(&disk.assets);
        let report = |_| {
            assert_eq!(capture_state::with(&|| false, |_, _| Ok(id)), Ok(id), "another capture gets its turn");
            stopped.set(true);
        };
        let params = defaults(&Registry::builtins().unwrap(), id);
        actions.execute_watched(id, &params, std::slice::from_ref(&model), Watch { cancelled: &|| stopped.get(), report: &report }).unwrap_err();
        assert!(stopped.get(), "{id} waited");
    }
}

/// Waiting would hold one of the runtime's few threads, which poll every paid job.
#[test]
fn every_step_that_reads_a_file_has_a_thread_of_its_own() {
    let kinds = Registry::builtins().unwrap();
    let actions = LocalActions::new(AssetStore::default());
    for descriptor in kinds.descriptors().filter(|d| d.category == Category::Action) {
        let reads = !descriptor.id.starts_with("text.") && descriptor.id != nodecraft_nodes::video_look::DUPLICATE;
        assert_eq!(actions.long_running(&descriptor.id), reads, "{}", descriptor.id);
    }
}

/// Opt in with NODECRAFT_VIDEO_TEST_FFMPEG and NODECRAFT_VIDEO_TEST_FFPROBE (absolute paths).
#[test]
#[ignore = "runs a real ffmpeg"]
fn each_kind_of_video_step_finishes_once_the_storage_is_free() {
    let tool = |name| nodecraft_media::video_test_tool(name).unwrap();
    let (ffmpeg, ffprobe) = (tool("NODECRAFT_VIDEO_TEST_FFMPEG"), tool("NODECRAFT_VIDEO_TEST_FFPROBE"));
    let dir = tempfile::tempdir().unwrap();
    let mut disk = Disk::new();
    let made = |name: &str, args: &[&str]| {
        let path = dir.path().join(name);
        assert!(std::process::Command::new(&ffmpeg).args(["-v", "error", "-nostdin", "-y"]).args(args).arg(&path).status().unwrap().success());
        std::fs::read(path).unwrap()
    };
    let picture = ["-f", "lavfi", "-i", "testsrc=size=64x48:rate=10", "-f", "lavfi", "-i", "sine=frequency=440", "-t", "2", "-pix_fmt", "yuv420p"];
    let video = disk.add(&made("in.mp4", &[&picture[..], &["-c:v", "libx264", "-c:a", "aac"]].concat()), "video/mp4");
    let sound = disk.add(&made("in.wav", &["-f", "lavfi", "-i", "sine=frequency=1000:duration=1", "-c:a", "pcm_s16le"]), "audio/wav");
    let image = disk.add(&png(32, 24), "image/png");
    let model = disk.add(OBJ, "model/obj");
    let font = disk.add(&big_lato(), "font/ttf");
    let kinds = Registry::builtins().unwrap();
    let mut ran = 0;
    for descriptor in kinds.descriptors().filter(|d| d.category == Category::Action) {
        let id = descriptor.id.as_str();
        let video_step = id.starts_with("video.") && id != nodecraft_nodes::video_look::DUPLICATE || id == timeline::ID || id == mesh::TURNTABLE;
        if !video_step {
            continue;
        }
        let (params, inputs) = match id {
            timeline::ID => (captioned(&font), vec![image.clone()]),
            mesh::TURNTABLE => (defaults(&kinds, id), vec![model.clone()]),
            nodecraft_nodes::video_edit::REPLACE_AUDIO => (defaults(&kinds, id), vec![video.clone(), sound.clone()]),
            nodecraft_nodes::video_frames::KEN_BURNS => (defaults(&kinds, id), vec![image.clone()]),
            nodecraft_nodes::video_edit::STITCH => (defaults(&kinds, id), vec![video.clone(), video.clone()]),
            _ => (defaults(&kinds, id), vec![video.clone()]),
        };
        let actions = disk.actions(SILENT).with_video_tools(Some((ffmpeg.clone(), ffprobe.clone())));
        disk.freed_when_waiting(&actions, id, &params, &inputs).unwrap_or_else(|error| panic!("{id}: {error}"));
        ran += 1;
    }
    assert!(ran > 10, "{ran}");
}

/// Every kind of step finds a file that came to the project after its run had begun, such as what a
/// paid card before it made. One that looked only among the files of the start would fail with that
/// card already charged.
#[test]
fn every_kind_of_step_reads_a_file_that_came_during_its_run() {
    const MP4: &[u8] = b"\0\0\0\x20ftypisom\0\0\x02\0isomiso2avc1mp41 not looked at";
    let work = |id: &str, params: &ParamValues, inputs: &[Value]| {
        let (node, action, params) = (NodeId::from_bytes([1; 16]), id.to_owned(), params.clone());
        JobSpec::Action { node, action, params, inputs: inputs.to_vec(), output: "out".into() }
    };
    let mut disk = Disk::new();
    let mut steps = steps(&mut disk);
    let kinds = Registry::builtins().unwrap();
    steps.push((mesh::TURNTABLE.into(), defaults(&kinds, mesh::TURNTABLE), vec![disk.add(OBJ, "model/obj")]));
    let mut placed = defaults(&kinds, layers::ID);
    placed.insert(layers::SOURCES_PARAM.into(), Value::List(vec![Value::Text("a".into())]));
    steps.push((layers::ID.into(), placed, vec![disk.add(&png(8, 6), "image/png")]));
    let (font, video) = (disk.add(&big_lato(), "font/ttf"), disk.add(MP4, "video/mp4"));
    // As a project without storage of its own keeps them, in the browser.
    let mut memory = AssetStore::default();
    for value in steps.iter().flat_map(|(.., inputs)| inputs).chain([&font, &video]) {
        let Value::Media(asset) = value else { panic!("{value:?}") };
        let file = disk.assets.open_verified(asset, &Default::default(), &Default::default()).unwrap();
        let bytes = file.read_small(1 << 24, &Default::default()).unwrap();
        assert_eq!(memory.insert(&bytes).unwrap(), asset.hash);
    }
    for now in [&disk.assets, &memory] {
        for (id, params, inputs) in &steps {
            let actions = LocalActions::new(AssetStore::default());
            let missing = |made: &Result<Value, String>| made.as_ref().is_err_and(|error| error.contains("isn't in this project"));
            let made = actions.execute(id, params, inputs);
            assert!(missing(&made) || id == mesh::TURNTABLE, "{id}: {made:?}");
            actions.see_inputs(&work(id, params, inputs), now);
            let made = actions.execute(id, params, inputs);
            // What a test machine may not have.
            let lacks = |error: &String| error.contains("GPU") || error.contains("[media]");
            assert!(made.is_ok() || made.as_ref().is_err_and(lacks), "{id}: {made:?}");
        }
        // A font that isn't there is left out.
        let actions = LocalActions::new(AssetStore::default());
        let (params, lato) = (lettering(std::slice::from_ref(&font)), actions.execute(layers::ID, &lettering(&[]), &[]).unwrap());
        assert_eq!(actions.execute(layers::ID, &params, &[]).unwrap(), lato);
        actions.see_inputs(&work(layers::ID, &params, &[]), now);
        assert_ne!(actions.execute(layers::ID, &params, &[]).unwrap(), lato);
        // What every video step and the Timeline read their videos and sounds with.
        let actions = LocalActions::new(AssetStore::default());
        actions.see_inputs(&work(nodecraft_nodes::video_edit::IDS[0], &ParamValues::new(), &[Value::List(vec![video.clone()])]), now);
        assert_eq!(*actions.video_bytes(Some(&video), false, "", &Step::new(Watch::quiet(&|| false))).unwrap(), *MP4);
    }
}
