//! A card whose model its provider switches off says so, and one click opens the ordinary review
//! of the change to its replacement.
use super::*;
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_engine::{calendar::Calendar, generation_catalog::GenerationCatalog};

const C: nodecraft_types::CanvasId = nodecraft_types::CanvasId::from_bytes([53; 16]);
const CARD: NodeId = NodeId::from_bytes([1; 16]);
const OLD: &str = "openai-audio.mini-tts";
const NEW: &str = "openai-audio.realtime-mini";

fn app(day: &str) -> NodeCraftApp {
    let snapshot = GenerationCatalog::builtin().unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([53; 16]), "Saved speech").unwrap();
    nodecraft_graph::Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let values = [("model".into(), Value::Text(OLD.into())), ("prompt".into(), Value::Text("A paper boat.".into()))].into();
    let mut card = kinds.get(nodecraft_nodes::generation::AUDIO_KIND).unwrap().instantiate_instance(CARD, Default::default(), &values).unwrap();
    card.pos = nodecraft_graph::Position { x: 150.0, y: 200.0 };
    nodecraft_graph::Change::AddNode { canvas: C, node: card }.apply(&mut project).unwrap();
    let mut resources = nodecraft_engine::commands::Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    resources.insert(Calendar::fixed(day.parse().unwrap()));
    let session = Session::with_registries(project, nodecraft_engine::commands::Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources);
    NodeCraftApp::from_session(session, C).unwrap()
}
fn harness(day: &str) -> Harness<'static, NodeCraftApp> {
    let mut h = Harness::builder().with_size(Vec2::new(1200.0, 850.0)).with_max_steps(64).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app(day));
    h.state_mut().selection.only(CARD);
    h.run();
    h
}
/// A real press and release at the middle of the control, once a dialog has settled in its place.
fn click(h: &mut Harness<'static, NodeCraftApp>, label: &str) {
    h.run();
    let at = h.get_by_label(label).rect().center();
    h.event(egui::Event::PointerMoved(at));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }
}
fn model(h: &Harness<'static, NodeCraftApp>) -> Value {
    h.state().session.document().canvases().get(&C).unwrap().nodes().get(&CARD).unwrap().params.get("model").unwrap().clone()
}
fn reviewing(h: &Harness<'static, NodeCraftApp>) -> bool {
    h.query_by_role_and_label(Role::Dialog, "Review model change").is_some()
}
/// Saves what the window shows when `NODECRAFT_SHOTS` names a folder, to look at.
fn shot(h: &mut Harness<'static, NodeCraftApp>, name: &str) {
    if let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") {
        h.render().unwrap().save(std::path::Path::new(&folder).join(format!("{name}.png"))).unwrap();
    }
}

#[test]
fn a_switched_off_model_is_replaced_from_its_card_after_a_review() {
    let mut h = harness("2027-01-07");
    shot(&mut h, "retired-card");
    click(&mut h, "Model switched off");
    assert!(reviewing(&h), "the ordinary review opens");
    assert_eq!(model(&h), Value::Text(OLD.into()), "nothing changes before it is applied");
    h.run();
    shot(&mut h, "retired-review");
    click(&mut h, "Apply model change");
    assert_eq!(model(&h), Value::Text(NEW.into()));
    h.run();
    assert!(h.query_by_label("Model switched off").is_none());
}

#[test]
fn a_model_about_to_end_is_flagged_and_can_still_be_chosen() {
    let mut h = harness("2026-12-22");
    assert!(h.query_by_label("Model switched off").is_none());
    shot(&mut h, "ending-card");
    click(&mut h, "Model ending soon");
    click(&mut h, "Cancel model change");
    assert_eq!(model(&h), Value::Text(OLD.into()));
}

#[test]
fn a_switched_off_model_cannot_be_picked() {
    let mut h = harness("2027-01-07");
    let revision = h.state().session.revision();
    h.state_mut().open_model_picker(C, vec![CARD], revision).unwrap();
    h.run();
    h.event(egui::Event::Text("OpenAI".into()));
    h.run();
    assert!(h.query_by_label("OpenAI speech").is_none(), "it is no longer offered");
    // The list of everything has its row with the reason, and clicking it does nothing.
    click(&mut h, "Selectable only");
    h.run();
    shot(&mut h, "retired-picker");
    click(&mut h, "OpenAI speech");
    assert!(!reviewing(&h));
    // Its tip comes once the pointer moves again and rests.
    let at = h.get_by_label("OpenAI speech").rect().center() + egui::vec2(4.0, 0.0);
    h.event(egui::Event::PointerMoved(at));
    h.run_steps(60);
    shot(&mut h, "retired-picker-reason");
    let why = "OpenAI speech was switched off by its provider on 6 January 2027. Switch to OpenAI Realtime speech.";
    assert!(h.query_by_label(why).is_some(), "the row says why");
    click(&mut h, "OpenAI Realtime speech");
    assert!(reviewing(&h));
}
