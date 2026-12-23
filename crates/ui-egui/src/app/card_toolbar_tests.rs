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
    assert!(h.query_by_label("Comment on this node").is_none());
    // Not selected: the only button is the card's own.
    h.get_by_role_and_label(Role::Button, card::MENU).click();
    h.run_steps(3);
    assert!(h.query_by_label("Comment on this node").is_some(), "from the title");
    assert_eq!(h.state().selection.nodes(), &[N].into(), "a menu acts on the selection, so its card is that");
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.query_by_label("Comment on this node").is_none());
    assert!(h.state().menu_at.is_none());

    card_toolbar::press(&mut h, card::MENU);
    h.run_steps(3);
    assert!(h.query_by_label("Comment on this node").is_some(), "from the toolbar");
    let row = h.get_by_label("Comment on this node").rect();
    assert!((row.top() - bar(&h).bottom()).abs() < 200.0 && row.left() >= bar(&h).left(), "it hangs from its button: {row:?}, {:?}", bar(&h));
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    // By key as well.
    h.get_by_role_and_label(Role::Button, "Duplicate").focus();
    h.run();
    for _ in 0..4 {
        if h.query_by_label("Comment on this node").is_none() {
            h.key_press(egui::Key::Tab);
            h.run();
            let more = h.get_all_by_role_and_label(Role::Button, card::MENU).any(|button| button.accesskit_node().is_focused());
            if more {
                h.key_press(egui::Key::Enter);
                h.run_steps(3);
            }
        }
    }
    assert!(h.query_by_label("Comment on this node").is_some(), "by key");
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
