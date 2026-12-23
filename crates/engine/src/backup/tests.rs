use super::files;
use super::*;
use crate::asset_library::FileAssetLibrary;
use crate::element_library::{ElementStore, Elements, FileElements, Saved};
use crate::library::{FileLibrary, Library, LibraryStore};
use crate::shader_library::{ShaderLibrary, file_store};
use crate::skills::{FileSkills, SkillStore};
use crate::{Session, asset_library::AssetLibraryStore};
use nodecraft_format::backup::{BackupEntry, BackupManifest, BackupWriter, Protection};
use nodecraft_graph::{Canvas, Change, Node, Skill, Technique, TechniquePort};
use nodecraft_types::{AssetRef, Blake3, CanvasId, MediaMeta, Modality, NodeId, PortType, ProjectId, SkillId, TechniqueId, Value as Param};
use std::collections::BTreeMap;
use std::path::Path;

const WORDS: &str = "correct horse battery";
/// What a settings folder holds beside the libraries.
const KEY: &str = "sk-live-never-in-a-backup";

fn picture(n: u8) -> (AssetRef, Vec<u8>) {
    let bytes = vec![n; 2000];
    let hash = Blake3::from_bytes(*blake3::hash(&bytes).as_bytes());
    (AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta::default() }, bytes)
}

/// A session over a project called “Möwen” holding one file, whose libraries are in `folder`.
fn session(folder: &Path) -> Session {
    let canvas = CanvasId::from_bytes([1; 16]);
    let mut project = Project::new(ProjectId::from_bytes([7; 16]), "Möwen").unwrap();
    Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
    let mut session = Session::new(project).unwrap();
    let hash = session.import_asset(b"a file on a card").unwrap();
    let mut card = Node::new(NodeId::from_bytes([5; 16]), "test.text");
    card.params.insert("file".into(), Param::Media(AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: MediaMeta::default() }));
    session.dispatch("node.add", &json!({"canvas": canvas, "node": card})).unwrap();
    session.swap_resource(Some(LibrariesFolder(folder.to_owned())));
    session
}

fn technique(id: u8, version: u32) -> Canvas {
    let kinds = nodecraft_nodes::Registry::builtins().unwrap();
    let node = kinds.get("source.text").unwrap().instantiate_instance(NodeId::from_bytes([id; 16]), Default::default(), &Default::default()).unwrap();
    let port_type = PortType { modality: Modality::Text, many: false };
    let info = Technique {
        id: TechniqueId::from_bytes([id; 16]),
        version,
        name: "Say".into(),
        description: String::new(),
        category: String::new(),
        tags: Vec::new(),
        inputs: Vec::new(),
        outputs: vec![TechniquePort { name: "Out".into(), description: String::new(), node: node.id, port: "out".into(), port_type, key: None }],
        params: Vec::new(),
        source: None,
        retired: false,
    };
    Canvas::technique(CanvasId::from_bytes([id; 16]), "Say", info, vec![node], Vec::new()).unwrap()
}
fn skill(id: u8, name: &str, instructions: &str) -> Skill {
    serde_json::from_value(json!({"id": SkillId::from_bytes([id; 16]), "version": 1, "name": name, "instructions": instructions})).unwrap()
}

/// The five libraries of a settings folder: how `techniques` are numbered, the `pictures` in My
/// library, what the Element “Hero” shows, the versions of the shader “Glow”, and the skills.
fn fill(folder: &Path, techniques: &[(u8, u32)], pictures: &[u8], hero: u8, glow: &[(u32, &str)], skills: &[Skill]) {
    let json = |value: Json| serde_json::to_vec(&value).unwrap();
    let canvases: Vec<Canvas> = techniques.iter().map(|(id, version)| technique(*id, *version)).collect();
    FileLibrary::new(folder.join("library")).save(&json(json!({"version": 1, "techniques": canvases}))).unwrap();
    let assets = FileAssetLibrary::new(folder.join("assets"));
    let mut entries = Vec::new();
    for n in pictures {
        let (asset, bytes) = picture(*n);
        assets.put_media(&asset.hash, &bytes).unwrap();
        entries.push(json!({"asset": asset, "name": format!("Picture {n}"), "bytes": bytes.len()}));
    }
    assets.save(&json(json!({"version": 1, "assets": entries}))).unwrap();
    let elements = FileElements::new(folder.join("elements"));
    let (asset, bytes) = picture(hero);
    elements.put_media(&asset.hash, &bytes).unwrap();
    let saved = Saved { name: "Hero".into(), category: "character".into(), guidelines: String::new(), images: vec![asset], sheet: None, shared: false };
    elements.save(&json(json!({"version": 1, "elements": [saved]}))).unwrap();
    let versions: Vec<Json> = glow.iter().map(|(version, source)| json!({"version": version, "shader": {"source": source, "params": []}})).collect();
    let next = glow.last().map_or(1, |(version, _)| version + 1);
    file_store(folder.join("shaders")).save(&json(json!({"version": 1, "shaders": [{"name": "Glow", "next": next, "versions": versions}]}))).unwrap();
    let skills = skills.iter().map(|skill| (skill.id, skill.clone())).collect();
    FileSkills::new(folder.join("skills")).save(&crate::skills::to_bytes(&skills).unwrap()).unwrap();
}

/// Every file below `folder` with its bytes, locks aside, named with `/` on every system.
fn tree(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(at) = folders.pop() {
        for entry in std::fs::read_dir(at).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_none_or(|e| e != "lock") && path.file_name().is_none_or(|n| n != ".lock" && n != ".skills.lock") {
                let name = path.strip_prefix(folder).unwrap().to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
                found.insert(name, std::fs::read(&path).unwrap());
            }
        }
    }
    found
}

struct Desk {
    dir: tempfile::TempDir,
    session: Session,
    backup: PathBuf,
}
impl Desk {
    /// A computer with everything, and its settings beside the libraries.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let here = dir.path().join("here");
        fill(&here, &[(1, 1), (1, 2)], &[1, 2], 3, &[(1, "a"), (2, "b")], &[skill(1, "Shots", "Place a card.")]);
        std::fs::write(here.join("config.toml"), format!("[keys]\nopenai = \"{KEY}\"\n")).unwrap();
        std::fs::create_dir(dir.path().join("restored")).unwrap();
        Self { session: session(&here), backup: dir.path().join("all.ncbackup"), dir }
    }
    fn back_up(&mut self, more: Json) -> Result<Json, Error> {
        let mut params = json!({"path": self.backup, "passphrase": WORDS, "overwrite": true});
        params.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        self.session.dispatch("backup.create", &params)
    }
    /// Restores on another computer, whose libraries are in the folder `there`.
    fn restore(&mut self, there: &str, more: Json) -> Result<Json, Error> {
        self.session.swap_resource(Some(LibrariesFolder(self.dir.path().join(there))));
        let mut params = json!({"path": self.backup, "passphrase": WORDS, "folder": self.dir.path().join("restored")});
        params.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        self.session.dispatch("backup.restore", &params)
    }
    fn tree(&self, folder: &str) -> BTreeMap<String, Vec<u8>> {
        let folder = self.dir.path().join(folder);
        if folder.exists() { tree(&folder) } else { BTreeMap::new() }
    }
}

#[test]
fn a_project_and_its_libraries_move_to_another_computer_whole() {
    let mut desk = Desk::new();
    let before = (desk.session.revision(), desk.session.document().clone());
    let written = desk.back_up(json!({})).unwrap();
    assert_eq!(written["libraries"], json!({"techniques": 2, "assets": 2, "elements": 1, "shaders": 1, "skills": 1}));
    assert_eq!((&written["project"], &written["missing_media"], &written["skipped"]), (&json!(true), &json!(0), &json!([])));
    assert_eq!(written["bytes"], json!(std::fs::metadata(&desk.backup).unwrap().len()));
    assert_eq!((desk.session.revision(), desk.session.document()), (before.0, &before.1), "the session goes on as it was");

    let held = desk.session.dispatch("backup.inspect", &json!({"path": desk.backup, "passphrase": WORDS})).unwrap();
    assert_eq!((&held["encrypted"], &held["name"], &held["projects"]), (&json!(true), &json!("Möwen"), &json!(["Möwen"])));
    assert_eq!(held["libraries"], json!(["techniques", "assets", "elements", "shaders", "skills"]));
    let locked = desk.session.dispatch("backup.inspect", &json!({"path": desk.backup})).unwrap();
    assert_eq!(locked, json!({"encrypted": true}), "nothing is told without the passphrase");

    let restored = desk.restore("there", json!({})).unwrap();
    assert_eq!(restored["projects"], json!(["Möwen.ncraft"]));
    assert_eq!((&restored["failed"], &restored["unknown"]), (&json!([]), &json!(0)));
    for (library, added) in [("techniques", 2), ("assets", 2), ("elements", 1), ("shaders", 1), ("skills", 1)] {
        assert_eq!(restored["libraries"][library], json!({"added": added, "kept": 0, "renamed": 0, "missing": 0}), "{library}");
    }
    let project = nodecraft_format::decode(&desk.tree("restored")["Möwen.ncraft"]).unwrap();
    assert_eq!(project.project, before.1);
    assert_eq!(project.assets.len(), 1, "with its media");
    assert_eq!(desk.tree("restored").len(), 1, "nothing is left of the unpacking");
    // The libraries are what they were, except that a skill from a file waits to be turned on.
    let (mut here, mut there) = (desk.tree("here"), desk.tree("there"));
    here.remove("config.toml").unwrap();
    let skills = |bytes: &[u8]| crate::skills::from_bytes(bytes).unwrap().into_values().next().unwrap();
    let (mine, theirs) = (skills(&here.remove("skills/skills.json").unwrap()), skills(&there.remove("skills/skills.json").unwrap()));
    assert!(mine.enabled && !theirs.enabled);
    assert_eq!(Skill { enabled: true, ..theirs }, mine);
    let read = |tree: &mut BTreeMap<String, Vec<u8>>| {
        let indexes = ["assets/library.json", "elements/elements.json"].map(|name| serde_json::from_slice::<Json>(&tree.remove(name).unwrap()).unwrap());
        let techniques = Library::from_bytes(&tree.remove("library/techniques.json").unwrap()).unwrap();
        (indexes, techniques, ShaderLibrary::from_bytes(&tree.remove("shaders/shaders.json").unwrap()).unwrap())
    };
    let ((mine, a, b), (theirs, c, d)) = (read(&mut here), read(&mut there));
    assert_eq!((mine[1].clone(), a, b), (theirs[1].clone(), c, d));
    assert_eq!(theirs[0]["assets"].as_array().unwrap().len(), 2);
    assert_eq!(here, there, "every media file");

    // Again: the project gets a number, and nothing in the libraries changes.
    let there = desk.tree("there");
    let again = desk.restore("there", json!({})).unwrap();
    assert_eq!(again["projects"], json!(["Möwen 2.ncraft"]));
    assert_eq!(again["libraries"]["assets"], json!({"added": 0, "kept": 2, "renamed": 0, "missing": 0}));
    assert_eq!(desk.tree("there"), there);
}

#[test]
fn nothing_of_the_settings_or_the_passphrase_gets_into_a_backup_or_an_answer() {
    let mut desk = Desk::new();
    let written = desk.back_up(json!({"passphrase": null, "unencrypted": true})).unwrap();
    let bytes = std::fs::read(&desk.backup).unwrap();
    let holds = |text: &str| bytes.windows(text.len()).any(|part| part == text.as_bytes());
    assert!(holds("Picture 1") && !holds(KEY) && !holds("config.toml"), "unencrypted, so it would be seen");
    assert!(!written.to_string().contains(KEY));
    desk.back_up(json!({})).unwrap();
    let bytes = std::fs::read(&desk.backup).unwrap();
    assert!(!bytes.windows(9).any(|part| part == b"Picture 1") && !bytes.windows(WORDS.len()).any(|part| part == WORDS.as_bytes()));
    let first = bytes;
    desk.back_up(json!({})).unwrap();
    assert_ne!(first[..40], std::fs::read(&desk.backup).unwrap()[..40], "every backup has its own salt");

    let context = Passphrase(WORDS.into());
    let what = Backup { name: "Sea".into(), project: None, libraries: None, passphrase: Some(context.clone()) };
    let restore = Restore { path: desk.backup.clone(), passphrase: Some(context), folder: None, libraries: None };
    assert!(!format!("{what:?} {restore:?}").contains("horse"));
    let wrong = desk.restore("there", json!({"passphrase": "wrong horse battery"})).unwrap_err();
    assert!(wrong.kind == ErrorKind::Authentication && !wrong.message.contains("horse"), "{wrong:?}");
}

#[test]
fn a_backup_that_cannot_be_read_whole_changes_nothing() {
    let mut desk = Desk::new();
    fill(&desk.dir.path().join("there"), &[(9, 1)], &[8], 8, &[(1, "z")], &[]);
    desk.back_up(json!({})).unwrap();
    let whole = std::fs::read(&desk.backup).unwrap();
    let there = desk.tree("there");
    let check = |desk: &mut Desk, bytes: &[u8], more: Json, what: &str| {
        std::fs::write(&desk.backup, bytes).unwrap();
        let error = desk.restore("there", more).unwrap_err();
        assert!(desk.tree("restored").is_empty() && std::fs::read_dir(desk.dir.path().join("restored")).unwrap().next().is_none(), "{what}");
        assert_eq!(desk.tree("there"), there, "{what}");
        error.kind
    };
    assert_eq!(check(&mut desk, &whole, json!({"passphrase": "not that one"}), "a wrong passphrase"), ErrorKind::Authentication);
    check(&mut desk, &whole, json!({"passphrase": null}), "no passphrase");
    // The last chunk is reached only after everything was unpacked.
    check(&mut desk, &whole[..whole.len() - 1], json!({}), "cut off");
    let mut changed = whole.clone();
    *changed.last_mut().unwrap() ^= 1;
    check(&mut desk, &changed, json!({}), "changed at its end");
    check(&mut desk, b"not a backup", json!({}), "another file");
    assert_eq!(check(&mut desk, &whole, json!({"folder": desk_folder("nowhere")}), "a folder that isn't there"), ErrorKind::NotFound);
    std::fs::remove_file(&desk.backup).unwrap();
    assert_eq!(desk.restore("there", json!({})).unwrap_err().kind, ErrorKind::NotFound);
    assert_eq!(desk.session.dispatch("backup.inspect", &json!({"path": desk.dir.path().join("restored")})).unwrap_err().kind, ErrorKind::InvalidInput);
}
fn desk_folder(name: &str) -> PathBuf {
    std::env::temp_dir().join("nodecraft-backup-tests").join(name)
}

#[test]
fn what_is_here_stays_and_what_clashes_gets_another_name() {
    let mut desk = Desk::new();
    desk.back_up(json!({})).unwrap();
    // Version 2 of the technique is here, picture 1 too, another Hero, another Glow, another skill
    // called Shots.
    fill(&desk.dir.path().join("there"), &[(1, 2), (4, 1)], &[1], 9, &[(1, "a"), (2, "other")], &[skill(2, "shots", "Mine.")]);
    let restored = desk.restore("there", json!({"folder": null})).unwrap();
    assert_eq!((&restored["projects"], &restored["failed"]), (&json!([]), &json!([])), "the project stays in the backup");
    let expected = |added: usize, kept: usize, renamed: usize| json!({"added": added, "kept": kept, "renamed": renamed, "missing": 0});
    let libraries = json!({"techniques": expected(1, 1, 0), "assets": expected(1, 1, 0), "elements": expected(1, 0, 1), "shaders": expected(1, 0, 1), "skills": expected(1, 0, 1)});
    assert_eq!(restored["libraries"], libraries);

    let there = desk.tree("there");
    let elements = Elements::from_bytes(&there["elements/elements.json"]).unwrap();
    assert_eq!(elements.get("Hero").unwrap().images[0], picture(9).0);
    assert_eq!(elements.get("Hero-2").unwrap().images[0], picture(3).0);
    assert_eq!(there[&format!("elements/element-media/{}", picture(3).0.hash)], picture(3).1);
    let shaders = ShaderLibrary::from_bytes(&there["shaders/shaders.json"]).unwrap();
    assert_eq!(shaders.get("Glow").unwrap().latest().unwrap().shader.source, "other", "version 2 on a card here still means the same");
    assert_eq!(shaders.get("Glow 2").unwrap().latest().unwrap().shader.source, "b");
    let skills = crate::skills::from_bytes(&there["skills/skills.json"]).unwrap();
    assert_eq!(skills[&SkillId::from_bytes([1; 16])].name, "Shots (2)");
    assert_eq!(skills[&SkillId::from_bytes([2; 16])].instructions, "Mine.");
    assert_eq!(Library::from_bytes(&there["library/techniques.json"]).unwrap().versions().count(), 3);

    // Restoring again finds them under their new names.
    desk.restore("there", json!({"folder": null})).unwrap();
    assert_eq!(desk.tree("there"), there);
}

/// A skill and a technique version reached the other computer and were then edited on both, or on one:
/// what the backup has is added, or named as not restored, and never counted as there already.
#[test]
fn what_was_edited_since_is_not_taken_for_what_is_here() {
    let mut desk = Desk::new();
    desk.back_up(json!({"project": false})).unwrap();
    desk.restore("there", json!({})).unwrap();
    let edited = Skill { version: 2, ..skill(1, "Shots", "Place two cards.") };
    fill(&desk.dir.path().join("here"), &[(1, 1), (1, 2)], &[1, 2], 3, &[(1, "a"), (2, "b")], &[edited]);
    // Version 2 was published there too, from something else.
    let mut other = technique(1, 2);
    let info = Technique { description: "Published there".into(), ..other.technique_info().unwrap().clone() };
    other = Canvas::technique(other.id(), other.title(), info, other.nodes().values().cloned().collect(), Vec::new()).unwrap();
    let techniques = FileLibrary::new(desk.dir.path().join("there/library"));
    techniques.save(&serde_json::to_vec(&json!({"version": 1, "techniques": [technique(1, 1), other]})).unwrap()).unwrap();

    desk.session.swap_resource(Some(LibrariesFolder(desk.dir.path().join("here"))));
    desk.back_up(json!({"project": false})).unwrap();
    let restored = desk.restore("there", json!({})).unwrap();
    assert_eq!(restored["libraries"]["skills"], json!({"added": 1, "kept": 0, "renamed": 1, "missing": 0}));
    assert_eq!(restored["libraries"]["techniques"], json!({"added": 0, "kept": 1, "renamed": 0, "missing": 0, "different": ["Say (version 2)"]}));
    let there = desk.tree("there");
    let skills = crate::skills::from_bytes(&there["skills/skills.json"]).unwrap();
    assert_eq!(skills[&SkillId::from_bytes([1; 16])].instructions, "Place a card.", "the one here stays");
    let added = skills.values().find(|skill| skill.name == "Shots (2)").unwrap();
    assert_eq!((added.instructions.as_str(), added.enabled), ("Place two cards.", false));
    let library = Library::from_bytes(&there["library/techniques.json"]).unwrap();
    assert_eq!(library.get(TechniqueId::from_bytes([1; 16]), 2).unwrap().technique_info().unwrap().description, "Published there");

    // Restoring again finds it under its new name.
    let again = desk.restore("there", json!({})).unwrap();
    assert_eq!(again["libraries"]["skills"], json!({"added": 0, "kept": 1, "renamed": 0, "missing": 0}));
    assert_eq!(desk.tree("there"), there);
}

#[test]
fn a_shader_with_more_versions_there_gets_the_missing_ones() {
    let mut desk = Desk::new();
    desk.back_up(json!({"project": false})).unwrap();
    fill(&desk.dir.path().join("there"), &[], &[], 3, &[(2, "b"), (5, "e")], &[]);
    let restored = desk.restore("there", json!({})).unwrap();
    assert_eq!(restored["libraries"]["shaders"], json!({"added": 1, "kept": 0, "renamed": 0, "missing": 0}));
    let shaders = ShaderLibrary::from_bytes(&desk.tree("there")["shaders/shaders.json"]).unwrap();
    let glow = shaders.get("Glow").unwrap();
    assert_eq!(glow.versions.iter().map(|kept| kept.version).collect::<Vec<_>>(), [1, 2, 5]);
    assert_eq!(glow.next, 6);
}

#[test]
fn a_library_that_is_damaged_or_lost_a_file_does_not_stop_the_rest() {
    let mut desk = Desk::new();
    let here = desk.dir.path().join("here");
    std::fs::write(here.join("library/techniques.json"), b"{").unwrap();
    std::fs::write(here.join("assets/media").join(picture(2).0.hash.to_string()), b"damaged").unwrap();
    std::fs::remove_file(here.join("elements/element-media").join(picture(3).0.hash.to_string())).unwrap();
    let written = desk.back_up(json!({})).unwrap();
    assert_eq!((written["skipped"][0]["library"].as_str(), &written["missing_media"]), (Some("techniques"), &json!(2)));
    // A library that can't be read there is left alone too, and says why.
    let there = desk.dir.path().join("there");
    std::fs::create_dir_all(there.join("shaders")).unwrap();
    std::fs::write(there.join("shaders/shaders.json"), b"{").unwrap();
    let restored = desk.restore("there", json!({})).unwrap();
    assert_eq!(restored["libraries"]["assets"], json!({"added": 1, "kept": 0, "renamed": 0, "missing": 1}));
    assert_eq!(restored["libraries"]["elements"], json!({"added": 0, "kept": 0, "renamed": 0, "missing": 1}));
    assert_eq!(restored["failed"][0]["library"], json!("shaders"));
    assert_eq!(std::fs::read(there.join("shaders/shaders.json")).unwrap(), b"{");
    assert_eq!(restored["projects"], json!(["Möwen.ncraft"]));
}

#[test]
fn a_crafted_backup_puts_nothing_anywhere_else() {
    let dir = tempfile::tempdir().unwrap();
    let (picture, bytes) = picture(1);
    let list = |files: &[(String, Vec<u8>)]| {
        let entries =
            files.iter().map(|(path, bytes)| BackupEntry { path: path.clone(), size: bytes.len() as u64, blake3: blake3::hash(bytes).to_hex().to_string() });
        BackupManifest { label: "../../CON".into(), created_ms: 0, entries: entries.collect() }
    };
    let index = json!({"version": 1, "assets": [{"asset": picture, "name": "Swapped", "bytes": bytes.len()}]});
    let files = [
        ("projects/deep/evil.ncraft".to_owned(), b"x".to_vec()),
        ("projects/aux2.ncraft".to_owned(), b"not a project".to_vec()),
        ("config.toml".to_owned(), b"[providers]".to_vec()),
        ("plugins/evil/run.sh".to_owned(), b"x".to_vec()),
        ("assets/library.json".to_owned(), serde_json::to_vec(&index).unwrap()),
        // Other bytes under the picture's name.
        (format!("assets/media/{}", picture.hash), b"swapped".to_vec()),
    ];
    let path = dir.path().join("crafted.ncbackup");
    let mut writer = BackupWriter::create(Vec::new(), Protection::Unencrypted, &list(&files)).unwrap();
    for (_, bytes) in &files {
        writer.write_entry(&mut bytes.as_slice()).unwrap();
    }
    std::fs::write(&path, writer.finish().unwrap()).unwrap();
    let (folder, libraries) = (dir.path().join("folder"), dir.path().join("libraries"));
    std::fs::create_dir(&folder).unwrap();
    let mut session = session(&libraries);
    let restored = session.dispatch("backup.restore", &json!({"path": path, "folder": folder})).unwrap();
    assert_eq!(restored["unknown"], json!(4));
    assert_eq!(restored["libraries"]["assets"], json!({"added": 0, "kept": 0, "renamed": 0, "missing": 1}));
    assert_eq!(restored["projects"], json!(["aux2.ncraft"]), "the label can't be a file's name on Windows");
    assert_eq!(tree(&folder).into_keys().collect::<Vec<_>>(), ["aux2.ncraft"]);
    assert!(tree(&libraries).is_empty());
    let expected = session.dispatch("backup.restore", &json!({"path": path, "folder": folder, "passphrase": WORDS})).unwrap_err();
    assert_eq!(expected.kind, ErrorKind::Authentication, "someone expecting an encrypted backup is told");
}

/// One project is in the folder when the next can't be: it goes again, or trying once more would make
/// a second one.
#[test]
fn projects_already_placed_go_again_when_a_later_one_cannot_be() {
    let dir = tempfile::tempdir().unwrap();
    let files = [("projects/One.ncraft", b"one".as_slice()), ("projects/Two.ncraft", b"two")];
    let entries = files.iter().map(|(path, bytes)| BackupEntry { path: (*path).into(), size: 3, blake3: blake3::hash(bytes).to_hex().to_string() });
    let manifest = BackupManifest { label: "Both".into(), created_ms: 0, entries: entries.collect() };
    let mut writer = BackupWriter::create(Vec::new(), Protection::Unencrypted, &manifest).unwrap();
    for (_, mut bytes) in files {
        writer.write_entry(&mut bytes).unwrap();
    }
    let path = dir.path().join("both.ncbackup");
    std::fs::write(&path, writer.finish().unwrap()).unwrap();
    let folder = dir.path().join("folder");
    std::fs::create_dir(&folder).unwrap();
    // Every name the second could have is taken.
    std::fs::write(folder.join("Two.ncraft"), b"").unwrap();
    for n in 2..=1000 {
        std::fs::write(folder.join(format!("Two {n}.ncraft")), b"").unwrap();
    }
    let mut session = session(&dir.path().join("libraries"));
    let error = session.dispatch("backup.restore", &json!({"path": path, "folder": folder})).unwrap_err();
    assert!(error.message.contains("too many projects") && error.message.ends_with("nothing was restored"), "{}", error.message);
    assert!(!folder.join("One.ncraft").exists());
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1000);
}

#[test]
fn a_backup_needs_a_passphrase_or_the_word_that_it_goes_without() {
    let mut desk = Desk::new();
    let refused = |desk: &mut Desk, more: Json| {
        let error = desk.back_up(more).unwrap_err();
        assert!(!desk.backup.exists());
        error.kind
    };
    for more in [
        json!({"passphrase": null}),
        json!({"passphrase": ""}),
        json!({"passphrase": "seven77"}),
        json!({"unencrypted": true}),
        json!({"project": false, "libraries": false}),
        json!({"passphrase": "x".repeat(MAX_PASSPHRASE_BYTES + 1)}),
    ] {
        assert_eq!(refused(&mut desk, more), ErrorKind::InvalidInput);
    }
    desk.session.swap_resource::<LibrariesFolder>(None);
    assert_eq!(refused(&mut desk, json!({})), ErrorKind::Unsupported, "no libraries on disk");
    desk.back_up(json!({"libraries": false})).unwrap();
    // Without a libraries folder of its own yet, there is nothing to take from it.
    desk.session.swap_resource(Some(LibrariesFolder(desk.dir.path().join("none"))));
    assert_eq!(desk.back_up(json!({"project": false})).unwrap_err().kind, ErrorKind::NotFound);
}

#[test]
fn whoever_may_only_look_cannot_take_the_project_away() {
    let mut desk = Desk::new();
    desk.session.set_access(crate::access::Access::new(nodecraft_sync::Role::View, None).unwrap());
    assert!(desk.back_up(json!({})).is_err() && !desk.backup.exists());
    desk.back_up(json!({"project": false})).unwrap();
}

#[test]
fn both_run_in_the_background_and_a_cancelled_restore_leaves_nothing() {
    #[derive(Default)]
    struct Held(std::sync::Mutex<Option<crate::save_runner::SaveJob>>);
    impl crate::save_runner::SaveRunner for Held {
        fn spawn(&self, job: crate::save_runner::SaveJob) -> Result<(), crate::save_runner::SaveJob> {
            *self.0.lock().unwrap() = Some(job);
            Ok(())
        }
    }
    let runner = std::sync::Arc::new(Held::default());
    let run = || runner.0.lock().unwrap().take().unwrap().run();
    let mut desk = Desk::new();
    desk.session.set_export_runner(runner.clone());
    desk.back_up(json!({"background": true})).unwrap();
    assert!(!desk.backup.exists());
    run();
    let status = serde_json::to_value(desk.session.export_status().unwrap()).unwrap();
    assert_eq!((&status["result"]["state"], &status["result"]["libraries"]["assets"]), (&json!("exported"), &json!(2)));
    assert_eq!(status["archive"]["completed_media"], status["archive"]["total_media"]);

    let pending = desk.restore("there", json!({"background": true})).unwrap();
    desk.session.dispatch("export.cancel", &json!({"id": pending["pending"]})).unwrap();
    run();
    assert_eq!(serde_json::to_value(desk.session.export_status().unwrap()).unwrap()["result"]["state"], json!("cancelled"));
    assert!(desk.tree("there").is_empty() && std::fs::read_dir(desk.dir.path().join("restored")).unwrap().next().is_none());

    desk.restore("there", json!({"background": true})).unwrap();
    run();
    let status = serde_json::to_value(desk.session.export_status().unwrap()).unwrap();
    assert_eq!(status["result"]["projects"], json!(["Möwen.ncraft"]));
    assert!(!status.to_string().contains(&*desk.dir.path().to_string_lossy()), "a status names no folder");
}

#[test]
fn the_libraries_of_an_open_window_show_what_was_restored() {
    let mut desk = Desk::new();
    desk.back_up(json!({"project": false})).unwrap();
    let there = desk.dir.path().join("there");
    crate::library::install(&mut desk.session, Box::new(FileLibrary::new(there.join("library")))).unwrap();
    crate::shader_library::install(&mut desk.session, Box::new(file_store(there.join("shaders")))).unwrap();
    crate::element_library::install(&mut desk.session, std::rc::Rc::new(FileElements::new(there.join("elements"))));
    crate::asset_library::install(&mut desk.session, std::rc::Rc::new(FileAssetLibrary::new(there.join("assets"))));
    desk.restore("there", json!({})).unwrap();
    assert!(desk.session.resource::<crate::library::Shelf>().unwrap().with(|library| Ok(library.versions().count())).unwrap() == 2);
    assert!(desk.session.resource::<crate::shader_library::ShaderShelf>().unwrap().with(|library| Ok(library.get("Glow").is_some())).unwrap());
    assert!(desk.session.resource::<crate::element_library::ElementShelf>().unwrap().with(|elements| Ok(elements.get("Hero").is_some())).unwrap());
    assert_eq!(desk.session.resource::<crate::asset_library::AssetShelf>().unwrap().with(|index| Ok(index.entries().len())).unwrap(), 2);
}

#[test]
fn a_backup_is_named_like_a_file_can_be() {
    for (name, file) in [
        ("Sea / storm: 2", "Sea storm 2 backup.ncbackup"),
        ("Möwen", "Möwen backup.ncbackup"),
        ("..", "NodeCraft backup.ncbackup"),
        ("con", "NodeCraft backup.ncbackup"),
        ("", "NodeCraft backup.ncbackup"),
    ] {
        assert_eq!(files::suggested_name(name), file);
    }
    // A disk takes names of up to 255 bytes, and these letters have four each.
    let long = files::suggested_name(&"\u{20000}".repeat(500));
    assert!(long.len() <= 255 && long.starts_with('\u{20000}'), "{}", long.len());
}
