use crate::Session;
use nodecraft_graph::{Canvas, Change, Position, Project};
use nodecraft_types::{AssetRef, CanvasId, ErrorKind, MediaMeta, NodeId, ParamValues, ProjectId, Value};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

const CANVAS: CanvasId = CanvasId::from_bytes([1; 16]);
const IMG: NodeId = NodeId::from_bytes([3; 16]);
const TXT: NodeId = NodeId::from_bytes([4; 16]);
const GONE: NodeId = NodeId::from_bytes([5; 16]);
const LOST: NodeId = NodeId::from_bytes([6; 16]);
const DECK: NodeId = NodeId::from_bytes([9; 16]);

/// A 2×2 blue PNG.
fn blue() -> Vec<u8> {
    nodecraft_media::encode_png(2, 2, &[0, 0, 255, 255].repeat(4), &nodecraft_media::Limits::default()).unwrap()
}

/// An image source, a text source, an image source whose image isn't in the project, and a
/// 200×100 white deck. Slide one draws a red box, the image, the text, a source whose node is
/// gone, and a text layer; slide two draws the lost image.
fn session() -> Session {
    let kinds = nodecraft_nodes::Registry::builtins().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([2; 16]), "P").unwrap();
    Change::AddCanvas { canvas: Canvas::new(CANVAS, "C") }.apply(&mut project).unwrap();
    let png = blue();
    let asset = |bytes: &[u8]| AssetRef {
        hash: nodecraft_types::Blake3::from_bytes(*blake3::hash(bytes).as_bytes()),
        mime: "image/png".parse().unwrap(),
        meta: MediaMeta { width: Some(2), height: Some(2), ..MediaMeta::default() },
    };
    for (id, kind, x, param) in [
        (IMG, "source.image", 0.0, ("asset", Value::Media(asset(&png)))),
        (TXT, "source.text", 400.0, ("text", Value::Text("Hello".into()))),
        (LOST, "source.image", 800.0, ("asset", Value::Media(asset(b"never imported")))),
    ] {
        let mut node = kinds.get(kind).unwrap().instantiate_instance(id, BTreeMap::new(), &ParamValues::new()).unwrap();
        node.pos = Position { x, y: 0.0 };
        node.params.insert(param.0.into(), param.1);
        Change::AddNode { canvas: CANVAS, node }.apply(&mut project).unwrap();
    }
    let mut s = Session::new(project).unwrap();
    s.import_asset(&png).unwrap();
    s.dispatch("deck.create", &json!({"canvas": CANVAS, "id": DECK, "pos": {"x": 900, "y": 0}})).unwrap();
    for (name, value) in [("width", 200), ("height", 100)] {
        s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": DECK, "name": name, "value": {"type": "unsigned", "value": value.to_string()}})).unwrap();
    }
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": DECK, "name": "background", "value": {"type": "text", "value": "#ffffff"}})).unwrap();
    // Layers are placed by their centre; these are given by their top-left corner.
    let layer = |id: &str, x: u32, y: u32, w: u32, content: Json| json!({"id": id, "name": id, "x": x + w / 2, "y": y + 25, "width": w, "height": 50, "content": content});
    let source = |origin: NodeId| json!({"kind": "source", "origin": origin.to_string(), "nth": 0});
    let layers = [
        layer("box", 0, 0, 50, json!({"kind": "shape", "shape": "rectangle", "fill": "#ff0000"})),
        layer("image", 50, 0, 50, source(IMG)),
        layer("said", 100, 0, 100, source(TXT)),
        layer("gone", 0, 50, 100, source(GONE)),
        layer("title", 100, 50, 100, json!({"kind": "text", "text": "Hi", "size": 30, "color": "#000000"})),
    ];
    let lost = [layer("lost", 50, 25, 100, source(LOST))];
    s.dispatch("deck.set", &json!({"canvas": CANVAS, "id": DECK, "slides": [{"id": "one", "layers": layers}, {"id": "two", "layers": lost}]})).unwrap();
    s
}

fn params(path: &std::path::Path, extra: Json) -> Json {
    let mut p = json!({"canvas": CANVAS, "id": DECK, "path": path});
    if let (Json::Object(p), Json::Object(extra)) = (&mut p, extra) {
        p.extend(extra);
    }
    p
}

fn pixels(png: &[u8]) -> (u32, u32, Vec<u8>) {
    let (_, image) = nodecraft_media::decode_image(png, &nodecraft_media::Limits::default()).unwrap();
    let rgba = image.into_rgba8();
    (rgba.width(), rgba.height(), rgba.into_raw())
}

/// A slide has no recipe of its own, so one beside the picture it replaces goes with that picture.
#[test]
fn a_slide_that_replaces_a_picture_takes_its_recipe_file_away() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("one.png");
    let recipe = dir.path().join("one.png.recipe.json");
    std::fs::write(&path, b"an image").unwrap();
    std::fs::write(&recipe, r#"{"nodecraft_recipe": 1, "jobs": []}"#).unwrap();
    let mut s = session();
    let slide = params(&path, json!({"format": "png", "slide": "one", "overwrite": true}));
    let out = s.dispatch("deck.export", &slide).unwrap();
    assert_eq!((&out["old_recipe"], out.get("recipe")), (&json!("removed"), None));
    assert!(!recipe.exists());
    let png = std::fs::read(&path).unwrap();
    assert!(crate::recipe::find(&mut std::io::Cursor::new(&png)).unwrap().is_none());
    assert_eq!(s.dispatch("deck.export", &slide).unwrap().get("old_recipe"), None);
}

/// A recipe file whose picture was moved away stays when a slide takes that name, and is told of.
#[test]
fn a_recipe_file_under_a_slides_name_is_left_and_reported() {
    let dir = tempfile::tempdir().unwrap();
    let recipe = r#"{"nodecraft_recipe": 1, "jobs": []}"#;
    std::fs::write(dir.path().join("Talk-1.png.recipe.json"), recipe).unwrap();
    std::fs::write(dir.path().join("Talk-2.png.recipe.json"), "my notes").unwrap();
    let mut s = session();
    let files = json!([{"slide": "one", "file": "Talk-1.png", "old_recipe": "left"}, {"slide": "two", "file": "Talk-2.png"}]);
    assert_eq!(s.dispatch("deck.export_images", &images(dir.path(), json!({}))).unwrap()["files"], files);
    assert_eq!(std::fs::read_to_string(dir.path().join("Talk-1.png.recipe.json")).unwrap(), recipe);

    // In the background the status says the same, and counts it while it runs.
    std::fs::remove_file(dir.path().join("Talk-1.png")).unwrap();
    std::fs::remove_file(dir.path().join("Talk-2.png")).unwrap();
    let runner = std::sync::Arc::new(Held::default());
    s.set_export_runner(runner.clone());
    s.dispatch("deck.export_images", &images(dir.path(), json!({"background": true}))).unwrap();
    runner.0.lock().unwrap().take().unwrap().run();
    let status = s.dispatch("export.status", &json!({})).unwrap()["export"].clone();
    assert_eq!(status["result"]["files"], files);
    assert_eq!(status["progress"], json!({"completed": 2, "total": 2, "written": 2, "failed": 0, "recipes_left": 1}));
}

#[test]
fn a_slide_exports_as_the_presenter_draws_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("one.png");
    let mut s = session();
    let revision = s.revision();
    let out = s.dispatch("deck.export", &params(&path, json!({"format": "png", "slide": "one"}))).unwrap();
    let png = std::fs::read(&path).unwrap();
    assert_eq!(out, json!({"bytes": png.len(), "slides": 1, "missing": [{"slide": "one", "layer": "gone"}]}));
    assert_eq!(s.revision(), revision, "exporting doesn't edit the document");

    let (width, height, rgba) = pixels(&png);
    assert_eq!((width, height), (200, 100), "the slide is drawn at the deck's size");
    let at = |x: u32, y: u32| <[u8; 4]>::try_from(&rgba[((y * width + x) * 4) as usize..][..4]).unwrap();
    assert_eq!(at(25, 25), [255, 0, 0, 255], "the shape");
    assert_eq!(at(75, 25), [0, 0, 255, 255], "the image source");
    assert_eq!(at(50, 75), [255, 255, 255, 255], "the gone source is an empty box…");
    assert_ne!(at(0, 75), [255, 255, 255, 255], "…with an outline");
    let inked = |x0: u32, y0: u32| (x0..x0 + 100).flat_map(|x| (y0..y0 + 50).map(move |y| (x, y))).filter(|&(x, y)| at(x, y)[0] < 128).count();
    assert!(inked(100, 0) > 20, "the text source's text is drawn");
    assert!(inked(100, 50) > 20, "the text layer is drawn");

    // The same slide always exports to the same bytes.
    let again = dir.path().join("again.png");
    s.dispatch("deck.export", &params(&again, json!({"format": "png", "slide": "one"}))).unwrap();
    assert_eq!(std::fs::read(&again).unwrap(), png);
}

#[test]
fn a_deck_exports_as_one_pdf_page_per_slide() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("deck.pdf");
    let mut s = session();
    let out = s.dispatch("deck.export", &params(&path, json!({"format": "pdf"}))).unwrap();
    assert_eq!(out["slides"], json!(2));
    let missing = json!([{"slide": "one", "layer": "gone"}, {"slide": "two", "layer": "lost"}]);
    assert_eq!(out["missing"], missing, "an image that isn't in the project is an empty box too");
    let pdf = std::fs::read(&path).unwrap();
    let limits = nodecraft_media::DocumentLimits::default();
    assert_eq!(nodecraft_media::probe_document(&pdf, &limits).unwrap().pages, 2);
    let page = nodecraft_media::Document::open(&pdf, &limits).unwrap().render(0, 200, [255; 4]).unwrap();
    assert_eq!((page.width, page.height), (200, 100));
    assert_eq!(&page.rgba[((25 * 200 + 25) * 4)..][..4], [255, 0, 0, 255]);

    let again = dir.path().join("again.pdf");
    s.dispatch("deck.export", &params(&again, json!({"format": "pdf"}))).unwrap();
    assert_eq!(std::fs::read(&again).unwrap(), pdf, "exports are deterministic");
    let one = dir.path().join("one.pdf");
    let out = s.dispatch("deck.export", &params(&one, json!({"format": "pdf", "slide": "two"}))).unwrap();
    assert_eq!(out["missing"], json!([{"slide": "two", "layer": "lost"}]));
    let page = nodecraft_media::Document::open(&std::fs::read(&one).unwrap(), &limits).unwrap().render(0, 200, [255; 4]).unwrap();
    let at = |x: usize, y: usize| &page.rgba[((y * 200 + x) * 4)..][..4];
    assert_eq!(at(100, 50), [255, 255, 255, 255], "the lost image's box is empty…");
    assert_ne!(at(50, 50), [255, 255, 255, 255], "…with an outline");
}

#[test]
fn bad_exports_are_refused_before_anything_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.png");
    let mut s = session();
    let refused = |s: &mut Session, p: Json| s.dispatch("deck.export", &p).unwrap_err().kind;
    assert_eq!(refused(&mut s, params(&path, json!({"format": "png"}))), ErrorKind::InvalidInput, "a PNG needs a slide");
    assert_eq!(refused(&mut s, params(&path, json!({"format": "png", "slide": "nope"}))), ErrorKind::NotFound);
    assert_eq!(refused(&mut s, params(&path, json!({"format": "gif", "slide": "one"}))), ErrorKind::InvalidInput);
    assert_eq!(refused(&mut s, params(std::path::Path::new("relative.png"), json!({"format": "png", "slide": "one"}))), ErrorKind::InvalidInput);
    let other = json!({"canvas": CANVAS, "id": IMG, "format": "pdf", "path": path});
    assert_eq!(refused(&mut s, other), ErrorKind::InvalidInput, "only a deck has slides");
    assert!(!path.exists());

    std::fs::write(&path, b"mine").unwrap();
    let kept = s.dispatch("deck.export", &params(&path, json!({"format": "png", "slide": "one"}))).unwrap_err();
    assert_eq!(kept.kind, ErrorKind::Conflict);
    assert_eq!(std::fs::read(&path).unwrap(), b"mine");
    s.dispatch("deck.export", &params(&path, json!({"format": "png", "slide": "one", "overwrite": true}))).unwrap();
    assert_ne!(std::fs::read(&path).unwrap(), b"mine");
}

#[test]
fn a_pdf_past_the_pixel_budget_is_refused() {
    let mut s = session();
    for (name, value) in [("width", 4096), ("height", 4096)] {
        s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": DECK, "name": name, "value": {"type": "unsigned", "value": value.to_string()}})).unwrap();
    }
    let slides: Vec<Json> = (0..20).map(|n| json!({"id": format!("s{n}")})).collect();
    s.dispatch("deck.set", &json!({"canvas": CANVAS, "id": DECK, "slides": slides})).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let error = s.dispatch("deck.export", &params(&dir.path().join("big.pdf"), json!({"format": "pdf"}))).unwrap_err();
    assert_eq!(error.kind, ErrorKind::InvalidInput);
    assert!(error.message.contains("fewer slides"), "{}", error.message);
}

/// A test-only renamed bundled OFL font with a different em scale, so using its outlines is
/// observably different from silently drawing the bundled fallback. No new font asset ships.
fn small_lito() -> Vec<u8> {
    let mut bytes = include_bytes!("../../../../assets/fonts/Lato-Regular.ttf").to_vec();
    for (from, to) in [(&b"\0L\0a\0t\0o"[..], &b"\0L\0i\0t\0o"[..]), (b"Lato", b"Lito")] {
        let mut at = 0;
        while let Some(found) = bytes[at..].windows(from.len()).position(|window| window == from) {
            bytes[at + found..at + found + from.len()].copy_from_slice(to);
            at += found + from.len();
        }
    }
    let tables = usize::from(u16::from_be_bytes(bytes[4..6].try_into().unwrap()));
    let head = (0..tables).map(|n| 12 + n * 16).find(|&at| &bytes[at..at + 4] == b"head").unwrap();
    let offset = u32::from_be_bytes(bytes[head + 8..head + 12].try_into().unwrap()) as usize;
    bytes[offset + 18..offset + 20].copy_from_slice(&4096_u16.to_be_bytes());
    assert_eq!(nodecraft_actions::layers::font_info(&bytes).unwrap().name, "Lito");
    bytes
}

fn request_lito(s: &mut Session) {
    s.dispatch("deck.layer_update", &json!({"canvas": CANVAS, "id": DECK, "slide": "one", "layer": "title", "set": {"content": {"font": "Lito"}}})).unwrap();
}

#[test]
fn deck693_export_draws_imported_outlines_in_png_and_pdf_and_undo_restores_fallback() {
    for format in ["png", "pdf"] {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session();
        request_lito(&mut s);
        let before = dir.path().join(format!("before.{format}"));
        s.dispatch("deck.export", &params(&before, json!({"format": format, "slide": "one"}))).unwrap();
        let fallback = std::fs::read(&before).unwrap();
        crate::deck_cmds::fonts::import(&mut s, CANVAS, DECK, &small_lito(), None).unwrap();
        let revision = s.revision();
        let after = dir.path().join(format!("after.{format}"));
        s.dispatch("deck.export", &params(&after, json!({"format": format, "slide": "one"}))).unwrap();
        assert_ne!(blake3::hash(&std::fs::read(&after).unwrap()), blake3::hash(&fallback), "{format} must draw the imported font's different outlines");
        assert_eq!(s.revision(), revision, "drawing does not edit the deck");
        s.dispatch("edit.undo", &json!({})).unwrap();
        let undone = dir.path().join(format!("undone.{format}"));
        s.dispatch("deck.export", &params(&undone, json!({"format": format, "slide": "one"}))).unwrap();
        assert_eq!(std::fs::read(&undone).unwrap(), fallback, "removing the held font restores the same fallback");
    }
}

#[test]
fn an_export_names_the_characters_it_left_out() {
    let mut s = session();
    let dir = tempfile::tempdir().unwrap();
    let export = |s: &mut Session, text: &str, name: &str| {
        s.dispatch("deck.layer_update", &json!({"canvas": CANVAS, "id": DECK, "slide": "one", "layer": "title", "set": {"content": {"text": text}}})).unwrap();
        s.dispatch("deck.export", &params(&dir.path().join(name), json!({"format": "png", "slide": "one"}))).unwrap()
    };
    let out = export(&mut s, "Hi \u{3053}\u{3093}\u{3053}", "gaps.png");
    assert_eq!(out["missing_characters"], json!([{"slide": "one", "layer": "title", "characters": ["\u{3053}", "\u{3093}"]}]));
    let out = export(&mut s, "Hi \u{416}\u{e9}", "whole.png");
    assert!(out.get("missing_characters").is_none(), "{out}");
}

#[test]
fn deck693_export_reports_each_visible_font_fallback_separately_from_missing_images() {
    let mut s = session();
    request_lito(&mut s);
    let dir = tempfile::tempdir().unwrap();
    let out = s.dispatch("deck.export", &params(&dir.path().join("fallback.png"), json!({"format": "png", "slide": "one"}))).unwrap();
    assert_eq!(out["font_fallbacks"], json!([{"slide": "one", "layer": "title", "font": "Lito", "resolved": "lato"}]));
    assert_eq!(out["missing"], json!([{"slide": "one", "layer": "gone"}]), "text fallbacks are not empty image boxes");
    s.dispatch("deck.layer_update", &json!({"canvas": CANVAS, "id": DECK, "slide": "one", "layer": "title", "set": {"visible": false}})).unwrap();
    let hidden = s.dispatch("deck.export", &params(&dir.path().join("hidden.png"), json!({"format": "png", "slide": "one"}))).unwrap();
    assert!(hidden.get("font_fallbacks").is_none(), "invisible text needs no fallback notice");
    s.dispatch("deck.layer_update", &json!({"canvas": CANVAS, "id": DECK, "slide": "one", "layer": "title", "set": {"visible": true, "opacity": 0.0}}))
        .unwrap();
    let transparent = s.dispatch("deck.export", &params(&dir.path().join("transparent.png"), json!({"format": "png", "slide": "one"}))).unwrap();
    assert!(transparent.get("font_fallbacks").is_none(), "fully transparent text is not drawn");
}

#[test]
fn deck693_export_falls_back_for_missing_or_damaged_held_payloads() {
    for bytes in [None, Some(b"not a font".to_vec())] {
        let mut source = session();
        request_lito(&mut source);
        let mut project = source.document().clone();
        let mut node = project.canvases().get(&CANVAS).unwrap().nodes().get(&DECK).unwrap().clone();
        let hash = nodecraft_types::Blake3::from_bytes(*blake3::hash(bytes.as_deref().unwrap_or(b"missing font")).as_bytes());
        let font = AssetRef { hash, mime: "font/ttf".parse().unwrap(), meta: Default::default() };
        node.config.insert(nodecraft_nodes::layers::FONTS_CONFIG.into(), Value::List(vec![Value::List(vec![Value::Text("Lito".into()), Value::Media(font)])]));
        Change::SetNode { canvas: CANVAS, node }.apply(&mut project).unwrap();
        let mut loaded = Session::new(project).unwrap();
        if let Some(bytes) = bytes {
            loaded.import_asset(&bytes).unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let result = loaded.dispatch("deck.export", &params(&dir.path().join("fallback.png"), json!({"format": "png", "slide": "one"}))).unwrap();
        assert_eq!(result["font_fallbacks"], json!([{"slide": "one", "layer": "title", "font": "Lito", "resolved": "lato"}]));
    }
}

#[test]
fn deck693_export_falls_back_for_oversized_indexed_fonts_before_reading() {
    use nodecraft_format::{AssetStore, NativeStorage, ProjectStorage};
    let dir = tempfile::tempdir().unwrap();
    let storage = NativeStorage::new(dir.path().join("recovery")).unwrap();
    let mut assets = AssetStore::with_context(storage.asset_context().unwrap());
    let hash = assets
        .import_reader(&mut std::io::Cursor::new(vec![0; nodecraft_actions::layers::MAX_FONT_BYTES + 1]), &Default::default(), &Default::default())
        .unwrap();
    assert!(assets.get(&hash).is_none(), "large fixture uses indexed native storage");
    let mut source = session();
    request_lito(&mut source);
    let node = source.document().canvases().get(&CANVAS).unwrap().nodes().get(&DECK).unwrap();
    let deck = crate::deck_cmds::stored(node).unwrap();
    let frame = nodecraft_actions::layers::Frame { width: 200, height: 100, background: [255; 4] };
    let drawn = nodecraft_actions::deck::drawable(&deck.slides[0], frame, |_, _| nodecraft_actions::deck::Shown::Missing);
    let what = super::SlidesExport {
        frame,
        format: super::SlideFormat::Png,
        slides: vec![("one".into(), drawn)],
        missing: vec![],
        fonts: vec![("Lito".into(), AssetRef { hash, mime: "font/ttf".parse().unwrap(), meta: Default::default() })],
    };
    let rendered = super::render(&assets, &what, &crate::export::Wait::worker(&Default::default()), &|_| Ok(())).unwrap();
    assert_eq!(rendered.font_fallbacks, vec![("one".into(), "title".into(), "Lito".into())]);
}

/// Keeps an export job until the test runs it.
#[derive(Default)]
struct Held(std::sync::Mutex<Option<crate::save_runner::SaveJob>>);
impl crate::save_runner::SaveRunner for Held {
    fn spawn(&self, job: crate::save_runner::SaveJob) -> Result<(), crate::save_runner::SaveJob> {
        *self.0.lock().unwrap() = Some(job);
        Ok(())
    }
}

/// `background` draws on the export worker and answers with a receipt; the finished status says
/// what the foreground command would have. A cancel before the drawing starts writes nothing.
#[test]
fn a_background_export_draws_on_the_worker_and_reports_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = session();
    let foreground = s.dispatch("deck.export", &params(&dir.path().join("now.pdf"), json!({"format": "pdf"}))).unwrap();

    let path = dir.path().join("deck.pdf");
    let asked = params(&path, json!({"format": "pdf", "background": true}));
    assert_eq!(s.dispatch("deck.export", &asked).unwrap_err().kind, ErrorKind::Unsupported, "it needs an export runner");
    let runner = std::sync::Arc::new(Held::default());
    s.set_export_runner(runner.clone());
    let reply = s.dispatch("deck.export", &asked).unwrap();
    let id = reply["pending"].as_u64().unwrap();
    assert!(!path.exists());
    let job = runner.0.lock().unwrap().take().unwrap();
    job.run();
    let status = s.dispatch("export.status", &json!({})).unwrap()["export"].clone();
    assert_eq!((status["id"].as_u64(), &status["phase"]), (Some(id), &json!("completed")));
    let mut expected = foreground.clone();
    expected["state"] = json!("exported");
    assert_eq!(status["result"], expected, "slides and missing travel with the receipt");
    assert_eq!(status["progress"]["completed"], json!(2), "both slides were counted");
    assert_eq!(std::fs::read(&path).unwrap(), std::fs::read(dir.path().join("now.pdf")).unwrap());

    let cancelled = dir.path().join("cancelled.pdf");
    let reply = s.dispatch("deck.export", &params(&cancelled, json!({"format": "pdf", "background": true}))).unwrap();
    s.dispatch("export.cancel", &json!({"id": reply["pending"]})).unwrap();
    let job = runner.0.lock().unwrap().take().unwrap();
    job.run();
    assert_eq!(s.dispatch("export.status", &json!({})).unwrap()["export"]["result"], json!({"state": "cancelled"}));
    assert!(!cancelled.exists());
}

/// A cancel that arrives while slides are drawn stops at the next one.
#[test]
fn drawing_stops_between_slides_once_cancelled() {
    use nodecraft_format::asset_source::TransferCancel;
    let s = session();
    let mut captured = None;
    let p = params(&std::env::temp_dir().join("unused.pdf"), json!({"format": "pdf"}));
    let context = s.context(crate::commands::Phase::Dispatch);
    if let crate::commands::Effect::Export { what: crate::export::Exported::Slides(what), .. } = super::export(&context, &p).unwrap() {
        captured = Some(what);
    }
    let what = captured.unwrap();
    let cancel = TransferCancel::default();
    let drawn = std::cell::RefCell::new(Vec::new());
    let step = |at: usize| {
        drawn.borrow_mut().push(at);
        if at == 1 {
            cancel.cancel();
        }
        cancel.check()
    };
    let stopped = super::render(s.assets(), &what, &crate::export::Wait::worker(&cancel), &step).err().unwrap();
    assert!(TransferCancel::is_cancellation(&stopped), "{stopped:?}");
    assert_eq!(*drawn.borrow(), [0, 1], "the second slide is never drawn");
}

fn images(folder: &std::path::Path, extra: Json) -> Json {
    let mut p = json!({"canvas": CANVAS, "id": DECK, "folder": folder, "name": "Talk"});
    if let (Json::Object(p), Json::Object(extra)) = (&mut p, extra) {
        p.extend(extra);
    }
    p
}

/// One job holds every slide as it was when the export was asked for: slides changed or removed
/// while earlier ones are drawn are written as they were.
#[test]
fn images_are_all_of_the_deck_as_it_was_asked_for() {
    let mut s = session();
    let before = tempfile::tempdir().unwrap();
    let out = s.dispatch("deck.export_images", &images(before.path(), json!({}))).unwrap();
    assert_eq!(out["files"], json!([{"slide": "one", "file": "Talk-1.png"}, {"slide": "two", "file": "Talk-2.png"}]));
    assert_eq!((&out["slides"], out.get("failed")), (&json!(2), None));
    assert_eq!(out["missing"], json!([{"slide": "one", "layer": "gone"}, {"slide": "two", "layer": "lost"}]));
    let read = |dir: &tempfile::TempDir, name: &str| std::fs::read(dir.path().join(name)).unwrap();
    assert_eq!(out["bytes"], json!(read(&before, "Talk-1.png").len() + read(&before, "Talk-2.png").len()));
    // Each is the picture deck.export draws of it.
    let single = before.path().join("one.png");
    s.dispatch("deck.export", &params(&single, json!({"format": "png", "slide": "one"}))).unwrap();
    assert_eq!(std::fs::read(&single).unwrap(), read(&before, "Talk-1.png"));

    let runner = std::sync::Arc::new(Held::default());
    s.set_export_runner(runner.clone());
    let after = tempfile::tempdir().unwrap();
    s.dispatch("deck.export_images", &images(after.path(), json!({"background": true}))).unwrap();
    s.dispatch("deck.slide_remove", &json!({"canvas": CANVAS, "id": DECK, "slide": "two"})).unwrap();
    s.dispatch("deck.layer_update", &json!({"canvas": CANVAS, "id": DECK, "slide": "one", "layer": "title", "set": {"content": {"text": "Changed"}}})).unwrap();
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": DECK, "name": "width", "value": {"type": "unsigned", "value": "300"}})).unwrap();
    let job = runner.0.lock().unwrap().take().unwrap();
    job.run();
    let status = s.dispatch("export.status", &json!({})).unwrap()["export"].clone();
    let mut expected = out.clone();
    expected["state"] = json!("exported");
    assert_eq!(status["result"], expected);
    assert_eq!(status["progress"], json!({"completed": 2, "total": 2, "written": 2, "failed": 0}));
    for name in ["Talk-1.png", "Talk-2.png"] {
        assert_eq!(read(&after, name), read(&before, name), "{name}");
    }
}

#[test]
fn images_never_replace_a_file_and_go_on_past_a_slide_that_cannot_be_drawn() {
    let mut s = session();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("Talk-1.png"), b"mine").unwrap();
    let out = s.dispatch("deck.export_images", &images(dir.path(), json!({"slides": ["two", "one"]}))).unwrap();
    assert_eq!(out["files"], json!([{"slide": "two", "file": "Talk-2.png"}, {"slide": "one", "file": "Talk-3.png"}]), "in the order asked for");
    assert_eq!(std::fs::read(dir.path().join("Talk-1.png")).unwrap(), b"mine");

    let context = s.context(crate::commands::Phase::Dispatch);
    let asked = images(dir.path(), json!({}));
    let crate::commands::Effect::Export { what: crate::export::Exported::SlideImages { slides: mut what, .. }, .. } =
        super::export_images(&context, &asked).unwrap()
    else {
        panic!("slide images")
    };
    // A layer the compositor refuses, which no command would store.
    what.slides[0].1.layers[0].width = f64::NAN;
    let out = super::write_images(s.assets(), &what, "Bad", dir.path(), None).unwrap();
    assert_eq!(out["files"], json!([{"slide": "two", "file": "Bad-1.png"}]));
    assert_eq!((&out["failed"][0]["slide"], &out["failed"][0]["number"]), (&json!("one"), &json!(1)));
    assert_eq!(out["missing"], json!([{"slide": "two", "layer": "lost"}]), "only what is in the files written");
    // With nothing written the reason is the error.
    what.slides.truncate(1);
    assert_eq!(super::write_images(s.assets(), &what, "None", dir.path(), None).unwrap_err().kind, ErrorKind::InvalidInput);
}

#[test]
fn an_image_export_is_refused_or_cancelled_without_a_file() {
    let mut s = session();
    let dir = tempfile::tempdir().unwrap();
    let mut refused = |p: Json| s.dispatch("deck.export_images", &p).unwrap_err().kind;
    assert_eq!(refused(images(std::path::Path::new("relative"), json!({}))), ErrorKind::InvalidInput);
    assert_eq!(refused(images(&dir.path().join("gone"), json!({}))), ErrorKind::NotFound);
    assert_eq!(refused(images(dir.path(), json!({"slides": ["one", "nope"]}))), ErrorKind::NotFound);
    assert_eq!(refused(images(dir.path(), json!({"slides": []}))), ErrorKind::InvalidInput);
    for name in ["", " ", "../up", "a/b", "a\\b", ".hidden", "a:b", "a\n", &"x".repeat(201)] {
        assert_eq!(refused(images(dir.path(), json!({"name": name}))), ErrorKind::InvalidInput, "{name:?}");
    }
    let runner = std::sync::Arc::new(Held::default());
    s.set_export_runner(runner.clone());
    let reply = s.dispatch("deck.export_images", &images(dir.path(), json!({"background": true}))).unwrap();
    s.dispatch("export.cancel", &json!({"id": reply["pending"]})).unwrap();
    let job = runner.0.lock().unwrap().take().unwrap();
    job.run();
    assert_eq!(s.dispatch("export.status", &json!({})).unwrap()["export"]["result"], json!({"state": "cancelled"}));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// The deck's slides, captured as `deck.export_images` does.
fn captured(s: &Session) -> super::SlidesExport {
    let context = s.context(crate::commands::Phase::Dispatch);
    let asked = images(&std::env::temp_dir(), json!({}));
    let crate::commands::Effect::Export { what: crate::export::Exported::SlideImages { slides, .. }, .. } = super::export_images(&context, &asked).unwrap()
    else {
        panic!("slide images")
    };
    *slides
}

/// A cancel between a slide's encoding and the next slide: a file is written only if the cancel
/// came too late to stop it, and the status counts every file that is in the folder.
#[test]
fn a_cancelled_image_export_counts_every_file_it_leaves() {
    use nodecraft_format::asset_source::TransferCancel;
    let s = session();
    let what = captured(&s);
    // (slide, whether the cancel comes as its file is written, not as it is encoded) and the
    // files left.
    for (slide, writing, left) in [(1, false, 0), (1, true, 1), (2, false, 1), (2, true, 2)] {
        let dir = tempfile::tempdir().unwrap();
        let control = crate::export_job::Control::new(1);
        let (encoded, written) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
        let encode = |page: &nodecraft_media::PageImage| {
            encoded.set(encoded.get() + 1);
            if !writing && encoded.get() == slide {
                control.request_cancel().unwrap();
            }
            super::png(page)
        };
        let write = |path: &std::path::Path, bytes: &[u8]| {
            written.set(written.get() + 1);
            if writing && written.get() == slide {
                control.request_cancel().unwrap();
            }
            craft_atomic::write_new(path, bytes)
        };
        let stopped = super::write_images_with(s.assets(), &what, "Talk", dir.path(), Some(&control), &encode, &write).unwrap_err();
        assert!(TransferCancel::is_cancellation(&stopped), "{stopped:?}");
        let progress = control.status().progress.unwrap();
        let files = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(files, left, "slide {slide}, writing {writing}");
        assert_eq!((progress.written as usize, progress.completed as usize, progress.total), (files, files, 2), "slide {slide}, writing {writing}");
    }
}

/// A slide that failed is counted too when the cancel comes with it.
#[test]
fn a_cancelled_image_export_counts_the_slides_that_failed() {
    let s = session();
    let what = captured(&s);
    let dir = tempfile::tempdir().unwrap();
    let control = crate::export_job::Control::new(1);
    let full = |_: &std::path::Path, _: &[u8]| {
        control.request_cancel().unwrap();
        Err(std::io::ErrorKind::StorageFull.into())
    };
    super::write_images_with(s.assets(), &what, "Talk", dir.path(), Some(&control), &super::png, &full).unwrap_err();
    let progress = control.status().progress.unwrap();
    assert_eq!((progress.written, progress.failed, progress.completed), (0, 1, 1));
}

/// [`session`] kept in `dir`, without the source whose image isn't in the project.
fn on_disk(dir: &std::path::Path) -> Session {
    let mut s = session();
    s.dispatch("node.remove", &json!({"canvas": CANVAS, "id": LOST})).unwrap();
    let snapshot = nodecraft_format::Snapshot { project: s.document().clone(), assets: s.assets().clone(), epoch: 0 };
    let s = Session::with_storage(snapshot, Box::new(nodecraft_format::NativeStorage::new(dir.join("recovery")).unwrap())).unwrap();
    let picture = nodecraft_types::Blake3::from_bytes(*blake3::hash(&blue()).as_bytes());
    assert!(s.assets().get(&picture).is_none(), "the picture is on disk");
    s
}

/// Storage in use by a large import says nothing about the deck's pictures and fonts, so an
/// export waits for it: it used to draw empty boxes and Lato, in files it called written.
#[test]
fn slides_are_drawn_whole_while_a_large_import_uses_the_storage() {
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let mut s = on_disk(dir.path());
    let runner = std::sync::Arc::new(Held::default());
    s.set_export_runner(runner.clone());
    let assets = s.assets().clone();
    let export = |s: &mut Session, name: &str, busy: Option<Duration>| {
        let folder = dir.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        s.dispatch("deck.export_images", &images(&folder, json!({"slides": ["one"], "background": true}))).unwrap();
        let job = runner.0.lock().unwrap().take().unwrap();
        match busy {
            Some(until) => crate::export::busy::while_busy(&assets, Some(until), || job.run()),
            None => job.run(),
        };
        (s.dispatch("export.status", &json!({})).unwrap()["export"]["result"].clone(), std::fs::read(folder.join("Talk-1.png")).unwrap())
    };
    // The picture alone, then with a font, which is read first.
    for font in ["", "-lito"] {
        if !font.is_empty() {
            crate::deck_cmds::fonts::import(&mut s, CANVAS, DECK, &small_lito(), None).unwrap();
            request_lito(&mut s);
        }
        let free = export(&mut s, &format!("free{font}"), None);
        assert_eq!((&free.0["missing"], free.0.get("font_fallbacks")), (&json!([{"slide": "one", "layer": "gone"}]), None));
        let busy = export(&mut s, &format!("busy{font}"), Some(Duration::from_millis(300)));
        assert_eq!(busy.0, free.0, "the same report");
        assert!(busy.1 == free.1, "the same picture");
    }
}

/// A picture that stays out of reach fails the slide; it isn't drawn without it.
#[test]
fn storage_that_stays_busy_fails_the_export_and_says_so() {
    use crate::export::Wait;
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let s = on_disk(dir.path());
    let context = s.context(crate::commands::Phase::Dispatch);
    let p = params(&std::env::temp_dir().join("unused.pdf"), json!({"format": "pdf"}));
    let crate::commands::Effect::Export { what: crate::export::Exported::Slides(what), .. } = super::export(&context, &p).unwrap() else { panic!() };
    let cancel = Default::default();
    let wait = Wait { cancel: &cancel, patience: Duration::from_millis(50) };
    let error = crate::export::busy::while_busy(s.assets(), None, || super::render(s.assets(), &what, &wait, &|_| Ok(())).err().unwrap());
    assert_eq!(error, crate::export::storage_busy());
}
