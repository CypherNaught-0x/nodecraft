//! Results as one ZIP (#1224), driven with real pointer events: the file dialog, the download, a
//! cancel, and what a computer that can't write folders shows.
use super::super::card::NO_FOLDERS;
use crate::app::NodeCraftApp;
use crate::app::export_tests::{EXPORT_TESTS, Held, finish, request_close, with_image};
use crate::app::recipe::tests::{C, CARD, PICTURE, app, evidence, menu, png, press, press_top, recipe_in, show};
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_graph::{Canvas, Change, Generation, Project};
use nodecraft_types::{CanvasId, GenerationId, NodeId, ProjectId};
use serde_json::{Value, json};
use std::{io::Read, sync::Arc};

type App = Harness<'static, NodeCraftApp>;

const SAVING: &str = "Saving workflow results…";
const DONE: &str = "Workflow result save finished";

/// Windows' and the browser's window, until dropped.
struct NoFolders;
impl NoFolders {
    fn new() -> Self {
        NO_FOLDERS.set(true);
        Self
    }
}
impl Drop for NoFolders {
    fn drop(&mut self) {
        NO_FOLDERS.set(false);
    }
}

/// The files of a ZIP, in its order.
fn files(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|at| {
            let mut entry = archive.by_index(at).unwrap();
            let mut data = Vec::new();
            entry.read_to_end(&mut data).unwrap();
            (entry.name().unwrap().into_owned(), data)
        })
        .collect()
}

fn manifest(files: &[(String, Vec<u8>)]) -> Value {
    serde_json::from_slice(&files.iter().find(|(name, _)| name == "workflow-results.json").unwrap().1).unwrap()
}

fn dialog(h: &App, title: &str) -> bool {
    h.query_by_role_and_label(egui::accesskit::Role::Dialog, title).is_some()
}

fn wait(h: &mut App, title: &str) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !dialog(h, title) {
        h.step();
        assert!(std::time::Instant::now() < end, "{title}: {:?}", h.state().notice);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    // The window takes its new height first.
    h.run_steps(4);
}

fn open_results(h: &mut App) {
    crate::app::topbar_tests::open_entry(h, "Save workflow results…");
    h.run_steps(4);
    assert!(dialog(h, "Save workflow results"));
}

/// The card whose results [`many`] has.
const MANY: NodeId = NodeId::from_bytes([0xb3; 16]);

/// A window in which `count` results of one card wait to be saved, and one of a second card.
fn many(count: u8) -> App {
    let canvas = CanvasId::from_bytes([0xb1; 16]);
    let bytes = png();
    let scratch = || nodecraft_engine::Session::new(Project::new(ProjectId::from_bytes([0xb2; 16]), "Many").unwrap()).unwrap();
    let mut blank = scratch();
    let hash = blank.import_asset(&bytes).unwrap();
    let mut node = blank.kinds().get("generation.image").unwrap().descriptor().instantiate(MANY, &Default::default()).unwrap();
    for n in 0..count {
        let id = GenerationId::from_bytes([n + 1; 16]);
        let asset = nodecraft_types::AssetRef { hash, mime: "image/png".parse().unwrap(), meta: Default::default() };
        node.history.push(Generation::new(id, vec![nodecraft_types::Value::Media(asset)]));
        node.active = Some(id);
    }
    let mut other = node.clone();
    other.id = NodeId::from_bytes([0xb4; 16]);
    other.pos = nodecraft_graph::Position { x: 500.0, y: 0.0 };
    other.history.truncate(1);
    let id = GenerationId::from_bytes([0xb5; 16]);
    other.history.iter_mut().for_each(|result| result.id = id);
    other.active = Some(id);
    let mut project = Project::new(ProjectId::from_bytes([0xb2; 16]), "Many").unwrap();
    Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
    for node in [node, other] {
        Change::AddNode { canvas, node }.apply(&mut project).unwrap();
    }
    let mut session = nodecraft_engine::Session::new(project).unwrap();
    session.import_asset(&bytes).unwrap();
    show(NodeCraftApp::from_session(session, canvas).unwrap())
}

/// The window comes first: the key of Settings opens nothing behind it.
#[test]
fn the_key_of_settings_waits_while_results_are_being_saved() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let mut h = show(app(&png(), "image/png", true));
    open_results(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Comma);
    h.run_steps(4);
    assert!(!h.state().settings.open && dialog(&h, "Save workflow results"));
    press_top(&mut h, "Cancel");
    h.run_steps(4);
    assert!(!dialog(&h, "Save workflow results"));
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Comma);
    h.run_steps(4);
    assert!(h.state().settings.open);
}

#[test]
fn workflow_results_are_saved_as_one_zip_where_the_dialog_says() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let mut h = show(app(&png(), "image/png", true));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Fox results.zip");
    std::fs::write(&path, b"an older file").unwrap();
    open_results(&mut h);
    evidence(&mut h, "zip-1-results-window");

    // A dismissed dialog comes back to the window, with nothing written.
    press_top(&mut h, "Save as ZIP…");
    h.run_steps(3);
    assert!(dialog(&h, "Save workflow results"));
    assert_eq!(std::fs::read(&path).unwrap(), b"an older file");

    press_top(&mut h, crate::app::INCLUDE_RECIPE);
    h.run();
    h.state_mut().exports.answer = Some(path.clone());
    press_top(&mut h, "Save as ZIP…");
    wait(&mut h, DONE);
    h.get_by_label("1 saved • 0 failed");
    h.get_by_label("In Fox results.zip");
    h.get_by_label("1 image has its recipe.");
    evidence(&mut h, "zip-2-results-saved");
    let saved = files(&std::fs::read(&path).unwrap());
    let report = manifest(&saved);
    let name = report["entries"][0]["result"]["file"].as_str().unwrap();
    assert_eq!(saved.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), [name, "workflow-results.json"]);
    assert!(recipe_in(&saved[0].1).is_some(), "the recipe switch holds for the ZIP");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "no staging file is left");
    press(&mut h, "Done");
    assert!(!h.state().export_pending());
}

#[test]
fn a_cancelled_zip_keeps_the_file_it_would_have_replaced() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let (mut h, _) = with_image();
    let runner = Arc::new(Held::default());
    h.state_mut().exports.runner = Some(runner.clone());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("results.zip");
    std::fs::write(&path, b"an older file").unwrap();
    h.state_mut().exports.answer = Some(path.clone());
    open_results(&mut h);
    press_top(&mut h, "Save as ZIP…");
    wait(&mut h, SAVING);
    h.get_by_label("Nothing is saved if you cancel.");

    // Quitting says the same.
    assert!(request_close(&mut h));
    h.get_by_label("Nothing is saved if you cancel it.");
    press(&mut h, "Keep exporting");
    press(&mut h, "Cancel save");
    runner.0.lock().unwrap().take().unwrap().run();
    wait(&mut h, DONE);
    h.get_by_label("Save cancelled; nothing was saved.");
    assert_eq!(std::fs::read(&path).unwrap(), b"an older file");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

/// A ZIP holds what was chosen when it was started, whatever becomes of the canvas or the project (#1226).
#[test]
fn a_running_zip_outlives_its_canvas_and_its_project() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    for new_project in [false, true] {
        let (mut h, bytes) = with_image();
        h.state_mut().session.attach_storage(Box::new(nodecraft_format::MemoryStorage::default())).unwrap();
        let runner = Arc::new(Held::default());
        h.state_mut().exports.runner = Some(runner.clone());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("results.zip");
        h.state_mut().exports.answer = Some(path.clone());
        open_results(&mut h);
        press_top(&mut h, "Save as ZIP…");
        wait(&mut h, SAVING);
        let app = h.state_mut();
        let (project, canvas) = (app.session.document().id(), app.canvas);
        if new_project {
            assert!(app.start_new_project(true), "{:?}", app.notice);
            assert_ne!(app.session.document().id(), project);
        } else {
            app.session.dispatch("canvas.create", &json!({"canvas": CanvasId::from_bytes([0xb7; 16]), "title": "Moods"})).unwrap();
            assert!(app.remove_canvas(canvas), "{:?}", app.notice);
        }
        h.run_steps(3);
        assert!(dialog(&h, SAVING), "it can still be seen and cancelled");
        runner.0.lock().unwrap().take().unwrap().run();
        wait(&mut h, DONE);
        h.get_by_label("1 saved • 0 failed");
        assert_eq!(files(&std::fs::read(&path).unwrap())[0].1, bytes);
        press(&mut h, "Done");
        assert!(!h.state().export_pending());
    }
}

/// What was chosen to be saved is of one project. With another in its place nothing is saved under its
/// name, though a new project's first canvas has the id that every first canvas has.
#[test]
fn results_chosen_in_one_project_are_not_looked_for_in_the_next() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let (mut h, _) = with_image();
    h.state_mut().session.attach_storage(Box::new(nodecraft_format::MemoryStorage::default())).unwrap();
    let dir = tempfile::tempdir().unwrap();
    h.state_mut().exports.answer = Some(dir.path().join("results.zip"));
    open_results(&mut h);
    assert!(h.state_mut().start_new_project(true));
    h.run_steps(3);
    h.get_by_label("The project was replaced; choose the results again.");
    press(&mut h, "Cancel");
    assert!(!h.state().export_pending());

    // The same with the file dialog open: its answer comes too late.
    let app = h.state_mut();
    let params = json!({"canvas": app.canvas, "nodes": [], "history": "all"});
    app.pick_export(super::super::Target::ResultsZip(params), "results.zip");
    assert!(app.start_new_project(true));
    h.run_steps(3);
    assert_eq!(h.state().notice.as_deref(), Some("Another project opened while choosing where to save; nothing was exported."));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn an_export_card_saves_what_it_would_write_into_a_folder_as_a_zip() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let mut h = show(app(&png(), "image/png", true));
    let dir = tempfile::tempdir().unwrap();
    evidence(&mut h, "zip-3-card");
    // No folder has been chosen, and none is needed.
    h.state_mut().exports.answer = Some(dir.path().join("Renders.zip"));
    press(&mut h, "Save as ZIP…");
    finish(&mut h);
    assert_eq!(h.state().notice.as_deref(), Some("Exported 1 file to Renders.zip."));
    evidence(&mut h, "zip-4-card-saved");
    let saved = files(&std::fs::read(dir.path().join("Renders.zip")).unwrap());
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].0, "Fox-out-1.png");
    assert_eq!(recipe_in(&saved[0].1), None, "no recipe unless the person asked for it");
}

#[test]
fn where_folders_cannot_be_written_the_zip_is_what_is_offered() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let _windows = NoFolders::new();
    let mut h = show(app(&png(), "image/png", true));
    assert!(h.query_by_label("Choose folder…").is_none() && h.query_by_label("Export").is_none());
    evidence(&mut h, "zip-5-card-no-folders");
    let dir = tempfile::tempdir().unwrap();
    h.state_mut().exports.answer = Some(dir.path().join("card.zip"));
    press(&mut h, "Save as ZIP…");
    finish(&mut h);
    assert!(dir.path().join("card.zip").exists());

    menu(&mut h);
    assert!(h.query_by_label("Save to folder…").is_none());
    evidence(&mut h, "zip-6-menu-no-folders");
    h.state_mut().exports.answer = Some(dir.path().join("picture.zip"));
    press_top(&mut h, "Save as ZIP…");
    h.run_steps(4);
    h.get_by_label("Only the chosen historical result items.");
    assert!(h.query_by_label("Save to folder…").is_none());
    evidence(&mut h, "zip-7-results-no-folders");
    press_top(&mut h, "Save as ZIP…");
    wait(&mut h, DONE);
    assert_eq!(files(&std::fs::read(dir.path().join("picture.zip")).unwrap()).len(), 2);
}

#[test]
fn the_browser_downloads_the_zip_a_file_for_each_frame() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let _browser = NoFolders::new();
    let mut h = many(40);
    h.state_mut().exports.runner = None;
    h.state_mut().exports.memory = Some(nodecraft_engine::zip_export::BROWSER_LIMIT);
    open_results(&mut h);
    h.get_by_label("A ZIP made in the browser holds up to 256.0 MB.");
    evidence(&mut h, "zip-8-results-browser");
    press(&mut h, "Save as ZIP…");
    assert!(dialog(&h, SAVING), "it is built between frames");
    evidence(&mut h, "zip-9-progress");
    press(&mut h, "Cancel save");
    wait(&mut h, DONE);
    h.get_by_label("Save cancelled; nothing was saved.");
    assert_eq!(h.state().exports.downloaded, None);
    press(&mut h, "Done");

    open_results(&mut h);
    press_top(&mut h, "Save as ZIP…");
    wait(&mut h, DONE);
    h.get_by_label("41 saved • 0 failed");
    let (name, bytes) = h.state_mut().exports.downloaded.take().unwrap();
    assert_eq!(name, "Many results.zip");
    let saved = files(&bytes);
    assert_eq!(saved.len(), 42);
    assert!(saved[..41].iter().all(|(_, data)| *data == png()));
    assert_eq!(manifest(&saved)["entries"].as_array().unwrap().len(), 41);
}

#[test]
fn a_card_is_downloaded_in_the_browser() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let _browser = NoFolders::new();
    let mut h = show(app(&png(), "image/png", true));
    h.state_mut().exports.runner = None;
    h.state_mut().exports.memory = Some(nodecraft_engine::zip_export::BROWSER_LIMIT);
    press(&mut h, "Save as ZIP…");
    finish(&mut h);
    let (name, bytes) = h.state_mut().exports.downloaded.take().unwrap();
    assert!(name.ends_with(".zip"), "{name}");
    assert_eq!(files(&bytes)[0].0, "Fox-out-1.png");
    assert_eq!(h.state().notice.as_deref(), Some(format!("Exported 1 file to {name}.").as_str()));
}

/// No save button is a dead end where no dialog can ask for a file: one result and all of them.
#[test]
fn a_cards_toolbar_downloads_its_results_in_the_browser() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let _browser = NoFolders::new();
    let mut h = show(app(&png(), "image/png", false));
    h.state_mut().exports.runner = None;
    h.state_mut().exports.memory = Some(nodecraft_engine::zip_export::BROWSER_LIMIT);
    for count in [1, 2] {
        if count == 2 {
            let image = |shade| {
                let png = nodecraft_media::encode_png(8, 8, &[shade; 256], &Default::default()).unwrap();
                (png, "image/png".parse().unwrap())
            };
            let made = [image(90), image(200)].map(|(png, mime)| {
                let hash = h.state_mut().session.import_asset(&png).unwrap();
                nodecraft_types::Value::Media(nodecraft_types::AssetRef { hash, mime, meta: Default::default() })
            });
            let made = Generation::new(GenerationId::from_bytes([0x5a; 16]), vec![nodecraft_types::Value::List(made.to_vec())]);
            h.state_mut().session.dispatch("run.record", &json!({"canvas": C, "results": [{"node": PICTURE, "generation": made}]})).unwrap();
        }
        h.state_mut().selection.only(PICTURE);
        h.run_steps(3);
        crate::app::card_toolbar::press(&mut h, "Save result");
        if count == 2 {
            assert!(h.query_by_label("All 2 to a folder…").is_none());
            h.get_by_label("All 2 as one ZIP…").click();
        }
        h.run_steps(4);
        h.get_by_label("Only the chosen historical result items.");
        press_top(&mut h, "Save as ZIP…");
        wait(&mut h, DONE);
        let (_, bytes) = h.state_mut().exports.downloaded.take().unwrap();
        let saved = files(&bytes);
        assert_eq!(saved.iter().filter(|(name, _)| name.ends_with(".png")).count(), count, "{:?}", saved.iter().map(|(name, _)| name).collect::<Vec<_>>());
        press(&mut h, "Done");
    }
}

/// A Technique's form stays open while another canvas is shown, and saves from the one it is on.
#[test]
fn a_result_is_downloaded_from_its_own_canvas_whichever_is_open() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let _browser = NoFolders::new();
    let mut h = show(app(&png(), "image/png", false));
    h.state_mut().exports.runner = None;
    h.state_mut().exports.memory = Some(nodecraft_engine::zip_export::BROWSER_LIMIT);
    assert!(h.state_mut().create_canvas(false) && h.state().canvas != C);
    let made = h.state().session.document().canvases()[&C].nodes()[&PICTURE].active.unwrap();
    h.state_mut().start_export(C, PICTURE, made, None, None, "picture.png");
    h.run_steps(4);
    assert_eq!(h.state().notice, None);
    press_top(&mut h, "Save as ZIP…");
    wait(&mut h, DONE);
    let (_, bytes) = h.state_mut().exports.downloaded.take().unwrap();
    assert_eq!(files(&bytes).iter().filter(|(name, _)| name.ends_with(".png")).count(), 1);
}

#[test]
fn a_zip_too_large_for_the_browser_is_refused_before_it_starts() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let _browser = NoFolders::new();
    let mut h = show(app(&png(), "image/png", true));
    h.state_mut().exports.runner = None;
    h.state_mut().exports.memory = Some(10);
    press(&mut h, "Save as ZIP…");
    h.run_steps(2);
    let said = h.state().notice.clone().unwrap().to_string();
    assert!(said.contains("holds up to 10 B") && said.contains("desktop app"), "{said}");
    assert!(!h.state().export_pending());

    open_results(&mut h);
    assert!(h.query_all_by_label_contains("Choose fewer results, or use the desktop app.").count() > 1, "the window says it too");
    assert!(h.get_all_by_label("Save as ZIP…").last().unwrap().accesskit_node().is_disabled());
    evidence(&mut h, "zip-10-too-large");
    press_top(&mut h, "Save as ZIP…");
    assert!(dialog(&h, "Save workflow results"));
    assert_eq!(h.state().exports.downloaded, None);
}

#[test]
fn a_folder_that_is_gone_is_said_and_nothing_is_saved() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let mut h = show(app(&png(), "image/png", true));
    let dir = tempfile::tempdir().unwrap();
    h.state_mut().exports.answer = Some(dir.path().join("missing").join("results.zip"));
    open_results(&mut h);
    press_top(&mut h, "Save as ZIP…");
    wait(&mut h, DONE);
    h.get_by_label("the export folder doesn't exist");
    assert!(h.query_by_label_contains("saved •").is_none());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn a_download_the_browser_refuses_is_never_called_saved() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let _browser = NoFolders::new();
    const WHY: &str = "The browser couldn't start the download.";
    let mut h = show(app(&png(), "image/png", true));
    h.state_mut().exports.runner = None;
    h.state_mut().exports.memory = Some(nodecraft_engine::zip_export::BROWSER_LIMIT);
    h.state_mut().exports.refused = Some(WHY.into());
    press(&mut h, "Save as ZIP…");
    finish(&mut h);
    assert_eq!(h.state().exports.refused, None, "it was tried");
    assert_eq!(h.state().notice.as_deref(), Some(WHY));
    assert!(!h.state().export_pending());

    h.state_mut().exports.refused = Some(WHY.into());
    open_results(&mut h);
    press_top(&mut h, "Save as ZIP…");
    wait(&mut h, DONE);
    assert_eq!(h.state().exports.refused, None, "it was tried");
    assert!(h.query_all_by_label(WHY).count() > 0);
    assert!(h.query_by_label_contains("saved •").is_none() && h.query_by_label_contains(".zip").is_none());
    evidence(&mut h, "zip-11-download-refused");
    press(&mut h, "Done");
    assert!(!h.state().export_pending());
    assert_eq!(h.state().exports.downloaded, None);
}

#[test]
fn only_the_places_there_are_get_named() {
    // Windows starts out like this.
    let here = if cfg!(unix) { "to a folder or as one ZIP" } else { "as one ZIP" };
    assert_eq!(super::places(), here);
    let _windows = NoFolders::new();
    assert_eq!(super::places(), "as one ZIP");
    let mut h = show(app(&png(), "image/png", true));
    crate::app::topbar_tests::reveal(&mut h, "Save workflow results…");
    h.get_by_label("Save workflow results…").hover();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.query_by_label_contains("when none are selected, as one ZIP").is_none() {
        h.step();
        assert!(std::time::Instant::now() < end, "the hover text names what this computer can do");
    }
    assert!(h.query_by_label_contains("to a folder").is_none());
}

#[test]
fn the_palette_opens_the_window_instead_of_asking_for_parameters() {
    let mut h = show(app(&png(), "image/png", true));
    let entries = h.state().palette_entries();
    let listed = |id: &'static str| entries.iter().any(|entry| entry.target == crate::palette::Target::Command(id));
    assert!(listed("export.results_zip") && !listed("export.results_zip_plan") && !listed("export.node_zip"));
    // One name in the menu, the palette and the window; "zip" finds it too.
    let entry = entries.iter().find(|entry| entry.target == crate::palette::Target::Command("export.results_zip")).unwrap();
    assert_eq!(entry.label, "Save workflow results");
    for query in ["workflow results", "results_zip"] {
        let at = h.state().viewport.center();
        h.state_mut().palette = Some(crate::palette::Palette::new(egui::Pos2::ZERO, at));
        h.run();
        h.event(egui::Event::Text(query.into()));
        h.run_steps(3);
        h.key_press(egui::Key::Enter);
        h.run_steps(5);
        assert!(dialog(&h, "Save workflow results"), "{query}: {:?}", h.state().notice);
        press_top(&mut h, "Cancel");
        assert!(!dialog(&h, "Save workflow results"));
    }
    assert!(crate::palette::score("zip", entry).is_some());
}

#[test]
fn a_card_that_is_gone_is_said() {
    let mut h = show(app(&png(), "image/png", true));
    let ctx = h.ctx.clone();
    let canvas = h.state().canvas;
    h.state_mut().session.dispatch("node.remove", &json!({"canvas": canvas, "id": CARD})).unwrap();
    h.state_mut().export_card_zip(CARD, &ctx);
    assert!(h.state().notice.is_some() && !h.state().export_pending());
}

#[test]
fn a_selection_is_all_a_zip_holds() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let mut h = many(3);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("picked.zip");
    h.state_mut().exports.answer = Some(path.clone());
    h.state_mut().selection.only(MANY);
    open_results(&mut h);
    h.get_by_label("3 files, all ready");
    press(&mut h, "Active results only");
    h.get_by_label("1 file, ready");
    press(&mut h, "All history");
    press_top(&mut h, "Save as ZIP…");
    wait(&mut h, DONE);
    let saved = files(&std::fs::read(path).unwrap());
    assert_eq!(saved.len(), 4, "three results and their manifest");
    let report = manifest(&saved);
    assert!(report["entries"].as_array().unwrap().iter().all(|entry| entry["result"]["node"] == json!(MANY)), "{report}");
}

/// The window `id` lies whole on the screen at the sizes its neighbours are checked at, with none
/// of its controls over another, and `answer` can be reached.
fn fits(h: &mut App, id: &str, answer: &str) {
    for size in [(1280.0, 720.0), (1000.0, 700.0), (640.0, 400.0), (320.0, 200.0), (1000.0, 900.0)] {
        h.set_size(size.into());
        h.run_steps(8);
        let what = format!("{id} at {size:?}");
        // In a short one there may be only file names in sight until it is scrolled.
        if size.1 > 400.0 {
            crate::app::panel_check::check_question(h, egui::Id::new(id.to_owned()), &what);
        }
        // A window too short for it all scrolls, as every question does.
        h.hover_at(h.ctx.content_rect().center());
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -4000.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(30);
        crate::app::panel_check::check_question(h, egui::Id::new(id.to_owned()), &what);
        let button = h.get_all_by_label(answer).last().unwrap().rect();
        assert!(h.ctx.content_rect().contains_rect(button), "{what}: {answer} {button:?}");
    }
}

#[test]
fn the_results_window_is_asked_whole_in_small_windows() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    for folders in [true, false] {
        let _windows = (!folders).then(NoFolders::new);
        let mut h = many(12);
        let runner = Arc::new(Held::default());
        h.state_mut().exports.runner = Some(runner.clone());
        open_results(&mut h);
        fits(&mut h, "results_save966", "Cancel");
        h.state_mut().exports.answer = Some(dir.path().join("many.zip"));
        press_top(&mut h, "Save as ZIP…");
        wait(&mut h, SAVING);
        fits(&mut h, "results_save966", "Cancel save");
        runner.0.lock().unwrap().take().unwrap().run();
        wait(&mut h, DONE);
        fits(&mut h, "results_save966", "Done");
    }
}

#[test]
fn a_cards_zip_can_be_cancelled_in_small_windows() {
    let _serial = EXPORT_TESTS.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Renders.zip");
    let mut h = show(app(&png(), "image/png", true));
    let runner = Arc::new(Held::default());
    h.state_mut().exports.runner = Some(runner.clone());
    h.state_mut().exports.answer = Some(path.clone());
    press(&mut h, "Save as ZIP…");
    h.run_steps(4);
    fits(&mut h, "card_export746", "Cancel export");
    press_top(&mut h, "Cancel export");
    runner.0.lock().unwrap().take().unwrap().run();
    finish(&mut h);
    assert!(!path.exists());
    // What it says about it stands on the canvas, clear of the bars around it.
    for size in [(1280.0, 720.0), (640.0, 400.0)] {
        h.set_size(size.into());
        h.run_steps(8);
        let said = h.state().notice.as_deref().unwrap().to_owned();
        let notice = h.get_by_label(&said).rect();
        assert!(h.state().viewport.contains_rect(notice), "{said}: {notice:?} in {:?}", h.state().viewport);
    }
}

#[test]
fn an_export_cards_buttons_stand_in_two_columns() {
    let h = show(app(&png(), "image/png", true));
    let at = |name: &str| h.get_by_label(name).rect();
    let (zip, preview) = (at("Save as ZIP…"), at(crate::app::PREVIEW_RECIPE));
    assert!(zip.right() < preview.left() && (zip.width() - preview.width()).abs() < 1.0);
    // Windows has no row for a folder above it.
    if crate::app::folder_saving_unavailable().is_some() {
        return;
    }
    let (export, choose) = (at("Export"), at("Choose folder…"));
    for (above, below) in [(export, zip), (choose, preview)] {
        assert!((above.left() - below.left()).abs() < 1.0 && (above.width() - below.width()).abs() < 1.0, "{above:?} over {below:?}");
    }
}
