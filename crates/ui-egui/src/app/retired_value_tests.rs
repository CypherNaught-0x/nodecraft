//! A card that holds a version its provider switched off says so on its face, and one click on its
//! button gives it the replacement (#1221).
use super::*;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_engine::{generation_catalog::GenerationCatalog, provider_routing::ProviderRouting, run_cmds::BudgetState};
use nodecraft_providers::{BoxFuture, JobHandle, JobProgress, ProviderError, ProviderJob, Submission};

const C: nodecraft_types::CanvasId = nodecraft_types::CanvasId::from_bytes([63; 16]);
const CARD: NodeId = NodeId::from_bytes([1; 16]);
const OFF: &str = "v2.5-20250123";
const NOTICE: &str = "Model version v2.5 was switched off by its provider on 1 December 2026. Update the card to use v3.1, or choose another.";

/// Connects the card, so it has a price. Nothing here runs it.
struct Connected;
impl nodecraft_providers::Provider for Connected {
    fn id(&self) -> &str {
        "tripo"
    }
    fn submit<'a>(&'a self, _: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        panic!("nothing is sent")
    }
    fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        panic!("nothing is sent")
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        panic!("nothing is sent")
    }
}

fn app(version: &str) -> NodeCraftApp {
    let snapshot = GenerationCatalog::builtin().unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([63; 16]), "Saved chair").unwrap();
    nodecraft_graph::Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let values = [("model".into(), Value::Text("tripo.text-to-3d".into())), ("prompt".into(), Value::Text("A red chair.".into()))].into();
    let mut card = kinds.get(nodecraft_nodes::generation::MESH_KIND).unwrap().instantiate_instance(CARD, Default::default(), &values).unwrap();
    card.params.insert("model_version".into(), Value::Text(version.into()));
    card.pos = nodecraft_graph::Position { x: 150.0, y: 200.0 };
    nodecraft_graph::Change::AddNode { canvas: C, node: card }.apply(&mut project).unwrap();
    let mut resources = nodecraft_engine::commands::Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    resources.insert(BudgetState { budgets: nodecraft_exec::cost::Budgets::default(), spent: nodecraft_exec::cost::Spent::default() });
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(Connected)).unwrap();
    routing.select(CARD, "tripo", binding.target()).unwrap();
    let mut session = Session::with_registries(project, nodecraft_engine::commands::Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources);
    session.set_provider_routing(routing).unwrap();
    NodeCraftApp::from_session(session, C).unwrap()
}
fn harness(version: &str) -> Harness<'static, NodeCraftApp> {
    let mut h =
        Harness::builder().with_size(Vec2::new(1200.0, 850.0)).with_max_steps(64).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app(version));
    h.state_mut().selection.only(CARD);
    h.run();
    h
}
fn click(h: &mut Harness<'static, NodeCraftApp>, label: &str) {
    let at = h.get_by_label(label).rect().center();
    h.event(egui::Event::PointerMoved(at));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }
}
fn version(h: &Harness<'static, NodeCraftApp>) -> Value {
    h.state().session.document().canvases().get(&C).unwrap().nodes().get(&CARD).unwrap().params.get("model_version").unwrap().clone()
}
/// What the card's run button says a run costs, once it has had time to be worked out.
fn price(h: &mut Harness<'static, NodeCraftApp>) -> Option<String> {
    h.run_steps(60);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Generate").accesskit_node().value()
}
/// Saves what the window shows when `NODECRAFT_SHOTS` names a folder, to look at.
fn shot(h: &mut Harness<'static, NodeCraftApp>, name: &str) {
    if let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") {
        h.render().unwrap().save(std::path::Path::new(&folder).join(format!("{name}.png"))).unwrap();
    }
}

#[test]
fn a_switched_off_version_is_replaced_from_its_card() {
    let mut h = harness(OFF);
    assert_eq!(price(&mut h).as_deref(), Some("Price not known"), "a card that can't run has no price");
    shot(&mut h, "retired-version-card");
    assert!(h.query_by_label(NOTICE).is_some(), "the card says what happened and what to do");
    assert_eq!(version(&h), Value::Text(OFF.into()), "opening the project changes nothing");
    click(&mut h, "Update card");
    assert_eq!(price(&mut h).as_deref(), Some("0.20 USD est."), "the price follows the version");
    shot(&mut h, "retired-version-updated");
    assert_eq!(version(&h), Value::Text("v3.1-20260211".into()));
    assert!(h.query_by_label(NOTICE).is_none() && h.query_by_label("Update card").is_none());
}

#[test]
fn a_card_on_a_version_still_offered_says_nothing() {
    for (listed, costs) in [("v3.5-20261108", "0.40 USD est."), ("v3.1-20260211", "0.20 USD est.")] {
        let mut h = harness(listed);
        assert_eq!(price(&mut h).as_deref(), Some(costs), "{listed}");
        assert!(h.query_by_label("Update card").is_none(), "{listed}");
    }
}
