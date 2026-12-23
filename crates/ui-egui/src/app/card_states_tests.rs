//! Pictures of what cards say about their runs, all states side by side.
use super::card_states::failure;
use super::card_surface_tests::{picture, pictured};
use super::*;
use crate::card::states::{Act, Cost, Going, Kind, Mark, Message, Status};
use nodecraft_types::GenerationId;

const TITLES: [&str; 14] = [
    "Idle",
    "Waiting",
    "Running",
    "Running, no share",
    "Done",
    "Out of date",
    "Mask drifted",
    "Can't check",
    "Failed",
    "Failed, old result",
    "Stopped",
    "Needs you",
    "Words, running",
    "Words, out of date",
];

fn mark(kind: Kind, word: &'static str, act: Option<Act>) -> Mark {
    Mark { kind, word: word.into(), said: word.into(), about: "".into(), act }
}

fn says(mark: Mark, note: Option<&'static str>, message: Option<Message>) -> Status {
    Status { marks: vec![mark], note: note.map(Into::into), going: None, message }
}

/// Cards in each of the states, those from the sixth on with several results, and what they say.
fn all_states() -> (NodeCraftApp, Vec<NodeId>) {
    let mut app = NodeCraftApp::headless().unwrap();
    let canvas = app.canvas;
    let old: Vec<_> = app.session.document().canvases()[&canvas].nodes().keys().copied().collect();
    for id in old {
        app.session.dispatch("node.remove", &json!({"canvas": canvas, "id": id})).unwrap();
    }
    let hash = app.session.import_asset(&picture()).unwrap();
    let image = Value::Media(nodecraft_types::AssetRef {
        hash,
        mime: "image/png".parse().unwrap(),
        meta: nodecraft_types::MediaMeta { width: Some(480), height: Some(270), ..Default::default() },
    });
    let words = Value::Text("The desert keeps its own time.\n\nBy noon the ridge has moved a hand's width, and nobody has seen it go. By dusk it has moved back, and the sand is smooth again.".into());
    let ids: Vec<NodeId> = (0..TITLES.len()).map(|i| NodeId::from_bytes([i as u8 + 1; 16])).collect();
    for (i, (id, title)) in ids.iter().zip(TITLES).enumerate() {
        let writes = i >= 12;
        let kind = if writes { nodecraft_nodes::generation::TEXT_KIND } else { nodecraft_nodes::generation::KIND };
        let values = [("prompt".to_owned(), Value::Text("Same ridge, ten minutes later. Keep the haze.".into()))].into();
        let mut node = app.session.kinds().get(kind).unwrap().instantiate_instance(*id, Default::default(), &values).unwrap();
        node.title = title.into();
        node.pos = nodecraft_graph::Position { x: 380.0 * (i % 5) as f32, y: 560.0 * (i / 5) as f32 };
        let results = match i {
            1..=3 | 8 | 10 | 11 => 0,
            5 | 13 => 3,
            _ => 1,
        };
        app.session.dispatch("node.add", &json!({"canvas": canvas, "node": node})).unwrap();
        for n in 0..results {
            let made = nodecraft_graph::Generation::new(
                GenerationId::from_bytes([(i * 16 + n + 1) as u8; 16]),
                vec![if writes { words.clone() } else { image.clone() }],
            );
            app.session.dispatch("run.record", &json!({"canvas": canvas, "results": [{"node": id, "generation": made}]})).unwrap();
        }
    }
    let going = |share, cost: &str| Some(Going { share, stoppable: true, cost: Cost::Said(cost.into()) });
    let failed = failure("rate limited: the provider asked to wait", Some("Not charged."), Some(Act::Details));
    let states = [
        Status::default(),
        Status {
            note: Some("Starts when there is room".into()),
            going: going(None, "0.04 USD est."),
            ..says(mark(Kind::Waiting, "Waiting", None), None, None)
        },
        Status {
            note: Some("About 0:40 left".into()),
            going: going(Some(0.42), "0.04 USD est."),
            ..says(mark(Kind::Running(Some(0.42)), "42 %", None), None, None)
        },
        Status { note: Some("0:12 so far".into()), going: going(None, "up to 0.08 USD"), ..says(mark(Kind::Running(None), "Running", None), None, None) },
        says(mark(Kind::Done, "Done in 14 s", None), None, None),
        says(super::stale_badges::stale_mark(), Some("The prompt changed"), None),
        says(super::mask_badges::Drift::Changed.mark(), None, None),
        says(super::stale_badges::unchecked_mark("It can't be checked"), None, None),
        says(mark(Kind::Failed, "Failed", Some(Act::Details)), None, Some(failed.clone())),
        Status { marks: vec![mark(Kind::Failed, "Failed", Some(Act::Details)), super::stale_badges::stale_mark()], message: Some(failed), ..Status::default() },
        says(
            mark(Kind::Stopped, "Stopped", None),
            None,
            Some(Message {
                title: "It was already sent".into(),
                about: "It was stopped after that, so it may still be billed.".into(),
                main: Some(("Run again", "", Act::Again, None)),
                more: None,
            }),
        ),
        says(
            mark(Kind::Held, "Needs you", Some(Act::Queue)),
            None,
            Some(Message {
                title: "A paid result isn't on its card".into(),
                about: "The card changed while it ran. Keeping it sends and charges nothing.".into(),
                main: Some(("Keep result", "", Act::Keep(1), None)),
                more: Some(Act::Queue),
            }),
        ),
        Status { note: Some("0:05 so far".into()), going: going(None, "0.01 USD est."), ..says(mark(Kind::Running(None), "Running", None), None, None) },
        says(super::stale_badges::stale_mark(), Some("A card before it is out of date"), None),
    ];
    app.card_states.posed = ids.iter().copied().zip(states).collect();
    (app, ids)
}

/// Every kind of card, in `columns` columns, each in one of the states if `states`.
fn all_kinds(columns: usize, states: bool) -> NodeCraftApp {
    let (posed, ids) = all_states();
    let said: Vec<Status> = ids.iter().filter_map(|id| posed.card_states.posed.get(id).cloned()).collect();
    let mut app = NodeCraftApp::headless().unwrap();
    let canvas = app.canvas;
    let old: Vec<_> = app.session.document().canvases()[&canvas].nodes().keys().copied().collect();
    for id in old {
        app.session.dispatch("node.remove", &json!({"canvas": canvas, "id": id})).unwrap();
    }
    let kinds: Vec<String> = app.session.kinds().descriptors().map(|kind| kind.id.clone()).collect();
    let mut bottoms = vec![0.0_f32; columns];
    for (i, kind) in kinds.iter().enumerate() {
        let id = NodeId::from_bytes([i as u8 + 1; 16]);
        let (column, bottom) = bottoms.iter_mut().enumerate().min_by(|a, b| a.1.total_cmp(b.1)).unwrap();
        // One that can't be made from nothing, such as a workflow's, isn't.
        if app.session.dispatch("node.create", &json!({"canvas": canvas, "id": id, "kind": kind, "pos": {"x": 380.0 * column as f32, "y": *bottom}})).is_ok() {
            let node = &app.session.document().canvases()[&canvas].nodes()[&id];
            let contract = app.session.kinds().get(kind).unwrap();
            *bottom += card::world_size(node, Some(contract.descriptor()), crate::theme::ThemeKind::Dark.tokens()).y + 70.0;
            if states {
                app.card_states.posed.insert(id, said[i % said.len()].clone());
            }
        }
    }
    app
}

fn look(name: &str, size: Vec2, zoom: f32, scale: f32, app: NodeCraftApp) {
    pictured(name, size, app, |h| {
        let ctx = h.ctx.clone();
        h.state_mut().dispatch_navigation(&ctx, "canvas.minimap_toggle", &json!({})).unwrap();
        h.ctx.set_zoom_factor(scale);
        h.state_mut().view = CanvasView { zoom, pan: Vec2::new(40.0, 100.0) };
        h.run_steps(30);
    });
}

#[test]
#[ignore = "pictures for a look by eye: NODECRAFT_SHOTS"]
fn pictures_of_every_kind_and_state_together() {
    look("together-100-a", Vec2::new(2700.0, 1700.0), 1.0, 1.0, all_kinds(7, true));
    look("together-70", Vec2::new(2760.0, 1700.0), 0.7, 1.0, all_kinds(10, true));
    look("together-40", Vec2::new(1900.0, 1000.0), 0.4, 1.0, all_kinds(12, true));
    look("together-15", Vec2::new(900.0, 500.0), 0.15, 1.0, all_kinds(12, true));
}

#[test]
#[ignore = "pictures for a look by eye: NODECRAFT_SHOTS"]
fn pictures_in_a_small_window_and_twice_as_large() {
    for (name, size, zoom, scale) in [
        ("small-100", Vec2::new(640.0, 400.0), 1.0, 1.0),
        ("small-70", Vec2::new(640.0, 400.0), 0.7, 1.0),
        ("small-40", Vec2::new(640.0, 400.0), 0.4, 1.0),
        ("twice-100", Vec2::new(1440.0, 1000.0), 1.0, 2.0),
        ("twice-40", Vec2::new(1440.0, 1000.0), 0.4, 2.0),
    ] {
        look(name, size, zoom, scale, all_states().0);
    }
}

#[test]
#[ignore = "pictures for a look by eye: NODECRAFT_SHOTS"]
fn pictures_of_every_state() {
    for zoom in [1.0_f32, 0.7, 0.4, 0.15] {
        let (app, _) = all_states();
        let around = zoom.max(0.4);
        look(&format!("states-{:.0}", zoom * 100.0), Vec2::new(1960.0 * around + 20.0, 1720.0 * around + 140.0), zoom, 1.0, app);
    }
}

fn shown(zoom: f32) -> (egui_kittest::Harness<'static, NodeCraftApp>, Vec<NodeId>) {
    let (app, ids) = all_states();
    let mut h = egui_kittest::Harness::builder()
        .with_max_steps(120)
        .with_size(Vec2::new(2000.0, 1900.0))
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.state_mut().view = CanvasView { zoom, pan: Vec2::new(40.0, 100.0) };
    // Its pictures take a moment to read.
    for _ in 0..40 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    (h, ids)
}

/// What is written on the card, and where.
fn on_card(h: &egui_kittest::Harness<'static, NodeCraftApp>, id: NodeId) -> (Rect, Vec<(String, Rect)>) {
    let app = h.state();
    let card = app.view.rect_to_screen(app.viewport.min, app.painted[&id]);
    let around = card.expand(1.0);
    (card, super::overview_tests::texts(h).into_iter().filter(|(_, at)| around.contains(at.center())).collect())
}

#[test]
fn every_state_says_its_word_in_the_title_row_and_its_detail_below() {
    let (h, ids) = shown(1.0);
    let said = &h.state().card_states.posed;
    for id in ids {
        let (card, texts) = on_card(&h, id);
        let title_row = card.with_max_y(card.top() + h.state().theme.tokens().card_head_height);
        let status = &said[&id];
        for mark in status.marks.iter().take(1) {
            let word = texts.iter().find(|(text, at)| *text == mark.word && title_row.contains_rect(*at));
            assert!(word.is_some(), "{mark:?} in the title row: {texts:?}");
        }
        for detail in status.note.iter().map(AsRef::as_ref).chain(status.message.iter().map(|message| message.title.as_str())) {
            assert!(
                texts.iter().any(|(text, at)| text == detail && at.top() > title_row.bottom() && card.contains_rect(*at)),
                "{detail:?} on the card: {texts:?}"
            );
        }
        // Nothing is left under the card.
        assert!(texts.iter().all(|(_, at)| at.bottom() <= card.bottom() + 1.0), "{texts:?}");
    }
}

#[test]
fn the_results_of_a_card_that_runs_again_stand_on_its_bar() {
    let (mut h, ids) = shown(1.0);
    let (several, half_done) = (ids[5], h.state().card_states.posed[&ids[2]].clone());
    let note = half_done.note.clone().unwrap();
    let level = |h: &egui_kittest::Harness<'static, NodeCraftApp>, note: &str| {
        let (_, texts) = on_card(h, several);
        let at = |wanted: &str| texts.iter().find(|(text, _)| text == wanted).unwrap_or_else(|| panic!("no {wanted:?}: {texts:?}")).1;
        assert!((at("3 of 3").center().y - at(note).center().y).abs() < 1.5, "both chips at one height: {texts:?}");
        at("3 of 3").center().y
    };
    let rest = level(&h, "The prompt changed");
    h.state_mut().card_states.posed.insert(several, half_done);
    h.run_steps(3);
    assert!(rest - level(&h, &note) >= 4.0, "above the bar, not on it");
}

#[test]
fn a_card_far_away_is_a_poster_and_farther_away_a_colour() {
    let (h, ids) = shown(0.4);
    for (id, title) in ids.iter().zip(TITLES) {
        let (card, texts) = on_card(&h, *id);
        let name = texts.iter().find(|(text, _)| text == title).unwrap_or_else(|| panic!("no name: {texts:?}"));
        assert!(card.contains_rect(name.1) && card.bottom() - name.1.bottom() < 12.0, "at its foot: {name:?} in {card:?}");
        assert!(name.1.height() >= 7.0, "{name:?}");
    }
    for zoom in [0.21, 0.15, 0.08] {
        let (h, ids) = shown(zoom);
        for id in ids {
            assert!(on_card(&h, id).1.is_empty(), "no letters at {zoom}: {:?}", on_card(&h, id).1);
        }
        // What is wrong has an outline of its own colour.
        let t = h.state().theme.tokens();
        let outlined = |color| {
            let is = |shape: &egui::Shape| matches!(shape, egui::Shape::Rect(r) if r.stroke.color == color && r.stroke_kind == egui::StrokeKind::Inside);
            h.output().shapes.iter().filter(|clipped| is(&clipped.shape)).count()
        };
        assert_eq!((outlined(t.danger), outlined(t.stale)), (2, 5), "at {zoom}");
        // A screen reader still hears all of it.
        assert!(egui_kittest::kittest::Queryable::query_all_by_label(&h, "Failed").count() == 2);
    }
}

#[test]
fn the_results_of_a_card_close_like_any_popover_and_step_by_keyboard() {
    use egui_kittest::kittest::Queryable;
    let (mut h, ids) = shown(1.0);
    let (canvas, id) = (h.state().canvas, ids[5]);
    let active = |h: &egui_kittest::Harness<'static, NodeCraftApp>| {
        let node = &h.state().session.document().canvases()[&canvas].nodes()[&id];
        node.history.iter().position(|made| Some(made.id) == node.active)
    };
    let click = |h: &mut egui_kittest::Harness<'static, NodeCraftApp>, at: Pos2| {
        h.hover_at(at);
        h.step();
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.step();
        }
        h.run();
    };
    let app = h.state();
    let card = app.view.rect_to_screen(app.viewport.min, app.painted[&id]);
    let chip = h.get_all_by_label("Results: 3 of 3").map(|chip| chip.rect().center()).find(|at| card.contains(*at)).unwrap();
    let open = |h: &egui_kittest::Harness<'static, NodeCraftApp>| h.query_by_label("Clear results").is_some();
    assert!(!open(&h));
    click(&mut h, chip);
    assert!(open(&h));
    click(&mut h, chip);
    assert!(!open(&h), "the chip closes it too");
    click(&mut h, chip);
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(!open(&h), "so does Escape");
    click(&mut h, chip);
    click(&mut h, Pos2::new(1980.0, 1500.0));
    assert!(!open(&h), "and a press elsewhere");

    // With the card focused, the arrow keys step through its results.
    click(&mut h, super::tests::title_in(card));
    assert_eq!(active(&h), Some(2));
    h.key_press(egui::Key::ArrowLeft);
    h.run();
    assert_eq!(active(&h), Some(1));
    h.get_by_label("Results: 2 of 3");
    h.key_press(egui::Key::ArrowRight);
    h.run();
    assert_eq!(active(&h), Some(2));
    // One click on an arrow of the chip is one step.
    let back = h.get_all_by_label("Previous result").map(|arrow| arrow.rect().center()).find(|at| card.contains(*at)).unwrap();
    click(&mut h, back);
    assert_eq!(active(&h), Some(1));
}
