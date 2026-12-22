//! Workflows with subgraphs and group nodes. What ComfyUI makes of each file was checked against
//! its own API export; the files are written for these tests.
use crate::{ApiWorkflow, ComfyError, Conversion, InputValue, NodeCatalog};
use serde_json::{Value, json};

fn catalog() -> NodeCatalog {
    let info = json!({
        "Paint": {"input": {"required": {"width": ["INT", {"default": 512}], "height": ["INT", {"default": 512}]}}, "output": ["IMAGE"],
            "input_order": {"required": ["width", "height"]}},
        "Scale": {"input": {"required": {"image": ["IMAGE"], "method": [["near", "area"]], "by": ["FLOAT", {"default": 1.0}]}}, "output": ["IMAGE"],
            "input_order": {"required": ["image", "method", "by"]}},
        "Blend": {"input": {"required": {"image1": ["IMAGE"], "image2": ["IMAGE"], "amount": ["FLOAT", {"default": 0.5}]}}, "output": ["IMAGE"],
            "input_order": {"required": ["image1", "image2", "amount"]}},
        "Noise": {"input": {"required": {"seed": ["INT", {"control_after_generate": true}]}}, "output": ["IMAGE"]},
        "Save": {"input": {"required": {"images": ["IMAGE"], "prefix": ["STRING", {}]}}, "output": [], "output_node": true, "input_order": {"required": ["images", "prefix"]}}
    });
    NodeCatalog::parse(info.to_string().as_bytes()).unwrap().0
}

fn convert(workflow: &Value) -> Result<Conversion, ComfyError> {
    ApiWorkflow::convert(workflow.to_string().as_bytes(), Some(&catalog()))
}

/// The inputs of each node, by id.
fn inputs(conversion: &Conversion) -> Value {
    let api = conversion.workflow.to_json().unwrap();
    api.as_object().unwrap().iter().map(|(id, node)| (id.clone(), node["inputs"].clone())).collect::<serde_json::Map<_, _>>().into()
}

fn image(name: &str, link: Value) -> Value {
    json!({"name": name, "type": "IMAGE", "link": link})
}

fn out() -> Value {
    json!([{"name": "IMAGE", "type": "IMAGE", "links": [1]}])
}

/// `Paint` → subgraph `S` (`Scale`, whose `by` it shows as `size`) → `Save`. `outer` is merged
/// into the outer node.
fn scaled(outer: Value) -> Value {
    let mut node = json!({"id": 10, "type": "S", "inputs": [image("photo", json!(1))], "outputs": out()});
    node.as_object_mut().unwrap().extend(outer.as_object().unwrap().clone());
    json!({
        "nodes": [
            {"id": 1, "type": "Paint", "outputs": out(), "widgets_values": [64, 48]},
            node,
            {"id": 11, "type": "Save", "inputs": [image("images", json!(2))], "widgets_values": ["x"]}
        ],
        "links": [[1, 1, 0, 10, 0, "IMAGE"], [2, 10, 0, 11, 0, "IMAGE"]],
        "definitions": {"subgraphs": [{
            "id": "S", "name": "Scaler", "inputNode": {"id": -10}, "outputNode": {"id": -20},
            "inputs": [{"name": "photo", "type": "IMAGE"}, {"name": "size", "type": "FLOAT"}], "outputs": [{"name": "IMAGE", "type": "IMAGE"}],
            "nodes": [{"id": 3, "type": "Scale", "title": "Scale it", "outputs": out(), "widgets_values": ["near", 2.0],
                "inputs": [image("image", json!(1)), {"name": "by", "type": "FLOAT", "widget": {"name": "by"}, "link": 2}]}],
            // The same link ids as outside, meaning other links.
            "links": [{"id": 1, "origin_id": -10, "origin_slot": 0, "target_id": 3, "target_slot": 0, "type": "IMAGE"},
                {"id": 2, "origin_id": -10, "origin_slot": 1, "target_id": 3, "target_slot": 1, "type": "FLOAT"},
                {"id": 3, "origin_id": 3, "origin_slot": 0, "target_id": -20, "target_slot": 0, "type": "IMAGE"}]
        }]}
    })
}

#[test]
fn a_subgraph_is_replaced_by_what_is_inside_it() {
    let conversion = convert(&scaled(json!({}))).unwrap();
    assert_eq!(
        inputs(&conversion),
        json!({
            "1": {"width": 64, "height": 48},
            "10:3": {"image": ["1", 0], "method": "near", "by": 2.0},
            "11": {"images": ["10:3", 0], "prefix": "x"}
        })
    );
    assert_eq!(conversion.workflow.nodes["10:3"].title.as_deref(), Some("Scale it"));
    assert_eq!(conversion.workflow.ids(), ["1", "10:3", "11"], "in the order of the nodes that were replaced");
    assert!(conversion.warnings.is_empty(), "{:?}", conversion.warnings);
    assert!(conversion.workflow.check(&catalog()).is_ok());
}

/// Each way files have saved the values an outer node shows.
#[test]
fn values_set_on_the_outer_node_are_used() {
    let by = |outer: Value| {
        let conversion = convert(&scaled(outer)).unwrap();
        (inputs(&conversion)["10:3"].clone(), conversion.warnings)
    };
    let sent = |method: &str, by: f64| json!({"image": ["1", 0], "method": method, "by": by});
    assert_eq!(by(json!({"widgets_values": [3.0]})), (sent("near", 3.0), vec![]), "by position");
    assert_eq!(by(json!({"widgets_values": [3.0], "widgets_values_named": {"size": 4.0}})), (sent("near", 4.0), vec![]), "by name");
    assert_eq!(by(json!({"widgets_values_named": {"size": null}})), (sent("near", 2.0), vec![]), "an empty value is no value");
    let pairs = |pairs: Value, values: Value| by(json!({"properties": {"proxyWidgets": pairs}, "widgets_values": values}));
    assert_eq!(pairs(json!([["3", "method"], ["-1", "size"]]), json!(["area", 5.0])), (sent("area", 5.0), vec![]), "as pairs");
    assert_eq!(pairs(json!([["3", "method"]]), json!([6.0, "area"])), (sent("area", 6.0), vec![]), "its inputs, then pairs");
    let (used, warnings) = by(json!({"widgets_values": [1, 2, 3, 4]}));
    assert_eq!(used, sent("near", 2.0), "values that can't be placed are left alone");
    assert!(matches!(warnings.as_slice(), [w] if w.contains("node 10 (Scaler)") && w.contains("check its settings")), "{warnings:?}");

    // Wired from outside, the wire wins.
    let mut wired = scaled(json!({"widgets_values_named": {"size": 4.0}}));
    wired["nodes"][1]["inputs"] = json!([image("photo", json!(1)), {"name": "size", "type": "FLOAT", "widget": {"name": "size"}, "link": 5}]);
    wired["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": 20, "type": "PrimitiveNode", "outputs": [{"type": "FLOAT", "links": [5]}], "widgets_values": [7.5]}));
    wired["links"].as_array_mut().unwrap().push(json!([5, 20, 0, 10, 1, "FLOAT"]));
    assert_eq!(inputs(&convert(&wired).unwrap())["10:3"]["by"], 7.5);
}

/// Two uses of one subgraph, which holds another: each keeps its own values, two levels down.
#[test]
fn nested_subgraphs_are_placed_once_for_each_use() {
    let mut workflow = scaled(json!({"widgets_values": [3.0]}));
    let inner = workflow["definitions"]["subgraphs"][0].clone();
    let outer = json!({
        "id": "T", "name": "Twice", "inputs": [{"name": "photo"}, {"name": "size"}], "outputs": [{"name": "IMAGE"}],
        "nodes": [{"id": 4, "type": "S", "outputs": out(), "widgets_values": [9.0],
            "inputs": [image("photo", json!(1)), {"name": "size", "type": "FLOAT", "widget": {"name": "size"}, "link": 2}]}],
        "links": [{"id": 1, "origin_id": -10, "origin_slot": 0, "target_id": 4, "target_slot": 0},
            {"id": 2, "origin_id": -10, "origin_slot": 1, "target_id": 4, "target_slot": 1},
            {"id": 3, "origin_id": 4, "origin_slot": 0, "target_id": -20, "target_slot": 0}]
    });
    workflow["definitions"]["subgraphs"] = json!([outer, inner]);
    workflow["nodes"][1]["type"] = json!("T");
    // The second is fed by the first and has no value of its own.
    workflow["nodes"].as_array_mut().unwrap().push(json!({"id": 12, "type": "T", "inputs": [image("photo", json!(3))], "outputs": out()}));
    workflow["nodes"][2]["inputs"][0]["link"] = json!(4);
    workflow["links"].as_array_mut().unwrap().extend([json!([3, 10, 0, 12, 0, "IMAGE"]), json!([4, 12, 0, 11, 0, "IMAGE"])]);
    assert_eq!(
        inputs(&convert(&workflow).unwrap()),
        json!({
            "1": {"width": 64, "height": 48},
            "10:4:3": {"image": ["1", 0], "method": "near", "by": 3.0},
            "12:4:3": {"image": ["10:4:3", 0], "method": "near", "by": 9.0},
            "11": {"images": ["12:4:3", 0], "prefix": "x"}
        }),
        "a value comes from the outermost node that shows one"
    );
}

#[test]
fn a_bypassed_subgraph_passes_its_image_on_and_a_muted_one_doesnt() {
    let sent = |mode: i64| inputs(&convert(&scaled(json!({"mode": mode}))).unwrap());
    assert_eq!(sent(4), json!({"1": {"width": 64, "height": 48}, "11": {"images": ["1", 0], "prefix": "x"}}));
    assert_eq!(sent(2), json!({"1": {"width": 64, "height": 48}, "11": {"prefix": "x"}}));
}

/// The number shown on the outer node changes from run to run as the seed inside says.
#[test]
fn a_seed_shown_on_the_outer_node_keeps_its_mode() {
    let mut workflow = scaled(json!({"widgets_values": [1234], "inputs": []}));
    workflow["definitions"]["subgraphs"][0]["nodes"] = json!([{"id": 3, "type": "Noise", "outputs": out(), "widgets_values": [5, "randomize"],
        "inputs": [{"name": "seed", "type": "INT", "widget": {"name": "seed"}, "link": 2}]}]);
    let mode = |workflow: &Value| {
        let conversion = convert(workflow).unwrap();
        (inputs(&conversion)["10:3"]["seed"].clone(), conversion.controls.get(&("10:3".to_owned(), "seed".to_owned())).cloned())
    };
    assert_eq!(mode(&workflow), (json!(1234), Some("randomize".into())));
    workflow["nodes"][1]["properties"] = json!({"proxyWidgets": [["3", "seed"], ["3", "control_after_generate"]]});
    workflow["nodes"][1]["widgets_values"] = json!([77, "increment"]);
    workflow["definitions"]["subgraphs"][0]["nodes"][0]["inputs"] = json!([]);
    assert_eq!(mode(&workflow), (json!(77), Some("increment".into())), "an older file shows the mode too");
}

/// Variables are looked up in the subgraph, then around it.
#[test]
fn variables_belong_to_their_subgraph() {
    let mut workflow = scaled(json!({}));
    let get = |id: u64, name: &str, link: u64| json!({"id": id, "type": "GetNode", "outputs": [{"type": "IMAGE", "links": [link]}], "widgets_values": [name]});
    let inside = &mut workflow["definitions"]["subgraphs"][0];
    inside["nodes"][0]["inputs"][0]["link"] = json!(9);
    inside["nodes"].as_array_mut().unwrap().push(get(8, "photo", 9));
    inside["links"].as_array_mut().unwrap().push(json!({"id": 9, "origin_id": 8, "origin_slot": 0, "target_id": 3, "target_slot": 0}));
    let set = |id: u64, link: u64| json!({"id": id, "type": "SetNode", "inputs": [image("IMAGE", json!(link))], "widgets_values": ["photo"]});
    workflow["nodes"].as_array_mut().unwrap().push(set(7, 1));
    assert_eq!(inputs(&convert(&workflow).unwrap())["10:3"]["image"], json!(["1", 0]), "set outside");
    let inside = &mut workflow["definitions"]["subgraphs"][0];
    inside["nodes"].as_array_mut().unwrap().extend([json!({"id": 5, "type": "Paint", "outputs": out(), "widgets_values": [1, 1]}), set(6, 10)]);
    inside["links"].as_array_mut().unwrap().push(json!({"id": 10, "origin_id": 5, "origin_slot": 0, "target_id": 6, "target_slot": 0}));
    assert_eq!(inputs(&convert(&workflow).unwrap())["10:3"]["image"], json!(["10:5", 0]), "the nearer one");
}

/// `Scale` → `Blend` as a group node: `Blend`'s second image comes from outside.
fn grouped(config: Value, external: Value, outer: Value) -> Value {
    let mut node = json!({"id": 10, "type": "workflow>Mix", "outputs": out(), "inputs": [image("image", json!(1)), image("image2", json!(2))]});
    node.as_object_mut().unwrap().extend(outer.as_object().unwrap().clone());
    json!({
        "nodes": [
            {"id": 1, "type": "Paint", "outputs": out(), "widgets_values": [64, 48]},
            {"id": 2, "type": "Paint", "outputs": out(), "widgets_values": [32, 32]},
            node,
            {"id": 11, "type": "Save", "inputs": [image("images", json!(3))], "widgets_values": ["x"]}
        ],
        "links": [[1, 1, 0, 10, 0, "IMAGE"], [2, 2, 0, 10, 1, "IMAGE"], [3, 10, 0, 11, 0, "IMAGE"]],
        "extra": {"groupNodes": {"Mix": {
            "nodes": [
                {"id": -1, "index": 0, "type": "Scale", "inputs": [image("image", Value::Null)], "outputs": out(), "widgets_values": ["near", 1.0]},
                {"id": -1, "index": 1, "type": "Blend", "inputs": [image("image1", Value::Null), image("image2", Value::Null)], "outputs": out(), "widgets_values": [0.5]}
            ],
            "links": [[0, 0, 1, 0, 1, "IMAGE"]], "external": external, "config": config
        }}}
    })
}

#[test]
fn a_group_node_is_replaced_by_what_is_inside_it() {
    let sent = |config: Value, external: Value, outer: Value| {
        let conversion = convert(&grouped(config, external, outer)).unwrap();
        assert!(conversion.warnings.is_empty(), "{:?}", conversion.warnings);
        inputs(&conversion)
    };
    let expected = |method: &str, by: f64, amount: f64, saved: &str| {
        json!({
            "1": {"width": 64, "height": 48}, "2": {"width": 32, "height": 32},
            "10:0": {"image": ["1", 0], "method": method, "by": by},
            "10:1": {"image1": ["10:0", 0], "image2": ["2", 0], "amount": amount},
            "11": {"images": [saved, 0], "prefix": "x"}
        })
    };
    let none = || json!([]);
    assert_eq!(sent(json!({}), none(), json!({})), expected("near", 1.0, 0.5, "10:1"), "the group's own values");
    assert_eq!(sent(json!({}), none(), json!({"widgets_values": ["area", 2.0, 0.7]})), expected("area", 2.0, 0.7, "10:1"), "the outer node's");
    assert_eq!(sent(json!({}), json!([[0, 0, "IMAGE"]]), json!({})), expected("near", 1.0, 0.5, "10:0"), "an output wired both inside and out comes first");
    let renamed = json!({"1": {"input": {"image2": {"name": "backdrop"}}}});
    let inputs = json!({"inputs": [image("backdrop", json!(2)), image("image", json!(1))]});
    assert_eq!(sent(renamed, none(), inputs), expected("near", 1.0, 0.5, "10:1"), "inputs are found by name");
    let hidden = json!({"0": {"output": {"0": {"visible": true}}}, "1": {"output": {"0": {"visible": false}}}});
    assert_eq!(sent(hidden, none(), json!({})), expected("near", 1.0, 0.5, "10:0"), "outputs shown and hidden by hand");
}

/// A widget wired inside the group has no place in the outer node's list, and values that don't
/// line up are pointed out.
#[test]
fn a_group_nodes_values_are_dealt_out_in_order() {
    let mut workflow = grouped(json!({}), json!([]), json!({"inputs": [], "widgets_values": [9, "fixed", 33]}));
    workflow["extra"]["groupNodes"]["Mix"] = json!({
        "nodes": [{"type": "Noise", "outputs": out(), "widgets_values": [1, "randomize"]},
            {"type": "Paint", "outputs": out(), "widgets_values": [64, 48], "inputs": [{"name": "width", "type": "INT", "widget": {"name": "width"}, "link": null}]}],
        "links": [[0, 0, 1, 0, 1, "INT"]]
    });
    let conversion = convert(&workflow).unwrap();
    let sent = inputs(&conversion);
    assert_eq!((&sent["10:0"], &sent["10:1"]), (&json!({"seed": 9}), &json!({"width": ["10:0", 0], "height": 33})));
    assert_eq!(conversion.controls.get(&("10:0".to_owned(), "seed".to_owned())).map(String::as_str), Some("fixed"));
    assert!(conversion.warnings.is_empty(), "{:?}", conversion.warnings);
    workflow["nodes"][2]["widgets_values"] = json!([9, "fixed", 33, 34, 35]);
    let warnings = convert(&workflow).unwrap().warnings;
    assert!(matches!(warnings.as_slice(), [w] if w.contains("node 10 (Mix)")), "{warnings:?}");
}

#[test]
fn a_file_that_lacks_the_subgraphs_contents_says_so() {
    let mut workflow = scaled(json!({"type": "48e5a86f-f6c6-4791-b5aa-63637e359b4a"}));
    let said = |workflow: &Value| convert(workflow).unwrap_err().to_string();
    assert!(said(&workflow).contains("node 10 is a subgraph") && said(&workflow).contains("save it again"), "{}", said(&workflow));
    workflow["nodes"][1]["type"] = json!("workflow>Lost");
    assert!(said(&workflow).contains("group node"), "{}", said(&workflow));
    workflow["nodes"][1]["type"] = json!("FancyNode");
    assert_eq!(convert(&workflow).unwrap_err(), ComfyError::MissingNodes(vec!["FancyNode".into()]));
}

/// A subgraph that places `count` nodes of `class`.
fn repeating(id: &str, class: &str, count: usize) -> Value {
    let nodes: Vec<Value> = (0..count).map(|n| json!({"id": n, "type": class, "widgets_values": [1, 1]})).collect();
    json!({"id": id, "nodes": nodes, "links": [], "inputs": [], "outputs": []})
}

#[test]
fn hostile_subgraphs_are_refused_quickly() {
    let said = |subgraphs: Vec<Value>, first: &str| {
        let workflow = json!({"nodes": [{"id": 1, "type": first}], "links": [], "definitions": {"subgraphs": subgraphs}});
        convert(&workflow).unwrap_err().to_string()
    };
    assert!(said(vec![repeating("a", "b", 1), repeating("b", "a", 1)], "a").contains("contains itself"));
    let chain = |deep: usize, wide: usize| (0..deep).map(|n| repeating(&format!("s{n}"), &format!("s{}", n + 1), wide)).collect::<Vec<_>>();
    assert!(said(chain(40, 1), "s0").contains("nested more than"));
    // Doubled thirty times over: a billion nodes from a few lines.
    assert!(said(chain(30, 2), "s0").contains("10000 nodes"));
    // Few nodes, each a large copy.
    let mut large = repeating("s1", "Paint", 1);
    large["nodes"][0]["widgets_values"] = json!(["x".repeat(100_000), 1]);
    assert!(said(vec![repeating("s0", "s1", 5000), large], "s0").contains("unpack to more"));
    // Links alone count too.
    let mut links = repeating("s1", "Paint", 1);
    links["links"] = (0..2000).map(|n| json!([n, 1, 0, 2, 0, "IMAGE"])).collect();
    assert!(said(vec![repeating("s0", "s1", 5000), links], "s0").contains("unpack to more"));
    // An id that looks like one from inside a subgraph can't take its place.
    let mut clash = scaled(json!({}));
    clash["nodes"].as_array_mut().unwrap().push(json!({"id": "10:3", "type": "Paint"}));
    assert!(convert(&clash).unwrap_err().to_string().contains("two nodes are called 10:3"));
}

/// Thousands of nodes of one name, each with an input the group shows, are told apart in one pass.
#[test]
fn a_group_of_many_nodes_with_one_name_is_read_quickly() {
    let mut workflow = grouped(json!({}), json!([]), json!({"inputs": [image("Scale image 8000", json!(1))]}));
    let node = json!({"type": "Scale", "inputs": [image("image", Value::Null)], "outputs": out(), "widgets_values": ["near", 1.0]});
    workflow["extra"]["groupNodes"]["Mix"] = json!({"nodes": vec![node; 9000], "links": []});
    let started = std::time::Instant::now();
    let conversion = convert(&workflow).unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "{:?}", started.elapsed());
    // The first is `image`, the second `Scale image`, then they are numbered from 1.
    let sent = inputs(&conversion);
    assert_eq!((sent["10:8001"].get("image"), sent["10:8000"].get("image")), (Some(&json!(["1", 0])), None));
}

/// Hundreds of thousands of values, each naming an input of a subgraph with as many, are matched
/// without searching the inputs for each.
#[test]
fn many_values_shown_for_many_inputs_are_read_quickly() {
    let (pairs, inputs) = (200_000, 800_000);
    let mut subgraph = repeating("s", "Paint", 1);
    subgraph["inputs"] = vec![json!({}); inputs].into();
    let outer = json!({
        "id": 1, "type": "s", "widgets_values": vec![1; pairs],
        "properties": {"proxyWidgets": vec![json!(["-1", "missing"]); pairs]}
    });
    let workflow = json!({"nodes": [outer], "links": [], "definitions": {"subgraphs": [subgraph]}});
    let started = std::time::Instant::now();
    let conversion = convert(&workflow).unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", started.elapsed());
    assert!(conversion.warnings.iter().any(|w| w.contains("don't match its inputs")), "{:?}", conversion.warnings);
}

/// Replaces parts of each file with hostile values: reading it never panics or hangs.
#[test]
fn mutated_subgraphs_never_panic() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let hostile =
        [json!(null), json!(-10), json!(-20), json!(u64::MAX), json!("S"), json!("workflow>Mix"), json!([]), json!({}), json!([[1, 0, 1, 0]]), json!(1)];
    fn nth<'a>(v: &'a mut Value, left: &mut u64) -> Option<&'a mut Value> {
        if *left == 0 {
            return Some(v);
        }
        *left -= 1;
        match v {
            Value::Array(items) => items.iter_mut().find_map(|item| nth(item, left)),
            Value::Object(items) => items.values_mut().find_map(|item| nth(item, left)),
            _ => None,
        }
    }
    let pairs = json!({"properties": {"proxyWidgets": [["3", "method"], ["-1", "size"]]}, "widgets_values": ["area", 5.0]});
    for source in [scaled(pairs), grouped(json!({"0": {"input": {"image": {"name": "a"}}}}), json!([[0, 0]]), json!({"widgets_values": ["area", 2.0, 0.7]}))] {
        for _ in 0..3000 {
            let mut workflow = source.clone();
            for _ in 0..=next() % 3 {
                let mut at = next() % 220;
                if let Some(value) = nth(&mut workflow, &mut at) {
                    *value = hostile[(next() % hostile.len() as u64) as usize].clone();
                }
            }
            if let Ok(conversion) = convert(&workflow) {
                assert!(
                    conversion.workflow.nodes.values().flat_map(|n| n.inputs.values()).all(|i| !matches!(i, InputValue::Link { node, .. } if node.is_empty()))
                );
                let _ = crate::discover(&conversion.workflow, &catalog());
            }
        }
    }
}
