//! Recipes in the shell: the remembered choice, the preview and what an export says, driven with
//! real pointer events. Nothing here runs a model.
use super::*;
use crate::app::{Change, Project, Session, export_tests};
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_graph::{Canvas, CatalogEntry, Generation, JobInput, JobSettings};
use nodecraft_types::{AssetRef, GenerationId, ProjectId, Value};

pub(in crate::app) const C: CanvasId = CanvasId::from_bytes([0xa1; 16]);
pub(in crate::app) const PICTURE: NodeId = NodeId::from_bytes([0xa2; 16]);
pub(in crate::app) const CARD: NodeId = NodeId::from_bytes([0xa3; 16]);
const RESULT: GenerationId = GenerationId::from_bytes([0xa4; 16]);
const MODEL: &str = "openai-images.flare";

pub(in crate::app) fn png() -> Vec<u8> {
    let pixels: Vec<u8> = (0..64u32 * 48).flat_map(|n| [(n % 64 * 3) as u8 + 40, (n / 64 * 4) as u8 + 30, 120, 255]).collect();
    nodecraft_media::encode_png(64, 48, &pixels, &Default::default()).unwrap()
}
/// A recipe of one card.
pub(in crate::app) const RECIPE: &str = r#"{"nodecraft_recipe": 1, "app": "1.0.0", "jobs": [{"kind": "generation.image", "provider": "openai-images",
    "model": "openai-images.flare", "inputs": [{"role": "prompt", "text": "A red fox in the snow"}]}]}"#;
/// A picture that holds [`RECIPE`].
pub(in crate::app) fn made() -> Vec<u8> {
    let mut out = nodecraft_media::PngTextWriter::new(Vec::new(), nodecraft_engine::recipe::KEYWORD, RECIPE).unwrap();
    std::io::Write::write_all(&mut out, &png()).unwrap();
    out.finish().unwrap().0
}
fn jpeg() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    nodecraft_media::image::DynamicImage::new_rgb8(8, 6).write_to(&mut out, nodecraft_media::image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

/// The settings a run of a shipped model records, with an address in the prompt.
fn settings() -> JobSettings {
    JobSettings {
        provider: "openai-images".into(),
        instance: None,
        model: "gpt-image-2.5-flare-2026-09-08".into(),
        catalog: Some(CatalogEntry { model: MODEL.into(), version: "0f".repeat(16) }),
        params: [("size".into(), Value::Text("1536x1024".into())), ("quality".into(), Value::Text("high".into()))].into(),
        inputs: vec![JobInput { role: "prompt".into(), value: Value::Text("A red fox in the snow, like https://example.com/fox".into()) }],
        item: None,
        billable_units: None,
        execution_ms: None,
        cut_short: false,
        drawn: None,
    }
}

/// A picture with (`recorded`) or without its settings, wired into an Export to folder card.
pub(in crate::app) fn app(bytes: &[u8], mime: &str, recorded: bool) -> NodeCraftApp {
    let blank = || Session::new(Project::new(ProjectId::from_bytes([0xa5; 16]), "Recipes").unwrap()).unwrap();
    let mut scratch = blank();
    let asset = AssetRef { hash: scratch.import_asset(bytes).unwrap(), mime: mime.parse().unwrap(), meta: Default::default() };
    let mut picture = scratch.kinds().get("generation.image").unwrap().descriptor().instantiate(PICTURE, &Default::default()).unwrap();
    picture.title = "Fox".into();
    picture.pos = nodecraft_graph::Position { x: -420.0, y: -200.0 };
    let mut result = Generation::new(RESULT, vec![Value::Media(asset)]);
    if recorded {
        result.settings = vec![settings()];
    }
    picture.history.push(result);
    picture.active = Some(RESULT);
    let out = picture.outputs[0].name.clone();
    let mut card = scratch.kinds().get(nodecraft_nodes::export::ID).unwrap().instantiate_instance(CARD, Default::default(), &Default::default()).unwrap();
    card.pos = nodecraft_graph::Position { x: 40.0, y: -200.0 };
    let edge = nodecraft_graph::Edge {
        id: nodecraft_types::EdgeId::from_bytes([0xa6; 16]),
        from: nodecraft_graph::Endpoint { node: PICTURE, port: out },
        to: nodecraft_graph::Endpoint { node: CARD, port: "image".into() },
        order: 0,
    };
    let mut project = Project::new(ProjectId::from_bytes([0xa7; 16]), "Recipes").unwrap();
    for change in [
        Change::AddCanvas { canvas: Canvas::new(C, "Canvas") },
        Change::AddNode { canvas: C, node: picture },
        Change::AddNode { canvas: C, node: card },
        Change::Connect { canvas: C, edge },
    ] {
        change.apply(&mut project).unwrap();
    }
    let mut session = Session::new(project).unwrap();
    session.import_asset(bytes).unwrap();
    NodeCraftApp::from_session(session, C).unwrap()
}

pub(in crate::app) fn show(app: NodeCraftApp) -> Harness<'static, NodeCraftApp> {
    let builder = Harness::builder().with_size(Vec2::new(1200.0, 800.0));
    let builder = if std::env::var_os("NODECRAFT_RECIPE_EVIDENCE").is_some() { builder.with_pixels_per_point(2.0).wgpu() } else { builder };
    let mut h = builder.build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    crate::app::tests::pictures(&mut h);
    h.run();
    h
}

/// A picture for a person to look at, when `NODECRAFT_RECIPE_EVIDENCE` names a folder.
pub(in crate::app) fn evidence(h: &mut Harness<'static, NodeCraftApp>, name: &str) {
    if let Some(dir) = std::env::var_os("NODECRAFT_RECIPE_EVIDENCE") {
        crate::app::appearance::look_tests::save_both(h, std::path::Path::new(&dir), name);
    }
}

fn press_at(h: &mut Harness<'static, NodeCraftApp>, pos: Pos2, button: egui::PointerButton) {
    h.hover_at(pos);
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    h.run_steps(3);
}
pub(in crate::app) fn press(h: &mut Harness<'static, NodeCraftApp>, label: &str) {
    let pos = h.get_by_label(label).rect().center();
    press_at(h, pos, egui::PointerButton::Primary);
}

/// [`press`] where the same words also stand on a card behind: the one drawn last, on top.
pub(in crate::app) fn press_top(h: &mut Harness<'static, NodeCraftApp>, label: &str) {
    let pos = h.get_all_by_label(label).last().unwrap().rect().center();
    press_at(h, pos, egui::PointerButton::Primary);
}

/// Right-clicks the picture card, beside its picture.
pub(in crate::app) fn menu(h: &mut Harness<'static, NodeCraftApp>) {
    let at = crate::app::tests::card_grip(h.state(), PICTURE);
    press_at(h, at, egui::PointerButton::Secondary);
}

pub(in crate::app) fn recipe_in(bytes: &[u8]) -> Option<String> {
    match nodecraft_engine::recipe::find(&mut std::io::Cursor::new(bytes)).unwrap() {
        Some(nodecraft_engine::recipe::Found::Recipe(_, text)) => Some(text),
        _ => None,
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn save_as_includes_a_recipe_only_once_the_person_turns_it_on_and_remembers_that() {
    let _serial = export_tests::EXPORT_TESTS.lock().unwrap();
    let config = tempfile::tempdir().unwrap();
    let open = || nodecraft_engine::settings::open(nodecraft_engine::settings::Location::Dir(config.path().to_path_buf())).0;
    let bytes = png();
    let mut h = show(app(&bytes, "image/png", true));
    h.state_mut().store = Some(open());
    let dir = tempfile::tempdir().unwrap();
    let save = |h: &mut Harness<'static, NodeCraftApp>, name: &str| {
        let path = dir.path().join(name);
        h.state_mut().exports.answer = Some(path.clone());
        menu(h);
        press(h, "Save as…");
        export_tests::finish(h);
        std::fs::read(path).unwrap()
    };
    assert_eq!(save(&mut h, "plain.png"), bytes, "off until someone turns it on");
    assert_eq!(h.state().notice.as_deref(), Some("Exported plain.png."));

    menu(&mut h);
    evidence(&mut h, "1-save-menu");
    press_top(&mut h, INCLUDE);
    assert!(h.state().include_recipe());
    assert_eq!(h.state().notice.as_deref(), Some("Exported images now include their recipe."));
    let made = save(&mut h, "made.png");
    let text = recipe_in(&made).expect("a recipe");
    assert!(text.contains(MODEL) && text.contains("A red fox in the snow, like [removed]") && !text.contains("example.com"), "{text}");
    assert_eq!(h.state().notice.as_deref(), Some("Exported made.png. Its recipe is inside."));
    evidence(&mut h, "2-saved-notice");
    assert!(!h.state().session.can_undo(), "neither the choice nor an export edits the project");

    h.state_mut().store.as_mut().unwrap().flush().unwrap();
    let settings = std::fs::read_to_string(config.path().join("config.toml")).unwrap();
    assert!(settings.contains("include_recipe = true"), "{settings}");
    let next = NodeCraftApp::with_settings_and_storage(&egui::Context::default(), open(), None).unwrap();
    assert!(next.include_recipe(), "remembered after a restart");

    menu(&mut h);
    press_top(&mut h, INCLUDE);
    assert!(!h.state().include_recipe());
    assert_eq!(save(&mut h, "again.png"), bytes);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_notice_says_where_a_recipe_went_or_why_there_is_none() {
    let _serial = export_tests::EXPORT_TESTS.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    for (bytes, mime, recorded, file, said, kind) in [
        (jpeg(), "image/jpeg", true, "fox.jpg", "Exported fox.jpg. Its recipe is in fox.jpg.recipe.json.", NoticeKind::Success),
        (png(), "image/png", false, "old.png", "Exported old.png. No recipe: no settings were recorded with this result.", NoticeKind::Success),
        (
            jpeg(),
            "image/jpeg",
            true,
            "taken.jpg",
            "Exported taken.jpg. Its recipe wasn\u{2019}t saved: a file with the recipe's name is already there.",
            NoticeKind::Warning,
        ),
    ] {
        if file == "taken.jpg" {
            std::fs::write(dir.path().join("taken.jpg.recipe.json"), "mine").unwrap();
        }
        let mut h = show(app(&bytes, mime, recorded));
        h.state_mut().set_include_recipe(true);
        h.state_mut().exports.answer = Some(dir.path().join(file));
        menu(&mut h);
        press(&mut h, "Save as…");
        export_tests::finish(&mut h);
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), bytes, "the picture is saved either way");
        assert_eq!(h.state().notice.as_deref(), Some(said));
        assert_eq!(h.state().notices.kind_of(said), Some(kind));
    }
    assert_eq!(std::fs::read(dir.path().join("taken.jpg.recipe.json")).unwrap(), b"mine");
}

/// A recipe file left beside a replaced image would say the new one was made like the old one.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn saving_over_an_image_without_a_recipe_takes_the_old_recipe_file_away() {
    let _serial = export_tests::EXPORT_TESTS.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fox.jpg");
    let beside = dir.path().join("fox.jpg.recipe.json");
    let mut h = show(app(&jpeg(), "image/jpeg", true));
    let mut save = |include: bool| {
        h.state_mut().set_include_recipe(include);
        h.state_mut().exports.answer = Some(path.clone());
        menu(&mut h);
        press(&mut h, "Save as…");
        export_tests::finish(&mut h);
        h.state().notice.clone().unwrap_or_default()
    };
    assert_eq!(save(true), "Exported fox.jpg. Its recipe is in fox.jpg.recipe.json.");
    assert!(beside.exists());
    assert_eq!(save(false), "Exported fox.jpg. The replaced image\u{2019}s recipe file was removed.");
    assert!(!beside.exists());
    assert_eq!(save(false), "Exported fox.jpg.");
    // The picture was moved and its recipe file wasn't: saving another one there takes nothing away.
    assert_eq!(save(true), "Exported fox.jpg. Its recipe is in fox.jpg.recipe.json.");
    std::fs::remove_file(&path).unwrap();
    let said = "Exported fox.jpg. A recipe file with this image\u{2019}s name was already there. It may describe another image.";
    assert_eq!(save(false), said);
    assert!(beside.exists());
    assert_eq!(h.state().notices.kind_of(said), Some(NoticeKind::Warning));
    evidence(&mut h, "16-recipe-file-left");
}

#[test]
fn the_preview_shows_what_is_stored_and_holds_the_same_choice() {
    let mut h = show(app(&png(), "image/png", true));
    menu(&mut h);
    press_top(&mut h, PREVIEW);
    h.run();
    crate::app::panel_check::check_question(&h, egui::Id::new(QUESTION), "recipe preview");
    evidence(&mut h, "3-preview");
    for label in [MODEL, "openai-images", "1536x1024", "A red fox in the snow, like [removed]"] {
        h.get_by_label(label);
    }
    h.get_by_label_contains("Goes inside the PNG file");
    h.get_by_label("Left out: web addresses, file paths, email addresses or keys in the prompt.");
    press(&mut h, "Everything in it");
    // The section opens over a few frames, and the centred window moves with it.
    h.run_steps(12);
    h.get_by_label_contains("\"nodecraft_recipe\": 1");
    evidence(&mut h, "4-preview-all");
    press_top(&mut h, INCLUDE);
    assert!(h.state().include_recipe());
    // The window owns the keys: Escape closes it and nothing else.
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.query_by_label("Done").is_none());

    let mut h = show(app(&png(), "image/png", false));
    menu(&mut h);
    press_top(&mut h, PREVIEW);
    h.run();
    h.get_by_label("NodeCraft has no recipe for this image.");
    h.get_by_label_contains("no settings were recorded with this result");
    press(&mut h, "Done");
    h.run();
    assert!(h.query_by_label("Done").is_none());
}

/// The smallest window at the largest interface size has no room for the recipe between the steps and the
/// answers, so the whole question scrolls; in a larger one only the recipe does, and Done stays put.
#[test]
fn done_can_be_reached_with_several_images_in_the_smallest_window() {
    let images = || (1..=3).map(|n| (format!("Fox {n}.png"), json!({"canvas": C, "id": PICTURE, "generation": RESULT}))).collect::<Vec<_>>();
    for percent in [100, 200] {
        let mut h = show(app(&png(), "image/png", true));
        h.set_size(Vec2::new(640.0, 400.0));
        h.state_mut().session.dispatch("view.ui_scale.set", &json!({"percent": percent})).unwrap();
        h.run();
        h.state_mut().preview_recipes(images());
        h.run_steps(8);
        let what = format!("{percent} %");
        crate::app::panel_check::check_question(&h, egui::Id::new(QUESTION), &what);
        h.get_by_label("1 of 3");
        let screen = h.ctx.content_rect();
        assert!((screen.width() - 64_000.0 / percent as f32).abs() < 1.0, "{what}: {screen:?}");
        // Where the question's content can be seen: its frame less the padding.
        let seen = |h: &Harness<'static, NodeCraftApp>| {
            let inside = egui::AreaState::load(&h.ctx, egui::Id::new(QUESTION)).unwrap().rect().shrink(h.state().theme.tokens().dialog_padding);
            inside.expand(1.0).contains_rect(h.get_by_label("Done").rect())
        };
        evidence(&mut h, &format!("16-preview-smallest-window-{percent}"));
        assert_eq!(seen(&h), percent == 100, "{what}: Done before scrolling");
        h.hover_at(screen.center());
        for _ in 0..40 {
            if seen(&h) {
                break;
            }
            h.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: Vec2::new(0.0, -60.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            });
            h.run_steps(4);
        }
        assert!(seen(&h), "{what}: Done {:?} can't be scrolled to", h.get_by_label("Done").rect());
        evidence(&mut h, &format!("17-preview-smallest-window-{percent}-end"));
        press(&mut h, "Done");
        h.run();
        assert!(h.query_by_label("Done").is_none(), "{what}: Done was pressed");
    }
}

#[test]
fn the_preview_says_when_the_file_already_holds_a_comfyui_workflow() {
    let mut picture = nodecraft_media::PngTextWriter::new(Vec::new(), "prompt", r#"{"1": {"class_type": "SaveImage", "inputs": {}}}"#).unwrap();
    std::io::Write::write_all(&mut picture, &png()).unwrap();
    let mut h = show(app(&picture.finish().unwrap().0, "image/png", true));
    menu(&mut h);
    press_top(&mut h, PREVIEW);
    h.run();
    h.get_by_label_contains("also holds the workflow ComfyUI saved in it");
    h.get_by_label(MODEL);
    evidence(&mut h, "13-preview-comfy-already");

    // Another format isn't looked into, and the preview doesn't pass it off as clean.
    let mut h = show(app(&jpeg(), "image/jpeg", true));
    menu(&mut h);
    press_top(&mut h, PREVIEW);
    h.run();
    h.get_by_label_contains("NodeCraft checks only PNG files for text another program saved in them");
    h.get_by_label_contains("in a small file beside the image");
    evidence(&mut h, "14-preview-not-a-png");
}

/// The words for storage that was busy when the window opened, and a way to look again.
#[test]
fn a_preview_that_met_busy_storage_can_check_again() {
    let mut h = show(app(&made(), "image/png", true));
    menu(&mut h);
    press_top(&mut h, PREVIEW);
    h.run();
    h.get_by_label_contains("already holds a NodeCraft recipe");
    assert!(h.query_by_label("Check again").is_none());
    let shown = h.state_mut().recipes.preview.as_mut().unwrap().shown.as_mut().unwrap();
    shown.1.as_mut().unwrap()["already"] = json!(["busy"]);
    h.run();
    h.get_by_label_contains("hasn\u{2019}t checked yet what else this file holds");
    assert!(h.query_by_label_contains("couldn\u{2019}t check").is_none());
    evidence(&mut h, "15-preview-storage-busy");
    // The window takes its new height first.
    h.run_steps(4);
    press(&mut h, "Check again");
    h.run();
    h.get_by_label_contains("already holds a NodeCraft recipe");
    assert!(h.query_by_label("Check again").is_none());
}

#[test]
fn only_images_offer_the_recipe_choice() {
    let mut h = show(app(b"\0\0\0\x10ftypisom\0\0\x02\0", "video/mp4", true));
    // A result whose output is an image port but holds none can't be exported with a recipe.
    let document = h.state().session.document().clone();
    let node = document.canvases()[&C].nodes()[&PICTURE].clone();
    let targets = crate::result_save::preview(&node, crate::result_save::Hit::Video).unwrap();
    assert!(targets.iter().all(|target| !target.image));
    let error = h.state_mut().session.dispatch("export.recipe_preview", &json!({"canvas": C, "id": PICTURE, "generation": RESULT})).unwrap_err();
    assert_eq!(error.kind, nodecraft_types::ErrorKind::Unsupported);
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
#[test]
fn the_export_card_has_the_choice_and_its_preview() {
    let _serial = export_tests::EXPORT_TESTS.lock().unwrap();
    let mut h = show(app(&png(), "image/png", true));
    let before = h.state().session.document().clone();
    evidence(&mut h, "5-export-card");
    press(&mut h, INCLUDE);
    assert!(h.state().include_recipe());
    assert_eq!(h.state().session.document(), &before, "the choice is the person's, never the card's");
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Renders");
    std::fs::create_dir(&folder).unwrap();
    h.state_mut().exports.answer = Some(folder.clone());
    press(&mut h, "Choose folder…");
    export_tests::finish(&mut h);
    press(&mut h, PREVIEW);
    h.run();
    h.get_by_label(MODEL);
    evidence(&mut h, "6-export-card-preview");
    press(&mut h, "Done");
    h.run();
    press(&mut h, "Export");
    export_tests::finish(&mut h);
    let file = std::fs::read(folder.join("Fox-out-1.png")).unwrap();
    assert!(recipe_in(&file).is_some());
    assert_eq!(h.state().notice.as_deref(), Some("Exported 1 file to Renders. 1 image has its recipe."));
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
#[test]
fn saving_results_has_the_choice_and_its_preview() {
    let _serial = export_tests::EXPORT_TESTS.lock().unwrap();
    let mut h = show(app(&png(), "image/png", true));
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Renders");
    std::fs::create_dir(&folder).unwrap();
    h.state_mut().exports.answer = Some(folder.clone());
    h.state_mut().start_results_save(None);
    // The window takes its new height first.
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Save workflow results");
    assert!(h.query_by_label("1 image has a recipe").is_none());
    press_top(&mut h, INCLUDE);
    h.run();
    assert!(h.state().include_recipe());
    h.get_by_label("1 image has a recipe");
    evidence(&mut h, "7-results-save");
    press_top(&mut h, PREVIEW);
    h.run();
    h.get_by_label(MODEL);
    evidence(&mut h, "8-results-preview");
    press(&mut h, "Done");
    h.run();
    press(&mut h, "Save to folder…");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.query_by_role_and_label(egui::accesskit::Role::Dialog, "Workflow result save finished").is_none() {
        h.step();
        assert!(std::time::Instant::now() < end, "{:?}", h.state().notice);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    h.get_by_label("1 image has its recipe.");
    evidence(&mut h, "9-results-saved");
    let saved = std::fs::read_dir(&folder).unwrap().filter_map(Result::ok).find(|entry| entry.file_name().to_string_lossy().ends_with(".png")).unwrap();
    assert!(recipe_in(&std::fs::read(saved.path()).unwrap()).is_some());
}

#[test]
fn a_batch_says_how_its_recipes_went() {
    let of = |entries: Json, one: bool| Tally::of_entries(&entries).sentence(one);
    let embedded = json!({"recipe": {"state": "embedded"}});
    assert_eq!(of(json!([{"recipe": null}, {}]), false), "");
    assert_eq!(of(json!([embedded, embedded, {"recipe": null}]), false), " 2 images have their recipes.");
    let mixed =
        json!([embedded, {"recipe": {"state": "not_recorded", "reason": "it is old"}}, {"recipe": {"state": "not_saved", "reason": "the disk is full"}}]);
    assert_eq!(of(mixed.clone(), false), " 1 image has its recipe. Some have no recipe: it is old. Some recipes weren\u{2019}t saved: the disk is full.");
    assert!(Tally::of_entries(&mixed).failed());
    let (removed, kept) = (json!({"old_recipe": "removed"}), json!({"old_recipe": "kept"}));
    assert_eq!(of(json!([removed]), false), " 1 replaced image\u{2019}s recipe file was removed.");
    assert!(!Tally::of_entries(&json!([removed])).failed() && Tally::of_entries(&json!([removed, kept])).failed(), "a wrong recipe is still there");
    assert!(of(json!([kept, kept]), false).contains("couldn\u{2019}t be removed"));
    let left = json!({"old_recipe": "left"});
    assert!(Tally::of_entries(&json!([left])).failed() && of(json!([left, left]), false).starts_with(" 2 recipe files with new images"));
}

#[test]
fn offers_that_are_not_kept_are_said() {
    let mut h = show(app(&png(), "image/png", false));
    let offer = |n: usize| Offer {
        name: format!("fox-{n}.recipe.json"),
        node: None,
        what: Ok(Rebuildable::Recipe { text: RECIPE.into(), models: vec![MODEL.into()], calls: 1, sources: 0 }),
    };
    let at = nodecraft_graph::Position { x: 0.0, y: 0.0 };
    h.state_mut().offer_rebuilds((0..MAX_OFFERS).map(offer).collect(), 0, at);
    assert_eq!(h.state().notice, None);
    h.state_mut().offer_rebuilds(Vec::new(), 3, at);
    assert!(h.state().notice.as_deref().is_some_and(|said| said.starts_with("3 more pictures say how they were made.")));
    h.state_mut().offer_rebuilds(vec![offer(99)], 0, at);
    assert!(h.state().notice.as_deref().is_some_and(|said| said.contains("the one for fox-0.recipe.json is gone")), "{:?}", h.state().notice);
    assert_eq!(h.state().recipes.offers.len(), MAX_OFFERS);
    h.run();
    h.get_by_label("fox-1.recipe.json has a NodeCraft recipe");
}

#[test]
fn rebuilt_cards_find_free_space_below_what_is_there() {
    let card = |x: f32, y: f32| Rect::from_min_size(Pos2::new(x, y), Vec2::new(300.0, 200.0));
    let size = Vec2::new(300.0, 500.0);
    assert_eq!(free(Pos2::ZERO, size, &[card(900.0, 0.0)], 10.0), Pos2::ZERO);
    let taken = [card(0.0, 0.0), card(0.0, 300.0), card(100.0, 720.0), card(100.0, 5000.0)];
    let at = free(Pos2::ZERO, size, &taken, 10.0);
    assert!(at.x == 0.0 && at.y > 920.0 && at.y < 1000.0, "{at:?}");
    let wild = [Rect::from_min_size(Pos2::ZERO, Vec2::splat(f32::INFINITY)), Rect::NAN, card(0.0, f32::MAX)];
    let _ = free(Pos2::ZERO, size, &wild, 10.0);
}

/// Each call's card has the room the engine gives it, on both sides of the change to taller cards.
#[test]
fn rebuilt_cards_lie_on_nothing_that_is_there() {
    for layout in [nodecraft_graph::CardLayout::Compact, nodecraft_graph::CardLayout::Roomy] {
        let mut app = app(&png(), "image/png", false);
        app.session.dispatch("canvas.set_card_layout", &json!({"canvas": C, "layout": layout})).unwrap();
        let t = app.theme.tokens();
        // As far below as two calls reached when their cards were lower.
        let mut below =
            app.session.kinds().get("generation.image").unwrap().descriptor().instantiate(NodeId::from_bytes([0xb1; 16]), &Default::default()).unwrap();
        below.pos = nodecraft_graph::Position { x: 2000.0, y: 1150.0 };
        app.session.dispatch("node.add", &json!({"canvas": C, "node": below})).unwrap();
        let old: Vec<NodeId> = app.session.document().canvases()[&C].nodes().keys().copied().collect();
        let mut recipe: Json = serde_json::from_str(RECIPE).unwrap();
        let mut call = recipe["jobs"][0].clone();
        call["inputs"][0]["text"] = json!("The same fox from behind");
        recipe["jobs"].as_array_mut().unwrap().push(call);
        let what = Rebuildable::Recipe { text: recipe.to_string(), models: vec![MODEL.into()], calls: 2, sources: 0 };
        let offer = Offer { name: "fox.recipe.json".into(), node: None, what: Ok(what) };
        app.offer_rebuilds(vec![offer], 0, nodecraft_graph::Position { x: 2000.0, y: 0.0 });
        app.rebuild_offered(0);
        let canvas = &app.session.document().canvases()[&C];
        assert_eq!(canvas.nodes().len(), old.len() + 2, "{:?}", app.notice);
        let rect = |id: &NodeId| super::super::payload_rect(&app.session, C, &canvas.nodes()[id], t);
        let made: Vec<Rect> = canvas.nodes().keys().filter(|id| !old.contains(id)).map(rect).collect();
        assert!(!made[0].intersects(made[1]), "{layout:?} {made:?}");
        for old in old.iter().map(rect) {
            assert!(made.iter().all(|made| !made.intersects(old)), "{layout:?} {made:?} {old:?}");
        }
    }
}
