//! The shader editor (#90), opened from a custom shader card's menu and driven through real
//! pointer and key events. The model is the mock text model behind a fake run host: nothing here
//! calls a real provider.
use super::generate::RunKind;
use super::mask_editor_tests::right_click;
use super::*;
use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_engine::{
    commands::{Registry, Resources, Services},
    generation_catalog::GenerationCatalog,
    provider_routing::ProviderRouting,
    run_cmds::{BudgetState, PreparedRun, RunCatalog},
};
use nodecraft_nodes::shader::{StoredShader, stored};
use nodecraft_types::GenerationId;
use std::sync::Mutex;

const C: CanvasId = CanvasId::from_bytes([90; 16]);
const SHADER: NodeId = NodeId::from_bytes([91; 16]);

const WRITER: &str = r#"
[[model]]
id = "mock-writer"
provider = "mock"
provider_model = "mock-text"
label = "Mock writer"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.01 USD" }
[[model.modes]]
id = "text-to-text"
output = "text"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]
"#;

const SEPIA: &str = "```wgsl\n// param: tone | Tone | 0 | 1 | 0.8\nfn effect(color: vec4<f32>, uv: vec2<f32>) -> vec4<f32> {\n    let g = dot(color.rgb, vec3<f32>(0.3, 0.59, 0.11));\n    return vec4<f32>(mix(color.rgb, vec3<f32>(g * 1.1, g, g * 0.8), tone()), color.a);\n}\n```";

type Runs = Arc<Mutex<Vec<PreparedRun>>>;

/// A canvas with one custom shader card, a text model, and a run host that keeps what it's given.
fn scene() -> (Harness<'static, NodeCraftApp>, Runs) {
    scene_with(None)
}

/// [`scene`], with a shader library in `shaders` when given.
fn scene_with(shaders: Option<&nodecraft_engine::library::MemoryLibrary>) -> (Harness<'static, NodeCraftApp>, Runs) {
    scene_sized(shaders, Vec2::new(1200.0, 850.0))
}

/// [`scene_with`] in a window of `size`.
fn scene_sized(shaders: Option<&nodecraft_engine::library::MemoryLibrary>, size: Vec2) -> (Harness<'static, NodeCraftApp>, Runs) {
    let snapshot = GenerationCatalog::new(RunCatalog::new(nodecraft_catalog::Catalog::from_toml(WRITER).unwrap()).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([92; 16]), "Shader editor").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    resources.insert(BudgetState { budgets: nodecraft_exec::cost::Budgets::default(), spent: nodecraft_exec::cost::Spent::default() });
    let runs: Runs = Arc::default();
    let sink = runs.clone();
    let mut services = Services::default();
    services
        .register_run_host(move |run| {
            sink.lock().unwrap().push(run);
            Ok(json!({"accepted": true}))
        })
        .unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    session.dispatch("node.create", &json!({"canvas": C, "id": SHADER, "kind": nodecraft_nodes::shader::ID, "pos": {"x": 300, "y": 100}})).unwrap();
    if let Some(store) = shaders {
        nodecraft_engine::shader_library::install(&mut session, Box::new(store.clone())).unwrap();
    }
    let app = NodeCraftApp::from_session(session, C).unwrap();
    let mut h = Harness::builder().with_size(size).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    (h, runs)
}

/// Sends `card`'s runs to the mock provider.
fn route(h: &mut Harness<'static, NodeCraftApp>, card: NodeId) {
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(nodecraft_provider_testkit::mock::MockProvider::standard())).unwrap();
    routing.select(card, "mock", binding.target()).unwrap();
    h.state_mut().session.set_provider_routing(routing).unwrap();
}

/// Opens the editor from the card's menu.
fn opened() -> (Harness<'static, NodeCraftApp>, Runs) {
    open(scene())
}

fn open((mut h, runs): (Harness<'static, NodeCraftApp>, Runs)) -> (Harness<'static, NodeCraftApp>, Runs) {
    for _ in 0..20 {
        if h.query_by_label("Edit shader…").is_none() {
            right_click(&mut h, SHADER);
        }
        h.get_by_label("Edit shader…").click();
        h.run();
        if h.state().shader_editor.is_some() {
            break;
        }
    }
    assert!(h.state().shader_editor.is_some(), "{:?}", h.state().notice);
    (h, runs)
}

fn press(h: &mut Harness<'static, NodeCraftApp>, label: &str) {
    h.get_by_role_and_label(Role::Button, label).scroll_to_me();
    h.run_steps(12);
    let pos = h.get_by_role_and_label(Role::Button, label).rect().center();
    // Fixed steps: a hovered button's tooltip comes and goes while the pointer is down.
    h.hover_at(pos);
    h.run_steps(3);
    h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.run_steps(3);
    h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.run_steps(3);
}

/// Focuses a text field and types at its caret. The shader's source is taller than the room it
/// scrolls in, so its middle may be out of sight and can't be clicked.
fn type_into(h: &mut Harness<'static, NodeCraftApp>, label: &str, text: &str) {
    h.get_by_label(label).scroll_to_me();
    h.run_steps(12);
    h.get_by_label(label).focus();
    h.run();
    h.get_by_label(label).type_text(text);
    h.run();
}

/// Saves the frame as `name` when NODECRAFT_SHADER_TEST_SHOTS names a directory (PR evidence).
fn shot(h: &mut Harness<'static, NodeCraftApp>, name: &str) {
    if let Some(dir) = std::env::var_os("NODECRAFT_SHADER_TEST_SHOTS").map(std::path::PathBuf::from) {
        h.render().unwrap().save(dir.join(name)).unwrap();
    }
}

fn card_shader(h: &Harness<'static, NodeCraftApp>) -> StoredShader {
    stored(h.state().session.document().canvases().get(&C).unwrap().nodes().get(&SHADER).unwrap()).unwrap()
}

fn apply_disabled(h: &Harness<'static, NodeCraftApp>) -> bool {
    h.get_by_role_and_label(Role::Button, "Apply").accesskit_node().is_disabled()
}

#[test]
fn typing_checks_the_shader_and_apply_stores_it_as_one_undo_step() {
    let (mut h, _) = opened();
    let before = card_shader(&h);
    assert!(h.query_by_label("The shader is valid.").is_some());
    assert!(!apply_disabled(&h));

    // A stray word after the function: the compiler's message shows, and Apply waits for a fix.
    type_into(&mut h, "WGSL source", "oops");
    assert!(h.state().shader_editor.as_ref().unwrap().draft.source.contains("oops"));
    assert!(h.query_by_label("The shader is valid.").is_none(), "the draft is checked as it's typed");
    assert!(apply_disabled(&h));
    assert!(h.query_by_role_and_label(Role::Button, "Fix with a model").is_some(), "a refused shader can be sent for a fix");
    assert!(h.query_by_label("Not applied yet").is_some(), "the draft differs from the card");
    assert_eq!(card_shader(&h), before, "nothing is stored while typing");
    shot(&mut h, "shader90-refused.png");

    press(&mut h, "Revert");
    assert_eq!(h.state().shader_editor.as_ref().unwrap().draft, before);
    assert!(!apply_disabled(&h));
    assert!(h.query_by_label("Not applied yet").is_none());

    press(&mut h, "Add parameter");
    assert_eq!(h.state().shader_editor.as_ref().unwrap().draft.params.len(), before.params.len() + 1);
    press(&mut h, "Apply");
    assert_eq!(h.state().shader_editor.as_ref().unwrap().error, None);
    assert_eq!(card_shader(&h).params.len(), before.params.len() + 1);
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(card_shader(&h), before, "one undo puts the old shader back");
}

#[test]
fn a_model_writes_the_shader_after_its_price_is_accepted_and_its_answer_is_stored() {
    let (mut h, runs) = opened();
    type_into(&mut h, "Ask a model", "Make it sepia");
    press(&mut h, "Write with a model");
    assert!(runs.lock().unwrap().is_empty(), "asking alone never spends");
    let (card, _) = h.state().shader_editor.as_ref().unwrap().pending.unwrap();
    let request = h.state().session.document().canvases().get(&C).unwrap().nodes().get(&card).unwrap().clone();
    assert_eq!(request.kind, nodecraft_nodes::generation::TEXT_KIND);
    // The fixture routes the mock provider per card, and this card is new: route it and quote
    // again, as running the card by hand would.
    press(&mut h, "Cancel");
    route(&mut h, card);
    h.state_mut().request_runs(vec![card], RunKind::Generate).unwrap();
    h.run_steps(3);
    let accept = h.get_by_label_contains("Generate for").accesskit_node().label().unwrap_or_default();
    assert!(accept.contains("0.01"), "the price shows before the run: {accept}");
    press(&mut h, &accept);
    assert_eq!(runs.lock().unwrap().len(), 1, "one accepted run reaches the host");
    assert!(h.query_by_label_contains("Waiting for the model's answer").is_some());

    // The host records the model's answer: the editor stores it as the shader.
    let answer = json!({"id": GenerationId::from_bytes([93; 16]), "outputs": [{"type": "text", "value": SEPIA}]});
    h.state_mut().session.dispatch("run.record", &json!({"canvas": C, "results": [{"node": card, "generation": answer}]})).unwrap();
    h.run();
    let editor = h.state().shader_editor.as_ref().unwrap();
    assert_eq!(editor.pending, None);
    assert_eq!(editor.error, None);
    let shader = card_shader(&h);
    assert_eq!(shader.params.len(), 1);
    assert_eq!(shader.params.first().unwrap().name, "tone");
    assert_eq!(editor.draft, shader, "the editor shows what was stored");
    shot(&mut h, "shader90-written.png");
}

fn prompt_of(h: &Harness<'static, NodeCraftApp>, card: NodeId) -> String {
    match h.state().session.document().canvases().get(&C).unwrap().nodes().get(&card).unwrap().params.get("prompt") {
        Some(Value::Text(text)) => text.clone(),
        other => panic!("no typed prompt: {other:?}"),
    }
}

/// Asks a model to write the shader and declines the price: the request card stays, unrun.
fn asked(h: &mut Harness<'static, NodeCraftApp>, request: &str) -> NodeId {
    type_into(h, "Ask a model", request);
    press(h, "Write with a model");
    let (card, _) = h.state().shader_editor.as_ref().unwrap().pending.unwrap();
    press(h, "Cancel");
    card
}

fn record(h: &mut Harness<'static, NodeCraftApp>, card: NodeId, id: u8, text: &str) {
    let answer = json!({"id": GenerationId::from_bytes([id; 16]), "outputs": [{"type": "text", "value": text}]});
    h.state_mut().session.dispatch("run.record", &json!({"canvas": C, "results": [{"node": card, "generation": answer}]})).unwrap();
    h.run();
}

#[test]
fn an_answer_that_doesnt_compile_becomes_the_draft_so_its_message_and_fix_are_about_it() {
    let (mut h, _) = opened();
    let before = card_shader(&h);
    let card = asked(&mut h, "Blur it");
    record(&mut h, card, 94, "```wgsl\nfn effect(color: vec4<f32>) -> f32 { return 1.0; }\n```");
    let editor = h.state().shader_editor.as_ref().unwrap();
    assert!(editor.draft.source.contains("-> f32"), "the refused answer is shown: {}", editor.draft.source);
    assert_eq!(card_shader(&h), before, "a refused answer stores nothing");
    assert!(apply_disabled(&h));
    assert!(h.query_by_label("Not applied yet").is_some());
    assert!(!h.get_by_role_and_label(Role::Button, "Fix with a model").accesskit_node().is_disabled());

    // The fix shows the model the shader it wrote, not the card's.
    press(&mut h, "Fix with a model");
    let (fix, _) = h.state().shader_editor.as_ref().unwrap().pending.unwrap();
    assert_ne!(fix, card);
    let asked = prompt_of(&h, fix);
    assert!(asked.contains("-> f32 { return 1.0; }"), "{asked}");
}

#[test]
fn an_answer_with_no_shader_says_why_and_offers_a_fix() {
    let (mut h, _) = opened();
    let before = card_shader(&h);
    let card = asked(&mut h, "Blur it");
    record(&mut h, card, 95, "```wgsl\n// param: tone | Tone | 0 | 1\n```");
    let refusal = h.state().shader_editor.as_ref().unwrap().refusal.clone().unwrap();
    assert!(refusal.contains("param"), "{refusal}");
    assert_eq!(h.state().shader_editor.as_ref().unwrap().draft, before, "nothing readable replaces the draft");
    assert!(h.query_by_label(&refusal).is_some(), "the message is shown");
    press(&mut h, "Fix with a model");
    let (fix, _) = h.state().shader_editor.as_ref().unwrap().pending.unwrap();
    assert!(prompt_of(&h, fix).contains(&refusal), "the fix carries why the answer was refused");
}

#[test]
fn a_fix_shows_the_model_the_draft_being_edited() {
    let (mut h, _) = opened();
    type_into(&mut h, "WGSL source", "oops");
    press(&mut h, "Fix with a model");
    let (card, _) = h.state().shader_editor.as_ref().unwrap().pending.unwrap();
    assert!(prompt_of(&h, card).contains("oops"), "the typed mistake is what the model sees");
}

#[test]
fn a_declined_request_doesnt_block_asking_again() {
    let (mut h, _) = opened();
    let first = asked(&mut h, "Make it sepia");
    assert!(!h.get_by_role_and_label(Role::Button, "Write with a model").accesskit_node().is_disabled());
    press(&mut h, "Write with a model");
    let (second, _) = h.state().shader_editor.as_ref().unwrap().pending.unwrap();
    assert_ne!(second, first, "a new request card is waited for");
}

#[test]
fn a_request_cards_answer_can_be_used_later_from_its_menu() {
    let (mut h, _) = opened();
    let card = asked(&mut h, "Make it sepia");
    // The editor is closed before the answer arrives, so nothing applies it on its own.
    h.state_mut().shader_editor = None;
    record(&mut h, card, 96, SEPIA);
    assert!(card_shader(&h).params.iter().all(|p| p.name != "tone"), "nothing is stored until asked");
    for _ in 0..20 {
        if h.query_by_label("Use as shader").is_none() {
            right_click(&mut h, card);
        }
        h.get_by_label("Use as shader").click();
        h.run();
        if h.state().shader_editor.is_some() {
            break;
        }
    }
    let editor = h.state().shader_editor.as_ref().unwrap();
    assert_eq!(editor.node, SHADER, "the editor opens on the shader card the answer was for");
    assert_eq!(editor.refusal, None);
    assert_eq!(card_shader(&h).params.first().unwrap().name, "tone");
    assert_eq!(editor.draft, card_shader(&h));
}

#[test]
fn the_editor_closes_when_its_card_goes() {
    let (mut h, _) = opened();
    h.state_mut().session.dispatch("node.remove", &json!({"canvas": C, "id": SHADER})).unwrap();
    h.run();
    assert!(h.state().shader_editor.is_none());
}

const TINT: &str = "fn effect(color: vec4<f32>, uv: vec2<f32>) -> vec4<f32> {\n    return color * 0.5;\n}\n";

fn pin(h: &Harness<'static, NodeCraftApp>, id: NodeId) -> Option<nodecraft_nodes::shader::Pin> {
    nodecraft_nodes::shader::pinned(h.state().session.document().canvases().get(&C).unwrap().nodes().get(&id).unwrap())
}

#[test]
fn a_shader_is_saved_to_the_library_and_its_card_follows_a_newer_version() {
    let store = nodecraft_engine::library::MemoryLibrary::default();
    let (mut h, _) = open(scene_with(Some(&store)));
    type_into(&mut h, "Save as", "Glow");
    press(&mut h, "Save to library");
    assert!(h.query_by_label("Saved as Glow v1.").is_some(), "{:?}", h.state().shader_editor.as_ref().and_then(|e| e.error.clone()));
    assert_eq!(pin(&h, SHADER).map(|pin| pin.version), Some(1));
    assert!(h.query_by_label("From the library: Glow v1").is_some());
    // Saving again with no change keeps version 1.
    press(&mut h, "Save to library");
    assert!(h.query_by_label("Glow v1 is this shader already.").is_some());
    // Another card saves version 2.
    let other = NodeId::from_bytes([96; 16]);
    let session = &mut h.state_mut().session;
    session.dispatch("node.create", &json!({"canvas": C, "id": other, "kind": nodecraft_nodes::shader::ID, "pos": {"x": 300, "y": 400}})).unwrap();
    session.dispatch("node.shader_set", &json!({"canvas": C, "id": other, "source": TINT})).unwrap();
    session.dispatch("shader.save", &json!({"canvas": C, "id": other, "name": "glow"})).unwrap();
    // Reopened, the editor offers it, and taking it is one undo step.
    press(&mut h, "Revert");
    press(&mut h, "Update to v2");
    assert_eq!((card_shader(&h).source.as_str(), pin(&h, SHADER).map(|pin| pin.version)), (TINT, Some(2)));
    assert_eq!(h.state().shader_editor.as_ref().map(|e| e.draft.source.as_str()), Some(TINT));
    assert!(h.query_by_label("Update to v2").is_none());
    h.state_mut().session.dispatch("edit.undo", &serde_json::Value::Null).unwrap();
    assert_eq!(pin(&h, SHADER).map(|pin| pin.version), Some(1));
}

#[test]
fn saving_needs_a_name_and_an_applied_valid_shader() {
    let store = nodecraft_engine::library::MemoryLibrary::default();
    let (mut h, _) = open(scene_with(Some(&store)));
    let disabled = |h: &Harness<'static, NodeCraftApp>| h.get_by_role_and_label(Role::Button, "Save to library").accesskit_node().is_disabled();
    assert!(disabled(&h), "no name");
    type_into(&mut h, "Save as", "Glow");
    assert!(!disabled(&h));
    type_into(&mut h, "WGSL source", "oops");
    assert!(disabled(&h), "a draft that isn't applied, or valid");
}

#[test]
fn a_damaged_library_is_reported_not_hidden() {
    use nodecraft_engine::library::LibraryStore;
    let store = nodecraft_engine::library::MemoryLibrary::default();
    store.save(b"not a library").unwrap();
    let (h, _) = open(scene_with(Some(&store)));
    assert!(h.query_by_label_contains("The shader library can't be used").is_some());
    assert!(h.query_by_label("Save to library").is_none());
}

/// #959: the shader editor opens inside the panel area with no crossing controls, in a narrow and
/// a wide window, each opened at that size.
#[test]
fn the_shader_editor_lays_out_without_overlaps_at_both_sizes() {
    for size in [Vec2::new(1000.0, 700.0), Vec2::new(1600.0, 900.0)] {
        let (mut h, _runs) = open(scene_sized(None, size));
        h.run_steps(12);
        crate::app::panel_check::check_open_panels(&h, &format!("Custom shader at {size:?}"));
    }
}

fn draft(h: &Harness<'static, NodeCraftApp>) -> String {
    h.state().shader_editor.as_ref().unwrap().draft.source.clone()
}

/// Clicks the custom shader window's own close button.
fn close(h: &mut Harness<'static, NodeCraftApp>) {
    h.get_by_role_and_label(Role::Button, "Close window").click();
    h.run();
    assert!(h.state().shader_editor.is_none(), "the editor closed");
}

/// Source that doesn't compile can't be applied, so closing the window used to be the end of it.
#[test]
fn an_unapplied_draft_survives_closing_the_editor_until_it_is_reverted() {
    let (mut h, _) = opened();
    let before = card_shader(&h);
    type_into(&mut h, "WGSL source", "oops");
    let typed = draft(&h);
    close(&mut h);
    let (mut h, _) = open((h, Runs::default()));
    assert_eq!(draft(&h), typed);
    assert!(h.query_by_label("Not applied yet").is_some());
    assert!(apply_disabled(&h), "it is checked again");
    assert_eq!(card_shader(&h), before);

    press(&mut h, "Revert");
    close(&mut h);
    let (h, _) = open((h, Runs::default()));
    assert_eq!(draft(&h), before.source, "Revert is what discards it");
}

#[test]
fn an_unapplied_draft_survives_another_canvas_and_another_cards_editor() {
    let (mut h, _) = opened();
    let other = NodeId::from_bytes([97; 16]);
    let sheet = CanvasId::from_bytes([98; 16]);
    let session = &mut h.state_mut().session;
    session.dispatch("node.create", &json!({"canvas": C, "id": other, "kind": nodecraft_nodes::shader::ID, "pos": {"x": 300, "y": 500}})).unwrap();
    session.dispatch("sheet.create", &json!({"canvas": sheet, "title": "Other"})).unwrap();
    h.run();
    type_into(&mut h, "WGSL source", "oops");
    let typed = draft(&h);
    h.state_mut().open_shader_editor(other);
    h.run();
    assert!(!draft(&h).contains("oops"), "the other card's own shader");
    h.state_mut().open_shader_editor(SHADER);
    h.run();
    assert_eq!(draft(&h), typed);
    // Opening a sheet and coming back.
    h.state_mut().open_canvas(sheet);
    h.run();
    h.state_mut().open_canvas(C);
    h.run();
    h.state_mut().open_shader_editor(SHADER);
    h.run();
    assert_eq!(draft(&h), typed);
    // A deleted card's draft is back with the card.
    h.state_mut().session.dispatch("node.remove", &json!({"canvas": C, "id": SHADER})).unwrap();
    h.run();
    assert!(h.state().shader_editor.is_none());
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.state_mut().open_shader_editor(SHADER);
    h.run();
    assert_eq!(draft(&h), typed);
}

/// The answer takes a while and the editor stays usable: what is typed meanwhile isn't the model's
/// to replace.
#[test]
fn an_answer_doesnt_replace_what_was_typed_while_waiting_for_it() {
    for use_it in [false, true] {
        let (mut h, _) = opened();
        let before = card_shader(&h);
        let card = asked(&mut h, "Make it sepia");
        type_into(&mut h, "WGSL source", "// mine\n");
        let typed = draft(&h);
        record(&mut h, card, 99, SEPIA);
        assert_eq!(draft(&h), typed);
        assert_eq!(card_shader(&h), before, "nor is it stored on the card");
        assert!(h.query_by_label_contains("Your changes are kept").is_some());
        if use_it {
            press(&mut h, "Use the answer");
            assert_eq!(card_shader(&h).params.first().map(|param| param.name.clone()).as_deref(), Some("tone"));
            assert_eq!(draft(&h), card_shader(&h).source);
        } else {
            press(&mut h, "Keep mine");
            assert_eq!((draft(&h), card_shader(&h)), (typed, before));
        }
        assert!(h.query_by_label_contains("Your changes are kept").is_none());
    }
}

#[test]
fn using_an_answer_from_the_menu_keeps_unapplied_changes_too() {
    let (mut h, _) = opened();
    let card = asked(&mut h, "Make it sepia");
    record(&mut h, card, 100, SEPIA);
    type_into(&mut h, "WGSL source", "// mine\n");
    let typed = draft(&h);
    h.state_mut().use_shader_answer(card, SHADER);
    h.run();
    assert_eq!(draft(&h), typed);
    press(&mut h, "Use the answer");
    assert_eq!(draft(&h), card_shader(&h).source);
}

/// Opening the editor on a card that isn't there took the kept draft with it.
#[test]
fn a_draft_outlives_opening_its_editor_while_its_card_is_deleted() {
    let (mut h, _) = opened();
    let card = asked(&mut h, "Make it sepia");
    record(&mut h, card, 101, SEPIA);
    // The answer was used, as nothing had changed; what is typed now is on top of it.
    type_into(&mut h, "WGSL source", "// mine\n");
    let typed = draft(&h);
    h.state_mut().session.dispatch("node.remove", &json!({"canvas": C, "id": SHADER})).unwrap();
    h.run();
    assert!(h.state().shader_editor.is_none());

    // The text card's Use as shader, and a warning's Show shader left from before.
    h.state_mut().use_shader_answer(card, SHADER);
    assert!(h.state().shader_editor.is_none());
    assert!(h.state().notice.as_deref().is_some_and(|notice| notice.contains("no longer on this canvas")), "{:?}", h.state().notice);
    let ctx = h.ctx.clone();
    h.state_mut().notice_action(&ctx, super::notices::Target::Shader(C, SHADER));
    assert!(h.state().notice.as_deref().is_some_and(|notice| notice.contains("no longer in the project")), "{:?}", h.state().notice);

    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.state_mut().open_shader_editor(SHADER);
    h.run();
    assert_eq!(draft(&h), typed);
}

/// A shader that was applied isn't a draft because of what the "Ask a model" field still says: kept
/// as one, it held back opening a project and hid the card's newer shader.
#[test]
fn an_applied_shader_isnt_kept_as_a_draft_with_its_request() {
    let (mut h, _) = opened();
    let before = card_shader(&h);
    let card = asked(&mut h, "Make it sepia");
    record(&mut h, card, 102, SEPIA);
    let applied = card_shader(&h);
    assert_ne!(applied, before);
    close(&mut h);
    assert_eq!(h.state().unapplied_shader(), None);

    h.state_mut().session.dispatch("node.shader_set", &json!({"canvas": C, "id": SHADER, "source": TINT})).unwrap();
    assert_eq!(h.state().unapplied_shader(), None, "nothing was typed");
    let (mut h, _) = open((h, Runs::default()));
    assert_eq!(draft(&h), TINT, "the card's shader, not the copy from before");
    assert_eq!(h.state().shader_editor.as_ref().unwrap().request, "Make it sepia");
    assert!(h.query_by_label("Not applied yet").is_none());

    // Open and unchanged, it follows the card the same way.
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.run();
    assert_eq!(draft(&h), applied.source);
    assert_eq!(h.state().unapplied_shader(), None);
    type_into(&mut h, "WGSL source", "// mine\n");
    let typed = draft(&h);
    assert_eq!(h.state().unapplied_shader(), Some((C, SHADER)));
    h.state_mut().session.dispatch("node.shader_set", &json!({"canvas": C, "id": SHADER, "source": TINT})).unwrap();
    h.run();
    assert_eq!(draft(&h), typed, "a changed draft doesn't follow");
}

/// Closing the window while a model writes changes nothing: its answer is still used on its own if
/// the editor is open by then, and otherwise offered without claiming anything was changed.
#[test]
fn an_unchanged_editor_still_takes_the_answer_it_asked_for_after_being_closed() {
    for reopen_first in [true, false] {
        let (mut h, _) = opened();
        let before = card_shader(&h);
        let card = asked(&mut h, "Make it sepia");
        close(&mut h);
        if !reopen_first {
            record(&mut h, card, 103, SEPIA);
            assert_eq!(card_shader(&h), before);
        }
        let (mut h, _) = open((h, Runs::default()));
        if reopen_first {
            record(&mut h, card, 103, SEPIA);
        } else {
            assert_eq!(card_shader(&h), before, "opening the editor changes nothing");
            assert!(h.query_by_label_contains("Your changes are kept").is_none(), "nothing was changed");
            press(&mut h, "Use the answer");
        }
        assert_eq!(card_shader(&h).params.first().map(|param| param.name.clone()).as_deref(), Some("tone"));
        assert_eq!(draft(&h), card_shader(&h).source);
        assert!(h.query_by_label("Use the answer").is_none());
    }
}

/// Nothing in the editor moves by itself, also with a message, a table and an answer to wait for.
#[test]
fn an_untouched_shader_editor_asks_for_no_frame() {
    let (mut h, _) = opened();
    type_into(&mut h, "WGSL source", "oops");
    h.ctx.memory_mut(|memory| memory.stop_text_input());
    for motion in ["full", "less"] {
        h.state_mut().session.dispatch("view.motion.set", &json!({"motion": motion})).unwrap();
        h.hover_at(Pos2::new(1.0, 1.0));
        super::appearance::tests::assert_still(&mut h, motion);
    }
}

/// In windows down to the smallest there is, every field and button has a name and can be reached, and a
/// parameter keeps all its fields.
#[test]
fn the_shader_editor_keeps_its_fields_in_a_small_window() {
    for size in [Vec2::new(1440.0, 900.0), Vec2::new(640.0, 400.0), Vec2::new(320.0, 200.0)] {
        let (mut h, _runs) = open(scene());
        let fields = card_shader(&h).params.len();
        assert!(fields > 0);
        h.set_size(size);
        h.run_steps(12);
        assert_eq!(crate::a11y_check::unnamed_controls(&h), Vec::<String>::new(), "{size:?}");
        let window = h.ctx.content_rect();
        for name in ["Name", "Label", "Min", "Max", "Default", "Remove"] {
            let shown: Vec<egui::Rect> = h.query_all_by_label(name).map(|node| node.rect()).collect();
            assert_eq!(shown.len(), fields, "{name} in {size:?}");
            assert!(shown.iter().all(|rect| rect.left() >= window.left() && rect.right() <= window.right()), "{name} in {size:?}: {shown:?}");
        }
        for name in ["Apply", "Revert", "Write with a model", "Add parameter"] {
            h.get_by_role_and_label(Role::Button, name).scroll_to_me();
            h.run_steps(12);
            let rect = h.get_by_role_and_label(Role::Button, name).rect();
            assert!(window.contains_rect(rect), "{name} in {size:?}: {rect:?}");
        }
    }
}

/// What is wrong stands in sight under the code, also in a low window, and above the buttons.
#[test]
fn what_is_wrong_is_in_sight_in_a_low_window() {
    for size in [Vec2::new(1000.0, 700.0), Vec2::new(640.0, 400.0)] {
        let (mut h, _runs) = open(scene_sized(None, size));
        let editor = h.state_mut().shader_editor.as_mut().unwrap();
        editor.draft.source.push_str("oops");
        editor.recheck();
        let message = editor.message().unwrap();
        h.run_steps(6);
        let (code, said) = (h.get_by_label("WGSL source").rect(), h.get_by_label(&message).rect());
        let (apply, window) = (h.get_by_role_and_label(Role::Button, "Apply").rect(), h.ctx.content_rect());
        let first_line = said.top() + crate::type_roles::Role::Hint.line_height();
        assert!(window.contains_rect(apply) && code.top() < said.top() && first_line <= apply.top(), "{size:?}: {said:?} above {apply:?}");
    }
}

/// Pictures of the editor: `NODECRAFT_SHOTS=/abs/folder … nextest run --run-ignored only -E 'test(pictures_of_the_shader_editor)'`.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_shader_editor() {
    use super::appearance::look_tests::{save_both, shell};
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    let folder = std::path::Path::new(&folder);
    for (at, size) in [("1440", Vec2::new(1440.0, 900.0)), ("640", Vec2::new(640.0, 400.0)), ("320", Vec2::new(320.0, 200.0))] {
        let library = nodecraft_engine::library::MemoryLibrary::default();
        let app = scene_with(Some(&library)).0.into_state();
        let mut h = shell(app, size, crate::theme::ThemeKind::Dark);
        h.run_steps(4);
        h.state_mut().open_shader_editor(SHADER);
        h.run_steps(20);
        save_both(&mut h, folder, &format!("shader-{at}"));
        let editor = h.state_mut().shader_editor.as_mut().unwrap();
        editor.draft.source.push_str("oops");
        editor.recheck();
        editor.request = "Warm it up towards the horizon".into();
        editor.offered = Some(SHADER);
        h.run_steps(4);
        save_both(&mut h, folder, &format!("shader-{at}-wrong"));
    }
}
