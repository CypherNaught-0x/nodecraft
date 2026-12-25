//! Pictures of the interface with its real theme, for a person to look at beside the design:
//! `NODECRAFT_SHOTS=/abs/folder cargo xtask … nextest run --run-ignored only -E 'test(pictures_)'`.
//! The other tests check what is in them; these only make sure that what a picture is named after is there.
use super::super::tests::bulk71_app;
use super::super::topbar_tests::reveal;
use super::super::ui_scale::tests as ui_scale_tests;
use super::*;
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};

pub(in crate::app) type Shell = Harness<'static, NodeCraftApp>;

pub(in crate::app) fn shell(app: NodeCraftApp, size: Vec2, kind: ThemeKind) -> Shell {
    let mut app = app;
    app.theme = kind;
    let mut h = Harness::builder()
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(120)
        .with_size(size)
        .with_pixels_per_point(2.0)
        .wgpu()
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run_steps(8);
    h
}

fn save(h: &mut Shell, name: &str) {
    let Some(dir) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    h.render().unwrap().save(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
}

/// Saves what the window shows in both themes, as `{name}-dark.png` and `{name}-light.png` in `folder`.
pub(in crate::app) fn save_both(h: &mut Shell, folder: &std::path::Path, name: &str) {
    std::fs::create_dir_all(folder).unwrap();
    let before = h.state().theme;
    for (kind, theme) in [(ThemeKind::Dark, "dark"), (ThemeKind::Light, "light")] {
        h.state_mut().theme = kind;
        for _ in 0..8 {
            h.step();
            // What is decoded on another thread arrives meanwhile.
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.render().unwrap().save(folder.join(format!("{name}-{theme}.png"))).unwrap();
    }
    h.state_mut().theme = before;
}

fn press(h: &mut Shell, label: &str) {
    reveal(h, label);
    h.get_all_by_label(label).next().unwrap().click();
    h.run_steps(8);
}

fn secondary(h: &mut Shell, pos: Pos2) {
    h.hover_at(pos);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }
    h.run_steps(20);
}

/// Draws `scene` in both themes. It has to show a thing of the kind and with (a part of) the name in
/// `shows`.
fn for_both(name: &str, size: Vec2, app: impl Fn() -> NodeCraftApp, shows: (Role, &str), scene: impl Fn(&mut Shell)) {
    for (kind, theme) in [(ThemeKind::Dark, "dark"), (ThemeKind::Light, "light")] {
        let mut h = shell(app(), size, kind);
        scene(&mut h);
        let (role, words) = shows;
        let there = h.query_all_by(|node| node.role() == role && node.label().unwrap_or_default().contains(words));
        assert!(there.count() > 0, "{name} doesn't show {shows:?}");
        // A menu or a panel that opened last fades in for some frames.
        h.run_steps(12);
        save(&mut h, &format!("{name}-{theme}"));
    }
}

/// [`for_both`] at the sizes a panel is judged at: beside the canvas, whole, and in the smallest window.
pub(in crate::app) fn at_every_size(name: &str, app: impl Fn() -> NodeCraftApp, shows: (Role, &str), scene: impl Fn(&mut Shell)) {
    for (size, at) in [(WINDOW, ""), (Vec2::new(1000.0, 1200.0), "-all"), (SMALL, "-small")] {
        for_both(&format!("{name}{at}"), size, &app, shows, &scene);
    }
}

const WINDOW: Vec2 = Vec2::new(1000.0, 700.0);
const SMALL: Vec2 = Vec2::new(640.0, 400.0);

fn plain() -> NodeCraftApp {
    NodeCraftApp::headless().unwrap()
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_panels() {
    for (size, at) in [(WINDOW, ""), (SMALL, "small-")] {
        for panel in ["API keys", "Budgets", "Techniques", "Canvases", "Comments", "File"] {
            let shows = match panel {
                "Comments" => (Role::Button, "Close comments"),
                "File" => (Role::Button, "Save as…"),
                _ => (Role::Window, panel),
            };
            let name = format!("{at}{}", panel.to_lowercase().replace(' ', "-"));
            for_both(&name, size, plain, shows, |h| press(h, panel));
        }
    }
    for_both("shortcuts", WINDOW, plain, (Role::Window, "Keyboard shortcuts"), |h| {
        h.state_mut().shortcuts_open = true;
        h.run_steps(8);
    });
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_canvas() {
    for_both("canvas", Vec2::new(1400.0, 900.0), plain, (Role::Button, "Fit all"), |_| {});
    for_both("shared-parameters", Vec2::new(1200.0, 800.0), bulk71_app, (Role::Window, "Shared parameters"), |_| {});
    for_both("card-menu", WINDOW, plain, (Role::Button, "Comment on this card"), |h| {
        let app = h.state();
        let node = app.session.document().canvases().get(&app.canvas).unwrap().nodes().values().next().unwrap().id;
        let at = app.view.rect_to_screen(app.viewport.min, app.navigation.geometry.rects[&node]).min + Vec2::splat(8.0);
        secondary(h, at);
    });
    for_both("palette", WINDOW, plain, (Role::TextInput, ""), |h| {
        let viewport = h.state().viewport;
        h.state_mut().open_palette_in_middle(viewport);
        h.run_steps(20);
    });
    for (name, query) in [("palette-ranked", "undo"), ("palette-actions", "image"), ("palette-none", "no such thing")] {
        for_both(name, WINDOW, plain, (Role::TextInput, ""), |h| {
            let viewport = h.state().viewport;
            h.state_mut().open_palette_in_middle(viewport);
            h.run_steps(8);
            h.event(egui::Event::Text(query.into()));
            h.run_steps(20);
        });
    }
    for_both("turn-into", WINDOW, plain, (Role::Button, "Turn into"), |h| {
        let app = h.state();
        let node = app.session.document().canvases().get(&app.canvas).unwrap().nodes().values().next().unwrap().id;
        let port = nodecraft_types::PortType { modality: nodecraft_types::Modality::Image, many: false };
        let from = Endpoint { node, port: "out".into() };
        let menu = TurnInto::new(app.session.kinds(), from, port, Pos2::ZERO, Pos2::new(520.0, 120.0));
        h.state_mut().turn_into = Some(menu);
        h.run_steps(20);
    });
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_questions_and_the_picker() {
    let open_picker = |h: &mut Shell| {
        let viewport = h.state().viewport;
        let ctx = h.ctx.clone();
        let zoom = h.state().view.zoom;
        let (x, y) = (viewport.width() / zoom / 2.0 - 60.0, viewport.height() / zoom / 2.0 - 60.0);
        h.state_mut().dispatch_navigation(&ctx, "canvas.pan_to", &serde_json::json!({"x": x, "y": y})).unwrap();
        h.run_steps(20);
        h.get_by_label("Change model…").click();
        h.run_steps(20);
    };
    let review = |h: &mut Shell| {
        open_picker(h);
        h.event(egui::Event::Text("openai-images.flare".into()));
        h.run_steps(8);
        h.key_press(egui::Key::Enter);
        h.run_steps(20);
    };
    for_both("model-picker", WINDOW, ui_scale_tests::app, (Role::RadioGroup, ""), open_picker);
    for (name, size) in [("model-picker-tall", Vec2::new(1440.0, 900.0)), ("model-picker-small", SMALL)] {
        for_both(name, size, ui_scale_tests::app, (Role::RadioGroup, ""), |h| {
            let app = h.state();
            let id = *app.painted.keys().next().unwrap();
            let (canvas, revision) = (app.canvas, app.session.revision());
            h.state_mut().open_model_picker(canvas, vec![id], revision).unwrap();
            h.run_steps(20);
        });
    }
    for_both("model-picker-details", WINDOW, ui_scale_tests::app, (Role::RadioGroup, ""), |h| {
        open_picker(h);
        h.event(egui::Event::Text("black forest".into()));
        h.run_steps(8);
        h.get_by_label("Model details").click();
        h.run_steps(20);
    });
    for_both("model-picker-all", WINDOW, ui_scale_tests::app, (Role::RadioGroup, ""), |h| {
        open_picker(h);
        h.event(egui::Event::Text("openai".into()));
        h.run_steps(8);
        h.get_by_label("Show why").click();
        h.run_steps(20);
    });
    for_both("model-picker-none", WINDOW, ui_scale_tests::app, (Role::RadioGroup, ""), |h| {
        open_picker(h);
        h.event(egui::Event::Text("no such model".into()));
        h.run_steps(8);
    });
    for_both("question", WINDOW, ui_scale_tests::app, (Role::Dialog, ""), review);
    for (percent, at) in [(130, "130"), (200, "200")] {
        let size = |h: &mut Shell| {
            h.state_mut().session.dispatch("view.ui_scale.set", &serde_json::json!({"percent": percent})).unwrap();
            h.run_steps(8);
        };
        for_both(&format!("question-{at}"), Vec2::new(1280.0, 720.0), ui_scale_tests::app, (Role::Dialog, ""), |h| {
            size(h);
            review(h);
        });
        for_both(&format!("file-{at}"), Vec2::new(1280.0, 720.0), plain, (Role::Button, "Save as…"), |h| {
            size(h);
            press(h, "File");
        });
    }
    for_both("appearance", WINDOW, plain, (Role::RadioButton, "Dark"), |h| {
        press(h, "File");
        h.get_by_label("Appearance").click();
        h.run_steps(20);
    });
    for_both("search", WINDOW, plain, (Role::TextInput, ""), |h| {
        h.get_all_by_label_contains("Search").next().unwrap().click();
        h.run_steps(8);
    });
    for_both(
        "sheet",
        WINDOW,
        || super::super::sheet_tests::batch::full_sheet(3),
        (Role::CheckBox, ""),
        |h| {
            press(h, "Canvases");
            press(h, "Foxes (sheet)");
            h.run_steps(20);
        },
    );
}

/// Four cards, two of them tagged, one tag used twice and one name shared by two tags.
fn tagged() -> NodeCraftApp {
    with_tags(bulk71_app())
}

fn with_tags(mut app: NodeCraftApp) -> NodeCraftApp {
    let canvas = app.canvas;
    let nodes: Vec<_> = app.session.document().canvases().get(&canvas).unwrap().nodes().keys().copied().collect();
    let tag = |n: u8, title: &str, color: &str| serde_json::json!({"id": nodecraft_types::TagId::from_bytes([n; 16]), "title": title, "color": color});
    for (n, title, color) in [(17, "Hero shots", "blue"), (18, "To review", "yellow"), (19, "To review", "pink"), (20, "Rejected", "red")] {
        app.session.dispatch("tag.put", &serde_json::json!({"canvas": canvas, "tag": tag(n, title, color)})).unwrap();
    }
    for (node, n) in nodes.iter().zip([17u8, 18]) {
        let tag = nodecraft_types::TagId::from_bytes([n; 16]);
        app.session.dispatch("node.tag_set", &serde_json::json!({"canvas": canvas, "nodes": [node], "tag": tag})).unwrap();
    }
    app
}

fn card_menu(h: &mut Shell) {
    let app = h.state();
    let node = app.session.document().canvases().get(&app.canvas).unwrap().nodes().values().next().unwrap().id;
    let at = app.view.rect_to_screen(app.viewport.min, app.navigation.geometry.rects[&node]).min + Vec2::splat(8.0);
    secondary(h, at);
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_card_menu_and_the_tags() {
    let open = |row: &'static str| {
        move |h: &mut Shell| {
            card_menu(h);
            h.get_by_label(row).click();
            h.run_steps(20);
        }
    };
    for_both("card-menu-model", Vec2::new(1200.0, 900.0), tagged, (Role::Button, "Comment on this card"), card_menu);
    for_both("card-menu-tags", Vec2::new(1200.0, 900.0), tagged, (Role::Button, "Hero shots"), open("Tag selected cards"));
    for_both("card-menu-tools", Vec2::new(1200.0, 900.0), ui_scale_tests::app, (Role::Button, "Inpaint…"), open("Image tools"));
    for_both("card-menu-small", SMALL, || with_tags(plain()), (Role::Button, "Hero shots"), open("Tag selected cards"));
    let filter = |h: &mut Shell| {
        let ctx = h.ctx.clone();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &serde_json::json!({})).unwrap();
        h.run_steps(8);
    };
    for_both(
        "tags",
        WINDOW,
        || with_tags(plain()),
        (Role::CheckBox, "Hero shots"),
        |h| {
            filter(h);
            h.get_by_label(&format!("{}\nHero shots", nodecraft_types::TagId::from_bytes([17; 16]))).click();
            h.run_steps(20);
        },
    );
    for_both("tags-none", WINDOW, plain, (Role::Button, "Close tags"), filter);
    for (name, query, shows) in [("tags-find", "hero", (Role::CheckBox, "Hero shots")), ("tags-find-none", "zebra", (Role::TextInput, "Find a tag"))] {
        for_both(
            name,
            WINDOW,
            || with_tags(plain()),
            shows,
            |h| {
                filter(h);
                h.get_by_role_and_label(Role::CheckBox, "Untagged").click();
                h.run_steps(8);
                h.get_by_role_and_label(Role::Button, "Next match").click();
                h.run_steps(8);
                h.get_by_role_and_label(Role::TextInput, "Find a tag").focus();
                h.run_steps(2);
                h.event(egui::Event::Text(query.into()));
                h.run_steps(20);
            },
        );
    }
    for_both("tags-small", SMALL, || with_tags(plain()), (Role::CheckBox, "Hero shots"), filter);
}

/// Three discussions, one with an answer and one resolved.
fn discussed() -> NodeCraftApp {
    let mut app = plain();
    let canvas = app.canvas;
    let node = *app.session.document().canvases().get(&canvas).unwrap().nodes().keys().next().unwrap();
    let id = |n: u8| nodecraft_types::CommentId::from_bytes([n; 16]);
    let texts = [
        "The mist is lovely here. Can the second version keep it, with a little more light on the path?",
        "Which of these goes on the poster?",
        "Colours are settled: teal and warm grey.",
    ];
    for (n, text) in (1u8..).zip(texts) {
        let mut comment = serde_json::json!({"canvas": canvas, "id": id(n), "text": text, "pos": {"x": 40.0 * f32::from(n), "y": 260}});
        if n == 1 {
            comment["node"] = serde_json::json!(node);
        }
        app.session.dispatch("comment.create", &comment).unwrap();
    }
    let reply = serde_json::json!({"canvas": canvas, "id": id(1), "reply": id(9), "text": "Yes. I'll ask for morning light and keep the seed."});
    app.session.dispatch("comment.reply", &reply).unwrap();
    app.session.dispatch("comment.resolve", &serde_json::json!({"canvas": canvas, "id": id(3), "resolved": true})).unwrap();
    app
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_comments() {
    let open = |h: &mut Shell| {
        h.state_mut().comments.open = true;
        h.state_mut().comments.active = Some(nodecraft_types::CommentId::from_bytes([1; 16]));
        h.run_steps(20);
    };
    for (size, name) in [(Vec2::new(1200.0, 900.0), "comments-open"), (SMALL, "comments-open-small")] {
        for_both(name, size, discussed, (Role::Button, "Edit reply 1"), open);
    }
    for_both("comments-reply", Vec2::new(1200.0, 900.0), discussed, (Role::Button, "Save message"), |h| {
        open(h);
        h.get_by_label("Reply").click();
        h.run_steps(8);
        h.event(egui::Event::Text("Morning light it is.".into()));
        h.run_steps(20);
    });
    for_both("comments", WINDOW, plain, (Role::Button, "Close comments"), |h| press(h, "Comments"));
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_notices() {
    use super::super::notices::NoticeKind;
    let some = |h: &mut Shell| {
        h.state_mut().notify(NoticeKind::Success, "Exported 2 files.");
        h.state_mut()
            .notify(NoticeKind::Error, "The provider was busy: 503. Nothing was charged. Wait a minute, then run the card again, or choose another model.");
        let app = h.state_mut();
        app.notice = app.notices.with_action(NoticeKind::Warning, "This server's nodes haven't been read yet.", "Read nodes", "comfy.nodes.refresh");
        h.run_steps(8);
    };
    for_both("notices", WINDOW, plain, (Role::Button, "Dismiss notice"), some);
    for_both("notices-small", Vec2::new(320.0, 400.0), plain, (Role::Button, "Dismiss notice"), some);
    // Beside an open panel, and below one where that is too narrow.
    for (name, size) in [("notices-beside", Vec2::new(800.0, 520.0)), ("notices-below", SMALL)] {
        for_both(name, size, plain, (Role::Window, "Budgets"), |h| {
            press(h, "Budgets");
            some(h);
            h.run_steps(20);
        });
    }
    for_both("notice-one", WINDOW, plain, (Role::Button, "Dismiss notice"), |h| {
        h.state_mut().notify(NoticeKind::Success, "Exported 2 files.");
        h.run_steps(8);
    });
}

/// The first card of [`plain`] with a few results.
fn with_results() -> NodeCraftApp {
    let mut app = plain();
    let canvas = app.canvas;
    let node = *app.session.document().canvases().get(&canvas).unwrap().nodes().keys().next().unwrap();
    for n in 1u8..=5 {
        let id = nodecraft_types::GenerationId::from_bytes([n; 16]);
        let text = format!("Take {n}: a quiet forest at dawn, soft light through the trees.");
        let results = serde_json::json!([{"node": node, "generation": {"id": id, "outputs": [{"type": "text", "value": text}]}}]);
        app.session.dispatch("run.record", &serde_json::json!({"canvas": canvas, "results": results})).unwrap();
    }
    app.session
        .dispatch("history.select", &serde_json::json!({"canvas": canvas, "id": node, "generation": nodecraft_types::GenerationId::from_bytes([3; 16])}))
        .unwrap();
    app
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_results() {
    for_both("results", WINDOW, with_results, (Role::Button, "Previous result"), |h| h.run_steps(8));
    for_both("results-menu", WINDOW, with_results, (Role::Button, "Delete result"), |h| {
        press(h, "Results: 3 of 5");
        let at = h.get_by_label("Result 2 of 5").rect().center();
        secondary(h, at);
    });
}

/// Two generation cards that differ, chosen together.
fn two_makers() -> NodeCraftApp {
    let mut app = NodeCraftApp::headless().unwrap();
    let canvas = app.canvas;
    let ids = [-460.0, -80.0].map(|x| {
        let id = nodecraft_types::NodeId::from_bytes([if x < -100.0 { 71 } else { 72 }; 16]);
        let model = nodecraft_types::Value::Text("openai-images.flare".into());
        let mut node =
            app.session.kinds().get("generation.image").unwrap().instantiate_instance(id, Default::default(), &[("model".into(), model)].into()).unwrap();
        node.pos = nodecraft_graph::Position { x, y: -120.0 };
        app.session.dispatch("node.add", &serde_json::json!({"canvas": canvas, "node": node})).unwrap();
        id
    });
    let quality = serde_json::json!({"canvas": canvas, "id": ids[0], "name": "quality", "value": {"type": "text", "value": "high"}});
    app.session.dispatch("node.param_set", &quality).unwrap();
    app.selection.replace(ids.into_iter().collect());
    app
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_selection() {
    let size = Vec2::new(1200.0, 850.0);
    for_both("bulk", size, two_makers, (Role::Window, "Shared parameters"), |h| h.run_steps(8));
    let differ = || {
        let mut app = two_makers();
        let (canvas, ids) = (app.canvas, app.selection.nodes().clone());
        for (n, id) in ids.iter().enumerate() {
            for (name, value) in [
                ("prompt", serde_json::json!({"type": "text", "value": format!("Dunes, take {n}")})),
                ("n", serde_json::json!(nodecraft_types::Value::Unsigned(nodecraft_types::Unsigned(n as u64 + 1)))),
            ] {
                app.session.dispatch("node.param_set", &serde_json::json!({"canvas": canvas, "id": id, "name": name, "value": value})).unwrap();
            }
        }
        app
    };
    for_both("bulk-differ", size, differ, (Role::Window, "Shared parameters"), |h| h.run_steps(8));
    for_both("bulk-small", SMALL, two_makers, (Role::Window, "Shared parameters"), |h| h.run_steps(8));
    for_both("format-selection", size, two_makers, (Role::Button, "Dependency order"), |h| press(h, "Format selection"));
    let one = || {
        let mut app = two_makers();
        let first = *app.selection.nodes().first().unwrap();
        app.selection.only(first);
        app
    };
    for_both("generation-toolbar", size, one, (Role::Button, "Improve prompt"), |h| h.run_steps(8));
}

#[path = "setup_look_tests.rs"]
mod setup;

#[path = "library_look_tests.rs"]
mod library;
