use super::*;
use crate::workflow::{ApiWorkflow, Conversion};
use crate::{ExposedKind, InputRole, NodeCatalog, discover, fixtures};
use serde_json::json;

fn catalog() -> NodeCatalog {
    let (catalog, skipped) = NodeCatalog::parse(fixtures::DYNAMIC_INFO.as_bytes()).unwrap();
    assert!(skipped.is_empty());
    catalog
}

fn api(nodes: Value) -> ApiWorkflow {
    ApiWorkflow::parse(&serde_json::to_vec(&nodes).unwrap(), None).unwrap()
}

/// What `check` says about `inputs` on a node of `class`, with an image, a text and a mask-less
/// resize to wire from.
fn problems(class: &str, inputs: Value) -> Vec<String> {
    let wf = api(json!({
        "1": {"class_type": "MakeImage", "inputs": {"width": 8}},
        "2": {"class_type": "MakeText", "inputs": {"value": "x"}},
        "3": {"class_type": "Resize", "inputs": {"input": ["1", 0], "resize_type": "by factor", "resize_type.factor": 2, "method": "area"}},
        "9": {"class_type": class, "inputs": inputs}
    }));
    let report = wf.check(&catalog());
    assert!(report.missing_nodes.is_empty());
    report.problems.into_iter().map(|p| format!("{}.{}: {}", p.node, p.input, p.message)).collect()
}

fn convert(node: Value, links: Value) -> Conversion {
    let ui = json!({"nodes": [
        {"id": 1, "type": "MakeImage", "outputs": [{"type": "IMAGE", "links": [1, 2]}], "widgets_values": [64]},
        node
    ], "links": links});
    ApiWorkflow::convert(&serde_json::to_vec(&ui).unwrap(), Some(&catalog())).unwrap()
}

fn json_inputs(conversion: &Conversion) -> Value {
    conversion.workflow.to_json().unwrap()["9"]["inputs"].clone()
}

#[test]
fn a_workflow_the_server_runs_passes_the_check() {
    let none: Vec<String> = Vec::new();
    assert_eq!(problems("Resize", json!({"input": ["1", 0], "resize_type": "by factor", "resize_type.factor": 0.5, "method": "area"})), none);
    assert_eq!(problems("Batch", json!({"images.image0": ["1", 0], "images.image1": ["3", 0]})), none, "a followed type fits an image input");
    assert_eq!(problems("Switch", json!({"on": true, "on_true": ["1", 0], "on_false": ["2", 0]})), none);
    assert_eq!(problems("Switch", json!({"on": true, "on_true": "a primitive's value"})), none);
    assert_eq!(problems("Format", json!({"text": "{a}{b}", "values.a": ["2", 0], "values.b": 4})), none);
    assert_eq!(problems("Format", json!({"text": "plain"})), none, "a growing input with no minimum may be empty");
    assert_eq!(problems("Loras", json!({"seed": 1, "loras.0.name": "x", "loras.0.strength": 1, "loras.1.name": "y", "loras.1.strength": 0.5})), none);
    assert_eq!(problems("Encode", json!({"images": ["1", 0], "prefix": "p", "format": "video", "format.codec": "h264", "format.codec.crf": 20})), none);
    let pad = json!({"image": ["1", 0], "colour": "#ff0000", "boxes": {"__value__": []}, "view": {"camera": 1}, "future.part0": 3});
    assert_eq!(problems("Pad", pad), none, "types only the server understands are left to it");
}

#[test]
fn what_the_server_would_refuse_is_still_reported() {
    let resize = |extra: Value| {
        let mut inputs = json!({"input": ["1", 0], "method": "area"});
        inputs.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        problems("Resize", inputs)
    };
    assert_eq!(resize(json!({})), ["9.resize_type: required input is not set"]);
    assert_eq!(resize(json!({"resize_type": "sideways"})), ["9.resize_type: the selected option is not available on this server"]);
    assert_eq!(resize(json!({"resize_type": "by factor"})), ["9.resize_type.factor: required input is not set"]);
    assert_eq!(resize(json!({"resize_type": "by factor", "resize_type.factor": 99})), ["9.resize_type.factor: 99 is above the maximum 8"]);
    assert_eq!(resize(json!({"resize_type": "like", "resize_type.other": ["2", 0]})), ["9.resize_type.other: expects IMAGE but is connected to STRING"]);
    assert_eq!(
        problems("Resize", json!({"input": ["2", 0], "resize_type": "to width", "resize_type.width": 8, "method": "area"})),
        ["9.input: expects IMAGE,MASK but is connected to STRING"]
    );
    assert_eq!(problems("Batch", json!({})), ["9.images.image0: required input is not set"]);
    assert_eq!(problems("Batch", json!({"images.image1": ["1", 0]})), ["9.images.image0: required input is not set"]);
    assert_eq!(problems("Batch", json!({"images.image0": "x"})), ["9.images.image0: this input takes a connection, not a value"]);
    assert_eq!(problems("Loras", json!({"seed": 1})), ["9.loras.0.name: required input is not set", "9.loras.0.strength: required input is not set"]);
    assert_eq!(problems("Encode", json!({"images": ["1", 0], "prefix": "p", "format": "video"})), ["9.format.codec: required input is not set"]);
}

#[test]
fn ui_values_line_up_past_a_dynamic_choice() {
    let wires = json!([[1, 1, 0, 9, 0, "IMAGE"]]);
    let node = |rest: Value| {
        let mut node = json!({"id": 9, "type": "Resize", "inputs": [{"name": "input", "type": "IMAGE,MASK", "link": 1}]});
        node.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
        node
    };
    let expected = json!({"input": ["1", 0], "resize_type": "to size", "resize_type.width": 512, "resize_type.height": 300, "resize_type.crop": "center", "method": "lanczos"});
    let by_position = convert(node(json!({"widgets_values": ["to size", 512, 300, "center", "lanczos"]})), wires.clone());
    assert_eq!(json_inputs(&by_position), expected);
    assert!(by_position.warnings.is_empty(), "{:?}", by_position.warnings);
    assert!(by_position.workflow.check(&catalog()).is_ok());

    // Newer editors also save the values by name; an editor-only widget among them doesn't count.
    let named =
        json!({"resize_type": "to size", "resize_type.width": 512, "resize_type.height": 300, "resize_type.crop": "center", "preview": 1, "method": "lanczos"});
    let by_name = convert(node(json!({"widgets_values": ["to size", 512, 300, "center", 1, "lanczos"], "widgets_values_named": named})), wires);
    assert_eq!(json_inputs(&by_name), expected);
    assert!(by_name.warnings.is_empty(), "{:?}", by_name.warnings);
}

#[test]
fn ui_growing_inputs_rows_and_nested_choices_convert() {
    let batch = json!({"id": 9, "type": "Batch", "inputs": [
        {"name": "images", "type": "COMFY_AUTOGROW_V3", "link": null},
        {"name": "images.image0", "type": "IMAGE", "link": 1}, {"name": "images.image1", "type": "IMAGE", "link": 2}, {"name": "images.image2", "type": "IMAGE", "link": null}]});
    let conversion = convert(batch, json!([[1, 1, 0, 9, 1, "IMAGE"], [2, 1, 0, 9, 2, "IMAGE"]]));
    assert_eq!(json_inputs(&conversion), json!({"images.image0": ["1", 0], "images.image1": ["1", 0]}));

    let conversion = convert(json!({"id": 9, "type": "Loras", "widgets_values": [2, "x", 1.0, "y", 0.5, 7, "randomize"]}), json!([]));
    let rows = json!({"loras.0.name": "x", "loras.0.strength": 1.0, "loras.1.name": "y", "loras.1.strength": 0.5, "seed": 7});
    assert_eq!(json_inputs(&conversion), rows);
    assert_eq!(conversion.controls.get(&("9".into(), "seed".into())).map(String::as_str), Some("randomize"));
    assert!(conversion.warnings.is_empty(), "{:?}", conversion.warnings);

    let named = r#"{"nodes": [{"id": 9, "type": "Loras", "widgets_values": [1, "x", 1.0, 7, "increment"],
        "widgets_values_named": {"loras": 1, "loras.0.name": "x", "loras.0.strength": 1.0, "seed": 7, "control_after_generate#1": "increment"}}], "links": []}"#;
    let conversion = ApiWorkflow::convert(named.as_bytes(), Some(&catalog())).unwrap();
    assert_eq!(json_inputs(&conversion), json!({"loras.0.name": "x", "loras.0.strength": 1.0, "seed": 7}));
    assert_eq!(conversion.controls.get(&("9".into(), "seed".into())).map(String::as_str), Some("increment"), "a numbered mode belongs to the input before it");

    let encode = json!({"id": 9, "type": "Encode", "inputs": [{"name": "images", "type": "IMAGE", "link": 1}], "widgets_values": ["p", "video", "h264", 20.0]});
    let conversion = convert(encode, json!([[1, 1, 0, 9, 0, "IMAGE"]]));
    assert_eq!(json_inputs(&conversion), json!({"images": ["1", 0], "prefix": "p", "format": "video", "format.codec": "h264", "format.codec.crf": 20.0}));
}

#[test]
fn ui_lists_are_wrapped_empty_values_left_out_and_primitives_sent_as_values() {
    let pad = json!({"id": 9, "type": "Pad", "inputs": [{"name": "image", "type": "IMAGE", "link": 1}, {"name": "view", "type": "VIEW_3D", "widget": {"name": "view"}, "link": null}],
        "widgets_values": ["#112233", [1, 2], null]});
    let conversion = convert(pad, json!([[1, 1, 0, 9, 0, "IMAGE"]]));
    assert_eq!(
        json_inputs(&conversion),
        json!({"image": ["1", 0], "colour": "#112233", "boxes": {"__value__": [1, 2]}}),
        "a bare list would read as a connection"
    );
    assert!(conversion.warnings.is_empty(), "{:?}", conversion.warnings);

    let ui = json!({"nodes": [
        {"id": 5, "type": "PrimitiveNode", "outputs": [{"type": "INT", "links": [1, 2]}], "widgets_values": [3, "fixed"]},
        {"id": 9, "type": "Format", "inputs": [{"name": "values.a", "type": "*", "link": 1}], "widgets_values": ["{a}"]},
        {"id": 8, "type": "Switch", "inputs": [{"name": "on_true", "type": "*", "link": 2}], "widgets_values": [true]}
    ], "links": [[1, 5, 0, 9, 0, "INT"], [2, 5, 0, 8, 0, "INT"]]});
    let conversion = ApiWorkflow::convert(&serde_json::to_vec(&ui).unwrap(), Some(&catalog())).unwrap();
    assert_eq!(json_inputs(&conversion), json!({"text": "{a}", "values.a": 3}));
    assert_eq!(conversion.workflow.to_json().unwrap()["8"]["inputs"], json!({"on": true, "on_true": 3}));
    assert!(conversion.workflow.check(&catalog()).is_ok(), "{:?}", conversion.workflow.check(&catalog()));
}

/// Custom nodes give optional sockets a default. The editor saves no value for a socket, so the
/// values after it stay with their own inputs, wired or not.
#[test]
fn a_socket_with_a_default_takes_no_saved_value() {
    for default in ["null", "0", "\"none\""] {
        let info = format!(
            r#"{{"N": {{"input": {{"required": {{"a": ["INT", {{}}], "mask": ["MASK", {{"default": {default}}}], "b": ["INT", {{}}], "c": ["INT", {{}}]}}}},
                "output": ["MASK"], "output_node": true}}}}"#
        );
        let catalog = NodeCatalog::parse(info.as_bytes()).unwrap().0;
        for link in [json!(null), json!(1)] {
            let ui = json!({"nodes": [
                {"id": 1, "type": "N", "outputs": [{"type": "MASK", "links": [1]}], "inputs": [{"name": "mask", "type": "MASK", "link": null}], "widgets_values": [1, 2, 3]},
                {"id": 9, "type": "N", "inputs": [{"name": "mask", "type": "MASK", "link": link}], "widgets_values": [10, 20, 30]}
            ], "links": [[1, 1, 0, 9, 0, "MASK"]]});
            let conversion = ApiWorkflow::convert(&serde_json::to_vec(&ui).unwrap(), Some(&catalog)).unwrap();
            let mut expected = json!({"a": 10, "b": 20, "c": 30});
            if !link.is_null() {
                expected["mask"] = json!(["1", 0]);
            }
            assert_eq!(json_inputs(&conversion), expected, "default {default}, link {link}");
            assert!(conversion.warnings.is_empty(), "{:?}", conversion.warnings);
        }
    }
}

#[test]
fn a_bypassed_node_passes_on_an_input_that_takes_several_types() {
    let ui = json!({"nodes": [
        {"id": 1, "type": "MakeImage", "outputs": [{"type": "IMAGE", "links": [1]}], "widgets_values": [64]},
        {"id": 2, "type": "Resize", "mode": 4, "inputs": [{"name": "resize_type.width", "type": "INT", "widget": {"name": "resize_type.width"}, "link": null}, {"name": "input", "type": "IMAGE,MASK", "link": 1}],
         "outputs": [{"type": "IMAGE", "links": [2]}], "widgets_values": ["to width", 8, "area"]},
        {"id": 9, "type": "Encode", "inputs": [{"name": "images", "type": "IMAGE", "link": 2}], "widgets_values": ["p", "auto"]}
    ], "links": [[1, 1, 0, 2, 1, "IMAGE"], [2, 2, 0, 9, 0, "IMAGE"]]});
    let conversion = ApiWorkflow::convert(&serde_json::to_vec(&ui).unwrap(), Some(&catalog())).unwrap();
    assert_eq!(json_inputs(&conversion), json!({"images": ["1", 0], "prefix": "p", "format": "auto"}));
}

#[test]
fn choosing_another_option_swaps_its_inputs() {
    let c = catalog();
    let mut wf = api(json!({
        "1": {"class_type": "MakeImage", "inputs": {"width": 8}},
        "9": {"class_type": "Resize", "inputs": {"input": ["1", 0], "resize_type": "to size", "resize_type.width": 99, "resize_type.height": 5, "resize_type.crop": "none", "method": "area"}}
    }));
    wf.set_input(&c, "9", "resize_type.height", json!(6)).unwrap();
    assert!(wf.set_input(&c, "9", "resize_type.factor", json!(2)).is_err(), "not part of this choice");
    assert!(wf.set_input(&c, "9", "resize_type", json!("sideways")).is_err());
    let values = [("9", "resize_type.width", json!(100)), ("9", "resize_type.factor", json!(3)), ("9", "resize_type", json!("to width"))];
    wf.set_inputs(&c, values).unwrap();
    assert_eq!(
        wf.to_json().unwrap()["9"]["inputs"],
        json!({"input": ["1", 0], "resize_type": "to width", "resize_type.width": 100, "method": "area"}),
        "the choice is set first, a value for another choice left out"
    );
    wf.set_input(&c, "9", "resize_type", json!("to size")).unwrap();
    let inputs = wf.to_json().unwrap()["9"]["inputs"].clone();
    assert_eq!((&inputs["resize_type.width"], &inputs["resize_type.height"], &inputs["resize_type.crop"]), (&json!(100), &json!(256), &json!("center")));
    assert!(wf.check(&c).is_ok());
    assert!(wf.set_inputs(&c, [("9", "resize_type.nope", json!(1))]).is_err(), "an input no choice has is an error");
}

#[test]
fn defaults_follow_the_first_choice() {
    let c = catalog();
    let spec = c.get("Resize").unwrap().input("resize_type").unwrap();
    let defaults: Vec<(String, Value)> = spec.defaults().unwrap();
    let expected =
        [("resize_type", json!("to size")), ("resize_type.crop", json!("center")), ("resize_type.height", json!(256)), ("resize_type.width", json!(512))];
    assert_eq!(defaults, expected.map(|(name, value)| (name.to_owned(), value)));
    assert!(c.get("Batch").unwrap().input("images").unwrap().defaults().is_none());
}

#[test]
fn dynamic_inputs_can_be_exposed() {
    let wf = api(json!({
        "1": {"class_type": "MakeImage", "inputs": {"width": 8}},
        "2": {"class_type": "Resize", "inputs": {"input": ["1", 0], "resize_type": "to size", "resize_type.width": 99, "resize_type.height": 5, "resize_type.crop": "none", "method": "area"}},
        "3": {"class_type": "Loras", "inputs": {"seed": 1, "loras.0.name": "x", "loras.0.strength": 1, "loras.1.name": "y", "loras.1.strength": 1}}
    }));
    let exposed = discover(&wf, &catalog()).unwrap();
    let names: Vec<_> = exposed.inputs.iter().filter(|i| i.node != "1").map(|i| (i.input.as_str(), i.label.as_str(), i.role)).collect();
    assert_eq!(
        names,
        [
            ("resize_type", "Resize · resize_type", InputRole::Other),
            ("resize_type.width", "Resize · width", InputRole::Width),
            ("resize_type.height", "Resize · height", InputRole::Height),
            ("resize_type.crop", "Resize · crop", InputRole::Other),
            ("method", "Resize · method", InputRole::Other),
            ("loras.0.name", "Loras · loras.0.name", InputRole::Other),
            ("loras.0.strength", "Loras · loras.0.strength", InputRole::Other),
            ("loras.1.name", "Loras · loras.1.name", InputRole::Other),
            ("loras.1.strength", "Loras · loras.1.strength", InputRole::Other),
            ("seed", "Loras · seed", InputRole::Seed),
        ]
    );
    let choice = exposed.inputs.iter().find(|i| i.input == "resize_type").unwrap();
    assert_eq!(choice.kind, ExposedKind::Choice { options: ["to size", "by factor", "to width", "like"].map(String::from).to_vec() });
}

#[test]
fn hostile_dynamic_descriptions_and_values_are_bounded() {
    let huge = format!(
        r#"{{"N": {{"input": {{"required": {{
            "grow": ["COMFY_AUTOGROW_V3", {{"template": {{"input": {{"required": {{"x": ["IMAGE"]}}}}, "prefix": "", "min": {max}}}}}],
            "rows": ["COMFY_DYNAMICGROUP_V3", {{"min": {max}, "max": {max}, "template": {{"required": {{"x": ["INT", {{}}]}}}}}}],
            "odd": ["COMFY_DYNAMICCOMBO_V3", {{"options": [5, {{"key": []}}, {{"key": "k", "inputs": 7}}]}}],
            "two": ["COMFY_AUTOGROW_V3", {{"template": {{"input": {{"required": {{"x": ["IMAGE"], "y": ["IMAGE"]}}}}}}}}],
            "none": ["COMFY_AUTOGROW_V3"]
        }}}}, "output": ["COMFY_MATCHTYPE_V3", 5]}}}}"#,
        max = u64::MAX
    );
    let (c, _) = NodeCatalog::parse(huge.as_bytes()).unwrap();
    let info = c.get("N").unwrap();
    assert!(info.active(&BTreeMap::new()).len() <= 2 * MAX_GROWN + 5);
    let wf = api(
        json!({"1": {"class_type": "N", "inputs": {"grow.": 1, "grow..": 1, "rows.007.x": 1, "rows.-1.x": 2, "rows.99999999999999999999999.x": 1, "odd": "k", "odd.": 1}}}),
    );
    let _ = wf.check(&c);
    let _ = discover(&wf, &c).unwrap();
    let ui =
        json!({"nodes": [{"id": 1, "type": "N", "widgets_values": [u64::MAX, 1, 2, 3], "widgets_values_named": {"rows": u64::MAX, "odd": 5}}], "links": []});
    assert!(ApiWorkflow::convert(&serde_json::to_vec(&ui).unwrap(), Some(&c)).is_ok());

    // As deep as the JSON parser allows: walked without overflowing or repeating work per level.
    let mut inputs = r#"{"required": {"n": ["INT", {}]}}"#.to_owned();
    for _ in 0..18 {
        inputs = format!(
            r#"{{"required": {{"d": ["COMFY_DYNAMICCOMBO_V3", {{"options": [{{"key": "a", "inputs": {inputs}}}, {{"key": "b", "inputs": {{}}}}]}}]}}}}"#
        );
    }
    let deep = format!(r#"{{"N": {{"input": {inputs}, "output": []}}}}"#);
    let (c, skipped) = NodeCatalog::parse(deep.as_bytes()).unwrap();
    assert!(skipped.is_empty());
    let mut names = Vec::new();
    let mut name = "d".to_owned();
    for _ in 0..18 {
        names.push((name.clone(), InputValue::Value(json!("a"))));
        name.push_str(".d");
    }
    let values: Inputs = names.into_iter().collect();
    assert_eq!(c.get("N").unwrap().active(&values).len(), 19);
    assert_eq!(c.get("N").unwrap().lookup(&BTreeMap::new(), &name.replace(".d", ".x")), Lookup::Unknown);
}

/// Rows in rows multiply: each level is within its own limit, but not all of them together.
#[test]
fn nested_rows_are_bounded_as_a_whole() {
    let nested = |levels: usize, leaf: &str| {
        let mut inputs = leaf.to_owned();
        for _ in 0..levels {
            inputs = format!(r#"{{"required": {{"rows": ["COMFY_DYNAMICGROUP_V3", {{"min": 1024, "template": {inputs}}}]}}}}"#);
        }
        let (catalog, _) = NodeCatalog::parse(format!(r#"{{"N": {{"input": {inputs}, "output": []}}}}"#).as_bytes()).unwrap();
        catalog
    };
    let two = nested(2, r#"{"required": {"x": ["INT", {}]}}"#);
    assert!(two.get("N").unwrap().active(&BTreeMap::new()).len() <= MAX_ACTIVE);
    // Rows without an input of their own count too.
    assert!(nested(6, "{}").get("N").unwrap().active(&BTreeMap::new()).is_empty());
    let wf = api(json!({"1": {"class_type": "N", "inputs": {}}}));
    let _ = wf.check(&nested(6, r#"{"required": {"x": ["INT", {}]}}"#));
}
