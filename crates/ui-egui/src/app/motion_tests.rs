//! What moves by itself, and that nothing does otherwise: the current along the wires into a card that
//! runs, menus that open, and a window at rest, with full and with less motion.
use super::appearance::tests::{assert_still, next_frame};
use super::tests::{chain_harness, chain_id};
use super::topbar_tests::open_entry;
use super::*;
use crate::card::states::{Kind, Mark, Status};
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_types::Modality;
use std::time::Duration;

type Shell = Harness<'static, NodeCraftApp>;

fn running() -> Status {
    Status { marks: vec![Mark { kind: Kind::Running(Some(0.4)), word: "40 %".into(), said: "40 %".into(), about: "".into(), act: None }], ..Default::default() }
}

/// Three cards at reading size, a wire between each two; the middle one runs.
fn scene() -> Shell {
    let mut h = chain_harness();
    let canvas = h.state().canvas;
    for (n, x, y) in [(2, 560.0, 120.0), (3, 860.0, 480.0)] {
        h.state_mut().session.dispatch("node.move", &json!({"canvas": canvas, "id": chain_id(n), "pos": {"x": x, "y": y}})).unwrap();
    }
    h.state_mut().view = CanvasView { pan: Vec2::new(60.0, 160.0), zoom: 0.8 };
    h.state_mut().card_states.posed.insert(chain_id(2), running());
    h.run_steps(30);
    h
}

fn less(h: &mut Shell, motion: &str) {
    h.state_mut().session.dispatch("view.motion.set", &json!({"motion": motion})).unwrap();
    h.run_steps(2);
}

/// The strokes of what is drawn as a wire, and those of the light on top of them at its full strength.
fn wires(h: &Shell) -> (Vec<egui::Stroke>, Vec<(Pos2, egui::Stroke)>) {
    let t = h.state().theme.tokens();
    let solid = |color: &egui::epaint::ColorMode| match color {
        egui::epaint::ColorMode::Solid(color) => Some(*color),
        egui::epaint::ColorMode::UV(_) => None,
    };
    let (mut wires, mut light) = (Vec::new(), Vec::new());
    for clipped in &h.output().shapes {
        match &clipped.shape {
            egui::Shape::CubicBezier(curve) => wires.extend(solid(&curve.stroke.color).map(|color| egui::Stroke::new(curve.stroke.width, color))),
            egui::Shape::Path(path) if solid(&path.stroke.color) == Some(t.current) => {
                light.extend(path.points.last().map(|head| (*head, egui::Stroke::new(path.stroke.width, t.current))));
            }
            _ => {}
        }
    }
    (wires, light)
}

/// The heads of the light seen in the next second.
fn watch(h: &mut Shell) -> Vec<Pos2> {
    let mut heads = Vec::new();
    for _ in 0..60 {
        h.step();
        heads.extend(wires(h).1.into_iter().map(|(head, _)| head));
    }
    heads
}

#[test]
fn light_runs_along_the_wire_into_a_running_card_by_a_timer_and_stops_with_it() {
    let mut h = scene();
    let heads = watch(&mut h);
    assert!(heads.len() > 20, "{heads:?}");
    let (from, to) = (h.state().painted[&chain_id(1)], h.state().painted[&chain_id(2)]);
    let app = h.state();
    let gap = app.view.to_screen(app.viewport.min, from.max).x..=app.view.to_screen(app.viewport.min, to.min).x;
    assert!(heads.iter().all(|head| (gap.start() - 1.0..=gap.end() + 1.0).contains(&head.x)), "{heads:?} in {gap:?}: not on the wire out of it");
    assert!(heads.windows(2).filter(|pair| pair[1].x > pair[0].x).count() > heads.len() / 2, "towards the card: {heads:?}");
    // Its frames come from a timer: no two sooner than a running job is followed anyway.
    for _ in 0..30 {
        h.step();
        let wait = next_frame(&h);
        assert!((Duration::from_millis(45)..=Duration::from_millis(70)).contains(&wait), "{wait:?}");
    }
    h.state_mut().card_states.posed.clear();
    assert_still(&mut h, "after the run");
    assert!(watch(&mut h).is_empty());
}

#[test]
fn nobody_pays_for_light_nobody_sees() {
    let mut h = scene();
    assert!(!watch(&mut h).is_empty());
    let view = h.state().view;

    h.state_mut().view.pan = Vec2::new(60.0, 3000.0);
    h.run_steps(2);
    assert_still(&mut h, "the running card out of sight");
    assert!(watch(&mut h).is_empty());

    h.state_mut().view = CanvasView { zoom: 0.5, ..view };
    h.run_steps(2);
    assert_still(&mut h, "zoomed out to posters");
    assert!(watch(&mut h).is_empty());
    h.state_mut().view = view;
    h.run_steps(2);
    assert!(!watch(&mut h).is_empty(), "and it goes on when it is back in sight");

    type Hide = fn(&mut egui::ViewportInfo, bool);
    for (what, hide) in [
        ("a minimized window", (|info, hidden| info.minimized = Some(hidden)) as Hide),
        ("a window behind others", |info, hidden| info.occluded = Some(hidden)),
    ] {
        // Only both together say that it can be seen.
        let info = h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default();
        (info.minimized, info.occluded) = (Some(false), Some(false));
        hide(info, true);
        h.run_steps(2);
        assert_still(&mut h, what);
        assert!(watch(&mut h).is_empty(), "{what}");
        hide(h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default(), false);
        h.run_steps(2);
        assert!(!watch(&mut h).is_empty(), "{what}, back again");
    }
}

#[test]
fn with_less_motion_the_wire_is_only_brighter() {
    let mut h = scene();
    let wire = h.state().theme.tokens().wire(Modality::Text);
    let usual = |stroke: &&egui::Stroke| stroke.color == wire;
    assert_eq!(wires(&h).0.iter().filter(usual).count(), 2, "with full motion the light says it");
    less(&mut h, "less");
    assert_still(&mut h, "a running card with less motion");
    assert!(watch(&mut h).is_empty(), "nothing moves");
    let t = h.state().theme.tokens();
    let (strokes, _) = wires(&h);
    let as_wide = |width: f32| strokes.iter().filter(|stroke| usual(stroke) && stroke.width == width).count();
    assert_eq!((as_wide(t.wire_width), as_wide(t.wire_width_hover)), (1, 1), "the wire out of it is as ever, the one into it wider: {strokes:?}");
    let core = egui::Stroke::new(t.stroke_hairline, t.current);
    assert_eq!(strokes.iter().filter(|stroke| **stroke == core).count(), 1, "and bright inside: {strokes:?}");
    // Beside a selection the others stand back, but not one whose card runs.
    h.state_mut().selection.only(chain_id(4));
    h.run_steps(2);
    assert_eq!(wires(&h).0.iter().filter(usual).count(), 1);
    h.state_mut().selection.clear();
    h.state_mut().card_states.posed.clear();
    h.run_steps(2);
    let strokes = wires(&h).0;
    assert_eq!(strokes.iter().filter(|stroke| **stroke == egui::Stroke::new(t.wire_width, wire)).count(), 2, "until the run ends: {strokes:?}");
    assert!(!strokes.contains(&core));
}

#[test]
fn a_ring_that_turns_stands_still_with_less_motion() {
    for (reduced, turns) in [(false, true), (true, false)] {
        let mut h = Harness::builder().with_step_dt(1.0 / 60.0).build_ui(|ui| crate::controls::busy(ui, ThemeKind::Dark.tokens(), "Reading the file…"));
        crate::theme::apply(&h.ctx, ThemeKind::Dark);
        crate::theme::set_reduced_motion(&h.ctx, reduced);
        let ring = |h: &Harness<'static>| h.output().shapes.iter().map(|shape| format!("{:?}", shape.shape)).collect::<Vec<_>>();
        h.run_steps(3);
        let before = ring(&h);
        assert!(h.query_by_role(Role::ProgressIndicator).is_some() && h.query_by_label("Reading the file…").is_some());
        let wait = h.output().viewport_output.get(&egui::ViewportId::ROOT).unwrap().repaint_delay;
        assert!(wait < Duration::from_secs(1), "it still looks whether the work is done");
        h.run_steps(1);
        assert_eq!(ring(&h) != before, turns, "less: {reduced}");
        assert!(turns || wait >= Duration::from_millis(50), "but not in every frame: {wait:?}");
    }
}

/// Steps until the menu row called `name` is there and can be seen, and says where.
fn row(h: &mut Shell, name: &str) -> Rect {
    for _ in 0..10 {
        h.step();
        if let Some(row) = h.query_by_role_and_label(Role::Button, name)
            && opacity(h, name) > 0.0
        {
            return row.rect();
        }
    }
    panic!("no {name}");
}

/// How much of the words `name` in a menu can be seen: 1 is all, 0 none.
fn opacity(h: &Shell, name: &str) -> f32 {
    fn find(shape: &egui::Shape, name: &str) -> Option<f32> {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, name)),
            egui::Shape::Text(text) if text.galley.text() == name => {
                Some(text.opacity_factor * text.override_text_color.unwrap_or(text.fallback_color).to_normalized_gamma_f32()[3])
            }
            _ => None,
        }
    }
    h.output().shapes.iter().find_map(|shape| find(&shape.shape, name)).unwrap_or(0.0)
}

fn click_at(h: &mut Shell, pos: Pos2) {
    // As a hand does: the pointer comes, presses and lets go, a frame each.
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
    }
    h.step();
}

fn open_card_menu(h: &mut Shell) {
    let app = h.state();
    let card = app.view.rect_to_screen(app.viewport.min, app.painted[&chain_id(2)]);
    let pos = Pos2::new(card.center().x, card.top() + 6.0);
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
    }
}

#[test]
fn a_click_in_the_first_frame_of_a_menu_hits_what_is_under_the_pointer() {
    // Every place in the row counts, up to its edges: a menu that slides moves another one there.
    for share in [0.04, 0.5, 0.96] {
        let mut h = scene();
        open_card_menu(&mut h);
        let at = row(&mut h, "Select downstream");
        click_at(&mut h, Pos2::new(at.center().x, at.top() + at.height() * share));
        h.run_steps(3);
        assert_eq!(h.state().selection.nodes(), &[chain_id(2), chain_id(3)].into(), "at {share} of the row");
        assert!(h.query_by_role_and_label(Role::Button, "Select downstream").is_none(), "and the menu closes");

        let mut h = scene();
        open_entry(&mut h, "File");
        let at = row(&mut h, "Budgets");
        assert!(!h.state().budgets.open);
        click_at(&mut h, Pos2::new(at.center().x, at.top() + at.height() * share));
        h.run_steps(3);
        assert!(h.state().budgets.open, "at {share} of the row");
    }
}

#[test]
fn a_menu_fades_in_where_it_stays() {
    let mut h = scene();
    h.state_mut().card_states.posed.clear();
    let time = |h: &Shell| h.ctx.input(|i| i.time);
    for (open, name) in [(open_card_menu as fn(&mut Shell), "Select downstream"), (|h| open_entry(h, "File"), "Budgets")] {
        less(&mut h, "full");
        open(&mut h);
        let (at, began) = (row(&mut h, name), time(&h));
        let mut seen = vec![opacity(&h, name)];
        while *seen.last().unwrap() < 1.0 {
            assert!(time(&h) - began < 0.3, "{name}: {seen:?}");
            h.step();
            assert_eq!(h.get_by_role_and_label(Role::Button, name).rect(), at, "{name} never moves");
            seen.push(opacity(&h, name));
        }
        assert!(seen[0] < 0.5 && seen.is_sorted(), "{name}: {seen:?}");
        let took = time(&h) - began;
        assert!((0.1..=0.2).contains(&took), "{name} took {took} s: {seen:?}");
        assert_still(&mut h, name);
        h.key_press(egui::Key::Escape);
        h.run_steps(20);

        less(&mut h, "less");
        open(&mut h);
        assert_eq!(row(&mut h, name), at);
        assert_eq!(opacity(&h, name), 1.0, "{name} is there at once with less motion");
        assert_still(&mut h, name);
        h.key_press(egui::Key::Escape);
        h.run_steps(20);
    }
}

/// Panels and notices come as menus do, whichever way they are opened.
#[test]
fn panels_and_notices_fade_in_and_are_there_at_once_with_less_motion() {
    use super::shell::{dock::Dockable, dock_tests::open_panel};
    const SAID: &str = "The provider is busy. Nothing was charged.";
    type Open = fn(&mut NodeCraftApp);
    let shown: [(&str, Open); 8] = [
        ("Canvases", |app| assert!(open_panel(app, Dockable::Sheets))),
        ("Versions", |app| assert!(open_panel(app, Dockable::Versions))),
        ("Settings", |app| assert!(open_panel(app, Dockable::Settings))),
        ("Share live", |app| assert!(open_panel(app, Dockable::Share))),
        ("Result details", |app| assert!(open_panel(app, Dockable::Details))),
        ("Project storage", |app| assert!(open_panel(app, Dockable::Storage))),
        ("Publish as Technique", |app| assert!(app.publish_canvas(None))),
        (SAID, |app| app.notice = app.notices.error(SAID)),
    ];
    for (name, open) in shown {
        for motion in ["full", "less"] {
            let mut h = scene();
            h.state_mut().card_states.posed.clear();
            let mut sharing = super::sharing::tests::crowd(&["Mara"]);
            sharing.panel.open = false;
            h.state_mut().sharing = Some(sharing);
            less(&mut h, motion);
            h.run_steps(8);
            open(h.state_mut());
            let mut seen = Vec::new();
            for _ in 0..40 {
                h.step();
                seen.push(opacity(&h, name));
            }
            seen.retain(|seen| *seen > 0.0);
            assert_eq!(seen.last(), Some(&1.0), "{name}: {seen:?}");
            // Not back and forth: it never gets fainter.
            assert!(seen.is_sorted(), "{name}: {seen:?}");
            let half = seen.iter().filter(|seen| **seen < 1.0).count();
            if motion == "full" {
                assert!((3..=12).contains(&half), "{name}: {seen:?}");
            } else {
                assert_eq!(half, 0, "{name} is there at once: {seen:?}");
            }
            assert_still(&mut h, name);
        }
    }
}

/// The wires of a running card, at reading size and with less motion, and a menu halfway in.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_what_moves() {
    use super::card_surface_tests::pictured;
    use super::whole_canvas_tests::everything;
    let window = Vec2::new(1200.0, 760.0);
    let near = CanvasView { zoom: 0.9, pan: Vec2::new(110.0, 110.0) };
    for motion in ["full", "less"] {
        pictured(&format!("current-{motion}"), window, everything(), |h| {
            h.state_mut().view = near;
            less(h, motion);
            // Where the light is halfway along most of them.
            h.run_steps(30);
            while motion == "full" && wires(h).1.len() < 5 {
                h.step();
            }
        });
    }
    let folder = std::path::PathBuf::from(std::env::var_os("NODECRAFT_SHOTS").unwrap_or_default());
    for (kind, theme) in [(ThemeKind::Dark, "dark"), (ThemeKind::Light, "light")] {
        let mut h = super::appearance::look_tests::shell(everything(), window, kind);
        open_entry(&mut h, "File");
        row(&mut h, "Budgets");
        for at in ["first", "third", "half"] {
            h.render().unwrap().save(folder.join(format!("menu-{at}-{theme}.png"))).unwrap();
            h.run_steps(2);
        }
        h.run_steps(20);
        h.render().unwrap().save(folder.join(format!("menu-open-{theme}.png"))).unwrap();
    }
}
