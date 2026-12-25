//! Publishing a Technique through real pointer and key events: from the card menu, the palette
//! and the Techniques panel, to using it and publishing the next version.
use super::super::appearance::look_tests::{self, Shell};
use super::super::*;
use super::{LABEL, LISTS, Stage};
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
    crate::app::tests::cards_done(&mut h);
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

/// Opens the panel for all of the open canvas with `name` typed in it, for tests of what must not lose that.
pub(in crate::app) fn fill_in(app: &mut NodeCraftApp, name: &str) {
    assert!(app.publish_canvas(None), "{:?}", app.notice);
    let Some(super::Publishing { stage: Stage::Fill(form), .. }) = &mut app.publishing else { panic!("the panel is being filled in") };
    form.of.name = name.into();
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
    use nodecraft_engine::technique_cmds::{TechniqueCheck, TechniquePrice};
    let usd = nodecraft_types::Money { currency: "USD".to_owned().try_into().unwrap(), micros: 120_000 };
    let said = |jobs, complete: Option<bool>| {
        let price = complete.map(|complete| TechniquePrice { totals: vec![usd], complete, up_to: false });
        super::each_use(&TechniqueCheck { jobs, price, ..Default::default() })
    };
    assert_eq!(said(Some(3), Some(true))[0], "Each use: 3 jobs · 0.12 USD");
    assert_eq!(said(Some(3), Some(false))[0], "Each use: 3 jobs · 0.12 USD so far", "a part of the price isn't given as all of it");
    assert_eq!(said(Some(1), None)[0], "Each use: 1 job");
    assert_eq!(said(None, None)[0], "");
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

/// The Techniques panel stands in the dock. Beside the canvas it stays while its canvas is published;
/// where the dock has the whole window the later panel does, and nothing typed goes when another opens.
#[test]
fn it_takes_the_place_of_the_dock_in_a_small_window() {
    for (size, percent, stays) in [(Vec2::new(1200.0, 800.0), 100, true), (Vec2::new(640.0, 400.0), 100, false), (Vec2::new(1280.0, 720.0), 200, false)] {
        let mut h = Harness::builder().with_max_steps(200).with_size(size).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), postcard());
        h.state_mut().session.dispatch("view.ui_scale.set", &json!({"percent": percent})).unwrap();
        h.run();
        h.state_mut().library.open = true;
        h.run();
        click(&mut h, LABEL);
        assert!(has(&h, Role::Window, "Publish as Technique"), "{size}");
        assert_eq!(h.state().library.open, stays, "{size}");
        crate::app::panel_check::check_open_panels(&h, &format!("From the Techniques panel at {size}, {percent} %"));
        retype(&mut h, "Name", "Postcard");
        h.state_mut().keys.open = true;
        h.run();
        assert!(has(&h, Role::Window, "Publish as Technique"), "{size}: the draft is kept");
        if !stays {
            // The first leaves the field, the second is meant for what lies over the draft.
            h.key_press(egui::Key::Escape);
            h.run();
            h.key_press(egui::Key::Escape);
            h.run();
        }
        h.state_mut().keys.open = false;
        h.run();
        assert_eq!(value(&h, "Name"), "Postcard", "{size}");
    }
}

/// With the interface at twice its size the price of a use is said whole: the number of jobs goes
/// first, then the button that does what the header's does.
#[test]
fn what_a_use_costs_is_said_whole_in_the_smallest_window() {
    let cases = [
        ("0.04 USD", 100, "Each use: 1 job · 0.04 USD", true),
        ("0.04 USD", 200, "Each use: 0.04 USD", true),
        ("12345.67 USD", 200, "Each use: 1 job · 12345.67 USD", false),
    ];
    for (price, percent, words, cancel) in cases {
        let mut h = Harness::builder()
            .with_max_steps(200)
            .with_size(Vec2::new(640.0, 400.0))
            .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), painting_for(price));
        h.state_mut().session.dispatch("view.ui_scale.set", &json!({"percent": percent})).unwrap();
        h.run();
        h.state_mut().publish_canvas(None);
        h.run();
        let label = h.get_by_label(words).rect();
        assert_eq!(has(&h, Role::Button, "Cancel"), cancel, "{price} at {percent} %");
        let next = h.get_by_role_and_label(Role::Button, if cancel { "Cancel" } else { "Publish" }).rect();
        assert!(label.right() < next.left(), "{percent} %: {label:?} {next:?}");
        let whole = h.ctx.fonts_mut(|fonts| fonts.layout_no_wrap(words.into(), egui::FontId::proportional(12.0), Default::default()).size().x);
        assert!(label.width() > whole * 0.9, "{price} at {percent} %: {label:?} is cut off");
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

/// Publishes the greeting under `name`, as the panel does.
fn publish_as(h: &mut App, name: &str) -> (TechniqueId, CanvasId) {
    h.state_mut().selection.replace([PLACE, LINE].into_iter().collect());
    h.state_mut().publish_selection(None);
    h.run_steps(8);
    retype(h, "Name", name);
    click(h, "Publish");
    click(h, "Done");
    let made = versions(h).into_iter().find(|version| version.2 == name).unwrap();
    (made.0, made.3)
}

fn publish_as_says(h: &App) -> String {
    h.get_by_role_and_label(Role::ComboBox, "Publish as").value().unwrap_or_default()
}

/// Chooses `row` in "Publish as".
fn choose_as(h: &mut App, row: &str) {
    h.get_by_role_and_label(Role::ComboBox, "Publish as").scroll_to_me();
    h.run_steps(12);
    h.get_by_role_and_label(Role::ComboBox, "Publish as").click();
    h.run_steps(12);
    h.get_by_role_and_label(Role::RadioButton, row).click();
    h.run_steps(20);
}

#[test]
fn what_was_typed_stays_when_something_else_is_published_as() {
    let mut h = harness(postcard());
    with_a_use(&mut h);
    open_from_menu(&mut h, &[PLACE, LINE, PHOTO, SOFT]);
    retype(&mut h, "Name", "Postcard");
    h.query_all_by_role_and_label(Role::TextInput, "Input name").next().unwrap().click();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.event(egui::Event::Text("Town".into()));
    h.run_steps(8);
    click(&mut h, "Take out Soft photo");
    let inputs = |h: &App| h.query_all_by_role_and_label(Role::TextInput, "Input name").filter_map(|field| field.value()).collect::<Vec<_>>();
    let outputs = |h: &App| h.query_all_by_role_and_label(Role::TextInput, "Output name").filter_map(|field| field.value()).collect::<Vec<_>>();
    assert_eq!((inputs(&h), outputs(&h)), (vec!["Town".to_owned(), "Image".into()], vec!["Greeting".to_owned()]));
    // To look at the choice and take the one that is chosen already is no change.
    choose_as(&mut h, "A new Technique");
    assert_eq!((value(&h, "Name").as_str(), inputs(&h).len(), outputs(&h).len()), ("Postcard", 2, 1));
    // The next version of the other one has its own rows, with what was typed about them.
    choose_as(&mut h, "Version 2 of “Greeting card”");
    assert_eq!((value(&h, "Name"), inputs(&h), outputs(&h)), ("Postcard".into(), vec!["Town".to_owned()], vec!["Greeting".to_owned()]));
    assert!(says(&h, "The input “Place” is called “Town” now. Its wires stay."), "it is still the same input");
    choose_as(&mut h, "A new Technique");
    assert_eq!((value(&h, "Name").as_str(), inputs(&h), outputs(&h)), ("Postcard", vec!["Town".to_owned(), "Image".into()], vec!["Greeting".to_owned()]));
    // Asked for again it comes to the front as it is; for something else it asks to be finished first.
    crate::app::topbar_tests::open_entry(&mut h, "Techniques");
    h.run_steps(12);
    click(&mut h, LABEL);
    assert_eq!(value(&h, "Name"), "Postcard");
    assert_eq!(h.ctx.top_layer_id(), Some(crate::floating::layer(egui::Id::new("nodecraft.publish_technique"))));
    click(&mut h, "Publish new version…");
    assert_eq!(value(&h, "Name"), "Postcard");
    assert!(h.state().notice.as_deref().is_some_and(|notice| notice.contains("this one first")), "{:?}", h.state().notice);
}

#[test]
fn every_technique_of_a_canvas_is_named_and_numbered_as_it_will_be() {
    let mut h = harness(postcard());
    let made: Vec<_> = ["Ant", "Bee", "Cat", "Dog", "Eel", "Fox"].map(|name| publish_as(&mut h, name)).into();
    let last = made[5];
    assert!(h.state_mut().open_publishing(C, Vec::new(), Some(last.0)));
    h.run_steps(8);
    assert_eq!(publish_as_says(&h), "Version 2 of “Fox”");
    choose_as(&mut h, "A new Technique");
    choose_as(&mut h, "Version 2 of “Fox”");
    click(&mut h, "Publish version 2");
    click(&mut h, "Done");
    // The number of a version that was removed isn't given to another.
    let second = versions(&h).into_iter().find(|version| version.0 == last.0 && version.1 == 2).unwrap().3;
    h.state_mut().session.dispatch("technique.remove", &json!({"canvas": second})).unwrap();
    assert!(h.state_mut().open_publishing(C, Vec::new(), Some(last.0)));
    h.run_steps(8);
    assert_eq!(publish_as_says(&h), "Version 3 of “Fox”");
    assert!(has(&h, Role::Button, "Publish version 3"));
}

#[test]
fn a_card_that_comes_back_has_its_row_back() {
    let mut h = harness(postcard());
    with_a_use(&mut h);
    let technique = versions(&h)[0].0;
    assert!(h.state_mut().open_publishing(C, Vec::new(), Some(technique)));
    h.run_steps(8);
    retype(&mut h, "Input name", "Town");
    h.state_mut().session.dispatch("node.remove", &json!({"canvas": C, "id": PLACE})).unwrap();
    h.run_steps(8);
    assert!(says(&h, "This canvas no longer has “Place” of version 1. Version 2 would be without it."));
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.run_steps(8);
    assert_eq!(value(&h, "Input name"), "Town");
    assert!(!says(&h, "no longer has") && says(&h, "The input “Place” is called “Town” now. Its wires stay."), "it is the same input as before");
    // One that was gone when the panel opened is there too once it is back.
    h.key_press(egui::Key::Escape);
    h.run();
    h.state_mut().session.dispatch("node.remove", &json!({"canvas": C, "id": PLACE})).unwrap();
    assert!(h.state_mut().open_publishing(C, Vec::new(), Some(technique)));
    h.run_steps(8);
    assert!(!has(&h, Role::TextInput, "Input name"));
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.run_steps(8);
    assert_eq!(value(&h, "Input name"), "Place");
    assert!(says(&h, "Nothing has changed."));
}

#[test]
fn deleted_cards_do_not_turn_the_selection_into_the_whole_canvas() {
    let mut h = harness(postcard());
    with_a_use(&mut h);
    open_from_menu(&mut h, &[SOFT, PHOTO]);
    let remove = |h: &mut App, id: NodeId| {
        h.state_mut().session.dispatch("node.remove", &json!({"canvas": C, "id": id})).unwrap();
        h.run_steps(8);
    };
    remove(&mut h, PHOTO);
    choose_as(&mut h, "Version 2 of “Greeting card”");
    assert_eq!(value(&h, "Output name"), "Greeting");
    choose_as(&mut h, "A new Technique");
    assert_eq!(value(&h, "Output name"), "Soft photo", "what is left of the selection");
    remove(&mut h, SOFT);
    assert!(!has(&h, Role::TextInput, "Output name"));
    choose_as(&mut h, "Version 2 of “Greeting card”");
    choose_as(&mut h, "A new Technique");
    assert!(says(&h, "The cards you selected are gone."));
    assert_eq!(value(&h, "Output name"), "Greeting", "it is still about the next version");
}

#[test]
fn the_library_is_offered_for_what_it_can_keep() {
    let mut h = harness(postcard());
    open_from_menu(&mut h, &[PLACE, LINE, PHOTO, SOFT]);
    click(&mut h, "Publish");
    assert!(h.get_by_role_and_label(Role::Button, "Add to library").accesskit_node().is_disabled());
    assert!(says(&h, "can't go in the library yet"), "it says why before anyone tries");
    click(&mut h, "Done");
    open_from_menu(&mut h, &[PLACE, LINE]);
    click(&mut h, "Publish");
    click(&mut h, "Add to library");
    assert!(says(&h, "Kept in your library"), "{:?}", h.state().notice);
}

/// The rows named `what`, as they are typed.
fn rows(h: &App, what: &str) -> Vec<String> {
    h.query_all_by_role_and_label(Role::TextInput, &format!("{what} name")).filter_map(|field| field.value()).collect()
}

/// The keys the panel would publish with: of the inputs, the outputs and the settings.
fn keys(h: &App) -> [Vec<Option<String>>; 3] {
    let Some(super::Publishing { stage: Stage::Fill(form), .. }) = &h.state().publishing else { panic!("the panel is being filled in") };
    let draft = form.draft();
    let ports = |ports: Vec<super::TechniqueDraftPort>| ports.into_iter().map(|port| port.key).collect::<Vec<_>>();
    [ports(draft.inputs), ports(draft.outputs), draft.params.into_iter().map(|param| param.key).collect()]
}

fn key(name: &str) -> Vec<Option<String>> {
    vec![Some(name.to_owned())]
}

/// Publishes the greeting with a setting, and opens its next version from the photo, which has
/// nothing to do with it.
fn next_from_another_card(h: &mut App) {
    open_from_menu(h, &[PLACE, LINE]);
    retype(h, "Name", "Greeting card");
    click(h, "Add a setting");
    click(h, "Template");
    click(h, "Publish");
    click(h, "Done");
    h.state_mut().selection.replace([SOFT].into_iter().collect());
    h.run_steps(4);
    right_click(h, SOFT);
    click(h, "Publish new version…");
    assert_eq!((rows(h, "Input"), rows(h, "Output"), rows(h, "Setting")), (vec!["Place".into()], vec!["Greeting".into()], vec!["Template".into()]));
    assert_eq!(keys(h), [key("place"), key("greeting"), key("template")]);
}

const NEXT: &str = "Version 2 of “Greeting card”";
const NEW: &str = "A new Technique";

#[test]
fn rows_typed_in_come_back_from_a_draft_that_does_not_offer_them() {
    let mut h = harness(postcard());
    next_from_another_card(&mut h);
    retype(&mut h, "Input name", "Town");
    click(&mut h, "Say what Town is for");
    retype(&mut h, "What Town is for", "Where it is sent from");
    retype(&mut h, "Output name", "Words");
    retype(&mut h, "Setting name", "Wording");
    // Three times there and back: a new one is about the photo alone.
    for _ in 0..3 {
        choose_as(&mut h, NEW);
        assert_eq!((rows(&h, "Input"), rows(&h, "Output"), rows(&h, "Setting")), (vec!["Image".into()], vec!["Soft photo".into()], vec![]));
        choose_as(&mut h, NEXT);
        assert_eq!((rows(&h, "Input"), rows(&h, "Output"), rows(&h, "Setting")), (vec!["Town".into()], vec!["Words".into()], vec!["Wording".into()]));
        assert_eq!(keys(&h), [key("place"), key("greeting"), key("template")]);
        assert_eq!(value(&h, "What Town is for"), "Where it is sent from");
    }
    assert!(says(&h, "The input “Place” is called “Town” now. Its wires stay."));
    // What a person takes out stays out, wherever they looked in between, and is put back as it was.
    click(&mut h, "Take out Town");
    click(&mut h, "Take out Wording");
    choose_as(&mut h, NEW);
    choose_as(&mut h, NEXT);
    assert_eq!((rows(&h, "Input").len(), rows(&h, "Output"), rows(&h, "Setting").len()), (0, vec!["Words".into()], 0));
    click(&mut h, "Add an input");
    click(&mut h, "Place");
    click(&mut h, "Add a setting");
    click(&mut h, "Template");
    assert_eq!((rows(&h, "Input"), rows(&h, "Setting")), (vec!["Town".into()], vec!["Wording".into()]));
    assert_eq!(keys(&h), [key("place"), key("greeting"), key("template")]);
    choose_as(&mut h, NEW);
    choose_as(&mut h, NEXT);
    assert_eq!((rows(&h, "Input"), rows(&h, "Setting")), (vec!["Town".into()], vec!["Wording".into()]), "it isn't taken out any more");
    click(&mut h, "Publish version 2");
    assert_eq!(versions(&h).len(), 2, "{:?}", h.state().notice);
}

#[test]
fn a_row_set_aside_is_not_a_change_of_the_draft_that_lacks_it() {
    let mut h = harness(postcard());
    next_from_another_card(&mut h);
    retype(&mut h, "Input name", "Town");
    let edited = |h: &App| {
        let Some(super::Publishing { stage: Stage::Fill(form), .. }) = &h.state().publishing else { panic!("the panel is being filled in") };
        form.edited()
    };
    assert!(edited(&h));
    choose_as(&mut h, NEW);
    assert!(!edited(&h), "nobody changed or took out anything of this one");
    click(&mut h, "Take out Image");
    assert!(edited(&h));
}

#[test]
fn cards_deleted_and_undone_between_two_drafts_have_their_rows_back() {
    let mut h = harness(postcard());
    next_from_another_card(&mut h);
    retype(&mut h, "Input name", "Town");
    let remove = |h: &mut App, id: NodeId| {
        h.state_mut().session.dispatch("node.remove", &json!({"canvas": C, "id": id})).unwrap();
        h.run_steps(8);
    };
    let undo = |h: &mut App| {
        h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
        h.run_steps(8);
    };
    // Deleted here, back while a new one is looked at, which has no such row.
    remove(&mut h, PLACE);
    remove(&mut h, LINE);
    assert_eq!((rows(&h, "Input").len(), rows(&h, "Output").len(), rows(&h, "Setting").len()), (0, 0, 0));
    choose_as(&mut h, NEW);
    undo(&mut h);
    undo(&mut h);
    assert_eq!(
        (rows(&h, "Input"), rows(&h, "Output"), rows(&h, "Setting").len()),
        (vec!["Image".into()], vec!["Soft photo".into()], 0),
        "nothing of the other one slips in"
    );
    choose_as(&mut h, NEXT);
    assert_eq!((rows(&h, "Input"), rows(&h, "Output"), rows(&h, "Setting")), (vec!["Town".into()], vec!["Greeting".into()], vec!["Template".into()]));
    assert_eq!(keys(&h), [key("place"), key("greeting"), key("template")]);
    // Set aside there, deleted, and back once this one is looked at again.
    choose_as(&mut h, NEW);
    remove(&mut h, PLACE);
    choose_as(&mut h, NEXT);
    assert_eq!(rows(&h, "Input").len(), 0);
    undo(&mut h);
    assert_eq!((rows(&h, "Input"), keys(&h)), (vec!["Town".into()], [key("place"), key("greeting"), key("template")]));
    // One that was taken out isn't put back by its card.
    click(&mut h, "Take out Town");
    remove(&mut h, PLACE);
    undo(&mut h);
    assert_eq!(rows(&h, "Input").len(), 0);
}

/// Publishes the greeting with an input and a setting that a person named and described, and opens its
/// next version, whose rows have those names. A new Technique calls them after the card.
fn next_of_one_with_words(h: &mut App) {
    open_from_menu(h, &[PLACE, LINE]);
    retype(h, "Name", "Greeting card");
    retype(h, "Input name", "Town");
    click(h, "Say what Town is for");
    retype(h, "What Town is for", "Where it is sent from");
    click(h, "Add a setting");
    click(h, "Template");
    retype(h, "Setting name", "Wording");
    click(h, "Publish");
    click(h, "Done");
    h.state_mut().selection.replace([PLACE, LINE].into_iter().collect());
    h.run_steps(4);
    right_click(h, PLACE);
    click(h, "Publish new version…");
    its_own_words(h);
}

/// The next version has the words of the last one, nobody having typed others.
fn its_own_words(h: &App) {
    assert_eq!((rows(h, "Input"), rows(h, "Setting")), (vec!["Town".into()], vec!["Wording".into()]));
    assert_eq!(value(h, "What Town is for"), "Where it is sent from");
    assert_eq!(keys(h), [key("town"), key("greeting"), key("wording")]);
}

#[test]
fn a_row_taken_out_of_one_draft_is_put_back_in_another_with_its_own_words() {
    let mut h = harness(postcard());
    next_of_one_with_words(&mut h);
    choose_as(&mut h, NEW);
    assert_eq!((rows(&h, "Input"), rows(&h, "Setting").len()), (vec!["Place".into()], 0));
    click(&mut h, "Take out Place");
    choose_as(&mut h, NEXT);
    assert_eq!(rows(&h, "Input").len(), 0, "what a person takes out stays out");
    click(&mut h, "Add an input");
    click(&mut h, "Place");
    its_own_words(&h);
    // The other way round, a new one goes by the card.
    click(&mut h, "Take out Town");
    choose_as(&mut h, NEW);
    click(&mut h, "Add an input");
    click(&mut h, "Place");
    assert_eq!((rows(&h, "Input"), value(&h, "What Place is for")), (vec!["Place".into()], String::new()));
}

#[test]
fn a_row_whose_card_was_deleted_in_one_draft_is_back_in_another_with_its_own_words() {
    let mut h = harness(postcard());
    next_of_one_with_words(&mut h);
    let remove = |h: &mut App| {
        h.state_mut().session.dispatch("node.remove", &json!({"canvas": C, "id": PLACE})).unwrap();
        h.run_steps(8);
    };
    let undo = |h: &mut App| {
        h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
        h.run_steps(8);
    };
    choose_as(&mut h, NEW);
    remove(&mut h);
    choose_as(&mut h, NEXT);
    undo(&mut h);
    its_own_words(&h);
    remove(&mut h);
    choose_as(&mut h, NEW);
    undo(&mut h);
    assert_eq!(rows(&h, "Input"), ["Place"]);
    // Taken out first, it stays out, and has the words of the draft it is put back in.
    click(&mut h, "Take out Place");
    remove(&mut h);
    choose_as(&mut h, NEXT);
    undo(&mut h);
    assert_eq!(rows(&h, "Input").len(), 0);
    click(&mut h, "Add an input");
    click(&mut h, "Place");
    its_own_words(&h);
}

#[test]
fn a_row_added_to_one_draft_goes_by_what_another_calls_it() {
    let mut h = harness(postcard());
    next_of_one_with_words(&mut h);
    choose_as(&mut h, NEW);
    click(&mut h, "Add a setting");
    click(&mut h, "Template");
    assert_eq!(rows(&h, "Setting"), ["Template"]);
    choose_as(&mut h, NEXT);
    its_own_words(&h);
    // Words a person typed are theirs in every draft, even where the last version says the same.
    choose_as(&mut h, NEW);
    retype(&mut h, "Input name", "Town");
    choose_as(&mut h, NEXT);
    choose_as(&mut h, NEW);
    assert_eq!(rows(&h, "Input"), ["Town"]);
}

/// Looking at a card's setting in one draft and deciding against it says nothing about the next version.
#[test]
fn a_row_added_and_taken_out_again_leaves_the_other_draft_alone() {
    let mut h = harness(postcard());
    next_of_one_with_words(&mut h);
    choose_as(&mut h, NEW);
    click(&mut h, "Add a setting");
    click(&mut h, "Template");
    retype(&mut h, "Setting name", "Words");
    click(&mut h, "Take out Words");
    assert!(rows(&h, "Setting").is_empty());
    choose_as(&mut h, NEXT);
    its_own_words(&h);
    assert!(says(&h, "Nothing has changed."));
    // What was taken out of the version that has it stays out of it, also when the new one had it for a while.
    let setting = rows(&h, "Setting").remove(0);
    click(&mut h, &format!("Take out {setting}"));
    choose_as(&mut h, NEW);
    click(&mut h, "Add a setting");
    click(&mut h, "Template");
    let added = rows(&h, "Setting").remove(0);
    click(&mut h, &format!("Take out {added}"));
    choose_as(&mut h, NEXT);
    assert!(rows(&h, "Setting").is_empty());
}

/// Changes of the draft that isn't shown are as good as those in sight: asked to publish something else,
/// the panel says so and keeps them.
#[test]
fn changes_of_the_draft_out_of_sight_are_kept_too() {
    let mut h = harness(postcard());
    next_from_another_card(&mut h);
    retype(&mut h, "Input name", "Town");
    choose_as(&mut h, NEW);
    h.state_mut().selection.replace([PHOTO, SOFT].into_iter().collect());
    h.run_steps(4);
    assert!(!h.state_mut().open_publishing(C, vec![PLACE, LINE], None) || h.state().notice.is_some());
    h.run_steps(4);
    assert!(h.state().notice.as_deref().is_some_and(|notice| notice.contains("under another choice")), "{:?}", h.state().notice);
    choose_as(&mut h, NEXT);
    assert_eq!(rows(&h, "Input"), ["Town"]);
    // Nor does another project take their place.
    choose_as(&mut h, NEW);
    let ctx = h.ctx.clone();
    assert!(!h.state_mut().ready_to_leave(&ctx, "joining a shared project"));
    assert_eq!(h.state().notice.as_deref(), Some(HELD));
}

/// Takes a card away for as long as `meanwhile` takes.
fn without(h: &mut App, card: NodeId, meanwhile: impl FnOnce(&mut App)) {
    h.state_mut().session.dispatch("node.remove", &json!({"canvas": C, "id": card})).unwrap();
    h.run_steps(8);
    meanwhile(h);
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.run_steps(8);
}

#[test]
fn a_row_added_to_one_draft_is_there_again_after_a_draft_that_has_it_anyway() {
    let mut h = harness(postcard());
    next_of_one_with_words(&mut h);
    choose_as(&mut h, NEW);
    click(&mut h, "Add a setting");
    click(&mut h, "Template");
    for _ in 0..2 {
        choose_as(&mut h, NEXT);
        its_own_words(&h);
        assert!(says(&h, "Nothing has changed."), "the next version has it once, as before");
        choose_as(&mut h, NEW);
        assert_eq!(rows(&h, "Setting"), ["Template"]);
    }
    // Its card is deleted and restored while the other draft is shown.
    choose_as(&mut h, NEXT);
    without(&mut h, LINE, |_| {});
    its_own_words(&h);
    choose_as(&mut h, NEW);
    assert_eq!(rows(&h, "Setting"), ["Template"]);
    // Or it is away when they switch.
    without(&mut h, LINE, |h| choose_as(h, NEXT));
    its_own_words(&h);
    choose_as(&mut h, NEW);
    assert_eq!(rows(&h, "Setting"), ["Template"]);
}

#[test]
fn a_description_typed_alone_leaves_each_draft_its_name() {
    let mut h = harness(postcard());
    next_of_one_with_words(&mut h);
    choose_as(&mut h, NEW);
    if !has(&h, Role::TextInput, "What Place is for") {
        click(&mut h, "Say what Place is for");
    }
    retype(&mut h, "What Place is for", "Any town");
    choose_as(&mut h, NEXT);
    assert_eq!(rows(&h, "Input"), ["Town"]);
    assert_eq!(value(&h, "What Town is for"), "Any town");
    choose_as(&mut h, NEW);
    assert_eq!(rows(&h, "Input"), ["Place"]);
    assert_eq!(value(&h, "What Place is for"), "Any town");
}

#[test]
fn a_name_typed_alone_leaves_each_draft_its_description() {
    let mut h = harness(postcard());
    next_of_one_with_words(&mut h);
    choose_as(&mut h, NEW);
    retype(&mut h, "Input name", "City");
    choose_as(&mut h, NEXT);
    assert_eq!(rows(&h, "Input"), ["City"]);
    assert!(says(&h, "Where it is sent from"), "the description is still there");
    choose_as(&mut h, NEW);
    assert_eq!(rows(&h, "Input"), ["City"]);
    assert!(!says(&h, "Where it is sent from"), "it is the other one's");
}

/// Three drafts of one canvas, without the window: the next version of each of two Techniques, and a new one.
struct Drafts {
    app: NodeCraftApp,
    cards: Vec<NodeId>,
    of: Option<TechniqueId>,
    form: super::Form,
}

impl Drafts {
    fn new(cards: Vec<NodeId>) -> (Self, [Option<TechniqueId>; 3]) {
        let mut app = postcard();
        let mut publish = |cards: [NodeId; 2], setting: &str, words: [&str; 3]| {
            let mut form = super::Form::new(&app.session, C, &cards, None).unwrap();
            form.of.name = words[0].into();
            let input = form.inputs.rows().remove(0);
            form.inputs.write(&input, words[1], "From the last version");
            form.settings.put(&super::At { node: cards[1], of: setting.into() }, words[2].into());
            form.check(&app.session, C, &cards, Default::default);
            app.publish_form(&form).unwrap().technique
        };
        let next = [publish([PLACE, LINE], "template", ["Card", "Town", "Wording"]), publish([PHOTO, SOFT], "sigma", ["Haze", "View", "Softness"])];
        let form = super::Form::new(&app.session, C, &cards, None).unwrap();
        (Self { app, cards, of: None, form }, [Some(next[0]), Some(next[1]), None])
    }

    /// Fills it in for something else, as **Publish as** does; whether it could.
    fn choose(&mut self, of: Option<TechniqueId>) -> bool {
        let Ok(new) = super::Form::anew(&self.app.session, C, &self.cards, of) else { return false };
        let old = std::mem::replace(&mut self.form, new);
        self.form.carry(old);
        self.of = of;
        self.look();
        true
    }

    fn look(&mut self) {
        self.form.check(&self.app.session, C, &self.cards, Default::default);
    }

    fn dispatch(&mut self, command: &str, params: serde_json::Value) {
        self.app.session.dispatch(command, &params).unwrap();
        self.look();
    }

    /// The rows of all three sections.
    fn rows(&self) -> Vec<Shown> {
        LISTS.into_iter().enumerate().flat_map(|(n, part)| said(n, self.form.section(part).rows())).collect()
    }

    /// The rows this draft has by itself, of cards that are there.
    fn own(&self) -> Vec<Shown> {
        let own = LISTS.into_iter().enumerate().flat_map(|(n, part)| said(n, self.form.section(part).own.clone()));
        own.filter(|row| self.has(row.0.1)).collect()
    }

    /// Whether this draft has it by itself or in a list to add from. What was only possible while another
    /// card was away waits for that: a text that has its wire again is no input.
    fn offers(&self, (n, node, of): &Place) -> bool {
        let (section, at) = (self.form.section(LISTS[*n]), super::At { node: *node, of: of.clone() });
        section.own(&at).is_some() || section.choices.iter().any(|choice| choice.at == at)
    }

    fn has(&self, card: NodeId) -> bool {
        self.app.session.document().canvases()[&C].nodes().contains_key(&card)
    }
}

/// A row's section, card and port or parameter, and then its name and description.
type Place = (usize, NodeId, String);
type Shown = (Place, [String; 2]);

fn said(section: usize, rows: Vec<super::Line>) -> impl Iterator<Item = Shown> {
    rows.into_iter().map(move |row| ((section, row.at.node, row.at.of), [row.name, row.description]))
}

/// What a person did, as the test remembers it.
#[derive(Default)]
struct Done {
    typed: BTreeMap<Place, [Option<String>; 2]>,
    added: BTreeSet<Place>,
    taken: BTreeSet<Place>,
    /// Which of the rows added to a draft without it were taken out before, and the words typed in the draft
    /// that is shown: a row added and taken out again leaves the others as they were.
    was_taken: BTreeSet<Place>,
    typed_here: BTreeSet<(Place, usize)>,
    dropped: BTreeMap<Place, [Option<String>; 2]>,
    /// The drafts in which something was typed about a row, or it was added.
    at: BTreeSet<(Place, Option<TechniqueId>)>,
    count: usize,
}

/// The rules for the rows of a draft, whatever a person did, in whichever draft, and whichever card was
/// away in the meantime.
fn keeps_the_rules(drafts: &Drafts, done: &Done, whole: bool, own: &[Shown], step: &str) {
    let rows = drafts.rows();
    let places: BTreeSet<&Place> = rows.iter().map(|(place, _)| place).collect();
    assert_eq!(places.len(), rows.len(), "{step}: every row is there once");
    let has: BTreeMap<Place, [String; 2]> = drafts.own().into_iter().collect();
    for (place, words) in &rows {
        let typed = done.typed.get(place);
        for n in [0, 1] {
            match typed.and_then(|typed| typed[n].as_ref()) {
                Some(typed) => assert_eq!(&words[n], typed, "{step}: what was typed is there"),
                None if has.contains_key(place) => assert_eq!(words[n], has[place][n], "{step}: the other words are this draft's"),
                None => assert_eq!(words[n].is_empty(), n == 1, "{step}: it has a name"),
            }
        }
        assert!(drafts.has(place.1), "{step}: a row goes with its card");
        assert!(!done.taken.contains(place), "{step}: what was taken out stays out");
        assert!(has.contains_key(place) || typed.is_some() || done.added.contains(place), "{step}: nobody asked for {place:?}");
    }
    for (place, of) in &done.at {
        let gone =
            !drafts.offers(place) || !drafts.has(place.1) || done.taken.contains(place) || !(done.added.contains(place) || done.typed.contains_key(place));
        assert!(*of != drafts.of || gone || places.contains(place), "{step}: {place:?} is back in the draft it was added to or typed in");
    }
    // A new Technique has the rows of the cards there were when it was filled in.
    if whole || drafts.of.is_some() {
        for (place, _) in own.iter().filter(|(place, _)| drafts.has(place.1) && !done.taken.contains(place)) {
            assert!(places.contains(place), "{step}: {place:?} is the draft's own");
        }
    }
    let same = rows == drafts.own();
    assert!(same || drafts.form.edited(), "{step}: it is said to be changed");
    let about = |place: &Place| done.typed.contains_key(place) || done.taken.contains(place) || (done.added.contains(place) && !has.contains_key(place));
    if same && !done.typed.keys().chain(&done.added).chain(&done.taken).any(about) {
        assert!(!drafts.form.edited(), "{step}: nothing of this draft was changed");
    }
}

/// Switches between the drafts in any order, with rows added, taken out and typed in, and cards deleted
/// and restored at any time.
#[test]
fn what_a_person_did_is_there_whenever_they_come_back_to_the_draft_they_did_it_in() {
    let mut returns = 0;
    for seed in 0..80u64 {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(1);
        let mut pick = |n: usize| {
            state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
            usize::try_from((state >> 33) % u64::try_from(n.max(1)).unwrap()).unwrap()
        };
        let (mut drafts, all) = Drafts::new(if seed % 2 == 0 { Vec::new() } else { vec![SOFT] });
        let own = all.map(|of| {
            assert!(drafts.choose(of));
            assert!(!drafts.form.edited(), "nobody did anything yet");
            drafts.rows()
        });
        let (mut done, mut gone, mut whole) = (Done::default(), 0, true);
        // As each was left, after so many things done, with every card there.
        let mut left: BTreeMap<Option<TechniqueId>, (usize, Vec<Shown>)> = BTreeMap::new();
        for step in 0..40 {
            let n = pick(3);
            let (rows, part) = (drafts.form.section(LISTS[n]).rows(), LISTS[n]);
            let of = drafts.of;
            let what = match pick(12) {
                0..=3 => {
                    if gone == 0 && whole && drafts.rows().iter().all(|(place, _)| drafts.offers(place)) {
                        left.insert(of, (done.count, drafts.rows()));
                    }
                    if drafts.choose(all[pick(3)]) {
                        whole = gone == 0;
                        done.typed_here.clear();
                        done.dropped.clear();
                    }
                    if let Some((_, before)) = left.get(&drafts.of).filter(|(count, _)| whole && gone == 0 && *count == done.count) {
                        assert_eq!(&drafts.rows(), before, "seed {seed}, step {step}: as it was left");
                        returns += 1;
                    }
                    "chose another draft"
                }
                4..=6 if !rows.is_empty() => {
                    let row = &rows[pick(rows.len())];
                    let (which, word) = (pick(3), format!("Word {step}"));
                    let words = [if which != 1 { &word } else { &row.name }, if which != 0 { &word } else { &row.description }];
                    drafts.form.section_mut(part).write(row, words[0], words[1]);
                    let place = (n, row.at.node, row.at.of.clone());
                    let typed = done.typed.entry(place.clone()).or_default();
                    for field in [0, 1].into_iter().filter(|field| *field == which || which == 2) {
                        // Words that came along stay the person's own, whatever is written over them.
                        if typed[field].is_none() {
                            done.typed_here.insert((place.clone(), field));
                        }
                        typed[field] = Some(word.clone());
                    }
                    done.at.insert((place, of));
                    done.count += 1;
                    "typed"
                }
                7 | 8 if !rows.is_empty() => {
                    let at = rows[pick(rows.len())].at.clone();
                    let has = drafts.form.section(part).own(&at).is_some();
                    drafts.form.section_mut(part).take_out(&at);
                    let place = (n, at.node, at.of);
                    if !has && done.added.remove(&place) {
                        if !done.was_taken.contains(&place) {
                            done.taken.remove(&place);
                        } else {
                            done.taken.insert(place.clone());
                        }
                        let mut dropped = [None, None];
                        for (field, kept) in dropped.iter_mut().enumerate() {
                            if done.typed_here.remove(&(place.clone(), field)) {
                                *kept = done.typed.get_mut(&place).and_then(|typed| typed[field].take());
                            }
                        }
                        done.typed.retain(|_, typed| typed.iter().any(Option::is_some));
                        // Neither this draft nor any other it isn't in by itself has it.
                        done.at.retain(|(at, _)| *at != place);
                        done.dropped.insert(place, dropped);
                    } else {
                        done.taken.insert(place);
                    }
                    done.count += 1;
                    "took a row out"
                }
                9 | 10 => {
                    let choices: Vec<_> = drafts.form.section(part).choices.iter().filter(|choice| rows.iter().all(|row| row.at != choice.at)).collect();
                    let Some(choice) = choices.get(pick(choices.len())) else { continue };
                    let (at, name) = (choice.at.clone(), choice.name.clone());
                    let has = drafts.form.section(part).own(&at).is_some();
                    drafts.form.section_mut(part).put(&at, name);
                    let place = (n, at.node, at.of);
                    let taken = done.taken.remove(&place);
                    if !has {
                        if !done.added.contains(&place) {
                            if taken {
                                done.was_taken.insert(place.clone())
                            } else {
                                done.was_taken.remove(&place)
                            };
                        }
                        for (field, kept) in done.dropped.remove(&place).unwrap_or_default().into_iter().enumerate() {
                            if let Some(kept) = kept {
                                done.typed.entry(place.clone()).or_default()[field].get_or_insert(kept);
                                done.typed_here.insert((place.clone(), field));
                            }
                        }
                        done.added.insert(place.clone());
                        done.at.insert((place, of));
                    }
                    done.count += 1;
                    "added a row"
                }
                _ if gone > 0 && pick(2) == 0 => {
                    gone -= 1;
                    drafts.dispatch("edit.undo", json!({}));
                    "restored a card"
                }
                _ => {
                    let card = [PLACE, LINE, PHOTO, SOFT][pick(4)];
                    if !drafts.has(card) {
                        continue;
                    }
                    gone += 1;
                    drafts.dispatch("node.remove", json!({"canvas": C, "id": card}));
                    "deleted a card"
                }
            };
            let at = all.iter().position(|of| *of == drafts.of).unwrap();
            keeps_the_rules(&drafts, &done, whole, &own[at], &format!("seed {seed}, step {step}, {what}"));
        }
    }
    assert!(returns > 50, "{returns}: drafts were left and come back to");
}

/// Words are a person's when they aren't the draft's. Once they went along, they stay theirs.
#[test]
fn writing_what_a_draft_says_anyway_leaves_the_name_to_each_draft() {
    let (mut drafts, [card, ..]) = Drafts::new(vec![PLACE, LINE]);
    let write = |drafts: &mut Drafts, name: &str| {
        let row = drafts.form.inputs.rows().remove(0);
        drafts.form.inputs.write(&row, name, &row.description);
    };
    let name = |drafts: &Drafts| drafts.form.inputs.rows().remove(0).name;
    for word in ["City", "Place"] {
        write(&mut drafts, word);
    }
    assert!(!drafts.form.edited(), "it is as it was");
    drafts.choose(card);
    assert_eq!(name(&drafts), "Town");
    write(&mut drafts, "City");
    drafts.choose(None);
    write(&mut drafts, "Place");
    drafts.choose(card);
    assert_eq!(name(&drafts), "Place", "it was City, so Place was typed");
}

/// A project version from before the Technique, or before its second version, is a project without it.
#[test]
fn the_panel_follows_the_project_back_to_an_earlier_version_of_it() {
    let mut h = harness(postcard());
    let kept = |h: &mut App, n: u8| {
        let version = nodecraft_types::VersionId::from_bytes([n; 16]);
        h.state_mut().session.dispatch("version.save", &json!({"id": version, "name": format!("Cut {n}"), "at_ms": n})).unwrap();
        version
    };
    let restore = |h: &mut App, version: nodecraft_types::VersionId, at: u8| {
        let done = h.state_mut().session.dispatch("version.restore", &json!({"id": version, "at_ms": at})).unwrap();
        h.run_steps(8);
        serde_json::from_value::<Option<nodecraft_types::VersionId>>(done["kept"].clone()).unwrap()
    };
    let before = kept(&mut h, 1);
    with_a_use(&mut h);
    let once = kept(&mut h, 2);
    right_click(&mut h, LINE);
    click(&mut h, "Publish new version…");
    retype(&mut h, "Input name", "Town");
    click(&mut h, "Publish version 2");
    assert!(has(&h, Role::Button, "Upgrade 1 card"));
    let twice = restore(&mut h, once, 30).unwrap();
    assert!(h.state().publishing.is_none(), "what the panel spoke of isn't there any more");
    assert_eq!(versions(&h).len(), 1);

    // The next version is the second again, from the first one's cards.
    right_click(&mut h, LINE);
    click(&mut h, "Publish new version…");
    retype(&mut h, "Input name", "City");
    assert_eq!((publish_as_says(&h).as_str(), keys(&h)[0].clone()), (NEXT, key("place")));
    // Back to before it was published at all: these cards make a new one, with what was typed.
    restore(&mut h, before, 31);
    assert!(has(&h, Role::Window, "Publish as Technique"));
    assert_eq!((value(&h, "Name").as_str(), rows(&h, "Input"), keys(&h)[0].clone()), ("Greeting card", vec!["City".to_owned()], vec![None]));
    assert!(has(&h, Role::Button, "Publish") && !says(&h, "Since version"));
    // And on to where the project was: the third version is next.
    restore(&mut h, twice, 32);
    choose_as(&mut h, "Version 3 of “Greeting card”");
    assert_eq!((rows(&h, "Input"), keys(&h)[0].clone()), (vec!["City".to_owned()], key("place")));
    click(&mut h, "Publish version 3");
    click(&mut h, "Upgrade 1 card");
    assert!(says(&h, "1 card runs version 3 now."), "{:?}", h.state().notice);
}

/// The model of [`painting`] with a setting, one choice of which its provider has switched off or not yet.
fn with_editions(off: bool) -> nodecraft_engine::generation_catalog::GenerationCatalog {
    let old = r#"{ value = "one", label = "First" }, "#;
    let retired = r#"
[[model.retired_values]]
param = "edition"
value = "one"
label = "First"
on = "2026-12-01"
replacement = "two"
"#;
    let toml = format!(
        r#"
[[model]]
id = "mock-square"
provider = "mock"
provider_model = "mock-image"
label = "Mock image"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = {{ type = "per_call", price = "0.04 USD" }}
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }}]
[[model.params.params]]
name = "edition"
label = "Edition"
control = {{ type = "choice", options = [{}{{ value = "two", label = "Second" }}, {{ value = "three", label = "Third" }}] }}
default = {{ type = "text", value = "{}" }}
{}"#,
        if off { "" } else { old },
        if off { "three" } else { "one" },
        if off { retired } else { "" },
    );
    let catalog = nodecraft_engine::run_cmds::RunCatalog::new(nodecraft_catalog::Catalog::from_toml(&toml).unwrap()).unwrap();
    nodecraft_engine::generation_catalog::GenerationCatalog::new(catalog).unwrap()
}

/// `project` opened by an app whose catalog is `snapshot`.
fn opened(project: Project, snapshot: nodecraft_engine::generation_catalog::GenerationCatalog) -> NodeCraftApp {
    let kinds = snapshot.registry().unwrap();
    let mut resources = nodecraft_engine::commands::Resources::default();
    resources.insert(snapshot.run_catalog());
    resources.insert(snapshot);
    let session = Session::with_registries(project, nodecraft_engine::commands::Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources);
    NodeCraftApp::from_session(session, C).unwrap()
}

/// A picture on the first edition, published with that setting and used once, opened now that its
/// provider has switched the first edition off.
fn switched_off() -> NodeCraftApp {
    let mut project = Project::new(ProjectId::from_bytes([0xad; 16]), "Untitled").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut before = opened(project, with_editions(false));
    add(&mut before, PHOTO, nodecraft_nodes::generation::KIND, "Harbour", (0.0, 0.0), &[("model", "mock-square"), ("prompt", "A harbour at noon")]);
    let version = CanvasId::from_bytes([0xc2; 16]);
    let publish = json!({"canvas": C, "published": version, "seed": named(9), "technique": TechniqueId::from_bytes([7; 16]), "name": "Harbour",
        "outputs": [{"node": PHOTO, "name": "Picture"}], "params": [{"node": PHOTO, "param": "edition", "name": "Edition"}]});
    before.session.dispatch("technique.publish", &publish).unwrap();
    before.session.dispatch("technique.place", &json!({"canvas": C, "version": version, "id": USED, "pos": {"x": 460.0, "y": 0.0}})).unwrap();
    opened(before.session.document().clone(), with_editions(true))
}

const SWITCHED_OFF: &str = "Edition First was switched off by its provider on 1 December 2026. Update the card to use Second, or choose another.";

#[test]
fn a_choice_its_provider_switched_off_is_said_at_its_setting_and_settled_on_the_card() {
    let mut h = harness(switched_off());
    h.state_mut().selection.replace([PHOTO].into_iter().collect());
    let technique = versions(&h)[0].0;
    h.state_mut().publish_selection(Some(technique));
    h.run_steps(8);
    assert_eq!(rows(&h, "Setting"), ["Edition"]);
    let field = h.get_by_role_and_label(Role::TextInput, "Setting name");
    assert_eq!(field.accesskit_node().data().description(), Some(SWITCHED_OFF), "beside the setting it is about");
    assert!(h.get_by_role_and_label(Role::Button, "Publish version 2").accesskit_node().is_disabled());
    assert!(!says(&h, "Each use"), "what can't run has no price");
    let revision = h.state().session.revision();
    click(&mut h, "Show the card");
    assert!(h.state().selection.contains(PHOTO));
    assert_eq!(h.state().session.revision(), revision, "nothing is chosen for them");
    h.state_mut().session.dispatch("node.migrate", &json!({"canvas": C, "node": PHOTO})).unwrap();
    h.run_steps(8);
    assert!(says(&h, "now “Second”") && says(&h, "Each use: 1 job · 0.04 USD"));
    // The card that uses it is on the old choice too, and an upgrade can't keep that.
    assert!(says(&h, "The setting “Edition” no longer takes the value 1 card using this Technique has for it; upgrading sets it to “Second”."));
    click(&mut h, "Publish version 2");
    click(&mut h, "Upgrade 1 card");
    assert!(says(&h, "1 card runs version 2 now. 1 value didn't fit it any more; this version's own is used instead."));
    assert_eq!(uses(&h)[0].params.get("edition"), Some(&Value::Text("two".into())));
}

/// A picture made from a typed prompt by a model with a price, in a session that hasn't set up its provider.
fn painting() -> NodeCraftApp {
    painting_for("0.04 USD")
}

fn painting_for(price: &str) -> NodeCraftApp {
    let snapshot = priced(price);
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([0xac; 16]), "Untitled").unwrap();
    let values = [("model".into(), Value::Text("mock-square".into())), ("prompt".into(), Value::Text("A harbour".into()))].into();
    let node = kinds.get(nodecraft_nodes::generation::KIND).unwrap().instantiate_instance(PHOTO, Default::default(), &values).unwrap();
    for change in [Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }, Change::AddNode { canvas: C, node }] {
        change.apply(&mut project).unwrap();
    }
    let mut resources = nodecraft_engine::commands::Resources::default();
    resources.insert(snapshot.run_catalog());
    resources.insert(snapshot);
    let session = Session::with_registries(project, nodecraft_engine::commands::Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources);
    NodeCraftApp::from_session(session, C).unwrap()
}

fn priced(price: &str) -> nodecraft_engine::generation_catalog::GenerationCatalog {
    let toml = format!(
        r#"
[[model]]
id = "mock-square"
provider = "mock"
provider_model = "mock-image"
label = "Mock image"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = {{ type = "per_call", price = "{price}" }}
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }}]
"#
    );
    let catalog = nodecraft_engine::run_cmds::RunCatalog::new(nodecraft_catalog::Catalog::from_toml(&toml).unwrap()).unwrap();
    nodecraft_engine::generation_catalog::GenerationCatalog::new(catalog).unwrap()
}

#[test]
fn the_price_follows_the_catalog_and_the_providers_while_the_panel_is_open() {
    let mut h = harness(painting());
    h.state_mut().publish_canvas(None);
    h.run_steps(8);
    assert!(says(&h, "Each use: 1 job · 0.04 USD"), "a provider need not be set up to publish, nor to know the price");
    assert!(!h.get_by_role_and_label(Role::Button, "Publish").accesskit_node().is_disabled());
    let revision = h.state().session.revision();
    h.state_mut().session.swap_resource(Some(priced("0.09 USD").run_catalog()));
    h.run_steps(8);
    assert!(says(&h, "Each use: 1 job · 0.09 USD"));
    // A provider that is set up now, at an address of the person's own: nobody knows what it takes for a free model.
    h.state_mut().session.swap_resource(Some(priced("0 USD").run_catalog()));
    h.run_steps(8);
    assert!(!says(&h, "Unknown price"));
    let mut routing = nodecraft_engine::provider_routing::ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(OwnAddress)).unwrap();
    routing.select(PHOTO, "mock", binding.target()).unwrap();
    h.state_mut().session.set_provider_routing(routing).unwrap();
    h.run_steps(8);
    assert!(says(&h, "Each use: 1 job · Unknown price"));
    assert_eq!(h.state().session.revision(), revision, "none of it is a change of the document");
}

/// The mock provider's name at an address of the person's own. It is never sent anything.
struct OwnAddress;
type Refused<'a, T> = nodecraft_providers::BoxFuture<'a, Result<T, nodecraft_providers::ProviderError>>;
impl nodecraft_providers::Provider for OwnAddress {
    fn id(&self) -> &str {
        "mock"
    }
    fn custom_base_url(&self) -> Option<&str> {
        Some("https://gateway.example/v1")
    }
    fn submit<'a>(&'a self, _: &'a nodecraft_providers::ProviderJob) -> Refused<'a, nodecraft_providers::Submission> {
        panic!("nothing is run")
    }
    fn poll<'a>(&'a self, _: &'a nodecraft_providers::JobHandle) -> Refused<'a, nodecraft_providers::JobProgress> {
        panic!("nothing is run")
    }
    fn cancel<'a>(&'a self, _: &'a nodecraft_providers::JobHandle) -> Refused<'a, ()> {
        panic!("nothing is run")
    }
}

/// What is filled in here is in no file. A new project, or another one opened, waits until it is published or
/// cancelled, as it does for other text that isn't applied (#1226).
#[test]
fn another_project_waits_for_what_is_being_filled_in() {
    let mut h = harness(postcard());
    h.state_mut().session.attach_storage(Box::new(nodecraft_format::MemoryStorage::default())).unwrap();
    let project = h.state().session.document().id();
    open_from_menu(&mut h, &[PLACE, LINE]);
    retype(&mut h, "Name", "Harbour card");
    let sheet = CanvasId::from_bytes([0x5e; 16]);
    h.state_mut().session.dispatch("sheet.create", &json!({"canvas": sheet, "title": "Mugs"})).unwrap();
    for (key, from) in [(egui::Key::N, C), (egui::Key::O, C), (egui::Key::N, sheet)] {
        h.state_mut().open_canvas(from);
        h.run_steps(8);
        h.key_press_modifiers(egui::Modifiers::COMMAND, key);
        h.run_steps(8);
        assert_eq!(h.state().notice.as_deref(), Some("A Technique you are filling in isn't published yet. Publish or cancel it first."), "{key:?}");
        assert!(!has(&h, Role::Dialog, "Save changes before starting a new project?"));
        click(&mut h, "Show it");
        assert_eq!((h.state().canvas, value(&h, "Name").as_str()), (C, "Harbour card"), "{key:?}: as it was");
    }
    assert_eq!(h.state().session.document().id(), project);

    // Cancelled, there is only the project itself to ask about.
    click(&mut h, "Cancel");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::N);
    h.run_steps(8);
    click(&mut h, "Discard");
    assert_ne!(h.state().session.document().id(), project, "{:?}", h.state().notice);

    // One nobody changed goes with its project: opening the panel fills it in again.
    let id = h.state().canvas;
    let app = h.state_mut();
    let mut node = app.session.kinds().get("text.template").unwrap().instantiate_instance(LINE, Default::default(), &Default::default()).unwrap();
    node.pos = nodecraft_graph::Position { x: 300.0, y: 0.0 };
    app.session.dispatch("node.add", &json!({"canvas": id, "node": node})).unwrap();
    assert!(app.publish_canvas(None), "{:?}", app.notice);
    h.run_steps(8);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::N);
    h.run_steps(8);
    click(&mut h, "Discard");
    assert!(h.state().publishing.is_none());
}

/// The panel goes with the canvas it is for, and what was typed comes back with it, whoever removes it.
#[test]
fn what_was_filled_in_goes_and_comes_back_with_its_canvas() {
    let other = CanvasId::from_bytes([0x5f; 16]);
    let mut app = postcard();
    app.session.dispatch("canvas.create", &json!({"canvas": other, "title": "Moods"})).unwrap();
    let mut h = harness(app);
    open_from_menu(&mut h, &[PLACE, LINE]);
    retype(&mut h, "Name", "Harbour card");
    click(&mut h, "Take out Place");
    h.state_mut().session.dispatch("canvas.rename", &json!({"canvas": C, "title": "Postcards"})).unwrap();
    h.run_steps(8);
    assert_eq!(value(&h, "Name"), "Harbour card", "another name of the canvas changes nothing here");
    let as_typed = |h: &App| value(h, "Name") == "Harbour card" && h.query_all_by_role_and_label(Role::TextInput, "Input name").next().is_none();

    assert!(h.state_mut().remove_canvas(C));
    h.run_steps(8);
    assert!(h.state().publishing.is_none() && h.state().canvas == other && !has(&h, Role::Window, "Publish as Technique"));
    assert_eq!(
        h.state().notice.as_deref(),
        Some("“Postcards” is removed. What you filled in to publish from it is kept while this project is open, and comes back with it.")
    );
    // Nothing is in the way of publishing from another canvas meanwhile.
    assert!(!h.state_mut().publish_canvas(None), "it is empty");
    click(&mut h, "Undo");
    assert!(h.state().canvas == C && as_typed(&h), "{:?}", h.state().notice);

    // Someone else, or an agent.
    h.state_mut().session.dispatch("canvas.remove", &json!({"canvas": C})).unwrap();
    h.run_steps(8);
    assert!(h.state().publishing.is_none());
    assert!(h.state().notice.as_deref().is_some_and(|said| said.contains("The canvas you were publishing from was removed.")), "{:?}", h.state().notice);
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.run_steps(8);
    assert!(h.state().canvas == other && as_typed(&h), "the view stays, the panel is back");

    // Without anything typed it just closes.
    click(&mut h, "Cancel");
    assert!(h.state_mut().open_publishing(C, vec![PLACE, LINE], None));
    h.run_steps(8);
    h.state_mut().remove_canvas(C);
    h.run_steps(8);
    assert_eq!(h.state().notice.as_deref(), Some("“Postcards” is removed."));
    assert!(h.state().publishing.is_none() && h.state().publishing_aside.is_empty());
}

/// What was filled in for “Canvas” in a saved project, and “Moods” beside it with a card to publish as well.
fn two_canvases() -> (App, CanvasId) {
    let other = CanvasId::from_bytes([0x5f; 16]);
    let mut app = postcard();
    app.session.attach_storage(Box::new(nodecraft_format::MemoryStorage::default())).unwrap();
    app.session.dispatch("canvas.create", &json!({"canvas": other, "title": "Moods"})).unwrap();
    let mut mood = app.session.kinds().get("text.template").unwrap().instantiate_instance(named(9), Default::default(), &Default::default()).unwrap();
    mood.title = "Mood".into();
    app.session.dispatch("node.add", &json!({"canvas": other, "node": mood})).unwrap();
    let mut h = harness(app);
    h.state_mut().session.dispatch("file.save_as", &json!({"location": "moods.ncraft"})).unwrap();
    open_from_menu(&mut h, &[PLACE, LINE]);
    retype(&mut h, "Name", "Harbour card");
    assert!(!h.state().session.file_status().dirty, "what is typed there is no change of the project");
    (h, other)
}

const HELD: &str = "A Technique you are filling in isn't published yet. Publish or cancel it first.";
const HELD_GONE: &str =
    "A Technique you are filling in isn't published yet, and its canvas was removed. Bring the canvas back, or discard what you filled in first.";

fn new_project(h: &mut App) {
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::N);
    h.run_steps(8);
}

/// The panel of another canvas that nobody changed neither hides what is set aside nor lets a new project
/// take it: in a saved project nothing else would ask.
#[test]
fn what_was_set_aside_comes_back_over_a_panel_nobody_changed() {
    let (mut h, other) = two_canvases();
    let project = h.state().session.document().id();
    assert!(h.state_mut().remove_canvas(C));
    h.run_steps(8);
    assert!(h.state().canvas == other && h.state_mut().publish_canvas(None), "{:?}", h.state().notice);
    h.run_steps(8);
    assert_ne!(value(&h, "Name"), "Harbour card");
    // The person's own undo goes back to the canvas, and what was typed is there.
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(12);
    assert_eq!((h.state().canvas, value(&h, "Name").as_str()), (C, "Harbour card"), "{:?}", h.state().notice);
    assert!(h.state().publishing_aside.is_empty());
    assert!(!h.state().session.file_status().dirty);

    // Removed from beside another canvas, which stays open: a notice says that it is back.
    h.state_mut().open_canvas(other);
    h.run_steps(8);
    assert!(h.state_mut().remove_canvas(C));
    h.run_steps(8);
    assert!(h.state_mut().publish_canvas(None));
    h.run_steps(8);
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.run_steps(8);
    assert_eq!(h.state().canvas, other, "someone else brought it back, so the view stays");
    assert_eq!(h.state().notice.as_deref(), Some("“Canvas” is back, with what you filled in to publish from it."));
    // A new project waits for it, and opening another panel for that canvas would find it too.
    new_project(&mut h);
    assert_eq!((h.state().session.document().id(), h.state().notice.as_deref()), (project, Some(HELD)));
    h.get_all_by_role_and_label(Role::Button, "Show it").last().unwrap().click();
    h.run_steps(20);
    assert_eq!((h.state().canvas, value(&h, "Name").as_str()), (C, "Harbour card"));

    click(&mut h, "Cancel");
    new_project(&mut h);
    assert_ne!(h.state().session.document().id(), project, "nothing is left to lose");
}

/// While another one is being filled in, or an editor is open elsewhere, it is said to wait, once.
#[test]
fn what_was_set_aside_waits_for_what_the_person_is_doing_and_says_so() {
    let (mut h, other) = two_canvases();
    h.state_mut().open_canvas(other);
    h.run_steps(8);
    let gone_and_back = |h: &mut App, meanwhile: &dyn Fn(&mut App)| {
        assert!(h.state_mut().remove_canvas(C));
        h.run_steps(8);
        meanwhile(h);
        h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
        h.run_steps(8);
    };
    gone_and_back(&mut h, &|h| {
        assert!(h.state_mut().publish_canvas(None));
        h.run_steps(8);
        retype(h, "Name", "Mood line");
    });
    let said = "“Canvas” is back. What you filled in to publish from it opens once you publish or cancel this one.";
    assert_eq!((value(&h, "Name").as_str(), h.state().notice.as_deref()), ("Mood line", Some(said)));
    h.state_mut().show_publishing(C);
    h.run_steps(8);
    assert_eq!(value(&h, "Name"), "Mood line", "neither replaces the other");
    assert!(says(&h, "It has changes of yours."), "{:?}", h.state().notice);
    click(&mut h, "Cancel");
    assert_eq!(value(&h, "Name"), "Harbour card", "its turn");

    // An editor that is open on another canvas isn't closed for it.
    let shader = named(8);
    h.state_mut()
        .session
        .dispatch("node.create", &json!({"canvas": other, "id": shader, "kind": nodecraft_nodes::shader::ID, "pos": {"x": 0, "y": 600}}))
        .unwrap();
    gone_and_back(&mut h, &|h| {
        h.state_mut().open_shader_editor(shader);
        h.run_steps(8);
    });
    assert!(h.state().shader_editor.is_some() && h.state().publishing.is_none(), "{:?}", h.state().notice);
    assert_eq!(h.state().notice.as_deref(), Some("“Canvas” is back, with what you filled in to publish from it."));
    new_project(&mut h);
    assert_eq!(h.state().notice.as_deref(), Some(HELD));
    // Publishing from that canvas again finds it as well.
    h.state_mut().open_canvas(C);
    h.state_mut().publish_canvas(None);
    h.run_steps(8);
    assert_eq!(value(&h, "Name"), "Harbour card");
}

/// Its canvas is still gone when a new project is asked for: what was typed goes only when the person says so.
#[test]
fn what_was_set_aside_is_only_let_go_by_the_person() {
    let (mut h, other) = two_canvases();
    let project = h.state().session.document().id();
    assert!(h.state_mut().remove_canvas(C));
    h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
    h.run_steps(8);
    for key in [egui::Key::N, egui::Key::O] {
        h.key_press_modifiers(egui::Modifiers::COMMAND, key);
        h.run_steps(8);
        assert_eq!((h.state().session.document().id(), h.state().notice.as_deref()), (project, Some(HELD_GONE)), "{key:?}");
    }
    // A project picked among files for the canvas is held back in the same way.
    h.state_mut().notice = None;
    let ctx = h.ctx.clone();
    assert!(h.state_mut().open_picked(&std::env::temp_dir().join("other.ncraft"), &ctx));
    assert_eq!((h.state().session.document().id(), h.state().notice.as_deref()), (project, Some(HELD_GONE)));
    // Back before the button is pressed: it is there to be finished, so nothing is let go.
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.state_mut().discard_publishing(&[C]);
    h.run_steps(8);
    assert_eq!(value(&h, "Name"), "Harbour card");

    assert!(h.state_mut().remove_canvas(C));
    h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
    h.run_steps(8);
    new_project(&mut h);
    click(&mut h, "Discard it");
    assert!(h.state().publishing_aside.is_empty() && h.state().canvas == other);
    assert!(h.state().notices.kind_of("What you filled in is discarded.").is_some(), "{:?}", h.state().notice);
    assert!(says(&h, "“other” can be opened now."), "what was asked for before is offered again");
    new_project(&mut h);
    assert_ne!(h.state().session.document().id(), project, "{:?}", h.state().notice);
}

/// A copy is no source of what was published from its original: published from, it makes a Technique of
/// its own. With the source removed there is nothing to publish again from, and an undo brings that back.
#[test]
fn only_the_canvas_itself_is_what_its_techniques_were_published_from() {
    let copy = CanvasId::from_bytes([0x5d; 16]);
    let mut h = harness(postcard());
    with_a_use(&mut h);
    let from = |h: &App, canvas| super::published_from(h.state().session.document(), canvas).iter().map(|b| (b.version, b.next)).collect::<Vec<_>>();
    assert_eq!(from(&h, C), [(1, 2)]);
    h.state_mut().session.dispatch("canvas.duplicate", &json!({"canvas": C, "copy": copy})).unwrap();
    assert_eq!((from(&h, C), from(&h, copy)), (vec![(1, 2)], vec![]));

    h.state_mut().open_canvas(copy);
    h.run_steps(8);
    assert!(h.state_mut().publish_canvas(None));
    h.run_steps(8);
    assert!(has(&h, Role::Window, "Publish as Technique"));
    retype(&mut h, "Name", "Another card");
    click(&mut h, "Publish");
    click(&mut h, "Done");
    let made = versions(&h);
    assert!(made.len() == 2 && made[0].0 != made[1].0 && made.iter().all(|version| version.1 == 1), "{made:?}");
    assert_eq!((from(&h, C), from(&h, copy)), (vec![(1, 2)], vec![(1, 2)]));

    // The card that uses the first version is on the copy too, so that version stays without its source.
    h.state_mut().session.dispatch("canvas.remove", &json!({"canvas": C})).unwrap();
    h.run_steps(8);
    assert_eq!((from(&h, C).len(), versions(&h).len()), (1, 2), "both versions stay");
    crate::app::topbar_tests::open_entry(&mut h, "Techniques");
    h.run_steps(12);
    assert_eq!(h.query_all_by_role_and_label(Role::Button, "Publish new version…").count(), 1, "only where the source is still there");
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.run_steps(12);
    assert_eq!(h.query_all_by_role_and_label(Role::Button, "Publish new version…").count(), 2);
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
}

/// In the smallest window and with the interface at twice its size: on its own, opened from the
/// Techniques panel, and once it is published.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_publishing_with_little_room() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    let folder = std::path::Path::new(&folder);
    for (size, percent, at) in [((640.0, 400.0), 100, "640x400"), ((1280.0, 720.0), 200, "1280x720-at-200"), ((640.0, 400.0), 200, "640x400-at-200")] {
        for from_techniques in [false, true] {
            let mut h = look_tests::shell(postcard(), size.into(), ThemeKind::Dark);
            h.state_mut().session.dispatch("view.ui_scale.set", &json!({"percent": percent})).unwrap();
            h.run_steps(20);
            let from = if from_techniques {
                h.state_mut().library.open = true;
                h.run_steps(12);
                click(&mut h, LABEL);
                "-from-techniques"
            } else {
                h.state_mut().publish_canvas(None);
                ""
            };
            settle(&mut h);
            assert!(has(&h, Role::Window, "Publish as Technique"));
            look_tests::save_both(&mut h, folder, &format!("publish-{at}{from}"));
            click(&mut h, "Publish");
            settle(&mut h);
            assert!(has(&h, Role::Window, "Published"));
            look_tests::save_both(&mut h, folder, &format!("published-{at}{from}"));
        }
    }
}

/// The panel from the first version to upgrading what uses it, beside the cards and nothing else.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_a_technique_and_its_next_version() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    let start = |app: NodeCraftApp| {
        let mut h = look_tests::shell(app, Vec2::new(1500.0, 1000.0), ThemeKind::Dark);
        h.key_press(egui::Key::Num1);
        h.run_steps(20);
        h
    };
    let save = |h: &mut Shell, title: &str, name: &str| {
        h.state_mut().selection.clear();
        settle(h);
        assert!(has(h, Role::Window, title), "{name}");
        assert!(!has(h, Role::Window, "Shared parameters"), "{name}");
        look_tests::save_both(h, std::path::Path::new(&folder), name);
    };
    let mut h = start(postcard());
    h.state_mut().selection.replace([LINE, PLACE, PHOTO, SOFT].into_iter().collect());
    h.state_mut().publish_selection(None);
    h.run_steps(8);
    retype(&mut h, "Name", "Postcard");
    save(&mut h, "Publish as Technique", "1-filled-in");
    h.get_by_role_and_label(Role::TextInput, "Name").click();
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(2);
    h.key_press(egui::Key::Backspace);
    h.run_steps(8);
    assert!(h.get_by_role_and_label(Role::Button, "Publish").accesskit_node().is_disabled());
    save(&mut h, "Publish as Technique", "2-problem");
    retype(&mut h, "Name", "Postcard");
    click(&mut h, "Publish");
    save(&mut h, "Published", "3-published");

    let mut h = start(postcard());
    with_a_use(&mut h);
    let technique = versions(&h)[0].0;
    h.state_mut().selection.replace([LINE, PLACE, PHOTO, SOFT].into_iter().collect());
    h.state_mut().publish_selection(Some(technique));
    h.run_steps(8);
    click(&mut h, "Take out Place");
    save(&mut h, "Publish new version", "4-next-version");
    click(&mut h, "Publish version 2");
    save(&mut h, "Published", "5-upgrade");

    let mut h = start(switched_off());
    let technique = versions(&h)[0].0;
    h.state_mut().selection.replace([PHOTO].into_iter().collect());
    h.state_mut().publish_selection(Some(technique));
    h.run_steps(8);
    h.get_by_role_and_label(Role::Button, "Show the card").scroll_to_me();
    h.run_steps(12);
    save(&mut h, "Publish new version", "6-switched-off-setting");
}

/// Lets what is decoded on another thread arrive.
fn settle(h: &mut App) {
    for _ in 0..20 {
        h.run_steps(2);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
