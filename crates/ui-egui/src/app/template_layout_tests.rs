//! The starter templates as they open in the window: no card lies on another, and wires run to the right.
use super::card_surface_tests::pictured;
use super::tests::cards_done;
use super::*;
use egui_kittest::Harness;
use nodecraft_engine::templates;

fn window(app: NodeCraftApp) -> Harness<'static, NodeCraftApp> {
    let window = Harness::builder().with_step_dt(1.0 / 60.0).with_max_steps(120).with_size(Vec2::new(1600.0, 1100.0));
    window.build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app)
}

/// Adds a template and opens its canvas, as **Add template** does.
fn add(app: &mut NodeCraftApp, entry: &templates::Entry) {
    app.session.dispatch("template.add", &json!({"id": entry.id})).unwrap();
    app.open_canvas(entry.canvas);
}

#[test]
fn every_template_opens_with_its_cards_apart_and_its_wires_running_to_the_right() {
    let mut h = window(NodeCraftApp::headless().unwrap());
    let (mut cards, mut wires, mut sheets) = (0, 0, 0);
    let entries = templates::entries().unwrap();
    assert!(entries.len() > 50, "{}", entries.len());
    for entry in &entries {
        add(h.state_mut(), entry);
        cards_done(&mut h);
        let ctx = h.ctx.clone();
        h.state_mut().dispatch_navigation(&ctx, "canvas.fit_all", &json!({})).unwrap();
        h.run_steps(30);
        let app = h.state();
        let scene = &app.session.document().canvases()[&entry.canvas];
        if app.on_sheet() {
            sheets += 1;
            h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
            continue;
        }
        let drawn: Vec<_> = app.painted.iter().collect();
        assert_eq!(drawn.len(), scene.nodes().len(), "{}: all of its cards are in the window", entry.id);
        for (n, (a, at)) in drawn.iter().enumerate() {
            for (b, other) in drawn.iter().skip(n + 1) {
                let [a, b] = [a, b].map(|id| &scene.nodes()[*id].kind);
                assert!(!at.expand(8.0).intersects(**other), "{}: {a} at {at:?} and {b} at {other:?}", entry.id);
            }
        }
        for edge in scene.edges().values() {
            let (from, to) = (app.painted[&edge.from.node], app.painted[&edge.to.node]);
            assert!(from.right() + 8.0 < to.left(), "{}: a wire runs from {from:?} back to {to:?}", entry.id);
        }
        (cards, wires) = (cards + drawn.len(), wires + scene.edges().len());
        // A project holds fewer canvases than there are templates.
        h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(sheets, 1, "a sheet has rows, not cards");
    assert!(cards > 150 && wires > 50, "{cards} cards, {wires} wires");
}

#[test]
fn a_template_and_the_room_its_cards_got_are_one_step() {
    let mut app = NodeCraftApp::headless().unwrap();
    let before = app.session.document().clone();
    let entry = templates::entries().unwrap().into_iter().find(|entry| entry.id == "storyboard").unwrap();
    add(&mut app, &entry);
    assert_eq!(app.card_heights(), nodecraft_graph::CardLayout::Roomy);
    // Its cards are numbered, and have no wires to say in which order they go.
    let mut cards: Vec<_> = app.session.document().canvases()[&entry.canvas].nodes().values().collect();
    cards.sort_by(|a, b| a.pos.y.total_cmp(&b.pos.y).then(a.pos.x.total_cmp(&b.pos.x)));
    assert_eq!(cards.iter().map(|node| node.title.as_str().trim()).collect::<Vec<_>>(), ["1", "2", "3", "4", "5"]);
    app.session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(app.session.document(), &before);
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_templates() {
    for entry in templates::entries().unwrap() {
        if !["storyboard", "elements", "documents", "batch-cross", "train-style", "combine", "action-image-grade", "app-form"].contains(&entry.id.as_str()) {
            continue;
        }
        let mut app = NodeCraftApp::headless().unwrap();
        add(&mut app, &entry);
        // As they opened before they were given room.
        let before = NodeCraftApp::from_session(super::card_heights_tests::published(&entry.id), entry.canvas).unwrap();
        for (when, app) in [("before", before), ("after", app)] {
            pictured(&format!("template-{}-{when}", entry.id), Vec2::new(1440.0, 900.0), app, |h| {
                let ctx = h.ctx.clone();
                h.state_mut().dispatch_navigation(&ctx, "canvas.fit_all", &json!({})).unwrap();
                h.run_steps(30);
            });
        }
    }
}
