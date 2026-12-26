use super::*;
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_types::{NodeId, ParamSchema, ParamSpec};

fn descriptor(control: ParamControl) -> NodeDescriptor {
    NodeDescriptor {
        id: "test.layout".into(),
        label: "Layout".into(),
        category: nodecraft_nodes::Category::Source,
        inputs: vec![],
        outputs: vec![],
        quick_add: None,
        params: ParamSchema {
            params: vec![ParamSpec {
                name: "value".into(),
                label: "Value".into(),
                description: None,
                control,
                required: false,
                default: Some(Value::Number(Number::new(0.25).unwrap())),
                visible_if: None,
            }],
        },
    }
}
fn slider() -> ParamControl {
    ParamControl::Slider { min: Some(Number::new(0.0).unwrap()), max: Some(Number::new(1.0).unwrap()), step: Number::new(0.01).unwrap() }
}

fn plan(node: &Node, descriptor: Option<&NodeDescriptor>, layout: nodecraft_graph::CardLayout) -> layout::Plan {
    let shown = visible(node, descriptor);
    let basis = Basis { descriptor, visible: Some(&shown), layout, ..Basis::default() };
    layout::Plan::of(node, &basis, &settings::Settings::of(node, &basis), &crate::theme::DARK)
}
const COMPACT: nodecraft_graph::CardLayout = nodecraft_graph::CardLayout::Compact;
const ROOMY: nodecraft_graph::CardLayout = nodecraft_graph::CardLayout::Roomy;

#[test]
fn a_card_is_as_tall_as_what_it_shows_and_never_without_an_end() {
    let t = &crate::theme::DARK;
    let mut node = Node::new(NodeId::from_bytes([77; 16]), "test.layout");
    let mut d = descriptor(slider());
    let size = world_size(&node, Some(&d), t);
    // Its title and one setting; without ports it has no row for them.
    assert_eq!(size, Vec2::new(t.card_width, 44.0 + t.card_row_height + 8.0));
    d.params.params = (0..100)
        .map(|i| {
            let mut p = d.params.params[0].clone();
            p.name = format!("p{i}");
            p
        })
        .collect();
    // As tall as it ever was, and what its title stood in before; on a roomy canvas, the same height for all.
    assert_eq!(world_size(&node, Some(&d), t).y, t.card_max_height + t.card_lift);
    assert_eq!(plan(&node, Some(&d), ROOMY).height(t), t.card_max_height);
    for kind in [nodecraft_nodes::generation::TEXT_KIND, nodecraft_nodes::generation::AUDIO_KIND] {
        node.kind = kind.into();
        assert_eq!(world_size(&node, Some(&d), t).y, t.card_max_height + t.card_preview_height + t.card_lift);
        assert_eq!(plan(&node, Some(&d), ROOMY).height(t), t.card_max_height);
    }
}

fn of(mime: &str) -> nodecraft_types::AssetRef {
    nodecraft_types::AssetRef { hash: nodecraft_types::Blake3::from_bytes([7; 32]), mime: mime.parse().unwrap(), meta: Default::default() }
}

fn result(node: &mut Node, value: Value) {
    let id = nodecraft_types::GenerationId::from_bytes([9; 16]);
    node.history = vec![nodecraft_graph::Generation::new(id, vec![value])];
    node.active = Some(id);
}

#[test]
fn a_page_has_its_shape_and_a_finished_sound_takes_no_more_room() {
    let mut pdf = Node::new(NodeId::from_bytes([78; 16]), nodecraft_nodes::document::SOURCE);
    pdf.params.insert("asset".into(), Value::Media(of("application/pdf")));
    assert_eq!(plan(&pdf, None, ROOMY).slot.unwrap().height, 380.0, "a page is taller than the tallest place");

    let mut speech = Node::new(NodeId::from_bytes([79; 16]), nodecraft_nodes::generation::AUDIO_KIND);
    for layout in [COMPACT, ROOMY] {
        speech.history.clear();
        let before = plan(&speech, None, layout);
        result(&mut speech, Value::Media(of("audio/wav")));
        let after = plan(&speech, None, layout);
        assert_eq!(before.slot.unwrap().height, layout::SOUND);
        assert_eq!(after.slot.map(|slot| slot.height), before.slot.map(|slot| slot.height));
        // The chip for its results stands beside it.
        assert_eq!((after.slot.map(|slot| slot.chips), after.strip), (Some(layout::Chips::Beside), false));
        assert_eq!(after.height(&crate::theme::DARK), before.height(&crate::theme::DARK));
    }
}

#[test]
fn an_image_action_keeps_one_place_from_its_wire_through_a_drag_to_its_result() {
    let t = &crate::theme::DARK;
    let mut d = descriptor(slider());
    d.category = nodecraft_nodes::Category::Action;
    let port = |name: &str| nodecraft_graph::Port {
        name: name.into(),
        port_type: nodecraft_types::PortType { modality: nodecraft_types::Modality::Image, many: false },
    };
    (d.inputs, d.outputs) = (vec![port("image")], vec![port("image")]);
    let node = Node { inputs: d.inputs.clone(), outputs: d.outputs.clone(), ..Node::new(NodeId::from_bytes([80; 16]), "test.layout") };
    assert_eq!(plan(&node, Some(&d), COMPACT).slot, None, "with nothing to show and little room, no empty band");
    assert!(plan(&node, Some(&d), ROOMY).slot.unwrap().empty);

    let mut source = Node { outputs: vec![port("image")], ..Node::new(NodeId::from_bytes([81; 16]), "source.image") };
    let mut picture = of("image/png");
    (picture.meta.width, picture.meta.height) = (Some(1000), Some(500));
    source.params.insert("asset".into(), Value::Media(picture.clone()));
    let wire = nodecraft_graph::Edge {
        id: nodecraft_types::EdgeId::from_bytes([1; 16]),
        from: nodecraft_graph::Endpoint { node: source.id, port: "image".into() },
        to: nodecraft_graph::Endpoint { node: node.id, port: "image".into() },
        order: 0,
    };
    for layout in [COMPACT, ROOMY] {
        use nodecraft_graph::{Canvas, Change, Project};
        let id = nodecraft_types::CanvasId::from_bytes([1; 16]);
        let mut project = Project::new(nodecraft_types::ProjectId::from_bytes([2; 16]), "Shapes").unwrap();
        for change in [
            Change::AddCanvas { canvas: if layout == ROOMY { Canvas::roomy(id, "Canvas") } else { Canvas::new(id, "Canvas") } },
            Change::AddNode { canvas: id, node: source.clone() },
            Change::AddNode { canvas: id, node: node.clone() },
            Change::Connect { canvas: id, edge: wire.clone() },
        ] {
            change.apply(&mut project).unwrap();
        }
        let canvas = project.canvases().get(&id).unwrap();
        let height = |node: &Node| {
            let shown = visible(node, Some(&d));
            size(node, &Basis::on(Some(canvas), None, node, Some(&d), None, Some(&shown)), t).y
        };
        let before = height(&node);
        let wide = height(&{
            let mut node = node.clone();
            result(&mut node, Value::Media(picture.clone()));
            node
        });
        assert_eq!(before, wide, "what it makes has the shape of what it is made from: {layout:?}");
        assert!(before > 230.0, "{before}");
        // Another shape is another height, and no port of the card is anywhere else for it.
        let square = {
            let mut node = node.clone();
            picture.meta.height = Some(1000);
            result(&mut node, Value::Media(picture.clone()));
            picture.meta.height = Some(500);
            node
        };
        let anchors = |node: &Node| {
            let rect = place(node.pos, Vec2::new(t.card_width, height(node)), t);
            [Side::Input, Side::Output].map(|side| noodle::anchor(rect, side, 0, 1))
        };
        assert_eq!(anchors(&square), anchors(&node));
        assert!(layout == COMPACT || height(&square) > wide);
    }
}

struct State {
    node: Node,
    descriptor: NodeDescriptor,
    editor: EditorState,
    intents: Vec<Intent>,
    body: Rect,
    wire_starts: Vec<(Side, String)>,
    preview_inputs: Option<Vec<nodecraft_graph::Port>>,
    rows: Option<Vec<crate::text_preview::Row>>,
    status: states::Status,
}
fn harness(zoom: f32, ppp: f32, control: ParamControl, enabled: bool) -> Harness<'static, State> {
    let mut h = Harness::builder().with_max_steps(120).with_step_dt(1.0 / 60.0).with_size(Vec2::new(1200.0, 1100.0) * ppp).build_ui_state(
        move |ui, state: &mut State| {
            let t = &crate::theme::DARK;
            let view = CanvasView { zoom, pan: Vec2::new(80.0, 80.0) };
            let visible = state.descriptor.params.params.iter().map(|spec| spec.name.clone()).collect::<BTreeSet<_>>();
            let enabled = if enabled { visible.clone() } else { BTreeSet::new() };
            state.body = view.rect_to_screen(ui.max_rect().min, world_rect(&state.node, Some(&state.descriptor), t));
            let card = CardView {
                descriptor: Some(&state.descriptor),
                inputs: state.preview_inputs.as_deref().unwrap_or(&state.descriptor.inputs),
                visible: Some(&visible),
                enabled: Some(&enabled),
                preview_pos: None,
                images: (vec![], 0),
                grid: None,
                roles: None,
                listed: None,
                lists: None,
                prompt_wired: None,
                elements: &BTreeMap::new(),
                mentions: &[],
                mention_blocked: None,
                partial: None,
                connected: (Vec::new(), 0),
                local_text: state.rows.as_deref(),
                video: None,
                audio: None,
                mesh: None,
                outdated: None,
                bypassed: false,
                prompt_overlay: true,
                variations: Default::default(),
                export_folder: None,
                include_recipe: false,
                links: None,
                wired: &[],
                model: None,
                price: crate::controls::Price::Pending,
                listed_price: None,
                last_cost: None,
                status: &state.status,
                sketch: None,
                mode: None,
            };
            if let Some(r) = show(ui, &view, &state.node, card, &mut state.editor, false, t) {
                for (side, name, response) in r.ports {
                    if response.drag_started_by(egui::PointerButton::Primary) {
                        state.wire_starts.push((side, name));
                    }
                }
                for intent in r.intents {
                    if let Intent::Parameter { name, value } = &intent {
                        if let Some(value) = value {
                            state.node.params.insert(name.clone(), value.clone());
                        } else {
                            state.node.params.remove(name);
                        }
                        state.editor.accepted(&EditTarget::Parameter(name.clone()));
                    }
                    state.intents.push(intent);
                }
            }
        },
        State {
            node: Node::new(NodeId::from_bytes([77; 16]), "test.layout"),
            descriptor: descriptor(control),
            editor: EditorState::default(),
            intents: vec![],
            body: Rect::NOTHING,
            wire_starts: vec![],
            preview_inputs: None,
            rows: None,
            status: states::Status::default(),
        },
    );
    h.ctx.set_pixels_per_point(ppp);
    crate::theme::apply(&h.ctx, crate::theme::ThemeKind::Dark);
    h.run();
    h
}

fn pointer_click(h: &mut Harness<'static, State>, at: Pos2) {
    h.hover_at(at);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run();
    }
}

fn port(name: String) -> nodecraft_graph::Port {
    nodecraft_graph::Port { name, port_type: nodecraft_types::PortType { modality: nodecraft_types::Modality::Text, many: false } }
}

/// Where a port of the card is on screen. Its place is known on the card at 100 %.
fn port_at(card: Rect, side: Side, index: usize, count: usize) -> Pos2 {
    let zoom = card.width() / crate::theme::DARK.card_width;
    let place = noodle::anchor(Rect::from_min_size(Pos2::ZERO, card.size() / zoom), side, index, count);
    card.min + place.to_vec2() * zoom
}

fn press_port(h: &mut Harness<'static, State>, side: Side, index: usize, count: usize, name: &str) {
    let at = port_at(h.state().body, side, index, count);
    h.state_mut().wire_starts.clear();
    h.hover_at(at);
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.run();
    h.hover_at(at + Vec2::new(2.0, 0.0));
    h.run();
    assert_eq!(h.state().wire_starts, vec![(side, name.to_owned())], "wrong wire at {at:?}, body {:?}", h.state().body);
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.run();
}

#[test]
fn each_port_of_a_compact_card_starts_its_own_wire() {
    for zoom in [1.0, 0.3, 0.75] {
        for count in [3, 4] {
            let mut h = harness(zoom, 1.0, slider(), true);
            h.state_mut().descriptor.params.params.clear();
            let inputs = (0..count).map(|i| port(format!("input{i}"))).collect::<Vec<_>>();
            let outputs = (0..count).map(|i| port(format!("output{i}"))).collect::<Vec<_>>();
            h.state_mut().descriptor.inputs = inputs.clone();
            h.state_mut().descriptor.outputs = outputs.clone();
            h.state_mut().node.inputs = inputs;
            h.state_mut().node.outputs = outputs;
            h.run();
            assert!((h.state().body.height() - noodle::rows_height(count) * zoom).abs() < 0.001, "nothing but its title and its ports");
            for index in 0..count {
                press_port(&mut h, Side::Output, index, count, &format!("output{index}"));
                press_port(&mut h, Side::Input, index, count, &format!("input{index}"));
            }
        }
    }
}

#[test]
fn additive_preview_input_centers_remain_independent_even_without_declared_room() {
    for zoom in [1.0, 0.3, 0.75] {
        let mut h = harness(zoom, 1.0, slider(), true);
        h.state_mut().descriptor.params.params.clear();
        h.state_mut().descriptor.inputs = vec![port("saved".into())];
        h.state_mut().node.inputs = h.state().descriptor.inputs.clone();
        let previews = (0..8).map(|i| port(format!("preview{i}"))).collect::<Vec<_>>();
        h.state_mut().preview_inputs = Some(previews);
        h.run();
        assert!((h.state().body.height() - noodle::rows_height(1) * zoom).abs() < 0.001, "one persisted/declared port keeps its compact body");
        for index in 0..8 {
            press_port(&mut h, Side::Input, index, 8, &format!("preview{index}"));
        }
    }
}

#[test]
fn full_width_slider_and_entry_fit_actual_card_and_drag_commits_on_release() {
    // Interacting, so above the zoom where controls stop taking clicks (#1114).
    for zoom in [0.9, 1.0, 2.0] {
        for ppp in [1.0, 2.0] {
            let mut h = harness(zoom, ppp, slider(), true);
            let track = h.get_by_role(egui::accesskit::Role::Slider).rect();
            let inner = h.state().body.shrink(layout::MARGIN * zoom);
            assert!((track.left() - inner.left()).abs() < 2.0, "{zoom}/{ppp}: {track:?} {inner:?}");
            assert!((track.right() - inner.right()).abs() < 2.0, "{zoom}/{ppp}: {track:?} {inner:?}");
            assert!(inner.contains_rect(track), "control outside body: {track:?} {inner:?}");
            assert!(inner.bottom() - track.bottom() < (crate::theme::DARK.control_row_height + layout::MARGIN) * zoom);
            let start = track.center();
            let end = Pos2::new(track.right() - 4.0 * zoom, track.center().y);
            h.drag_at(start);
            h.run();
            h.hover_at(end);
            h.run();
            assert!(h.state().intents.is_empty(), "dragging is a local preview");
            assert!(h.state().editor.dragging().is_some());
            h.drop_at(end);
            h.run();
            assert_eq!(h.state().intents.len(), 1);
            assert!(matches!(h.state().intents.first(), Some(Intent::Parameter { value: Some(Value::Number(n)), .. }) if n.get() > 0.8));
        }
    }
}

#[test]
fn the_results_chip_stays_in_its_reserved_region_at_zoom_and_scale() {
    for zoom in [0.75, 1.0, 2.0] {
        let mut h = harness(zoom, 2.0, slider(), true);
        let click = |h: &mut Harness<'static, State>, label: &str| {
            let at = h.get_by_label(label).rect().center();
            pointer_click(h, at);
        };
        for index in 1..=100_u8 {
            let id = nodecraft_types::GenerationId::from_bytes([index; 16]);
            h.state_mut().node.history.push(nodecraft_graph::Generation::new(id, vec![Value::Text("Take".into())]));
            h.state_mut().node.active = Some(id);
        }
        h.run();
        let inner = h.state().body.shrink(layout::MARGIN * zoom - 0.01);
        let entry = h.get_by_role(egui::accesskit::Role::Slider).rect();
        for part in ["Previous result", "Results: 100 of 100", "Next result"] {
            let chip = h.get_by_label(part).rect();
            assert!(inner.contains_rect(chip), "{part} {chip:?} outside {inner:?}");
            assert!(!entry.intersects(chip), "{part} overlaps parameter entry");
        }
        // Every result is behind it, once the card is near enough to use.
        if zoom < 1.0 {
            continue;
        }
        click(&mut h, "Results: 100 of 100");
        click(&mut h, "Result 99 of 100");
        assert!(
            matches!(&h.state().intents[..], [Intent::History(HistoryIntent::Select(id))] if *id == nodecraft_types::GenerationId::from_bytes([99; 16])),
            "a result in the strip is used"
        );
    }
}

#[test]
fn a_text_action_that_fails_keeps_what_it_made_and_the_way_to_the_rest() {
    let mut h = harness(1.0, 1.0, slider(), true);
    let state = h.state_mut();
    state.descriptor.params.params.clear();
    state.descriptor.category = nodecraft_nodes::Category::Action;
    state.descriptor.outputs = vec![port("out".into())];
    for index in [1, 2] {
        let id = nodecraft_types::GenerationId::from_bytes([index; 16]);
        state.node.history.push(nodecraft_graph::Generation::new(id, vec![Value::Text("Take".into())]));
        state.node.active = Some(id);
    }
    state.rows = Some(vec![crate::text_preview::Row::value("Result", "The last good text")]);
    let message = states::Message { title: "It failed".into(), about: "The template asks for a third text.".into(), main: None, more: None };
    state.status.message = Some(message);
    h.run();
    let slot = |h: &Harness<'static, State>, label: &str| h.get_by_label(label).rect();
    assert!(slot(&h, "The last good text").bottom() <= slot(&h, "It failed").top());
    slot(&h, "Results: 2 of 2");
    // One that never made anything has all the room to say why.
    h.state_mut().rows = Some(Vec::new());
    h.state_mut().node.history.clear();
    h.run();
    slot(&h, "It failed");
}

#[test]
fn four_slider_and_empty_image_bodies_end_at_actual_content() {
    for zoom in [0.75, 1.0, 2.0] {
        let mut h = harness(zoom, 2.0, slider(), true);
        h.state_mut().descriptor.params.params = (0..4)
            .map(|i| {
                let mut p = descriptor(slider()).params.params.remove(0);
                p.name = format!("value{i}");
                p.label = format!("Value {i}");
                p
            })
            .collect();
        // A card that makes something, as every kind with a row of sliders does: the place for its
        // result has the room the sliders leave.
        h.state_mut().descriptor.category = nodecraft_nodes::Category::Action;
        h.state_mut().descriptor.outputs = vec![nodecraft_graph::Port {
            name: "video".into(),
            port_type: nodecraft_types::PortType { modality: nodecraft_types::Modality::Video, many: false },
        }];
        h.run();
        let last = h.get_all_by_role(egui::accesskit::Role::Slider).map(|n| n.rect().bottom()).fold(0.0_f32, f32::max);
        let bottom = h.state().body.bottom() - layout::MARGIN * zoom;
        assert!((bottom - last) / zoom <= 2.0 * crate::theme::DARK.control_gap, "four sliders: blank bottom {} world points", (bottom - last) / zoom);
        assert!(last <= bottom + 1.0, "{zoom}: last slider clipped: last={last}, inner bottom={bottom}, delta={}", (last - bottom) / zoom);

        let mut h = harness(zoom, 2.0, ParamControl::Asset { modality: nodecraft_types::Modality::Image }, true);
        h.state_mut().descriptor.params.params[0].default = None;
        h.run();
        let last = h.get_by_label("No image selected").rect().bottom();
        // So low a card gives half of its margins to what it holds.
        let bottom = h.state().body.bottom() - layout::MARGIN / 2.0 * zoom;
        assert!((bottom - last) / zoom <= 2.0 * crate::theme::DARK.control_gap, "empty image: blank bottom {} world points", (bottom - last) / zoom);
        assert!(last <= bottom + 1.0, "image content clipped");
    }
}

#[test]
fn rows_that_scroll_are_whole_beside_their_bar() {
    let t = &crate::theme::DARK;
    let mut h = harness(1.0, 1.0, slider(), true);
    let one = h.state().descriptor.params.params[0].clone();
    h.state_mut().descriptor.params.params = (0..40).map(|i| ParamSpec { name: format!("p{i}"), ..one.clone() }).collect();
    h.run();
    let body = h.state().body;
    let width = body.width() - layout::MARGIN * 2.0;
    // By where each begins; a slider paints its row twice, once only as far as its value goes.
    let mut rows = BTreeMap::new();
    let mut bar = None;
    for shape in &h.output().shapes {
        if let egui::Shape::Rect(rect) = &shape.shape {
            if (rect.rect.width() - width).abs() < 0.5 && rect.rect.height() <= t.card_row_height + 1.0 {
                *rows.entry(rect.rect.top().round() as i32).or_insert(false) |= shape.clip_rect.right() >= rect.rect.right();
            } else if rect.rect.width() <= t.space_s && rect.rect.height() > t.card_row_height && body.contains_rect(rect.rect) {
                bar = Some(rect.rect);
            }
        }
    }
    assert!(rows.len() > 3 && rows.values().all(|whole| *whole), "a row's right end is cut: {rows:?}");
    let bar = bar.expect("so many rows scroll");
    assert!(bar.left() >= body.right() - layout::MARGIN && bar.right() <= body.right(), "the bar stands in the margin: {bar:?} in {body:?}");
}

#[test]
fn exact_slider_entry_defers_typing_and_retains_invalid_drafts() {
    // Interacting, so above the zoom where controls stop taking clicks (#1114).
    for zoom in [0.9, 2.0] {
        let mut h = harness(zoom, 2.0, slider(), true);
        let at = h.get_by_role(egui::accesskit::Role::Slider).rect().center();
        pointer_click(&mut h, at);
        pointer_click(&mut h, at);
        h.run();
        assert!(h.state().intents.is_empty(), "a click on the row changes nothing, and two ask for a field");
        h.event(egui::Event::Text("0.75".into()));
        h.run();
        assert!(h.state().intents.is_empty());
        h.key_press(egui::Key::Enter);
        h.run();
        let set: Vec<_> = h.state().intents.iter().map(|intent| if let Intent::Parameter { value, .. } = intent { value.clone() } else { None }).collect();
        assert_eq!(set, [Some(Value::Number(Number::new(0.75).unwrap()))], "{:?}", h.state().editor.error());

        let mut h = harness(zoom, 2.0, slider(), true);
        let at = h.get_by_role(egui::accesskit::Role::Slider).rect().center();
        pointer_click(&mut h, at);
        pointer_click(&mut h, at);
        h.run();
        assert!(h.state().intents.is_empty(), "a click on the row changes nothing, and two ask for a field");
        h.event(egui::Event::Text("not a number".into()));
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert!(h.state().intents.is_empty());
        assert_eq!(h.state().editor.text.get("value").unwrap().text, "not a number");
        assert!(h.state().editor.error().is_some());
        let at = h.get_by_role(egui::accesskit::Role::TextInput).rect().center();
        pointer_click(&mut h, at);
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.state().intents.is_empty());
        assert!(h.state().editor.text.is_empty());
    }
}

#[test]
fn choices_and_long_text_previews_stay_inside_compact_bodies() {
    for zoom in [0.75, 2.0] {
        for control in [
            ParamControl::Choice { options: vec![nodecraft_types::Choice { value: "long".into(), label: "A long choice ".repeat(200) }] },
            ParamControl::Text { multiline: true, max_bytes: 1024 * 1024 },
        ] {
            let mut h = harness(zoom, 2.0, control.clone(), true);
            h.state_mut().node.params.insert("value".into(), Value::Text("long".repeat(10000)));
            h.run();
            let role = if matches!(control, ParamControl::Choice { .. }) { egui::accesskit::Role::ComboBox } else { egui::accesskit::Role::TextInput };
            let r = h.get_by_role(role).rect();
            // A text's words keep a margin inside the field they are in.
            let field = if matches!(control, ParamControl::Choice { .. }) { 0.0 } else { crate::theme::DARK.space_s };
            let mut inner = h.state().body.shrink((layout::MARGIN + field) * zoom);
            // So low a card gives half of its lower margin to what it holds.
            inner.max.y += layout::MARGIN / 2.0 * zoom;
            assert!((r.width() - inner.width()).abs() < 2.0);
            assert!(inner.contains_rect(r), "{r:?} outside {inner:?}");
        }
    }
}

#[test]
fn long_generation_prompt_editor_keeps_following_controls_reachable_and_identity_stable() {
    // Interacting, so above the zoom where controls stop taking clicks (#1114).
    for zoom in [0.9, 2.0] {
        let mut h = harness(zoom, 2.0, ParamControl::Text { multiline: true, max_bytes: 1024 * 1024 }, true);
        let text = "A complete long prompt line\n".repeat(1000);
        h.state_mut().node.kind = nodecraft_nodes::generation::TEXT_KIND.into();
        let mut prompt = h.state().descriptor.params.params[0].clone();
        prompt.name = nodecraft_nodes::generation::PROMPT.into();
        prompt.label = "Prompt".into();
        prompt.default = Some(Value::Text(text.clone()));
        let mut strength = descriptor(slider()).params.params.remove(0);
        strength.name = "strength".into();
        strength.label = "Strength".into();
        h.state_mut().descriptor.params.params = vec![prompt, strength];
        h.run();
        let before_body = h.state().body;
        let before_track = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Strength").rect();
        let at = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Prompt").rect().center();
        pointer_click(&mut h, at);
        h.run();
        assert_eq!(h.state().body, before_body, "opening a draft cannot change logical geometry");
        let track = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Strength").rect();
        assert!((track.top() - before_track.top()).abs() < 2.0 * zoom, "long editor displaced the following controls");
        assert!(h.state().body.shrink(layout::MARGIN * zoom).contains_rect(track));
        assert!(h.state().editor.text.contains_key(nodecraft_nodes::generation::PROMPT), "at={at:?}, body={before_body:?}, track={track:?}");
        assert_eq!(h.state().editor.text.get(nodecraft_nodes::generation::PROMPT).unwrap().text, text);
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.state().intents.is_empty());
        assert!(h.state().editor.text.is_empty());
    }
}

#[test]
fn disabled_full_width_slider_cannot_publish_edits() {
    let mut h = harness(1.0, 2.0, slider(), false);
    let track = h.get_by_role(egui::accesskit::Role::Slider).rect();
    h.drag_at(track.center());
    h.run();
    h.hover_at(track.right_center());
    h.run();
    h.drop_at(track.right_center());
    h.run();
    assert!(!h.state().intents.iter().any(|intent| matches!(intent, Intent::Parameter { .. })));
    assert!(h.state().editor.dragging().is_none());
}

#[test]
fn broadphase_covers_full_section_budgets_and_capped_port_layout() {
    let t = &crate::theme::DARK;
    let mut node = Node::new(NodeId::from_bytes([81; 16]), nodecraft_nodes::generation::TEXT_KIND);
    let mut descriptor = descriptor(slider());
    descriptor.params.params = (0..100)
        .map(|i| {
            let mut spec = descriptor.params.params[0].clone();
            spec.name = format!("p{i}");
            spec
        })
        .collect();
    let asset = nodecraft_types::AssetRef { hash: nodecraft_types::Blake3::from_bytes([7; 32]), mime: "image/png".parse().unwrap(), meta: Default::default() };
    node.history.push(nodecraft_graph::Generation::new(nodecraft_types::GenerationId::from_bytes([9; 16]), vec![Value::Media(asset)]));
    node.active = node.history.first().map(|generation| generation.id);
    for count in [0, 1, 25, 32, 256, 300] {
        node.outputs = (0..count).map(|i| port(format!("out{i}"))).collect();
        descriptor.outputs = node.outputs.clone();
        assert!(broadphase_size(&node, t).y >= world_size(&node, Some(&descriptor), t).y);
    }
    let capped = broadphase_size(&node, t);
    node.outputs.truncate(256);
    assert_eq!(broadphase_size(&node, t), capped, "hostile counts cannot widen layout beyond validated cap");
}

#[test]
fn a_prompt_card_has_the_height_of_its_prompt_whatever_was_kept_free_for_it() {
    let mut t = crate::theme::DARK;
    let node = Node::new(NodeId::from_bytes([82; 16]), nodecraft_nodes::generation::TEXT_KIND);
    let mut descriptor = descriptor(ParamControl::Text { multiline: true, max_bytes: 4096 });
    descriptor.params.params[0].name = nodecraft_nodes::generation::PROMPT.into();
    let original = world_size(&node, Some(&descriptor), &t);
    t.card_min_height += 100.0;
    assert_eq!(world_size(&node, Some(&descriptor), &t), original);
    // What it asks for is its prompt and a place for the answer, not what was kept free for them once.
    t.composer_body_height += 50.0;
    assert_eq!(world_size(&node, Some(&descriptor), &t), original);
}

#[test]
fn long_choice_popup_scrolls_once_and_last_choice_remains_clickable() {
    let options = (0..80).map(|index| nodecraft_types::Choice { value: format!("v{index}"), label: format!("Choice {index:02}") }).collect();
    let mut h = harness(1.0, 1.0, ParamControl::Choice { options }, true);
    h.get_by_role(egui::accesskit::Role::ComboBox).click();
    h.run();
    let at = h.get_by_label("Choice 00").rect().center();
    h.hover_at(at);
    h.run();
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        phase: egui::TouchPhase::Move,
        delta: Vec2::new(0.0, -10000.0),
        modifiers: egui::Modifiers::NONE,
    });
    h.run();
    for _ in 0..20 {
        h.step();
    }
    let at = h.get_by_label("Choice 79").rect().center();
    assert!(h.ctx.viewport_rect().contains(at), "last choice must scroll into the visible popup");
    pointer_click(&mut h, at);
    assert_eq!(h.state().node.params.get("value"), Some(&Value::Text("v79".into())));
    assert!(
        h.state()
            .intents
            .iter()
            .any(|intent| matches!(intent, Intent::Parameter { name, value: Some(Value::Text(value)) } if name == "value" && value == "v79"))
    );
}

#[test]
fn the_ports_of_every_kind_are_on_its_card_and_stay_there() {
    let t = &crate::theme::DARK;
    let kinds = nodecraft_nodes::Registry::builtins().unwrap();
    for kind in kinds.descriptors() {
        for count in [0_usize, 1, 3, 256] {
            let mut d = kind.clone();
            d.inputs = (0..count).map(|i| port(format!("in{i}"))).collect();
            d.outputs = (0..count).map(|i| port(format!("out{i}"))).collect();
            let mut node = Node::new(NodeId::from_bytes([81; 16]), d.id.clone());
            node.pos = nodecraft_graph::Position { x: 40.0, y: 60.0 };
            (node.inputs, node.outputs) = (d.inputs.clone(), d.outputs.clone());
            let card = world_rect(&node, Some(&d), t);
            assert_eq!(position(card.min, t), node.pos, "the saved place is what it was");
            let places = |card: Rect| {
                let side = |side| (0..count).map(move |i| noodle::anchor(card, side, i, count));
                side(Side::Input).chain(side(Side::Output)).collect::<Vec<_>>()
            };
            let under = card.with_min_y(card.top() + t.card_head_height);
            for (i, at) in places(card).into_iter().enumerate() {
                let (side, edge) = if i < count { (Side::Input, card.left()) } else { (Side::Output, card.right()) };
                assert!(
                    at.x == edge && at.y - noodle::ROW / 2.0 >= under.top() && at.y + noodle::ROW / 2.0 <= under.bottom(),
                    "{} {count}: {at:?} in {card:?}",
                    d.id
                );
                let hit = ports::hit(card, side, i % count, count, 1.0, t);
                assert_eq!((hit.center(), hit.size()), (at, Vec2::splat(noodle::ROW)), "{} {count}", d.id);
            }
            // What a card holds makes it taller, never its ports move.
            let made = nodecraft_types::GenerationId::from_bytes([9; 16]);
            node.history.push(nodecraft_graph::Generation::new(made, vec![Value::Text("Made".into())]));
            node.active = Some(made);
            for spec in &d.params.params {
                node.params.insert(spec.name.clone(), Value::Text("Set".into()));
            }
            let later = world_rect(&node, Some(&d), t);
            assert_eq!(places(later), places(card), "{} {count}", d.id);
        }
    }
}
