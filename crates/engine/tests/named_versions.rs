//! Named versions through the commands people and agents use (rec-14): keep, list, compare,
//! restore as one undoable edit that keeps the present first, open as a copy, rename, delete.
use crate::common::{canvas, node, node_id, project};
use nodecraft_engine::{
    Session,
    access::Access,
    impact::Impact,
    save_runner::{SaveJob, SaveRunner},
};
use nodecraft_format::{AssetStore, MemoryStorage, NativeStorage, ProjectStorage, Snapshot};
use nodecraft_sync::Role;
use nodecraft_types::{ErrorKind, VersionId};
use serde_json::{Value as Json, json};
use std::sync::{Arc, Mutex};

const FIRST: VersionId = VersionId::from_bytes([0x51; 16]);

fn vid(n: u8) -> VersionId {
    VersionId::from_bytes([n; 16])
}
fn session() -> Session {
    let snapshot = Snapshot { project: project(), assets: AssetStore::default(), epoch: 0 };
    Session::with_storage(snapshot, Box::new(MemoryStorage::default())).unwrap()
}
fn moved(session: &mut Session, x: i32) {
    session.dispatch("node.move", &json!({"canvas":canvas(),"id":node_id(1),"pos":{"x":x,"y":0}})).unwrap();
}
fn save(session: &mut Session, id: VersionId, name: &str, at: u64) -> Json {
    session.dispatch("version.save", &json!({"id":id,"name":name,"at_ms":at})).unwrap()
}
fn names(session: &mut Session) -> Vec<String> {
    let list = session.dispatch("version.list", &json!({})).unwrap();
    list["versions"].as_array().unwrap().iter().map(|version| version["name"].as_str().unwrap().to_owned()).collect()
}
fn words(session: &Session, id: &str, params: &Json) -> Vec<String> {
    match session.impact(id, params).unwrap() {
        Impact::Edit(effects) => effects.lines.into_iter().map(|line| line.text).collect(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_version_is_kept_and_listed_newest_first() {
    let mut session = session();
    let kept = save(&mut session, FIRST, "  First cut  ", 10);
    assert_eq!((&kept["name"], &kept["canvases"], &kept["cards"], &kept["created_ms"]), (&json!("First cut"), &json!(1), &json!(2), &json!(10)));
    moved(&mut session, 40);
    save(&mut session, vid(2), "Second cut", 20);
    assert_eq!(names(&mut session), ["Second cut", "First cut"]);
    assert!(session.file_status().dirty, "a version is saved with the project");

    for (params, kind) in [
        (json!({"id":FIRST,"name":"Again"}), ErrorKind::Conflict),
        (json!({"id":vid(3),"name":"  "}), ErrorKind::InvalidInput),
        (json!({"id":vid(3),"name":"x".repeat(200)}), ErrorKind::InvalidInput),
    ] {
        assert_eq!(session.enabled("version.save", &params).unwrap_err().kind, kind, "{params}");
        assert_eq!(session.dispatch("version.save", &params).unwrap_err().kind, kind, "{params}");
    }
    session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(names(&mut session), ["First cut"]);
    session.dispatch("edit.redo", &json!({})).unwrap();
    assert_eq!(names(&mut session), ["Second cut", "First cut"]);
}

#[test]
fn restoring_keeps_the_present_first_and_is_one_undo_step() {
    let mut session = session();
    save(&mut session, FIRST, "First cut", 10);
    let same = session.dispatch("version.restore", &json!({"id":FIRST})).unwrap_err();
    assert!(same.message.contains("already"), "{}", same.message);

    session.dispatch("node.add", &json!({"canvas":canvas(),"node":node(5)})).unwrap();
    session.dispatch("node.remove", &json!({"canvas":canvas(),"id":node_id(2)})).unwrap();
    moved(&mut session, 90);
    let changed = session.document().clone();
    let said = words(&session, "version.restore", &json!({"id":FIRST,"at_ms":20}));
    assert!(said.iter().any(|line| line.contains("Before restoring")), "{said:?}");
    assert_eq!(session.document(), &changed, "asking what it would do changes nothing");

    let done = session.dispatch("version.restore", &json!({"id":FIRST,"at_ms":20})).unwrap();
    assert_eq!(session.document().canvases(), project().canvases());
    assert_eq!(names(&mut session), ["Before restoring “First cut”", "First cut"]);
    session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(session.document(), &changed);
    session.dispatch("edit.redo", &json!({})).unwrap();

    // The state it replaced comes back the same way; nothing is kept twice.
    let kept: VersionId = serde_json::from_value(done["kept"].clone()).unwrap();
    let back = session.dispatch("version.restore", &json!({"id":kept,"at_ms":30})).unwrap();
    assert_eq!(back["kept"], Json::Null, "First cut already holds what was here");
    assert_eq!(session.document().canvases(), changed.canvases());
    assert_eq!(session.document().versions().len(), 2);

    moved(&mut session, 7);
    let done = session.dispatch("version.restore", &json!({"id":FIRST,"keep_current":false})).unwrap();
    assert_eq!((done["kept"].clone(), session.document().versions().len()), (Json::Null, 2));
}

#[test]
fn comparing_says_which_cards_were_added_removed_and_changed() {
    let mut session = session();
    save(&mut session, FIRST, "First cut", 10);
    let since = session.dispatch("version.compare", &json!({"id":FIRST})).unwrap();
    assert_eq!(since["same"], json!(true), "{since}");
    session.dispatch("node.add", &json!({"canvas":canvas(),"node":node(5)})).unwrap();
    session.dispatch("node.remove", &json!({"canvas":canvas(),"id":node_id(2)})).unwrap();
    moved(&mut session, 90);
    let since = session.dispatch("version.compare", &json!({"id":FIRST})).unwrap();
    let count = |what: &str| since[what]["count"].as_u64().unwrap();
    assert_eq!((count("added"), count("removed"), count("changed"), count("moved")), (1, 1, 0, 1), "{since}");
    assert!(since["lines"].as_array().unwrap().iter().any(|line| line.as_str().unwrap().starts_with("1 card added")), "{since}");
    // Between two versions, whatever the project is now.
    save(&mut session, vid(2), "Second cut", 20);
    moved(&mut session, 0);
    let between = session.dispatch("version.compare", &json!({"id":FIRST,"with":vid(2)})).unwrap();
    assert_eq!(between["lines"], since["lines"]);
}

/// How tall cards may be belongs to a canvas, so a version brings it back, and says so before.
#[test]
fn a_version_keeps_how_tall_its_cards_may_be() {
    use nodecraft_graph::CardLayout;
    let mut session = session();
    let layout = |session: &Session| session.document().canvases()[&canvas()].card_layout();
    assert_eq!(layout(&session), CardLayout::Compact, "a canvas from before stays as it was");
    save(&mut session, FIRST, "First cut", 10);
    session.dispatch("canvas.set_card_layout", &json!({"canvas":canvas(),"layout":"roomy"})).unwrap();
    let since = session.dispatch("version.compare", &json!({"id":FIRST})).unwrap();
    assert_eq!(since["same"], json!(false), "{since}");
    save(&mut session, vid(2), "Second cut", 20);
    for (version, expected) in [(FIRST, CardLayout::Compact), (vid(2), CardLayout::Roomy)] {
        session.dispatch("version.restore", &json!({"id":version,"keep_current":false})).unwrap();
        assert_eq!(layout(&session), expected);
    }
    session.dispatch("version.open", &json!({"id":FIRST,"discard_dirty":true})).unwrap();
    assert_eq!(layout(&session), CardLayout::Compact, "opened as a copy too");
}

/// Cards are called what the canvas calls them, not all "Text".
#[test]
fn comparing_names_cards_as_their_titles_do() {
    let mut session = session();
    save(&mut session, FIRST, "First cut", 10);
    let add = |session: &mut Session, id: u8, title: &str, text: &str| {
        let at = json!({"canvas":canvas(),"id":node_id(id),"kind":"source.text","pos":{"x":0,"y":f64::from(id) * 300.0}});
        session.dispatch("node.create", &at).unwrap();
        session.dispatch("node.param_set", &json!({"canvas":canvas(),"id":node_id(id),"name":"text","value":{"type":"text","value":text}})).unwrap();
        if !title.is_empty() {
            session.dispatch("node.title", &json!({"canvas":canvas(),"id":node_id(id),"title":title})).unwrap();
        }
    };
    add(&mut session, 21, "", "\n  A noisy harbour at noon.\nMore of it");
    add(&mut session, 22, "", "");
    add(&mut session, 23, "Ending", "The boats leave");
    add(&mut session, 24, "", "");
    let since = session.dispatch("version.compare", &json!({"id":FIRST})).unwrap();
    assert_eq!(since["lines"], json!(["4 cards added: “A noisy harbour at noon.”, Text (2), “Ending”"]));

    // Long ones are cut, with no space left before the dots.
    let second = VersionId::from_bytes([0x52; 16]);
    save(&mut session, second, "Second cut", 20);
    add(&mut session, 25, "", "The harbour before sunrise, mist on the water");
    let since = session.dispatch("version.compare", &json!({"id":second})).unwrap();
    assert_eq!(since["lines"], json!(["1 card added: “The harbour before sunrise, mist on the…”"]));

    // What isn't named is counted in cards, not in names.
    let third = VersionId::from_bytes([0x53; 16]);
    save(&mut session, third, "Third cut", 30);
    for n in 0..8 {
        add(&mut session, 40 + n, &format!("Shot {n}"), "");
    }
    for n in 0..12 {
        add(&mut session, 60 + n, "", "");
    }
    let since = session.dispatch("version.compare", &json!({"id":third})).unwrap();
    let line = since["lines"][0].as_str().unwrap();
    assert!(line.starts_with("20 cards added: “Shot 0”, ") && line.ends_with("“Shot 7” and 12 more"), "{line}");
}

#[test]
fn a_version_opens_as_an_untitled_copy_and_leaves_the_file_alone() {
    let mut session = session();
    save(&mut session, FIRST, "First cut", 10);
    moved(&mut session, 90);
    let changed = session.document().clone();
    let unsaved = session.dispatch("version.open", &json!({"id":FIRST})).unwrap_err();
    assert_eq!(unsaved.kind, ErrorKind::Conflict);
    assert_eq!(session.document(), &changed);
    let place = "work";
    session.dispatch("file.save_as", &json!({"location":place})).unwrap();
    let opened = session.dispatch("version.open", &json!({"id":FIRST})).unwrap();
    assert_eq!(opened["opened"], json!(true));
    assert_eq!(session.document(), &project(), "the copy keeps no versions");
    let file = session.file_status();
    assert!(file.dirty && file.location.is_none(), "{file:?}");
    assert!(session.dispatch("edit.undo", &json!({})).is_err());
    // The file still has what was saved, its version included.
    session.dispatch("file.open", &json!({"location":place,"discard_dirty":true})).unwrap();
    assert_eq!(session.document(), &changed);
}

#[derive(Default)]
struct Gate(Mutex<Vec<SaveJob>>);
impl SaveRunner for Gate {
    fn spawn(&self, job: SaveJob) -> Result<(), SaveJob> {
        self.0.lock().unwrap().push(job);
        Ok(())
    }
}

#[test]
fn opening_in_the_background_replaces_the_project_only_when_it_is_done() {
    let gate = Arc::new(Gate::default());
    let snapshot = Snapshot { project: project(), assets: AssetStore::default(), epoch: 0 };
    let mut session = Session::with_sendable_storage(snapshot, Box::new(MemoryStorage::default())).unwrap();
    session.set_save_runner(gate.clone());
    save(&mut session, FIRST, "First cut", 10);
    moved(&mut session, 90);
    let changed = session.document().clone();
    for cancel in [true, false] {
        let opening = session.dispatch("version.open", &json!({"id":FIRST,"discard_dirty":true,"background":true})).unwrap();
        assert_eq!(opening, json!({"opened":false,"opening":true}));
        assert_eq!(session.document(), &changed);
        assert_eq!(session.dispatch("version.delete", &json!({"id":FIRST})).unwrap_err().kind, ErrorKind::Busy);
        // Reading goes on meanwhile.
        assert_eq!(session.dispatch("version.compare", &json!({"id":FIRST})).unwrap()["moved"]["count"], json!(1));
        if cancel {
            session.dispatch("file.cancel", &json!({})).unwrap();
        }
        let jobs = std::mem::take(&mut *gate.0.lock().unwrap());
        jobs.into_iter().for_each(SaveJob::run);
        let done = session.poll_file().unwrap();
        if cancel {
            assert!(done.unwrap_err().message.starts_with("opening was cancelled"));
            assert_eq!(session.document(), &changed);
        } else {
            assert_eq!(done.unwrap()["opened"], json!(true));
            assert_eq!(session.document(), &project());
        }
    }
}

#[test]
fn versions_are_renamed_deleted_and_limited() {
    let mut session = session();
    save(&mut session, FIRST, "First cut", 10);
    session.dispatch("version.rename", &json!({"id":FIRST,"name":"Client draft","note":"Sent on Monday"})).unwrap();
    session.dispatch("version.rename", &json!({"id":FIRST,"name":"Client draft 1"})).unwrap();
    let list = session.dispatch("version.list", &Json::Null).unwrap();
    assert_eq!((&list["versions"][0]["name"], &list["versions"][0]["note"]), (&json!("Client draft 1"), &json!("Sent on Monday")));
    let state = session.document().versions()[&FIRST].state;
    session.dispatch("version.delete", &json!({"id":FIRST})).unwrap();
    assert!(names(&mut session).is_empty());
    session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(names(&mut session), ["Client draft 1"]);
    assert!(session.assets().contains(&state));

    for n in 2..=64 {
        save(&mut session, vid(n), &format!("Version {n}"), u64::from(n));
    }
    moved(&mut session, 5);
    let full = session.dispatch("version.save", &json!({"id":vid(65),"name":"One more"})).unwrap_err();
    assert!(full.message.contains("64 versions"), "{}", full.message);
    let full = session.dispatch("version.restore", &json!({"id":FIRST})).unwrap_err();
    assert!(full.message.contains("delete one"), "{}", full.message);
    session.dispatch("version.restore", &json!({"id":FIRST,"keep_current":false})).unwrap();
}

#[test]
fn someone_who_may_not_edit_may_look_but_not_change_or_copy() {
    let mut session = session();
    save(&mut session, FIRST, "First cut", 10);
    moved(&mut session, 5);
    session.set_access(Access::new(Role::Comment, Some("Ana".into())).unwrap());
    for (id, params) in [
        ("version.save", json!({"id":vid(2),"name":"Mine"})),
        ("version.restore", json!({"id":FIRST})),
        ("version.rename", json!({"id":FIRST,"name":"Mine"})),
        ("version.delete", json!({"id":FIRST})),
    ] {
        assert!(session.enabled(id, &params).is_err(), "{id}");
        assert!(session.dispatch(id, &params).is_err(), "{id}");
    }
    assert_eq!(names(&mut session), ["First cut"]);
    session.dispatch("version.compare", &json!({"id":FIRST})).unwrap();
}

/// On disk, as the app keeps it: the version's media survive the card that used them being
/// deleted, the file being saved, and unused media being removed.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_version_keeps_its_media_through_saves_and_clean_ups() {
    use nodecraft_graph::{Change, Node};
    use nodecraft_types::{AssetRef, Blake3, MediaMeta, Value};
    let root = tempfile::tempdir().unwrap();
    let storage = NativeStorage::new(root.path().join("one.journal")).unwrap();
    let mut assets = AssetStore::with_context(storage.asset_context().unwrap());
    let hash: Blake3 = assets.insert(b"\x89PNG\r\n\x1a\n a picture").unwrap();
    let mut project = project();
    let mut card = Node::new(node_id(7), "test.text");
    card.params.insert("image".into(), Value::Media(AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta::default() }));
    Change::AddNode { canvas: canvas(), node: card }.apply(&mut project).unwrap();
    let mut session = Session::with_storage(Snapshot { project: project.clone(), assets, epoch: 0 }, Box::new(storage)).unwrap();
    save(&mut session, FIRST, "With the picture", 10);
    session.dispatch("node.remove", &json!({"canvas":canvas(),"id":node_id(7)})).unwrap();
    let place = root.path().join("work.ncraft").to_string_lossy().into_owned();
    session.dispatch("file.save_as", &json!({"location":place})).unwrap();
    let none = session.dispatch("project.remove_unused_media", &json!({"confirm":true})).unwrap_err();
    assert!(none.message.contains("no unused media"), "{}", none.message);
    drop(session);

    let storage = NativeStorage::new(root.path().join("two.journal")).unwrap();
    let empty = Snapshot { project: crate::common::project(), assets: AssetStore::with_context(storage.asset_context().unwrap()), epoch: 0 };
    let mut session = Session::with_storage(empty, Box::new(storage)).unwrap();
    session.dispatch("file.open", &json!({"location":place,"discard_dirty":true})).unwrap();
    assert!(session.assets().contains(&hash));
    session.dispatch("version.restore", &json!({"id":FIRST})).unwrap();
    assert_eq!(session.document().canvases(), project.canvases());
    // Deleted, and past undo, neither the version nor its picture stays in the file.
    session.dispatch("edit.undo", &json!({})).unwrap();
    session.dispatch("version.delete", &json!({"id":FIRST})).unwrap();
    session.dispatch("file.save", &json!({})).unwrap();
    session.dispatch("project.remove_unused_media", &json!({"confirm":true})).unwrap();
    assert!(!session.assets().contains(&hash));
}

/// An opened copy may be the only place its state is in, so nothing may take it for a project nobody
/// has touched, and its journal says that it holds unsaved work from the first moment.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_opened_copy_is_unsaved_work_until_it_is_saved() {
    let root = tempfile::tempdir().unwrap();
    // What a crash would leave after `next` was done to the opened copy.
    let left = |name: &str, next: &dyn Fn(&mut Session)| {
        let journal = root.path().join(name);
        let snapshot = Snapshot { project: project(), assets: AssetStore::default(), epoch: 0 };
        let mut session = Session::with_storage(snapshot, Box::new(NativeStorage::new(journal.clone()).unwrap())).unwrap();
        save(&mut session, FIRST, "First cut", 10);
        moved(&mut session, 90);
        session.dispatch("version.open", &json!({"id":FIRST,"discard_dirty":true})).unwrap();
        next(&mut session);
        drop(session);
        let recovered = NativeStorage::new(journal).unwrap().recover().unwrap();
        (recovered.applied, recovered.changes, recovered.snapshot.project)
    };
    let opened = left("opened", &|session| {
        assert!(!session.untouched());
        let shared = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([8; 16]), "Shared").unwrap();
        assert_eq!(session.adopt_joined(shared).unwrap_err().kind, ErrorKind::Conflict, "joining would lose it");
    });
    assert_eq!(opened, (1, 1, project()));
    let (applied, changes, _) = left("edited", &|session| moved(session, 5));
    assert_eq!((applied, changes), (2, 2));
    let file = root.path().join("work.ncraft");
    let (applied, ..) = left("saved", &|session| drop(session.dispatch("file.save_as", &json!({"location": file})).unwrap()));
    assert_eq!(applied, 0, "nothing to offer");
}

/// Techniques published since a version was kept go when it is restored, with the cards that use
/// them, and come back whole with the project that was here before: keys, origins and all.
#[test]
fn published_techniques_go_and_come_back_with_the_version_that_holds_them() {
    use nodecraft_graph::{Canvas, Change, Project};
    use nodecraft_types::{CanvasId, ProjectId, TechniqueId};
    let mut project = Project::new(ProjectId::from_bytes([0; 16]), "Cards").unwrap();
    Change::AddCanvas { canvas: Canvas::new(canvas(), "Canvas") }.apply(&mut project).unwrap();
    let mut session = Session::with_storage(Snapshot { project, assets: AssetStore::default(), epoch: 0 }, Box::new(MemoryStorage::default())).unwrap();
    nodecraft_engine::library::install(&mut session, Box::new(nodecraft_engine::library::MemoryLibrary::default())).unwrap();
    for (id, kind, name, value) in [(1, "source.text", "text", "Lisbon"), (2, "text.template", "template", "Greetings from {{1}}")] {
        session.dispatch("node.create", &json!({"canvas":canvas(),"id":node_id(id),"kind":kind,"pos":{"x":f64::from(id) * 300.0,"y":0}})).unwrap();
        session.dispatch("node.param_set", &json!({"canvas":canvas(),"id":node_id(id),"name":name,"value":{"type":"text","value":value}})).unwrap();
    }
    let wire =
        json!({"id":nodecraft_types::EdgeId::from_bytes([3; 16]),"from":{"node":node_id(1),"port":"out"},"to":{"node":node_id(2),"port":"values"},"order":0});
    session.dispatch("edge.connect", &json!({"canvas":canvas(),"edge":wire})).unwrap();
    let (card, used, by_hand) = (TechniqueId::from_bytes([0x7e; 16]), node_id(9), node_id(8));
    let (first, second, other) = (CanvasId::from_bytes([0x71; 16]), CanvasId::from_bytes([0x72; 16]), CanvasId::from_bytes([0x73; 16]));
    let publish = |session: &mut Session, published: CanvasId, input: &str, key: Json| {
        let mut fields = json!({"canvas":canvas(),"published":published,"seed":published,"technique":card,"name":"Greeting",
            "inputs":[{"node":node_id(1),"name":input}],"outputs":[{"node":node_id(2),"name":"Text"}]});
        if key.is_string() {
            fields["inputs"][0]["key"] = key;
        }
        session.dispatch("technique.publish", &fields).unwrap()["version"].clone()
    };
    assert_eq!(publish(&mut session, first, "Place", Json::Null), json!(1));
    session.dispatch("technique.place", &json!({"canvas":canvas(),"version":first,"id":used,"pos":{"x":900,"y":0}})).unwrap();
    session.dispatch("node.create", &json!({"canvas":canvas(),"id":by_hand,"kind":"source.text","pos":{"x":600,"y":300}})).unwrap();
    let wire = json!({"id":nodecraft_types::EdgeId::from_bytes([4; 16]),"from":{"node":by_hand,"port":"out"},"to":{"node":used,"port":"place"},"order":0});
    session.dispatch("edge.connect", &json!({"canvas":canvas(),"edge":wire})).unwrap();
    save(&mut session, FIRST, "First cut", 10);

    assert_eq!(publish(&mut session, second, "Town", json!("place")), json!(2));
    session.dispatch("technique.upgrade_all", &json!({"version":second})).unwrap();
    session.dispatch("library.add", &json!({"canvas":second})).unwrap();
    let changed = session.document().clone();
    let pinned = |session: &Session| nodecraft_nodes::technique::interface(&session.document().canvases()[&canvas()].nodes()[&used]).unwrap().version;

    let done = session.dispatch("version.restore", &json!({"id":FIRST,"at_ms":20})).unwrap();
    assert!(session.document().canvases().contains_key(&first) && !session.document().canvases().contains_key(&second));
    assert_eq!(pinned(&session), 1);
    // The next version still starts from the cards the last one was made from, and counts its use.
    let next = session.dispatch("technique.draft", &json!({"canvas":canvas(),"technique":card})).unwrap();
    assert_eq!((&next["version"], &next["missing"], &next["draft"]["inputs"][0]["node"]), (&json!(1), &json!([]), &json!(node_id(1))), "{next}");
    let said = session.dispatch("technique.check", &next["draft"]).unwrap();
    assert_eq!((&said["ok"], &said["version"], &said["changes"], said["uses"].as_array().unwrap().len()), (&json!(true), &json!(2), &json!([]), 1), "{said}");
    assert_eq!(
        session.enabled("technique.place", &json!({"canvas":canvas(),"version":second,"id":node_id(7),"pos":{"x":0,"y":0}})).unwrap_err().kind,
        ErrorKind::NotFound
    );

    // The number is free in this project again. The library kept the other version 2, and says so.
    assert_eq!(publish(&mut session, other, "City", json!("place")), json!(2));
    let refused = session.dispatch("library.add", &json!({"canvas":other})).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Conflict);
    assert!(refused.message.contains("another version 2 of “Greeting”"), "{}", refused.message);
    session.dispatch("technique.upgrade_all", &json!({"version":other})).unwrap();

    // What was here before comes back as it was, renamed input and all.
    session.dispatch("version.restore", &json!({"id":done["kept"],"at_ms":30})).unwrap();
    assert_eq!(session.document().canvases(), changed.canvases());
    assert_eq!(pinned(&session), 2);
    assert_eq!(session.document().canvases()[&second].technique_info().unwrap().inputs[0].key.as_deref(), Some("place"));
    let again = session.dispatch("library.add", &json!({"canvas":second})).unwrap();
    assert_eq!(again["added"], json!(false), "it is the one the library has: {again}");
}
