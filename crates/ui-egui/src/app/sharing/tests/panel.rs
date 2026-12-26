//! The Share panel (#1237), used with the pointer and with the keyboard, against a relay on this
//! machine: links, people, what stays private, and the questions before what can't be taken back.
use super::*;
use crate::app::panel_check::{check_answers, check_open_panels, check_question};
use egui::accesskit::Role as Is;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};

type Window = Harness<'static, NodeCraftApp>;

const DRAFT: CanvasId = CanvasId::from_bytes([0x71; 16]);

/// `app` in a window that goes on sharing while it is drawn, as the app's own does.
fn window(app: NodeCraftApp, size: Vec2) -> Window {
    scaled(app, size, 1.0)
}

fn scaled(app: NodeCraftApp, size: Vec2, scale: f32) -> Window {
    let builder = shots(Harness::builder().with_size(size / scale).with_pixels_per_point(scale).with_max_steps(60));
    let mut h = builder.build_ui_state(
        |ui, app: &mut NodeCraftApp| {
            app.tick_sharing(ui.ctx());
            app.show(ui);
        },
        app,
    );
    h.run_steps(8);
    h
}

fn sharing(h: &Window) -> &Sharing {
    h.state().sharing.as_ref().unwrap()
}

fn notice(h: &Window) -> &str {
    h.state().notice.as_deref().unwrap_or_default()
}

/// Goes on with the window and `others` until `done`.
fn wait(h: &mut Window, others: &mut [&mut NodeCraftApp], what: &str, done: impl Fn(&NodeCraftApp, &[&mut NodeCraftApp]) -> bool) {
    let ctx = egui::Context::default();
    let started = Instant::now();
    while !done(h.state(), others) {
        assert!(started.elapsed() < Duration::from_secs(20), "never came: {what}; {:?}", notice(h));
        h.step();
        for app in others.iter_mut() {
            app.tick_sharing(&ctx);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    h.run_steps(4);
}

/// The room the panel's content has: its footer hides what is below.
fn body(h: &Window) -> Rect {
    let id = egui::Id::new("nodecraft.share");
    let mut panel = floating::shown(&h.ctx).into_iter().find(|(shown, _)| *shown == id).expect("the Share panel is open").1;
    if let Some(footer) = floating::footer_row(&h.ctx, id) {
        panel.max.y = panel.max.y.min(footer.min);
    }
    panel.min.y += h.state().theme.tokens().bar_height;
    panel
}

/// Where the control called `name` is, once the panel is scrolled to it.
fn seen(h: &mut Window, role: Is, name: &str) -> Rect {
    let mut wheel = -1.0;
    for turn in 0..200 {
        let body = body(h);
        // The bar above has a control of the same name for some of them.
        let named: Vec<Rect> =
            h.query_all_by_role(role).filter(|node| node.accesskit_node().label().as_deref() == Some(name)).map(|node| node.rect()).collect();
        if let Some(rect) = named.iter().find(|rect| body.contains(rect.center())) {
            return *rect;
        }
        if let Some(rect) = named.last() {
            wheel = if rect.center().y > body.center().y { -1.0 } else { 1.0 };
        } else if turn == 100 {
            wheel = 1.0;
        }
        h.hover_at(body.center());
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, wheel * (body.height() / 4.0).min(60.0)),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(8);
    }
    panic!("{name} isn't in the panel")
}

/// Presses at `pos`, and gives back what went to the clipboard meanwhile.
fn click_at(h: &mut Window, pos: Pos2) -> Vec<String> {
    // Apart from the click before, or the two would be one double-click.
    h.run_steps(25);
    h.hover_at(pos);
    h.run_steps(2);
    let mut copied = Vec::new();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
        copied.extend(clipboard(h));
    }
    for _ in 0..6 {
        h.step();
        copied.extend(clipboard(h));
    }
    copied
}

fn clipboard(h: &Window) -> Vec<String> {
    let copied = |command: &egui::OutputCommand| if let egui::OutputCommand::CopyText(text) = command { Some(text.clone()) } else { None };
    h.output().platform_output.commands.iter().filter_map(copied).collect()
}

fn press(h: &mut Window, name: &str) -> Vec<String> {
    let at = seen(h, Is::Button, name).center();
    click_at(h, at)
}

/// Presses what is in a question or a menu, which don't scroll here.
fn answer(h: &mut Window, role: Is, name: &str) {
    let at = h.get_by_role_and_label(role, name).rect().center();
    click_at(h, at);
}

fn fill_in(h: &mut Window, field: &str, text: &str) {
    let at = seen(h, Is::TextInput, field).center();
    click_at(h, at);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(2);
    h.event(egui::Event::Text(text.into()));
    h.run_steps(4);
}

/// Scrolls the open question until its answer `name` is whole on the screen.
fn reach(h: &mut Window, question: egui::Id, name: &str) {
    for _ in 0..60 {
        let area = egui::AreaState::load(&h.ctx, question).unwrap().rect();
        let dialog = h.get_by_role(Is::Dialog);
        let found = dialog.query_by_role_and_label(Is::Button, name).map(|node| node.rect());
        if found.is_some_and(|rect| area.contains_rect(rect)) {
            return;
        }
        h.hover_at(area.center());
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, -30.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(8);
    }
    panic!("the answer {name} can't be reached");
}

fn is_there(h: &Window, name: &str) -> bool {
    h.query_all_by_label(name).next().is_some()
}

fn owner_on(relay: &str) -> NodeCraftApp {
    let mut owner = app(&Rc::default());
    owner.session.dispatch("share.start", &json!({"relay": relay})).unwrap();
    until(&mut [&mut owner], |apps| chip(apps[0]) == "Live" && entered(apps[0]));
    owner
}

/// A project shared live, in a window with its Share panel open.
fn owner(relay: &str) -> Window {
    window(owner_on(relay), Vec2::new(1000.0, 1100.0))
}

fn guest(link: &str) -> NodeCraftApp {
    let mut guest = app(&Rc::default());
    guest.join_live(&egui::Context::default(), link).unwrap();
    guest
}

fn role(app: &NodeCraftApp) -> Option<Role> {
    app.sharing.as_ref()?.live.as_ref()?.status.role
}

/// Makes a link as the owner's window would, without the panel: its id and the working link.
fn make(h: &mut Window, name: &str, role: &str, expires: Option<u64>) -> (String, String) {
    let app = h.state_mut();
    let made = app.session.dispatch("share.link_create", &json!({"role": role, "name": name, "expires": expires})).unwrap();
    let id = made["id"].as_str().unwrap().to_owned();
    let sharing = app.sharing.as_mut().unwrap();
    sharing.link_keys.insert(id.clone(), made["key"].as_str().unwrap().parse().unwrap());
    // As after making one here: the form is closed.
    sharing.panel.links = Default::default();
    let link = sharing.working_link(&id).unwrap();
    h.run_steps(4);
    (id, link)
}

fn links_listed(h: &mut Window) -> Vec<(String, String)> {
    let listed = h.state_mut().session.dispatch("share.links", &json!({})).unwrap();
    let text = |link: &serde_json::Value, field: &str| link[field].as_str().unwrap().to_owned();
    listed["links"].as_array().unwrap().iter().map(|link| (text(link, "name"), text(link, "role"))).collect()
}

/// The acceptance test of automation-security-3: the first link is made where the panel opens, is what
/// the clipboard has, and lets its holder in with its role and no more.
#[test]
fn a_link_is_made_and_copied_with_the_pointer_and_lets_its_holder_do_only_that() {
    let mut h = owner(&relay());
    fill_in(&mut h, "Who it is for", "Ana");
    answer(&mut h, Is::RadioButton, "Comment");
    let copied = press(&mut h, "Create and copy link");
    let [link] = copied.as_slice() else { panic!("one link is copied: {}", copied.len()) };
    assert!(link.contains("#link=") && !link.contains("#room="), "a share link, not the join link");
    assert_eq!(links_listed(&mut h), [("Ana".to_owned(), "comment".to_owned())]);
    assert!(notice(&h).contains("“Ana” is copied"), "{}", notice(&h));

    // The working link is on the clipboard, and in nothing the app keeps, says or answers.
    let key = link.rsplit('=').next().unwrap().to_owned();
    let app = h.state_mut();
    let answers = [app.session.dispatch("share.status", &json!({})).unwrap(), app.session.dispatch("share.links", &json!({})).unwrap()];
    let kept = app.sharing.as_ref().unwrap().desk.borrow().links.kept();
    assert!(answers.iter().chain([&kept]).all(|said| !said.to_string().contains(&key)));
    assert!(!notice(&h).contains(&key));
    let shown = format!("{:?}", h.query_all_by(|_| true).map(|node| node.accesskit_node().label()).collect::<Vec<_>>());
    assert!(!shown.contains(&key), "it isn't shown either");

    let mut ana = guest(link);
    wait(&mut h, &mut [&mut ana], "Ana in the project", |owner, others| {
        chip(others[0]) == "Live" && role(others[0]) == Some(Role::Comment) && people(owner).iter().any(|person| person.name == "Ana")
    });
    seen(&mut h, Is::Button, "Remove Ana");
    assert!(!is_there(&h, "Create and copy link") && is_there(&h, "New link"));

    // Ana's window offers what a commenter may do: no links, no private canvases, no join link.
    let mut ana = window(ana, Vec2::new(1000.0, 900.0));
    ana.state_mut().sharing.as_mut().unwrap().panel.open = true;
    ana.run_steps(6);
    assert!(is_there(&ana, "You can read this project and discuss it.") && is_there(&ana, "People"));
    for absent in ["Links", "New link", "What others see", "Copy join link", "Stop sharing"] {
        assert!(!is_there(&ana, absent), "{absent} is offered to a commenter");
    }
    let canvas = ana.state().canvas;
    let private = json!({"canvas": canvas, "private": true});
    assert!(ana.state_mut().session.dispatch("canvas.set_private", &private).is_err(), "nor may a commenter");
    let at = ana.get_by_label("Leave").rect().center();
    click_at(&mut ana, at);
    assert!(sharing(&ana).live.is_none() && notice(&ana).starts_with("You left the shared project."), "{}", notice(&ana));
}

#[test]
fn a_link_is_made_changed_and_revoked_with_the_keyboard() {
    let mut h = owner(&relay());
    let focus = |h: &mut Window, role: Is, name: &str| {
        seen(h, role, name);
        h.get_by_role_and_label(role, name).focus();
        h.run_steps(3);
    };
    // Presses `key` in one frame, and gives back what that frame copied.
    let key = |h: &mut Window, key: egui::Key| {
        let event = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        h.event(event(true));
        h.step();
        let copied = clipboard(h);
        h.event(event(false));
        h.run_steps(4);
        copied
    };
    focus(&mut h, Is::RadioButton, "Look");
    key(&mut h, egui::Key::Space);
    // A name that says nothing keeps the link from being made.
    let form = h.get_by_role_and_label(Is::TextInput, "Who it is for");
    assert_eq!(form.accesskit_node().value().as_deref(), Some("Guest"), "there is a name to begin with");
    focus(&mut h, Is::Button, "Create and copy link");
    let copied = key(&mut h, egui::Key::Enter);
    assert_eq!((copied.len(), links_listed(&mut h)), (1, vec![("Guest".to_owned(), "view".to_owned())]));

    // The same link again, for someone who lost it.
    focus(&mut h, Is::Button, "Copy the link for Guest");
    assert_eq!(key(&mut h, egui::Key::Enter), copied);

    focus(&mut h, Is::Button, "Options for the link for Guest");
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    h.get_by_role_and_label(Is::Button, "Change…").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(6);
    // The name is ready to be typed over.
    h.event(egui::Event::Text("Bo".into()));
    h.run_steps(3);
    focus(&mut h, Is::Button, "Save changes");
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert_eq!(links_listed(&mut h), [("Bo".to_owned(), "view".to_owned())]);

    focus(&mut h, Is::Button, "Options for the link for Bo");
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    h.get_by_role_and_label(Is::Button, "Revoke…").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(6);
    // Escape keeps the link.
    assert!(is_there(&h, "Revoke the link for “Bo”?"));
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(!is_there(&h, "Revoke the link for “Bo”?"));
    assert_eq!(links_listed(&mut h).len(), 1);
}

/// What an owner changes counts for who is already in, without ending their session: only a link that is
/// taken back or has run out does.
#[test]
fn a_changed_link_counts_for_who_is_here_and_a_removed_person_is_out() {
    let mut h = owner(&relay());
    let (id, link) = make(&mut h, "Ana", "edit", None);
    let mut ana = guest(&link);
    wait(&mut h, &mut [&mut ana], "Ana may edit", |owner, others| {
        chip(others[0]) == "Live" && role(others[0]) == Some(Role::Edit) && !people(owner).is_empty()
    });
    let note = NodeId::from_bytes([0x61; 16]);
    text_note(&mut ana, note);
    wait(&mut h, &mut [&mut ana], "Ana's note", |owner, _| holds(owner, note));

    press(&mut h, "Options for the link for Ana");
    answer(&mut h, Is::Button, "Change…");
    let look = seen(&mut h, Is::RadioButton, "Look").center();
    click_at(&mut h, look);
    press(&mut h, "Save changes");
    wait(&mut h, &mut [&mut ana], "Ana may only look", |_, others| chip(others[0]) == "Live" && role(others[0]) == Some(Role::View));
    let said = ana.notice.clone().unwrap_or_default();
    assert!(said.contains("only look"), "{said}");
    let refused = ana.session.dispatch("node.remove", &json!({"canvas": ana.canvas, "id": note}));
    assert!(refused.is_err(), "her window offers no edit the relay would refuse");
    assert!(holds(&ana, note), "the project stayed open");

    wait(&mut h, &mut [&mut ana], "Ana back in the list", |owner, _| people(owner).iter().any(|person| person.role == Role::View));
    press(&mut h, "Remove Ana");
    let question = egui::Id::new("nodecraft.share.question");
    check_question(&h, question, "removing someone");
    h.get_by_label_contains("1 person is here with it and is put out");
    answer(&mut h, Is::Button, "Revoke link");
    wait(&mut h, &mut [&mut ana], "Ana put out", |owner, others| chip(others[0]) == "Share" && people(owner).is_empty());
    assert!(ana.notice.as_deref().is_some_and(|said| said.contains("Live sharing ended")), "{:?}", ana.notice);
    assert!(holds(&ana, note), "what she received stays with her");
    assert!(!sharing(&h).link_keys.contains_key(&id));
    assert!(links_listed(&mut h).is_empty());
    // It doesn't let anyone in again.
    let mut again = guest(&link);
    wait(&mut h, &mut [&mut again], "the link refused", |_, others| chip(others[0]) == "Share");
}

#[test]
fn who_came_by_the_join_link_is_marked_as_naming_themselves_and_is_not_offered_for_removal() {
    let mut h = owner(&relay());
    let join = link(h.state());
    let mut other = app(&Rc::default());
    other.session.dispatch("share.set_name", &json!({"name": "  Bo  "})).unwrap();
    until(&mut [&mut other], |apps| apps[0].sharing.as_ref().unwrap().called.as_deref() == Some("Bo"));
    other.join_live(&egui::Context::default(), &join).unwrap();
    let (_, share) = make(&mut h, "Ana", "view", None);
    let mut ana = guest(&share);
    wait(&mut h, &mut [&mut other, &mut ana], "both in the project", |owner, _| people(owner).len() == 2);
    seen(&mut h, Is::Button, "Remove Ana");
    assert!(is_there(&h, "Bo") && is_there(&h, "Full control · chose this name themselves"));
    assert!(!is_there(&h, "Remove Bo"));
    h.get_by_label_contains("People who came by the join link can't be removed");
    // Someone whose link this window doesn't know is listed, and it says why they can't be removed here.
    let person = |peer, name: &str, link| nodecraft_sync::Person { peer, name: name.into(), role: Role::Edit, presence: Default::default(), link };
    let mut here = people(h.state());
    here.extend([person(40, "Cy", None), person(41, "Di", Some("ab".repeat(32)))]);
    cast(h.state_mut(), here);
    // The relay answers this while the panel is looked at.
    text_note(h.state_mut(), NodeId::from_bytes([0x44; 16]));
    h.step();
    for (name, why) in [("Remove Cy", "This relay is an older one"), ("Remove Di", "Another window made the link")] {
        let at = seen(&mut h, Is::Button, name).center();
        assert!(h.get_by_role_and_label(Is::Button, name).accesskit_node().is_disabled());
        h.hover_at(at);
        h.run_steps(60);
        h.get_by_label_contains(why);
    }
}

fn ids(h: &Window) -> Vec<String> {
    sharing(h).links_now().into_iter().map(|(id, _)| id).collect()
}

/// Two links may be called the same: whoever is removed loses the one they came with.
#[test]
fn links_with_one_name_are_not_mixed_up() {
    let mut h = owner(&relay());
    let (kept, _) = make(&mut h, "Guest", "view", None);
    let (_, link) = make(&mut h, "Guest", "view", None);
    let mut one = guest(&link);
    wait(&mut h, &mut [&mut one], "a guest", |owner, _| people(owner).len() == 1);
    press(&mut h, "Remove Guest");
    h.get_by_label_contains("1 person is here with it and is put out");
    answer(&mut h, Is::Button, "Revoke link");
    wait(&mut h, &mut [&mut one], "the guest put out", |owner, others| chip(others[0]) == "Share" && people(owner).is_empty());
    assert_eq!(ids(&h), [kept]);
    press(&mut h, "New link");
    let field = h.get_by_role_and_label(Is::TextInput, "Who it is for");
    assert_eq!(field.accesskit_node().value().as_deref(), Some("Guest 2"), "a new one has a name of its own");
    fill_in(&mut h, "Who it is for", "Guest");
    h.get_by_label_contains("Another link is called that");
}

/// Two windows with full control may each have made a link with one name and role. Only the one that
/// made the link someone came with offers to remove them, and it takes back that link and no other.
#[test]
fn someone_is_removed_only_where_their_link_was_made() {
    let (relay, peers) = relay_peers();
    let mut h = owner(&relay);
    let mut other = window(guest(&link(h.state())), Vec2::new(1000.0, 1100.0));
    wait(&mut h, &mut [other.state_mut()], "both windows in the project", |owner, others| {
        entered(others[0]) && chip(others[0]) == "Live" && role(others[0]) == Some(Role::Owner) && people(owner).len() == 1
    });
    let (mine, _) = make(&mut h, "Guest", "edit", None);
    let (theirs, key) = make(&mut other, "Guest", "edit", None);
    let mut visitor = guest(&key);
    let is_in = |app: &NodeCraftApp| people(app).iter().any(|person| person.name == "Guest" && person.link.as_ref() == Some(&theirs));
    wait(&mut h, &mut [other.state_mut(), &mut visitor], "the guest in both lists", |owner, others| is_in(owner) && is_in(others[0]));
    assert!(people(&visitor).iter().all(|person| person.link.is_none()), "which link is only for the owners");

    seen(&mut h, Is::Button, "Remove Guest");
    assert!(h.get_by_role_and_label(Is::Button, "Remove Guest").accesskit_node().is_disabled());
    other.state_mut().sharing.as_mut().unwrap().panel.open = true;
    other.run_steps(6);
    press(&mut other, "Remove Guest");
    answer(&mut other, Is::Button, "Revoke link");
    wait(&mut h, &mut [other.state_mut(), &mut visitor], "the guest put out", |owner, others| chip(others[1]) == "Share" && people(owner).len() == 1);
    assert_eq!((ids(&h), ids(&other).len()), (vec![mine], 0));
    assert_eq!(peers.lock().unwrap().0.links().count(), 1, "the other link still lets someone in");
}

/// Whoever joined by the join link has full control, and still isn't where the project is: keeping a
/// canvas private there takes it out of the project, so it is asked first.
#[test]
fn a_canvas_is_taken_out_of_a_project_joined_by_its_join_link_only_after_being_asked() {
    let mut first = with_draft(owner_on(&relay()));
    let mut h = window(guest(&link(&first)), Vec2::new(1000.0, 1100.0));
    wait(&mut h, &mut [&mut first], "the draft here", |joined, _| has_draft(joined) && chip(joined) == "Live" && role(joined) == Some(Role::Owner));
    h.state_mut().sharing.as_mut().unwrap().panel.open = true;
    h.run_steps(6);
    for takes in [false, true] {
        let keep = seen(&mut h, Is::CheckBox, "Keep “Draft” private").center();
        click_at(&mut h, keep);
        assert!(is_there(&h, "Take “Draft” from the others?"));
        h.get_by_label_contains("even if that is yours on another device");
        assert!(!h.state().session.document().canvases()[&DRAFT].is_private(), "not before the answer");
        if takes {
            answer(&mut h, Is::Button, "Keep it private");
        } else {
            h.key_press(egui::Key::Escape);
            h.run_steps(4);
            assert!(!h.state().session.document().canvases()[&DRAFT].is_private());
        }
    }
    assert!(h.state().session.document().canvases()[&DRAFT].is_private());
    assert!(notice(&h).contains("only in this window. Save a copy to keep it."), "{}", notice(&h));
    wait(&mut h, &mut [&mut first], "the draft gone", |_, others| !has_draft(others[0]));
}

/// The editors that fill the window can't ask over themselves: there a step that would show others a
/// private canvas isn't taken, and it says where it is asked.
#[test]
fn a_step_that_shares_isn_t_taken_in_a_full_window_editor_and_says_where_it_is_asked() {
    use crate::app::{app_mode_tests, deck_editor_tests, layer_editor_tests, timeline_editor_tests};
    type Opened = fn() -> Window;

    let editors: [(&str, Opened); 4] = [
        ("app", app_mode_tests::opened),
        ("deck", deck_editor_tests::opened),
        ("layers", layer_editor_tests::opened),
        ("timeline", timeline_editor_tests::opened),
    ];
    let draft = CanvasId::from_bytes([0x7a; 16]);
    for (what, opened) in editors {
        let mut h = opened();
        let app = h.state_mut();
        app.session.dispatch("canvas.create", &json!({"canvas": draft, "title": "Draft"})).unwrap();
        app.session.dispatch("canvas.set_private", &json!({"canvas": draft, "private": true})).unwrap();
        app.sharing = Some(crowd(&[]));
        app.session.swap_resource(Some(nodecraft_engine::canvas_cmds::SharedLive));
        h.run_steps(4);
        let private = |h: &Window| h.state().session.document().canvases()[&draft].is_private();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.run_steps(4);
        assert!(private(&h), "{what}");
        assert_eq!(notice(&h), "Undo would show your private canvas “Draft” to the others. Press Done, then Undo on the canvas: it asks you first.", "{what}");
        // As it says.
        h.query_all_by_role_and_label(Is::Button, "Done").last().unwrap().click();
        h.run_steps(6);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.run_steps(6);
        assert!(is_there(&h, "Undo and share?"), "{what}");
        assert!(private(&h), "{what}");
    }
}

/// A name may be anything a person types: it is turned down before the engine has to, or shown as text.
#[test]
fn hostile_names_are_refused_with_a_reason_and_shown_harmlessly() {
    let mut h = owner(&relay());
    for (typed, why) in [("   ", "Give the link a name"), (&*"ü".repeat(100), "That name is too long")] {
        fill_in(&mut h, "Who it is for", typed);
        h.get_by_label_contains(why);
        assert!(h.get_by_role_and_label(Is::Button, "Create and copy link").accesskit_node().is_disabled(), "{typed:?}");
    }
    assert_eq!(presence::plain("\u{202e}\u{200b}\n"), "No name");
    assert_eq!(presence::plain(" An\u{7}a\u{202e} "), "Ana");
    let person = |peer, name: &str, role| nodecraft_sync::Person { peer, name: name.into(), role, presence: Default::default(), link: None };
    cast(h.state_mut(), vec![person(9, "\u{202e}\u{200b}", Role::Owner), person(10, &"W".repeat(128), Role::Edit)]);
    h.run_steps(3);
    assert!(is_there(&h, "No name") && is_there(&h, "Full control · chose this name themselves"));
    check_open_panels(&h, "Share, with hostile names");
}

/// A link that runs out puts its holder out, and the owner hears of it, without anyone doing anything.
#[test]
fn a_link_that_runs_out_while_the_panel_is_open_is_gone_from_it() {
    let mut h = owner(&relay());
    let (id, link) = make(&mut h, "Ana", "view", Some(now() + 3600));
    let mut ana = guest(&link);
    wait(&mut h, &mut [&mut ana], "Ana in the project", |owner, others| chip(others[0]) == "Live" && !people(owner).is_empty());
    press(&mut h, "Options for the link for Ana");
    answer(&mut h, Is::Button, "Change…");
    seen(&mut h, Is::Button, "Save changes");
    // Only now does its time run out, however slowly the rest went.
    let soon = json!({"id": id, "role": "view", "name": "Ana", "expires": now() + 2});
    h.state_mut().session.dispatch("share.link_update", &soon).unwrap();
    wait(&mut h, &mut [&mut ana], "Ana put out", |owner, others| chip(others[0]) == "Share" && people(owner).is_empty());
    wait(&mut h, &mut [], "word of it", |owner, _| owner.notice.as_deref().is_some_and(|said| said.contains("“Ana” has run out")));
    assert!(links_listed(&mut h).is_empty());
    assert!(!is_there(&h, "Save changes"), "there is nothing left to change");
}

/// Stopping doesn't take links back, so it asks; the answer reaches the relay although the
/// connection ends with it.
#[test]
fn stopping_with_links_asks_and_can_take_them_back() {
    let (relay, peers) = relay_peers();
    let mut h = owner(&relay);
    let hash = |link: &str| link.rsplit('=').next().unwrap().parse::<nodecraft_sync::LinkKey>().unwrap().hash();
    let (_, link) = make(&mut h, "Ana", "edit", None);
    wait(&mut h, &mut [], "the relay to know the link", |_, _| peers.lock().unwrap().0.grant(&hash(&link)).is_some());
    let stop = |h: &mut Window| {
        let at = h.get_by_role_and_label(Is::Button, "Stop sharing").rect().center();
        click_at(h, at);
    };
    stop(&mut h);
    let question = egui::Id::new("nodecraft.share.question");
    check_question(&h, question, "stopping with a link");
    check_answers(&h, "Stop sharing", &["Cancel"], "Revoke links and stop");
    answer(&mut h, Is::Button, "Cancel");
    assert!(sharing(&h).live.is_some() && sharing(&h).question.is_none());

    // Stopped as it is, the link works again once sharing goes on, and can still be copied.
    h.state_mut().dispatch_palette_command("share.stop");
    h.run_steps(4);
    assert!(sharing(&h).live.is_some(), "the palette asks too");
    let main = h.query_all_by_role_and_label(Is::Button, "Stop sharing").map(|node| node.rect()).max_by(|a, b| b.top().total_cmp(&a.top())).unwrap();
    click_at(&mut h, main.center());
    assert!(sharing(&h).live.is_none());
    assert!(peers.lock().unwrap().0.grant(&hash(&link)).is_some());
    wait(&mut h, &mut [], "a room to go back to", |owner, _| owner.sharing.as_ref().unwrap().resumable().is_some());
    press(&mut h, "Resume sharing");
    wait(&mut h, &mut [], "shared again", |owner, _| chip(owner) == "Live" && entered(owner));
    assert_eq!(press(&mut h, "Copy the link for Ana"), std::slice::from_ref(&link));

    stop(&mut h);
    answer(&mut h, Is::Button, "Revoke links and stop");
    assert!(sharing(&h).live.is_none());
    wait(&mut h, &mut [], "the relay to hear of it", |_, _| peers.lock().unwrap().0.grant(&hash(&link)).is_none());
}

/// With the relay away, what is changed about links can't count yet, and the panel says so.
#[test]
fn links_changed_while_the_relay_is_away_say_when_they_count() {
    let hush = Arc::new(AtomicBool::new(false));
    let (relay, peers) = relay_that(0, Arc::clone(&hush));
    let mut h = owner(&relay);
    let (id, _) = make(&mut h, "Ana", "edit", None);
    hush.store(true, Ordering::SeqCst);
    wait(&mut h, &mut [], "the relay to go away", |owner, _| chip(owner) == "Reconnecting…");
    h.get_by_label_contains("what you change here counts once it is");
    assert!(!is_there(&h, "People"), "who was here is out of date");
    press(&mut h, "Options for the link for Ana");
    answer(&mut h, Is::Button, "Revoke…");
    h.get_by_label_contains("until it is, the link still works");
    // The next try gets through to a relay that takes the connection and says nothing: it is still
    // away, and the question stays as it is, with its answers where they were.
    let asked = h.get_by_role_and_label(Is::Button, "Revoke link").rect();
    wait(&mut h, &mut [], "the next try", |_, _| peers.lock().unwrap().1.keys().any(|peer| *peer > 0));
    h.run_steps(20);
    assert_eq!(chip(h.state()), "Reconnecting…");
    h.get_by_label_contains("until it is, the link still works");
    assert_eq!(h.get_by_role_and_label(Is::Button, "Revoke link").rect(), asked);
    answer(&mut h, Is::Button, "Revoke link");
    assert!(!sharing(&h).link_keys.contains_key(&id));
    let at = h.get_by_role_and_label(Is::Button, "Stop sharing").rect().center();
    click_at(&mut h, at);
    assert!(sharing(&h).live.is_none(), "no links are left, so nothing is asked");
    assert!(notice(&h).contains("doesn't know what you last changed about links"), "{}", notice(&h));
}

fn with_draft(mut app: NodeCraftApp) -> NodeCraftApp {
    app.session.dispatch("canvas.create", &json!({"canvas": DRAFT, "title": "Draft"})).unwrap();
    app
}

fn has_draft(app: &NodeCraftApp) -> bool {
    app.session.document().canvases().contains_key(&DRAFT)
}

/// Before anything is shared the panel shows what others will see; what is private never reaches them.
#[test]
fn a_canvas_is_kept_private_before_sharing_and_shown_only_after_being_asked() {
    let mut h = window(with_draft(app(&Rc::default())), Vec2::new(1000.0, 1100.0));
    h.state_mut().sharing.as_mut().unwrap().panel.open = true;
    h.run_steps(6);
    let head = h.get_by_label("What others will see");
    assert_eq!(head.accesskit_node().description().as_deref(), Some("2 of 2"));
    let keep = seen(&mut h, Is::CheckBox, "Keep “Draft” private").center();
    click_at(&mut h, keep);
    assert_eq!(h.get_by_label("What others will see").accesskit_node().description().as_deref(), Some("1 of 2"));
    assert!(sharing(&h).question.is_none() && notice(&h).contains("“Draft” is private"), "{}", notice(&h));
    fill_in(&mut h, "Relay", &relay());
    press(&mut h, "Share");
    wait(&mut h, &mut [], "shared", |owner, _| chip(owner) == "Live" && entered(owner));

    let (_, link) = make(&mut h, "Ana", "edit", None);
    let mut ana = guest(&link);
    wait(&mut h, &mut [&mut ana], "Ana in the project", |_, others| chip(others[0]) == "Live" && !others[0].session.document().canvases().is_empty());
    assert!(!has_draft(&ana));

    // Showing it can't be taken back, so it is asked first; Escape doesn't.
    for shows in [false, true] {
        let keep = seen(&mut h, Is::CheckBox, "Keep “Draft” private").center();
        click_at(&mut h, keep);
        assert!(is_there(&h, "Show “Draft” to the others?"));
        if shows {
            answer(&mut h, Is::Button, "Show it");
        } else {
            h.key_press(egui::Key::Escape);
            h.run_steps(4);
        }
        assert_eq!(h.state().session.document().canvases()[&DRAFT].is_private(), !shows);
    }
    wait(&mut h, &mut [&mut ana], "Ana sees the draft", |_, others| has_draft(others[0]));

    // Private again, it goes from her window, and it is said that she may have kept it.
    let keep = seen(&mut h, Is::CheckBox, "Keep “Draft” private").center();
    click_at(&mut h, keep);
    assert!(notice(&h).contains("may keep what they already received"), "{}", notice(&h));
    wait(&mut h, &mut [&mut ana], "the draft gone", |_, others| !has_draft(others[0]));

    // An undo would show it: asked first too, and only this one step is let through.
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(4);
    assert!(is_there(&h, "Undo and share?"));
    answer(&mut h, Is::Button, "Cancel");
    assert!(h.state().session.document().canvases()[&DRAFT].is_private());
    assert!(h.state_mut().session.dispatch("edit.undo", &json!({})).is_err(), "nor by a program");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(4);
    answer(&mut h, Is::Button, "Undo");
    assert!(!h.state().session.document().canvases()[&DRAFT].is_private());
    wait(&mut h, &mut [&mut ana], "the draft back", |_, others| has_draft(others[0]));

    // In Ana's window taking it out takes it from the owner as well: she is asked.
    ana.keep_private(DRAFT, true);
    assert_eq!(ana.sharing.as_ref().unwrap().question, Some(Question::Take(DRAFT)));
    assert!(!ana.session.document().canvases()[&DRAFT].is_private());
}

/// The name typed is kept once the field is left, goes with the next connection, and is on no link.
#[test]
fn the_name_typed_in_the_panel_is_what_the_others_see() {
    let relay = relay();
    let mut h = window(app(&Rc::default()), Vec2::new(1000.0, 1100.0));
    h.state_mut().sharing.as_mut().unwrap().panel.open = true;
    h.run_steps(6);
    fill_in(&mut h, "Your name", "Kim");
    assert_eq!(sharing(&h).called, None, "not while it is typed");
    fill_in(&mut h, "Relay", &relay);
    assert_eq!(sharing(&h).called.as_deref(), Some("Kim"));
    press(&mut h, "Share");
    wait(&mut h, &mut [], "shared", |owner, _| chip(owner) == "Live" && entered(owner));
    let mut other = guest(&link(h.state()));
    wait(&mut h, &mut [&mut other], "each other", |owner, others| !people(owner).is_empty() && !people(others[0]).is_empty());
    assert_eq!(people(&other)[0].name, "Kim");
    assert_eq!(people(h.state())[0].name, nodecraft_sync::OWNER_NAME, "who gave no name");
    assert!(is_there(&h, "Owner") && is_there(&h, "Full control, by the join link"));
}

/// The controls in sight are inside the panel and don't cross. What is scrolled under the panel's head
/// can't be told from what is, so only those whole in its body are looked at.
fn check_body(h: &Window, what: &str) {
    let body = body(h);
    let kinds = [Is::Button, Is::CheckBox, Is::TextInput, Is::RadioButton, Is::ComboBox];
    let found = kinds.into_iter().flat_map(|kind| h.query_all_by_role(kind));
    let rects: Vec<(String, Rect)> = found
        .map(|node| (node.accesskit_node().label().unwrap_or_default(), node.rect()))
        .filter(|(_, rect)| body.contains(rect.center()) && body.y_range().contains(rect.top()) && body.y_range().contains(rect.bottom()))
        .collect();
    for (at, (name, rect)) in rects.iter().enumerate() {
        assert!(rect.left() >= body.left() && rect.right() <= body.right(), "{what}: {name} {rect:?} leaves {body:?}");
        for (other, crossed) in rects.iter().skip(at + 1) {
            assert!(!rect.shrink(1.0).intersects(crossed.shrink(1.0)), "{what}: {name} {rect:?} crosses {other} {crossed:?}");
        }
    }
}

/// The panel and its questions in the smallest window, at twice the size, and with as much as they can hold.
#[test]
fn everything_in_the_panel_fits_small_windows_and_long_lists() {
    let question = egui::Id::new("nodecraft.share.question");
    for (size, scale) in [(Vec2::new(320.0, 240.0), 1.0), (Vec2::new(640.0, 480.0), 2.0), (Vec2::new(1000.0, 700.0), 1.0)] {
        let what = |part: &str| format!("Share, {part}, at {size:?} and {scale}");
        let mut idle = with_draft(app(&Rc::default()));
        idle.sharing.as_mut().unwrap().panel.open = true;
        // An empty canvas behind the panel: only the panel's own controls are looked at.
        idle.canvas = DRAFT;
        let mut h = scaled(idle, size, scale);
        check_open_panels(&h, &what("idle"));
        seen(&mut h, Is::CheckBox, "Keep “Draft” private");
        check_body(&h, &what("idle, scrolled"));

        let mut owner = owner_on(&relay());
        for n in 0..40u8 {
            let id = CanvasId::from_bytes([n + 120; 16]);
            owner.session.dispatch("canvas.create", &json!({"canvas": id, "title": format!("Canvas with a rather long name, number {n}")})).unwrap();
        }
        owner.canvas = CanvasId::from_bytes([120; 16]);
        let mut h = scaled(owner, size, scale);
        for n in 0..40 {
            make(&mut h, &format!("Someone with a rather long name, number {n}"), ["view", "comment", "edit"][n % 3], (n % 2 == 0).then(|| now() + 90_000));
        }
        let people = (0..31).map(|n| nodecraft_sync::Person {
            peer: n + 50,
            name: format!("Someone with a rather long name, number {n}"),
            role: [Role::View, Role::Comment, Role::Edit][n as usize % 3],
            presence: Default::default(),
            link: Some(format!("{n:064x}")),
        });
        cast(h.state_mut(), people.collect());
        h.run_steps(4);
        check_open_panels(&h, &what("live"));
        press(&mut h, "Show everyone");
        check_body(&h, &what("everyone"));
        press(&mut h, "Show all 40");
        seen(&mut h, Is::Button, "New link");
        check_body(&h, &what("every link"));
        press(&mut h, "New link");
        seen(&mut h, Is::Button, "Create and copy link");
        check_body(&h, &what("a new link"));
        press(&mut h, "Cancel");
        press(&mut h, "Show all of the project");
        seen(&mut h, Is::Button, "Copy join link");
        check_body(&h, &what("the join link"));
        let id = sharing(&h).links_now()[0].0.clone();
        for asked in [Question::Revoke { id }, Question::Stop, Question::Take(CanvasId::from_bytes([120; 16]))] {
            h.state_mut().sharing.as_mut().unwrap().question = Some(asked.clone());
            h.run_steps(6);
            // In the smallest window the answers are below the words, a turn of the wheel away.
            let main = if matches!(asked, Question::Stop) {
                "Stop sharing"
            } else if matches!(asked, Question::Take(_)) {
                "Keep it private"
            } else {
                "Revoke link"
            };
            for name in [main, "Cancel"] {
                reach(&mut h, question, name);
                check_question(&h, question, &what(&format!("{asked:?}")));
            }
            h.key_press(egui::Key::Escape);
            h.run_steps(4);
        }
    }
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_links_people_and_private_canvases() {
    use crate::app::appearance::look_tests::save_both;
    let Some(dir) = std::env::var_os("NODECRAFT_SHOTS").map(std::path::PathBuf::from) else { return };
    let size = Vec2::new(1000.0, 1000.0);
    let open = |app: NodeCraftApp, size: Vec2, scale: f32| {
        let builder = Harness::builder().wgpu().with_size(size).with_pixels_per_point(scale).with_max_steps(60);
        let mut h = builder.build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        h.state_mut().sharing.as_mut().unwrap().panel.open = true;
        h.run_steps(8);
        h
    };
    let named = |mut app: NodeCraftApp| {
        app.session.dispatch("canvas.rename", &json!({"canvas": app.canvas, "title": "Storyboard"})).unwrap();
        with_draft(app)
    };
    let mut idle = named(app(&Rc::default()));
    idle.session.dispatch("canvas.set_private", &json!({"canvas": DRAFT, "private": true})).unwrap();
    let sharing = idle.sharing.as_mut().unwrap();
    (sharing.panel.relay, sharing.panel.name, sharing.called) = ("wss://relay.example".into(), "Kim".into(), Some("Kim".into()));
    let mut h = open(idle, size, 2.0);
    save_both(&mut h, &dir, "share-1-before");
    let mut h = open(h.into_state(), Vec2::new(320.0, 240.0), 2.0);
    save_both(&mut h, &dir, "share-7-small-before");

    let mut owner = named(owner_on(&relay()));
    owner.session.dispatch("canvas.set_private", &json!({"canvas": DRAFT, "private": true})).unwrap();
    let mut h = open(owner, size, 2.0);
    save_both(&mut h, &dir, "share-2-first-link");
    let made = [("Ana", "comment", Some(now() + 7 * 86_400)), ("Ben", "edit", Some(now() + 86_400)), ("Studio screen", "view", None)]
        .map(|(name, role, expires)| (name, make(&mut h, name, role, expires).0));
    let canvas = h.state().canvas;
    let person = |peer, name: &str, role| nodecraft_sync::Person {
        peer,
        name: name.into(),
        role,
        presence: nodecraft_sync::Presence { canvas: Some(canvas), ..Default::default() },
        link: made.iter().find(|(link, _)| *link == name).map(|(_, id)| id.clone()),
    };
    cast(h.state_mut(), vec![person(1, "Ana", Role::Comment), person(2, "Ben", Role::Edit), person(3, "Kim, laptop", Role::Owner)]);
    h.state_mut().sharing.as_mut().unwrap().panel.links = Default::default();
    h.run_steps(6);
    save_both(&mut h, &dir, "share-3-links-and-people");
    press(&mut h, "New link");
    save_both(&mut h, &dir, "share-4-another-link");
    press(&mut h, "Cancel");
    press(&mut h, "Remove Ana");
    save_both(&mut h, &dir, "share-5-remove");
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    let at = h.get_by_role_and_label(Is::Button, "Stop sharing").rect().center();
    click_at(&mut h, at);
    save_both(&mut h, &dir, "share-6-stop");
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    h.state_mut().sharing.as_mut().unwrap().question = Some(Question::Take(canvas));
    h.run_steps(6);
    save_both(&mut h, &dir, "share-10-take-out");
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    let mut h = open(h.into_state(), Vec2::new(320.0, 240.0), 2.0);
    save_both(&mut h, &dir, "share-8-small-live");
    let mut app = h.into_state();
    app.sharing.as_mut().unwrap().panel.open = false;
    app.sheet.open = true;
    let builder = Harness::builder().wgpu().with_size(size).with_pixels_per_point(2.0).with_max_steps(60);
    let mut h = builder.build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run_steps(8);
    let more = h.get_by_role_and_label(Is::Button, "Options for Draft").rect().center();
    click_at(&mut h, more);
    save_both(&mut h, &dir, "share-9-canvases");
}

/// Techniques go with the canvas they come from, and a shared canvas that needs a private one is told of.
#[test]
fn techniques_are_listed_with_their_canvas_and_a_card_without_its_technique_is_said() {
    let mut app = with_draft(app(&Rc::default()));
    let (text, swap) = (NodeId::from_bytes([0x63; 16]), NodeId::from_bytes([0x64; 16]));
    let published = CanvasId::from_bytes([0x72; 16]);
    for (id, kind) in [(text, "source.text"), (swap, "text.replace")] {
        app.session.dispatch("node.create", &json!({"canvas": DRAFT, "id": id, "kind": kind, "pos": {"x": 0, "y": 0}})).unwrap();
    }
    app.session.dispatch("node.param_set", &json!({"canvas": DRAFT, "id": swap, "name": "find", "value": {"type": "text", "value": "a"}})).unwrap();
    let wire =
        json!({"id": nodecraft_types::EdgeId::from_bytes([5; 16]), "from": {"node": text, "port": "out"}, "to": {"node": swap, "port": "text"}, "order": 0});
    app.session.dispatch("edge.connect", &json!({"canvas": DRAFT, "edge": wire})).unwrap();
    let publish = json!({"canvas": DRAFT, "published": published, "seed": published, "technique": nodecraft_types::TechniqueId::from_bytes([0x7e; 16]), "name": "Swap",
        "inputs": [{"node": text, "name": "Text"}], "outputs": [{"node": swap, "name": "Result"}]});
    app.session.dispatch("technique.publish", &publish).unwrap();
    let main = app.canvas;
    app.session
        .dispatch("technique.place", &json!({"canvas": main, "id": NodeId::from_bytes([0x66; 16]), "version": published, "pos": {"x": 0, "y": 0}}))
        .unwrap();

    let mut h = window(app, Vec2::new(1000.0, 1100.0));
    h.state_mut().sharing.as_mut().unwrap().panel.open = true;
    h.run_steps(6);
    h.get_by_label("Technique · shared, as “Draft” is");
    assert!(!is_there(&h, "Keep “Swap” private"), "it can't be kept apart from its canvas");
    let keep = seen(&mut h, Is::CheckBox, "Keep “Draft” private").center();
    click_at(&mut h, keep);
    h.get_by_label("Technique · private, as “Draft” is");
    h.get_by_label("1 card on a shared canvas uses a private Technique. Others see the card, but can't open or run it.");
    assert_eq!(h.get_by_label("What others will see").accesskit_node().description().as_deref(), Some("1 of 3"));
}
