//! What the full-window editors have in common: one row of tools at the top, their lists at the left, the
//! settings at the right, and the picture between them, in windows of every size.
use super::*;
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_engine::import::{Incoming, import_media};
use nodecraft_types::EdgeId;

type Shell = Harness<'static, NodeCraftApp>;

const PICTURE: NodeId = NodeId::from_bytes([71; 16]);
const VIDEO: NodeId = NodeId::from_bytes([72; 16]);
const SECOND: NodeId = NodeId::from_bytes([73; 16]);
const SOUND: NodeId = NodeId::from_bytes([74; 16]);
const EDITOR: NodeId = NodeId::from_bytes([75; 16]);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Layers,
    Deck,
    Timeline,
    Mask,
}

const KINDS: [(Kind, &str); 4] = [(Kind::Layers, "layers"), (Kind::Deck, "slides"), (Kind::Timeline, "timeline"), (Kind::Mask, "mask")];

/// A dusk made of numbers.
fn dusk() -> Vec<u8> {
    let (w, h) = (480u32, 270u32);
    let pixel = |x: u32, y: u32| {
        let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
        if v > 0.72 + 0.06 * (u * 9.0).sin() {
            return [48, 34, 74, 255];
        }
        if (u - 0.4).hypot((v - 0.55) * 0.56) < 0.08 {
            return [255, 226, 170, 255];
        }
        let mix = |a: f32, b: f32| (a + (b - a) * v) as u8;
        [mix(44.0, 236.0), mix(40.0, 150.0), mix(98.0, 110.0), 255]
    };
    let pixels: Vec<u8> = (0..h).flat_map(|y| (0..w).flat_map(move |x| pixel(x, y))).collect();
    nodecraft_media::encode_png(w, h, &pixels, &Default::default()).unwrap()
}

/// Bytes that say they are a WebM: nothing here can play them, but their length is known.
fn webm() -> Vec<u8> {
    let mut bytes = b"\x1A\x45\xDF\xA3\x9f\x42\x82\x84webm".to_vec();
    bytes.resize(64, 0);
    bytes
}

/// The head of a sound, and nothing to hear.
fn wav() -> Vec<u8> {
    let mut bytes = b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00".to_vec();
    bytes.resize(64, 0);
    bytes
}

fn source(app: &mut NodeCraftApp, id: NodeId, kind: &str, title: &str, name: &str, bytes: &[u8], ms: Option<u64>) {
    let canvas = app.canvas;
    let mut asset = import_media(&mut app.session, &Incoming { name, bytes }).unwrap();
    asset.meta.duration_ms = ms.or(asset.meta.duration_ms);
    app.session.dispatch("node.create", &json!({"canvas": canvas, "id": id, "kind": kind, "pos": {"x": -300, "y": -160}})).unwrap();
    app.session.dispatch("node.title", &json!({"canvas": canvas, "id": id, "title": title})).unwrap();
    app.session.dispatch("node.param_set", &json!({"canvas": canvas, "id": id, "name": "asset", "value": Value::Media(asset)})).unwrap();
}

fn wire(app: &mut NodeCraftApp, n: u8, from: NodeId, port: &str) {
    let edge = json!({"id": EdgeId::from_bytes([80 + n; 16]), "from": {"node": from, "port": "out"}, "to": {"node": EDITOR, "port": port}, "order": n});
    app.session.dispatch("edge.connect", &json!({"canvas": app.canvas, "edge": edge})).unwrap();
}

/// A project with something for the editor of `kind`.
fn scene(kind: Kind) -> NodeCraftApp {
    let mut app = NodeCraftApp::headless().unwrap();
    let canvas = app.canvas;
    let run = |app: &mut NodeCraftApp, command: &str, mut params: serde_json::Value| {
        params["canvas"] = json!(canvas);
        params["id"] = json!(EDITOR);
        app.session.dispatch(command, &params).unwrap_or_else(|error| panic!("{command}: {}", error.message));
    };
    source(&mut app, PICTURE, "source.image", "Dune at dusk", "dusk.png", &dusk(), None);
    let title = json!({"id": "title", "name": "Title", "x": 640, "y": 170, "width": 1000, "height": 150, "content": {"kind": "text", "text": "Dunes at dusk", "size": 110, "align": "center", "color": "#ffffff"}});
    let badge = json!({"id": "badge", "name": "Badge", "x": 1060, "y": 520, "width": 220, "height": 220, "rotation": -12, "content": {"kind": "shape", "shape": "ellipse", "fill": "#e2483d", "stroke": "#ffffff", "stroke_width": 8}});
    let mut closing = title.clone();
    closing["content"]["color"] = json!("#22304a");
    closing["content"]["text"] = json!("Thank you");
    match kind {
        Kind::Layers => {
            run(&mut app, "node.create", json!({"kind": nodecraft_nodes::layers::ID, "pos": {"x": 200, "y": -110}}));
            run(&mut app, "node.title", json!({"title": "Festival poster"}));
            for (name, value) in [("width", 1280), ("height", 720)] {
                run(&mut app, "node.param_set", json!({"name": name, "value": Value::Unsigned(nodecraft_types::Unsigned(value))}));
            }
            wire(&mut app, 1, PICTURE, nodecraft_nodes::layers::INPUT);
            for layer in [title, badge] {
                run(&mut app, "layers.add", json!({"layer": layer}));
            }
        }
        Kind::Deck => {
            run(&mut app, "deck.create", json!({"pos": {"x": 200, "y": -110}, "title": "Film pitch", "nodes": [PICTURE], "fields": []}));
            let more = json!({"id": "second", "name": "Closing", "layers": [badge, closing]});
            run(&mut app, "deck.slide_add", json!({"slide": more, "index": 1}));
            run(&mut app, "deck.slide_add", json!({"slide": {"id": "third", "name": "", "layers": []}, "index": 2}));
        }
        Kind::Timeline => {
            source(&mut app, VIDEO, "source.video", "Slow push-in", "one.webm", &webm(), Some(6000));
            source(&mut app, SECOND, "source.video", "Harbour study", "two.webm", &webm(), Some(4000));
            source(&mut app, SOUND, "source.audio", "Narration", "narration.wav", &wav(), Some(7500));
            run(&mut app, "node.create", json!({"kind": nodecraft_nodes::timeline::ID, "pos": {"x": 200, "y": -110}}));
            run(&mut app, "node.title", json!({"title": "Dune film"}));
            wire(&mut app, 1, VIDEO, nodecraft_nodes::timeline::INPUT);
            wire(&mut app, 2, SECOND, nodecraft_nodes::timeline::INPUT);
            wire(&mut app, 3, PICTURE, nodecraft_nodes::timeline::STILLS_INPUT);
            wire(&mut app, 4, SOUND, nodecraft_nodes::timeline::AUDIO_INPUT);
            use nodecraft_nodes::timeline::{Input, auto_id};
            // The sound has a track of its own already.
            run(&mut app, "timeline.track_add", json!({"kind": "video"}));
            run(&mut app, "timeline.update", json!({"clip": auto_id(Input::Stills, &PICTURE.to_string(), 0), "set": {"track": 2, "at_us": 1_500_000}}));
            run(&mut app, "timeline.update", json!({"clip": auto_id(Input::Audio, &SOUND.to_string(), 0), "set": {"at_us": 1_000_000}}));
            let first = auto_id(Input::Clips, &VIDEO.to_string(), 0);
            run(&mut app, "timeline.update", json!({"clip": first, "set": {"fade_in_us": 500_000, "transition_us": 1_000_000}}));
            for (id, text, start) in [("one", "Dunes at dusk", 0), ("two", "The harbour wakes", 5_200_000)] {
                run(&mut app, "timeline.caption_add", json!({"caption": id, "text": text, "start_us": start, "end_us": start + 2_500_000}));
            }
        }
        Kind::Mask => {
            let (expand, edges) = (NodeId::from_bytes([76; 16]), [EdgeId::from_bytes([86; 16]), EdgeId::from_bytes([87; 16])]);
            let params = json!({"canvas": canvas, "from": {"node": PICTURE, "port": "out"}, "expand": expand, "mask": EDITOR, "edges": edges, "pos": {"x": 200, "y": -110}});
            app.session.dispatch("mask.create", &params).unwrap();
            run(&mut app, "node.title", json!({"title": "Sun mask"}));
            let points: Vec<[f64; 2]> = (0..=12).map(|n| f64::from(n) / 12.0).map(|at| [0.3 + 0.2 * at, 0.55 + 0.08 * (at * 6.0).sin()]).collect();
            run(&mut app, "node.mask_set", json!({"strokes": [{"size": 0.12, "hardness": 0.7, "erase": false, "points": points}]}));
            app.session
                .dispatch("mask.margins_set", &json!({"canvas": canvas, "id": expand, "margins": {"left": 0, "top": 0, "right": 96, "bottom": 0}}))
                .unwrap();
        }
    }
    app
}

/// `kind`'s editor in a window that has drawn the canvas first, as a person opens it.
fn opened(kind: Kind, size: Vec2, theme: crate::theme::ThemeKind) -> Shell {
    let mut h = super::appearance::look_tests::shell(scene(kind), size, theme);
    h.run_steps(2);
    let app = h.state_mut();
    match kind {
        Kind::Layers => app.open_layer_editor(EDITOR),
        Kind::Deck => app.open_deck_editor(EDITOR),
        Kind::Timeline => app.open_timeline_editor(EDITOR),
        Kind::Mask => app.mask_editor = Some(mask_editor::MaskEditor::new(app.canvas, EDITOR)),
    }
    h.run_steps(4);
    h
}

/// Picks something that has settings: a layer, a slide's layer, a clip.
fn pick(h: &mut Shell, kind: Kind) {
    let app = h.state_mut();
    match kind {
        Kind::Layers => app.layer_editor.as_mut().unwrap().selected = vec!["title".into()],
        Kind::Deck => {
            h.get_by_label("2 · Closing").click();
            h.run_steps(3);
            h.state_mut().deck_editor.as_mut().unwrap().layers_mut().unwrap().selected = vec!["badge".into()];
        }
        Kind::Timeline => {
            let clip = nodecraft_nodes::timeline::auto_id(nodecraft_nodes::timeline::Input::Clips, &VIDEO.to_string(), 0);
            let editor = app.timeline_editor.as_mut().unwrap();
            (editor.selected, editor.playhead_us) = (Some(clip), 2_000_000);
        }
        Kind::Mask => app.mask_editor.as_mut().unwrap().prompt = "A lighthouse on the horizon, its lamp lit".into(),
    }
    h.run_steps(3);
}

/// Windows from large to the smallest there is, one of them at 200 %.
const WINDOWS: [(Vec2, f32); 5] = [
    (Vec2::new(1440.0, 900.0), 1.0),
    (Vec2::new(1000.0, 700.0), 1.0),
    (Vec2::new(640.0, 400.0), 1.0),
    (Vec2::new(1440.0, 900.0), 2.0),
    (Vec2::new(320.0, 200.0), 1.0),
];

fn names(h: &Shell, name: &str) -> Vec<Rect> {
    h.query_all_by_label(name).map(|node| node.rect()).collect()
}

/// The editors close at the same place, in every window, and nothing in their row of tools is cut off:
/// what has no room there is in the menu at its end.
#[test]
fn every_editor_closes_at_the_same_place_and_keeps_all_its_tools() {
    let tools: [&[&str]; 4] = [
        &["Add text", "Add shape"],
        &["Add slide", "Add text", "Add shape", "Add source", "Export", "Present"],
        &["Split at playhead", "Add picture track", "Add sound track", "Add caption", "Export for another editor…"],
        &["Brush", "Eraser", "Undo stroke", "Clear"],
    ];
    // There is still an edit to make once a mask is painted.
    let close = |kind| if kind == Kind::Mask { super::editor_frame::CLOSE } else { super::editor_frame::DONE };
    let mut ends = Vec::new();
    for ((kind, _), tools) in KINDS.into_iter().zip(tools) {
        let mut h = opened(kind, WINDOWS[0].0, crate::theme::ThemeKind::Dark);
        let mut closed = Vec::new();
        for (size, scale) in WINDOWS {
            let at = format!("{kind:?} in {size:?} at {scale}");
            h.ctx.set_zoom_factor(scale);
            h.set_size(size);
            h.run_steps(8);
            assert_eq!(crate::a11y_check::unnamed_controls(&h), Vec::<String>::new(), "{at}");
            let window = h.ctx.content_rect();
            let mut before = f32::NEG_INFINITY;
            for name in tools.iter().copied().chain(["Undo", "Redo", close(kind)]) {
                let Some(rect) = names(&h, name).first().copied() else { continue };
                assert!(window.contains_rect(rect) && rect.left() >= before, "{at}: {name} at {rect:?}, the one before ends at {before}");
                before = rect.right();
            }
            closed.push(["Undo", "Redo", close(kind)].map(|name| names(&h, name)[0]));
            let hidden: Vec<&str> = tools.iter().copied().filter(|name| names(&h, name).is_empty()).collect();
            assert_eq!(hidden.is_empty(), names(&h, super::editor_frame::MORE).is_empty(), "{at}: {hidden:?}");
            if !hidden.is_empty() {
                h.get_by_label(super::editor_frame::MORE).click();
                h.run_steps(20);
                assert!(hidden.iter().all(|name| !names(&h, name).is_empty()), "{at}: {hidden:?} are in the menu");
                h.key_press(egui::Key::Escape);
                h.run_steps(20);
                assert!(!egui::Popup::is_any_open(&h.ctx), "{at}");
                assert_eq!(names(&h, close(kind)).len(), 1, "{at}: Escape closes the menu, not the editor");
            }
        }
        ends.push(closed);
    }
    assert!(ends.windows(2).all(|pair| pair[0] == pair[1]), "{ends:?}");
}

/// A narrow window shows one column at a time, and every one of them can be reached.
#[test]
fn a_narrow_window_has_the_columns_as_tabs() {
    let shows: [&[(&str, &str)]; 4] = [
        &[("Layers", "Show Badge"), ("Settings", "Add font file…"), ("Edit", "Layer stage")],
        &[("Slides", "2 · Closing"), ("Layers", "Show Dune at dusk"), ("Settings", "Add font file…"), ("Edit", "Layer stage")],
        &[("Preview", "Picture at the playhead"), ("Clips", "Play Narration"), ("Settings", "Render quality"), ("Timeline", "Playhead")],
        &[("Settings", "Hardness"), ("Paint", "Mask painting area")],
    ];
    for ((kind, _), shows) in KINDS.into_iter().zip(shows) {
        let mut h = opened(kind, Vec2::new(320.0, 200.0), crate::theme::ThemeKind::Dark);
        for (tab, holds) in shows {
            let tab = h.query_all_by_role_and_label(egui::accesskit::Role::Button, tab).last().unwrap_or_else(|| panic!("{kind:?}: no {tab}")).rect();
            h.hover_at(tab.center());
            h.step();
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton { pos: tab.center(), button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
                h.step();
            }
            h.run_steps(4);
            for (_, other) in shows {
                assert_eq!(names(&h, other).is_empty(), other != holds, "{kind:?}: {other} while {holds} is to be seen");
            }
        }
    }
}

/// A slide's or layer's settings that are being typed in stay until the field lets go, also in a narrow window.
#[test]
fn a_field_that_is_typed_in_keeps_its_column() {
    let mut h = opened(Kind::Layers, Vec2::new(640.0, 400.0), crate::theme::ThemeKind::Dark);
    pick(&mut h, Kind::Layers);
    let name = || egui::accesskit::Role::TextInput;
    // A press beside the words writes on at their end.
    let field = h.get_by_role_and_label(name(), "Name").rect();
    let beside = field.left_center() + Vec2::new(60.0, 0.0);
    h.hover_at(beside);
    h.step();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: beside, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    h.event(egui::Event::Text(" line".into()));
    h.run_steps(2);
    assert_eq!(h.get_by_role_and_label(name(), "Name").value().as_deref(), Some("Title line"));
    let layers = h.query_all_by_role_and_label(egui::accesskit::Role::Button, "Layers").last().unwrap().rect().center();
    h.hover_at(layers);
    h.step();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: layers, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    h.run_steps(4);
    assert!(h.query_by_label("Title line").is_some(), "the new name is in the list");
}

/// The playhead is a slider: the arrow keys move it by a frame, and stop at the ends.
#[test]
fn the_arrow_keys_move_the_playhead_by_a_frame() {
    let mut h = opened(Kind::Timeline, Vec2::new(1000.0, 700.0), crate::theme::ThemeKind::Dark);
    let revision = h.state().session.revision();
    let at = |h: &Shell| h.state().timeline_editor.as_ref().unwrap().playhead_us;
    h.get_by_label("Playhead").focus();
    h.run_steps(2);
    for (key, to) in [(egui::Key::ArrowLeft, 0), (egui::Key::ArrowRight, 33_333), (egui::Key::ArrowRight, 66_667), (egui::Key::ArrowLeft, 33_333)] {
        h.key_press(key);
        h.run_steps(2);
        assert!(at(&h).abs_diff(to) <= 1, "{key:?}: {} instead of {to}", at(&h));
    }
    assert_eq!(h.state().session.revision(), revision, "looking changes nothing");
}

#[test]
fn an_editor_nobody_touches_asks_for_no_frame() {
    for (kind, name) in KINDS {
        let mut h = opened(kind, Vec2::new(1000.0, 700.0), crate::theme::ThemeKind::Dark);
        pick(&mut h, kind);
        // A picture that is ready, or a card that is done, is something to draw.
        super::tests::cards_done(&mut h);
        super::tests::pictures(&mut h);
        for motion in ["full", "less"] {
            h.state_mut().session.dispatch("view.motion.set", &json!({"motion": motion})).unwrap();
            h.hover_at(Pos2::new(1.0, 1.0));
            super::appearance::tests::assert_still(&mut h, name);
            let tools = match kind {
                Kind::Timeline => ["Done", "Later"],
                Kind::Mask => ["Close", "Eraser"],
                Kind::Layers | Kind::Deck => ["Done", "Raise"],
            };
            for over in tools {
                h.hover_at(names(&h, over)[0].center());
                // Until its tooltip is there.
                h.run_steps(50);
                super::appearance::tests::assert_still(&mut h, over);
            }
        }
    }
}

/// An editor says a message once, in the same frame as the canvas does: over what it edits, also after that was
/// pressed, clear of the tools, and it can be put away.
#[test]
fn a_message_floats_over_the_editor_once() {
    const SAID: &str = "The provider refused the request.";
    for (kind, _) in KINDS {
        for size in [Vec2::new(1440.0, 900.0), Vec2::new(640.0, 400.0)] {
            let mut h = opened(kind, size, crate::theme::ThemeKind::Dark);
            let app = h.state_mut();
            app.notice = app.notices.error(SAID);
            h.run_steps(6);
            // A press on the editor brings its window to the top.
            let at = Pos2::new(size.x / 2.0, size.y / 2.0);
            h.hover_at(at);
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
                h.step();
            }
            h.run_steps(4);
            let said = h.query_all_by_label(SAID).map(|node| node.rect()).collect::<Vec<_>>();
            assert_eq!(said.len(), 1, "{kind:?} {size:?}: {said:?}");
            let close = if matches!(kind, Kind::Mask) { "Close" } else { "Done" };
            let tools = h.get_all_by_role_and_label(egui::accesskit::Role::Button, close).next().unwrap().rect();
            assert!(said[0].top() > tools.bottom() && said[0].bottom() < size.y, "{kind:?} {size:?}: {said:?} under {tools:?}");
            let window = egui::Id::new(["layer_editor", "deck_editor", "timeline_editor", "mask_editor"][kind as usize]);
            let over = h.ctx.layer_id_at(said[0].center()).unwrap();
            assert!(over.id != window, "{kind:?} {size:?}: the editor covers it");
        }
    }
}

/// Pictures of the editors: `NODECRAFT_SHOTS=/abs/folder … nextest run --run-ignored only -E 'test(pictures_of_the_editors)'`.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_editors() {
    use super::appearance::look_tests::save_both;
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    let folder = std::path::Path::new(&folder);
    let wait = |h: &mut Shell| {
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(15));
            h.step();
        }
    };
    for (kind, name) in KINDS {
        for (at, size) in
            [("1440", Vec2::new(1440.0, 900.0)), ("1000", Vec2::new(1000.0, 700.0)), ("640", Vec2::new(640.0, 400.0)), ("320", Vec2::new(320.0, 200.0))]
        {
            let mut h = opened(kind, size, crate::theme::ThemeKind::Dark);
            wait(&mut h);
            save_both(&mut h, folder, &format!("{name}-{at}"));
            if size.x >= 1000.0 {
                pick(&mut h, kind);
                save_both(&mut h, folder, &format!("{name}-{at}-picked"));
            }
            if kind == Kind::Mask && (size.x == 1000.0 || size.x == 320.0) {
                // Another picture under the mask, of another shape, and then none.
                let square = nodecraft_media::encode_png(240, 240, &[150; 240 * 240 * 4], &Default::default()).unwrap();
                let app = h.state_mut();
                let asset = import_media(&mut app.session, &Incoming { name: "square.png", bytes: &square }).unwrap();
                for (now, value) in [("reshaped", json!(Value::Media(asset))), ("empty", json!(null))] {
                    let canvas = h.state().canvas;
                    h.state_mut().session.dispatch("node.param_set", &json!({"canvas": canvas, "id": PICTURE, "name": "asset", "value": value})).unwrap();
                    wait(&mut h);
                    save_both(&mut h, folder, &format!("{name}-{at}-{now}"));
                }
            }
            if kind == Kind::Timeline && size.x >= 1000.0 {
                h.get_by_label("Dunes at dusk").click();
                h.run_steps(3);
                save_both(&mut h, folder, &format!("{name}-{at}-caption"));
            }
            if matches!(kind, Kind::Timeline | Kind::Layers) && size.x != 1440.0 {
                let app = h.state_mut();
                app.notice = app.notices.error("The provider refused the request: invalid size.");
                h.run_steps(8);
                save_both(&mut h, folder, &format!("{name}-{at}-said"));
            }
        }
    }
}
