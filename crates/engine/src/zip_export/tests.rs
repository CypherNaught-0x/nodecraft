//! A ZIP holds what the folder export writes, under the same names, and either is whole or isn't
//! there.
use super::*;
use crate::Session;
use crate::export_job::{ExportPhase, ExportResult};
use crate::impact::Impact;
use crate::recipe::tests::{asset, catalog, job, jpeg, png};
use crate::save_runner::{SaveJob, SaveRunner};
use nodecraft_graph::{Canvas, Change, Edge, Endpoint, Generation, Node, Port, Project};
use nodecraft_nodes::export as export_card;
use nodecraft_types::{EdgeId, GenerationId, Modality, PortType, ProjectId, Value};
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::Mutex;

const C: CanvasId = CanvasId::from_bytes([0x24; 16]);
const CARD: u8 = 9;
const SOUND: &[u8] = b"RIFF\0\0\0\0WAVEfmt ";

/// Keeps a background job until the test runs it.
#[derive(Default)]
struct Held(Mutex<Option<SaveJob>>);
impl SaveRunner for Held {
    fn spawn(&self, job: SaveJob) -> Result<(), SaveJob> {
        *self.0.lock().unwrap() = Some(job);
        Ok(())
    }
}
impl Held {
    fn run(&self) {
        self.0.lock().unwrap().take().unwrap().run();
    }
}

fn id(n: u8) -> NodeId {
    NodeId::from_bytes([n; 16])
}

/// Four results, all wired into an Export to folder card, and `extra`. Two of them ask for one file
/// name, and one image is of a kind that can't hold its recipe. No two names differ only by case:
/// a folder takes both of those on some systems, and a ZIP never does.
fn session(extra: Option<(&str, &[u8])>) -> (Session, Arc<Held>) {
    session_with(extra.map(|(title, bytes)| (title, bytes, "image/png", "image")))
}

fn session_with(extra: Option<(&str, &[u8], &str, &str)>) -> (Session, Arc<Held>) {
    let (one, two, photo) = (png(10), png(200), jpeg());
    let mut files: Vec<(&str, &[u8], &str, &str)> = vec![
        ("Fox", &one, "image/png", "image"),
        ("Fox", &two, "image/png", "image"),
        ("fox", &photo, "image/jpeg", "image"),
        ("Sound", SOUND, "audio/wav", "audio"),
    ];
    files.extend(extra);
    let mut project = Project::new(ProjectId::from_bytes([0x24; 16]), "Foxes: a/b").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let kinds = nodecraft_nodes::Registry::builtins().unwrap();
    let card = kinds.get(export_card::ID).unwrap().instantiate_instance(id(CARD), Default::default(), &Default::default()).unwrap();
    Change::AddNode { canvas: C, node: card }.apply(&mut project).unwrap();
    for (n, (title, bytes, mime, port)) in (1u8..).zip(&files) {
        let mut node = Node::new(id(n), nodecraft_nodes::generation::KIND);
        node.title = (*title).into();
        let modality = match *port {
            "audio" => Modality::Audio,
            "document" => Modality::Document,
            _ => Modality::Image,
        };
        node.outputs = vec![Port { name: "out".into(), port_type: PortType { modality, many: false } }];
        let mut made = Generation::new(GenerationId::from_bytes([n; 16]), vec![Value::Media(asset(bytes, mime))]);
        made.settings = vec![job("a fox")];
        node.active = Some(made.id);
        node.history.push(made);
        Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
        let edge = Edge {
            id: EdgeId::from_bytes([n; 16]),
            from: Endpoint { node: id(n), port: "out".into() },
            to: Endpoint { node: id(CARD), port: (*port).into() },
            order: u32::from(n),
        };
        Change::Connect { canvas: C, edge }.apply(&mut project).unwrap();
    }
    let catalog = catalog(50);
    let kinds = catalog.registry().unwrap();
    let mut resources = crate::commands::Resources::default();
    resources.insert(catalog.run_catalog());
    resources.insert(catalog);
    let mut session = Session::with_registries(project, crate::commands::Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources);
    for bytes in [&one[..], &two, &photo, SOUND] {
        session.import_asset(bytes).unwrap();
    }
    let runner = Arc::new(Held::default());
    session.set_export_runner(runner.clone());
    (session, runner)
}

fn set(session: &mut Session, name: &str, value: &str) {
    session.dispatch("node.param_set", &json!({"canvas": C, "id": id(CARD), "name": name, "value": {"type":"text","value":value}})).unwrap();
}

fn unzipped(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..zip.len())
        .map(|index| {
            let mut entry = zip.by_index(index).unwrap();
            let mut content = Vec::new();
            entry.read_to_end(&mut content).unwrap();
            (entry.name().unwrap().into_owned(), content)
        })
        .collect()
}

fn names(files: &[(String, Vec<u8>)]) -> Vec<&str> {
    files.iter().map(|(name, _)| name.as_str()).collect()
}

fn files_in(folder: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|file| file.unwrap())
        .filter(|file| file.path().is_file())
        .map(|file| (file.file_name().into_string().unwrap(), std::fs::read(file.path()).unwrap()))
        .collect();
    files.sort();
    files
}

fn results_args(path: &Path) -> Json {
    json!({"canvas": C, "template": "{title}", "path": path})
}

/// The folder export and the ZIP side by side: every file, its bytes and the manifest.
#[cfg(unix)]
#[test]
fn a_results_zip_holds_exactly_what_the_folder_export_writes() {
    // The missing file is a failed entry in both.
    let (mut s, runner) = session(Some(("Gone", b"never imported")));
    for recipe in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let host = crate::local_export::ExportHost::authorize(dir.path()).unwrap();
        let args = json!({"canvas": C, "template": "{title}", "recipe": recipe, "destination": dir.path()});
        crate::local_export::dispatch_with_host(&mut s, &host, "export.results_start", &args).unwrap();
        runner.run();
        let folder = files_in(dir.path());

        let at = tempfile::tempdir().unwrap();
        let path = at.path().join("results.zip");
        let mut args = results_args(&path);
        args["recipe"] = json!(recipe);
        let result = s.dispatch("export.results_zip", &args).unwrap();
        let mut zip = unzipped(&std::fs::read(&path).unwrap());
        assert_eq!(zip.last().unwrap().0, "workflow-results.json");
        assert_eq!(result["counts"], json!({"written": 4, "failed": 1, "skipped": 0, "not_started": 0}));
        zip.sort();
        assert_eq!(names(&zip), names(&folder));
        assert_eq!(zip, folder, "recipe {recipe}");
        assert_eq!(names(&zip).contains(&"fox.jpg.recipe.json"), recipe);
    }
}

#[cfg(unix)]
#[test]
fn a_card_zip_holds_exactly_what_the_folder_export_writes_into_its_subfolder() {
    let (mut s, _) = session(None);
    set(&mut s, "template", "{title}");
    // Not a name in it that some system refuses, so none is changed.
    const FOLDER: &str = ".Renders (final)/Q1+Q2 'Müller' & co, v1.2";
    set(&mut s, "subfolder", FOLDER);
    for (policy, counts) in [("skip", [3, 0, 1]), ("numbered", [4, 0, 0]), ("overwrite", [3, 1, 0])] {
        set(&mut s, "on_collision", policy);
        let dir = tempfile::tempdir().unwrap();
        let sub = FOLDER.split('/').fold(dir.path().to_path_buf(), |at, part| at.join(part));
        std::fs::create_dir_all(&sub).unwrap();
        let host = crate::local_export::ExportHost::authorize(dir.path()).unwrap();
        let args = json!({"canvas": C, "node": id(CARD), "recipe": true});
        let ran = crate::local_export::dispatch_with_host(&mut s, &host, "export.node_run", &args).unwrap();
        let folder: Vec<_> = files_in(&sub).into_iter().map(|(name, bytes)| (format!("{FOLDER}/{name}"), bytes)).collect();

        let path = dir.path().join("card.zip");
        let mut result = s.dispatch("export.node_zip", &json!({"canvas": C, "node": id(CARD), "recipe": true, "path": path})).unwrap();
        let mut zip = unzipped(&std::fs::read(&path).unwrap());
        zip.sort();
        assert_eq!(names(&zip), names(&folder));
        assert_eq!(zip, folder, "{policy}");
        assert_eq!([&result["counts"]["written"], &result["counts"]["failed"], &result["counts"]["skipped"]], counts.each_ref().map(|n| json!(n)).each_ref());
        assert_eq!(result["folder"], FOLDER);
        assert_eq!(result["bytes"], std::fs::metadata(&path).unwrap().len());
        for own in ["folder", "bytes"] {
            result.as_object_mut().unwrap().remove(own);
        }
        assert_eq!(result, ran, "the same outcome, file by file");
    }
}

#[test]
fn names_differ_by_more_than_case_and_are_safe_on_every_system() {
    let gone = png(77);
    let (mut s, _) = session(Some(("con", &gone)));
    s.import_asset(&gone).unwrap();
    s.dispatch("node.title", &json!({"canvas": C, "id": id(2), "title": "fox"})).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("results.zip");
    s.dispatch("export.results_zip", &results_args(&path)).unwrap();
    let first = std::fs::read(&path).unwrap();
    assert_eq!(names(&unzipped(&first)), ["Fox.png", "fox (2).png", "fox.jpg", "Sound.wav", "_con.png", "workflow-results.json"]);
    // The same results always make the same file.
    let mut again = results_args(&path);
    again["overwrite"] = json!(true);
    s.dispatch("export.results_zip", &again).unwrap();
    assert!(std::fs::read(&path).unwrap() == first);

    set(&mut s, "template", "{index}");
    set(&mut s, "subfolder", "aux/shots");
    let args = json!({"canvas": C, "node": id(CARD), "path": dir.path().join("card.zip")});
    assert_eq!(s.dispatch("export.node_zip_plan", &json!({"canvas": C, "node": id(CARD)})).unwrap()["folder"], "_aux/shots");
    s.dispatch("export.node_zip", &args).unwrap();
    let card = unzipped(&std::fs::read(dir.path().join("card.zip")).unwrap());
    assert!(card.iter().all(|(name, _)| name.starts_with("_aux/shots/")), "{:?}", names(&card));
}

#[test]
fn a_subfolder_is_changed_only_where_a_system_refuses_its_name() {
    let long = "n".repeat(255);
    for (part, name) in [
        ("Renders (final)", "Renders (final)"),
        (".hidden~", ".hidden~"),
        ("[a] #1 @2 100% = {b}; `c`!", "[a] #1 @2 100% = {b}; `c`!"),
        ("a<b>c\"d|e?f*", "a_b_c_d_e_f_"),
        ("v1. .", "v1"),
        ("...", "_"),
        ("NUL.txt", "_NUL.txt"),
        ("..", "_"),
        ("a/b\\c:d", "a_b_c_d"),
        (&long, &long),
    ] {
        assert_eq!(folder_name(part).unwrap(), name, "{part}");
        assert!(safe_entry_name(name));
    }
    let too_long = format!("{long}n");
    assert_eq!(folder_name(&too_long).unwrap_err().kind, ErrorKind::InvalidInput);
    // Before anything is written, and before a person is asked where to.
    let (mut s, _) = session(None);
    set(&mut s, "subfolder", &too_long);
    let error = s.dispatch("export.node_zip_plan", &json!({"canvas": C, "node": id(CARD)})).unwrap_err();
    assert!(error.message.contains("255 bytes"), "{}", error.message);
}

/// As long as the card takes it, with names of the longest there are: the plan says ready, and so
/// it is, also in a ZIP whose size in memory was reckoned beforehand.
#[test]
fn files_under_the_longest_subfolder_are_saved() {
    let more = png(77);
    let title = "é".repeat(60);
    let (mut s, _) = session(Some((&title, &more)));
    s.import_asset(&more).unwrap();
    set(&mut s, "template", "{title}");
    set(&mut s, "on_collision", "numbered");
    let folder = [&"a".repeat(255)[..], &"b".repeat(255)].join("/");
    set(&mut s, "subfolder", &folder);
    let mut args = json!({"canvas": C, "node": id(CARD), "recipe": true});
    let plan = s.dispatch("export.node_zip_plan", &args).unwrap();
    assert!(plan["entries"].as_array().unwrap().iter().all(|entry| entry["state"] == "planned"), "{plan}");
    s.swap_resource(Some(MemoryExports { limit: 1_000_000 }));
    s.dispatch("export.node_zip", &args).unwrap();
    let made = std::iter::repeat_with(|| s.step_export()).take(6).last().flatten().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("card.zip");
    args["path"] = json!(path);
    let result = s.dispatch("export.node_zip", &args).unwrap();
    assert_eq!((&result["counts"]["written"], &result["counts"]["failed"]), (&json!(5), &json!(0)), "{result}");
    assert!(made == std::fs::read(&path).unwrap());
    let files = unzipped(&made);
    assert!(files.iter().any(|(name, _)| *name == format!("{folder}/{title}.png")), "{:?}", names(&files));
    assert!(files.iter().any(|(name, _)| *name == format!("{folder}/fox.jpg.recipe.json")), "{:?}", names(&files));
}

/// The names are given out before it is known which images get a recipe file beside them.
#[test]
fn a_file_named_like_an_earlier_recipe_costs_only_itself() {
    let notes = br#"{"notes": 1}"#;
    let (mut s, _) = session_with(Some(("fox.jpg.recipe", notes, "application/json", "document")));
    s.import_asset(notes).unwrap();
    set(&mut s, "template", "{title}");
    set(&mut s, "on_collision", "numbered");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("card.zip");
    let mut args = json!({"canvas": C, "node": id(CARD), "recipe": true, "path": path, "overwrite": true});
    let result = s.dispatch("export.node_zip", &args).unwrap();
    let last = &result["entries"][4];
    assert_eq!((&last["file"], &last["state"]), (&json!("fox.jpg.recipe.json"), &json!("failed")), "{result}");
    assert!(last["reason"].as_str().unwrap().contains("already"), "{last}");
    let saved = unzipped(&std::fs::read(&path).unwrap());
    assert_eq!(names(&saved), ["Fox.png", "Fox (2).png", "fox.jpg", "fox.jpg.recipe.json", "Sound.wav"]);
    assert_ne!(saved[3].1, notes);
    // Without recipes the name is free.
    args["recipe"] = json!(false);
    assert_eq!(s.dispatch("export.node_zip", &args).unwrap()["counts"]["written"], 5);
}

#[test]
fn a_plan_needs_no_folder_and_tells_the_size_and_a_name() {
    let (mut s, _) = session(None);
    let size = (png(10).len() + png(200).len() + jpeg().len() + SOUND.len()) as u64;
    let plan = s.dispatch("export.results_zip_plan", &json!({"canvas": C, "recipe": true})).unwrap();
    assert_eq!((plan["total"].as_u64(), plan["ready"].as_u64(), plan["recipes"].as_u64()), (Some(4), Some(4), Some(3)));
    assert_eq!((plan["bytes"].as_u64(), &plan["limit"], &plan["fits"]), (Some(size), &Json::Null, &json!(true)));
    let name = plan["suggested_name"].as_str().unwrap();
    assert!(name.starts_with("Foxes") && name.ends_with("results.zip") && !name.contains(['/', ':']), "{name}");
    let plan = s.dispatch("export.node_zip_plan", &json!({"canvas": C, "node": id(CARD)})).unwrap();
    assert_eq!((plan["bytes"].as_u64(), plan["entries"].as_array().unwrap().len(), &plan["folder"]), (Some(size), 4, &Json::Null));
}

#[test]
fn a_file_already_there_is_replaced_only_when_asked_and_only_by_a_whole_zip() {
    let (mut s, runner) = session(None);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("results.zip");
    std::fs::write(&path, "mine").unwrap();
    let untouched = |at: &str| {
        assert_eq!(files_in(dir.path()), [("results.zip".to_owned(), b"mine".to_vec())], "{at}");
    };
    let mut args = results_args(&path);
    assert_eq!(s.dispatch("export.results_zip", &args).unwrap_err().kind, ErrorKind::Conflict);
    untouched("not asked to replace");

    args["overwrite"] = json!(true);
    args["background"] = json!(true);
    let pending = s.dispatch("export.results_zip", &args).unwrap();
    s.dispatch("export.cancel", &json!({"id": pending["pending"]})).unwrap();
    runner.run();
    assert_eq!(s.export_status().unwrap().result, Some(ExportResult::Cancelled));
    untouched("cancelled");

    // Results whose media is all gone make no ZIP, and the message says why.
    let mut none = args.clone();
    none["background"] = json!(false);
    let (mut empty, _) = session(Some(("Gone", b"never imported")));
    none["nodes"] = json!([id(5)]);
    let error = empty.dispatch("export.results_zip", &none).unwrap_err();
    assert!(error.message.contains("no ZIP was made") && error.message.contains("missing"), "{}", error.message);
    untouched("nothing to save");

    s.dispatch("export.results_zip", &args).unwrap();
    runner.run();
    let status = s.export_status().unwrap();
    let Some(ExportResult::Exported { bytes, details }) = status.result else { panic!("{status:?}") };
    assert_eq!((bytes, details["counts"]["written"].as_u64()), (std::fs::metadata(&path).unwrap().len(), Some(4)));
    let archive = status.archive.unwrap();
    assert_eq!((archive.completed_media, archive.total_media, archive.copied_bytes), (4, 4, archive.total_bytes));
    assert_eq!(unzipped(&std::fs::read(&path).unwrap()).len(), 5);
    assert_eq!(files_in(dir.path()).len(), 1);
}

#[test]
fn a_path_is_needed_and_must_name_a_file_in_an_existing_folder() {
    let (mut s, _) = session(None);
    let dir = tempfile::tempdir().unwrap();
    for command in ["export.results_zip", "export.node_zip"] {
        let base = if command == "export.node_zip" { json!({"canvas": C, "node": id(CARD)}) } else { json!({"canvas": C}) };
        assert!(s.dispatch(command, &base).unwrap_err().message.contains("path is missing"));
        for (path, kind) in [
            (std::path::PathBuf::from("results.zip"), ErrorKind::InvalidInput),
            (dir.path().to_path_buf(), ErrorKind::InvalidInput),
            (dir.path().join("none").join("results.zip"), ErrorKind::NotFound),
        ] {
            let mut args = base.clone();
            args["path"] = json!(path);
            args["overwrite"] = json!(true);
            assert_eq!(s.dispatch(command, &args).unwrap_err().kind, kind, "{command} {path:?}");
        }
    }
    assert!(files_in(dir.path()).is_empty());
}

/// Where the ZIP goes is the person's business, not that of whoever gets it.
#[test]
fn the_manifest_never_repeats_where_the_zip_went() {
    let (s, _) = session(None);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("results.zip");
    let mut project = s.document().clone();
    let mut node = project.canvases()[&C].nodes()[&id(1)].clone();
    node.id = id(20);
    node.history[0].id = GenerationId::from_bytes([20; 16]);
    node.active = Some(node.history[0].id);
    node.history[0].settings[0].inputs[0].value = Value::Text(format!("{} and {}", path.display(), dir.path().join("other").display()));
    Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    let mut s = Session::new(project).unwrap();
    s.import_asset(&png(10)).unwrap();
    s.dispatch("export.results_zip", &json!({"canvas": C, "nodes": [id(20)], "path": path})).unwrap();
    let files = unzipped(&std::fs::read(&path).unwrap());
    let manifest = String::from_utf8(files.last().unwrap().1.clone()).unwrap();
    let folder = json!(dir.path()).to_string();
    assert!(manifest.contains("[destination]") && !manifest.contains(folder.trim_matches('"')), "{manifest}");
}

/// Writes until `room` is used up, as a full disk does.
struct Full {
    file: Cursor<Vec<u8>>,
    room: usize,
}
impl Write for Full {
    fn write(&mut self, part: &[u8]) -> std::io::Result<usize> {
        self.room = self.room.checked_sub(part.len()).ok_or(std::io::ErrorKind::StorageFull)?;
        self.file.write(part)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Seek for Full {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(to)
    }
}

/// What the command would write, without dispatching it.
fn archive(s: &Session, args: &Json) -> Archive {
    let Effect::ZipExport { archive, .. } = run_results(&s.context(crate::commands::Phase::Dispatch), args).unwrap() else { panic!("a ZIP") };
    *archive
}

#[test]
fn a_full_disk_or_a_cancel_midway_ends_the_whole_zip() {
    let (s, _) = session(None);
    let dir = tempfile::tempdir().unwrap();
    let what = archive(&s, &results_args(&dir.path().join("results.zip")));
    let none = TransferCancel::default();
    let whole = what.write_to(s.assets(), Cursor::new(Vec::new()), &none, &mut |_| {}).unwrap().0.into_inner().len();
    for room in (0..whole).step_by(37) {
        let out = Full { file: Cursor::new(Vec::new()), room };
        assert!(what.write_to(s.assets(), out, &none, &mut |_| {}).is_err(), "{room} of {whole} bytes free");
    }
    let cancel = TransferCancel::default();
    let mut stop = |progress: Progress| {
        if progress.completed_media == 2 {
            cancel.cancel();
        }
    };
    let error = what.write_to(s.assets(), Cursor::new(Vec::new()), &cancel, &mut stop).err().unwrap();
    assert!(TransferCancel::is_cancellation(&error));
}

#[test]
fn without_files_a_zip_is_built_in_memory_a_step_at_a_time() {
    let (mut s, _) = session(None);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("results.zip");
    let mut args = results_args(&path);
    args["recipe"] = json!(true);
    s.dispatch("export.results_zip", &args).unwrap();
    args.as_object_mut().unwrap().remove("path");

    s.swap_resource(Some(MemoryExports { limit: 1_000_000 }));
    assert_eq!(s.dispatch("export.results_zip_plan", &args).unwrap()["limit"], 1_000_000);
    let pending = s.dispatch("export.results_zip", &args).unwrap();
    assert!(pending["pending"].is_u64());
    assert_eq!(s.dispatch("export.results_zip", &args).unwrap_err().kind, ErrorKind::Busy);
    for done in 1..=4 {
        assert_eq!(s.step_export(), None);
        let status = s.export_status().unwrap();
        assert_eq!((status.phase, status.archive.unwrap().completed_media, status.result), (ExportPhase::Writing, done, None));
    }
    let made = s.step_export().unwrap();
    assert!(made == std::fs::read(&path).unwrap(), "the very file the desktop app writes");
    assert!(matches!(s.export_status().unwrap().result, Some(ExportResult::Exported { bytes, .. }) if bytes == made.len() as u64));
    assert_eq!(s.step_export(), None);

    // A cancel is seen at the next step, and leaves room for another export.
    let pending = s.dispatch("export.node_zip", &json!({"canvas": C, "node": id(CARD)})).unwrap();
    assert_eq!(s.step_export(), None);
    s.dispatch("export.cancel", &json!({"id": pending["pending"]})).unwrap();
    assert_eq!(s.step_export(), None);
    assert_eq!(s.export_status().unwrap().result, Some(ExportResult::Cancelled));
    // One left behind with its project has ended too.
    s.dispatch("export.node_zip", &json!({"canvas": C, "node": id(CARD)})).unwrap();
    let watch = s.export_watch().unwrap();
    drop(s);
    assert_eq!(watch.status().result, Some(ExportResult::Cancelled));
}

#[test]
fn a_zip_too_large_for_memory_is_refused_before_it_starts() {
    let (mut s, _) = session(None);
    s.swap_resource(Some(MemoryExports { limit: 100 }));
    let plan = s.dispatch("export.results_zip_plan", &json!({"canvas": C})).unwrap();
    assert_eq!((&plan["limit"], &plan["fits"]), (&json!(100), &json!(false)));
    for (command, args) in [("export.results_zip", json!({"canvas": C})), ("export.node_zip", json!({"canvas": C, "node": id(CARD)}))] {
        assert!(s.enabled(command, &args).is_err());
        let error = s.dispatch(command, &args).unwrap_err();
        assert!(error.message.contains("choose fewer results"), "{}", error.message);
    }
    assert!(s.export_status().is_none());
}

#[test]
fn whoever_approves_it_is_told_the_file_and_what_it_replaces() {
    let (s, _) = session(None);
    let dir = tempfile::tempdir().unwrap();
    let mut args = results_args(&dir.path().join("results.zip"));
    args["recipe"] = json!(true);
    args["overwrite"] = json!(true);
    let Impact::Host(said) = s.impact("export.results_zip", &args).unwrap() else { panic!("a ZIP is written by the host") };
    let said = format!("{said:?}");
    for part in ["4 files into the ZIP", "results.zip", "Replaces a file already there", "how the images were made"] {
        assert!(said.contains(part), "{part}: {said}");
    }
}
