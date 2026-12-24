//! The toolbar over the selected card, and the card's menu opened from a button.
use super::generate_tests::{N, scene};
use super::*;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

fn bar(h: &Harness<'static, NodeCraftApp>) -> Rect {
    h.ctx.memory(|memory| memory.area_rect(egui::Id::new(("card_toolbar", N)))).expect("a toolbar")
}

fn card(h: &Harness<'static, NodeCraftApp>) -> Rect {
    h.state().view.rect_to_screen(h.state().viewport.min, *h.state().painted.get(&N).unwrap())
}

fn nodes(h: &Harness<'static, NodeCraftApp>) -> Vec<nodecraft_graph::Node> {
    let canvas = h.state().canvas;
    h.state().session.document().canvases()[&canvas].nodes().values().cloned().collect()
}

#[test]
fn the_toolbar_covers_neither_its_card_nor_the_bars_wherever_the_card_is() {
    let (mut h, _) = scene("mock-square");
    h.state_mut().selection.only(N);
    h.run();
    let (start, pan, viewport) = (card(&h), h.state().view.pan, h.state().viewport);
    let mut sides = [0; 3];
    for x in [-40.0, 200.0, viewport.width() - start.width() - 20.0] {
        for y in [-60.0, 40.0, 90.0, 260.0, viewport.height() - 80.0] {
            h.state_mut().view.pan = pan + (viewport.min + Vec2::new(x, y) - start.min);
            h.run_steps(3);
            let (bar, card) = (bar(&h), card(&h));
            assert!(!bar.intersects(card), "a card at {x}, {y}: {bar:?} covers {card:?}");
            assert!(viewport.expand(0.5).contains_rect(bar), "a card at {x}, {y}: {bar:?} leaves {viewport:?}");
            assert!(bar.top() >= h.state().topbar_rect().bottom(), "a card at {x}, {y}: {bar:?} covers the application row");
            sides[if bar.bottom() <= card.top() {
                0
            } else if bar.top() >= card.bottom() {
                1
            } else {
                2
            }] += 1;
        }
    }
    assert!(sides[0] > 0 && sides[1] + sides[2] > 0, "over the card where there is room, elsewhere where there is none: {sides:?}");
}

/// With its top out of sight the toolbar goes under the card, but not on the title of the card there
/// while there is room elsewhere.
#[test]
fn the_toolbar_lies_on_no_other_card_where_there_is_room_beside() {
    let (mut h, _) = scene("mock-square");
    let next = NodeId::from_bytes([0x5a; 16]);
    let canvas = h.state().canvas;
    let below = h.state_mut().navigation.geometry.rects[&N];
    let at = json!({"x": below.left(), "y": below.bottom() + 24.0});
    h.state_mut().session.dispatch("node.create", &json!({"canvas": canvas, "id": next, "kind": "text.split", "pos": at})).unwrap();
    for size in [Vec2::new(1200.0, 850.0), Vec2::new(1000.0, 700.0), Vec2::new(640.0, 400.0)] {
        let tall = card(&h).height();
        for y in [-40.0, 40.0 - tall, 90.0 - tall] {
            put(&mut h, size, Vec2::new(4.0, y));
            let app = h.state();
            let other = app.view.rect_to_screen(app.viewport.min, app.navigation.geometry.rects[&next]);
            assert!(!bar(&h).intersects(other), "{size:?}, {y}: {:?} covers {other:?}", bar(&h));
            assert!(!bar(&h).intersects(card(&h)), "{size:?}, {y}");
        }
    }
}

/// With cards below and at both sides it stays right under its card, rather than beside another one far away.
#[test]
fn the_toolbar_stays_with_its_card_where_there_is_no_room_round_it() {
    let (mut h, _) = scene("mock-square");
    let canvas = h.state().canvas;
    let own = h.state_mut().navigation.geometry.rects[&N];
    let beside = own.width() + 40.0;
    for (n, at) in
        [(0x5a, own.left_bottom() + Vec2::new(0.0, 24.0)), (0x5b, own.left_top() + Vec2::new(beside, 0.0)), (0x5c, own.left_top() - Vec2::new(beside, 0.0))]
    {
        let id = NodeId::from_bytes([n; 16]);
        h.state_mut().session.dispatch("node.create", &json!({"canvas": canvas, "id": id, "kind": "text.split", "pos": {"x": at.x, "y": at.y}})).unwrap();
    }
    let tall = card(&h).height();
    put(&mut h, Vec2::new(1200.0, 850.0), Vec2::new(50.0, 90.0 - tall));
    let (bar, card) = (bar(&h), card(&h));
    assert!(bar.top() >= card.bottom() && bar.top() < card.bottom() + 20.0 && bar.left() == card.left(), "{bar:?} for {card:?}");
}

/// Window sizes, the interface at 100 % and at 200 %, which leaves half of the points each way.
#[cfg(not(target_arch = "wasm32"))]
fn windows() -> impl Iterator<Item = Vec2> {
    [Vec2::new(1200.0, 850.0), Vec2::new(1000.0, 700.0), Vec2::new(640.0, 400.0)].into_iter().flat_map(|window| [window, window / 2.0])
}

/// What stands on the canvas for good: the bars, the rail, the dock, and the zoom pill with the map.
#[cfg(not(target_arch = "wasm32"))]
fn chrome(h: &Harness<'static, NodeCraftApp>) -> Vec<(&'static str, Rect)> {
    let app = h.state();
    let frame = app.shell_frame();
    let dock = frame.dock.map(|rect| ("dock", rect));
    frame.pieces().chain(dock).chain(app.corner_piece().map(|rect| ("corner", rect))).filter(|(_, rect)| rect.is_positive()).collect()
}

/// Card `N` with two results and its toolbar in a window of `size`, its corner this far into the free canvas.
#[cfg(not(target_arch = "wasm32"))]
fn put(h: &mut Harness<'static, NodeCraftApp>, size: Vec2, at: Vec2) {
    // A test's window has a margin of 8 points round what it shows.
    h.set_size(size + Vec2::splat(16.0));
    h.state_mut().selection.only(N);
    h.run_steps(8);
    let app = h.state_mut();
    let corner = app.shell_frame().content.min + at;
    let there = app.view.rect_to_screen(app.viewport.min, app.navigation.geometry.rects[&N]).min;
    app.view.pan_by(corner - there);
    h.run_steps(6);
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn the_toolbar_is_clear_of_all_that_stands_there_and_of_its_cards_title() {
    let (mut h, _) = scene("mock-square");
    record(&mut h, 1, [8, 16]);
    let mut wrong = Vec::new();
    for size in windows() {
        for (map, dock) in [(false, false), (true, false), (false, true)] {
            (h.state_mut().navigation.visible, h.state_mut().versions.open) = (map, dock);
            for x in [-120.0, 4.0, 200.0, size.x - 160.0] {
                for y in [-40.0, 0.0, 6.0, 30.0, 70.0, size.y - 120.0] {
                    put(&mut h, size, Vec2::new(x, y));
                    let what = format!("{size:?}, map {map}, dock {dock}, card at {x}, {y}");
                    let area = egui::Id::new(("card_toolbar", N));
                    let shown = h.ctx.memory(|memory| memory.areas().is_visible(&egui::LayerId::new(egui::Order::Middle, area)));
                    let card = card(&h);
                    let frame = h.state().shell_frame();
                    assert_eq!(frame.dock.is_some(), dock, "{what}");
                    let hidden = !card.intersects(frame.content) || (dock && !frame.beside);
                    if shown == hidden {
                        wrong.push(format!("{what}: there is {}toolbar", if shown { "a " } else { "no " }));
                    }
                    if !shown {
                        continue;
                    }
                    let bar = bar(&h);
                    if !frame.content.expand(0.6).contains_rect(bar) {
                        wrong.push(format!("{what}: {bar:?} leaves {:?}", frame.content));
                    }
                    for (name, rect) in chrome(&h) {
                        if rect.shrink(0.6).intersects(bar) {
                            wrong.push(format!("{what}: {bar:?} lies on the {name} at {rect:?}"));
                        }
                    }
                    let title = card.with_max_y(card.top() + crate::noodle::rows_bottom(0) * h.state().view.zoom).intersect(frame.content);
                    // Without its height under the title it can only cover that.
                    if title.is_positive() && title.bottom() + bar.height() <= frame.content.bottom() && title.shrink(0.6).intersects(bar) {
                        wrong.push(format!("{what}: {bar:?} covers the title at {title:?}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn what_a_card_opens_is_clear_of_all_that_stands_there() {
    let mut wrong = Vec::new();
    for label in [card::composer::RUN_SETTINGS, "Results: "] {
        let mut opened = 0;
        for size in windows() {
            for map in [false, true] {
                for at in [Vec2::new(10.0, 10.0), Vec2::new(size.x - 440.0, 10.0), Vec2::new(10.0, size.y - 560.0), Vec2::new(40.0, -260.0)] {
                    let (mut h, _) = scene("mock-square");
                    record(&mut h, 1, [8, 16]);
                    record(&mut h, 2, [8, 16]);
                    h.state_mut().navigation.visible = map;
                    put(&mut h, size, at);
                    let what = format!("{label} in {size:?}, map {map}, card at {at:?}");
                    let visible = |h: &Harness<'static, NodeCraftApp>| h.ctx.memory(|memory| memory.areas().visible_layer_ids());
                    let before = visible(&h);
                    let button = h
                        .get_all_by_role(Role::Button)
                        .filter(|node| node.accesskit_node().label().is_some_and(|name| name.starts_with(label)))
                        .map(|node| node.rect().center())
                        .find(|at| h.ctx.layer_id_at(*at).is_some_and(|layer| layer.order == egui::Order::Background || layer.order == egui::Order::Middle));
                    // Out of view, or under something else: nobody presses that.
                    let in_reach = |at: &Pos2| {
                        let above = chrome(&h).into_iter().map(|(_, rect)| rect).chain(h.state().toolbar);
                        h.state().shell_frame().content.contains(*at) && !above.into_iter().any(|rect| rect.contains(*at))
                    };
                    let Some(button) = button.filter(in_reach) else { continue };
                    h.drag_at(button);
                    h.run_steps(1);
                    h.drop_at(button);
                    h.run_steps(12);
                    let new: Vec<_> = visible(&h).into_iter().filter(|layer| !before.contains(layer) && layer.order == egui::Order::Foreground).collect();
                    let Some(popup) = new.first().and_then(|layer| h.ctx.memory(|memory| memory.area_rect(layer.id))) else {
                        wrong.push(format!("{what}: nothing opened"));
                        continue;
                    };
                    opened += 1;
                    if !h.state().viewport.expand(0.6).contains_rect(popup) {
                        wrong.push(format!("{what}: {popup:?} leaves the window"));
                    }
                    for (name, rect) in chrome(&h) {
                        if rect.shrink(0.6).intersects(popup) {
                            wrong.push(format!("{what}: {popup:?} lies on the {name} at {rect:?}"));
                        }
                    }
                }
            }
        }
        assert!(opened > 12, "{label}: opened {opened} times: {}", wrong.join("\n"));
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn duplicate_does_what_its_shortcut_does() {
    let copy = |by_key: bool| {
        let (mut h, _) = scene("mock-square");
        h.state_mut().selection.only(N);
        h.run();
        let before = nodes(&h);
        if by_key {
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::D);
        } else {
            h.get_by_role_and_label(Role::Button, "Duplicate").click();
        }
        h.run_steps(3);
        let new: Vec<_> = nodes(&h).into_iter().filter(|node| before.iter().all(|old| old.id != node.id)).collect();
        assert_eq!(new.len(), 1);
        assert_eq!(h.state().selection.nodes(), &[new[0].id].into(), "the copy is what is selected");
        (new[0].pos, new[0].title.clone(), new[0].params.clone())
    };
    assert_eq!(copy(false), copy(true));
}

#[test]
fn a_cards_menu_opens_from_its_title_and_from_the_toolbar() {
    let (mut h, _) = scene("mock-square");
    assert!(h.query_by_label("Comment on this card").is_none());
    // Not selected: the only button is the card's own.
    h.get_by_role_and_label(Role::Button, card::MENU).click();
    h.run_steps(3);
    assert!(h.query_by_label("Comment on this card").is_some(), "from the title");
    assert_eq!(h.state().selection.nodes(), &[N].into(), "a menu acts on the selection, so its card is that");
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.query_by_label("Comment on this card").is_none());
    assert!(h.state().menu_at.is_none());

    card_toolbar::press(&mut h, card::MENU);
    h.run_steps(3);
    assert!(h.query_by_label("Comment on this card").is_some(), "from the toolbar");
    let row = h.get_by_label("Comment on this card").rect();
    assert!((row.top() - bar(&h).bottom()).abs() < 200.0 && row.left() >= bar(&h).left(), "it hangs from its button: {row:?}, {:?}", bar(&h));
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    // By key as well.
    h.get_by_role_and_label(Role::Button, "Duplicate").focus();
    h.run();
    for _ in 0..4 {
        if h.query_by_label("Comment on this card").is_none() {
            h.key_press(egui::Key::Tab);
            h.run();
            let more = h.get_all_by_role_and_label(Role::Button, card::MENU).any(|button| button.accesskit_node().is_focused());
            if more {
                h.key_press(egui::Key::Enter);
                h.run_steps(3);
            }
        }
    }
    assert!(h.query_by_label("Comment on this card").is_some(), "by key");
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_menu_opened_from_a_button_saves_what_is_there_now() {
    let _serial = export_tests::EXPORT_TESTS.lock().unwrap();
    let (mut h, _) = scene("mock-square");
    let canvas = h.state().canvas;
    let dir = tempfile::tempdir().unwrap();
    for (n, side) in [(1, 8), (2, 16)] {
        let png = nodecraft_media::encode_png(side, side, &vec![200; (side * side * 4) as usize], &Default::default()).unwrap();
        let hash = h.state_mut().session.import_asset(&png).unwrap();
        let made = Value::Media(nodecraft_types::AssetRef { hash, mime: "image/png".parse().unwrap(), meta: Default::default() });
        let made = nodecraft_graph::Generation::new(nodecraft_types::GenerationId::from_bytes([n; 16]), vec![made]);
        h.state_mut().session.dispatch("run.record", &json!({"canvas": canvas, "results": [{"node": N, "generation": made}]})).unwrap();
        h.run_steps(3);
        let to = dir.path().join(format!("{n}.png"));
        h.state_mut().exports.answer = Some(to.clone());
        h.get_all_by_role_and_label(Role::Button, card::MENU).next().unwrap().click();
        h.run_steps(3);
        h.get_by_label("Save as…").click();
        h.run_steps(2);
        export_tests::finish(&mut h);
        assert_eq!(std::fs::read(to).unwrap(), png, "the result of now, not of the menu before");
    }
}

/// Records a result with these pictures, each this many points a side, and returns their files.
#[cfg(not(target_arch = "wasm32"))]
fn record(h: &mut Harness<'static, NodeCraftApp>, n: u8, sides: [u32; 2]) -> [Vec<u8>; 2] {
    let canvas = h.state().canvas;
    let files = sides.map(|side| nodecraft_media::encode_png(side, side, &vec![200; (side * side * 4) as usize], &Default::default()).unwrap());
    let made = files.each_ref().map(|png| {
        let hash = h.state_mut().session.import_asset(png).unwrap();
        Value::Media(nodecraft_types::AssetRef { hash, mime: "image/png".parse().unwrap(), meta: Default::default() })
    });
    let made = nodecraft_graph::Generation::new(nodecraft_types::GenerationId::from_bytes([n; 16]), vec![Value::List(made.to_vec())]);
    h.state_mut().session.dispatch("run.record", &json!({"canvas": canvas, "results": [{"node": N, "generation": made}]})).unwrap();
    h.run_steps(3);
    super::tests::pictures(h);
    files
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn all_to_a_folder_saves_what_the_menu_was_opened_for() {
    let _serial = export_tests::EXPORT_TESTS.lock().unwrap();
    let (mut h, _) = scene("mock-square");
    h.state_mut().selection.only(N);
    let old = record(&mut h, 1, [8, 16]);
    super::card_toolbar::press(&mut h, "Save result");
    // A run finishes while the menu is open.
    record(&mut h, 2, [24, 32]);
    let dir = tempfile::tempdir().unwrap();
    h.state_mut().exports.answer = Some(dir.path().to_path_buf());
    h.get_by_label("All 2 to a folder…").click();
    h.run_steps(2);
    export_tests::finish(&mut h);
    let mut saved: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|file| std::fs::read(file.unwrap().path()).unwrap()).collect();
    saved.sort_by_key(Vec::len);
    let mut old = old.to_vec();
    old.sort_by_key(Vec::len);
    assert_eq!(saved, old);
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_menu_opened_from_a_button_is_about_the_card_wherever_the_pointer_is() {
    let (mut h, _) = scene("mock-square");
    record(&mut h, 1, [8, 16]);
    let picture = h.get_by_label("Image 16×16").rect().center();
    h.hover_at(picture);
    h.run_steps(3);
    let ctx = h.ctx.clone();
    h.state_mut().open_card_menu(&ctx, N, picture + Vec2::splat(60.0));
    h.run_steps(3);
    assert!(h.query_by_label("Save as").is_some(), "both pictures, not only the one under the pointer");
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_what_opens_over_a_selected_card() {
    let selected = NodeId::from_bytes([2; 16]);
    const LARGE: Vec2 = Vec2::new(1440.0, 900.0);
    for (name, label, size) in [
        ("toolbar", None, LARGE),
        ("run-settings", Some("Run settings"), LARGE),
        ("run-settings-small", Some("Run settings"), Vec2::new(640.0, 400.0)),
        ("menu", Some(card::MENU), LARGE),
        ("results", Some("Results: "), LARGE),
    ] {
        let app = super::card_heights_tests::gallery(nodecraft_graph::CardLayout::Roomy);
        super::card_surface_tests::pictured(&format!("over-{name}"), size, app, |h| {
            let pan = if size == LARGE { Vec2::new(70.0, 170.0) } else { Vec2::new(-280.0, -340.0) };
            h.state_mut().view = CanvasView { zoom: 1.0, pan };
            h.state_mut().selection.only(selected);
            h.run_steps(20);
            let card = h.state().view.rect_to_screen(h.state().viewport.min, *h.state().painted.get(&selected).unwrap());
            if let Some(label) = label {
                let bar = h.ctx.memory(|memory| memory.area_rect(egui::Id::new(("card_toolbar", selected)))).unwrap();
                let near = |rect: Rect| if label == card::MENU { bar.contains_rect(rect) } else { card.contains_rect(rect) };
                h.get_all_by_role(Role::Button)
                    .filter(|node| node.accesskit_node().label().is_some_and(|name| name.contains(label)))
                    .find(|node| near(node.rect()))
                    .unwrap_or_else(|| panic!("{label}"))
                    .click();
            }
            h.run_steps(20);
        });
    }
}
