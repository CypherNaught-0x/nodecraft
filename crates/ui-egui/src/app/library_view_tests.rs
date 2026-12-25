//! The Techniques panel (#96): place a project's version, keep it in the library, and place it
//! from the library in another project.
use super::*;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_engine::library::MemoryLibrary;
use nodecraft_types::TechniqueId;

const V1: CanvasId = CanvasId::from_bytes([0x71; 16]);
const T: TechniqueId = TechniqueId::from_bytes([0x7e; 16]);

fn harness_on(store: &MemoryLibrary) -> Harness<'static, NodeCraftApp> {
    Harness::builder()
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(120)
        .with_size(Vec2::new(1000.0, 700.0))
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), NodeCraftApp::headless_with_library(Box::new(store.clone())).unwrap())
}

/// A project on `store` with its text node published as V1 of technique "Echo".
fn publishing(store: &MemoryLibrary) -> Harness<'static, NodeCraftApp> {
    let mut h = harness_on(store);
    let app = h.state_mut();
    let canvas = app.canvas;
    let text = app.session.document().canvases().get(&canvas).unwrap().nodes().values().find(|n| n.kind == "source.text").unwrap().id;
    let params = json!({"canvas": canvas, "published": V1, "seed": NodeId::from_bytes([40; 16]), "technique": T,
        "name": "Echo", "outputs": [{"node": text, "name": "Text"}]});
    app.session.dispatch("technique.publish", &params).unwrap();
    h.run();
    h
}

fn open_panel(h: &mut Harness<'static, NodeCraftApp>) {
    crate::app::topbar_tests::open_entry(h, "Techniques");
    h.run();
    assert!(h.state().library.open);
}

/// The technique nodes on the open canvas.
fn placed(h: &Harness<'static, NodeCraftApp>) -> Vec<Node> {
    let app = h.state();
    app.session.document().canvases().get(&app.canvas).unwrap().nodes().values().filter(|n| n.kind == nodecraft_nodes::technique::ID).cloned().collect()
}

#[test]
fn a_project_version_is_placed_in_free_space_in_the_view_and_selected() {
    let mut h = publishing(&MemoryLibrary::default());
    open_panel(&mut h);
    assert!(h.query_by_label("Echo · v1").is_some());
    assert!(h.query_by_label_contains("The library is empty").is_some());
    let before = h.state().session.document().clone();
    let expected = h.state().view.to_world(h.state().viewport.min, h.state().usable_canvas(h.state().theme.tokens()).center());
    h.get_by_label("Place").click();
    h.run();
    let nodes = placed(&h);
    assert_eq!(nodes.len(), 1, "{:?}", h.state().notice);
    assert!(h.state().selection.contains(nodes[0].id));
    // Local evaluation may finish during the pointer-driven frame and append a history
    // strip. Placement centers the fresh command payload, before that later graph edit.
    let mut created = nodes[0].clone();
    created.history.clear();
    created.active = None;
    super::free_spot::assert_placed(h.state(), &created, expected);
    assert_eq!(nodecraft_nodes::technique::interface(&nodes[0]).unwrap().canvas, V1);
    let app = h.state_mut();
    app.session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(app.session.document(), &before, "placing is one undo step");
}

#[test]
fn a_version_kept_in_the_library_is_placed_in_another_project_and_outlives_removal() {
    let store = MemoryLibrary::default();
    let mut a = publishing(&store);
    open_panel(&mut a);
    a.get_by_label("Add to library").click();
    a.run();
    assert!(a.query_by_label("In library").is_some(), "{:?}", a.state().notice);
    assert_eq!(store.saved().unwrap().versions().count(), 1);

    let mut b = harness_on(&store);
    open_panel(&mut b);
    assert!(b.query_by_label_contains("Nothing published yet").is_some());
    assert!(b.query_by_label("Echo · v1").is_some(), "the library lists A's version");
    b.get_by_label("Place").click();
    b.run();
    let nodes = placed(&b);
    assert_eq!(nodes.len(), 1, "{:?}", b.state().notice);
    let copy = nodecraft_nodes::technique::interface(&nodes[0]).unwrap().canvas;
    let info = b.state().session.document().canvases().get(&copy).unwrap().technique_info().unwrap().clone();
    assert_eq!((info.id, info.version), (T, 1));
    assert_ne!(copy, V1, "the copy takes a new id");
    // Now the project has it too, beside the library's entry.
    assert_eq!(b.get_all_by_label("Echo · v1").count(), 2);

    // #1111: the first click only asks; Keep and Escape both answer no.
    b.get_by_label("Remove").click();
    b.run();
    assert!(b.query_by_label("Remove Echo v1?").is_some());
    assert_eq!(store.saved().unwrap().versions().count(), 1, "nothing is removed on the first click");
    assert!(b.get_by_label("Keep").is_focused(), "focus starts on Keep");
    b.get_by_label("Keep").click();
    b.run();
    assert!(b.query_by_label("Remove Echo v1?").is_none());
    b.get_by_label("Remove").click();
    b.run();
    b.key_press(egui::Key::Escape);
    b.run();
    assert!(b.query_by_label("Remove Echo v1?").is_none(), "Escape keeps it");
    assert!(b.state().library.open, "Escape answered the question; the panel stays");
    assert_eq!(store.saved().unwrap().versions().count(), 1);
    b.get_by_label("Remove").click();
    b.run();
    b.get_by_label("Remove").click();
    b.run();
    assert!(b.query_by_label_contains("The library is empty").is_some(), "{:?}", b.state().notice);
    assert_eq!(store.saved().unwrap().versions().count(), 0);
    assert_eq!(placed(&b).len(), 1, "the project keeps its copy");
    assert!(b.state().session.document().canvases().contains_key(&copy));
}

/// Takes the last publishing back and publishes something else as version 1; the canvas and its text card.
fn another_version_1(h: &mut Harness<'static, NodeCraftApp>) -> (CanvasId, NodeId) {
    let app = h.state_mut();
    app.session.dispatch("edit.undo", &json!({})).unwrap();
    let canvas = app.canvas;
    let text = app.session.document().canvases()[&canvas].nodes().values().find(|n| n.kind == "source.text").unwrap().id;
    let value = json!({"canvas": canvas, "id": text, "name": "text", "value": {"type": "text", "value": "Something else"}});
    app.session.dispatch("node.param_set", &value).unwrap();
    let publish = json!({"canvas": canvas, "published": CanvasId::from_bytes([0x72; 16]), "seed": NodeId::from_bytes([41; 16]), "technique": T,
        "name": "Echo", "outputs": [{"node": text, "name": "Text"}]});
    assert_eq!(app.session.dispatch("technique.publish", &publish).unwrap()["version"], json!(1));
    h.run();
    (canvas, text)
}

/// Going back to before a version was published frees its number. The next version 1 is something else
/// than the one the library kept: it isn't "In library", and the library's isn't this project's.
#[test]
fn another_version_with_the_same_number_is_told_apart_from_the_librarys() {
    let store = MemoryLibrary::default();
    let mut h = publishing(&store);
    open_panel(&mut h);
    h.get_by_label("Add to library").click();
    h.run();
    assert!(h.query_by_label("In library").is_some());
    let differs = "The library has a different version 1, so this one can't be added. The next version you publish can.";
    let elsewhere = "Not the version 1 this project has. Place it in another project.";
    assert!(h.query_by_label(differs).is_none() && h.query_by_label(elsewhere).is_none());

    let (canvas, text) = another_version_1(&mut h);
    assert!(h.query_by_label("In library").is_none(), "it isn't");
    assert!(h.query_by_label(differs).is_some() && h.query_by_label(elsewhere).is_some());
    assert!(h.get_by_label("Add to library").accesskit_node().is_disabled());
    let places: Vec<bool> = h.get_all_by_label("Place").map(|button| button.accesskit_node().is_disabled()).collect();
    assert_eq!(places[..2], [false, true], "the project's own can be placed, the library's can't");

    // The one the library has, back again, is that one.
    for _ in 0..2 {
        h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    }
    h.state_mut()
        .session
        .dispatch(
            "technique.publish",
            &json!({"canvas": canvas, "published": V1, "seed": NodeId::from_bytes([40; 16]), "technique": T,
        "name": "Echo", "outputs": [{"node": text, "name": "Text"}]}),
        )
        .unwrap();
    h.run();
    assert!(h.query_by_label("In library").is_some());
}

#[test]
fn a_library_shader_is_placed_as_a_card_and_removed() {
    let mut h = harness_on(&MemoryLibrary::default());
    let app = h.state_mut();
    let (canvas, card) = (app.canvas, NodeId::from_bytes([0x5a; 16]));
    app.session.dispatch("node.create", &json!({"canvas": canvas, "id": card, "kind": nodecraft_nodes::shader::ID, "pos": {"x": 0, "y": 0}})).unwrap();
    app.session.dispatch("shader.save", &json!({"canvas": canvas, "id": card, "name": "Glow"})).unwrap();
    h.run();
    open_panel(&mut h);
    assert!(h.query_by_label("Glow · v1").is_some());
    h.get_by_label("Place").click();
    h.run();
    let app = h.state();
    let shaders: Vec<&Node> = app
        .session
        .document()
        .canvases()
        .get(&app.canvas)
        .unwrap()
        .nodes()
        .values()
        .filter(|n| n.kind == nodecraft_nodes::shader::ID && n.id != card)
        .collect();
    assert_eq!(shaders.len(), 1, "{:?}", app.notice);
    assert_eq!(shaders[0].title, "Glow");
    assert_eq!(nodecraft_nodes::shader::pinned(shaders[0]).map(|pin| pin.version), Some(1));
    assert!(app.selection.contains(shaders[0].id));
    h.get_by_label("Remove").click();
    h.run();
    assert!(h.query_by_label("Remove Glow and its versions?").is_some(), "#1111: the first click asks");
    assert!(h.query_by_label("Glow · v1").is_none(), "the question replaces the row");
    h.get_by_label("Keep").click();
    h.run();
    assert!(h.query_by_label("Glow · v1").is_some(), "Keep leaves it");
    h.get_by_label("Remove").click();
    h.run();
    assert!(h.get_by_label("Keep").is_focused(), "focus starts on Keep");
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.query_by_label("Glow · v1").is_some(), "Escape keeps it");
    // A question left on another tab is dropped, not left waiting.
    h.get_by_label("Remove").click();
    h.run();
    h.state_mut().library.browsers.tab = super::library_browsers::Tab::Assets;
    h.run();
    h.state_mut().library.browsers.tab = super::library_browsers::Tab::Library;
    h.run();
    assert!(h.query_by_label("Remove Glow and its versions?").is_none(), "switching tabs answers Keep");
    h.get_by_label("Remove").click();
    h.run();
    h.get_by_label("Remove").click();
    h.run();
    assert!(h.query_by_label_contains("No shaders saved yet").is_some(), "{:?}", h.state().notice);
}

/// Draws the panel with two versions that share a number.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS=<folder>"]
fn pictures_of_two_versions_with_one_number() {
    let dir = std::path::PathBuf::from(std::env::var_os("NODECRAFT_SHOTS").unwrap());
    let mut h = publishing(&MemoryLibrary::default());
    open_panel(&mut h);
    h.get_by_label("Add to library").click();
    h.run();
    another_version_1(&mut h);
    for (theme, name) in [(crate::theme::ThemeKind::Dark, "library-one-number-dark.png"), (crate::theme::ThemeKind::Light, "library-one-number-light.png")] {
        h.state_mut().theme = theme;
        let mut shot = Harness::builder().wgpu().with_size(Vec2::new(1200.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), h.into_state());
        crate::theme::apply(&shot.ctx, theme);
        shot.run();
        shot.render().unwrap().save(dir.join(name)).unwrap();
        h = shot;
    }
}

#[test]
#[ignore = "manual public-safe capture; LIBRARY96_RENDER_DIR"]
fn library96_visual() {
    let dir = std::path::PathBuf::from(std::env::var_os("LIBRARY96_RENDER_DIR").unwrap());
    let store = MemoryLibrary::default();
    let mut h = publishing(&store);
    open_panel(&mut h);
    h.get_by_label("Add to library").click();
    h.run();
    h.get_all_by_label("Place").next().unwrap().click();
    h.run();
    for (theme, name) in [(crate::theme::ThemeKind::Dark, "library96-dark.png"), (crate::theme::ThemeKind::Light, "library96-light.png")] {
        h.state_mut().theme = theme;
        let mut shot = Harness::builder().wgpu().with_size(Vec2::new(1200.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), h.into_state());
        crate::theme::apply(&shot.ctx, theme);
        shot.run();
        shot.render().unwrap().save(dir.join(name)).unwrap();
        h = Harness::builder().with_size(Vec2::new(1200.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), shot.into_state());
    }
}

/// A Higgsfield account that is never reached: publishing plans the run but sends nothing.
struct Unreachable;
impl nodecraft_providers::Http for Unreachable {
    fn send(
        &self,
        _: nodecraft_providers::HttpRequest,
    ) -> nodecraft_providers::BoxFuture<'_, Result<nodecraft_providers::HttpResponse, nodecraft_providers::ProviderError>> {
        Box::pin(async { Err(nodecraft_providers::ProviderError::new(nodecraft_providers::ErrorKind::Network, "offline")) })
    }
    fn send_no_redirect(
        &self,
        _: nodecraft_providers::HttpRequest,
    ) -> nodecraft_providers::BoxFuture<'_, Result<nodecraft_providers::HttpResponse, nodecraft_providers::ProviderError>> {
        Box::pin(async { Err(nodecraft_providers::ProviderError::new(nodecraft_providers::ErrorKind::Network, "offline")) })
    }
}

#[test]
fn a_library_version_using_a_soul_id_says_it_runs_only_on_the_training_account() {
    let store = MemoryLibrary::default();
    let mut h = harness_on(&store);
    let app = h.state_mut();
    let canvas = app.canvas;
    let soul = NodeId::from_bytes([77; 16]);
    let values = [
        ("model".to_owned(), Value::Text("higgsfield.soul-2".into())),
        ("prompt".to_owned(), Value::Text("a portrait".into())),
        ("custom_reference_id".to_owned(), Value::Text("7c9e6679-7425-40de-944b-e07fc1f90ae7".into())),
    ]
    .into();
    let node = app.session.kinds().get("generation.image").unwrap().instantiate_instance(soul, BTreeMap::new(), &values).unwrap();
    app.session.dispatch("node.add", &json!({"canvas": canvas, "node": node})).unwrap();
    let mut routing = nodecraft_engine::provider_routing::ProviderRouting::new();
    let key = nodecraft_providers::secrets::Secret::new("fixture-key-id-0003:fixture-secret-not-real-0003").unwrap();
    let higgsfield = nodecraft_providers::higgsfield::Higgsfield::new(key, std::sync::Arc::new(Unreachable));
    let binding = routing.bind_default(std::sync::Arc::new(higgsfield)).unwrap();
    routing.select(soul, "higgsfield", binding.target()).unwrap();
    app.session.set_provider_routing(routing).unwrap();
    let params = json!({"canvas": canvas, "published": V1, "seed": NodeId::from_bytes([41; 16]), "technique": T,
        "name": "Portrait", "outputs": [{"node": soul, "name": "Portrait"}]});
    app.session.dispatch("technique.publish", &params).unwrap();
    app.session.dispatch("library.add", &json!({"canvas": V1})).unwrap();
    h.run();
    open_panel(&mut h);
    h.run();
    assert!(h.query_by_label_contains("Uses a Higgsfield Soul ID").is_some(), "the library entry says it is account-bound");
}
