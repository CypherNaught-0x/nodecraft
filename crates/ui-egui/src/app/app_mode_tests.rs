//! App mode (#95): a technique node's form, driven through real pointer and key events.
use super::tests::harness;
use super::*;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_types::TechniqueId;

pub(super) const V1: CanvasId = CanvasId::from_bytes([0x71; 16]);
pub(super) const PLACED: NodeId = NodeId::from_bytes([0x50; 16]);
pub(super) const TEXT: NodeId = NodeId::from_bytes([0x61; 16]);
pub(super) const SWAP: NodeId = NodeId::from_bytes([0x62; 16]);
const IMAGE: NodeId = NodeId::from_bytes([0x63; 16]);
const FLIP: NodeId = NodeId::from_bytes([0x65; 16]);

fn add(app: &mut NodeCraftApp, id: NodeId, kind: &str, params: &[(&str, &str)]) {
    let params = params.iter().map(|(name, value)| ((*name).to_owned(), Value::Text((*value).into()))).collect();
    let node = app.session.kinds().get(kind).unwrap().instantiate_instance(id, Default::default(), &params).unwrap();
    app.session.dispatch("canvas.paste", &json!({"canvas": app.canvas, "nodes": [node]})).unwrap();
}

/// The headless app with "Swap" placed as PLACED: input Brief (text 0x61 "a cat") → replace
/// (cat → dog) as output Swapped, Find exposed, and image input Photo → flip as Flipped.
pub(super) fn with_app() -> Harness<'static, NodeCraftApp> {
    swap(harness())
}

pub(super) fn swap(h: Harness<'static, NodeCraftApp>) -> Harness<'static, NodeCraftApp> {
    exposing(h, json!([{"node": SWAP, "param": "find", "name": "Find"}]))
}

/// [`swap`] with these settings on its form.
fn exposing(mut h: Harness<'static, NodeCraftApp>, params: serde_json::Value) -> Harness<'static, NodeCraftApp> {
    let app = h.state_mut();
    let canvas = app.canvas;
    add(app, TEXT, "source.text", &[("text", "a cat")]);
    add(app, SWAP, "text.replace", &[("find", "cat"), ("replacement", "dog")]);
    add(app, IMAGE, "source.image", &[]);
    add(app, FLIP, "image.flip", &[]);
    let example = nodecraft_engine::import::import_media(&mut app.session, &nodecraft_engine::import::Incoming { name: "example.png", bytes: &png() }).unwrap();
    app.session.dispatch("node.param_set", &json!({"canvas": canvas, "id": IMAGE, "name": "asset", "value": Value::Media(example)})).unwrap();
    for (id, from, to, port) in [(0x64, TEXT, SWAP, "text"), (0x66, IMAGE, FLIP, "image")] {
        let edge = json!({"id": EdgeId::from_bytes([id; 16]), "from": {"node": from, "port": "out"}, "to": {"node": to, "port": port}, "order": 0});
        app.session.dispatch("edge.connect", &json!({"canvas": canvas, "edge": edge})).unwrap();
    }
    let publish = json!({"canvas": canvas, "published": V1, "seed": NodeId::from_bytes([40; 16]), "technique": TechniqueId::from_bytes([0x7e; 16]),
        "name": "Swap", "inputs": [{"node": TEXT, "name": "Brief"}, {"node": IMAGE, "name": "Photo"}], "outputs": [{"node": SWAP, "name": "Swapped"}, {"node": FLIP, "name": "Flipped"}],
        "params": params});
    app.session.dispatch("technique.publish", &publish).unwrap();
    app.session.dispatch("technique.place", &json!({"canvas": canvas, "version": V1, "id": PLACED, "pos": {"x": 260.0, "y": -110.0}})).unwrap();
    crate::app::tests::cards_done(&mut h);
    h.run();
    h
}

pub(super) fn png() -> Vec<u8> {
    nodecraft_media::encode_png(4, 4, &[200; 64], &Default::default()).unwrap()
}

pub(super) fn open(h: &mut Harness<'static, NodeCraftApp>) {
    h.state_mut().selection.only(PLACED);
    h.run();
    crate::app::card_toolbar::press(h, "Open as app");
    h.run();
    assert!(h.state().app_mode.is_some(), "{:?}", h.state().notice);
}

/// One place for it on the screen, the toolbar over the card, and one in the palette.
#[test]
fn a_selected_technique_has_one_way_to_its_form_in_sight_and_one_in_the_palette() {
    let mut h = with_app();
    assert_eq!(h.query_all_by_label("Open as app").count(), 0);
    h.state_mut().selection.only(PLACED);
    h.run();
    assert_eq!(h.query_all_by_label("Open as app").count(), 1);
    let command = nodecraft_engine::shell_view_cmds::View::App.id();
    let entries = h.state().palette_entries();
    let entry = entries.iter().find(|entry| entry.label == "Open as app").unwrap();
    assert_eq!((&entry.target, entry.unavailable.as_deref()), (&crate::palette::Target::Command(command), None));
    h.state_mut().session.dispatch(command, &json!({})).unwrap();
    h.run();
    assert!(h.state().app_mode.is_some(), "{:?}", h.state().notice);
}

/// The form of a placed Technique, open.
pub(super) fn opened() -> Harness<'static, NodeCraftApp> {
    let mut h = with_app();
    open(&mut h);
    h
}

fn form(h: &mut Harness<'static, NodeCraftApp>) -> serde_json::Value {
    let canvas = h.state().canvas;
    h.state_mut().session.dispatch("app.form", &json!({"canvas": canvas, "id": PLACED})).unwrap()
}

/// Types `text` over the field labelled `label`, and commits it with Command+Enter. The form
/// is drawn over the canvas, so its field is the last one with that label.
fn retype(h: &mut Harness<'static, NodeCraftApp>, label: &str, text: &str) {
    h.query_all_by_role_and_label(egui::accesskit::Role::TextInput, label).last().unwrap().click();
    h.run();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.event(egui::Event::Text(text.into()));
    h.run();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
    h.run();
    h.run();
}

#[test]
fn the_form_shows_the_examples_and_typing_fills_an_input_as_one_undo_step() {
    let mut h = with_app();
    open(&mut h);
    assert!(h.query_by_label("Swap").is_some());
    assert!(h.query_by_label("Brief").is_some());
    assert!(h.query_by_label("Settings").is_some());
    assert!(h.query_by_label("Choose a file…").is_some(), "the image input takes a file");
    assert_eq!(h.query_all_by_label("The technique's example, until you change it").count(), 2, "both inputs show their example");

    retype(&mut h, "Brief", "a fox");
    let form = form(&mut h);
    assert_eq!(form["inputs"][0]["feed"], json!("form"), "{:?}", h.state().notice);
    assert_eq!(form["inputs"][0]["values"], json!([{"type": "text", "value": "a fox"}]));
    // The source sits on the canvas too, wired to the node.
    let canvas = h.state().canvas;
    let source: NodeId = serde_json::from_value(form["inputs"][0]["sources"][0].clone()).unwrap();
    assert!(h.state().session.document().canvases().get(&canvas).unwrap().nodes().contains_key(&source));

    // Undo from the form takes the whole fill back.
    h.get_by_label("Undo").click();
    h.run();
    assert_eq!(self::form(&mut h)["inputs"][0]["feed"], json!("example"));
    assert!(h.state().app_mode.is_some(), "the form stays open");
}

#[test]
fn a_setting_changes_on_the_node_and_resets() {
    let mut h = with_app();
    open(&mut h);
    retype(&mut h, "Find", "fox");
    let canvas = h.state().canvas;
    let params =
        |h: &Harness<'static, NodeCraftApp>| h.state().session.document().canvases().get(&canvas).unwrap().nodes().get(&PLACED).unwrap().params.clone();
    assert_eq!(params(&h).get("find"), Some(&Value::Text("fox".into())), "{:?}", h.state().notice);
    h.get_by_label("Reset").click();
    h.run();
    assert_eq!(params(&h).get("find"), None, "back to the technique's own value");
}

#[test]
fn a_chosen_image_fills_its_input_and_the_example_comes_back() {
    let mut h = with_app();
    open(&mut h);
    let png = nodecraft_media::encode_png(2, 2, &[90; 16], &Default::default()).unwrap();
    h.state_mut().app_file_chosen("photo", None, "photo.png", &png);
    h.run();
    let form = form(&mut h);
    let photo = &form["inputs"][1];
    assert_eq!((photo["feed"].clone(), photo["values"][0]["type"].clone()), (json!("form"), json!("media")), "{:?}", h.state().notice);
    h.get_by_label("Use the example").click();
    h.run();
    assert_eq!(self::form(&mut h)["inputs"][1]["feed"], json!("example"));

    // Text is not media: nothing changes and the person is told why.
    h.state_mut().app_file_chosen("photo", None, "notes.txt", b"just words");
    h.run();
    assert_eq!(self::form(&mut h)["inputs"][1]["feed"], json!("example"));
    assert!(h.state().notice.as_deref().is_some_and(|n| n.contains("notes.txt")));
}

/// An app with a catalog, budgets and a host that takes runs, so a run can be quoted.
pub(super) fn priced() -> NodeCraftApp {
    use nodecraft_engine::run_cmds::{BudgetState, RunCatalog};
    let mut project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([83; 16]), "App mode").unwrap();
    let canvas = CanvasId::from_bytes([81; 16]);
    nodecraft_graph::Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
    let mut resources = nodecraft_engine::commands::Resources::default();
    resources.insert(RunCatalog::new(nodecraft_catalog::Catalog::from_toml("").unwrap()).unwrap());
    resources.insert(BudgetState { budgets: Default::default(), spent: Default::default() });
    let mut services = nodecraft_engine::commands::Services::default();
    services.register_run_host(|_| Ok(json!({"accepted": true}))).unwrap();
    let kinds = nodecraft_nodes::Registry::builtins().unwrap();
    let session = nodecraft_engine::Session::with_registries(project, nodecraft_engine::commands::Registry::builtins().unwrap(), kinds).unwrap();
    NodeCraftApp::from_session(session.with_resources(resources).with_services(services), canvas).unwrap()
}

#[test]
fn run_asks_for_the_price_and_done_or_escape_closes() {
    let app = priced();
    let h = Harness::builder().with_size(Vec2::new(1000.0, 700.0)).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    let mut h = swap(h);
    open(&mut h);
    assert!(h.query_by_label("No charge").is_some(), "the form shows what a run costs");
    h.get_by_label("Run").click();
    h.run();
    assert!(h.state().run_confirm.is_some(), "the price is shown first: {:?}", h.state().notice);
    // Escape cancels the price dialog only; the form stays open under it.
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.state().run_confirm.is_none());
    assert!(h.state().app_mode.is_some());
    h.get_by_label("Done").click();
    h.run();
    assert!(h.state().app_mode.is_none());
    open(&mut h);
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.state().app_mode.is_none());
}

/// egui drops a field's focus on Escape before the frame runs, so the form used to take the same
/// key as its own and close, with what had been typed.
#[test]
fn escape_in_a_field_leaves_the_field_and_not_the_form() {
    let mut h = with_app();
    open(&mut h);
    h.query_all_by_role_and_label(egui::accesskit::Role::TextInput, "Brief").last().unwrap().click();
    h.run();
    h.event(egui::Event::Text("a long brief".into()));
    h.run();
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.state().app_mode.is_some(), "Escape only leaves the field");
    assert!(!crate::canvas::text_input_focused(&h.ctx));
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.state().app_mode.is_none(), "a second Escape, with no field focused, closes the form");
}

/// The same for an open menu: Escape closes the menu, and the form stays.
#[test]
fn escape_in_an_open_menu_closes_the_menu_and_not_the_form() {
    let mut h = exposing(harness(), json!([{"node": FLIP, "param": "axis", "name": "Axis"}]));
    open(&mut h);
    h.query_all_by_role(egui::accesskit::Role::ComboBox).last().unwrap().click();
    h.run();
    assert!(egui::Popup::is_any_open(&h.ctx), "the menu is open");
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(!egui::Popup::is_any_open(&h.ctx));
    assert!(h.state().app_mode.is_some(), "Escape only closes the menu");
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.state().app_mode.is_none());
}

#[test]
fn the_technique_menu_opens_the_form_and_it_closes_when_the_node_goes() {
    let mut h = with_app();
    h.state_mut().technique_action(technique_menu::TechniqueAction::App(PLACED));
    h.run();
    assert!(h.query_by_label("Brief").is_some());
    let canvas = h.state().canvas;
    h.state_mut().session.dispatch("node.remove", &json!({"canvas": canvas, "id": PLACED})).unwrap();
    h.run();
    assert!(h.state().app_mode.is_none());
}

#[test]
#[ignore = "manual public-safe capture; APP95_RENDER_DIR"]
fn app95_visual() {
    let dir = std::path::PathBuf::from(std::env::var_os("APP95_RENDER_DIR").unwrap());
    for (theme, name) in [(crate::theme::ThemeKind::Dark, "app95-dark.png"), (crate::theme::ThemeKind::Light, "app95-light.png")] {
        let mut app = NodeCraftApp::headless().unwrap();
        app.theme = theme;
        let h = Harness::builder().wgpu().with_size(Vec2::new(1400.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        crate::theme::apply(&h.ctx, theme);
        let mut h = swap(h);
        open(&mut h);
        retype(&mut h, "Brief", "a fox in the snow");
        let (w, h_px) = (320u32, 200u32);
        let pixels: Vec<u8> = (0..h_px).flat_map(|y| (0..w).flat_map(move |x| [(x * 255 / w) as u8, (y * 255 / h_px) as u8, 170, 255])).collect();
        let png = nodecraft_media::encode_png(w, h_px, &pixels, &Default::default()).unwrap();
        h.state_mut().app_file_chosen("photo", None, "gradient.png", &png);
        // Thumbnails decode off the frame; give them time.
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(25));
            h.step();
        }
        h.render().unwrap().save(dir.join(name)).unwrap();
    }
}

/// Windows from large to the smallest there is, the last but one at 200 %.
pub(super) const WINDOWS: [(Vec2, f32); 5] = [
    (Vec2::new(1440.0, 900.0), 1.0),
    (Vec2::new(1000.0, 700.0), 1.0),
    (Vec2::new(640.0, 400.0), 1.0),
    (Vec2::new(1440.0, 900.0), 2.0),
    (Vec2::new(320.0, 200.0), 1.0),
];

pub(super) fn one(h: &Harness<'static, NodeCraftApp>, name: &str) -> Rect {
    h.query_all_by_label(name).last().unwrap_or_else(|| panic!("no {name}")).rect()
}

/// The run and its price are always in sight, at the end; everything else can be scrolled to, and none of
/// it leaves the window. A message stands over the form, not over the price.
#[test]
fn the_form_fits_every_window_with_its_run_and_price_in_sight() {
    let h = Harness::builder().with_size(WINDOWS[0].0).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), priced());
    let mut h = swap(h);
    h.state_mut().open_app_mode(PLACED);
    h.run();
    retype(&mut h, "Brief", "a long brief that has to break into several lines before it is over, as they do");
    retype(&mut h, "Brief", "a fox");
    let photo = nodecraft_media::encode_png(4, 4, &[90; 64], &Default::default()).unwrap();
    h.state_mut().app_file_chosen("photo", None, "photo.png", &photo);
    for (size, scale) in WINDOWS {
        let at = format!("{size:?} at {scale}");
        h.ctx.set_zoom_factor(scale);
        h.set_size(size);
        h.state_mut().notice = h.state_mut().notices.error("The file notes.txt is not a picture.");
        h.run_steps(20);
        let window = h.ctx.content_rect();
        let (undo, redo, done, price, run) = (one(&h, "Undo"), one(&h, "Redo"), one(&h, "Done"), one(&h, "No charge"), one(&h, "Run"));
        for (name, rect) in [("Undo", undo), ("Redo", redo), ("Done", done), ("No charge", price), ("Run", run)] {
            assert!(window.contains_rect(rect), "{at}: {name} at {rect:?}");
        }
        assert!(undo.right() <= redo.left() && redo.right() <= done.left(), "{at}");
        assert!(price.right() <= run.left() && (price.center().y - run.center().y).abs() < 2.0, "{at}: the price stands before the button");
        let message = one(&h, "The file notes.txt is not a picture.");
        assert!(message.bottom() < run.top() && message.top() > done.bottom(), "{at}: {message:?} covers {run:?}");
        for name in ["Use the example", "Choose a file…", "Remove", "Reset", "Send to canvas"] {
            h.query_all_by_label(name).last().unwrap().scroll_to_me();
            h.run_steps(30);
            let rect = one(&h, name);
            assert!(window.contains_rect(rect) && rect.bottom() <= run.top() && rect.top() >= done.bottom(), "{at}: {name} at {rect:?}");
        }
        assert_eq!(one(&h, "Run"), run, "{at}: it stays when the form is scrolled");
        assert_eq!(crate::a11y_check::unnamed_controls(&h), Vec::<String>::new(), "{at}");
    }
}

/// Why it can't run is said in words beside the button that is off, or over it in a narrow window.
#[test]
fn a_form_that_cannot_run_says_why_in_every_window() {
    let mut h = with_app();
    open(&mut h);
    let canvas = h.state().canvas;
    h.state_mut().session.dispatch("technique.remove", &json!({"canvas": V1})).unwrap();
    let why = "its technique version was removed; upgrade it to another version";
    assert_eq!(h.state_mut().session.dispatch("app.form", &json!({"canvas": canvas, "id": PLACED})).unwrap()["blocked"], json!(why));
    for (size, scale) in WINDOWS {
        h.ctx.set_zoom_factor(scale);
        h.set_size(size);
        h.run_steps(8);
        let (said, run, window) = (one(&h, why), one(&h, "Run"), h.ctx.content_rect());
        assert!(window.contains_rect(said) && !said.intersects(run), "{size:?} at {scale}: {said:?} {run:?}");
        assert!(h.query_all_by_role_and_label(egui::accesskit::Role::Button, "Run").last().unwrap().accesskit_node().is_disabled());
    }
}

#[test]
fn a_form_nobody_touches_asks_for_no_frame() {
    let mut h = opened();
    for motion in ["full", "less"] {
        h.state_mut().session.dispatch("view.motion.set", &json!({"motion": motion})).unwrap();
        h.hover_at(Pos2::new(1.0, 1.0));
        super::appearance::tests::assert_still(&mut h, "the form");
        h.hover_at(one(&h, "Run").center());
        // Until its tooltip is there.
        h.run_steps(50);
        super::appearance::tests::assert_still(&mut h, "the pointer on Run");
    }
}

/// Pictures of the form: `NODECRAFT_SHOTS=/abs/folder … nextest run --run-ignored only -E 'test(pictures_of_app_mode)'`.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_app_mode() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    for (at, size) in
        [("1440", Vec2::new(1440.0, 900.0)), ("1000", Vec2::new(1000.0, 700.0)), ("640", Vec2::new(640.0, 400.0)), ("320", Vec2::new(320.0, 200.0))]
    {
        let mut h = swap(super::appearance::look_tests::shell(priced(), size, crate::theme::ThemeKind::Dark));
        h.state_mut().open_app_mode(PLACED);
        h.run_steps(8);
        super::appearance::look_tests::save_both(&mut h, std::path::Path::new(&folder), &format!("app-{at}"));
        retype(&mut h, "Brief", "A fox in the snow, seen from the ground, with its breath in the cold air");
        let (w, tall) = (320u32, 200u32);
        let pixels: Vec<u8> = (0..tall).flat_map(|y| (0..w).flat_map(move |x| [(x * 255 / w) as u8, (y * 255 / tall) as u8, 170, 255])).collect();
        h.state_mut().app_file_chosen("photo", None, "gradient.png", &nodecraft_media::encode_png(w, tall, &pixels, &Default::default()).unwrap());
        h.run_steps(8);
        super::appearance::look_tests::save_both(&mut h, std::path::Path::new(&folder), &format!("app-{at}-filled"));
        let canvas = h.state().canvas;
        let session = &mut h.state_mut().session;
        session.dispatch("node.param_set", &json!({"canvas": canvas, "id": PLACED, "name": "find", "value": Value::Text(String::new())})).unwrap();
        h.state_mut().notice = h.state_mut().notices.error("The file notes.txt is not a picture this input takes.");
        h.run_steps(8);
        super::appearance::look_tests::save_both(&mut h, std::path::Path::new(&folder), &format!("app-{at}-blocked"));
    }
}
