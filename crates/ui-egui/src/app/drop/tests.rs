use super::super::tests::harness;
use super::*;
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_engine::import::MAX_FILES;
use std::{path::PathBuf, sync::Arc};

/// A file dropped by the test, read from a real path as eframe's would be.
#[derive(Debug)]
struct Dropped(PathBuf);
impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    /// The shell reads through its own bounded reader, never this unbounded one.
    fn bytes(&self) -> Result<Vec<u8>, String> {
        panic!("a dropped file must not be read whole")
    }
}

/// A temp folder per test, removed when the test ends.
struct Scratch(PathBuf);
impl Scratch {
    fn new(test: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("nodecraft-drop-{}-{test}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn drop_at(h: &mut Harness<'static, NodeCraftApp>, at: Pos2, paths: &[PathBuf]) {
    h.hover_at(at);
    h.run();
    for path in paths {
        h.input_mut().dropped_files.push(Arc::new(Dropped(path.clone())));
    }
    h.step();
    finish_drop(h);
}
fn finish_drop(h: &mut Harness<'static, NodeCraftApp>) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.state().drop_pending() {
        h.step();
        assert!(std::time::Instant::now() < end, "bounded asynchronous drop completion");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}
fn drop_harness() -> (Harness<'static, NodeCraftApp>, native::TestService) {
    let mut h = harness();
    let worker = native::TestService::filesystem();
    h.state_mut().drop_acquisition.service = Ok(worker.service.clone());
    (h, worker)
}

#[test]
fn typed_clipboard_files_use_bounded_drop_acquisition_and_one_undo() {
    let scratch = Scratch::new("clipboard633");
    let png = nodecraft_media::encode_png(4, 4, &[90; 64], &Default::default()).unwrap();
    let paths = vec![scratch.write("note.txt", b"Public copied text"), scratch.write("picture.png", &png)];
    let (mut h, _worker) = drop_harness();
    h.state_mut().image_paste.files_reader = Some(Arc::new(move || Ok(Some(paths.clone()))));
    h.state_mut().image_paste.reader = Arc::new(|| Err("File-reference arbitration must never read image pixels".into()));
    let before = h.state().session.document().clone();
    h.hover_at(Pos2::new(600.0, 300.0));
    h.run();
    // Finder provides both typed references and a plain-text list of these names.
    h.event(egui::Event::Paste("note.txt\npicture.png".into()));
    h.event(egui::Event::Key { key: egui::Key::V, physical_key: None, pressed: false, repeat: false, modifiers: egui::Modifiers::COMMAND });
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        h.step();
        if !h.state().image_paste_pending() && !h.state().drop_pending() {
            break;
        }
        assert!(std::time::Instant::now() < end, "bounded copied-file delivery");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let existing = before.canvases().get(&h.state().canvas).unwrap().nodes();
    let added: Vec<_> = nodes(&h).into_iter().filter(|node| !existing.contains_key(&node.id)).collect();
    assert_eq!(added.len(), 2, "{:?}", h.state().notice);
    assert!(added.iter().any(|node| node.kind == "source.text"));
    assert!(added.iter().any(|node| node.kind == "source.image"));
    let world = h.state().view.to_world(h.state().viewport.min, Pos2::new(600.0, 300.0));
    let tokens = h.state().theme.tokens();
    for node in &added {
        let expected = world + egui::vec2(if node.kind == "source.image" { tokens.card_width + tokens.card_padding * 4.0 } else { 0.0 }, 0.0);
        let rect = super::super::payload_rect(&h.state().session, h.state().canvas, node, tokens);
        assert!((rect.center() - expected).length() < 1.0, "copied files use the same payload centering as native drops");
    }
    assert!(h.state().notice.is_none());
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run();
    assert_eq!(h.state().session.document(), &before);
}

fn nodes(h: &Harness<'static, NodeCraftApp>) -> Vec<nodecraft_graph::Node> {
    h.state().session.document().canvases().get(&h.state().canvas).unwrap().nodes().values().cloned().collect()
}

/// Looks at the window whenever it is asked for its path.
#[derive(Debug)]
struct Asking(egui::Context, PathBuf);
impl egui::DroppedFile for Asking {
    fn path(&self) -> &std::path::Path {
        self.0.input(|i| i.time);
        &self.1
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        panic!("a dropped file must not be read whole")
    }
}

/// egui locks its input while it is read. Whatever a dropped file does, and whatever the worker's lock waits
/// for, happens outside of that: a release build would stand still for good.
#[test]
fn dropped_files_are_looked_at_with_egui_unlocked() {
    let (mut h, _worker) = drop_harness();
    let scratch = Scratch::new("unlocked");
    let path = scratch.write("note.txt", b"Dropped words");
    let count = nodes(&h).len();
    h.hover_at(Pos2::new(700.0, 150.0));
    h.run();
    let ctx = h.ctx.clone();
    h.input_mut().dropped_files.push(Arc::new(Asking(ctx, path)));
    h.step();
    finish_drop(&mut h);
    assert_eq!(nodes(&h).len(), count + 1, "{:?}", h.state().notice);
}

#[test]
fn dropped_files_become_nodes_at_the_pointer_as_one_undo_step() {
    let (mut h, _worker) = drop_harness();
    let before = h.state().session.document().clone();
    let png = nodecraft_media::encode_png(4, 4, &[90; 64], &Default::default()).unwrap();
    let scratch = Scratch::new("nodes");
    let paths = [scratch.write("note.txt", b"Dropped words"), scratch.write("pic.png", &png)];
    let at = Pos2::new(700.0, 150.0);
    drop_at(&mut h, at, &paths);
    let existing = before.canvases().get(&h.state().canvas).unwrap().nodes().clone();
    let added: Vec<_> = nodes(&h).into_iter().filter(|n| !existing.contains_key(&n.id)).collect();
    assert_eq!(added.len(), 2, "{:?}", h.state().notice);
    let text = added.iter().find(|n| n.kind == "source.text").unwrap();
    assert_eq!(text.params.get("text"), Some(&nodecraft_types::Value::Text("Dropped words".into())));
    assert!(added.iter().any(|n| n.kind == "source.image"));
    let world = h.state().view.to_world(h.state().viewport.min, at);
    let t = *h.state().theme.tokens();
    for (index, kind) in ["source.text", "source.image"].into_iter().enumerate() {
        let node = added.iter().find(|node| node.kind == kind).unwrap();
        let rect = super::super::payload_rect(&h.state().session, h.state().canvas, node, &t);
        let expected = world + egui::Vec2::new(index as f32 * (t.card_width + t.card_padding * 4.0), 0.0);
        assert!((rect.center() - expected).length() < 1.0, "actual {kind} geometry must center under pointer/grid");
    }
    assert_eq!(h.state().selection.nodes(), &added.iter().map(|n| n.id).collect());
    assert!(h.state().notice.is_none());
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run();
    assert_eq!(h.state().session.document(), &before, "one undo removes the whole drop");
}

/// Only a sheet has rows: on a canvas a table is a card beside the pictures it is dropped with (#1251).
#[test]
fn a_table_dropped_on_a_canvas_with_a_picture_is_a_card_of_its_own() {
    let (mut h, _worker) = drop_harness();
    let before = nodes(&h).len();
    let png = nodecraft_media::encode_png(4, 4, &[90; 64], &Default::default()).unwrap();
    let scratch = Scratch::new("table1251");
    drop_at(&mut h, Pos2::new(700.0, 150.0), &[scratch.write("shots.csv", b"Prompt,Steps\na fox,20\n"), scratch.write("pic.png", &png)]);
    let all = nodes(&h);
    assert_eq!(all.len(), before + 2, "{:?}", h.state().notice);
    assert!(h.state().notice.is_none() && ["source.text", "source.image"].iter().all(|kind| all.iter().any(|node| node.kind == *kind)));
}

/// Exercises the real acquisition → configured video service → atomic import → timeline path.
/// No provider calls; the two explicit environment paths opt into installed local tools.
#[test]
#[ignore = "runs explicitly configured ffmpeg and ffprobe"]
fn imported_video_lengths_reach_timeline_before_any_render() {
    use nodecraft_types::{EdgeId, NodeId, Value};
    let ffmpeg = nodecraft_media::video_test_tool("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap();
    let ffprobe = nodecraft_media::video_test_tool("NODECRAFT_VIDEO_TEST_FFPROBE").unwrap();
    let scratch = Scratch::new("video-lengths572");
    let (mut h, _worker) = drop_harness();
    let canvas = h.state().canvas;
    let timeline = NodeId::from_bytes([57; 16]);
    h.state_mut()
        .session
        .dispatch("node.create", &serde_json::json!({"canvas": canvas, "id": timeline, "kind": "video.timeline", "pos": {"x": 100, "y": 400}}))
        .unwrap();
    let mut order = 0u8;
    for (name, codec, fragmented, configured) in [
        ("ordinary.mp4", "libx264", false, false),
        ("ordinary.webm", "libvpx-vp9", false, false),
        ("ordinary.mov", "libx264", false, false),
        ("fragmented.mp4", "libx264", true, false),
        ("fragmented.mp4", "libx264", true, true),
    ] {
        let path = scratch.0.join(name);
        let mut command = std::process::Command::new(&ffmpeg);
        command.args([
            "-v",
            "error",
            "-nostdin",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=green:s=64x48:r=4",
            "-t",
            "0.5",
            "-an",
            "-c:v",
            codec,
            "-pix_fmt",
            "yuv420p",
        ]);
        if fragmented {
            command.args(["-movflags", "empty_moov+frag_keyframe+default_base_moof"]);
        }
        assert!(command.arg(&path).status().unwrap().success());
        let bytes = std::fs::read(&path).unwrap();
        let header = nodecraft_media::probe_movie(&bytes).unwrap();
        assert_eq!(header.duration_ms, if fragmented { None } else { Some(500) });
        h.state_mut().videos.configure(configured.then_some((ffmpeg.as_path(), ffprobe.as_path())));
        let before: std::collections::BTreeSet<_> = nodes(&h).into_iter().map(|node| node.id).collect();
        drop_at(&mut h, Pos2::new(600.0, 300.0), &[path]);
        let added = nodes(&h).into_iter().find(|node| !before.contains(&node.id)).unwrap();
        let Some(Value::Media(asset)) = added.params.get("asset") else { panic!("video source") };
        let expected = if fragmented && !configured { None } else { Some(500) };
        assert_eq!(asset.meta.duration_ms, expected, "{name}, configured={configured}");
        assert_eq!((asset.meta.width, asset.meta.height), (Some(64), Some(48)));
        order += 1;
        h.state_mut()
            .session
            .dispatch(
                "edge.connect",
                &serde_json::json!({"canvas": canvas, "edge": {
                    "id": EdgeId::from_bytes([order; 16]), "from": {"node": added.id, "port": "out"},
                    "to": {"node": timeline, "port": "clips"}, "order": order
                }}),
            )
            .unwrap();
        let listed = h.state_mut().session.dispatch("timeline.list", &serde_json::json!({"canvas": canvas, "id": timeline})).unwrap();
        let clip = listed["clips"].as_array().unwrap().last().unwrap();
        assert_eq!(clip["media_us"], serde_json::json!(expected.map(|ms| ms * 1000)), "{listed}");
        assert!(nodes(&h).iter().all(|node| node.history.is_empty()), "no playback/render generated these facts");
    }
}

#[test]
fn unsupported_and_oversized_files_are_skipped_with_a_notice() {
    let (mut h, _worker) = drop_harness();
    let count = nodes(&h).len();
    let scratch = Scratch::new("skips");
    let big = scratch.write("big.bin", &vec![0u8; MAX_DROP_BYTES + 1]);
    let pdf = scratch.write("paper.pdf", b"%PDF-1.7\n");
    drop_at(&mut h, Pos2::new(600.0, 300.0), &[big, pdf]);
    assert_eq!(nodes(&h).len(), count);
    assert_eq!(h.state().notice.as_deref(), Some("big.bin wasn't added: files over 16 MiB can't be added (and 1 more files weren't)."));
    assert!(!h.state().session.can_undo());
    let missing = std::env::temp_dir().join("nodecraft-drop-does-not-exist.txt");
    drop_at(&mut h, Pos2::new(600.0, 300.0), &[missing]);
    assert_eq!(h.state().notice.as_deref(), Some("nodecraft-drop-does-not-exist.txt wasn't added: the file can't be read."));
    // A dropped folder goes to a Folder card instead; nothing in this one can be held.
    drop_at(&mut h, Pos2::new(600.0, 300.0), std::slice::from_ref(&scratch.0));
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.state().folder_import_busy() {
        h.step();
        assert!(std::time::Instant::now() < end, "bounded folder import");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let notice = h.state().notice.clone().unwrap_or_default();
    assert!(notice.starts_with("nothing in nodecraft-drop-") && notice.contains("can be added"), "{notice}");
    assert_eq!(nodes(&h).len(), count);
}

#[test]
fn a_drop_reads_at_most_its_total_and_its_file_count() {
    let (mut h, _worker) = drop_harness();
    let scratch = Scratch::new("totals");
    // Four text-free files of almost 16 MiB: the fourth would pass the drop's 48 MiB and isn't read.
    let big: Vec<PathBuf> = (0..4u8).map(|n| scratch.write(&format!("{n}.bin"), &vec![b'a' + n; MAX_DROP_BYTES - 1])).collect();
    drop_at(&mut h, Pos2::new(600.0, 300.0), &big);
    let notice = h.state().notice.clone().unwrap_or_default();
    assert!(notice.starts_with("3.bin wasn't added: a drop reads at most 48 MiB"), "{notice}");
    // 40 tiny text files: 32 are added, the rest are counted in the notice.
    let many: Vec<PathBuf> = (0..40).map(|n| scratch.write(&format!("t{n}.txt"), format!("note {n}").as_bytes())).collect();
    let before = nodes(&h).len();
    drop_at(&mut h, Pos2::new(300.0, 300.0), &many);
    assert_eq!(nodes(&h).len(), before + MAX_FILES);
    assert!(h.state().notice.as_deref().is_some_and(|n| n.contains("at most 32 files")), "{:?}", h.state().notice);
}

#[cfg(unix)]
#[test]
fn a_dropped_fifo_is_refused_without_blocking_the_worker() {
    let (mut h, _worker) = drop_harness();
    let scratch = Scratch::new("fifo");
    let fifo = scratch.0.join("pipe.txt");
    assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
    // No writer ever opens it: a blocking open would hold the worker until the deadline.
    drop_at(&mut h, Pos2::new(600.0, 300.0), std::slice::from_ref(&fifo));
    assert_eq!(h.state().notice.as_deref().map(|n| n.ends_with("only files can be added, not folders or devices.")), Some(true), "{:?}", h.state().notice);
    let before = nodes(&h).len();
    let text = scratch.write("after.txt", b"still reading");
    drop_at(&mut h, Pos2::new(600.0, 300.0), &[text]);
    assert_eq!(nodes(&h).len(), before + 1, "the worker is free again: {:?}", h.state().notice);
}

#[test]
fn hdr394_drop_shows_an_actionable_notice_without_adding_nodes() {
    let (mut h, _worker) = drop_harness();
    let count = nodes(&h).len();
    let scratch = Scratch::new("hdr394");
    let exr = scratch.write("sample.exr", b"\x76\x2f\x31\x01");
    drop_at(&mut h, Pos2::new(600.0, 300.0), &[exr]);
    assert_eq!(h.state().notice.as_deref(), Some("sample.exr wasn't added: HDR images can't be added yet; convert to PNG or JPEG first."));
    assert_eq!(nodes(&h).len(), count);
    assert!(!h.state().session.can_undo());
    let hdr = scratch.write("sample.hdr", b"#?RGBE\n");
    drop_at(&mut h, Pos2::new(600.0, 300.0), &[hdr]);
    assert_eq!(h.state().notice.as_deref(), Some("sample.hdr wasn't added: HDR images can't be added yet; convert to PNG or JPEG first."));
    assert_eq!(nodes(&h).len(), count);
    assert!(!h.state().session.can_undo());
}

#[test]
fn a_dropped_pdf_becomes_a_pdf_card_showing_its_page_count() {
    let (mut h, _worker) = drop_harness();
    let before = nodes(&h);
    let scratch = Scratch::new("pdf");
    let paper = scratch.write("paper.pdf", &nodecraft_media::pdf_fixture::pdf(&["BT /F1 12 Tf 20 150 Td (Hello) Tj ET", ""]));
    drop_at(&mut h, Pos2::new(700.0, 400.0), &[paper]);
    let added: Vec<_> = nodes(&h).into_iter().filter(|n| !before.iter().any(|b| b.id == n.id)).collect();
    let [document] = added.as_slice() else { panic!("one node: {:?}", h.state().notice) };
    assert_eq!(document.kind, nodecraft_nodes::document::SOURCE);
    h.run();
    assert!(h.query_by_label("PDF, 2 pages").is_some(), "the card says how many pages the PDF has");
}

#[test]
fn a_dropped_comfyui_workflow_asks_for_the_servers_nodes_then_becomes_its_card() {
    let (mut h, _worker) = drop_harness();
    let workflow =
        br#"{"1": {"class_type": "CLIPTextEncode", "inputs": {"text": "a red fox"}}, "2": {"class_type": "SaveImage", "inputs": {"images": ["1", 0]}}}"#;
    let scratch = Scratch::new("comfy");
    let path = scratch.write("fox.json", workflow);
    let before = nodes(&h).len();
    drop_at(&mut h, Pos2::new(700.0, 150.0), std::slice::from_ref(&path));
    assert_eq!(nodes(&h).len(), before);
    let notice = h.state().notice.clone().unwrap_or_default();
    assert!(notice.contains("fox.json") && notice.contains("Read ComfyUI server nodes"), "{notice}");
    // A file left out is a warning (#1110); it outlives the slot, so dismiss it before counting.
    assert_eq!(h.state().notices.kind_of(&notice), Some(crate::app::notices::NoticeKind::Warning));
    h.run();
    h.get_by_role_and_label(egui::accesskit::Role::Button, crate::app::notices::DISMISS).click();
    h.run();

    let info = br#"{"CLIPTextEncode": {"input": {"required": {"text": ["STRING", {}]}}, "output": ["IMAGE"]},
        "SaveImage": {"input": {"required": {"images": ["IMAGE", {}]}}, "output": [], "output_node": true}}"#;
    let catalog = nodecraft_engine::comfy_workflow_cmds::NodeCatalog::parse(info).unwrap().0;
    nodecraft_engine::comfy_workflow_cmds::finish(&mut h.state_mut().session, 1, Ok(Arc::new(catalog).into()));
    drop_at(&mut h, Pos2::new(700.0, 150.0), &[path]);
    let card = nodes(&h).into_iter().find(|n| n.kind == nodecraft_nodes::comfy_workflow::ID).expect("the workflow's card");
    assert_eq!(card.title, "fox");
    h.run();
    assert_eq!(crate::app::tests::named_outside_wiring(&h, "fox"), 1);
}

#[test]
fn a_missing_file_acquisition_service_does_not_discard_plain_clipboard_text() {
    let mut h = harness();
    h.state_mut().drop_acquisition.service = Err(native::Failure::Allocation);
    h.state_mut().image_paste.files_reader = Some(Arc::new(|| Ok(None)));
    h.state_mut().image_paste.reader = Arc::new(|| panic!("text must not read clipboard pixels"));
    let before = h.state().session.document().clone();
    h.hover_at(Pos2::new(650.0, 180.0));
    h.run();
    h.event(egui::Event::Paste("Public text with no file service".into()));
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        h.step();
        if !h.state().image_paste_pending() {
            break;
        }
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let old = before.canvases().get(&h.state().canvas).unwrap().nodes();
    let added: Vec<_> = nodes(&h).into_iter().filter(|n| !old.contains_key(&n.id)).collect();
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].params.get("text"), Some(&nodecraft_types::Value::Text("Public text with no file service".into())));
    assert!(h.state().notice.is_none());
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run();
    assert_eq!(h.state().session.document(), &before);
}

/// Files dropped onto a Batch Generate sheet (#163) become sources on the sheet, which its
/// References menu wires into rows; they are never rows themselves.
#[test]
fn files_dropped_onto_a_sheet_become_its_sources() {
    let (mut h, _worker) = drop_harness();
    let sheet = nodecraft_types::CanvasId::from_bytes([0x63; 16]);
    h.state_mut().session.dispatch("sheet.create", &serde_json::json!({"canvas": sheet, "title": "Mugs"})).unwrap();
    h.state_mut().open_canvas(sheet);
    h.run();
    assert!(h.state().on_sheet());
    let png = nodecraft_media::encode_png(4, 4, &[90; 64], &Default::default()).unwrap();
    let scratch = Scratch::new("sheet163");
    drop_at(&mut h, Pos2::new(700.0, 300.0), &[scratch.write("pic.png", &png)]);
    let canvas = h.state().session.document().canvases().get(&sheet).unwrap();
    let kinds: Vec<&str> = canvas.nodes().values().map(|node| node.kind.as_str()).collect();
    assert_eq!(kinds, ["source.image"], "{:?}", h.state().notice);
    assert!(nodecraft_engine::sheet_cmds::rows(canvas).is_empty(), "a source is not a row");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run();
    assert!(h.state().session.document().canvases().get(&sheet).unwrap().nodes().is_empty(), "one undo step");
}

/// Drops a picture and rebuilds what it says made it: the picture is added either way, the offer
/// waits for an answer, and the cards land beside it without running.
#[test]
fn a_dropped_picture_offers_to_rebuild_its_cards() {
    use crate::app::recipe::tests::{evidence, png, press};
    let recipe = serde_json::json!({"nodecraft_recipe": 1, "app": "1.0.0", "jobs": [{"kind": "generation.image", "provider": "openai-images",
        "model": "openai-images.flare", "provider_model": "gpt-image-2.5-flare-2026-09-08",
        "params": {"size": "1536x1024", "quality": "high", "gone": 3},
        "inputs": [{"role": "prompt", "text": "A red fox in the snow"}]}]})
    .to_string();
    let mut with_recipe = nodecraft_media::PngTextWriter::new(Vec::new(), nodecraft_engine::recipe::KEYWORD, &recipe).unwrap();
    std::io::Write::write_all(&mut with_recipe, &png()).unwrap();
    let made = with_recipe.finish().unwrap().0;
    let mut spoilt = nodecraft_media::PngTextWriter::new(Vec::new(), nodecraft_engine::recipe::KEYWORD, "{\"nodecraft_recipe\": 9}").unwrap();
    std::io::Write::write_all(&mut spoilt, &png()).unwrap();
    let spoilt = spoilt.finish().unwrap().0;

    let (mut h, _worker) = drop_harness();
    let scratch = Scratch::new("recipe");
    let fox = scratch.write("fox.png", &made);
    let plain = scratch.write("plain.png", &png());
    let before = nodes(&h).len();
    drop_at(&mut h, Pos2::new(700.0, 150.0), std::slice::from_ref(&plain));
    h.run();
    assert!(!h.state().has_offer(), "a plain picture offers nothing");

    drop_at(&mut h, Pos2::new(700.0, 420.0), std::slice::from_ref(&fox));
    h.run();
    assert_eq!(nodes(&h).len(), before + 2, "the picture is added as a picture");
    let picture = h.state().selection.nodes().first().and_then(|id| nodes(&h).into_iter().find(|node| node.id == *id)).expect("the picture");
    h.get_by_label("fox.png has a NodeCraft recipe");
    h.get_by_label("1 card using openai-images.flare. Nothing runs until you run it.");
    evidence(&mut h, "9-drop-offer");
    // It waits: notices time out, this doesn't.
    h.input_mut().time = Some(1000.0);
    h.step();
    // The clock goes on, or the next notice would never finish fading in.
    h.input_mut().time = None;
    h.run();
    press(&mut h, "Rebuild as cards");
    h.run();
    assert!(!h.state().has_offer());
    let card = nodes(&h).into_iter().find(|node| node.kind == "generation.image" && node.history.is_empty()).expect("the rebuilt card");
    let text = |value: &str| nodecraft_types::Value::Text(value.into());
    assert_eq!((card.params.get("prompt"), card.params.get("quality")), (Some(&text("A red fox in the snow")), Some(&text("high"))));
    assert!(card.pos.x > picture.pos.x && (card.pos.y - picture.pos.y).abs() < 2000.0, "beside its picture");
    assert!(h.state().selection.contains(card.id));
    let app = h.state();
    let t = app.theme.tokens();
    let shown = app.view.rect_to_screen(app.viewport.min, crate::app::payload_rect(&app.session, app.canvas, &card, t));
    assert!(app.usable_canvas(t).contains_rect(shown), "clear of the bars: {shown:?} in {:?}", app.usable_canvas(t));
    let told = h.state().notice.clone().unwrap_or_default();
    assert!(told.starts_with("Added the card. Run it when you\u{2019}re ready.\nThe setting") && told.contains("gone"), "{told}");
    evidence(&mut h, "10-rebuilt");
    // One undo takes the card away and leaves the picture.
    let canvas = h.state().canvas;
    h.state_mut().session.dispatch("edit.undo", &serde_json::json!({})).unwrap();
    let left = h.state().session.document().canvases()[&canvas].nodes();
    assert!(!left.contains_key(&card.id) && left.contains_key(&picture.id));

    // Declined, and undone with its picture.
    drop_at(&mut h, Pos2::new(300.0, 150.0), &[fox.clone(), fox.clone()]);
    h.run();
    press(&mut h, "Not now");
    h.run();
    assert!(h.state().has_offer(), "one more");
    h.state_mut().session.dispatch("edit.undo", &serde_json::json!({})).unwrap();
    h.run();
    assert!(!h.state().has_offer(), "its picture is gone");

    // What can't be used is said, not offered.
    drop_at(&mut h, Pos2::new(300.0, 150.0), &[scratch.write("later.png", &spoilt)]);
    h.run();
    assert!(!h.state().has_offer());
    let notice = h.state().notice.clone().unwrap_or_default();
    assert!(notice.starts_with("later.png says how it was made, but that can\u{2019}t be used:") && notice.contains("newer NodeCraft"), "{notice}");
}

/// A ComfyUI picture's workflow goes through the ordinary workflow import, which needs the
/// server's nodes: until they are read the offer says so and stays.
#[test]
fn a_dropped_comfyui_picture_offers_its_workflow() {
    use crate::app::recipe::tests::{evidence, png, press};
    let workflow =
        r#"{"1": {"class_type": "CLIPTextEncode", "inputs": {"text": "a red fox"}}, "2": {"class_type": "SaveImage", "inputs": {"images": ["1", 0]}}}"#;
    let mut picture = nodecraft_media::PngTextWriter::new(Vec::new(), "prompt", workflow).unwrap();
    std::io::Write::write_all(&mut picture, &png()).unwrap();
    let (mut h, _worker) = drop_harness();
    let scratch = Scratch::new("comfy-picture");
    let path = scratch.write("comfy_00001_.png", &picture.finish().unwrap().0);
    drop_at(&mut h, Pos2::new(700.0, 300.0), &[path]);
    h.run();
    h.get_by_label("comfy_00001_.png has a ComfyUI workflow");
    press(&mut h, "Rebuild as cards");
    h.run();
    assert!(h.state().has_offer(), "still there to try again");
    let notice = h.state().notice.clone().unwrap_or_default();
    assert!(notice.contains("hasn\u{2019}t read your ComfyUI server\u{2019}s nodes"), "{notice}");
    h.get_by_label("Read nodes");
    evidence(&mut h, "11-comfy-offer-needs-nodes");

    let info = br#"{"CLIPTextEncode": {"input": {"required": {"text": ["STRING", {}]}}, "output": ["IMAGE"]},
        "SaveImage": {"input": {"required": {"images": ["IMAGE", {}]}}, "output": [], "output_node": true}}"#;
    let catalog = nodecraft_engine::comfy_workflow_cmds::NodeCatalog::parse(info).unwrap().0;
    nodecraft_engine::comfy_workflow_cmds::finish(&mut h.state_mut().session, 1, Ok(Arc::new(catalog).into()));
    press(&mut h, "Rebuild as cards");
    h.run();
    let card = nodes(&h).into_iter().find(|n| n.kind == nodecraft_nodes::comfy_workflow::ID).expect("the workflow's card");
    assert_eq!(card.title, "comfy_00001_");
    assert!(!h.state().has_offer());
    assert!(!h.state().notice.as_deref().unwrap_or_default().contains("hasn"), "the old warning went");
    let shown = h.state().view.rect_to_screen(h.state().viewport.min, h.state().painted[&card.id]);
    assert!(h.state().viewport.contains_rect(shown), "the new card is on screen: {shown:?}");
    evidence(&mut h, "12-comfy-rebuilt");
}

/// An offer waits on the canvas its picture was dropped on, and hides none on another.
#[test]
fn each_canvas_has_its_own_offers() {
    use crate::app::recipe::tests::{evidence, made, press};
    let mut h = harness();
    let first = h.state().canvas;
    let other = nodecraft_types::CanvasId::from_bytes([0x64; 16]);
    let mut project = h.state().session.document().clone();
    nodecraft_graph::Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(other, "Other") }.apply(&mut project).unwrap();
    h.state_mut().replace_session(nodecraft_engine::Session::new(project).unwrap(), first).unwrap();
    let worker = native::TestService::filesystem();
    h.state_mut().drop_acquisition.service = Ok(worker.service.clone());
    h.run();
    let scratch = Scratch::new("offers");
    drop_at(&mut h, Pos2::new(700.0, 300.0), &[scratch.write("first.png", &made())]);
    h.run();
    h.get_by_label("first.png has a NodeCraft recipe");

    h.state_mut().open_canvas(other);
    h.run();
    assert!(!h.state().has_offer(), "it waits on its own canvas");
    let pair = [scratch.write("second.png", &made()), scratch.write("third.png", &made())];
    drop_at(&mut h, Pos2::new(700.0, 300.0), &pair);
    h.run();
    h.get_by_label("second.png has a NodeCraft recipe");
    h.get_by_label("Skip all 2");
    evidence(&mut h, "14-offer-on-second-canvas");
    press(&mut h, "Rebuild as cards");
    h.run();
    let cards = |h: &egui_kittest::Harness<'static, NodeCraftApp>, canvas| {
        h.state().session.document().canvases()[&canvas].nodes().values().filter(|node| node.kind == "generation.image" && node.history.is_empty()).count()
    };
    assert_eq!(cards(&h, other), 1);
    h.get_by_label("third.png has a NodeCraft recipe");
    drop_at(&mut h, Pos2::new(300.0, 500.0), &pair[..1]);
    h.run();
    press(&mut h, "Skip all 2");
    h.run();
    assert!(!h.state().has_offer());

    // Skipping there answered nothing here.
    let before = cards(&h, first);
    h.state_mut().open_canvas(first);
    h.run();
    h.get_by_label("first.png has a NodeCraft recipe");
    press(&mut h, "Rebuild as cards");
    h.run();
    assert_eq!(cards(&h, first), before + 1);
    assert!(!h.state().has_offer());
}

/// A recipe file is no source for a sheet's rows, and its cards don't fit there: that is said.
#[test]
fn a_recipe_file_dropped_on_a_sheet_says_where_it_goes() {
    let (mut h, _worker) = drop_harness();
    let sheet = nodecraft_types::CanvasId::from_bytes([0x63; 16]);
    h.state_mut().session.dispatch("sheet.create", &serde_json::json!({"canvas": sheet, "title": "Mugs"})).unwrap();
    h.state_mut().open_canvas(sheet);
    h.run();
    let scratch = Scratch::new("sheet-recipe");
    drop_at(&mut h, Pos2::new(700.0, 300.0), &[scratch.write("fox.jpg.recipe.json", crate::app::recipe::tests::RECIPE.as_bytes())]);
    h.run();
    assert!(h.state().session.document().canvases()[&sheet].nodes().is_empty() && !h.state().has_offer());
    let said = "fox.jpg.recipe.json is a recipe, and a sheet can\u{2019}t hold its cards. Open a canvas and drop it there.";
    assert_eq!(h.state().notice.as_deref(), Some(said));
    crate::app::recipe::tests::evidence(&mut h, "15-recipe-on-sheet");
}
