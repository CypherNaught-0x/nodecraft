//! Where the ports of a card are: each on a row of its own under the title, where it is painted, where it
//! takes the pointer and where its wires end.
use super::tests::{TestKind, port_at, wire_drag};
use super::*;
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_nodes::{Category, NodeDescriptor};
use nodecraft_types::{ParamSchema, ProjectId};

type Shell = Harness<'static, NodeCraftApp>;

const C: CanvasId = CanvasId::from_bytes([201; 16]);
const FROM: NodeId = NodeId::from_bytes([202; 16]);
const TO: NodeId = NodeId::from_bytes([203; 16]);

fn shell(session: Session, view: CanvasView) -> Shell {
    shown(NodeCraftApp::from_session(session, C).unwrap(), view)
}

fn shown(mut app: NodeCraftApp, view: CanvasView) -> Shell {
    app.centred = true;
    app.view = view;
    let mut h = Harness::builder()
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(120)
        .with_size(Vec2::new(1200.0, 900.0))
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    theme::apply(&h.ctx, ThemeKind::Dark);
    h.run();
    h
}

/// Two cards with `count` inputs and as many outputs each, the last output of one wired to the last input
/// of the other.
fn wide(count: usize) -> Session {
    let ports = |side: &str| {
        let port = |i: usize| nodecraft_graph::Port { name: format!("{side}{i}"), port_type: PortType { modality: Modality::Text, many: i % 2 == 1 } };
        (0..count).map(port).collect::<Vec<_>>()
    };
    let kind = NodeDescriptor {
        id: "test.wide".into(),
        label: "Wide".into(),
        category: Category::Action,
        inputs: ports("in"),
        outputs: ports("out"),
        params: ParamSchema { params: vec![] },
        quick_add: None,
    };
    let mut kinds = nodecraft_nodes::Registry::builtins().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([200; 16]), "Ports").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    for (id, x) in [(FROM, 0.0), (TO, 500.0)] {
        let mut node = kind.instantiate(id, &BTreeMap::new()).unwrap();
        node.pos = nodecraft_graph::Position { x, y: 0.0 };
        Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    }
    if let Some(last) = count.checked_sub(1) {
        let edge = nodecraft_graph::Edge {
            id: EdgeId::from_bytes([204; 16]),
            from: Endpoint { node: FROM, port: format!("out{last}") },
            to: Endpoint { node: TO, port: format!("in{last}") },
            order: 0,
        };
        Change::Connect { canvas: C, edge }.apply(&mut project).unwrap();
    }
    kinds.register(Box::new(TestKind(kind))).unwrap();
    Session::with_registries(project, nodecraft_engine::commands::Registry::builtins().unwrap(), kinds).unwrap()
}

/// Whether a dot of a port is painted with its middle at `at`.
fn dot_at(h: &Shell, at: Pos2) -> bool {
    let color = h.state().theme.tokens().wire(Modality::Text);
    h.output().shapes.iter().any(|clipped| {
        let egui::Shape::Rect(rect) = &clipped.shape else { return false };
        (rect.fill == color || rect.stroke.color == color) && rect.rect.center().distance(at) < 0.1
    })
}

#[test]
fn a_port_is_painted_where_it_takes_the_pointer_and_where_its_wire_ends() {
    for count in [1_usize, 3, 256] {
        for zoom in [1.0, 0.7, 0.4] {
            let last = count - 1;
            // The last row is in the middle of the window.
            let down = noodle::FIRST_ROW + noodle::ROW * last as f32;
            let h = shell(wide(count), CanvasView { zoom, pan: Vec2::new(150.0, 400.0 - down * zoom) });
            let app = h.state();
            let canvas = &app.session.document().canvases()[&C];
            let curves = curves(canvas, &app.painted, &BTreeMap::new(), app.theme.tokens(), &app.input_ports);
            let (_, curve, _) = curves[0];
            for (id, side, port, end) in [(FROM, Side::Output, "out", curve[0]), (TO, Side::Input, "in", curve[3])] {
                let at = port_at(app, id, side, &format!("{port}{last}"));
                assert!(app.view.to_screen(app.viewport.min, end).distance(at) < 0.1, "{count} at {zoom}: the wire ends at the dot");
                let hit = h.ctx.read_response(app.port_widgets.id_of(side, &Endpoint { node: id, port: format!("{port}{last}") }).unwrap()).unwrap().rect;
                let hit = app.view.rect_to_screen(app.viewport.min, hit);
                assert!((hit.center().x - at.x).abs() < 0.1 && hit.contains(at), "{count} at {zoom}: {hit:?} is not around {at:?}");
                assert!(hit.width() >= 23.9 && hit.height() >= noodle::ROW * zoom - 0.1, "{count} at {zoom}: {hit:?}");
                // Too far out for rows there are no dots either.
                assert_eq!(dot_at(&h, at), zoom >= card::BODY_MIN_ZOOM, "{count} at {zoom}");
            }
        }
    }
}

#[test]
fn a_wire_ends_at_the_same_place_whether_its_card_is_painted_or_not() {
    let session = wide(5);
    let t = ThemeKind::Dark.tokens();
    for node in session.document().canvases()[&C].nodes().values() {
        let whole = payload_rect(&session, C, node, t);
        let away = port_geometry(&BTreeMap::new(), node, t);
        for side in [Side::Input, Side::Output] {
            for index in 0..5 {
                assert_eq!(noodle::anchor(away, side, index, 5), noodle::anchor(whole, side, index, 5));
            }
        }
    }
}

#[test]
fn the_wires_of_a_port_are_found_in_their_order() {
    let app = wired_film();
    let canvas = &app.session.document().canvases()[&app.canvas];
    let wires = card::Wires::of(canvas);
    for node in canvas.nodes().values() {
        for (side, ports) in [(Side::Input, &node.inputs), (Side::Output, &node.outputs)] {
            for port in ports {
                let end = |edge: &&nodecraft_graph::Edge| if side == Side::Input { edge.to.clone() } else { edge.from.clone() };
                let mut expected: Vec<_> = canvas.edges().values().filter(|edge| end(edge).node == node.id && end(edge).port == port.name).collect();
                expected.sort_by_key(|edge| edge.order);
                assert_eq!(wires.at(node.id, side, &port.name), expected, "{} {}", node.kind, port.name);
            }
            assert!(wires.at(node.id, side, "no such port").is_empty());
        }
    }
}

#[test]
fn a_card_without_ports_has_none_and_paints() {
    let h = shell(wide(0), CanvasView { zoom: 1.0, pan: Vec2::new(150.0, 200.0) });
    assert_eq!(h.query_all_by_label_contains("input of").count() + h.query_all_by_label_contains("output of").count(), 0);
    assert_eq!(h.state().painted.len(), 2);
}

#[test]
fn a_prompt_and_a_setting_leave_the_ports_where_they_are() {
    let mut app = NodeCraftApp::headless().unwrap();
    let canvas = app.canvas;
    let old: Vec<_> = app.session.document().canvases()[&canvas].nodes().keys().copied().collect();
    for id in old {
        app.session.dispatch("node.remove", &json!({"canvas": canvas, "id": id})).unwrap();
    }
    let model = Value::Text("openai-images.sunburst".into());
    let values = [("model".to_owned(), model)].into();
    let node = app.session.kinds().get("generation.image").unwrap().instantiate_instance(FROM, Default::default(), &values).unwrap();
    app.session.dispatch("node.add", &json!({"canvas": canvas, "node": node})).unwrap();
    let mut h = shown(app, CanvasView { zoom: 1.0, pan: Vec2::new(400.0, 150.0) });
    let places = |h: &Shell| {
        let app = h.state();
        let node = &app.session.document().canvases()[&app.canvas].nodes()[&FROM];
        let inputs = app.input_ports.get(node).iter().map(|port| (Side::Input, port.name.clone()));
        let outputs = node.outputs.iter().map(|port| (Side::Output, port.name.clone()));
        inputs.chain(outputs).map(|(side, port)| (port_at(app, FROM, side, &port), port)).collect::<Vec<_>>()
    };
    let before = places(&h);
    assert!(before.len() >= 3, "{before:?}");

    let words = Value::Text("A long prompt. ".repeat(200));
    h.state_mut().session.dispatch("node.param_set", &json!({"canvas": canvas, "id": FROM, "name": "prompt", "value": words})).unwrap();
    h.run();
    assert_eq!(places(&h), before, "a prompt");

    let seed = json!({"canvas": canvas, "id": FROM, "name": "output_format", "value": Value::Text("webp".into())});
    h.state_mut().session.dispatch("node.param_set", &seed).unwrap();
    h.run();
    assert_eq!(places(&h), before, "a setting");
}

#[test]
fn a_result_leaves_the_ports_where_they_are() {
    let made = nodecraft_types::GenerationId::from_bytes([205; 16]);
    let shown = |result: bool| {
        let mut project = Project::new(ProjectId::from_bytes([200; 16]), "Ports").unwrap();
        Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
        let kinds = nodecraft_nodes::Registry::builtins().unwrap();
        let mut node = kinds.get("image.grade").unwrap().descriptor().instantiate(FROM, &BTreeMap::new()).unwrap();
        if result {
            let hash = nodecraft_types::Blake3::from_bytes([7; 32]);
            let asset = nodecraft_types::AssetRef { hash, mime: "image/png".parse().unwrap(), meta: Default::default() };
            node.history.push(nodecraft_graph::Generation::new(made, vec![Value::Media(asset)]));
            node.active = Some(made);
        }
        Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
        let h = shell(Session::new(project).unwrap(), CanvasView { zoom: 1.0, pan: Vec2::new(400.0, 150.0) });
        let places = [(Side::Input, "image"), (Side::Output, "out")].map(|(side, port)| port_at(h.state(), FROM, side, port));
        (places, h.state().painted[&FROM].height())
    };
    let ((before, low), (after, high)) = (shown(false), shown(true));
    assert_eq!(after, before);
    assert!(high > low, "its results have a strip of their own");
}

#[test]
fn a_wire_let_go_over_the_row_of_a_free_input_goes_there() {
    let mut session = wide(3);
    session.dispatch("edge.disconnect", &json!({"canvas": C, "id": EdgeId::from_bytes([204; 16])})).unwrap();
    let mut h = shell(session, CanvasView { zoom: 1.0, pan: Vec2::new(100.0, 300.0) });
    let to = |h: &Shell| h.state().session.document().canvases()[&C].edges().values().map(|edge| edge.to.port.clone()).collect::<Vec<_>>();
    let start = port_at(h.state(), FROM, Side::Output, "out0");
    // On the names of the second row, well inside the card.
    let row = port_at(h.state(), TO, Side::Input, "in1") + Vec2::new(90.0, 6.0);
    wire_drag(&mut h, start, row);
    assert_eq!(to(&h), ["in1"], "{:?}", h.state().notice);
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.run();
    // Anywhere else on the card it is the first that takes it.
    let title = super::tests::title_in(super::tests::card_on_screen(h.state(), TO));
    wire_drag(&mut h, start, title);
    assert_eq!(to(&h), ["in0"], "{:?}", h.state().notice);
}

#[test]
fn the_wires_of_a_collapsed_field_are_spread_over_its_header() {
    let header = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(300.0, 40.0));
    assert_eq!(fields::anchor(header, Side::Input, 0, 1), Pos2::new(10.0, 40.0));
    assert_eq!(fields::anchor(header, Side::Output, 2, 3), Pos2::new(310.0, 50.0));
    // Whatever a file says, on the header.
    for (index, count) in [(0, 0), (300, 256), (usize::MAX, usize::MAX)] {
        assert!(header.contains(fields::anchor(header, Side::Input, index, count)), "{index} of {count}");
    }

    let mut session = wide(3);
    let field = json!({"id": FieldId::from_bytes([206; 16]), "title": "Together", "rect": {"pos": {"x": 480.0, "y": -40.0}, "width": 400.0, "height": 300.0}, "color": "blue"});
    session.dispatch("field.create", &json!({"canvas": C, "field": field, "nodes": [TO]})).unwrap();
    session.dispatch("field.update", &json!({"canvas": C, "field": FieldId::from_bytes([206; 16]), "collapsed": true})).unwrap();
    let h = shell(session, CanvasView { zoom: 1.0, pan: Vec2::new(100.0, 300.0) });
    let app = h.state();
    let canvas = &app.session.document().canvases()[&C];
    let folded: BTreeMap<_, _> = fields::stand_ins(canvas, &BTreeSet::from([TO]), app.theme.tokens(), 1.0, None).collect();
    let curves = curves(canvas, &app.painted, &folded, app.theme.tokens(), &app.input_ports);
    assert_eq!(curves[0].1[3], fields::anchor(folded[&TO], Side::Input, 2, 3));
    assert!(folded[&TO].contains(curves[0].1[3]));
}

/// A canvas where every sort of row can be seen: words, pictures and several of them wired in, a wire
/// from a card that shows nothing, what is free, one bypassed and a collapsed group.
fn wired_film() -> NodeCraftApp {
    let mut app = NodeCraftApp::headless().unwrap();
    let canvas = app.canvas;
    let old: Vec<_> = app.session.document().canvases()[&canvas].nodes().keys().copied().collect();
    for id in old {
        app.session.dispatch("node.remove", &json!({"canvas": canvas, "id": id})).unwrap();
    }
    let id = |n: u8| NodeId::from_bytes([n; 16]);
    let text = |words: &str| Value::Text(words.into());
    let cards = [
        (1, "source.text", "Mood", (0.0, 0.0), vec![("text", text("Dunes at dusk, low sun behind the ridge."))]),
        (
            2,
            "generation.image",
            "Dune at dusk",
            (420.0, 0.0),
            vec![("model", text("openai-images.sunburst")), ("prompt", text("Same ridge, ten minutes later."))],
        ),
        (3, "image.grade", "Colour grade", (840.0, 0.0), vec![]),
        (4, "structure.router", "", (840.0, 690.0), vec![]),
        (5, "video.timeline", "Rough cut", (1240.0, 0.0), vec![]),
        (6, "media.export", "", (840.0, 800.0), vec![]),
    ];
    for (n, kind, title, (x, y), params) in cards {
        let values = params.into_iter().map(|(name, value)| (name.into(), value)).collect();
        let mut node = app.session.kinds().get(kind).unwrap().instantiate_instance(id(n), Default::default(), &values).unwrap();
        node.title = title.into();
        node.pos = nodecraft_graph::Position { x, y };
        app.session.dispatch("node.add", &json!({"canvas": canvas, "node": node})).unwrap();
    }
    let picture = super::card_surface_tests::picture();
    for (i, n) in [11_u8, 12, 13, 14, 15].into_iter().enumerate() {
        let at = nodecraft_graph::Position { x: if i == 0 { 0.0 } else { -420.0 }, y: if i == 0 { 260.0 } else { 260.0 * (i as f32 - 1.0) } };
        let name = format!("Dune reference {}.png", i + 1);
        let incoming = nodecraft_engine::import::Incoming { name: &name, bytes: &picture };
        nodecraft_engine::import::import_files(&mut app.session, canvas, at, 300.0, &[incoming], &[id(n)]).unwrap();
    }
    let wires =
        [(1, 2, "prompt"), (11, 2, "image"), (12, 2, "image"), (13, 2, "image"), (14, 2, "image"), (15, 2, "image"), (11, 3, "image"), (2, 5, "stills")];
    for (i, (from, to, port)) in wires.into_iter().enumerate() {
        let edge = json!({"id": EdgeId::from_bytes([i as u8 + 1; 16]), "from": {"node": id(from), "port": "out"}, "to": {"node": id(to), "port": port}, "order": if (11..16).contains(&from) && to == 2 { i } else { 0 }});
        app.session.dispatch("edge.connect", &json!({"canvas": canvas, "edge": edge})).unwrap();
    }
    app
}

#[test]
#[ignore = "pictures for a look by eye: NODECRAFT_SHOTS"]
fn pictures_of_wired_cards() {
    for zoom in [1.0, 0.7, 0.4] {
        super::card_surface_tests::pictured(&format!("wired-{:.0}", zoom * 100.0), Vec2::new(1640.0, 1000.0), wired_film(), |h| {
            h.state_mut().view = CanvasView { zoom, pan: Vec2::new(60.0 + 380.0 * (1.0 - zoom), 160.0) };
            h.state_mut().selection.only(NodeId::from_bytes([2; 16]));
            h.run_steps(30);
        });
    }
    let mut app = wired_film();
    let canvas = app.canvas;
    let field = FieldId::from_bytes([207; 16]);
    let shown = json!({"id": field, "title": "References", "rect": {"pos": {"x": -40.0, "y": 180.0}, "width": 380.0, "height": 320.0}, "color": "blue"});
    app.session.dispatch("field.create", &json!({"canvas": canvas, "field": shown, "nodes": [NodeId::from_bytes([11; 16])]})).unwrap();
    app.session.dispatch("field.update", &json!({"canvas": canvas, "field": field, "collapsed": true})).unwrap();
    super::card_surface_tests::pictured("wired-group", Vec2::new(1640.0, 1000.0), app, |h| {
        h.state_mut().view = CanvasView { zoom: 0.8, pan: Vec2::new(120.0, 160.0) };
        h.run_steps(30);
    });
    let app = NodeCraftApp::from_session(wide(24), C).unwrap();
    super::card_surface_tests::pictured("wired-many", Vec2::new(1200.0, 850.0), app, |h| {
        h.state_mut().view = CanvasView { zoom: 1.0, pan: Vec2::new(120.0, 140.0) };
        h.run_steps(30);
    });
}
