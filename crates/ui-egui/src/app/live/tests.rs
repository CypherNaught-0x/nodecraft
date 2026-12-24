use super::*;
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_types::Value;
use serde_json::json;
use std::sync::Arc;

const REPLACE: NodeId = NodeId::from_bytes([77; 16]);

fn app() -> NodeCraftApp {
    let mut app = NodeCraftApp::headless().unwrap();
    let canvas = app.canvas;
    let source = *app.session.document().canvases().get(&canvas).unwrap().nodes().keys().next().unwrap();
    app.session.dispatch("node.create", &json!({"canvas": canvas, "id": REPLACE, "kind": "text.replace", "pos": {"x": 420, "y": 0}})).unwrap();
    for (name, value) in [("find", "forest"), ("replacement", "sea")] {
        app.session.dispatch("node.param_set", &json!({"canvas": canvas, "id": REPLACE, "name": name, "value": Value::Text(value.into())})).unwrap();
    }
    let edge = nodecraft_types::EdgeId::from_bytes([78; 16]);
    app.session
        .dispatch(
            "edge.connect",
            &json!({"canvas": canvas, "edge": {"id": edge, "from": {"node": source, "port": "out"}, "to": {"node": REPLACE, "port": "text"}, "order": 0}}),
        )
        .unwrap();
    app
}

fn output(app: &NodeCraftApp) -> Option<String> {
    let node = app.session.document().canvases().get(&app.canvas)?.nodes().get(&REPLACE)?;
    match node.history.iter().find(|g| Some(g.id) == node.active)?.outputs.first()? {
        Value::Text(text) => Some(text.clone()),
        _ => None,
    }
}

/// Runs frames until `done` and no round is running, for at most [`PATIENCE`] (the work is on
/// another thread).
fn settle(h: &mut Harness<'static, NodeCraftApp>, done: impl Fn(&NodeCraftApp) -> bool) {
    assert!(until(h, |app| done(app) && app.live.running.is_none()), "live recompute didn't settle");
}

/// How long a test waits for live work. Blurs run unoptimised in test builds, and a busy CI runner
/// has taken half a minute for one full-size render.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(120);

/// Runs frames until `done`, for at most [`PATIENCE`]; whether it got there.
fn until(h: &mut Harness<'static, NodeCraftApp>, done: impl Fn(&NodeCraftApp) -> bool) -> bool {
    let deadline = std::time::Instant::now() + PATIENCE;
    while std::time::Instant::now() < deadline {
        h.step();
        if done(h.state()) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    false
}

#[test]
fn an_edit_recomputes_its_action_and_one_undo_takes_both_back() {
    let mut h = Harness::builder().with_size(egui::Vec2::new(1200.0, 800.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app());
    settle(&mut h, |app| output(app).is_some());
    let first = output(h.state()).unwrap();
    assert!(first.contains("sea") && !first.contains("forest"), "{first}");
    assert!(h.state().session.can_undo());
    // Change what to replace with: the result follows, without an extra undo step.
    let canvas = h.state().canvas;
    h.state_mut()
        .session
        .dispatch("node.param_set", &json!({"canvas": canvas, "id": REPLACE, "name": "replacement", "value": Value::Text("lake".into())}))
        .unwrap();
    settle(&mut h, |app| output(app).is_some_and(|o| o.contains("lake")));
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.step();
    assert_eq!(output(h.state()).as_deref(), Some(first.as_str()), "the old result is back with the old value");
    // And it stays put: nothing is stale.
    for _ in 0..20 {
        h.step();
    }
    assert_eq!(output(h.state()).as_deref(), Some(first.as_str()));
}

#[test]
fn a_failing_action_is_reported_once_and_not_retried_until_an_edit() {
    let mut app = app();
    let canvas = app.canvas;
    // A split with an empty separator fails.
    let split = NodeId::from_bytes([79; 16]);
    app.session.dispatch("node.create", &json!({"canvas": canvas, "id": split, "kind": "text.split", "pos": {"x": 420, "y": 300}})).unwrap();
    app.session.dispatch("node.param_set", &json!({"canvas": canvas, "id": split, "name": "separator", "value": Value::Text(String::new())})).unwrap();
    let edge = nodecraft_types::EdgeId::from_bytes([80; 16]);
    let source = *app.session.document().canvases().get(&canvas).unwrap().nodes().keys().next().unwrap();
    app.session
        .dispatch(
            "edge.connect",
            &json!({"canvas": canvas, "edge": {"id": edge, "from": {"node": source, "port": "out"}, "to": {"node": split, "port": "text"}, "order": 0}}),
        )
        .unwrap();
    let mut h = Harness::builder().with_size(egui::Vec2::new(1200.0, 800.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    settle(&mut h, |app| app.live.failed.contains_key(&split));
    let said = h.state().notice.clone().unwrap();
    assert!(said.contains("separator"));
    assert!(said.starts_with(char::is_uppercase), "it is a sentence: {said}");
    let revision = h.state().session.revision();
    for _ in 0..20 {
        h.step();
    }
    assert!(h.state().live.running.is_none(), "not retried at the same revision");
    assert_eq!(h.state().session.revision(), revision);
}

/// The seam is `Live::pending_looks`, a count on the app of the frames that asked the engine what
/// live work is pending (#556). The `Settled` skip changes no document, no notice, no result and
/// no message, so without a count the only assertion left would be one about wall-clock time,
/// which measures this machine rather than the code.
#[test]
fn a_move_skips_the_live_look_and_a_parameter_edit_still_asks() {
    let mut h = Harness::builder().with_size(egui::Vec2::new(1200.0, 800.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app());
    settle(&mut h, |app| output(app).is_some());
    let canvas = h.state().canvas;
    let source = *h.state().session.document().canvases().get(&canvas).unwrap().nodes().keys().next().unwrap();
    // The look that follows the result finds nothing to do: that is what a move is skipped by.
    for _ in 0..20 {
        h.step();
    }
    assert!(h.state().live.settled.is_some(), "the canvas has settled");
    let looks = h.state().live.pending_looks;

    // A move on a settled canvas changes where a card is, which nothing a run reads.
    let revision = h.state().session.revision();
    h.state_mut().session.dispatch("node.move", &json!({"canvas": canvas, "id": source, "pos": {"x": 40.0, "y": 80.0}})).unwrap();
    h.step();
    assert!(h.state().session.revision() > revision, "the move did happen");
    assert_eq!(h.state().live.pending_looks, looks, "and still the app never asked what is pending");
    assert!(h.state().live.running.is_none(), "so no worker started");

    // A parameter edit on that same non-action node changes what the action reads: it asks, and
    // the result follows.
    h.state_mut()
        .session
        .dispatch("node.param_set", &json!({"canvas": canvas, "id": source, "name": "text", "value": Value::Text("a quiet harbour at dusk".into())}))
        .unwrap();
    h.step();
    assert!(h.state().live.pending_looks > looks, "a parameter edit takes the full look");
    settle(&mut h, |app| output(app).is_some_and(|out| out.contains("harbour") && !out.contains("forest")));
    assert!(output(h.state()).is_some_and(|out| out.contains("harbour")), "the action recomputed from the new text");
}

#[test]
#[ignore = "manual public-safe PR evidence"]
fn render_live_review_evidence() {
    let folder = std::path::PathBuf::from(std::env::var_os("NODECRAFT_REVIEW_EVIDENCE").unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    let mut app = NodeCraftApp::headless().unwrap();
    let canvas = app.canvas;
    // A public-safe gradient with stripes, so the blur shows.
    let (w, h_) = (240u32, 160u32);
    let pixels: Vec<u8> = (0..w * h_)
        .flat_map(|i| {
            let (x, y) = (i % w, i / w);
            let stripe = if (x / 12) % 2 == 0 { 255 } else { 40 };
            [stripe, (y * 255 / h_) as u8, 200, 255]
        })
        .collect();
    let png = nodecraft_media::encode_png(w, h_, &pixels, &nodecraft_media::Limits::default()).unwrap();
    let hash = app.session.import_asset(&png).unwrap();
    let asset = nodecraft_types::AssetRef {
        hash,
        mime: "image/png".parse().unwrap(),
        meta: nodecraft_types::MediaMeta { width: Some(w), height: Some(h_), ..Default::default() },
    };
    let (image, blur) = (NodeId::from_bytes([60; 16]), NodeId::from_bytes([61; 16]));
    app.session.dispatch("node.create", &json!({"canvas": canvas, "id": image, "kind": "source.image", "pos": {"x": 0, "y": 300}})).unwrap();
    app.session.dispatch("node.param_set", &json!({"canvas": canvas, "id": image, "name": "asset", "value": Value::Media(asset)})).unwrap();
    app.session.dispatch("node.create", &json!({"canvas": canvas, "id": blur, "kind": "image.blur", "pos": {"x": 420, "y": 300}})).unwrap();
    app.session
        .dispatch("node.param_set", &json!({"canvas": canvas, "id": blur, "name": "sigma", "value": Value::Number(nodecraft_types::Number::new(6.0).unwrap())}))
        .unwrap();
    let edge = nodecraft_types::EdgeId::from_bytes([62; 16]);
    app.session
        .dispatch(
            "edge.connect",
            &json!({"canvas": canvas, "edge": {"id": edge, "from": {"node": image, "port": "out"}, "to": {"node": blur, "port": "image"}, "order": 0}}),
        )
        .unwrap();
    let mut h = Harness::builder().wgpu().with_size(egui::Vec2::new(1400.0, 900.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    crate::theme::apply(&h.ctx, crate::theme::ThemeKind::Dark);
    settle(&mut h, |app| app.session.document().canvases().get(&app.canvas).unwrap().nodes().get(&blur).unwrap().active.is_some());
    let ctx = h.ctx.clone();
    h.state_mut().dispatch_navigation(&ctx, "canvas.fit_all", &json!({})).unwrap();
    for _ in 0..30 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    h.run();
    h.render().unwrap().save(folder.join("live.png")).unwrap();
}

#[test]
fn closing_waits_for_a_recompute_still_running() {
    // #594: a worker left running at exit can be inside a GPU driver as it is torn down.
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = Arc::clone(&done);
    let worker = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let mut live = Live::default();
    live.worker = Some(worker);
    drop(live);
    assert!(done.load(std::sync::atomic::Ordering::SeqCst), "the app closed before its worker finished");
}

#[test]
fn closing_gives_up_on_a_worker_still_blocked_and_observes_a_worker_panic() {
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        release_rx.recv().unwrap();
        done_tx.send(()).unwrap();
    });
    let outcome = wait_for_worker(worker, Instant::now() + Duration::from_millis(20));
    release_tx.send(()).unwrap();
    done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(outcome, WorkerExit::TimedOut, "close must return before a blocked worker is released");
    let worker = std::thread::spawn(|| panic!("authored close worker panic"));
    assert_eq!(wait_for_worker(worker, Instant::now() + Duration::from_secs(2)), WorkerExit::Panicked);
}

#[test]
fn dropping_one_harness_cancels_only_its_live_round() {
    let own = live_actions::LiveCancel::default();
    let other = live_actions::LiveCancel::default();
    let mut live = Live::default();
    live.cancel = Some(own.clone());
    drop(live);
    assert!(own.is_cancelled());
    assert!(!other.is_cancelled(), "a Harness drop must not shut down another app's capture");
}

const SOURCE: NodeId = NodeId::from_bytes([80; 16]);
const BLUR: NodeId = NodeId::from_bytes([81; 16]);

/// An image wider than a preview's edge feeding a Blur, with the blur's first result recorded.
fn blurring() -> Harness<'static, NodeCraftApp> {
    blurring_in(Harness::builder())
}

fn blurring_in(builder: egui_kittest::HarnessBuilder<NodeCraftApp>) -> Harness<'static, NodeCraftApp> {
    let mut app = NodeCraftApp::headless().unwrap();
    let canvas = app.canvas;
    let pixels: Vec<u8> = (0..800u32 * 160).flat_map(|i| [(i % 251) as u8, 80, 160, 255]).collect();
    let png = nodecraft_media::encode_png(800, 160, &pixels, &nodecraft_media::Limits::default()).unwrap();
    let hash = app.session.import_asset(&png).unwrap();
    let asset = nodecraft_types::AssetRef { hash, mime: "image/png".parse().unwrap(), meta: Default::default() };
    for (id, kind, x) in [(SOURCE, "source.image", -900), (BLUR, "image.blur", -450)] {
        app.session.dispatch("node.create", &json!({"canvas": canvas, "id": id, "kind": kind, "pos": {"x": x, "y": -200}})).unwrap();
    }
    app.session.dispatch("node.param_set", &json!({"canvas": canvas, "id": SOURCE, "name": "asset", "value": Value::Media(asset)})).unwrap();
    let edge = nodecraft_types::EdgeId::from_bytes([82; 16]);
    app.session
        .dispatch(
            "edge.connect",
            &json!({"canvas": canvas, "edge": {"id": edge, "from": {"node": SOURCE, "port": "out"}, "to": {"node": BLUR, "port": "image"}, "order": 0}}),
        )
        .unwrap();
    let mut h = builder.with_size(egui::Vec2::new(1400.0, 900.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    let ctx = h.ctx.clone();
    h.state_mut().dispatch_navigation(&ctx, "canvas.fit_all", &json!({})).unwrap();
    settle(&mut h, |app| blurred(app).is_some());
    h
}

fn blurred(app: &NodeCraftApp) -> Option<nodecraft_types::Blake3> {
    let node = app.session.document().canvases().get(&app.canvas)?.nodes().get(&BLUR)?;
    match node.history.iter().find(|g| Some(g.id) == node.active)?.outputs.first()? {
        Value::Media(asset) => Some(asset.hash),
        _ => None,
    }
}

/// The image the preview shows for the blur, and its width.
fn previewed(app: &NodeCraftApp) -> Option<(nodecraft_types::Blake3, Option<u32>)> {
    match app.live.preview(&app.session, app.canvas, BLUR)?.0.outputs.first()? {
        Value::Media(asset) => Some((asset.hash, asset.meta.width)),
        _ => None,
    }
}

#[test]
fn dragging_a_slider_previews_small_and_releasing_records_the_full_render() {
    let mut h = blurring();
    let (first, revision) = (blurred(h.state()).unwrap(), h.state().session.revision());
    let rect = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Strength").rect();
    let from = rect.center();
    h.drag_at(from);
    h.step();
    h.hover_at(from + egui::Vec2::new(8.0, 0.0));
    // Frames run while the drag holds, until the preview lands.
    until(&mut h, |app| previewed(app).is_some() && app.live.running.is_none());
    let (shown, width) = previewed(h.state()).expect("the dragged blur shows a preview");
    assert_eq!(width, Some(512), "made from the scaled-down image");
    assert_ne!(shown, first);
    assert!(h.state().session.assets().get(&shown).is_none(), "the preview isn't in the project");
    assert_eq!((blurred(h.state()), h.state().session.revision()), (Some(first), revision), "nothing recorded while it drags");
    // Release: the value is recorded, and the full-size render replaces the preview.
    h.drop_at(from + egui::Vec2::new(8.0, 0.0));
    settle(&mut h, |app| blurred(app).is_some_and(|now| now != first));
    assert!(previewed(h.state()).is_none(), "the preview is gone");
    let node = h.state().session.document().canvases().get(&h.state().canvas).unwrap().nodes().get(&BLUR).unwrap();
    let Some(Value::Media(asset)) = node.history.iter().find(|g| Some(g.id) == node.active).and_then(|g| g.outputs.first()) else { panic!("a result") };
    assert_eq!(asset.meta.width, Some(800), "full size");
    // One undo takes the value and its result back together.
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(blurred(h.state()), Some(first));
}

#[test]
fn an_edit_from_elsewhere_during_a_drag_replaces_its_preview() {
    let mut h = blurring();
    let first = blurred(h.state()).unwrap();
    let rect = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Strength").rect();
    let from = rect.center();
    h.drag_at(from);
    h.step();
    h.hover_at(from + egui::Vec2::new(8.0, 0.0));
    until(&mut h, |app| previewed(app).is_some() && app.live.running.is_none());
    assert!(previewed(h.state()).is_some());
    // An agent sets the strength: its round is recorded, and the drag, still held, previews
    // again from the document as it is now.
    let canvas = h.state().canvas;
    let value = Value::Number(nodecraft_types::Number::new(1.0).unwrap());
    h.state_mut().session.dispatch("node.param_set", &json!({"canvas": canvas, "id": BLUR, "name": "sigma", "value": value})).unwrap();
    let current = |app: &NodeCraftApp| app.live.preview.as_ref().is_some_and(|preview| preview.base == app.session.revision());
    settle(&mut h, |app| blurred(app).is_some_and(|now| now != first) && current(app));
    let revision = h.state().session.revision();
    h.drop_at(from + egui::Vec2::new(8.0, 0.0));
    settle(&mut h, |app| app.session.revision() != revision && previewed(app).is_none());
}

#[test]
fn deck695_card_thumbnail_follows_the_staged_slider_preview_and_full_result() {
    let mut h = blurring();
    let deck = NodeId::from_bytes([95; 16]);
    let canvas = h.state().canvas;
    h.state_mut().session.dispatch("deck.create", &json!({"canvas":canvas,"id":deck,"pos":{"x":0,"y":-200},"nodes":[BLUR]})).unwrap();
    let ctx = h.ctx.clone();
    h.state_mut().dispatch_navigation(&ctx, "canvas.fit_all", &json!({})).unwrap();
    let ready = |app: &NodeCraftApp, hash| app.deck_thumbnails.ready_images.get(&deck).is_some_and(|images| images.contains(&hash));
    settle(&mut h, |app| blurred(app).is_some_and(|hash| ready(app, hash)));
    let first = blurred(h.state()).unwrap();
    let revision = h.state().session.revision();
    let from = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Strength").rect().center();
    h.drag_at(from);
    h.step();
    h.hover_at(from + egui::Vec2::new(8.0, 0.0));
    until(&mut h, |app| previewed(app).is_some_and(|(hash, _)| ready(app, hash)) && app.live.running.is_none());
    let (preview, _) = previewed(h.state()).unwrap();
    assert_ne!(preview, first);
    assert!(!h.state().session.assets().contains(&preview), "thumbnail reads the staged store, not committed assets");
    assert_eq!(h.state().session.revision(), revision, "previewing never edits the deck");
    h.drop_at(from + egui::Vec2::new(8.0, 0.0));
    settle(&mut h, |app| previewed(app).is_none() && blurred(app).is_some_and(|hash| hash != first && ready(app, hash)));
}

/// PR evidence: the card before a drag, while it drags (the preview) and after release.
#[test]
#[ignore = "manual public-safe PR evidence"]
fn drag88_visual() {
    let folder = std::path::PathBuf::from(std::env::var_os("LIVE88_RENDER_DIR").unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    let mut h = blurring_in(Harness::builder().wgpu());
    crate::theme::apply(&h.ctx, crate::theme::ThemeKind::Dark);
    let shoot = |h: &mut Harness<'static, NodeCraftApp>, name: &str| {
        for _ in 0..40 {
            h.step();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        h.render().unwrap().save(folder.join(name)).unwrap();
    };
    shoot(&mut h, "1-before.png");
    let from = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Strength").rect().center();
    h.drag_at(from);
    h.step();
    h.hover_at(from + egui::Vec2::new(20.0, 0.0));
    until(&mut h, |app| previewed(app).is_some() && app.live.running.is_none());
    shoot(&mut h, "2-dragging.png");
    h.drop_at(from + egui::Vec2::new(20.0, 0.0));
    settle(&mut h, |app| previewed(app).is_none());
    shoot(&mut h, "3-released.png");
}

const SHOUT: &str = r#"{"id":"user.shout","inputs":[{"kind":"text","name":"words"}],"label":"Shout","outputs":[{"expr":"upper(words)","kind":"text","name":"out"}],"schema":1,"version":1}"#;

/// A store holding one granted, enabled text action package whose `warm` action shouts its input.
fn shout_store() -> nodecraft_plugin_store::Store<nodecraft_plugin_store::MemoryBackend> {
    shout_store_at("1.0.0", SHOUT)
}

/// The same package at `version`, with `definition` as its `warm` action.
fn shout_store_at(version: &str, definition: &str) -> nodecraft_plugin_store::Store<nodecraft_plugin_store::MemoryBackend> {
    use nodecraft_plugin::json::{self, Json};
    let s = |t: &str| Json::Str(t.to_owned());
    let obj = |f: Vec<(&str, Json)>| Json::Object(f.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    let manifest = json::canonical(&obj(vec![
        ("manifest_version", Json::Int(1)),
        ("package_id", s("io.example.text")),
        ("version", s(version)),
        ("host_protocol", obj(vec![("major", Json::Int(1)), ("min_minor", Json::Int(0)), ("max_minor", Json::Int(0))])),
        ("descriptor_contract", obj(vec![("major", Json::Int(1)), ("minor", Json::Int(0))])),
        ("license", s("MIT")),
        ("runtime", obj(vec![("kind", s("text_actions")), ("schema", Json::Int(1))])),
        ("dependencies", Json::Array(vec![])),
        ("capabilities", obj(vec![("required", Json::Array(vec![])), ("optional", Json::Array(vec![]))])),
        ("registrations", Json::Array(vec![obj(vec![("id", s("warm")), ("kind", s("action")), ("descriptor", s("d/warm.json"))])])),
    ]))
    .unwrap();
    let bytes =
        nodecraft_plugin_store::archive::build(&[("manifest.json", manifest.as_bytes()), ("LICENSE", b"MIT\n"), ("d/warm.json", definition.as_bytes())], None)
            .unwrap();
    let mut store = nodecraft_plugin_store::Store::open(nodecraft_plugin_store::MemoryBackend::default()).unwrap();
    let trust = nodecraft_plugin::signature::TrustStore::default();
    let id = nodecraft_plugin::id::PackageId::parse("io.example.text").unwrap();
    store.import(&bytes, &trust, false).unwrap();
    store.grant(&id, &trust).unwrap();
    store.enable(&id, &trust, &Default::default(), &Default::default()).unwrap();
    store
}

#[test]
fn a_plugin_card_that_ran_before_its_plugin_was_published_runs_once_it_is() {
    use nodecraft_engine::plugin_runtime::PluginSnapshot;
    let store = shout_store();
    let mut app = app();
    let canvas = app.canvas;
    let source = *app.session.document().canvases().get(&canvas).unwrap().nodes().keys().next().unwrap();
    let shout = NodeId::from_bytes([81; 16]);
    app.session.set_plugins(PluginSnapshot::of(&store)).unwrap();
    app.session.dispatch("node.create", &json!({"canvas": canvas, "id": shout, "kind": "plugin.io.example.text.warm", "pos": {"x": 420, "y": 300}})).unwrap();
    let edge = json!({"id": nodecraft_types::EdgeId::from_bytes([82; 16]), "from": {"node": source, "port": "out"}, "to": {"node": shout, "port": "words"}, "order": 0});
    app.session.dispatch("edge.connect", &json!({"canvas": canvas, "edge": edge})).unwrap();
    // As when a project opens before the plugin worker has published anything.
    app.session.set_plugins(PluginSnapshot::default()).unwrap();
    let shouted = |app: &NodeCraftApp| {
        let node = app.session.document().canvases().get(&app.canvas)?.nodes().get(&shout)?;
        node.history.iter().find(|g| Some(g.id) == node.active)?.outputs.first().cloned()
    };
    let mut h = Harness::builder().with_size(egui::Vec2::new(1200.0, 800.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    settle(&mut h, |app| app.live.checked.is_some() && output(app).is_some());
    assert_eq!(shouted(h.state()), None, "nothing ran it");
    // The worker publishes; the window swaps it in, at the same revision.
    let revision = h.state().session.revision();
    h.state_mut().session.set_plugins(PluginSnapshot::of(&store)).unwrap();
    h.state_mut().plugins_changed();
    settle(&mut h, |app| shouted(app).is_some());
    let text = match shouted(h.state()) {
        Some(Value::Text(text)) => text,
        other => panic!("{other:?}"),
    };
    assert!(!text.is_empty() && text == text.to_uppercase(), "{text}");
    assert!(h.state().session.revision() > revision, "recorded");
}

#[test]
fn a_card_whose_plugin_is_missing_says_what_it_needs() {
    use nodecraft_engine::plugin_runtime::PluginSnapshot;
    let store = shout_store();
    let mut app = app();
    let canvas = app.canvas;
    let shout = NodeId::from_bytes([81; 16]);
    app.session.set_plugins(PluginSnapshot::of(&store)).unwrap();
    app.session.dispatch("node.create", &json!({"canvas": canvas, "id": shout, "kind": "plugin.io.example.text.warm", "pos": {"x": 420, "y": 300}})).unwrap();
    // As in a project opened where the plugin isn't installed.
    app.session.set_plugins(PluginSnapshot::default()).unwrap();
    let mut h = Harness::builder().with_size(egui::Vec2::new(1200.0, 800.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    settle(&mut h, |_| true);
    h.get_by_label("Node Shout");
    h.get_by_label_contains("This card needs io.example.text 1.0.0");
}

#[test]
fn update_card_brings_an_older_card_to_its_plugins_version() {
    use nodecraft_engine::plugin_runtime::{PluginLock, PluginSnapshot};
    let phrase = r#"{"id":"user.shout","inputs":[{"kind":"text","name":"phrase"}],"label":"Shout","outputs":[{"expr":"upper(phrase)","kind":"text","name":"out"}],"schema":1,"version":1}"#;
    let mut app = app();
    let canvas = app.canvas;
    let shout = NodeId::from_bytes([82; 16]);
    app.session.set_plugins(PluginSnapshot::of(&shout_store())).unwrap();
    app.session.dispatch("node.create", &json!({"canvas": canvas, "id": shout, "kind": "plugin.io.example.text.warm", "pos": {"x": 420, "y": 300}})).unwrap();
    // The project is opened where version 1.1.0 is installed, which renamed the input.
    app.session.set_plugins(PluginSnapshot::of(&shout_store_at("1.1.0", phrase))).unwrap();
    let mut h = Harness::builder().with_size(egui::Vec2::new(1200.0, 800.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    settle(&mut h, |_| true);
    h.get_by_label_contains("made with another version of its plugin");
    assert!(h.query_by_label_contains("This card needs").is_none(), "its plugin is installed, at another version");
    h.get_by_label("Update card").click();
    // The click starts a live round whose worker repaints when it ends (#791).
    settle(&mut h, |app| app.notice.is_some());
    h.step();
    let node = h.state().session.document().canvases().get(&canvas).unwrap().nodes().get(&shout).unwrap().clone();
    assert_eq!(node.inputs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["phrase"]);
    assert_eq!(PluginLock::of(&node).unwrap().version, "1.1.0");
    assert!(h.state().notice.as_deref().is_some_and(|n| n.starts_with("Updated the card.") && n.contains("words")), "{:?}", h.state().notice);
    assert!(h.query_by_label("Update card").is_none(), "a current card offers no update");
}

#[test]
fn a_superseded_live_round_is_cancelled_before_waiting_for_its_worker() {
    let mut app = app();
    let canvas = app.canvas;
    let ctx = egui::Context::default();
    let job = live_actions::pending(&app.session, canvas, &BTreeMap::new()).unwrap().unwrap();
    let old = job.cancel_handle();
    app.live_spawn(&ctx, job);
    app.session.dispatch("node.param_set", &json!({"canvas": canvas, "id": REPLACE, "name": "replacement", "value": Value::Text("lake".into())})).unwrap();
    app.live_recompute(&ctx);
    assert!(old.is_cancelled(), "superseding an action must signal the old owner before waiting for its worker");
}

#[test]
fn disconnecting_an_action_cancels_its_previous_live_round() {
    let mut app = app();
    let ctx = egui::Context::default();
    let job = live_actions::pending(&app.session, app.canvas, &BTreeMap::new()).unwrap().unwrap();
    let old = job.cancel_handle();
    app.live_spawn(&ctx, job);
    app.session.dispatch("edit.undo", &json!({})).unwrap(); // The last edit connected the action.
    app.live_recompute(&ctx);
    assert!(old.is_cancelled());
    assert!(app.session.document().canvases().get(&app.canvas).unwrap().edges().is_empty());
}

#[test]
fn an_equal_revision_replacement_project_cancels_the_old_owner() {
    let mut app = app();
    let project = app.session.document().clone();
    app.session = nodecraft_engine::Session::new(project.clone()).unwrap();
    let revision = app.session.revision();
    let ctx = egui::Context::default();
    let job = live_actions::pending(&app.session, app.canvas, &BTreeMap::new()).unwrap().unwrap();
    let old = job.cancel_handle();
    app.live_spawn(&ctx, job);
    app.session = nodecraft_engine::Session::new(project.clone()).unwrap();
    assert_eq!(app.session.revision(), revision);
    app.live_recompute(&ctx);
    assert!(old.is_cancelled(), "equal ids and revision do not authorize a previous session's output");
    assert_eq!(app.session.document(), &project);
}

#[test]
fn an_explicit_cancel_discards_an_already_queued_result() {
    let mut app = app();
    let project = app.session.document().clone();
    let ctx = egui::Context::default();
    let job = live_actions::pending(&app.session, app.canvas, &BTreeMap::new()).unwrap().unwrap();
    let old = job.cancel_handle();
    app.live_spawn(&ctx, job);
    app.live.worker.take().unwrap().join().unwrap(); // The outcome is queued; don't poll it yet.
    old.cancel();
    app.live_recompute(&ctx);
    assert_eq!(app.session.document(), &project, "a completed but cancelled owner cannot publish later");
}

const PDF_WORK_SOURCE: NodeId = NodeId::from_bytes([116; 16]);
const PDF_WORK_TEXT: NodeId = NodeId::from_bytes([117; 16]);

fn pdf_work_scene(builder: egui_kittest::HarnessBuilder<NodeCraftApp>, palette: crate::theme::ThemeKind) -> Harness<'static, NodeCraftApp> {
    use nodecraft_graph::{Canvas, Change, Project};
    use nodecraft_types::{AssetRef, CanvasId, EdgeId, ProjectId};
    let canvas = CanvasId::from_bytes([119; 16]);
    let mut project = Project::new(ProjectId::from_bytes([118; 16]), "Public PDF work limit").unwrap();
    Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
    let mut session = nodecraft_engine::Session::new(project).unwrap();
    let content = "q Q ".repeat(512);
    let bytes = nodecraft_media::pdf_fixture::pdf(&vec![content.as_str(); 2_000]);
    let hash = session.import_asset(&bytes).unwrap();
    let asset = Value::Media(AssetRef { hash, mime: "application/pdf".parse().unwrap(), meta: Default::default() });
    session.dispatch("node.create", &json!({"canvas":canvas,"id":PDF_WORK_SOURCE,"kind":nodecraft_nodes::document::SOURCE,"pos":{"x":-380,"y":-180}})).unwrap();
    session.dispatch("node.param_set", &json!({"canvas":canvas,"id":PDF_WORK_SOURCE,"name":"asset","value":asset})).unwrap();
    session.dispatch("node.create", &json!({"canvas":canvas,"id":PDF_WORK_TEXT,"kind":nodecraft_nodes::document::TEXT,"pos":{"x":20,"y":-180}})).unwrap();
    session.dispatch("edge.connect", &json!({"canvas":canvas,"edge":{"id":EdgeId::from_bytes([120;16]),"from":{"node":PDF_WORK_SOURCE,"port":"out"},"to":{"node":PDF_WORK_TEXT,"port":"document"},"order":0}})).unwrap();
    let mut app = NodeCraftApp::from_session(session, canvas).unwrap();
    app.theme = palette;
    // The browser's limit: the desktop's takes minutes of an unoptimized build to use up.
    app.live.work_limit = Some(100_000_000);
    let mut h = builder.with_size(egui::Vec2::new(1400.0, 1000.0)).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    crate::theme::apply(&h.ctx, palette);
    let ctx = h.ctx.clone();
    h.state_mut().dispatch_navigation(&ctx, "canvas.fit_all", &json!({})).unwrap();
    h.state_mut().view.zoom = 1.0;
    settle(&mut h, |app| app.live.errors.values().any(|(_, reason)| reason.contains("work budget")));
    h.run();
    assert!(h.query_all_by_label_contains("Live action work budget reached").next().is_some());
    h
}

fn narrow_pdf_work_range(h: &mut Harness<'static, NodeCraftApp>) {
    let canvas = h.state().canvas;
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Last page (0 = the end)").click();
    h.run();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.event(egui::Event::Text("1".into()));
    h.key_press(egui::Key::Enter);
    settle(h, |app| app.session.document().canvases().get(&canvas).unwrap().nodes().get(&PDF_WORK_TEXT).unwrap().active.is_some());
    h.run();
    let node = h.state().session.document().canvases().get(&canvas).unwrap().nodes().get(&PDF_WORK_TEXT).unwrap();
    assert_eq!(node.params.get("last"), Some(&Value::Unsigned(nodecraft_types::Unsigned(1))), "the real field commits through node.param_set");
    assert!(h.query_all_by_label("(empty)").next().is_some(), "the smaller range now shows its successful empty text result");
}

#[test]
fn a_work_limit_is_visible_and_editing_the_page_range_recovers() {
    let mut h = pdf_work_scene(Harness::builder(), crate::theme::ThemeKind::Dark);
    narrow_pdf_work_range(&mut h);
}

#[test]
#[ignore = "manual native GPU evidence; requires NODECRAFT_LIVE596_RENDER_ROOT"]
fn render_live_work_limit_and_recovery() {
    let root = std::path::PathBuf::from(std::env::var_os("NODECRAFT_LIVE596_RENDER_ROOT").unwrap());
    std::fs::create_dir_all(&root).unwrap();
    for palette in [crate::theme::ThemeKind::Dark, crate::theme::ThemeKind::Light] {
        let mut h = pdf_work_scene(Harness::builder().wgpu(), palette);
        h.hover_at(egui::pos2(40.0, 140.0));
        h.run();
        h.render().unwrap().save(root.join(format!("{palette:?}-limited.png"))).unwrap();
        narrow_pdf_work_range(&mut h);
        h.hover_at(egui::pos2(40.0, 140.0));
        h.run();
        h.render().unwrap().save(root.join(format!("{palette:?}-recovered.png"))).unwrap();
    }
}

/// Holds each background job until the test runs it, as a slow disk would.
#[derive(Default)]
struct Gate367(std::sync::Mutex<Vec<nodecraft_engine::save_runner::SaveJob>>);
impl nodecraft_engine::save_runner::SaveRunner for Gate367 {
    fn spawn(&self, job: nodecraft_engine::save_runner::SaveJob) -> Result<(), nodecraft_engine::save_runner::SaveJob> {
        self.0.lock().unwrap().push(job);
        Ok(())
    }
}

/// A live round that finishes while a background save writes (#367) waits for the save instead
/// of recording on the UI thread, which would wait for the disk there: frames go on, and the
/// result lands once the save has settled.
#[test]
fn a_live_result_waits_for_a_background_save_and_frames_go_on() {
    let dir = tempfile::tempdir().unwrap();
    let setup = crate::app::storage::StorageSetup { recovery: dir.path().join("session.journal"), locks: None, open: None };
    let (session, canvas, _, _) = NodeCraftApp::storage_session(setup).unwrap();
    let mut app = NodeCraftApp::from_session(session, canvas).unwrap();
    let source = NodeId::from_bytes([3; 16]);
    app.session.dispatch("node.create", &json!({"canvas": canvas, "id": source, "kind": "source.text", "pos": {"x": 0, "y": 0}})).unwrap();
    let words = Value::Text("A quiet forest at dawn, soft light through the trees.".into());
    app.session.dispatch("node.param_set", &json!({"canvas": canvas, "id": source, "name": "text", "value": words})).unwrap();
    app.session.dispatch("node.create", &json!({"canvas": canvas, "id": REPLACE, "kind": "text.replace", "pos": {"x": 420, "y": 0}})).unwrap();
    for (name, value) in [("find", "forest"), ("replacement", "sea")] {
        app.session.dispatch("node.param_set", &json!({"canvas": canvas, "id": REPLACE, "name": name, "value": Value::Text(value.into())})).unwrap();
    }
    let gate = Arc::new(Gate367::default());
    app.session.set_save_runner(gate.clone());
    let mut h = Harness::builder().with_size(egui::Vec2::new(1200.0, 800.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.step();
    // The edit that makes the card stale starts a round; the save starts while it runs.
    let edge = nodecraft_types::EdgeId::from_bytes([78; 16]);
    let connect = json!({"canvas": canvas, "edge": {"id": edge, "from": {"node": source, "port": "out"}, "to": {"node": REPLACE, "port": "text"}, "order": 0}});
    h.state_mut().session.dispatch("edge.connect", &connect).unwrap();
    assert!(until(&mut h, |app| app.live.running.is_some()), "a round started");
    let file = dir.path().join("live.ncraft");
    assert_eq!(h.state_mut().session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap(), "background": true})).unwrap()["saving"], true);
    // With the save's job held, a frame that recorded would wait forever.
    let started = std::time::Instant::now();
    while started.elapsed() < std::time::Duration::from_millis(500) {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(output(h.state()).is_none(), "nothing is recorded into the state being saved");
    std::mem::take(&mut *gate.0.lock().unwrap()).into_iter().for_each(nodecraft_engine::save_runner::SaveJob::run);
    settle(&mut h, |app| output(app).is_some());
    assert!(output(h.state()).unwrap().contains("sea"));
    assert!(h.state().session.file_status().location.is_some(), "the save published");
}

/// Taken in the frame, as the browser does (#1072), a round with no time to spare runs one job a
/// frame: frames come back between its jobs, and it records what a worker would.
#[test]
fn a_round_taken_in_the_frame_lets_frames_through_and_records_its_result() {
    let mut app = app();
    app.live.in_frame = true;
    app.live.set_budget(std::time::Duration::ZERO);
    let ctx = egui::Context::default();
    let job = live_actions::pending(&app.session, app.canvas, &BTreeMap::new()).unwrap().unwrap();
    app.live_spawn(&ctx, job);
    assert!(app.live.stepping(), "nothing ran yet: the round waits for the frames");
    let mut frames_while_stepping = 0usize;
    for _ in 0..100 {
        app.live_recompute(&ctx);
        if app.live.stepping() {
            frames_while_stepping += 1;
        }
        if output(&app).is_some() && app.live.running.is_none() {
            break;
        }
    }
    assert!(frames_while_stepping >= 2, "the round spread over frames: {frames_while_stepping}");
    let result = output(&app).expect("recorded");
    assert!(result.contains("sea") && !result.contains("forest"), "{result}");
}

/// A round taken in the frame that an edit makes out of date is cancelled at its next step and
/// never recorded; the next round, from the edited document, is.
#[test]
fn an_edit_cancels_a_round_taken_in_the_frame() {
    let mut app = app();
    app.live.in_frame = true;
    app.live.set_budget(std::time::Duration::ZERO);
    let canvas = app.canvas;
    let ctx = egui::Context::default();
    let job = live_actions::pending(&app.session, canvas, &BTreeMap::new()).unwrap().unwrap();
    let superseded = job.cancel_handle();
    app.live_spawn(&ctx, job);
    app.live_recompute(&ctx);
    assert!(app.live.stepping(), "part-way through");
    app.session.dispatch("node.param_set", &json!({"canvas": canvas, "id": REPLACE, "name": "replacement", "value": Value::Text("lake".into())})).unwrap();
    app.live_recompute(&ctx);
    assert!(superseded.is_cancelled(), "the edit cancelled the round it made out of date");
    for _ in 0..100 {
        app.live_recompute(&ctx);
        if output(&app).is_some_and(|o| o.contains("lake")) && app.live.running.is_none() {
            break;
        }
    }
    let result = output(&app).expect("the round from the edited document recorded");
    assert!(result.contains("lake") && !result.contains("sea"), "{result}");
    let node = app.session.document().canvases().get(&canvas).unwrap().nodes().get(&REPLACE).unwrap().clone();
    assert_eq!(node.history.len(), 1, "only the round from the edited document recorded");
}

/// Runs frames until live recompute has looked at the document as it is and has nothing running,
/// then a few more: how many results `node` gained meanwhile. A canvas that never settles makes
/// one more each round, so this stops at the first few rather than waiting [`PATIENCE`] out.
fn results_until_settled(h: &mut Harness<'static, NodeCraftApp>, node: NodeId) -> usize {
    let made = |app: &NodeCraftApp| app.session.document().canvases().get(&app.canvas).unwrap().nodes().get(&node).unwrap().history.len();
    let at_rest = |app: &NodeCraftApp| app.live.running.is_none() && app.live.checked == Some((app.canvas, app.session.revision()));
    let before = made(h.state());
    assert!(until(h, |app| at_rest(app) || made(app) > before + 4), "live recompute didn't settle");
    let gained = made(h.state()) - before;
    assert!(at_rest(h.state()), "still recomputing after {gained} results");
    let revision = h.state().session.revision();
    h.run_steps(10);
    assert_eq!(h.state().session.revision(), revision, "a settled document stays as it is");
    gained
}

/// The two ways a round is taken: on a worker, and in the frame as the browser does.
fn both_ways(app: impl Fn() -> NodeCraftApp, check: impl Fn(&mut Harness<'static, NodeCraftApp>)) {
    for in_frame in [false, true] {
        let mut app = app();
        app.live.in_frame = in_frame;
        let mut h = Harness::builder().with_size(egui::Vec2::new(1200.0, 800.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        check(&mut h);
    }
}

fn set_text(h: &mut Harness<'static, NodeCraftApp>, node: NodeId, name: &str, value: &str) {
    let canvas = h.state().canvas;
    h.state_mut().session.dispatch("node.param_set", &json!({"canvas": canvas, "id": node, "name": name, "value": Value::Text(value.into())})).unwrap();
}

/// A run that included the text card left it a result of its own. Editing that text used to leave
/// the cards after it out of date for good: they were recomputed without end, and since every round
/// is a new revision, a run was never still the one that was quoted.
#[test]
fn cards_on_an_edited_source_that_ran_before_settle() {
    both_ways(app, |h| {
        settle(h, |app| output(app).is_some());
        let canvas = h.state().canvas;
        let graph = h.state().session.document().canvases().get(&canvas).unwrap();
        let source = graph.nodes().values().find(|node| node.kind == "source.text").unwrap().id;
        let hash = nodecraft_exec::staleness::input_hash(graph, h.state().session.kinds(), source).unwrap();
        let generation = json!({"id": nodecraft_types::GenerationId::from_bytes([79; 16]), "input_hash": hash, "outputs": [Value::Text("as it ran".into())]});
        h.state_mut().session.dispatch("run.record", &json!({"canvas": canvas, "results": [{"node": source, "generation": generation}]})).unwrap();
        results_until_settled(h, REPLACE);
        set_text(h, source, "text", "a forest in the rain");
        assert_eq!(results_until_settled(h, REPLACE), 1, "one edit, one new result");
        assert_eq!(output(h.state()).unwrap(), "a sea in the rain");
        assert!(h.state().live.settled(), "and the app knows it: later frames don't look again");
    });
}

/// A batch hands on the results that exist; it never runs what feeds it. A card behind one waits
/// for the card before it, here one that fails, instead of making the same result again.
#[test]
fn a_card_behind_a_batch_settles_while_the_card_before_it_fails() {
    const SPLIT: NodeId = NodeId::from_bytes([80; 16]);
    const BATCH: NodeId = NodeId::from_bytes([81; 16]);
    let app = || {
        let mut app = app();
        let canvas = app.canvas;
        let source = *app.session.document().canvases().get(&canvas).unwrap().nodes().iter().find(|(_, node)| node.kind == "source.text").unwrap().0;
        for (id, kind) in [(SPLIT, "text.split"), (BATCH, nodecraft_nodes::batch::ID)] {
            app.session.dispatch("node.create", &json!({"canvas": canvas, "id": id, "kind": kind, "pos": {"x": 420, "y": 400}})).unwrap();
        }
        app.session.dispatch("edge.disconnect", &json!({"canvas": canvas, "id": nodecraft_types::EdgeId::from_bytes([78; 16])})).unwrap();
        for (n, from, out, to, port) in [(82u8, source, "out", SPLIT, "text"), (83, SPLIT, "out", BATCH, "in"), (84, BATCH, "item", REPLACE, "text")] {
            let edge =
                json!({"id": nodecraft_types::EdgeId::from_bytes([n; 16]), "from": {"node": from, "port": out}, "to": {"node": to, "port": port}, "order": 0});
            app.session.dispatch("edge.connect", &json!({"canvas": canvas, "edge": edge})).unwrap();
        }
        app
    };
    both_ways(app, |h| {
        results_until_settled(h, REPLACE);
        set_text(h, SPLIT, "separator", "");
        assert_eq!(results_until_settled(h, REPLACE), 0, "nothing it reads changed");
        // The next edit, whatever it is, has the canvas looked at again.
        let canvas = h.state().canvas;
        h.state_mut().session.dispatch("node.move", &json!({"canvas": canvas, "id": SPLIT, "pos": {"x": 420, "y": 440}})).unwrap();
        assert_eq!(results_until_settled(h, REPLACE), 0, "and still nothing did");
        set_text(h, SPLIT, "separator", " ");
        assert_eq!(results_until_settled(h, REPLACE), 1, "the split works again, and it follows");
    });
}

/// An Element whose reference sheet card has never run is made from its images. A card out of date
/// before the sheet card used to have the Element made again from the same images without end.
#[test]
fn an_element_settles_while_what_its_unrun_sheet_card_reads_waits_for_a_run() {
    use nodecraft_nodes::{element, generation};
    let [picture, words, sheet, hero] = [85, 86, 87, 88].map(|n| NodeId::from_bytes([n; 16]));
    let app = || {
        let mut app = app();
        let canvas = app.canvas;
        let source = *app.session.document().canvases().get(&canvas).unwrap().nodes().iter().find(|(_, node)| node.kind == "source.text").unwrap().0;
        let png = nodecraft_media::encode_png(8, 6, &[90; 8 * 6 * 4], &nodecraft_media::Limits::default()).unwrap();
        let hash = app.session.import_asset(&png).unwrap();
        let asset = Value::Media(nodecraft_types::AssetRef { hash, mime: "image/png".parse().unwrap(), meta: Default::default() });
        for (id, kind) in [(picture, "source.image"), (sheet, generation::KIND), (hero, element::ID)] {
            app.session.dispatch("node.create", &json!({"canvas": canvas, "id": id, "kind": kind, "pos": {"x": 420, "y": 400}})).unwrap();
        }
        app.session.dispatch("node.param_set", &json!({"canvas": canvas, "id": picture, "name": "asset", "value": asset})).unwrap();
        let model = app.session.generation_catalog().unwrap().models(generation::TEXT_KIND).next().unwrap().id.clone();
        let supplied = [("model".to_owned(), Value::Text(model))].into();
        let writer = app.session.kinds().get(generation::TEXT_KIND).unwrap().instantiate_instance(words, Default::default(), &supplied).unwrap();
        app.session.dispatch("node.add", &json!({"canvas": canvas, "node": writer})).unwrap();
        for (n, from, to, port) in [
            (89u8, source, words, generation::PROMPT),
            (90, words, sheet, generation::PROMPT),
            (91, picture, hero, element::IMAGES),
            (92, sheet, hero, element::SHEET),
        ] {
            let edge = json!({"id": nodecraft_types::EdgeId::from_bytes([n; 16]), "from": {"node": from, "port": "out"}, "to": {"node": to, "port": port}, "order": 0});
            app.session.dispatch("edge.connect", &json!({"canvas": canvas, "edge": edge})).unwrap();
        }
        // The text model card ran before; its result matches the text it reads now.
        let hash = nodecraft_exec::staleness::input_hash(app.session.document().canvases().get(&canvas).unwrap(), app.session.kinds(), words).unwrap();
        let generation = json!({"id": nodecraft_types::GenerationId::from_bytes([93; 16]), "input_hash": hash, "outputs": [Value::Text("a sheet".into())]});
        app.session.dispatch("run.record", &json!({"canvas": canvas, "results": [{"node": words, "generation": generation}]})).unwrap();
        app
    };
    both_ways(app, |h| {
        results_until_settled(h, hero);
        let graph = h.state().session.document().canvases().get(&h.state().canvas).unwrap();
        assert_eq!(graph.nodes().get(&hero).unwrap().history.len(), 1, "made from its picture");
        let source = graph.nodes().values().find(|node| node.kind == "source.text").unwrap().id;
        set_text(h, source, "text", "a forest in the rain");
        assert_eq!(results_until_settled(h, hero), 0, "it doesn't read that text");
        assert_eq!(output(h.state()).unwrap(), "a sea in the rain", "the cards that do follow it");
    });
}

/// Storage in use says nothing about a card (#1256): it is worked out again in the next round, and
/// what it said goes once it has a result.
#[test]
fn a_card_that_met_busy_storage_is_tried_again() {
    let mut app = app();
    let canvas = app.canvas;
    let failed = [(REPLACE, nodecraft_engine::action_exec::STORAGE_BUSY.to_owned(), Some(nodecraft_types::Blake3::from_bytes([3; 32])))];
    app.live_failures(&failed);
    assert!(app.notice.as_deref().is_some_and(|n| n.contains("storage")) && app.live.failure(canvas, REPLACE).is_some());
    app.notice = None;
    app.live_failures(&failed);
    assert!(app.notice.is_none(), "said once");
    assert!(!app.live.failed.contains_key(&REPLACE));
    // Nor is a card remembered that only got nothing from it, or said instead of it.
    let after = NodeId::from_bytes([88; 16]);
    let skipped = format!("{}: “Replace” didn't produce a result", nodecraft_exec::run::SKIPPED);
    let [busy] = failed;
    app.live_failures(&[busy, (after, skipped, Some(nodecraft_types::Blake3::from_bytes([4; 32])))]);
    assert!(app.notice.is_none() && !app.live.failed.contains_key(&after));
    let mut h = Harness::builder().with_size(egui::Vec2::new(1200.0, 800.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    settle(&mut h, |app| output(app).is_some());
    assert_eq!(h.state().live.failure(canvas, REPLACE), None);
}

/// A run whose picture step gave up on busy storage leaves the card and a notice saying so. The result
/// live recompute makes a moment later is what the card shows, so neither says "failed" beside it. What
/// may have been charged isn't settled by that, so its notice stays.
#[test]
fn a_card_whose_run_gave_up_says_so_until_it_is_worked_out_live() {
    let charged = "the connection was lost; the job may have been charged";
    for (reason, stays) in [(nodecraft_engine::action_exec::STORAGE_BUSY, false), (charged, true)] {
        let mut app = app();
        let canvas = app.canvas;
        let make: super::super::runs::Make = Box::new(|_, _| Err(nodecraft_engine::provider_setup::Readiness::NotSetUp("not in this test".into())));
        let runs = app.runs.insert(super::super::runs::Runs::with_inline_maker(&mut nodecraft_engine::commands::Services::default(), make).unwrap());
        let other = NodeId::from_bytes([89; 16]);
        runs.test_failed(canvas, REPLACE, reason);
        runs.test_failed(canvas, other, "this one still has none");
        let mut say = |text: &str, cards: &[NodeId], work| {
            let failed: Vec<_> = cards.iter().map(|card| ((canvas, *card), work)).collect();
            app.notice = app.notices.failure(super::super::notices::NoticeKind::Error, text, failed, None);
        };
        use super::super::notices::Work;
        say("Replace failed", &[REPLACE], Work::Run);
        say("Replace failed after an edit", &[REPLACE], Work::Live);
        say("Two cards failed", &[REPLACE, other], Work::Run);
        let failure = |app: &NodeCraftApp, node| app.runs.as_ref().unwrap().failure(canvas, node).is_some();
        let mut h = Harness::builder().with_size(egui::Vec2::new(1200.0, 800.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        settle(&mut h, |app| output(app).is_some());
        assert!(!failure(h.state(), REPLACE), "it has a result");
        assert!(failure(h.state(), other));
        let told = |text| h.state().notices.kind_of(text).is_some();
        assert_eq!(told("Replace failed"), stays, "{reason}");
        assert!(!told("Replace failed after an edit"));
        assert!(told("Two cards failed"), "the other one still has none");
    }
}
