//! The ComfyUI workflow card (#9): a card placed from an imported workflow shows the ports and
//! parameters its workflow exposes, from the generated body.
use super::*;
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_engine::generation_catalog::GenerationCatalog;
use nodecraft_nodes::comfy_workflow::{self, Card, MappedInput, MappedOutput, MappedParam, Mapping};
use nodecraft_types::{Modality, ParamControl, ParamSpec};

const C: nodecraft_types::CanvasId = nodecraft_types::CanvasId::from_bytes([9; 16]);
const CARD: NodeId = NodeId::from_bytes([9; 16]);

/// What importing a small image-to-image workflow stores: its image loader as a port, its prompt
/// as a parameter and its Save Image node as the result.
fn card() -> Card {
    let workflow = r#"{
      "1": {"class_type": "LoadImage", "inputs": {"image": "example.png"}},
      "2": {"class_type": "CLIPTextEncode", "inputs": {"text": "a red fox"}},
      "3": {"class_type": "SaveImage", "inputs": {"images": ["1", 0], "filename_prefix": "NodeCraft"}}
    }"#;
    let prompt = ParamSpec {
        name: "prompt".into(),
        label: "Workflow prompt".into(),
        description: None,
        control: ParamControl::Text { multiline: true, max_bytes: 4096 },
        required: false,
        default: Some(Value::Text("a red fox".into())),
        visible_if: None,
    };
    Card {
        workflow: workflow.into(),
        mapping: Mapping {
            inputs: vec![MappedInput { node: "1".into(), input: "image".into(), port: "photo".into(), modality: Modality::Image }],
            params: vec![MappedParam { node: "2".into(), input: "text".into(), spec: prompt, seed: None }],
            outputs: vec![MappedOutput { node: "3".into(), label: "Save Image".into(), modality: Modality::Image }],
            partners: Vec::new(),
            output_names: Vec::new(),
        },
    }
}

/// [`card`] whose workflow adds noise from a seed that ComfyUI kept the same.
fn seeded_card() -> Card {
    let mut card = card();
    card.workflow = r#"{
      "1": {"class_type": "LoadImage", "inputs": {"image": "example.png"}},
      "2": {"class_type": "ImageAddNoise", "inputs": {"image": ["1", 0], "seed": 42}},
      "3": {"class_type": "SaveImage", "inputs": {"images": ["2", 0], "filename_prefix": "NodeCraft"}}
    }"#
    .into();
    let spec = ParamSpec {
        name: "seed".into(),
        label: "Noise seed".into(),
        description: None,
        control: ParamControl::Seed { max: None },
        required: false,
        default: Some(Value::Unsigned(nodecraft_types::Unsigned(42))),
        visible_if: None,
    };
    let seed = Some(comfy_workflow::MappedSeed { name: "seed_mode".into(), mode: "fixed".into(), min: None });
    card.mapping.params = vec![MappedParam { node: "2".into(), input: "seed".into(), spec, seed }];
    card
}

pub(super) fn app() -> NodeCraftApp {
    app_with(&card())
}

fn app_with(card: &Card) -> NodeCraftApp {
    let snapshot = GenerationCatalog::builtin().unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([9; 16]), "Workflow").unwrap();
    nodecraft_graph::Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut node = kinds.get(comfy_workflow::ID).unwrap().instantiate_instance(CARD, card.config().unwrap(), &Default::default()).unwrap();
    node.pos = nodecraft_graph::Position { x: 150.0, y: 100.0 };
    nodecraft_graph::Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    let mut resources = nodecraft_engine::commands::Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let session = Session::with_registries(project, nodecraft_engine::commands::Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources);
    NodeCraftApp::from_session(session, C).unwrap()
}

#[test]
fn a_workflow_card_shows_what_its_workflow_exposes() {
    let mut h = Harness::builder().with_size(Vec2::new(1200.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app());
    h.state_mut().selection.only(CARD);
    h.run();
    assert!(h.query_by_label("Workflow prompt").is_some(), "the exposed prompt is a parameter");
    assert!(h.query_by_label("Model").is_none(), "its model is fixed, so the card doesn't show it");
    let app = h.state();
    let node = app.session.document().canvases().get(&C).unwrap().nodes().get(&CARD).unwrap();
    assert_eq!(node.inputs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["photo"]);
    assert_eq!(node.outputs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["image"]);
}

/// The seed's mode is picked from a menu on the card, in words, and is an ordinary parameter.
#[test]
fn a_workflow_cards_seed_mode_is_picked_on_the_card() {
    let mut h = Harness::builder().with_size(Vec2::new(1200.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app_with(&seeded_card()));
    h.state_mut().selection.only(CARD);
    h.run();
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Noise seed mode").click();
    h.run();
    h.get_by_label("Randomise").click();
    h.run();
    let mode = |h: &Harness<'_, NodeCraftApp>| h.state().session.document().canvases()[&C].nodes()[&CARD].params.get("seed_mode").cloned();
    assert_eq!(mode(&h), Some(Value::Text("randomize".into())));
    h.state_mut().session.dispatch("edit.undo", &serde_json::json!({})).unwrap();
    assert_eq!(mode(&h), Some(Value::Text("fixed".into())));
}

#[test]
#[ignore = "manual public-safe capture; COMFY9_RENDER_DIR"]
fn comfy_workflow_seed_mode_visual() {
    let dir = std::path::PathBuf::from(std::env::var_os("COMFY9_RENDER_DIR").unwrap());
    let mut h =
        Harness::builder().wgpu().with_size(Vec2::new(1000.0, 700.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app_with(&seeded_card()));
    h.state_mut().selection.only(CARD);
    h.run();
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Noise seed mode").click();
    h.run();
    h.render().unwrap().save(dir.join("workflow-card-seed-mode.png")).unwrap();
}

#[test]
#[ignore = "manual public-safe capture; COMFY9_RENDER_DIR"]
fn comfy_workflow9_visual() {
    let dir = std::path::PathBuf::from(std::env::var_os("COMFY9_RENDER_DIR").unwrap());
    let mut h = Harness::builder().wgpu().with_size(Vec2::new(1000.0, 700.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app());
    h.state_mut().selection.only(CARD);
    h.run();
    h.render().unwrap().save(dir.join("comfy-workflow9-card.png")).unwrap();
}
