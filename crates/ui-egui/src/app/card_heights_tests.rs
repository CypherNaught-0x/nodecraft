//! How tall cards are on canvases of both kinds, on projects as they are saved, and pictures of it.
use super::card_surface_tests::pictured;
use super::*;
use nodecraft_graph::CardLayout;
use nodecraft_types::{AssetRef, GenerationId, MediaMeta};

/// A gradient with a disc, of any shape.
fn picture(width: u32, height: u32) -> Vec<u8> {
    let mut rgba = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let (fx, fy) = (x as f32 / width as f32, y as f32 / height as f32);
            let disc = (x as f32 - width as f32 * 0.6).hypot(y as f32 - height as f32 * 0.4) < width.min(height) as f32 * 0.16;
            let color = if disc { [250, 214, 150] } else { [(60.0 + 150.0 * fy) as u8, (70.0 + 60.0 * fx) as u8, (130.0 - 50.0 * fy) as u8] };
            rgba.extend(color.into_iter().chain([255]));
        }
    }
    nodecraft_media::encode_png(width, height, &rgba, &Default::default()).unwrap()
}

struct Gallery {
    app: NodeCraftApp,
    next: u8,
    bottoms: [f32; 6],
}

impl Gallery {
    fn new(layout: CardLayout) -> Self {
        let mut app = NodeCraftApp::headless().unwrap();
        let canvas = app.canvas;
        let old: Vec<_> = app.session.document().canvases()[&canvas].nodes().keys().copied().collect();
        for id in old {
            app.session.dispatch("node.remove", &json!({"canvas": canvas, "id": id})).unwrap();
        }
        app.session.dispatch("canvas.set_card_layout", &json!({"canvas": canvas, "layout": layout})).unwrap();
        Self { app, next: 0, bottoms: [0.0; 6] }
    }

    fn image(&mut self, width: u32, height: u32) -> Value {
        let hash = self.app.session.import_asset(&picture(width, height)).unwrap();
        Value::Media(AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta { width: Some(width), height: Some(height), ..Default::default() } })
    }

    /// In the column with the most room, with these results.
    fn add(&mut self, kind: &str, title: &str, params: &[(&str, Value)], results: Vec<Value>) -> NodeId {
        self.next += 1;
        let (id, canvas) = (NodeId::from_bytes([self.next; 16]), self.app.canvas);
        let values = params.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect();
        let mut node = self.app.session.kinds().get(kind).unwrap().instantiate_instance(id, Default::default(), &values).unwrap();
        node.title = title.into();
        let (column, bottom) = self.bottoms.iter_mut().enumerate().min_by(|a, b| a.1.total_cmp(b.1)).unwrap();
        node.pos = nodecraft_graph::Position { x: 360.0 * column as f32, y: *bottom };
        self.app.session.dispatch("node.add", &json!({"canvas": canvas, "node": node})).unwrap();
        for (n, value) in results.into_iter().enumerate() {
            let made = nodecraft_graph::Generation::new(GenerationId::from_bytes([self.next.wrapping_mul(16).wrapping_add(n as u8 + 1); 16]), vec![value]);
            self.app.session.dispatch("run.record", &json!({"canvas": canvas, "results": [{"node": id, "generation": made}]})).unwrap();
        }
        let node = &self.app.session.document().canvases()[&canvas].nodes()[&id];
        *bottom += payload_rect(&self.app.session, canvas, node, self.app.theme.tokens()).height() + 40.0;
        id
    }
}

fn text(words: &str) -> Value {
    Value::Text(words.into())
}

pub(super) fn gallery(layout: CardLayout) -> NodeCraftApp {
    let mut g = Gallery::new(layout);
    let model = ("model", text("openai-images.sunburst"));
    let prompt = ("prompt", text("Same ridge, ten minutes later. Keep the haze."));
    let long = (
        "prompt",
        text(
            "A wide view over dunes at dusk, low sun behind the ridge, long shadows, thin haze over the valley, nobody in the frame. Keep the colours calm and leave room at the top for a title.\n\nNo birds.",
        ),
    );
    let (wide, square, tall) = (g.image(720, 480), g.image(480, 480), g.image(400, 600));
    g.add("generation.image", "New", std::slice::from_ref(&model), vec![]);
    g.add("generation.image", "Landscape", &[model.clone(), prompt.clone()], vec![wide.clone(), wide.clone(), wide.clone()]);
    g.add("generation.image", "Square", &[model.clone(), long.clone()], vec![square.clone()]);
    g.add("generation.image", "Upright", &[model, prompt], vec![tall.clone()]);
    g.add("source.image", "Picture, wide", &[("asset", wide.clone())], vec![]);
    g.add("source.image", "Picture, upright", &[("asset", tall)], vec![]);
    g.add("source.image", "", &[], vec![]);
    let grade = g.add("image.grade", "Colour grade", &[], vec![]);
    // The wire it gets below gives it a picture.
    let column = g.app.session.document().canvases()[&g.app.canvas].nodes()[&grade].pos.x / 360.0;
    if layout == CardLayout::Compact {
        g.bottoms[column as usize] += 200.0;
    }
    g.add("image.grade", "Graded", &[], vec![wide.clone()]);
    g.add("image.crop", "", &[], vec![]);
    let answer = "The desert keeps its own time.\n\nBy noon the ridge has moved a hand's width, and nobody has seen it go. By dusk it has moved back.";
    g.add("generation.text", "Narration", std::slice::from_ref(&long), vec![text(answer), text("Short.")]);
    g.add("generation.text", "New text", &[], vec![]);
    g.add("generation.audio", "Voice", &[("prompt", text("The desert keeps its own time."))], vec![]);
    g.add("generation.video", "", &[], vec![]);
    let words = g.add("source.text", "Mood", &[("text", text("Dunes at dusk, low sun behind the ridge."))], vec![]);
    g.add("source.text", "Story", &[("text", text(&"The wind draws lines on the sand and takes them back. ".repeat(12)))], vec![]);
    let join = g.add("text.concat", "", &[], vec![]);
    g.add("structure.router", "", &[], vec![]);
    g.add("media.export", "", &[], vec![]);
    g.add("source.document", "", &[], vec![]);
    g.add("source.audio", "", &[], vec![]);
    g.add("source.folder", "", &[], vec![]);
    let canvas = g.app.canvas;
    for (n, (from, to)) in [(NodeId::from_bytes([5; 16]), grade), (words, join)].into_iter().enumerate() {
        let nodes = g.app.session.document().canvases()[&canvas].nodes();
        let (out, into) = (nodes[&from].outputs[0].name.clone(), nodes[&to].inputs[0].name.clone());
        let edge = json!({"id": nodecraft_types::EdgeId::from_bytes([n as u8 + 1; 16]), "from": {"node": from, "port": out}, "to": {"node": to, "port": into}, "order": 0});
        g.app.session.dispatch("edge.connect", &json!({"canvas": canvas, "edge": edge})).unwrap();
    }
    g.app
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_cards_as_tall_as_what_they_show() {
    for (name, layout) in [("roomy", CardLayout::Roomy), ("compact", CardLayout::Compact)] {
        pictured(&format!("heights-{name}"), Vec2::new(2260.0, 1900.0), gallery(layout), |h| {
            h.state_mut().view = CanvasView { zoom: 1.0, pan: Vec2::new(90.0, 100.0) };
            h.state_mut().selection.only(NodeId::from_bytes([2; 16]));
            h.run_steps(30);
        });
    }
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_an_old_canvas_tidied_up() {
    let entry = nodecraft_engine::templates::entries().unwrap().into_iter().next().unwrap();
    for tidied in [false, true] {
        let app = NodeCraftApp::from_session(published(&entry.id), entry.canvas).unwrap();
        pictured(if tidied { "tidy-after" } else { "tidy-before" }, Vec2::new(1440.0, 900.0), app, |h| {
            let ctx = h.ctx.clone();
            if tidied {
                assert!(h.state_mut().tidy_up(&ctx, None));
            }
            h.run_steps(5);
            h.state_mut().dispatch_navigation(&ctx, "canvas.fit_all", &json!({})).unwrap();
            h.run_steps(30);
        });
    }
}

/// Where the bottom edges of all cards of a project are, and where they were.
fn bottoms(app: &mut NodeCraftApp, canvas: CanvasId) -> Vec<(String, f32, f32)> {
    app.navigation.geometry.refresh(&mut app.session, canvas, app.theme);
    let t = app.theme.tokens();
    let scene = &app.session.document().canvases()[&canvas];
    let wires = card::Wires::of(scene);
    let edge = |node: &Node| {
        let admitted = admission::admit_uncached(&app.session, node);
        let before = node.pos.y + card::height_before(node, &admission::basis(Some(scene), Some(&wires), node, admitted.as_ref()), t);
        (format!("{} in {}", node.kind, scene.title()), app.navigation.geometry.rects[&node.id].bottom(), before)
    };
    scene.nodes().values().map(edge).collect()
}

/// The project a bundled template was published as.
pub(super) fn published(id: &str) -> Session {
    Session::with_storage(nodecraft_engine::templates::load(id).unwrap(), Box::<nodecraft_format::MemoryStorage>::default()).unwrap()
}

#[test]
fn no_card_of_a_template_reaches_lower_than_it_did() {
    let mut seen = 0;
    for entry in nodecraft_engine::templates::entries().unwrap() {
        // As it was published. Adding it to a project arranges it.
        let mut app = NodeCraftApp::from_session(published(&entry.id), entry.canvas).unwrap();
        assert_eq!(app.card_heights(), CardLayout::Compact, "it was arranged before cards could be taller");
        for (name, now, before) in bottoms(&mut app, entry.canvas) {
            assert!(now <= before + 0.01, "{name}: {now}, before {before}");
            seen += 1;
        }
    }
    assert!(seen > 50, "{seen}");
}

#[test]
fn no_card_of_a_canvas_with_results_and_wires_reaches_lower_than_it_did() {
    let mut app = gallery(CardLayout::Compact);
    let canvas = app.canvas;
    for (name, now, before) in bottoms(&mut app, canvas) {
        assert!(now <= before + 0.01, "{name}: {now}, before {before}");
    }
}

/// The same for a new card of every kind there is, and on a new canvas they stay within what commands
/// leave between cards.
#[test]
fn no_new_card_of_any_kind_reaches_lower_than_it_did() {
    use nodecraft_engine::card_layout_cmds::CARD_STEP;
    let mut app = super::card_states_tests::all_kinds(7, false);
    let canvas = app.canvas;
    app.navigation.geometry.refresh(&mut app.session, canvas, app.theme);
    for (id, node) in app.session.document().canvases()[&canvas].nodes() {
        assert!(app.navigation.geometry.rects[id].height() <= CARD_STEP, "{} is {}", node.kind, app.navigation.geometry.rects[id].height());
    }
    app.session.dispatch("canvas.set_card_layout", &json!({"canvas": canvas, "layout": "compact"})).unwrap();
    let edges = bottoms(&mut app, canvas);
    assert!(edges.len() > 50, "{}", edges.len());
    for (name, now, before) in edges {
        assert!(now <= before + 0.01, "{name}: {now}, before {before}");
    }
}

/// The cap a saved canvas rests on is what cards measured when it was arranged. A token that changes must
/// not change it.
#[test]
fn what_cards_measured_is_remembered() {
    let app = NodeCraftApp::headless().unwrap();
    let t = app.theme.tokens();
    let of = |kind: &str| {
        let kind = app.session.kinds().get(kind).unwrap();
        let node = kind.instantiate_instance(NodeId::from_bytes([1; 16]), Default::default(), &Default::default()).unwrap();
        card::height_before(&node, &card::Basis::on(None, None, &node, Some(kind.descriptor()), None, None), t)
    };
    let kinds = ["source.text", "source.image", "image.grade", "structure.router", "text.concat", "media.export", "generation.audio", "structure.deck"];
    assert_eq!(kinds.map(of), [141.0, 82.0, 564.0, 64.0, 681.0, 333.0, 475.0, 401.0]);
}

#[test]
fn a_new_canvas_has_room_for_what_its_cards_show_and_an_old_one_can_be_given_it() {
    let app = NodeCraftApp::headless().unwrap();
    assert_eq!(app.session.document().canvases()[&app.canvas].card_layout(), CardLayout::Roomy);
    let upright = NodeId::from_bytes([6; 16]);
    let height = |app: &NodeCraftApp| {
        let node = &app.session.document().canvases()[&app.canvas].nodes()[&upright];
        payload_rect(&app.session, app.canvas, node, app.theme.tokens()).height()
    };
    let mut app = gallery(CardLayout::Compact);
    let low = height(&app);
    app.session.dispatch("canvas.set_card_layout", &json!({"canvas": app.canvas, "layout": "roomy"})).unwrap();
    assert!(height(&app) > low + 100.0, "an upright picture has all of its height: {low} -> {}", height(&app));
    app.session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(height(&app), low);
}

/// Commands stack cards they don't know the size of.
#[test]
fn cards_stay_within_the_room_commands_leave_between_them() {
    use nodecraft_engine::card_layout_cmds::{CARD_STEP, LOW_SOURCE_STEP, SOURCE_STEP};
    for (layout, source) in [(CardLayout::Roomy, SOURCE_STEP), (CardLayout::Compact, LOW_SOURCE_STEP)] {
        let mut app = gallery(layout);
        let canvas = app.canvas;
        app.navigation.geometry.refresh(&mut app.session, canvas, app.theme);
        for node in app.session.document().canvases()[&canvas].nodes().values() {
            // A folder is never placed for what it holds.
            let room = if node.kind.starts_with("source.") && node.kind != "source.folder" { source } else { CARD_STEP };
            let tall = app.navigation.geometry.rects[&node.id].height();
            assert!(tall + app.theme.tokens().space_s <= room, "{} is {tall} tall on a {layout:?} canvas", node.kind);
        }
    }
}

fn overlaps(app: &mut NodeCraftApp) -> usize {
    let canvas = app.canvas;
    app.navigation.geometry.refresh(&mut app.session, canvas, app.theme);
    let rects: Vec<_> = app.navigation.geometry.rects.values().copied().collect();
    rects.iter().enumerate().map(|(n, a)| rects.iter().skip(n + 1).filter(|b| a.intersects(**b)).count()).sum()
}

#[test]
fn tidying_up_lets_the_cards_of_an_old_canvas_grow_and_moves_them_apart_in_one_step() {
    use egui_kittest::kittest::Queryable as _;
    for by_menu in [true, false] {
        let app = gallery(CardLayout::Compact);
        let canvas = app.canvas;
        let before = app.session.document().clone();
        let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(1440.0, 900.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        h.state_mut().view = CanvasView { zoom: 1.0, pan: Vec2::new(96.0, 170.0) };
        let node = NodeId::from_bytes([2; 16]);
        h.state_mut().selection.only(node);
        h.run_steps(5);
        if by_menu {
            card_toolbar::press(&mut h, card::MENU);
            h.run_steps(3);
            h.get_by_label(layout::TIDY).click();
        } else {
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
            h.run_steps(3);
            h.event(egui::Event::Text("tidy up".into()));
            h.run_steps(3);
            h.key_press(egui::Key::Enter);
        }
        h.run_steps(5);
        assert_eq!(h.state().notice, None, "by menu {by_menu}");
        assert_eq!(h.state().session.document().canvases()[&canvas].card_layout(), CardLayout::Roomy, "by menu {by_menu}");
        assert_eq!(overlaps(h.state_mut()), 0, "by menu {by_menu}");
        h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
        let positions = |document: &nodecraft_graph::Project| document.canvases()[&canvas].nodes().values().map(|node| (node.id, node.pos)).collect::<Vec<_>>();
        assert_eq!(positions(h.state().session.document()), positions(&before), "one step");
        assert_eq!(h.state().session.document().canvases()[&canvas].card_layout(), CardLayout::Compact);
    }
}

#[test]
fn a_canvas_with_one_card_is_tidied_up_as_well() {
    let ctx = egui::Context::default();
    let mut app = Gallery::new(CardLayout::Compact);
    app.add("source.image", "", &[], vec![]);
    let mut app = app.app;
    assert!(app.tidy_up(&ctx, None), "{:?}", app.notice);
    assert_eq!(app.card_heights(), CardLayout::Roomy);
}

#[test]
fn tidying_up_takes_cards_nothing_here_can_show_along() {
    let ctx = egui::Context::default();
    let mut app = gallery(CardLayout::Compact);
    let canvas = app.canvas;
    for (n, x) in [(200, 0.0), (201, 30.0)] {
        let mut node = Node::new(NodeId::from_bytes([n; 16]), "missing.plugin");
        node.pos = nodecraft_graph::Position { x, y: 60.0 };
        app.session.dispatch("node.add", &json!({"canvas": canvas, "node": node})).unwrap();
    }
    assert!(app.tidy_up(&ctx, None), "{:?}", app.notice);
    assert_eq!(app.card_heights(), CardLayout::Roomy);
    assert_eq!(overlaps(&mut app), 0);
}

/// Two fields on the gallery, one of them folded up, and cards in neither.
#[test]
fn tidying_up_keeps_fields_together_and_fits_them_to_their_cards() {
    let ctx = egui::Context::default();
    let mut app = gallery(CardLayout::Compact);
    let canvas = app.canvas;
    let fields = [[2_u8, 3, 9], [5, 6, 12]].map(|cards| (nodecraft_types::FieldId::from_bytes([cards[0]; 16]), cards.map(|n| NodeId::from_bytes([n; 16]))));
    for (n, (id, cards)) in fields.iter().enumerate() {
        let field = json!({"id": id, "title": "Field", "rect": {"pos": {"x": 40.0, "y": 900.0 * n as f32}, "width": 400.0, "height": 300.0}});
        app.session.dispatch("field.create", &json!({"canvas": canvas, "field": field, "nodes": cards})).unwrap();
    }
    app.session.dispatch("field.update", &json!({"canvas": canvas, "field": fields[1].0, "collapsed": true})).unwrap();
    let before = app.session.document().clone();
    assert!(app.tidy_up(&ctx, None), "{:?}", app.notice);
    assert_eq!(overlaps(&mut app), 0);
    let frames = fields.map(|(id, cards)| {
        let rect = app.session.document().canvases()[&canvas].fields()[&id].rect;
        (Rect::from_min_size(Pos2::new(rect.pos.x, rect.pos.y), Vec2::new(rect.width, rect.height)), cards)
    });
    assert!(!frames[0].0.intersects(frames[1].0), "{frames:?}");
    let header = app.theme.tokens().field_header_height;
    for (id, rect) in &app.navigation.geometry.rects {
        for (frame, cards) in &frames {
            let under_header = frame.with_min_y(frame.top() + header);
            assert!(if cards.contains(id) { under_header.contains_rect(*rect) } else { !frame.intersects(*rect) }, "{id}: {rect:?} {frame:?}");
        }
    }
    let after = app.session.document().clone();
    assert!(app.tidy_up(&ctx, None), "{:?}", app.notice);
    assert_eq!(app.session.document(), &after, "it is tidy already");
    app.session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(app.session.document(), &before, "one step takes back cards, fields and heights");
}
