use super::*;
use egui_kittest::{Harness, kittest::Queryable};
const C: CanvasId = CanvasId::from_bytes([9; 16]);
const N: NodeId = NodeId::from_bytes([9; 16]);
const INFO: &str = r#"{
 "LoadImage":{"input":{"required":{"image":[["example.png"],{"image_upload":true}]}},"output":["IMAGE"]},
 "CLIPTextEncode":{"input":{"required":{"text":["STRING",{"multiline":true}],"strength":["FLOAT",{"min":0.0,"max":1.0,"default":0.5}]}},"output":["CONDITIONING"]},
 "SaveImage":{"input":{"required":{"images":["IMAGE",{}],"filename_prefix":["STRING",{}]}},"output":[],"output_node":true}
}"#;
fn app() -> NodeCraftApp {
    let mut app = super::super::comfy_workflow9_tests::app();
    nodecraft_engine::comfy_workflow_cmds::finish(
        &mut app.session,
        1,
        Ok(std::sync::Arc::new(nodecraft_engine::comfy_workflow_cmds::NodeCatalog::parse(INFO.as_bytes()).unwrap().0).into()),
    );
    app.open_comfy_mapping(N);
    app
}
#[test]
fn mapping947_real_checkbox_apply_and_undo_change_an_existing_card_without_reimport() {
    let mut h = Harness::builder().with_size(egui::Vec2::new(1100.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app());
    h.run();
    assert!(h.query_by_label("Workflow fields").is_some());
    crate::app::panel_check::check_open_panels(&h, "Workflow fields");
    h.get_by_label("Show 2.strength").click();
    h.run();
    crate::app::tests::click_shown(&mut h, egui::accesskit::Role::Button, "Apply fields");
    assert!(h.state().comfy_mapping.is_none());
    let node = &h.state().session.document().canvases()[&C].nodes()[&N];
    assert!(comfy_workflow::mapping(node).unwrap().params.iter().any(|p| p.node == "2" && p.input == "strength"));
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    let node = &h.state().session.document().canvases()[&C].nodes()[&N];
    assert!(!comfy_workflow::mapping(node).unwrap().params.iter().any(|p| p.input == "strength"));
}
#[test]
fn mapping947_cancel_keeps_document_and_missing_catalog_has_a_clear_action() {
    let app = app();
    let before = app.session.document().clone();
    let mut h = Harness::builder().with_size(egui::Vec2::new(1100.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    h.get_by_label("Show 2.strength").click();
    h.run();
    h.get_by_label("Cancel").click();
    h.run();
    assert_eq!(*h.state().session.document(), before);
    let mut app = super::super::comfy_workflow9_tests::app();
    app.open_comfy_mapping(N);
    let mut h = Harness::builder().with_size(egui::Vec2::new(800.0, 650.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    assert!(h.query_by_label("Read server nodes").is_some());
    assert!(h.state().comfy_mapping.as_ref().unwrap().fields.is_none());
}

#[test]
fn mapping947_real_reorder_rename_and_document_replacement_keep_the_editor_bound_to_its_card() {
    use egui::accesskit::Role;
    for (theme, width) in [(crate::theme::ThemeKind::Dark, 1100.0), (crate::theme::ThemeKind::Light, 800.0)] {
        let mut state = app();
        state.theme = theme;
        let mut h = Harness::builder().with_size(egui::Vec2::new(width, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), state);
        crate::theme::apply(&h.ctx, theme);
        h.run();
        h.get_by_label("Show 2.strength").click();
        h.run();
        h.get_by_label("Move 2.strength up").click();
        h.run();
        h.get_by_label("Results").click();
        h.run();
        h.get_by_role_and_label(Role::TextInput, "Image list port").click();
        h.run();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run();
        h.get_by_role_and_label(Role::TextInput, "Image list port").type_text("textures");
        h.run();
        h.get_by_label("Apply fields").click();
        h.run();
        let node = &h.state().session.document().canvases()[&C].nodes()[&N];
        let mapping = comfy_workflow::mapping(node).unwrap();
        assert_eq!(mapping.params.first().unwrap().input, "strength");
        assert_eq!(node.outputs[0].name, "textures");
        h.state_mut().open_comfy_mapping(N);
        h.run();
        let replacement = Session::new(h.state().session.document().clone()).unwrap();
        h.state_mut().session = replacement;
        h.run();
        assert!(h.state().comfy_mapping.is_none(), "opening the same ids as a new document closes an old draft");
    }
}
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_workflow_fields() {
    use egui::accesskit::Role;
    crate::app::appearance::look_tests::at_every_size("workflow-fields", app, (Role::CheckBox, "Show 2.strength"), |h| h.run_steps(20));
    let unread = || {
        let mut app = super::super::comfy_workflow9_tests::app();
        app.open_comfy_mapping(N);
        app
    };
    crate::app::appearance::look_tests::at_every_size("workflow-fields-unread", unread, (Role::Button, "Read server nodes"), |h| h.run_steps(20));
}

/// #1116: Workflow fields is a tool, a floating panel kept in the panel area at 640 × 400;
/// Escape closes it without saving and doesn't also clear the canvas selection.
#[test]
fn dialogs1116_workflow_fields_is_a_panel_on_screen_and_escape_closes_only_it() {
    let mut app = app();
    app.selection.only(N);
    let before = app.session.document().clone();
    let mut h = Harness::builder().with_size(egui::Vec2::new(640.0, 400.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run_steps(6);
    assert!(h.query_by_label("Choose what appears on this card.").is_some());
    crate::app::panel_check::check_open_panels(&h, "Workflow fields at 640 × 400");
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.state().comfy_mapping.is_none());
    assert_eq!(*h.state().session.document(), before);
    assert!(h.state().selection.nodes().contains(&N), "Escape closed the panel without reaching the canvas");
}

/// In a narrow window, with the server's nodes unread, every button is on the panel: what helps stands
/// with the error, the answers in the footer.
#[test]
fn a_narrow_panel_keeps_every_button_in_reach() {
    let mut app = super::super::comfy_workflow9_tests::app();
    app.open_comfy_mapping(N);
    let mut h = Harness::builder().with_size(egui::Vec2::new(400.0, 700.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run_steps(6);
    crate::app::panel_check::check_open_panels(&h, "Workflow fields at 400 wide");
    let place = |name: &str| h.get_by_role_and_label(egui::accesskit::Role::Button, name).rect();
    let answers = ["Apply fields", "Cancel", "Reload fields"].map(place);
    let read = place("Read server nodes");
    for (rect, next) in answers.iter().zip(answers.iter().skip(1)) {
        assert!(next.right() < rect.left() && next.center().y == rect.center().y, "{answers:?}");
    }
    assert!(answers.iter().all(|rect| read.bottom() < rect.top()), "{read:?} {answers:?}");
    assert!(h.ctx.content_rect().contains_rect(answers[2]), "{answers:?}");
}
