//! Publishing a Technique through real pointer and key events: from the card menu, the palette
//! and the Techniques panel, to using it and publishing the next version.
use super::super::appearance::look_tests::{self, Shell};
use super::super::*;
use super::{LABEL, Stage};
use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_types::TechniqueId;

type App = Harness<'static, NodeCraftApp>;

const C: CanvasId = CanvasId::from_bytes([0xc1; 16]);
const PLACE: NodeId = named(1);
const LINE: NodeId = named(2);
const PHOTO: NodeId = named(3);
const SOFT: NodeId = named(4);
const USED: NodeId = named(5);

const fn named(n: u8) -> NodeId {
    NodeId::from_bytes([n; 16])
}

fn png() -> Vec<u8> {
    let mut pixels = Vec::new();
    for y in 0..48u8 {
        for x in 0..64u8 {
            pixels.extend(if y > 30 { [30, 70, 110, 255] } else { [240 - y * 2, 150 + x, 120, 255] });
        }
    }
    nodecraft_media::encode_png(64, 48, &pixels, &Default::default()).unwrap()
}

fn add(app: &mut NodeCraftApp, id: NodeId, kind: &str, title: &str, at: (f32, f32), params: &[(&str, &str)]) {
    let params = params.iter().map(|(name, value)| ((*name).to_owned(), Value::Text((*value).into()))).collect();
    let mut node = app.session.kinds().get(kind).unwrap().instantiate_instance(id, Default::default(), &params).unwrap();
    (node.title, node.pos) = (title.into(), nodecraft_graph::Position { x: at.0, y: at.1 });
    app.session.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
}

fn wire(app: &mut NodeCraftApp, n: u8, from: NodeId, to: NodeId, port: &str) {
    let edge = json!({"id": EdgeId::from_bytes([n; 16]), "from": {"node": from, "port": "out"}, "to": {"node": to, "port": port}, "order": if port == "values" && n > 13 { n - 19 } else { 0 }});
    app.session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
}

/// A place and a photo: the place goes into a greeting, the photo is made softer. All of it runs here.
fn postcard() -> NodeCraftApp {
    let mut project = Project::new(ProjectId::from_bytes([0xaa; 16]), "Untitled").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut session = Session::new(project).unwrap();
    nodecraft_engine::library::install(&mut session, Box::new(nodecraft_engine::library::MemoryLibrary::default())).unwrap();
    let mut app = NodeCraftApp::from_session(session, C).unwrap();
    add(&mut app, PLACE, "source.text", "Place", (0.0, 0.0), &[("text", "Lisbon")]);
    add(&mut app, LINE, "text.template", "Greeting", (360.0, 0.0), &[("template", "Greetings from {{1}}")]);
    add(&mut app, PHOTO, "source.image", "IMG_2041.png", (0.0, 320.0), &[]);
    add(&mut app, SOFT, "image.blur", "Soft photo", (360.0, 320.0), &[]);
    let photo = nodecraft_engine::import::import_media(&mut app.session, &nodecraft_engine::import::Incoming { name: "photo.png", bytes: &png() }).unwrap();
    app.session.dispatch("node.param_set", &json!({"canvas": C, "id": PHOTO, "name": "asset", "value": Value::Media(photo)})).unwrap();
    wire(&mut app, 11, PLACE, LINE, "values");
    wire(&mut app, 12, PHOTO, SOFT, "image");
    app
}

/// A card that makes nothing and leads nowhere.
fn lone() -> NodeCraftApp {
    let mut app = postcard();
    app.session.dispatch("node.remove", &json!({"canvas": C, "id": LINE})).unwrap();
    app
}

/// Ten texts into one: more than fits a small window.
fn letter() -> NodeCraftApp {
    let mut app = postcard();
    let titles = ["Sender", "Street", "Town", "Greeting line", "First thought", "Second thought", "Wish", "Closing", "Name"];
    for (n, title) in (20u8..).zip(titles) {
        add(&mut app, named(n), "source.text", title, (-400.0, f32::from(n - 20) * 200.0), &[("text", "A few words")]);
        wire(&mut app, n, named(n), LINE, "values");
    }
    app
}

fn harness(app: NodeCraftApp) -> App {
    let mut h = Harness::builder()
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(200)
        .with_size(Vec2::new(1200.0, 1000.0))
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    h.key_press(egui::Key::Num1);
    h.run();
    h
}

fn right_click(h: &mut App, id: NodeId) {
    let app = h.state();
    let pos = app.view.rect_to_screen(app.viewport.min, app.navigation.geometry.rects[&id]).min + Vec2::splat(8.0);
    h.hover_at(pos);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }
    h.run_steps(20);
}

fn click(h: &mut App, label: &str) {
    let found = |h: &App| h.query_all_by_role_and_label(Role::Button, label).count();
    assert!(found(h) > 0, "no “{label}”; notice: {:?}", h.state().notice);
    h.get_all_by_role_and_label(Role::Button, label).next().unwrap().scroll_to_me();
    h.run_steps(12);
    h.get_all_by_role_and_label(Role::Button, label).next().unwrap().click();
    h.run_steps(20);
}

/// Types `text` over what the panel's field named `label` holds.
fn retype(h: &mut App, label: &str, text: &str) {
    h.get_by_role_and_label(Role::TextInput, label).scroll_to_me();
    h.run_steps(12);
    h.get_by_role_and_label(Role::TextInput, label).click();
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(2);
    h.event(egui::Event::Text(text.into()));
    h.run_steps(8);
}

fn has(h: &App, role: Role, label: &str) -> bool {
    h.query_all_by_role_and_label(role, label).next().is_some()
}

fn says(h: &App, words: &str) -> bool {
    h.query_all_by(|node| [node.label(), node.value()].into_iter().flatten().any(|said| said.contains(words))).next().is_some()
}

fn value(h: &App, label: &str) -> String {
    h.get_by_role_and_label(Role::TextInput, label).value().unwrap_or_default()
}

/// Selects the cards, and opens the panel from the menu of one of them.
fn open_from_menu(h: &mut App, cards: &[NodeId]) {
    h.state_mut().selection.replace(cards.iter().copied().collect());
    h.run_steps(4);
    right_click(h, cards[0]);
    click(h, LABEL);
    assert!(h.state().publishing.is_some(), "{:?}", h.state().notice);
}

fn versions(h: &App) -> Vec<(TechniqueId, u32, String, CanvasId)> {
    let canvases = h.state().session.document().canvases().values();
    let mut all: Vec<_> = canvases.filter_map(|canvas| canvas.technique_info().map(|info| (info.id, info.version, info.name.clone(), canvas.id()))).collect();
    all.sort_by_key(|(_, version, ..)| *version);
    all
}

fn uses(h: &App) -> Vec<Node> {
    let app = h.state();
    app.session.document().canvases()[&app.canvas].nodes().values().filter(|node| node.kind == nodecraft_nodes::technique::ID).cloned().collect()
}

#[test]
fn a_selection_is_published_as_the_panel_fills_it_in_and_then_used() {
    let mut h = harness(postcard());
    let before = h.state().session.revision();
    open_from_menu(&mut h, &[LINE, PLACE, PHOTO, SOFT]);
    assert_eq!(h.query_all_by_role_and_label(Role::TextInput, "Input name").filter_map(|field| field.value()).collect::<Vec<_>>(), ["Place", "Image"]);
    assert_eq!(h.query_all_by_role_and_label(Role::TextInput, "Output name").filter_map(|field| field.value()).collect::<Vec<_>>(), ["Greeting", "Soft photo"]);
    assert!(says(&h, "for example “Lisbon”"), "the example is what is on the card");
    assert!(says(&h, "Each use: 2 jobs"), "what one use does stands beside Publish");
    assert_eq!(h.state().session.revision(), before, "looking changes nothing");
    click(&mut h, "Publish");
    let published = versions(&h);
    assert_eq!(published.len(), 1, "{:?}", h.state().notice);
    assert!(has(&h, Role::Window, "Published"));
    assert!(says(&h, "listed under Techniques"), "it says where it went");
    click(&mut h, "Use it here");
    assert!(h.state().publishing.is_none());
    let placed = uses(&h);
    assert_eq!(placed.len(), 1);
    assert_eq!(nodecraft_nodes::technique::interface(&placed[0]).unwrap().canvas, published[0].3);
    assert!(h.state().selection.contains(placed[0].id));
}

#[test]
fn a_published_technique_opens_as_an_app_at_once() {
    let mut h = harness(postcard());
    open_from_menu(&mut h, &[PLACE, LINE]);
    click(&mut h, "Say what Place is for");
    retype(&mut h, "What Place is for", "Where the card is sent from");
    click(&mut h, "Publish");
    click(&mut h, "Open as app");
    assert!(h.state().app_mode.is_some(), "{:?}", h.state().notice);
    assert!(says(&h, "Where the card is sent from"), "the form says what the input is for");
}

#[test]
fn a_problem_stands_at_its_field_and_goes_when_it_is_fixed() {
    let mut h = harness(postcard());
    open_from_menu(&mut h, &[PLACE, LINE]);
    retype(&mut h, "Input name", "Greeting");
    assert!(h.get_by_role_and_label(Role::Button, "Publish").accesskit_node().is_disabled());
    assert!(says(&h, "1 thing to fix"));
    let field = h.get_by_role_and_label(Role::TextInput, "Output name");
    assert!(field.accesskit_node().data().description().is_some_and(|why| why.contains("Greeting")), "the later of the two says why");
    click(&mut h, "Publish");
    assert!(versions(&h).is_empty());
    retype(&mut h, "Input name", "Town");
    assert!(says(&h, "Each use: 1 job"));
    click(&mut h, "Publish");
    assert_eq!(versions(&h).len(), 1);
}

#[test]
fn what_one_use_costs_is_said_as_far_as_it_is_known() {
    let said = |jobs: serde_json::Value, price: serde_json::Value| {
        let found = json!({"issues": [], "nodes": [], "jobs": jobs, "price": price, "version": 1, "since": null, "changes": [], "uses": []});
        super::each_use(&serde_json::from_value(found).unwrap())
    };
    let usd = json!({"USD": {"currency": "USD", "micros": 120_000, "text": "$0.12"}});
    let priced = said(json!(3), json!({"totals": usd, "complete": true, "up_to": false}));
    assert!(priced.starts_with("Each use: 3 jobs · ") && priced.contains("$0.12"), "{priced}");
    let partly = said(json!(3), json!({"totals": usd, "complete": false, "up_to": false}));
    assert_ne!(partly, priced, "a part of the price isn't given as all of it");
    assert_eq!(said(json!(1), json!(null)), "Each use: 1 job");
    assert_eq!(said(json!(null), json!(null)), "");
}

#[test]
fn inputs_outputs_and_settings_are_taken_out_and_put_back() {
    let mut h = harness(postcard());
    open_from_menu(&mut h, &[PLACE, LINE, PHOTO, SOFT]);
    retype(&mut h, "Name", "Postcard");
    click(&mut h, "Take out Soft photo");
    assert!(says(&h, "None of the outputs is made from it"), "the photo leads nowhere now");
    assert!(says(&h, "Each use: 1 job"));
    click(&mut h, "Add an output");
    click(&mut h, "Soft photo");
    assert!(says(&h, "Each use: 2 jobs"));
    click(&mut h, "Take out Place");
    assert!(!says(&h, "for example “Lisbon”"));
    click(&mut h, "Add a setting");
    click(&mut h, "Soft photo");
    click(&mut h, "Strength");
    assert_eq!(value(&h, "Setting name"), "Strength");
    click(&mut h, "Publish");
    let app = h.state_mut();
    let canvas = versions_of(app)[0];
    app.session.dispatch("technique.place", &json!({"canvas": C, "version": canvas, "id": USED, "pos": {"x": 900.0, "y": 0.0}})).unwrap();
    let node = &app.session.document().canvases()[&C].nodes()[&USED];
    assert_eq!(node.inputs.iter().map(|port| port.name.as_str()).collect::<Vec<_>>(), ["image"]);
    assert_eq!(node.outputs.len(), 2);
}

fn versions_of(app: &NodeCraftApp) -> Vec<CanvasId> {
    app.session.document().canvases().values().filter(|canvas| canvas.technique_info().is_some()).map(Canvas::id).collect()
}

/// Publishes the greeting as version 1, uses it once with a wire into it, and opens the next version.
fn with_a_use(h: &mut App) {
    h.state_mut().selection.replace([PLACE, LINE].into_iter().collect());
    h.state_mut().publish_selection(None);
    h.run_steps(8);
    retype(h, "Name", "Greeting card");
    click(h, "Publish");
    click(h, "Done");
    let version = versions(h)[0].3;
    let app = h.state_mut();
    app.session.dispatch("technique.place", &json!({"canvas": C, "version": version, "id": USED, "pos": {"x": 760.0, "y": 0.0}})).unwrap();
    add(app, named(6), "source.text", "Town", (380.0, 180.0), &[("text", "Porto")]);
    wire(app, 13, named(6), USED, "place");
    h.run();
}

#[test]
fn the_next_version_starts_from_the_last_and_upgrades_what_uses_it() {
    let mut h = harness(postcard());
    with_a_use(&mut h);
    right_click(&mut h, LINE);
    click(&mut h, "Publish new version…");
    assert!(has(&h, Role::Window, "Publish new version"));
    assert_eq!(value(&h, "Name"), "Greeting card");
    assert!(says(&h, "Nothing has changed"));
    assert!(says(&h, "1 card uses this Technique"));
    retype(&mut h, "Input name", "Town");
    assert!(says(&h, "Place") && !says(&h, "Nothing has changed"));
    click(&mut h, "Publish version 2");
    assert_eq!(versions(&h).iter().map(|version| version.1).collect::<Vec<_>>(), [1, 2]);
    assert!(says(&h, "1 card runs an older version"));
    click(&mut h, "Upgrade 1 card");
    assert!(says(&h, "1 card runs version 2 now"), "{:?}", h.state().notice);
    let canvas = &h.state().session.document().canvases()[&C];
    let node = &canvas.nodes()[&USED];
    assert_eq!(nodecraft_nodes::technique::interface(node).unwrap().version, 2);
    assert!(canvas.edges().values().any(|edge| edge.to.node == USED), "the wire is still there under the new name");
}

#[test]
fn taking_out_an_input_that_is_in_use_is_warned_about() {
    let mut h = harness(postcard());
    with_a_use(&mut h);
    crate::app::topbar_tests::open_entry(&mut h, "Techniques");
    h.run();
    click(&mut h, "Publish new version…");
    click(&mut h, "Take out Place");
    let Some(publishing) = &h.state().publishing else { panic!("the panel is open") };
    let Stage::Fill(form) = &publishing.stage else { panic!("it is being filled in") };
    let lost = form.found().unwrap().changes.iter().find(|change| change.affected > 0).unwrap();
    assert!(says(&h, &lost.message), "{lost:?}");
}

#[test]
fn the_palette_and_the_techniques_panel_open_it_for_the_whole_canvas() {
    let mut h = harness(postcard());
    crate::app::topbar_tests::open_entry(&mut h, "Techniques");
    h.run();
    assert!(says(&h, "A Technique packs wired cards into one"), "the empty list says what it is");
    click(&mut h, LABEL);
    assert_eq!(h.query_all_by_role_and_label(Role::TextInput, "Input name").count(), 2);
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.state().publishing.is_none(), "Escape closes it");
    assert!(h.state().library.open, "and leaves the panel it came from");
    let viewport = h.state().viewport;
    h.state_mut().library.open = false;
    h.state_mut().open_palette_in_middle(viewport);
    h.run();
    h.event(egui::Event::Text("publish".into()));
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert!(h.state().publishing.is_some(), "{:?}", h.state().notice);
}

#[test]
fn it_fits_the_window_and_escape_closes_it_at_every_size() {
    for size in [Vec2::new(1000.0, 700.0), Vec2::new(640.0, 400.0)] {
        for app in [postcard(), letter()] {
            let mut h = Harness::builder().with_max_steps(200).with_size(size).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
            h.run();
            h.state_mut().publish_canvas(None);
            h.run();
            crate::app::panel_check::check_open_panels(&h, &format!("Publish as Technique at {size}"));
            click(&mut h, "Publish");
            assert!(has(&h, Role::Window, "Published"));
            crate::app::panel_check::check_open_panels(&h, &format!("Published at {size}"));
            h.key_press(egui::Key::Escape);
            h.run();
            assert!(h.state().publishing.is_none());
        }
    }
}

#[test]
fn a_canvas_with_nothing_to_publish_says_so() {
    let mut project = Project::new(ProjectId::from_bytes([0xab; 16]), "Empty").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut h = harness(NodeCraftApp::from_session(Session::new(project).unwrap(), C).unwrap());
    crate::app::topbar_tests::open_entry(&mut h, "Techniques");
    h.run();
    assert!(h.get_by_role_and_label(Role::Button, LABEL).accesskit_node().is_disabled());
}

#[test]
fn a_deleted_card_leaves_the_draft() {
    let mut h = harness(postcard());
    open_from_menu(&mut h, &[PLACE, LINE, PHOTO, SOFT]);
    h.state_mut().session.dispatch("node.remove", &json!({"canvas": C, "id": SOFT})).unwrap();
    h.run_steps(8);
    assert_eq!(h.query_all_by_role_and_label(Role::TextInput, "Output name").count(), 1);
    assert!(says(&h, "Each use: 1 job"));
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_publishing() {
    let open = |cards: &'static [NodeId]| {
        move |h: &mut Shell| {
            h.key_press(egui::Key::Num1);
            h.run_steps(20);
            h.state_mut().selection.replace(cards.iter().copied().collect());
            h.state_mut().publish_selection(None);
            settle(h);
        }
    };
    const ALL: &[NodeId] = &[LINE, PLACE, PHOTO, SOFT];
    look_tests::at_every_size("publish", postcard, (Role::Window, "Publish as Technique"), open(ALL));
    look_tests::at_every_size("publish-one", postcard, (Role::Window, "Publish as Technique"), open(&[SOFT]));
    look_tests::at_every_size("publish-lone", lone, (Role::Window, "Publish as Technique"), open(&[PLACE]));
    look_tests::at_every_size("publish-ten", letter, (Role::Window, "Publish as Technique"), open(&[LINE]));
    look_tests::at_every_size("publish-wrong", postcard, (Role::Window, "Publish as Technique"), |h| {
        open(ALL)(h);
        retype(h, "Name", "");
        let field = h.query_all_by_role_and_label(Role::TextInput, "Output name").next().unwrap();
        field.scroll_to_me();
        h.run_steps(12);
        h.query_all_by_role_and_label(Role::TextInput, "Output name").next().unwrap().click();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text("Place".into()));
        h.run_steps(8);
        h.get_by_role_and_label(Role::Button, "Take out Image").hover();
        h.run_steps(8);
    });
    look_tests::at_every_size("published", postcard, (Role::Window, "Published"), |h| {
        open(ALL)(h);
        click(h, "Publish");
        settle(h);
    });
    let next = |h: &mut Shell| {
        h.key_press(egui::Key::Num1);
        h.run_steps(20);
        with_a_use(h);
        crate::app::topbar_tests::open_entry(h, "Techniques");
        h.run_steps(12);
        click(h, "Publish new version…");
        click(h, "Take out Place");
        h.state_mut().library.open = false;
        settle(h);
    };
    look_tests::at_every_size("publish-next", postcard, (Role::Window, "Publish new version"), next);
    look_tests::at_every_size("publish-menu", postcard, (Role::Window, "Publish as Technique"), |h| {
        open(ALL)(h);
        click(h, "Add a setting");
        click(h, "Soft photo");
    });
    look_tests::at_every_size("card-menu-publish", postcard, (Role::Window, "Shared parameters"), |h| {
        with_a_use(h);
        h.key_press(egui::Key::Num1);
        h.run_steps(20);
        right_click(h, PLACE);
    });
    look_tests::at_every_size("published-next", postcard, (Role::Window, "Published"), |h| {
        next(h);
        click(h, "Publish version 2");
        settle(h);
    });
    look_tests::at_every_size("publish-from", postcard, (Role::Button, LABEL), |h| {
        with_a_use(h);
        crate::app::topbar_tests::open_entry(h, "Techniques");
        settle(h);
    });
    // The interface at twice its size, in a window of a laptop.
    let mut h = look_tests::shell(postcard(), Vec2::new(1280.0, 720.0), ThemeKind::Dark);
    h.state_mut().session.dispatch("view.ui_scale.set", &json!({"percent": 200})).unwrap();
    h.run_steps(20);
    h.state_mut().publish_canvas(None);
    settle(&mut h);
    assert!(has(&h, Role::Window, "Publish as Technique"));
    if let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") {
        look_tests::save_both(&mut h, std::path::Path::new(&folder), "publish-200");
    }
}

/// Lets what is decoded on another thread arrive.
fn settle(h: &mut App) {
    for _ in 0..20 {
        h.run_steps(2);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
