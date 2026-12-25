//! The window as a whole, with everything at once: a long project name, a tag filter, a crowd of
//! people, a running job, a paid result nobody has kept, notices and a panel. Nothing lies on
//! anything else, and what runs, what waits for a decision and what a run costs stay in sight.
use super::*;
use crate::app::shell::{Room, dock::Dockable, project_bar::Words, run_bar::Fold, zoom_pill};
use crate::app::topbar_tests::open_entry;
use egui::accesskit::Role;

const SECOND: NodeId = NodeId::from_bytes([94; 16]);
const THIRD: NodeId = NodeId::from_bytes([95; 16]);
const RUN: &str = "Run changed (Ctrl+Enter)";
const QUEUE: &str = "Queue (1, 1 held)";

/// The desktop's usual window, a small one and the smallest, in points at 100 %.
const WINDOWS: [Vec2; 3] = [Vec2::new(1440.0, 900.0), Vec2::new(1000.0, 700.0), Vec2::new(640.0, 400.0)];
const SCALES: [f32; 6] = [0.8, 1.0, 1.25, 1.5, 1.75, 2.0];

/// A test's window has a margin of 8 points round what it shows.
fn shown(window: Vec2) -> Vec2 {
    window + Vec2::splat(16.0)
}

fn words(room: Room) -> Words {
    let storage = if room == Room::Wide { "83% full" } else { "83%" };
    let name = "The long way home, second cut with the new ending and the harbour scenes".to_owned();
    Words { name, state: Some("Not saved"), unsaved: true, read_only: false, storage: Some(storage.to_owned()) }
}

/// One card is running, one has a paid result nobody has kept, one has not run yet.
pub(super) fn at_work() -> Harness<'static, NodeCraftApp> {
    let slow_model = r#"
[[model]]
id = "mock-slow"
provider = "mock"
provider_model = "mock-slow"
label = "Mock slow image"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.04 USD" }
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]
"#;
    let cut = MockModel { cut_short: Some("the mock stopped before the end"), ..MockModel::new(MockOutput::Image) };
    let slow = MockModel { polls: u32::MAX, ..MockModel::new(MockOutput::Image) };
    let mock = MockProvider::new("mock", [("mock-image".to_owned(), cut), ("mock-slow".to_owned(), slow)]);
    let mut h = scene_in(&format!("{MOCK_IMAGE}{slow_model}"), "mock-square", making(mock), |project, kinds| {
        for (id, model, x) in [(SECOND, "mock-slow", 600.0), (THIRD, "mock-round", 1050.0)] {
            let values = [("model".into(), Value::Text(model.into())), ("prompt".into(), Value::Text("A round".into()))].into();
            let mut node = kinds.get(nodecraft_nodes::generation::KIND).unwrap().instantiate_instance(id, Default::default(), &values).unwrap();
            node.pos = nodecraft_graph::Position { x, y: 120.0 };
            Change::AddNode { canvas: C, node }.apply(project).unwrap();
        }
    });
    for id in [N, SECOND] {
        h.state_mut().request_run(id, crate::app::generate::RunKind::Generate).unwrap();
        frames_until(&mut h, |app| app.run_confirm.is_some());
        accept(&mut h);
        if id == N {
            frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.held().len() == 1));
        } else {
            frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|job| job.sent && !job.state.is_final())));
        }
    }
    let ctx = h.ctx.clone();
    let app = h.state_mut();
    app.shell.words = Some(words);
    app.sharing = Some(crate::app::sharing::tests::crowd(&["Mara", "Jon", "Ida", "Noor", "Per", "Sol", "Wim"]));
    app.dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags": [], "untagged": true})).unwrap();
    app.set_agent_open(false);
    h
}

/// Three that stay until they are dismissed.
pub(super) fn say_a_lot(app: &mut NodeCraftApp) {
    use crate::app::notices::NoticeKind::Error;
    app.notice = app.notices.error("The results folder is full. Nothing was written, and the results are still in the project.");
    app.notice = app.notices.error("The provider is busy. Nothing was charged.");
    app.notice = app.notices.with_action(Error, "One result was made but not kept.", "Show card", "canvas.fit_all");
}

/// Everything that stands on the window over the canvas, as it was last drawn. A card's own toolbar
/// goes with its card.
pub(super) fn surfaces(h: &Harness<'static, NodeCraftApp>) -> Vec<(String, Rect)> {
    let app = h.state();
    let bars = ["project", "tags", "rail", "run"].map(|name| (egui::Id::new(format!("nodecraft.shell.{name}")), name.to_owned()));
    let toolbars = [N, SECOND, THIRD].map(|id| egui::Id::new(("card_toolbar", id)));
    let layers = h.ctx.memory(|m| m.areas().visible_layer_ids());
    let layers = layers.into_iter().filter(|layer| matches!(layer.order, egui::Order::Middle | egui::Order::Foreground) && !toolbars.contains(&layer.id));
    let mut found: Vec<_> = layers
        .filter_map(|layer| {
            let rect = egui::AreaState::load(&h.ctx, layer.id)?.rect();
            let name = bars.iter().find(|(id, _)| *id == layer.id).map_or_else(|| format!("{layer:?}"), |(_, name)| name.clone());
            rect.is_positive().then_some((name, rect))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(found.iter().any(|(name, _)| name == "project") && !app.on_sheet());
    found
}

pub(super) fn assert_nothing_crosses(h: &Harness<'static, NodeCraftApp>, what: &str) {
    let viewport = h.state().viewport;
    let surfaces = surfaces(h);
    for (at, (name, rect)) in surfaces.iter().enumerate() {
        assert!(viewport.expand(0.6).contains_rect(*rect), "{what}: {name} {rect:?} leaves the window {viewport:?}");
        for (other, theirs) in surfaces.iter().skip(at + 1) {
            assert!(!rect.shrink(0.6).intersects(theirs.shrink(0.6)), "{what}: {name} {rect:?} lies on {other} {theirs:?}");
        }
    }
}

/// What a person has open.
type Open = (&'static str, fn(&mut Harness<'static, NodeCraftApp>));
const OPEN: [Open; 12] = [
    ("nothing", |_| {}),
    ("three cards selected", |h| h.state_mut().selection.extend([N, SECOND, THIRD], [])),
    ("the queue", |h| h.state_mut().queue_open = true),
    ("the queue and three cards", |h| {
        h.state_mut().selection.extend([N, SECOND, THIRD], []);
        h.state_mut().queue_open = true;
    }),
    ("spending", |h| h.state_mut().spending.toggle()),
    ("versions", |h| h.state_mut().versions.toggle()),
    ("result details", |h| h.state_mut().open_details(None)),
    ("discussions", |h| open_entry(h, "Comments")),
    ("search", |h| open_entry(h, "Search (Ctrl+F)")),
    ("the tag filter and the map", |h| {
        h.state_mut().navigation.visible = true;
        h.state_mut().tag_filter.open = true;
    }),
    ("the panel to publish with", |h| {
        h.state_mut().publish_canvas(None);
    }),
    // Where the dock would have the whole window, the later one stays.
    ("the panel to publish with, the queue and the map", |h| {
        h.state_mut().navigation.visible = true;
        h.state_mut().queue_open = true;
        h.state_mut().publish_canvas(None);
    }),
];

fn close_all(h: &mut Harness<'static, NodeCraftApp>) {
    let app = h.state_mut();
    app.selection = Default::default();
    app.spending.close();
    app.versions.open = false;
    app.details.open = false;
    (app.queue_open, app.navigation.visible, app.tag_filter.open, app.search.open) = (false, false, false, false);
    app.comments.close();
    app.publishing = None;
    h.run_steps(8);
}

#[test]
fn nothing_crosses_and_what_costs_stays_in_sight_with_everything_at_once() {
    let mut h = at_work();
    say_a_lot(h.state_mut());
    let mut wrong = Vec::new();
    for window in WINDOWS {
        for scale in SCALES {
            h.set_size(shown(window / scale));
            h.run_steps(12);
            for (open, set) in OPEN {
                set(&mut h);
                h.run_steps(24);
                let what = format!("{window:?} at {scale} with {open}");
                let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    assert_nothing_crosses(&h, &what);
                    let app = h.state();
                    let frame = app.shell_frame();
                    assert!(frame.fold < Fold::Least, "{what}: the price stays");
                    if let Some(rail) = frame.rail {
                        let add = h.get_by_role_and_label(Role::Button, "+ Add card").rect();
                        assert!(rail.expand(0.6).contains_rect(add), "{what}: + Add node");
                    }
                    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::new("nodecraft.shell.run"));
                    for (name, said) in [(QUEUE, "1 running, 1 needs you"), (RUN, "0.12 USD est.")] {
                        let button = h.get_by_role_and_label(Role::Button, name);
                        assert!(frame.actions.expand(0.6).contains_rect(button.rect()), "{what}: {name}");
                        assert_eq!(button.accesskit_node().value().as_deref(), Some(said), "{what}: {name}");
                        assert_eq!(h.ctx.layer_id_at(button.rect().center()), Some(layer), "{what}: {name} is covered");
                    }
                }));
                if let Err(why) = checked {
                    wrong.push(why.downcast_ref::<String>().cloned().unwrap_or_default());
                }
                close_all(&mut h);
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// Notices make room for panels, and panels for notices. Whatever the window's size, both come to rest: the
/// stack asks for no frame after frame, which would draw the window again and again for nothing.
#[test]
fn notices_come_to_rest_beside_and_below_every_panel() {
    let mut h = at_work();
    let mut wrong = Vec::new();
    for width in [560.0, 760.0, 1000.0, 1440.0] {
        // Down and up again: what they do depends on where they were.
        for height in (300..=900).step_by(50).chain((325..=875).rev().step_by(50)) {
            h.set_size(shown(Vec2::new(width, height as f32)));
            for (open, set) in [OPEN[2], OPEN[4], OPEN[9]] {
                set(&mut h);
                // One that stays: a timed one asks for the frame it leaves in.
                let app = h.state_mut();
                app.notice = app.notices.error("The provider is busy. Nothing was charged.");
                if height % 100 == 0 {
                    say_a_lot(h.state_mut());
                }
                h.run_steps(12);
                for _ in 0..3 {
                    h.step();
                    let causes = h.ctx.repaint_causes();
                    if let Some(cause) = causes.iter().find(|cause| ["stale.rs", "notices.rs", "notice_place.rs"].iter().any(|file| cause.file.ends_with(file)))
                    {
                        wrong.push(format!("{width}x{height} with {open}: {cause}"));
                    }
                }
                close_all(&mut h);
                h.state_mut().notices = Default::default();
            }
        }
    }
    assert!(wrong.is_empty(), "{} never rest:\n{}", wrong.len(), wrong.join("\n"));
}

/// The selected card's toolbar follows its card, but not under the rail, the dock or out of the window.
#[test]
fn a_cards_toolbar_stays_on_the_free_canvas() {
    let mut h = at_work();
    let toolbar = |h: &Harness<'static, NodeCraftApp>| {
        let id = egui::Id::new(("card_toolbar", SECOND));
        let layer = egui::LayerId::new(egui::Order::Middle, id);
        h.ctx.memory(|m| m.areas().is_visible(&layer)).then(|| egui::AreaState::load(&h.ctx, id).unwrap().rect())
    };
    for window in WINDOWS {
        h.set_size(shown(window));
        h.state_mut().selection.only(SECOND);
        for queue in [false, true] {
            h.state_mut().queue_open = queue;
            h.run_steps(12);
            let free = h.state().shell_frame().content;
            for x in [free.left() - 100.0, free.center().x, free.right() - 40.0] {
                let app = h.state_mut();
                app.view.zoom = 1.0;
                app.view.pan = Vec2::new(x - app.viewport.left() - 600.0, 40.0);
                h.run_steps(6);
                let what = format!("{window:?}, queue {queue}, card at {x}");
                if queue && !h.state().shell_frame().beside {
                    assert_eq!(toolbar(&h), None, "{what}: the panel has the whole canvas");
                    continue;
                }
                let rect = toolbar(&h).unwrap_or_else(|| panic!("{what}: no toolbar"));
                assert!(free.expand(0.6).contains_rect(rect), "{what}: {rect:?} leaves {free:?}");
            }
        }
        h.state_mut().queue_open = false;
        h.run_steps(8);
    }
}

/// Right after start: the way to begin is on the free canvas, whole and in reach.
#[test]
fn an_empty_canvas_says_how_to_begin_clear_of_the_bars_at_every_size() {
    let mut app = NodeCraftApp::headless().unwrap();
    app.guidance = true;
    let id = app.session.document().canvases()[&app.canvas].nodes().keys().next().copied().unwrap();
    app.session.dispatch("node.remove", &json!({"canvas": app.canvas, "id": id})).unwrap();
    let mut h = Harness::builder().with_size(WINDOWS[0]).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    let mut wrong = Vec::new();
    for window in WINDOWS {
        for scale in SCALES {
            h.set_size(shown(window / scale));
            h.run_steps(12);
            let what = format!("{window:?} at {scale}");
            let hint = egui::AreaState::load(&h.ctx, egui::Id::new("nodecraft.empty_canvas")).unwrap().rect();
            if !h.state().viewport.expand(0.6).contains_rect(hint) {
                wrong.push(format!("{what}: {hint:?} leaves the window"));
            }
            wrong.extend(
                surfaces(&h)
                    .into_iter()
                    .filter(|(_, rect)| rect.shrink(0.6).intersects(hint.shrink(0.6)))
                    .map(|(name, rect)| format!("{what}: {name} {rect:?} lies on {hint:?}")),
            );
            let canvas = h.ctx.layer_id_at(hint.center());
            for name in ["Put on the canvas", "Open files", "Use a template"] {
                let button = h.get_by_role_and_label(Role::Button, name).rect();
                if !hint.contains_rect(button) || h.ctx.layer_id_at(button.center()) != canvas {
                    wrong.push(format!("{what}: {name} {button:?} can't be pressed"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Someone else's empty canvas in a shared project asks as well. Whatever is open over it, the question is
/// whole and in reach beside it, or gone where a panel has the canvas.
#[test]
fn the_question_stands_beside_every_panel_and_notice_or_makes_way() {
    let mut app = NodeCraftApp::headless().unwrap();
    app.guidance = true;
    app.shell.words = Some(words);
    app.sharing = Some(crate::app::sharing::tests::crowd(&["Mara", "Jon", "Ida"]));
    app.session.set_access(nodecraft_engine::access::Access::new(nodecraft_sync::Role::Edit, None).unwrap());
    let full = app.canvas;
    let empty = nodecraft_types::CanvasId::from_bytes([0x5e; 16]);
    app.session.dispatch("canvas.create", &json!({"canvas": empty, "title": "Harbour"})).unwrap();
    app.canvas = empty;
    let mut h = Harness::builder().with_size(WINDOWS[0]).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    let mut wrong = Vec::new();
    let check = |h: &Harness<'static, NodeCraftApp>, what: &str, wrong: &mut Vec<String>| {
        let id = egui::Id::new("nodecraft.empty_canvas");
        let app = h.state();
        let frame = app.shell_frame();
        let layer = egui::LayerId::new(egui::Order::Background, id);
        if frame.dock.is_some() && !frame.beside {
            if h.ctx.memory(|m| m.areas().is_visible(&layer)) {
                wrong.push(format!("{what}: it lies below the panel"));
            }
            return;
        }
        if !h.ctx.memory(|m| m.areas().is_visible(&layer)) {
            // Only where notices leave it no room, or a panel that floats lies there.
            let floats = crate::floating::shown(&h.ctx).iter().any(|(panel, _)| Dockable::ALL.iter().all(|docked| docked.id() != *panel));
            let said = surfaces(h).into_iter().find(|(name, _)| name.contains("notice")).map_or(app.viewport.bottom(), |(_, rect)| rect.top());
            if !floats && said - app.usable_canvas(app.theme.tokens()).top() > 150.0 {
                wrong.push(format!("{what}: it is not asked"));
            }
            return;
        }
        let hint = egui::AreaState::load(&h.ctx, id).unwrap().rect();
        for (name, rect) in surfaces(h) {
            if rect.shrink(0.6).intersects(hint.shrink(0.6)) {
                wrong.push(format!("{what}: {name} {rect:?} lies on {hint:?}"));
            }
        }
        for name in ["Put on the canvas", "Open files", "Use a template"] {
            let button = h.get_by_role_and_label(Role::Button, name).rect();
            if !app.viewport.contains_rect(button) || h.ctx.layer_id_at(button.center()) != Some(layer) {
                wrong.push(format!("{what}: {name} {button:?} can't be pressed"));
            }
        }
    };
    for window in WINDOWS {
        for scale in [1.0, 2.0] {
            h.set_size(shown(window / scale));
            h.run_steps(12);
            for panel in Dockable::ALL {
                if !crate::app::shell::dock_tests::open_panel(h.state_mut(), panel) {
                    continue;
                }
                h.run_steps(20);
                check(&h, &format!("{window:?} at {scale} with {panel:?}"), &mut wrong);
                h.state_mut().close_dockable(panel);
            }
            for notices in 1..=3 {
                let app = h.state_mut();
                app.notice = app.notices.error("The provider is busy. Nothing was charged.");
                if notices == 3 {
                    say_a_lot(app);
                }
                h.run_steps(20);
                check(&h, &format!("{window:?} at {scale} with {notices} notices"), &mut wrong);
            }
            h.state_mut().notices = Default::default();
            // Filled in for the other canvas, and this one is gone to.
            h.state_mut().canvas = full;
            h.run_steps(4);
            assert!(h.state_mut().publish_canvas(None), "{:?}", h.state().notice);
            h.run_steps(4);
            h.state_mut().show_canvas(empty);
            h.run_steps(20);
            check(&h, &format!("{window:?} at {scale} with the panel to publish with"), &mut wrong);
            h.state_mut().publishing = None;
            h.state_mut().notices = Default::default();
            h.run_steps(8);
            check(&h, &format!("{window:?} at {scale} with all of it closed again"), &mut wrong);
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));

    // Someone who is typing keeps the line, whatever is said meanwhile.
    h.set_size(shown(WINDOWS[1] / 2.0));
    h.run_steps(12);
    h.get_by_role_and_label(Role::TextInput, "What are we making?").click();
    h.run_steps(4);
    say_a_lot(h.state_mut());
    h.run_steps(20);
    h.event(egui::Event::Text("a harbour".into()));
    h.run_steps(4);
    assert_eq!(h.state().first_start.prompt, "a harbour");
}

/// A canvas made in the Canvases panel is named there first: the question leaves the keyboard alone.
#[test]
fn a_new_canvas_is_named_before_its_question_is_answered() {
    for window in WINDOWS {
        let mut app = NodeCraftApp::headless().unwrap();
        app.guidance = true;
        let mut h = Harness::builder().with_size(shown(window)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        h.run_steps(8);
        h.state_mut().sheet.open = true;
        h.run_steps(12);
        h.get_by_role_and_label(Role::Button, "New canvas").click();
        h.run_steps(12);
        h.event(egui::Event::Text("Harbour".into()));
        h.run_steps(4);
        h.key_press(egui::Key::Enter);
        h.run_steps(12);
        let app = h.state();
        let canvas = &app.session.document().canvases()[&app.canvas];
        assert!(canvas.title().contains("Harbour") && canvas.nodes().is_empty(), "{window:?}: {}", canvas.title());
        assert_eq!(app.first_start.prompt, "", "{window:?}");
        h.state_mut().sheet.open = false;
        h.run_steps(12);
        assert!(h.query_by_role_and_label(Role::Button, "Put on the canvas").is_some(), "{window:?}");
    }
}

/// How an editor is opened in its own tests, and whether it still is.
type Editor = (&'static str, fn() -> Harness<'static, NodeCraftApp>, fn(&NodeCraftApp) -> bool);

/// An editor that fills the window has all of it: no bar shows or takes a press through it.
#[test]
fn a_full_screen_editor_covers_every_piece() {
    use crate::app::{app_mode_tests, deck_editor_tests, layer_editor_tests, mask_editor_tests, timeline_editor_tests};
    let editors: [Editor; 5] = [
        ("app_mode", app_mode_tests::opened, |app| app.app_mode.is_some()),
        ("mask_editor", mask_editor_tests::opened, |app| app.mask_editor.is_some()),
        ("layer_editor", layer_editor_tests::opened, |app| app.layer_editor.is_some()),
        ("deck_editor", deck_editor_tests::opened, |app| app.deck_editor.is_some()),
        ("timeline_editor", timeline_editor_tests::opened, |app| app.timeline_editor.is_some()),
    ];
    for (name, open, is_open) in editors {
        let mut h = open();
        for size in WINDOWS.into_iter().chain([Vec2::new(320.0, 200.0)]) {
            h.set_size(shown(size));
            h.run_steps(8);
            let what = format!("{name} at {size:?}");
            let app = h.state();
            let pill = crate::navigation::layout(app.beside_dock(), app.navigation.visible, app.theme.tokens()).toolbar;
            let places: Vec<_> = app.shell_frame().pieces().map(|(_, rect)| rect).chain([pill]).collect();
            let (revision, pills) = (app.session.revision(), zoom_pill::ids(app.shell.canvas_id.unwrap()));
            for rect in places {
                let at = rect.center();
                let over = h.ctx.layer_id_at(at).map(|layer| layer.id);
                let bars = ["project", "tags", "rail", "run"].map(|name| egui::Id::new(format!("nodecraft.shell.{name}")));
                assert!(over.is_some_and(|id| !bars.contains(&id) && !pills.contains(&id)), "{what}: {over:?} at {at:?}");
            }
            let app = h.state();
            assert!(is_open(app) && app.session.revision() == revision, "{what}");
            assert!(app.viewport.width() > 0.0);
        }
    }
}

/// Pictures to look at: `NODECRAFT_SHELL_SHOTS=<folder> cargo test … render_the_whole -- --ignored`.
#[test]
#[ignore = "writes pictures for a person to look at"]
fn render_the_whole() {
    let Some(root) = std::env::var_os("NODECRAFT_SHELL_SHOTS").map(std::path::PathBuf::from) else { return };
    let empty = || {
        let mut app = NodeCraftApp::headless().unwrap();
        app.guidance = true;
        let id = app.session.document().canvases()[&app.canvas].nodes().keys().next().copied().unwrap();
        app.session.dispatch("node.remove", &json!({"canvas": app.canvas, "id": id})).unwrap();
        app
    };
    for (theme, dark) in [("Dark", true), ("Light", false)] {
        for (what, app) in [("empty", empty()), ("whole", at_work().into_state())] {
            let mut h = Harness::builder().wgpu().with_size(WINDOWS[0]).with_pixels_per_point(2.0).build_ui_state(
                move |ui, app: &mut NodeCraftApp| {
                    app.look.set_theme(if dark { nodecraft_engine::settings::Theme::Dark } else { nodecraft_engine::settings::Theme::Light });
                    app.show(ui);
                },
                app,
            );
            for (at, size) in [WINDOWS[0], WINDOWS[1], WINDOWS[2], WINDOWS[2] / 1.5, WINDOWS[2] / 2.0].into_iter().enumerate() {
                h.set_size(shown(size));
                h.run_steps(16);
                let name = |open: &str| root.join(format!("{theme}-{:.0}x{:.0}-{what}-{open}.png", size.x, size.y));
                h.render().unwrap().save(name("rest")).unwrap();
                if what == "empty" {
                    continue;
                }
                for (n, (_, set)) in OPEN.iter().enumerate().skip(1) {
                    set(&mut h);
                    h.run_steps(24);
                    h.render().unwrap().save(name(&n.to_string())).unwrap();
                    close_all(&mut h);
                }
                if at == 0 || at == 4 {
                    say_a_lot(h.state_mut());
                }
            }
        }
    }
}
