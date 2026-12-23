//! Whole canvases to look at: cards with prices, results and wires on a saved and on a new canvas, and every
//! template that comes with the app. `NODECRAFT_SHOTS` names the folder.
use super::super::card_surface_tests::picture;
use super::*;
use nodecraft_types::{AssetRef, GenerationId, MediaMeta};

const WINDOW: Vec2 = Vec2::new(1200.0, 850.0);

fn id(n: u8) -> NodeId {
    NodeId::from_bytes([n; 16])
}

fn text(words: &str) -> Value {
    Value::Text(words.into())
}

/// An empty canvas whose cards have prices, saved as `layout` says.
fn board(layout: &str) -> NodeCraftApp {
    let catalog = MOCK_IMAGE.replace(
        "label = \"Aspect\"\ncontrol = { type = \"choice\", options = [",
        "label = \"Aspect\"\ncontrol = { type = \"choice\", options = [{ value = \"3:2\", label = \"3:2\" }, ",
    );
    let (h, _) = scene_in_catalog("mock-square", false, &catalog);
    let mut app = h.into_state();
    app.session.dispatch("node.remove", &json!({"canvas": C, "id": N})).unwrap();
    app.session.dispatch("canvas.set_card_layout", &json!({"canvas": C, "layout": layout})).unwrap();
    app
}

fn card(app: &mut NodeCraftApp, n: u8, kind: &str, title: &str, (x, y): (f64, f64), params: &[(&str, Value)]) {
    let values = params.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect();
    let mut node = app.session.kinds().get(kind).unwrap().instantiate_instance(id(n), Default::default(), &values).unwrap();
    node.title = title.into();
    node.pos = nodecraft_graph::Position { x: x as f32, y: y as f32 };
    app.session.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
}

fn landscape(app: &mut NodeCraftApp) -> Value {
    let hash = app.session.import_asset(&picture()).unwrap();
    Value::Media(AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta { width: Some(480), height: Some(270), ..Default::default() } })
}

fn result(app: &mut NodeCraftApp, n: u8, times: u8, value: &Value) {
    for i in 0..times {
        let made = nodecraft_graph::Generation::new(GenerationId::from_bytes([n * 8 + i; 16]), vec![value.clone()]);
        app.session.dispatch("run.record", &json!({"canvas": C, "results": [{"node": id(n), "generation": made}]})).unwrap();
    }
}

fn wire(app: &mut NodeCraftApp, n: u8, from: u8, to: u8, port: &str, order: u32) {
    let out = &app.session.document().canvases()[&C].nodes()[&id(from)].outputs[0].name;
    let edge = json!({"id": EdgeId::from_bytes([n; 16]), "from": {"node": id(from), "port": out}, "to": {"node": id(to), "port": port}, "order": order});
    app.session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
}

/// Draws `app` in a window of `size` and saves it, with the 8 points the harness leaves round it.
fn save(name: &str, size: Vec2, theme: ThemeKind, view: CanvasView, mut app: NodeCraftApp, scene: impl Fn(&mut Harness<'static, NodeCraftApp>)) {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    (app.view, app.centred, app.navigation.visible) = (view, true, false);
    let mut h = appearance::look_tests::shell(app, size + Vec2::splat(16.0), theme);
    for _ in 0..80 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    scene(&mut h);
    h.run_steps(20);
    std::fs::create_dir_all(&folder).unwrap();
    h.render().unwrap().save(std::path::Path::new(&folder).join(format!("{name}.png"))).unwrap();
}

/// Every price the cards show comes from the mock provider.
fn priced(app: &mut NodeCraftApp, cards: &[u8]) {
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(nodecraft_provider_testkit::mock::MockProvider::standard())).unwrap();
    for n in cards {
        routing.select(id(*n), "mock", binding.target()).unwrap();
    }
    app.session.set_provider_routing(routing).unwrap();
}

const KEEP: &str = "Same ridge, ten minutes later. Keep the haze.";

/// Words, a picture, what is made of them and what is done with it, as a saved project has it.
fn film() -> NodeCraftApp {
    let mut app = board("compact");
    let wide = landscape(&mut app);
    card(&mut app, 1, "source.text", "Mood", (0.0, 0.0), &[("text", text("Dunes at dusk, low sun behind the ridge. Nobody in the frame."))]);
    card(&mut app, 2, "source.image", "Dune reference", (0.0, 260.0), &[("asset", wide.clone())]);
    card(&mut app, 3, "generation.image", "Dune at dusk", (380.0, 0.0), &[("model", text("mock-edit")), ("prompt", text(KEEP))]);
    card(&mut app, 4, "image.grade", "Colour grade", (760.0, 160.0), &[]);
    result(&mut app, 3, 3, &wide);
    wire(&mut app, 1, 1, 3, "prompt", 0);
    wire(&mut app, 2, 2, 3, "image", 0);
    wire(&mut app, 3, 2, 4, "image", 0);
    priced(&mut app, &[3]);
    app
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_whole_canvases() {
    let view = CanvasView { zoom: 1.0, pan: Vec2::new(60.0, 140.0) };
    for (theme, name) in [(ThemeKind::Dark, "canvas-dark"), (ThemeKind::Light, "canvas-light")] {
        save(name, WINDOW, theme, view, film(), |h| h.state_mut().selection.only(id(3)));
    }

    let mut app = board("compact");
    let wide = landscape(&mut app);
    card(&mut app, 1, "source.text", "Lines", (0.0, 0.0), &[("text", text("The desert keeps its own time."))]);
    for n in 2..=6 {
        card(
            &mut app,
            n,
            "source.image",
            &format!("Dune {}", n - 1),
            (if n == 2 { 0.0 } else { -380.0 }, 260.0 + 300.0 * (f64::from(n) - 3.0).max(0.0)),
            &[("asset", wide.clone())],
        );
    }
    card(&mut app, 7, "video.timeline", "Rough cut", (380.0, 0.0), &[]);
    card(&mut app, 8, "media.export", "For the edit", (760.0, 0.0), &[]);
    for (i, n) in (2..=6).enumerate() {
        wire(&mut app, n, n, 7, "stills", i as u32);
    }
    wire(&mut app, 7, 7, 8, "video", 0);
    wire(&mut app, 8, 2, 8, "image", 0);
    save("inputs-dark", WINDOW, ThemeKind::Dark, view, app, |h| h.state_mut().selection.only(id(7)));

    let mut app = board("roomy");
    let wide = landscape(&mut app);
    card(&mut app, 3, "generation.image", "New", (0.0, 0.0), &[("model", text("mock-square")), ("aspect", text("3:2"))]);
    card(&mut app, 4, "generation.image", "Dune at dusk", (380.0, 0.0), &[("model", text("mock-square")), ("prompt", text(KEEP))]);
    card(&mut app, 5, "generation.image", "Square", (760.0, 0.0), &[("model", text("mock-square")), ("prompt", text("The same ridge from above."))]);
    result(&mut app, 4, 2, &wide);
    priced(&mut app, &[3, 4, 5]);
    save("new-canvas-dark", WINDOW, ThemeKind::Dark, view, app, |h| h.state_mut().selection.only(id(4)));
}

/// Every template as it opens, at a zoom that follows from where its cards are saved and so stays the same
/// when cards change.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_every_template() {
    for entry in nodecraft_engine::templates::entries().unwrap() {
        let mut app = NodeCraftApp::headless().unwrap();
        app.session.dispatch("template.add", &json!({"id": entry.id})).unwrap();
        app.canvas = entry.canvas;
        let mut around = Rect::NOTHING;
        for node in app.session.document().canvases()[&entry.canvas].nodes().values() {
            around |= Rect::from_min_size(Pos2::new(node.pos.x, node.pos.y - 20.0), Vec2::new(320.0, 600.0));
        }
        let room = Rect::from_min_max(Pos2::new(30.0, 90.0), Pos2::new(WINDOW.x - 30.0, WINDOW.y - 60.0));
        let zoom = (room.width() / around.width()).min(room.height() / around.height()).min(1.0);
        let view = CanvasView { zoom, pan: room.center().to_vec2() - around.center().to_vec2() * zoom };
        save(&format!("template-{}", entry.id), WINDOW, ThemeKind::Dark, view, app, |_| {});
    }
}
