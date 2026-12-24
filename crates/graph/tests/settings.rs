//! Recorded job settings (#162): what each provider job of a result was submitted with.
use nodecraft_graph::{Canvas, CatalogEntry, Change, Changeset, Generation, ItemKey, JobInput, JobSettings, Node, Project};
use nodecraft_types::{CanvasId, GenerationId, ItemId, NodeId, ProjectId, Unsigned, Value};

const C: CanvasId = CanvasId::from_bytes([1; 16]);
const N: NodeId = NodeId::from_bytes([2; 16]);

fn record(generation: Generation) -> Result<Project, nodecraft_types::Error> {
    let mut project = Project::new(ProjectId::from_bytes([0; 16]), "Settings").unwrap();
    Changeset::new(vec![Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }, Change::AddNode { canvas: C, node: Node::new(N, "test.settings") }])
        .apply(&mut project)
        .unwrap();
    Change::AddGeneration { canvas: C, id: N, index: 0, generation }.apply(&mut project)?;
    Ok(project)
}

fn job(item: Option<u32>) -> JobSettings {
    JobSettings {
        provider: "mock".into(),
        instance: None,
        model: "remote-v2".into(),
        catalog: Some(CatalogEntry { model: "mock.remote".into(), version: "0123456789abcdef0123456789abcdef".into() }),
        params: [("seed".into(), Value::Unsigned(Unsigned(42)))].into(),
        inputs: vec![JobInput { role: "prompt".into(), value: Value::Text("a cat".into()) }],
        item,
        billable_units: None,
        execution_ms: Some(1234),
        cut_short: false,
        drawn: None,
    }
}

fn with(settings: Vec<JobSettings>) -> Generation {
    Generation { settings, ..Generation::new(GenerationId::from_bytes([3; 16]), vec![Value::Text("x".into())]) }
}

#[test]
fn settings_round_trip_and_results_without_them_keep_their_shape() {
    let project = record(with(vec![job(None)])).unwrap();
    let back: Project = serde_json::from_str(&serde_json::to_string(&project).unwrap()).unwrap();
    assert_eq!(back, project);
    let node = back.canvases().get(&C).unwrap().nodes().get(&N).unwrap();
    assert_eq!(node.history.first().unwrap().settings, vec![job(None)]);

    // Said of a result cut short only: a whole one is written as before.
    assert!(serde_json::to_value(job(None)).unwrap().get("cut_short").is_none());
    let short = JobSettings { cut_short: true, ..job(None) };
    assert_eq!(serde_json::from_value::<JobSettings>(serde_json::to_value(&short).unwrap()).unwrap(), short);

    // Which numbers the run chose: unknown on an older result, which is written as before.
    assert!(serde_json::to_value(job(None)).unwrap().get("drawn").is_none());
    for drawn in [vec![], vec!["seed".to_owned()]] {
        let said = JobSettings { drawn: Some(drawn), ..job(None) };
        assert_eq!(serde_json::from_value::<JobSettings>(serde_json::to_value(&said).unwrap()).unwrap(), said);
    }

    // No settings, no field: files written before them stay byte-identical.
    let plain = serde_json::to_value(Generation::new(GenerationId::from_bytes([4; 16]), vec![])).unwrap();
    assert!(plain.get("settings").is_none());
    // A file without the field reads as no settings.
    let old: Generation = serde_json::from_value(serde_json::json!({"id": GenerationId::from_bytes([5; 16]), "outputs": []})).unwrap();
    assert!(old.settings.is_empty());
}

#[test]
fn runtime339_old_settings_have_unknown_execution_time_and_invalid_counts_are_rejected() {
    let mut raw = serde_json::to_value(job(None)).unwrap();
    raw.as_object_mut().unwrap().remove("execution_ms");
    let old: JobSettings = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(old.execution_ms, None);
    assert!(serde_json::to_value(old).unwrap().get("execution_ms").is_none());
    for bad in [serde_json::json!(-1), serde_json::json!(1.5), serde_json::json!("1234")] {
        raw["execution_ms"] = bad;
        assert!(serde_json::from_value::<JobSettings>(raw.clone()).is_err());
    }
}

#[test]
fn malformed_settings_are_rejected() {
    // An item index must name one of the result's items.
    assert!(record(with(vec![job(Some(0))])).is_err(), "an unfanned result has no items");
    let key = ItemKey { batch: NodeId::from_bytes([7; 16]), item: ItemId::from_bytes([8; 16]) };
    let fanned = |item| Generation {
        items: vec![vec![key]],
        settings: vec![job(Some(item))],
        ..Generation::new(GenerationId::from_bytes([3; 16]), vec![Value::List(vec![Value::Text("x".into())])])
    };
    assert!(record(fanned(0)).is_ok());
    assert!(record(fanned(1)).is_err());
    // A provider and a model are required; names and values stay within the document's limits.
    assert!(record(with(vec![JobSettings { provider: String::new(), ..job(None) }])).is_err());
    assert!(record(with(vec![JobSettings { model: String::new(), ..job(None) }])).is_err());
    assert!(record(with(vec![JobSettings { model: "m".repeat(4097), ..job(None) }])).is_err());
    let deep = (0..40).fold(Value::Text("x".into()), |value, _| Value::List(vec![value]));
    assert!(record(with(vec![JobSettings { params: [("p".into(), deep)].into(), ..job(None) }])).is_err());
    let many = (0..257).map(|n| (format!("p{n}"), Value::Bool(true))).collect();
    assert!(record(with(vec![JobSettings { params: many, ..job(None) }])).is_err());
    let input = |role: &str, value| JobInput { role: role.into(), value };
    let deep = (0..40).fold(Value::Text("x".into()), |value, _| Value::List(vec![value]));
    assert!(record(with(vec![JobSettings { inputs: vec![input("prompt", deep)], ..job(None) }])).is_err());
    assert!(record(with(vec![JobSettings { inputs: vec![input(&"r".repeat(257), Value::Bool(true))], ..job(None) }])).is_err());
    let many = (0..257).map(|_| input("image", Value::Bool(true))).collect();
    assert!(record(with(vec![JobSettings { inputs: many, ..job(None) }])).is_err());
    for drawn in [vec!["s".repeat(257)], vec!["seed".to_owned(); 257]] {
        assert!(record(with(vec![JobSettings { drawn: Some(drawn), ..job(None) }])).is_err());
    }
}

/// A result keeps the keys its model calls were charged under (#1232); older ones have none.
#[test]
fn the_keys_of_a_results_calls_are_optional_and_bounded() {
    let of = |keys: Vec<String>| Generation { job_keys: Some(keys), ..with(vec![job(None)]) };
    let key = |n: usize| format!("nodecraft:{:032x}:{n}", 7);
    for good in [vec![], vec![key(0), key(1)], (0..nodecraft_graph::MAX_JOB_KEYS).map(key).collect()] {
        let made = of(good);
        assert_eq!(serde_json::from_value::<Generation>(serde_json::to_value(&made).unwrap()).unwrap(), made);
        assert!(record(made).is_ok());
    }
    assert!(serde_json::to_value(with(vec![job(None)])).unwrap().get("job_keys").is_none(), "a result without them is written as before");
    for bad in [vec!["sk-not-ours".into()], vec![String::new()], vec![format!("nodecraft:{}", "9".repeat(60))], vec!["nodecraft:a b".into()]] {
        assert!(record(of(bad)).is_err());
    }
    assert!(record(of((0..=nodecraft_graph::MAX_JOB_KEYS).map(key).collect())).is_err());
}

#[test]
fn the_catalog_entry_is_optional_and_bounded() {
    // Results recorded before it was kept read as unknown and write back unchanged.
    let mut raw = serde_json::to_value(job(None)).unwrap();
    raw.as_object_mut().unwrap().remove("catalog");
    let old: JobSettings = serde_json::from_value(raw).unwrap();
    assert_eq!(old.catalog, None);
    assert!(serde_json::to_value(old).unwrap().get("catalog").is_none());
    let entry = |model: &str, version: &str| JobSettings { catalog: Some(CatalogEntry { model: model.into(), version: version.into() }), ..job(None) };
    assert!(record(with(vec![entry("fal.flux", "abc")])).is_ok());
    for bad in [entry("", "abc"), entry("fal.flux", ""), entry(&"m".repeat(257), "abc"), entry("fal.flux", &"v".repeat(65))] {
        assert!(record(with(vec![bad])).is_err());
    }
}
