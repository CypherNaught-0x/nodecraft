//! Everything a canvas can have on it at once, to look at in both themes, near and far, in a small window
//! and twice as large. `NODECRAFT_SHOTS` names the folder.
use super::card_surface_tests::{picture, pictured};
use super::*;
use crate::card::states::{Act, Cost, Going, Kind, Mark, Status};
use nodecraft_types::{AssetRef, CommentId, GenerationId, MediaMeta};

fn id(n: u8) -> NodeId {
    NodeId::from_bytes([n; 16])
}

const LONG: &str = "The second unit's dunes at dusk, take seven, with the haze and without the birds";

/// Long names, several wires into one port, wires back, up and down, a group open and one collapsed,
/// comments, somebody else's ring, a bypassed card and one in each of some states.
pub(in crate::app) fn everything() -> NodeCraftApp {
    let mut app = sharing::tests::shared();
    let canvas = app.canvas;
    let old: Vec<_> = app.session.document().canvases()[&canvas].nodes().keys().copied().collect();
    for id in old {
        app.session.dispatch("node.remove", &json!({"canvas": canvas, "id": id})).unwrap();
    }
    let text = |words: &str| Value::Text(words.into());
    let hash = app.session.import_asset(&picture()).unwrap();
    let wide =
        Value::Media(AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta { width: Some(480), height: Some(270), ..Default::default() } });
    let prompt = ("prompt", text("Slow push towards the sun, camera at knee height. The haze moves with it."));
    let cards = [
        (1, "source.text", LONG, (0.0, 0.0), vec![("text", text("Dunes at dusk, low sun behind the ridge."))]),
        (2, "source.image", "Dune reference", (0.0, 240.0), vec![("asset", wide.clone())]),
        (3, "source.image", "Another", (0.0, 560.0), vec![("asset", wide.clone())]),
        (4, "generation.video", LONG, (430.0, 0.0), vec![("model", text("seedance.2-5")), prompt]),
        (5, "image.grade", "Colour grade", (860.0, 0.0), vec![]),
        (6, "image.grade", "Off for now", (860.0, 560.0), vec![]),
        (7, "generation.image", "Dune at dusk", (430.0, 800.0), vec![("prompt", text("Same ridge, ten minutes later."))]),
        (8, "media.export", "", (1290.0, 0.0), vec![]),
        (9, "structure.router", "Unbreakable_name_of_a_router_that_goes_on_and_on", (1290.0, 560.0), vec![]),
        (10, "generation.text", "Back to the start", (1290.0, 700.0), vec![("prompt", text("Say what is seen."))]),
        (11, "structure.note", "", (0.0, 860.0), vec![("text", text("Ask about the birds."))]),
        (12, "text.concat", "In a closed group", (1290.0, 1200.0), vec![]),
        (13, "image.crop", "In an open group", (860.0, 1080.0), vec![]),
    ];
    for (n, kind, title, (x, y), params) in cards {
        let values = params.into_iter().map(|(name, value)| (name.into(), value)).collect();
        let mut node = app.session.kinds().get(kind).unwrap().instantiate_instance(id(n), Default::default(), &values).unwrap();
        node.title = title.into();
        node.pos = nodecraft_graph::Position { x, y };
        app.session.dispatch("node.add", &json!({"canvas": canvas, "node": node})).unwrap();
    }
    for (n, times) in [(6_u8, 1_u8), (7, 3)] {
        for i in 0..times {
            let made = nodecraft_graph::Generation::new(GenerationId::from_bytes([n * 8 + i; 16]), vec![wide.clone()]);
            app.session.dispatch("run.record", &json!({"canvas": canvas, "results": [{"node": id(n), "generation": made}]})).unwrap();
        }
    }
    let references: Vec<_> = app.session.document().canvases()[&canvas].nodes()[&id(4)].inputs.iter().map(|port| port.name.clone()).collect();
    assert!(references.iter().any(|name| name == "reference"), "{references:?}");
    let wires = [
        (1, 4, "prompt", 0),
        (2, 4, "reference", 0),
        (3, 4, "reference", 1),
        (7, 4, "reference", 2),
        (5, 4, "reference", 3),
        (2, 5, "image", 0),
        (5, 6, "image", 0),
        (6, 8, "image", 0),
        (4, 8, "video", 0),
        (10, 9, "in", 0),
        (10, 12, "texts", 0),
        (6, 13, "image", 0),
        (1, 12, "texts", 1),
    ];
    for (i, (from, to, port, order)) in wires.into_iter().enumerate() {
        let edge = json!({"id": EdgeId::from_bytes([i as u8 + 1; 16]), "from": {"node": id(from), "port": "out"}, "to": {"node": id(to), "port": port}, "order": order});
        app.session.dispatch("edge.connect", &json!({"canvas": canvas, "edge": edge})).unwrap_or_else(|e| panic!("{from} to {to}: {e:?}"));
    }
    for (n, title, member, (x, y, width, height), collapsed) in
        [(1, "Words for the end titles", 12, (1260.0, 1140.0, 380.0, 500.0), true), (2, "Crops", 13, (830.0, 1020.0, 380.0, 460.0), false)]
    {
        let field = FieldId::from_bytes([n; 16]);
        let shown = json!({"id": field, "title": title, "rect": {"pos": {"x": x, "y": y}, "width": width, "height": height}, "color": if collapsed { "blue" } else { "green" }});
        app.session.dispatch("field.create", &json!({"canvas": canvas, "field": shown, "nodes": [id(member)]})).unwrap();
        app.session.dispatch("field.update", &json!({"canvas": canvas, "field": field, "collapsed": collapsed})).unwrap();
    }
    for (n, comment) in [json!({"node": id(5), "pos": {"x": 0, "y": 0}}), json!({"pos": {"x": 1240, "y": 480}})].into_iter().enumerate() {
        let mut comment = comment;
        comment["canvas"] = json!(canvas);
        comment["id"] = json!(CommentId::from_bytes([n as u8 + 1; 16]));
        comment["text"] = json!("Is this one the right way round?");
        app.session.dispatch("comment.create", &comment).unwrap();
    }
    sharing::tests::robin(&mut app, [840.0, 420.0], vec![id(5)]);
    app.session.dispatch("node.bypass_set", &json!({"canvas": canvas, "nodes": [id(6)], "bypassed": true})).unwrap();
    let mark = |kind, word: &'static str, act| Mark { kind, word: word.into(), said: word.into(), about: "".into(), act };
    let going = Some(Going { share: Some(0.42), stoppable: true, cost: Cost::Said("up to 0.60 USD".into()) });
    let failed = card_states::failure(
        "rate limited: the provider asked to wait",
        nodecraft_engine::run_host::VariationsLeft::All,
        false,
        Some("Not charged."),
        Some(Act::Details),
    );
    app.card_states.posed = [
        (id(4), Status { marks: vec![mark(Kind::Running(Some(0.42)), "42 %", None)], note: Some("About 0:40 left".into()), going, ..Status::default() }),
        (id(7), Status { marks: vec![stale_badges::stale_mark()], note: Some("The prompt changed".into()), ..Status::default() }),
        (id(10), Status { marks: vec![mark(Kind::Failed, "Failed", Some(Act::Details))], message: Some(failed), ..Status::default() }),
    ]
    .into();
    app.selection.only(id(7));
    app.navigation.visible = false;
    app
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_everything_at_once() {
    for (name, size, zoom, scale, pan) in [
        ("whole-100", Vec2::new(1750.0, 1600.0), 1.0, 1.0, Vec2::new(90.0, 120.0)),
        ("whole-70", Vec2::new(1290.0, 1200.0), 0.7, 1.0, Vec2::new(90.0, 120.0)),
        ("whole-40", Vec2::new(810.0, 780.0), 0.4, 1.0, Vec2::new(90.0, 100.0)),
        ("whole-15", Vec2::new(640.0, 400.0), 0.15, 1.0, Vec2::new(150.0, 90.0)),
        ("whole-small", Vec2::new(640.0, 400.0), 1.0, 1.0, Vec2::new(-150.0, -730.0)),
        ("whole-small-far", Vec2::new(640.0, 400.0), 0.4, 1.0, Vec2::new(40.0, 70.0)),
        ("whole-twice", Vec2::new(1440.0, 1000.0), 1.0, 2.0, Vec2::new(-150.0, -730.0)),
        ("whole-twice-far", Vec2::new(1440.0, 1000.0), 0.4, 2.0, Vec2::new(40.0, 70.0)),
    ] {
        pictured(name, size, everything(), |h| {
            h.ctx.set_zoom_factor(scale);
            h.state_mut().view = CanvasView { zoom, pan };
            h.run_steps(30);
        });
    }
}

fn shown(app: NodeCraftApp, zoom: f32) -> egui_kittest::Harness<'static, NodeCraftApp> {
    let mut app = app;
    (app.centred, app.view) = (true, CanvasView { zoom, pan: Vec2::new(150.0, 90.0) });
    let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(1400.0, 1000.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run_steps(8);
    h
}

#[test]
fn beside_a_selection_the_wires_it_does_not_touch_stand_back() {
    let mut h = shown(everything(), 0.5);
    let colors = |h: &egui_kittest::Harness<'static, NodeCraftApp>| {
        let wire = |clipped: &egui::epaint::ClippedShape| match &clipped.shape {
            egui::Shape::CubicBezier(curve) => match curve.stroke.color {
                egui::epaint::ColorMode::Solid(color) => Some(color),
                egui::epaint::ColorMode::UV(_) => None,
            },
            _ => None,
        };
        h.output().shapes.iter().filter_map(wire).collect::<Vec<_>>()
    };
    let t = h.state().theme.tokens();
    let (full, rest) = (t.wire(Modality::Image), t.canvas_bg.lerp_to_gamma(t.wire(Modality::Image), t.wire_rest));
    let count = |colors: &[egui::Color32], color| colors.iter().filter(|seen| **seen == color).count();
    // The seventh card is selected; one of the eight wires for pictures goes from it.
    let beside = colors(&h);
    assert_eq!((count(&beside, full), count(&beside, rest)), (1, 7), "{beside:?}");
    h.state_mut().selection.clear();
    h.run_steps(2);
    let alone = colors(&h);
    assert_eq!((count(&alone, full), count(&alone, rest)), (8, 0));
}

#[test]
fn a_comment_pin_keeps_clear_of_the_toolbar_and_goes_back() {
    let mut h = shown(everything(), 0.15);
    let pin = |h: &egui_kittest::Harness<'static, NodeCraftApp>, n: u8| {
        let id = CommentId::from_bytes([n; 16]);
        h.ctx.memory(|memory| memory.area_rect(egui::Id::new("comment_pin").with(id))).unwrap()
    };
    let bar = h.state().toolbar.expect("a card is selected");
    let aside = pin(&h, 2);
    assert!(!bar.intersects(aside) && !bar.intersects(pin(&h, 1)), "{bar:?} and {aside:?}");
    h.state_mut().selection.clear();
    h.run_steps(4);
    assert_eq!(h.state().toolbar, None);
    let own = pin(&h, 2);
    assert!(own != aside && bar.intersects(own), "it was in the way: {own:?}, {bar:?}");
}
