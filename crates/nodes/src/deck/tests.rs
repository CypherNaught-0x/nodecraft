use super::*;
use crate::{InputValue, Registry};
use nodecraft_types::{Modality, NodeId, ParamValues};

#[test]
fn a_deck_holds_slides_and_never_runs() {
    let kinds = Registry::builtins().unwrap();
    let kind = kinds.get(ID).unwrap();
    let mut node = kind.instantiate_instance(NodeId::from_bytes([5; 16]), Default::default(), &ParamValues::default()).unwrap();
    assert_eq!(stored(&node).unwrap(), EMPTY);
    assert_eq!(node.params.get("width"), Some(&Value::Unsigned(Unsigned(1920))));
    assert!(kind.mode(&[]).is_some());
    assert!(kind.mode(&[PortType { modality: Modality::Image, many: false }]).is_none());
    let none = PlanCtx { node: &node, inputs: &[], targets: &nodecraft_types::EMPTY_TARGET_SELECTION };
    assert!(kind.plan(&none).unwrap().is_empty());
    let input =
        InputValue { port: "in".into(), port_type: PortType { modality: Modality::Text, many: false }, value: Value::Text("x".into()), origins: vec![] };
    assert!(kind.plan(&PlanCtx { node: &node, inputs: &[input], targets: &nodecraft_types::EMPTY_TARGET_SELECTION }).is_err());
    node.config.insert(CONFIG.into(), Value::Bool(true));
    assert!(stored(&node).is_err());
}

#[test]
fn the_first_slides_are_counted_without_reading_the_rest() {
    let with = |json: &str| {
        let mut node = Node::new(nodecraft_types::NodeId::from_bytes([9; 16]), ID);
        node.config.insert(CONFIG.into(), Value::Text(json.into()));
        first_slides(&node, 3)
    };
    assert_eq!(first_slides(&Node::new(nodecraft_types::NodeId::from_bytes([9; 16]), ID), 3), 0);
    assert_eq!(with(EMPTY), 0);
    assert_eq!(with(r#"{"version":1,"slides":[{"id":"a","layers":[{}]}]}"#), 1);
    assert_eq!(with(r#"{"note":[1,{"slides":[1,2,3]}],"slides":[{},{}],"more":{}}"#), 2, "wherever they stand");
    assert_eq!(with(r#"{"slides":[{},{},{},{},{}]}"#), 3);
    // What can't be read shows no slides, only why.
    for broken in ["", "7", "[]", r#"{"slides":7}"#, r#"{"slides":[{},"#, r#"{"slides":[{}"#, r#"{"slides":[{},x]}"#] {
        assert_eq!(with(broken), 0, "{broken}");
    }
    // Only so much is read, however long it is and however deep.
    let long = format!(r#"{{"slides":[{{"name":"{}"}}]}}"#, "x".repeat(1024 * 1024));
    assert_eq!(with(&long), 3);
    assert_eq!(with(&format!(r#"{{"slides":[{}"#, "[".repeat(1024 * 1024))), 3);
}
