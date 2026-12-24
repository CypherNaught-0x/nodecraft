use super::*;
use std::collections::VecDeque;

/// What the fake browser answers, and what it was asked to write.
#[derive(Default)]
pub(in crate::app) struct Script {
    opens: VecDeque<Result<Option<Picked>, String>>,
    pub names: VecDeque<Result<Option<Named>, String>>,
    pub writes: VecDeque<Result<(), String>>,
    pub written: Vec<(Option<u64>, String, Vec<u8>)>,
    asked: Vec<String>,
    /// The next open answers only once there is one in `opens`: never, for a file field that doesn't report a cancel.
    hang: bool,
}

pub(in crate::app) struct Fake(pub Rc<RefCell<Script>>);

impl Port for Fake {
    fn open(&mut self, _max: u64) -> PickFuture<Option<Picked>> {
        if std::mem::take(&mut self.0.borrow_mut().hang) {
            let script = Rc::clone(&self.0);
            return Box::pin(std::future::poll_fn(move |_| script.borrow_mut().opens.pop_front().map_or(Poll::Pending, Poll::Ready)));
        }
        let answer = self.0.borrow_mut().opens.pop_front().unwrap_or(Ok(None));
        Box::pin(std::future::ready(answer))
    }
    fn save_as(&mut self, suggested: &str) -> PickFuture<Option<Named>> {
        let mut script = self.0.borrow_mut();
        script.asked.push(suggested.to_owned());
        let answer = script.names.pop_front().unwrap_or(Ok(None));
        Box::pin(std::future::ready(answer))
    }
    fn write(&mut self, target: Option<u64>, name: &str, bytes: Vec<u8>) -> PickFuture<()> {
        let mut script = self.0.borrow_mut();
        script.written.push((target, name.to_owned(), bytes));
        let answer = script.writes.pop_front().unwrap_or(Ok(()));
        Box::pin(std::future::ready(answer))
    }
}

fn app() -> (NodeCraftApp, Rc<RefCell<Script>>) {
    let script = Rc::new(RefCell::new(Script::default()));
    let app = NodeCraftApp::with_web_files(nodecraft_engine::commands::Services::default(), WebFiles::new(Box::new(Fake(Rc::clone(&script)))), None).unwrap();
    (app, script)
}

fn add_text(app: &mut NodeCraftApp, n: u8) {
    let node = nodecraft_graph::Node::new(nodecraft_types::NodeId::from_bytes([n; 16]), "source.text");
    app.session.dispatch("node.add", &json!({"canvas": app.canvas, "node": node})).unwrap();
}

/// Runs `f` inside one egui pass, as the app's frame does.
fn frame(app: &mut NodeCraftApp, ctx: &egui::Context, f: impl FnOnce(&mut NodeCraftApp, &egui::Context)) {
    let mut f = Some(f);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        if let Some(f) = f.take() {
            f(app, ui.ctx());
        }
    });
    // No renderer takes the font atlas here.
    output.textures_delta.clear();
}

/// Chooses `id`, then lets the next frame finish what the browser was asked to do.
fn choose(app: &mut NodeCraftApp, ctx: &egui::Context, id: &str) {
    frame(app, ctx, |app, ctx| {
        app.web_file(id, ctx);
    });
    frame(app, ctx, |app, ctx| {
        app.web_files_frame(ctx);
    });
}

/// Saves `app` as `name` through a save picker, returning what the browser was asked to write.
fn save_as(app: &mut NodeCraftApp, script: &Rc<RefCell<Script>>, ctx: &egui::Context, name: &str, target: Option<u64>) -> (Option<u64>, String, Vec<u8>) {
    script.borrow_mut().names.push_back(Ok(Some(Named { name: name.into(), target })));
    choose(app, ctx, "file.save_as");
    script.borrow_mut().written.pop().unwrap()
}

#[test]
fn save_as_hands_the_project_to_the_picked_file_and_save_reuses_it() {
    let ctx = egui::Context::default();
    let (mut app, script) = app();
    assert!(app.session.file_status().available, "the browser has project files");
    add_text(&mut app, 50);
    let (target, name, bytes) = save_as(&mut app, &script, &ctx, "forest.ncraft", Some(7));
    assert_eq!((target, name.as_str()), (Some(7), "forest.ncraft"));
    assert!(!bytes.is_empty());
    assert!(!app.session.file_status().dirty, "{:?}", app.notice);
    assert!(!app.web_files.unsaved.get());

    add_text(&mut app, 51);
    frame(&mut app, &ctx, |app, ctx| assert!(!app.web_files_frame(ctx)));
    assert!(app.web_files.unsaved.get(), "an edit is unsaved work");
    choose(&mut app, &ctx, "file.save");
    let script = script.borrow();
    assert_eq!(script.asked, ["Untitled.ncraft"], "save goes straight to the picked file");
    let (target, name, again) = script.written.last().unwrap();
    assert_eq!((*target, name.as_str()), (Some(7), "forest.ncraft"));
    assert_ne!(again, &bytes, "the edit was written");
    assert!(!app.session.file_status().dirty);
}

#[test]
fn an_untitled_save_asks_where_and_a_cancelled_picker_changes_nothing() {
    let ctx = egui::Context::default();
    let (mut app, script) = app();
    add_text(&mut app, 50);
    choose(&mut app, &ctx, "file.save");
    assert_eq!(script.borrow().asked, ["Untitled.ncraft"]);
    assert!(script.borrow().written.is_empty());
    assert!(app.session.file_status().dirty, "still unsaved");
    assert!(app.notice.is_none(), "cancelling isn't an error: {:?}", app.notice);
    assert!(!app.web_files.busy());
}

#[test]
fn a_download_says_where_the_copy_went() {
    let ctx = egui::Context::default();
    let (mut app, script) = app();
    let (target, name, _) = save_as(&mut app, &script, &ctx, "forest.ncraft", None);
    assert_eq!((target, name.as_str()), (None, "forest.ncraft"));
    assert!(app.notice.as_deref().is_some_and(|n| n.starts_with("Downloaded forest.ncraft.")), "{:?}", app.notice);
}

#[test]
fn a_failed_write_keeps_the_page_guarded_until_a_save_lands() {
    let ctx = egui::Context::default();
    let (mut app, script) = app();
    script.borrow_mut().writes.push_back(Err("There isn't enough space to write the file.".into()));
    save_as(&mut app, &script, &ctx, "forest.ncraft", Some(3));
    assert!(!app.session.file_status().dirty, "the session saved");
    assert!(app.web_files.unsaved.get(), "but the file didn't get it");
    let notice = app.notice.clone().unwrap();
    assert!(notice.contains("forest.ncraft wasn't saved") && notice.contains("enough space"), "{notice}");
    choose(&mut app, &ctx, "file.save");
    assert_eq!(script.borrow().written.last().unwrap().0, Some(3), "saved to the same file again");
    assert!(!app.web_files.unsaved.get());
}

#[test]
fn opening_a_picked_project_replaces_the_document_and_saves_go_back_to_it() {
    let ctx = egui::Context::default();
    let (mut source, script) = app();
    add_text(&mut source, 50);
    let (_, _, bytes) = save_as(&mut source, &script, &ctx, "forest.ncraft", None);
    let saved = source.session.document().clone();

    let (mut app, script) = app();
    script.borrow_mut().opens.push_back(Ok(Some(Picked { name: "forest.ncraft".into(), bytes, target: Some(9) })));
    frame(&mut app, &ctx, |app, ctx| {
        app.web_file("file.open", ctx);
    });
    assert!(!app.web_files.busy(), "an untouched starter project isn't asked about");
    assert!(app.notice.is_none(), "{:?}", app.notice);
    assert_eq!(app.session.document(), &saved, "the picked project is open");
    assert!(app.web_files.staged.borrow().incoming.is_none(), "the bytes aren't kept");
    add_text(&mut app, 52);
    choose(&mut app, &ctx, "file.save");
    assert!(script.borrow().asked.is_empty(), "no picker for a project that has a file");
    assert_eq!(script.borrow().written.last().unwrap().0, Some(9));
}

#[test]
fn opening_over_unsaved_changes_asks_first() {
    let ctx = egui::Context::default();
    let (mut source, script) = app();
    let (_, _, bytes) = save_as(&mut source, &script, &ctx, "forest.ncraft", None);
    let saved = source.session.document().clone();

    let (mut app, script) = app();
    add_text(&mut app, 50);
    let edited = app.session.document().clone();
    let picked = || Picked { name: "forest.ncraft".into(), bytes: bytes.clone(), target: None };
    script.borrow_mut().opens.push_back(Ok(Some(picked())));
    frame(&mut app, &ctx, |app, ctx| {
        app.web_file("file.open", ctx);
    });
    assert!(matches!(app.web_files.phase, Some(Phase::Confirm(_))));
    frame(&mut app, &ctx, |app, ctx| assert!(app.web_files_frame(ctx), "the question owns input"));
    app.web_answer(false);
    assert!(!app.web_files.busy());
    assert_eq!(app.session.document(), &edited, "cancel keeps the edits");

    script.borrow_mut().opens.push_back(Ok(Some(picked())));
    frame(&mut app, &ctx, |app, ctx| {
        app.web_file("file.open", ctx);
    });
    app.web_answer(true);
    assert_eq!(app.session.document(), &saved, "discard opens the picked project");
}

#[test]
fn a_damaged_or_refused_pick_says_why_and_keeps_the_project() {
    let ctx = egui::Context::default();
    let (mut app, script) = app();
    let before = app.session.document().clone();
    script.borrow_mut().opens.push_back(Ok(Some(Picked { name: "junk.ncraft".into(), bytes: b"not a project".to_vec(), target: None })));
    frame(&mut app, &ctx, |app, ctx| {
        app.web_file("file.open", ctx);
    });
    assert!(app.notice.is_some());
    assert_eq!(app.session.document(), &before);
    assert!(app.web_files.staged.borrow().incoming.is_none());

    script.borrow_mut().opens.push_back(Err("The project is larger than the browser build opens (64 MiB).".into()));
    frame(&mut app, &ctx, |app, ctx| {
        app.web_file("file.open", ctx);
    });
    assert_eq!(app.notice.as_deref(), Some("The project is larger than the browser build opens (64 MiB)."));
}

#[test]
fn host_storage_only_hands_over_what_was_picked() {
    let (_, mut storage) = WebFiles::new(Box::new(Fake(Rc::default())));
    let key = StorageLocation::Key("1/forest.ncraft".into());
    assert_eq!(storage.load(&key).unwrap_err().kind, ErrorKind::NotFound);
    storage.0.borrow_mut().incoming = Some(("2/other.ncraft".into(), vec![1]));
    assert_eq!(storage.load(&key).unwrap_err().kind, ErrorKind::NotFound, "another pick's bytes stay put");
    assert!(storage.0.borrow().incoming.is_some());
    storage.0.borrow_mut().incoming = Some(("1/forest.ncraft".into(), vec![1, 2]));
    assert_eq!(storage.load(&key).unwrap(), [1, 2]);
    assert!(storage.load(&key).is_err(), "taken once");

    let big = vec![0; MAX_ARCHIVE_BYTES + 1];
    assert!(storage.save(&key, &big).is_err());
    storage.save(&key, b"saved").unwrap();
    let staged = storage.0.borrow();
    let written = staged.written.as_ref().map(|saved| (saved.location.as_str(), saved.bytes.as_slice()));
    assert_eq!(written, Some(("1/forest.ncraft", b"saved".as_slice())));
}

#[test]
fn locations_are_unique_and_keep_a_safe_file_name() {
    let (mut files, _) = WebFiles::new(Box::new(Fake(Rc::default())));
    let a = files.location("forest.ncraft");
    let b = files.location("forest.ncraft");
    assert_ne!(a, b);
    assert_eq!(file_name(&a), "forest.ncraft");
    assert_eq!(file_name(&files.location("a/b\u{7}.ncraft")), "ab.ncraft");
    assert_eq!(file_name(&files.location(" \n")), "Untitled.ncraft");
}

#[test]
fn a_new_tab_can_be_left_without_a_warning() {
    let ctx = egui::Context::default();
    let (mut app, _) = app();
    frame(&mut app, &ctx, |app, ctx| assert!(!app.web_files_frame(ctx)));
    assert!(!app.web_files.unsaved.get(), "the starter project has nothing to lose");
    add_text(&mut app, 50);
    frame(&mut app, &ctx, |app, ctx| assert!(!app.web_files_frame(ctx)));
    assert!(app.web_files.unsaved.get());
}

#[test]
fn opening_after_a_failed_write_asks_first() {
    let ctx = egui::Context::default();
    let (mut source, script) = app();
    let (_, _, bytes) = save_as(&mut source, &script, &ctx, "other.ncraft", None);

    let (mut app, script) = app();
    add_text(&mut app, 50);
    script.borrow_mut().writes.push_back(Err("There isn't enough space to write the file.".into()));
    save_as(&mut app, &script, &ctx, "forest.ncraft", Some(3));
    assert!(!app.session.file_status().dirty);
    script.borrow_mut().opens.push_back(Ok(Some(Picked { name: "other.ncraft".into(), bytes, target: None })));
    frame(&mut app, &ctx, |app, ctx| {
        app.web_file("file.open", ctx);
    });
    assert!(matches!(app.web_files.phase, Some(Phase::Confirm(_))), "the unwritten save would be lost");
}

#[test]
fn a_file_field_that_never_answers_doesnt_block_saving() {
    let ctx = egui::Context::default();
    let (mut app, script) = app();
    add_text(&mut app, 50);
    script.borrow_mut().hang = true;
    frame(&mut app, &ctx, |app, ctx| {
        app.web_file("file.open", ctx);
    });
    assert!(app.web_files.busy());
    frame(&mut app, &ctx, |app, ctx| assert!(!app.web_files_frame(ctx)));
    let (target, _, _) = save_as(&mut app, &script, &ctx, "forest.ncraft", Some(4));
    assert_eq!(target, Some(4), "save replaced the waiting open");
    assert!(!app.web_files.busy());
}

#[test]
fn a_save_made_by_another_caller_still_reaches_the_file() {
    let ctx = egui::Context::default();
    let (mut app, script) = app();
    save_as(&mut app, &script, &ctx, "forest.ncraft", Some(5));
    add_text(&mut app, 50);
    // As the agent or a script would, straight through the command.
    app.session.dispatch("file.save", &json!({})).unwrap();
    frame(&mut app, &ctx, |app, ctx| {
        app.web_files_frame(ctx);
    });
    frame(&mut app, &ctx, |app, ctx| {
        app.web_files_frame(ctx);
    });
    let script = script.borrow();
    assert_eq!(script.written.len(), 1, "the earlier write was taken by save_as");
    assert_eq!(script.written[0].0, Some(5));
    assert!(!app.web_files.unsaved.get());
}

/// Runs one pass at 640 × 400 with `keys` pressed, and says whether Escape was still there for
/// anything drawn after the question.
fn small_frame(app: &mut NodeCraftApp, ctx: &egui::Context, keys: &[egui::Key]) -> bool {
    let events =
        keys.iter().map(|key| egui::Event::Key { key: *key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }).collect();
    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 400.0))), events, ..Default::default() };
    let mut left = false;
    let mut output = ctx.run_ui(input, |ui| {
        app.web_files_frame(ui.ctx());
        left = ui.input(|i| i.key_pressed(egui::Key::Escape));
    });
    output.textures_delta.clear();
    left
}

/// #1116: Unsaved changes is a question (a modal) on the screen at 640 × 400: Escape keeps the
/// project and isn't left for the canvas; Enter answers nothing, since its only other action
/// loses work (as on the desktop).
#[test]
fn dialogs1116_unsaved_changes_is_a_question_escape_keeps_enter_does_nothing() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let (mut source, script) = app();
    let (_, _, bytes) = save_as(&mut source, &script, &ctx, "forest.ncraft", None);

    let (mut app, script) = app();
    add_text(&mut app, 50);
    let edited = app.session.document().clone();
    let picked = || Picked { name: "forest.ncraft".into(), bytes: bytes.clone(), target: None };
    script.borrow_mut().opens.push_back(Ok(Some(picked())));
    frame(&mut app, &ctx, |app, ctx| {
        app.web_file("file.open", ctx);
    });
    assert!(matches!(app.web_files.phase, Some(Phase::Confirm(_))));
    for _ in 0..3 {
        small_frame(&mut app, &ctx, &[]);
    }
    let rect = egui::AreaState::load(&ctx, egui::Id::new("nodecraft.web_files.confirm")).map(|state| state.rect()).unwrap();
    let screen = ctx.content_rect();
    assert!(rect.is_positive() && screen.contains_rect(rect), "{rect:?} is on the screen {screen:?}");
    small_frame(&mut app, &ctx, &[egui::Key::Enter]);
    assert!(matches!(app.web_files.phase, Some(Phase::Confirm(_))), "Enter discards nothing");
    assert_eq!(app.session.document(), &edited);
    assert!(!small_frame(&mut app, &ctx, &[egui::Key::Escape]), "Escape is the question's");
    assert!(!app.web_files.busy());
    assert_eq!(app.session.document(), &edited, "Escape keeps the edits");
}

/// Work that others put into a shared project leaves no undo step here, and is lost all the same
/// if the page goes.
#[test]
fn work_that_arrived_from_others_is_unsaved_work() {
    let ctx = egui::Context::default();
    let (mut app, _) = app();
    let project = app.session.document().clone();
    app.session.adopt_joined(project).unwrap();
    assert!(!app.web_unsaved(), "nobody has added anything yet");
    let node = nodecraft_graph::Node::new(nodecraft_types::NodeId::from_bytes([50; 16]), "source.text");
    let change = nodecraft_graph::Change::AddNode { canvas: app.canvas, node };
    app.session.apply_remote(nodecraft_graph::Changeset::new(vec![change])).unwrap();
    assert!(!app.session.can_undo(), "it isn't this person's to undo");
    assert!(app.web_unsaved());
    frame(&mut app, &ctx, |app, ctx| {
        app.web_files_frame(ctx);
    });
    assert!(app.web_files.unsaved.get(), "so leaving the page asks");
}

/// A new project in the browser (#1226): unsaved changes and a save the browser didn't write are
/// asked about, a saved project is not.
#[test]
fn a_new_project_in_the_browser_asks_about_what_would_be_lost() {
    let ctx = egui::Context::default();
    let (mut app, script) = app();
    add_text(&mut app, 50);
    save_as(&mut app, &script, &ctx, "forest.ncraft", Some(7));
    let first = app.session.document().id();
    choose(&mut app, &ctx, "file.new");
    let second = app.session.document().id();
    assert_ne!(first, second);
    assert_eq!((app.session.file_status().location, app.web_files.busy()), (None, false));
    assert!(!app.web_files.unsaved.get(), "nothing in it to lose yet");

    add_text(&mut app, 51);
    choose(&mut app, &ctx, "file.new");
    assert!(app.web_files.busy(), "asks first");
    small_frame(&mut app, &ctx, &[egui::Key::Enter]);
    assert!(app.web_files.busy(), "Enter answers nothing");
    assert!(!small_frame(&mut app, &ctx, &[egui::Key::Escape]), "Escape is the question's");
    assert_eq!((app.session.document().id(), app.web_files.busy()), (second, false));

    script.borrow_mut().writes.push_back(Err("The disk is full.".into()));
    save_as(&mut app, &script, &ctx, "second.ncraft", Some(8));
    choose(&mut app, &ctx, "file.new");
    assert!(app.web_files.busy(), "the file doesn't have it");
    app.web_new();
    app.web_files.phase = None;
    frame(&mut app, &ctx, |app, ctx| assert!(!app.web_files_frame(ctx)));
    assert_ne!(app.session.document().id(), second);
    assert!(!app.web_files.unsaved.get());
}

/// The page stays usable while the browser asks for a file. What was typed there meanwhile is looked at
/// again when the file comes (#1226).
#[test]
fn a_file_that_comes_later_doesnt_take_what_was_typed_meanwhile() {
    let ctx = egui::Context::default();
    let (mut source, script) = app();
    let (_, _, bytes) = save_as(&mut source, &script, &ctx, "forest.ncraft", None);
    let saved = source.session.document().clone();
    let picked = || Ok(Some(Picked { name: "forest.ncraft".into(), bytes: bytes.clone(), target: None }));

    let (mut app, script) = app();
    let text = nodecraft_types::NodeId::from_bytes([61; 16]);
    app.session.dispatch("node.create", &json!({"canvas": app.canvas, "id": text, "kind": "source.text", "pos": {"x": 0, "y": 0}})).unwrap();
    let start = app.session.document().clone();
    let open_later = |app: &mut NodeCraftApp, meanwhile: &dyn Fn(&mut NodeCraftApp)| {
        script.borrow_mut().hang = true;
        choose(app, &ctx, "file.open");
        assert!(app.web_files.busy(), "it waits: {:?}", app.notice);
        meanwhile(app);
        script.borrow_mut().opens.push_back(picked());
        frame(app, &ctx, |app, ctx| {
            app.web_files_frame(ctx);
        });
    };
    open_later(&mut app, &|app| crate::app::publish_technique::tests::fill_in(app, "Forest words"));
    assert_eq!(app.session.document(), &start, "still here");
    assert_eq!(app.notice.as_deref(), Some("A Technique you are filling in isn't published yet. Publish or cancel it first."));
    assert!(app.publishing.is_some() && !app.web_files.busy());

    app.publishing = None;
    let shader = nodecraft_types::NodeId::from_bytes([62; 16]);
    app.session.dispatch("node.create", &json!({"canvas": app.canvas, "id": shader, "kind": nodecraft_nodes::shader::ID, "pos": {"x": 0, "y": 0}})).unwrap();
    let edited = app.session.document().clone();
    open_later(&mut app, &|app| {
        app.open_shader_editor(shader);
        app.shader_editor.as_mut().unwrap().draft.source.push_str("oops");
    });
    assert_eq!(app.session.document(), &edited, "still here");
    assert_eq!(app.notice.as_deref(), Some("A custom shader has changes that aren't applied. Apply or revert them first."));
    app.shader_editor = None;

    save_as(&mut app, &script, &ctx, "shaders.ncraft", None);
    open_later(&mut app, &|_| ());
    assert_eq!(app.session.document(), &saved, "nothing typed, nothing to wait for: {:?}", app.notice);
}

/// What a view-only link didn't allow is about the project that was shared, not about the one that
/// takes its place once the sharing has ended (#1226).
#[test]
fn a_project_after_a_shared_one_is_the_persons_own() {
    use nodecraft_engine::access::Access;
    let left = || Access::left(nodecraft_sync::Role::View);
    let ctx = egui::Context::default();
    let (mut app, script) = app();
    add_text(&mut app, 50);
    let (_, name, bytes) = save_as(&mut app, &script, &ctx, "forest.ncraft", Some(7));
    app.session.set_access(left());
    choose(&mut app, &ctx, "file.new");
    assert!(app.session.file_status().location.is_none(), "{:?}", app.notice);
    app.session.access().copies().expect("a new project");

    app.session.set_access(left());
    script.borrow_mut().opens.push_back(Ok(Some(Picked { name, bytes, target: Some(7) })));
    choose(&mut app, &ctx, "file.open");
    assert!(app.session.file_status().location.is_some(), "{:?}", app.notice);
    app.session.access().copies().expect("a file of their own");
}
