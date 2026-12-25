use super::*;
use crate::{InputValue, Registry};
use nodecraft_comfy::{NodeCatalog, discover};
use nodecraft_types::{AssetRef, Blake3, MediaMeta, NodeId, ProviderTarget, TargetSelection};

const CARD: NodeId = NodeId::from_bytes([5; 16]);
const OBJECT_INFO: &str = r#"{
  "LoadImage": {"input": {"required": {"image": [["example.png"], {"image_upload": true}]}}, "output": ["IMAGE", "MASK"]},
  "CLIPTextEncode": {"input": {"required": {"text": ["STRING", {"multiline": true}]}}, "output": ["CONDITIONING"]},
  "KSampler": {"input": {"required": {
    "positive": ["CONDITIONING"], "latent_image": ["LATENT"],
    "seed": ["INT", {"min": 0, "max": 18446744073709551615}], "steps": ["INT", {"min": 1, "max": 10000, "default": 20}],
    "cfg": ["FLOAT", {"min": 0.0, "max": 100.0, "step": 0.1}], "sampler_name": [["euler", "dpmpp_2m"]]
  }}, "output": ["LATENT"]},
  "SaveImage": {"input": {"required": {"images": ["IMAGE", {}], "filename_prefix": ["STRING", {}]}}, "output": [], "output_node": true},
  "PreviewImage": {"input": {"required": {"images": ["IMAGE", {}]}}, "output": [], "output_node": true}
}"#;
const FOX: &str = r#"{
  "1": {"class_type": "LoadImage", "inputs": {"image": "example.png"}},
  "2": {"class_type": "CLIPTextEncode", "inputs": {"text": "a red fox"}},
  "3": {"class_type": "KSampler", "inputs": {"positive": ["2", 0], "latent_image": ["1", 0], "seed": 7, "steps": 20, "cfg": 3.5, "sampler_name": "euler"}},
  "4": {"class_type": "SaveImage", "inputs": {"images": ["3", 0], "filename_prefix": "nc"}}
}"#;

fn catalog() -> NodeCatalog {
    NodeCatalog::parse(OBJECT_INFO.as_bytes()).unwrap().0
}

fn workflow(json: &str) -> ApiWorkflow {
    ApiWorkflow::parse(json.as_bytes(), Some(&catalog())).unwrap()
}

/// The default proposal: file inputs, prompts and seeds.
fn exposed(workflow: &ApiWorkflow) -> Exposed {
    let mut exposed = discover(workflow, &catalog()).unwrap();
    exposed.inputs.retain(|i| i.role.exposed_by_default());
    exposed
}

fn config() -> BTreeMap<String, Value> {
    let workflow = workflow(FOX);
    propose(&workflow, &exposed(&workflow)).unwrap().config
}

fn place(config: BTreeMap<String, Value>) -> Result<Node, Error> {
    Registry::builtins().unwrap().get(ID).unwrap().instantiate_instance(CARD, config, &Default::default())
}

fn image(mime: &str) -> Value {
    Value::Media(AssetRef { hash: Blake3::from_bytes([3; 32]), mime: mime.parse().unwrap(), meta: MediaMeta::default() })
}

fn targets() -> TargetSelection {
    let mut targets = TargetSelection::default();
    targets.insert(CARD, &ProviderTarget::default_instance(PROVIDER).unwrap()).unwrap();
    targets
}

fn plan(node: &Node, inputs: &[InputValue]) -> Result<Vec<JobSpec>, Error> {
    let targets = targets();
    kind().plan(&PlanCtx { node, inputs, targets: &targets })
}

fn wired(port: &str, value: Value) -> InputValue {
    InputValue { port: port.into(), port_type: PortType { modality: Modality::Image, many: false }, value, origins: vec![] }
}

#[test]
fn a_proposed_card_takes_its_ports_and_parameters_from_the_workflow() {
    let node = place(config()).unwrap();
    let mapping = mapping(&node).unwrap();
    assert_eq!(mapping.inputs.len(), 1);
    let input = mapping.inputs.first().unwrap();
    assert_eq!((input.node.as_str(), input.input.as_str(), input.modality), ("1", "image", Modality::Image));
    assert_eq!(
        node.inputs.iter().map(|p| (p.name.clone(), p.port_type)).collect::<Vec<_>>(),
        vec![(input.port.clone(), PortType { modality: Modality::Image, many: false })]
    );
    assert_eq!(
        node.outputs.iter().map(|p| (p.name.as_str(), p.port_type)).collect::<Vec<_>>(),
        vec![("image", PortType { modality: Modality::Image, many: true })]
    );

    let targets: Vec<_> = mapping.params.iter().map(|p| (p.node.as_str(), p.input.as_str())).collect();
    assert_eq!(targets, vec![("2", "text"), ("3", "seed"), ("3", "steps"), ("3", "cfg")]);
    let prompt = &mapping.params.first().unwrap().spec;
    assert!(matches!(prompt.control, ParamControl::Text { multiline: true, .. }));
    assert_eq!(node.params.get(&prompt.name), Some(&Value::Text("a red fox".into())), "defaults to the workflow's value");
    let seed = &mapping.params.get(1).unwrap().spec;
    assert!(matches!(seed.control, ParamControl::Seed { .. }));
    assert_eq!(node.params.get(&seed.name), Some(&Value::Unsigned(Unsigned(7))));
    assert_eq!(node.params.get(MODEL), Some(&Value::Text(MODEL_ID.into())), "the run picker routes by the stored model");

    let kind = kind();
    kind.validate_instance(&node, true).unwrap();
    assert!(kind.instance_mode(&node, &[]).unwrap().is_some());
    assert!(kind.mode(&[PortType { modality: Modality::Image, many: false }]).is_none(), "never offered by Turn into");
}

#[test]
fn literal_inputs_get_matching_controls() {
    let workflow = workflow(FOX);
    let mut exposed = discover(&workflow, &catalog()).unwrap();
    exposed.inputs.retain(|i| i.node == "3" && i.input != "seed");
    let node = place(propose(&workflow, &exposed).unwrap().config).unwrap();
    let mapping = mapping(&node).unwrap();
    let control = |input: &str| mapping.params.iter().find(|p| p.input == input).map(|p| p.spec.control.clone()).unwrap();
    assert!(matches!(control("steps"), ParamControl::Unsigned { min: Some(Unsigned(1)), max: Some(Unsigned(10000)), .. }));
    assert!(matches!(control("cfg"), ParamControl::Slider { .. }));
    assert!(matches!(control("sampler_name"), ParamControl::Choice { ref options } if options.len() == 2));
    let cfg = mapping.params.iter().find(|p| p.input == "cfg").unwrap();
    assert_eq!(node.params.get(&cfg.spec.name), Some(&Value::Number(Number::new(3.5).unwrap())));
}

#[test]
fn its_plan_sends_the_workflow_values_and_files_to_comfyui() {
    let mut node = place(config()).unwrap();
    let mapping = mapping(&node).unwrap();
    let prompt = mapping.params.first().unwrap().spec.name.clone();
    node.params.insert(prompt, Value::Text("a blue whale".into()));
    let port = mapping.inputs.first().unwrap().port.clone();
    let jobs = plan(&node, &[wired(&port, image("image/png"))]).unwrap();
    let [JobSpec::Generate { node: id, outputs, provider, instance, model, params, inputs }] = jobs.as_slice() else { panic!("one generation job: {jobs:?}") };
    assert_eq!((*id, provider.as_str(), *instance, model.as_str()), (CARD, PROVIDER, None, REMOTE_MODEL));
    assert!(params.is_empty(), "the free workflow model takes no parameters");
    assert_eq!(outputs, &vec![GenerateOutput { port: "image".into(), modality: Modality::Image, style_family: None }]);
    let roles: Vec<_> = inputs.iter().map(|i| i.role.as_str()).collect();
    assert_eq!(roles, vec![WORKFLOW_ROLE, VALUES_ROLE, "1.image", OUTPUTS_ROLE]);
    assert_eq!(inputs.get(3).map(|i| &i.value), Some(&Value::Text(r#"["4"]"#.into())), "only the mapped saver's files come back");
    let Some(Value::Text(text)) = inputs.first().map(|i| &i.value) else { panic!("workflow text") };
    assert_eq!(ApiWorkflow::parse(text.as_bytes(), None).unwrap().nodes.len(), 4);
    let Some(Value::Text(values)) = inputs.get(1).map(|i| &i.value) else { panic!("values text") };
    let values: serde_json::Value = serde_json::from_str(values).unwrap();
    assert_eq!(values, serde_json::json!({"2.text": "a blue whale", "3.seed": 7, "3.steps":20, "3.cfg":3.5}));
    assert_eq!(inputs.get(2).map(|i| &i.value), Some(&image("image/png")));
}

#[test]
fn its_plan_refuses_wrong_files_models_and_routes() {
    let node = place(config()).unwrap();
    let port = mapping(&node).unwrap().inputs.first().unwrap().port.clone();
    assert_eq!(plan(&node, &[wired(&port, image("audio/wav"))]).unwrap_err().kind, ErrorKind::InvalidInput);
    assert_eq!(plan(&node, &[wired(&port, Value::Text("x".into()))]).unwrap_err().kind, ErrorKind::InvalidInput);
    let two = Value::List(vec![image("image/png"), image("image/png")]);
    assert_eq!(plan(&node, &[wired(&port, two)]).unwrap_err().kind, ErrorKind::InvalidInput);
    assert_eq!(plan(&node, &[wired("elsewhere", image("image/png"))]).unwrap_err().kind, ErrorKind::InvalidInput);
    assert!(plan(&node, &[]).unwrap_err().message.contains("connect a file"), "an unwired input never runs on the author's file");
    let no_route = kind().plan(&PlanCtx { node: &node, inputs: &[wired(&port, image("image/png"))], targets: &nodecraft_types::EMPTY_TARGET_SELECTION });
    assert_eq!(no_route.unwrap_err().kind, ErrorKind::Unsupported);
    let mut other = node.clone();
    other.params.insert(MODEL.into(), Value::Text("comfyui.flux-dev".into()));
    assert_eq!(plan(&other, &[]).unwrap_err().kind, ErrorKind::Unsupported);
}

#[test]
fn a_missing_or_malformed_workflow_is_an_error() {
    assert!(place(BTreeMap::new()).is_err());
    let mut newer = config();
    newer.insert(VERSION.into(), Value::Unsigned(Unsigned(4)));
    assert_eq!(place(newer).unwrap_err().kind, ErrorKind::Unsupported);
    let mut extra = config();
    extra.insert(MAPPING.into(), Value::Text(r#"{"inputs":[],"params":[],"outputs":[],"extra":1}"#.into()));
    assert!(place(extra).is_err(), "unknown mapping fields are refused");
    let mut huge = config();
    huge.insert(WORKFLOW.into(), Value::Text("x".repeat(MAX_WORKFLOW_BYTES + 1)));
    let node = place(huge).unwrap();
    assert!(plan(&node, &[]).is_err());
    let mut garbage = config();
    garbage.insert(WORKFLOW.into(), Value::Text("{not json".into()));
    assert!(plan(&place(garbage).unwrap(), &[]).is_err());
    let mut missing = config();
    missing.insert(WORKFLOW.into(), Value::Text(r#"{"9": {"class_type": "SaveImage", "inputs": {}}}"#.into()));
    assert_eq!(plan(&place(missing).unwrap(), &[]).unwrap_err().kind, ErrorKind::InvalidInput, "mapped nodes must exist");
}

#[test]
fn a_mapping_refuses_duplicates_reserved_names_and_non_media() {
    let mut mapping = mapping(&place(config()).unwrap()).unwrap();
    mapping.check().unwrap();
    let mut twice = mapping.clone();
    twice.params.push(twice.params.first().unwrap().clone());
    assert!(twice.check().is_err());
    let mut model = mapping.clone();
    model.params.first_mut().unwrap().spec.name = MODEL.into();
    assert!(model.check().is_err());
    let mut text = mapping.clone();
    text.inputs.first_mut().unwrap().modality = Modality::Text;
    assert!(text.check().is_err());
    let mut dotted = mapping.clone();
    dotted.inputs.first_mut().unwrap().node = "1.2".into();
    assert!(dotted.check().is_err(), "a dot would make the target ambiguous");
    mapping.outputs.clear();
    assert!(mapping.check().is_err());
}

#[test]
fn a_workflow_that_saves_nothing_is_not_proposed() {
    let preview = r#"{
      "1": {"class_type": "LoadImage", "inputs": {"image": "example.png"}},
      "2": {"class_type": "PreviewImage", "inputs": {"images": ["1", 0]}}
    }"#;
    let workflow = workflow(preview);
    assert_eq!(propose(&workflow, &exposed(&workflow)).unwrap_err().kind, ErrorKind::Unsupported);
}

#[test]
fn the_card_and_its_mapping_round_trip_through_serde() {
    let node = place(config()).unwrap();
    let mapping = mapping(&node).unwrap();
    let json = serde_json::to_string(&mapping).unwrap();
    assert_eq!(serde_json::from_str::<Mapping>(&json).unwrap(), mapping);
    let saved = serde_json::to_string(&node).unwrap();
    let loaded: Node = serde_json::from_str(&saved).unwrap();
    assert_eq!(loaded, node);
    assert_eq!(kind().instance(&loaded).unwrap().into_owned(), kind().instance(&node).unwrap().into_owned());
}

#[test]
fn long_labels_are_cut_at_a_character_boundary() {
    let label = "é".repeat(200);
    let cut = bounded(&label, 255);
    assert_eq!(cut.len(), 254);
    assert!(cut.chars().all(|c| c == 'é'));
}

#[test]
fn an_input_that_cant_be_a_parameter_is_left_out_with_a_warning() {
    let workflow = workflow(FOX);
    let mut exposed = discover(&workflow, &catalog()).unwrap();
    exposed.inputs.retain(|i| i.node == "3" && (i.input == "cfg" || i.input == "steps"));
    for input in exposed.inputs.iter_mut().filter(|i| i.input == "cfg") {
        input.kind = ExposedKind::Float { min: Some(5.0), max: Some(1.0), step: Some(0.1) };
    }
    let proposal = propose(&workflow, &exposed).unwrap();
    assert_eq!(proposal.warnings.len(), 1, "{:?}", proposal.warnings);
    assert!(proposal.warnings.first().unwrap().contains("3.cfg"));
    let node = place(proposal.config).unwrap();
    let inputs: Vec<_> = mapping(&node).unwrap().params.iter().map(|p| p.input.clone()).collect();
    assert_eq!(inputs, ["steps"]);
}

#[test]
fn partner_nodes_are_named_on_the_card_and_never_quoted_free() {
    let workflow = workflow(FOX);
    let mut exposed = exposed(&workflow);
    let free = place(propose(&workflow, &exposed).unwrap().config).unwrap();
    assert_eq!(kind().unpriced(&free), None);
    exposed.partners = vec![
        nodecraft_comfy::PartnerNode { node: "3".into(), class_type: "PartnerImage".into() },
        nodecraft_comfy::PartnerNode { node: "2".into(), class_type: "PartnerImage".into() },
    ];
    let proposal = propose(&workflow, &exposed).unwrap();
    assert!(proposal.warnings.iter().any(|w| w.contains("PartnerImage") && w.contains("comfy.org")), "{:?}", proposal.warnings);
    let node = place(proposal.config).unwrap();
    assert_eq!(mapping(&node).unwrap().partners, ["PartnerImage"]);
    let kind = kind();
    assert!(kind.unpriced(&node).unwrap().contains("PartnerImage"));
    let descriptor = kind.resolve_instance(&node).unwrap();
    let model = descriptor.params.params.iter().find(|p| p.name == MODEL).unwrap();
    assert!(model.description.as_deref().unwrap().contains("comfy.org credits"));
}

#[test]
fn instance_descriptors_are_reused_for_the_same_mapping_and_bounded() {
    let kind = kind();
    let node = place(config()).unwrap();
    let first = kind.resolve_instance(&node).unwrap().into_owned();
    assert_eq!(kind.cache.lock().unwrap().len(), 1);
    assert_eq!(kind.resolve_instance(&node).unwrap().into_owned(), first);
    assert_eq!(kind.cache.lock().unwrap().len(), 1, "the same mapping is parsed once");

    let workflow = workflow(FOX);
    for n in 0..CACHED + 8 {
        let mut exposed = exposed(&workflow);
        for output in &mut exposed.outputs {
            output.label = format!("Saved {n}");
        }
        let other = place(propose(&workflow, &exposed).unwrap().config).unwrap();
        kind.resolve_instance(&other).unwrap();
    }
    assert_eq!(kind.cache.lock().unwrap().len(), CACHED);
    // A changed mapping is never answered from the cache.
    let mut edited = node.clone();
    let mut changed = mapping(&node).unwrap();
    changed.params.truncate(1);
    edited.config.insert(MAPPING.into(), Value::Text(serde_json::to_string(&changed).unwrap()));
    edited.params.retain(|name, _| name == MODEL || changed.params.iter().any(|p| &p.spec.name == name));
    assert_eq!(kind.resolve_instance(&edited).unwrap().params.params.len(), 2);
    assert_eq!(kind.resolve_instance(&node).unwrap().into_owned(), first);
}

#[test]
fn malformed_partner_names_warn_without_hiding_their_cost() {
    let workflow = workflow(FOX);
    let mut exposed = exposed(&workflow);
    exposed.partners = vec![
        nodecraft_comfy::PartnerNode { node: "3".into(), class_type: "Bad\nPartner".into() },
        nodecraft_comfy::PartnerNode { node: "2".into(), class_type: "GoodPartner".into() },
    ];
    let proposal = propose(&workflow, &exposed).unwrap();
    assert!(proposal.warnings.iter().any(|warning| warning.contains("invalid class name was omitted")));
    assert!(proposal.warnings.iter().all(|warning| !warning.contains("Bad\nPartner")));
    let node = place(proposal.config).unwrap();
    assert_eq!(mapping(&node).unwrap().partners, ["GoodPartner", "Unidentified partner node"]);
    assert!(kind().unpriced(&node).is_some());
    exposed.partners.truncate(1);
    assert!(kind().unpriced(&place(propose(&workflow, &exposed).unwrap().config).unwrap()).is_some(), "a sole malformed name still costs credits");
}

#[test]
fn cache_budget_counts_both_parsed_mapping_and_descriptor_payloads() {
    let kind = kind();
    let workflow = workflow(FOX);
    for n in 0..12 {
        let mut exposed = exposed(&workflow);
        let prompt = exposed.inputs.iter_mut().find(|input| input.node == "2").unwrap();
        prompt.current = Some(serde_json::Value::String(format!("{n}{}", "x".repeat(200_000))));
        let node = place(propose(&workflow, &exposed).unwrap().config).unwrap();
        kind.resolve_instance(&node).unwrap();
    }
    let cache = kind.cache.lock().unwrap();
    assert!(cache.len() < 12, "text-only accounting would retain all twelve mappings");
    assert!(cache.iter().map(|entry| entry.bytes).sum::<usize>() <= MAX_CACHED_BYTES);
    assert!(cache.iter().all(|entry| entry.bytes > entry.text.len() * 2), "both copies of large default text must count");
}

const DYNAMIC: &str = r#"{
  "Source": {"input": {"required": {"width": ["INT", {"min": 1, "max": 64}]}}, "output": ["IMAGE"]},
  "Noise": {"input": {"required": {"image": ["IMAGE", {}], "seed": ["INT", {"min": 0, "max": 100, "control_after_generate": true}]}}, "output": ["IMAGE"]},
  "Resize": {"input": {"required": {"input": ["IMAGE", {}], "mode": ["COMFY_DYNAMICCOMBO_V3", {"options": [
    {"key": "exact", "inputs": {"required": {"width": ["INT", {"min": 1, "max": 4096}]}}}]}]}}, "output": ["IMAGE"]},
  "SaveImage": {"input": {"required": {"images": ["IMAGE", {}], "filename_prefix": ["STRING", {}]}}, "output": [], "output_node": true}
}"#;
const NOISY: &str = r#"{
  "1": {"class_type": "Source", "inputs": {"width": 8}},
  "2": {"class_type": "Noise", "inputs": {"image": ["1", 0], "seed": 98}},
  "3": {"class_type": "Resize", "inputs": {"input": ["2", 0], "mode": "exact", "mode.width": 640}},
  "4": {"class_type": "SaveImage", "inputs": {"images": ["3", 0], "filename_prefix": "nc"}}
}"#;

/// A card showing the noise seed, in the mode ComfyUI saved, and the size inside a dynamic input.
fn noisy(mode: &str) -> Node {
    noisy_from(DYNAMIC, NOISY, mode)
}

fn noisy_from(info: &str, workflow: &str, mode: &str) -> Node {
    let catalog = NodeCatalog::parse(info.as_bytes()).unwrap().0;
    let workflow = ApiWorkflow::parse(workflow.as_bytes(), Some(&catalog)).unwrap();
    let mut exposed = discover(&workflow, &catalog).unwrap();
    exposed.inputs.retain(|i| i.node != "1" && i.node != "4");
    let controls = ["seed", "value"].map(|input| (("2".to_owned(), input.to_owned()), mode.to_owned())).into();
    place(propose_with(&workflow, &exposed, &controls).unwrap().config).unwrap()
}

fn seed(node: &Node) -> RunSeed {
    run_seeds(node).unwrap().into_iter().next().expect("a changing seed")
}

/// The next `count` numbers a counting seed sends after `last`.
fn sends(seed: &RunSeed, last: Option<i128>, count: usize) -> Vec<i128> {
    let last = last.map(|number| Counted { start: seed.start, sent: SentSeed { number, order: 7 } });
    let next = |last: &Option<Counted>| Some(Some(Counted { start: seed.start, sent: seed.next(*last) }));
    std::iter::successors(Some(last), next).skip(1).take(count).filter_map(|counted| Some(counted?.sent.number)).collect()
}

#[test]
fn an_input_of_a_dynamic_one_is_a_parameter_in_format_3() {
    let node = noisy("fixed");
    assert_eq!(node.config.get(VERSION), Some(&Value::Unsigned(Unsigned(3))), "an older NodeCraft refuses it rather than misreads it");
    let mapping = mapping(&node).unwrap();
    let width = mapping.params.iter().find(|p| p.input == "mode.width").expect("the size is offered");
    assert_eq!(node.params.get(&width.spec.name), Some(&Value::Unsigned(Unsigned(640))));
    let jobs = plan(&node, &[]).unwrap();
    let [JobSpec::Generate { inputs, .. }] = jobs.as_slice() else { panic!("{jobs:?}") };
    let Some(Value::Text(values)) = inputs.iter().find(|i| i.role == VALUES_ROLE).map(|i| &i.value) else { panic!("values") };
    let values: serde_json::Value = serde_json::from_str(values).unwrap();
    assert_eq!((&values["3.mode.width"], &values["2.seed"]), (&serde_json::json!(640), &serde_json::json!(98)));
}

#[test]
fn a_seed_has_a_mode_beside_it_and_only_changing_ones_are_drawn() {
    let node = noisy("randomize");
    let kind = kind();
    let resolved = kind.resolve_instance(&node).unwrap();
    let names: Vec<_> = resolved.params.params.iter().map(|p| p.name.as_str()).collect();
    let at = names.iter().position(|name| *name == "noise_seed").unwrap();
    assert_eq!(names.get(at + 1), Some(&"noise_seed_mode"), "{names:?}");
    assert_eq!(seed(&node).mode, SeedMode::Randomise);
    assert!(run_seeds(&noisy("fixed")).unwrap().is_empty());
    // A mode NodeCraft doesn't know starts fixed.
    assert!(run_seeds(&noisy("increment-wrap")).unwrap().is_empty());
    // A card made before seeds had modes stays as set.
    assert!(run_seeds(&place(config()).unwrap()).unwrap().is_empty());
    let mut broken = noisy("randomize");
    broken.params.insert("noise_seed_mode".into(), Value::Text("sometimes".into()));
    assert_eq!(run_seeds(&broken).unwrap_err().kind, ErrorKind::InvalidInput);
}

/// [`noisy`], with `spec` as the noise seed's description on the server and `seed` as its value.
fn noisy_with(spec: &str, seed: i64, mode: &str) -> Node {
    let info = DYNAMIC.replace(r#"["INT", {"min": 0, "max": 100, "control_after_generate": true}]"#, spec);
    noisy_from(&info, &NOISY.replace("98", &seed.to_string()), mode)
}

#[test]
fn drawn_and_counted_seeds_stay_in_the_inputs_range() {
    let random = seed(&noisy("randomize"));
    for raw in [0, 100, 101, u64::MAX] {
        assert!((0..=100).contains(&random.random(raw)), "{raw}");
    }
    assert_eq!((random.random(100), random.random(101)), (100, 0));
    // From 98 up, past the largest, to the smallest; job by job of a batch.
    let up = seed(&noisy("increment"));
    assert_eq!(sends(&up, None, 5), [98, 99, 100, 0, 1]);
    assert_eq!((sends(&up, Some(98), 1), sends(&up, Some(100), 2)), (vec![99], vec![0, 1]));
    let before = |start| Some(Counted { start, sent: SentSeed { number: 50, order: 7 } });
    assert_eq!(up.next(before(98)), SentSeed { number: 51, order: 8 });
    assert_eq!(up.next(before(40)), SentSeed { number: 98, order: 8 }, "another starting seed begins again, after what was sent");
    let down = seed(&noisy_with(r#"["INT", {"min": 0, "max": 100}]"#, 1, "decrement"));
    assert_eq!(sends(&down, None, 4), [1, 0, 100, 99]);
}

/// Some servers take no seed 0, which a seed control can't say.
#[test]
fn a_seeds_smallest_number_is_kept() {
    let spec = r#"["INT", {"min": 1, "max": 2000, "control_after_generate": true}]"#;
    let down = seed(&noisy_with(spec, 1, "decrement"));
    assert_eq!(sends(&down, None, 2), [1, 2000]);
    assert_eq!(sends(&seed(&noisy_with(spec, 2000, "increment")), None, 2), [2000, 1]);
    let random = seed(&noisy_with(spec, 5, "randomize"));
    assert_eq!((random.random(0), random.random(1999), random.random(2000)), (1, 2000, 1));
}

/// ComfyUI's Int node offers the modes over every signed number, and its number may be a seed.
#[test]
fn a_signed_number_changes_from_run_to_run_too() {
    let spec = r#"["INT", {"min": -9223372036854775807, "max": 9223372036854775807, "control_after_generate": true}]"#;
    let info = DYNAMIC.replace(r#""seed": ["INT", {"min": 0, "max": 100, "control_after_generate": true}]"#, &format!(r#""value": {spec}"#));
    let node = |value: i64, mode| noisy_from(&info, &NOISY.replace(r#""seed": 98"#, &format!(r#""value": {value}"#)), mode);
    let random = seed(&node(7, "randomize"));
    assert_eq!(random.mode, SeedMode::Randomise);
    for raw in [0, 1, u64::MAX / 2, u64::MAX] {
        assert!((0..=i128::from(i64::MAX)).contains(&random.random(raw)), "a seed takes no negative number");
    }
    assert_eq!(sends(&seed(&node(-1, "increment")), None, 3), [-1, 0, 1]);
    assert_eq!(sends(&seed(&node(i64::MAX, "increment")), None, 2), [i128::from(i64::MAX), -i128::from(i64::MAX)]);
    let card = node(-5, "decrement");
    let mut jobs = plan(&card, &[]).unwrap();
    apply_seeds(jobs.first_mut().unwrap(), &[(seed(&card), SentSeed { number: -6, order: 2 })]).unwrap();
    let Some(JobSpec::Generate { params, inputs, .. }) = jobs.first() else { panic!("a generation") };
    assert!(params.values().any(|value| *value == Value::Integer(Integer(-6))) && params.values().any(|value| *value == Value::Integer(Integer(-5))));
    let Some(Value::Text(values)) = inputs.iter().find(|i| i.role == VALUES_ROLE).map(|i| &i.value) else { panic!("values") };
    assert_eq!(serde_json::from_str::<serde_json::Value>(values).unwrap()["2.value"], -6);
    // In the API format, which saves no mode, it can still be given one.
    assert!(run_seeds(&node(7, "fixed")).unwrap().is_empty());
    assert!(mapping(&node(7, "none saved")).unwrap().params.iter().any(|p| p.input == "value" && p.seed.as_ref().is_some_and(|seed| seed.mode == "fixed")));
}

#[test]
fn counting_goes_on_from_the_last_counted_result() {
    let node = noisy("increment");
    let up = seed(&node);
    let result = |sent: &[(i128, u64)]| {
        let settings = sent.iter().map(|(number, order)| {
            let mut jobs = plan(&node, &[]).unwrap();
            apply_seeds(jobs.first_mut().unwrap(), &[(up.clone(), SentSeed { number: *number, order: *order })]).unwrap();
            let Some(JobSpec::Generate { provider, model, params, .. }) = jobs.into_iter().next() else { panic!("a generation") };
            let (inputs, instance) = (Vec::new(), None);
            nodecraft_graph::JobSettings {
                provider,
                instance,
                model,
                params,
                inputs,
                item: None,
                billable_units: None,
                execution_ms: None,
                catalog: None,
                cut_short: false,
                drawn: None,
            }
        });
        let id = nodecraft_types::GenerationId::from_bytes([u8::try_from(sent.len()).unwrap(); 16]);
        nodecraft_graph::Generation { settings: settings.collect(), ..nodecraft_graph::Generation::new(id, Vec::new()) }
    };
    let last = |results: &[nodecraft_graph::Generation]| up.counted(results).map(|counted| (counted.start, counted.sent.number, counted.sent.order));
    assert_eq!(last(&[]), None);
    assert_eq!(last(&[result(&[(98, 1)]), result(&[(99, 2), (100, 3)]), result(&[])]), Some((98, 100, 3)), "results made without counting are passed over");
    assert_eq!(last(&[result(&[(98, 1)]), result(&[(100, 3)]), result(&[(99, 2)])]), Some((98, 100, 3)), "overlapping runs may finish in another order");
    // A partial result completed later lists its jobs by item; the numbers may have wrapped too.
    assert_eq!(last(&[result(&[(1, 5), (99, 2), (100, 3)])]), Some((98, 1, 5)));
    let mut older = result(&[(98, 1)]);
    older.settings[0].params.remove("noise_seed_mode_order");
    assert_eq!(last(&[older]), Some((98, 98, 0)), "a number without its place is still read");
    // An item whose job may have run counts, though the result has no settings for it.
    let mut partial = result(&[(98, 1)]);
    let mut item = nodecraft_graph::MissingItem::new(1, nodecraft_graph::Missing::Failed);
    let seeds = result(&[(99, 2)]).settings.remove(0).params;
    assert_eq!(up.sent_before(&seeds), Some(SentSeed { number: 99, order: 2 }));
    item.keys.push(nodecraft_graph::SentKey { job: 0, key: "nodecraft:1".into(), seeds });
    partial.incomplete = Some(nodecraft_graph::Incomplete { missing: vec![item] });
    assert_eq!(last(&[partial]), Some((98, 99, 2)));
    // Numbers kept in a file may be anything; one the input doesn't take isn't sent.
    for bad in [Value::Unsigned(Unsigned(101)), Value::Integer(Integer(-1)), Value::Text("99".into())] {
        assert_eq!(up.sent_before(&[("noise_seed".to_owned(), bad)].into()), None);
    }
}

#[test]
fn a_drawn_seed_replaces_the_value_sent_and_is_recorded() {
    let node = noisy("increment");
    let mut jobs = plan(&node, &[]).unwrap();
    let job = jobs.first_mut().unwrap();
    apply_seeds(job, &[(seed(&node), SentSeed { number: 99, order: 2 })]).unwrap();
    let JobSpec::Generate { params, inputs, .. } = job else { panic!("a generation") };
    let Some(Value::Text(values)) = inputs.iter().find(|i| i.role == VALUES_ROLE).map(|i| &i.value) else { panic!("values") };
    assert_eq!(serde_json::from_str::<serde_json::Value>(values).unwrap()["2.seed"], 99);
    let recorded = [
        ("noise_seed", Value::Unsigned(Unsigned(99))),
        ("noise_seed_mode", Value::Text("fixed".into())),
        ("noise_seed_mode_start", Value::Unsigned(Unsigned(98))),
        ("noise_seed_mode_order", Value::Unsigned(Unsigned(2))),
    ];
    assert_eq!(params, &recorded.map(|(name, value)| (name.to_owned(), value)).into());
}

#[test]
fn a_malformed_seed_mode_is_refused() {
    let node = noisy("randomize");
    let good = mapping(&node).unwrap();
    let at = good.params.iter().position(|p| p.seed.is_some()).unwrap();
    let edit = |change: &dyn Fn(&mut MappedParam)| {
        let mut mapping = good.clone();
        change(mapping.params.get_mut(at).unwrap());
        mapping.check()
    };
    assert!(edit(&|_| {}).is_ok());
    for (what, change) in [
        ("an unknown mode", &(|p: &mut MappedParam| p.seed.as_mut().unwrap().mode = "maybe".into()) as &dyn Fn(&mut MappedParam)),
        ("a name taken twice", &|p| p.seed.as_mut().unwrap().name = p.spec.name.clone()),
        ("a mode on text", &|p| p.spec.control = ParamControl::Text { multiline: false, max_bytes: 8 }),
    ] {
        assert_eq!(edit(change).unwrap_err().kind, ErrorKind::InvalidInput, "{what}");
    }
}
