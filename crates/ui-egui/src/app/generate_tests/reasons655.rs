use super::*;

const IMAGE: NodeId = NodeId::from_bytes([65; 16]);

fn missing_image() -> Harness<'static, NodeCraftApp> {
    let (mut h, _) = scene("mock-square");
    h.state_mut().session.dispatch("node.create", &json!({"canvas": C, "id": IMAGE, "kind": "source.image", "pos": {"x": 500, "y": 120}})).unwrap();
    h.state_mut().request_run(IMAGE, super::super::generate::RunKind::Generate).unwrap();
    h.run();
    h
}

#[test]
fn the_run_confirmation_explains_a_missing_builtin_asset() {
    let h = missing_image();
    assert!(h.query_by_label_contains("Image needs a value").is_some(), "the built-in validation explanation is visible");
    assert!(h.query_by_label_contains("check the card's parameters, connections and installed kind").is_none());
}

/// Every reason is said of its card by name and in words, not by an id and a code (#1258).
#[test]
fn what_blocks_a_run_is_named_in_the_window() {
    let h = missing_image();
    let id = IMAGE.to_string();
    assert!(h.query_by_label("“Image”: Image needs a value.").is_some());
    assert!(h.query_by_label_contains(&id).is_none() && h.query_by_label_contains("node").is_none());
    let line = |reason: &str| h.state().block_lines(&[reason.to_owned()]).remove(0);
    assert_eq!(line(&format!("node {id} [unsupported_inputs]: these inputs do not go together")), "“Image”: These inputs do not go together.");
    assert_eq!(line(&format!("node {id} [mask_reshaped]: fit them onto the new image first (mask.refit)")), "“Image”: Fit them onto the new image first.");
    let gone = NodeId::from_bytes([0x77; 16]);
    assert_eq!(line(&format!("node {gone} [input_unavailable]: an input has no result yet (node {id})")), "A card: An input has no result yet.");
    // What is about the run as a whole, and what was cut short or never had this shape.
    assert_eq!(line("[admission_limit]: run exceeds the limits"), "Run exceeds the limits.");
    assert_eq!(line("this run would cost 2.00 USD"), "This run would cost 2.00 USD.");
    for odd in ["node", "node ]: x", "node é [x]: y (node ", "]: ", ""] {
        line(odd);
    }
}

#[test]
#[ignore = "manual public-safe run-refusal capture; REASONS655_RENDER_PATH"]
fn reasons655_visual() {
    let app = missing_image().into_state();
    let mut h = Harness::builder().wgpu().with_size(Vec2::new(1200.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    h.render().unwrap().save(std::env::var_os("REASONS655_RENDER_PATH").unwrap()).unwrap();
}
