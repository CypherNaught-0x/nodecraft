use super::*;
use crate::Session;
use nodecraft_graph::Position;
use nodecraft_types::{CanvasId, ProjectId};

const CANVAS: CanvasId = CanvasId::from_bytes([1; 16]);
const IMAGE: NodeId = NodeId::from_bytes([3; 16]);
const EXPANDED: NodeId = NodeId::from_bytes([4; 16]);
const MASK: NodeId = NodeId::from_bytes([5; 16]);
const EDIT: NodeId = NodeId::from_bytes([6; 16]);

fn edge(n: u8) -> EdgeId {
    EdgeId::from_bytes([n; 16])
}

fn session() -> Session {
    let mut project = nodecraft_graph::Project::new(ProjectId::from_bytes([2; 16]), "P").unwrap();
    Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(CANVAS, "C") }.apply(&mut project).unwrap();
    let mut s = Session::new(project).unwrap();
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": IMAGE, "kind": "source.image", "pos": {"x": 0, "y": 0}})).unwrap();
    s
}

fn created() -> Session {
    let mut s = session();
    let create = json!({"canvas": CANVAS, "from": {"node": IMAGE, "port": "out"}, "expand": EXPANDED, "mask": MASK, "edges": [edge(1), edge(2)], "pos": {"x": 400, "y": 0}});
    assert_eq!(s.dispatch("mask.create", &create).unwrap(), json!({"expand": EXPANDED, "mask": MASK}));
    s
}

fn node(s: &Session, id: NodeId) -> Node {
    s.document().canvases().get(&CANVAS).unwrap().nodes().get(&id).unwrap().clone()
}

fn edit(prompt: &str, model: Option<&str>) -> Json {
    let mut p = json!({"canvas": CANVAS, "mask": MASK, "id": EDIT, "edges": [edge(3), edge(4)], "pos": {"x": 1200, "y": 0}, "prompt": prompt});
    if let Some(model) = model {
        p["model"] = json!(model);
    }
    p
}

const STROKE: &str = r#"[{"size": 0.2, "hardness": 0.8, "points": [[0.2, 0.2], [0.6, 0.4]]}]"#;

#[test]
fn create_chains_expand_and_mask_behind_the_image_in_one_step() {
    let mut s = created();
    let canvas = s.document().canvases().get(&CANVAS).unwrap();
    assert_eq!(canvas.nodes().len(), 3);
    assert_eq!(node(&s, EXPANDED).kind, EXPAND);
    let mask = node(&s, MASK);
    assert_eq!(mask.params.get("transparent"), Some(&Value::Bool(true)), "an expanded canvas's margins are masked");
    let wires: Vec<(NodeId, NodeId)> = canvas.edges().values().map(|e| (e.from.node, e.to.node)).collect();
    assert!(wires.contains(&(IMAGE, EXPANDED)) && wires.contains(&(EXPANDED, MASK)), "{wires:?}");
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document().canvases().get(&CANVAS).unwrap().nodes().len(), 1, "one undo step");
    // Only from one image output.
    let bad = json!({"canvas": CANVAS, "from": {"node": IMAGE, "port": "nope"}, "expand": EXPANDED, "mask": MASK, "edges": [edge(1), edge(2)], "pos": {"x": 0, "y": 0}});
    assert_eq!(s.dispatch("mask.create", &bad).unwrap_err().kind, ErrorKind::NotFound);
}

#[test]
fn strokes_are_stored_as_one_undo_step_and_bad_ones_change_nothing() {
    let mut s = created();
    let set = json!({"canvas": CANVAS, "id": MASK, "strokes": serde_json::from_str::<Json>(STROKE).unwrap()});
    assert_eq!(s.dispatch("node.mask_set", &set).unwrap(), json!({"changed": true}));
    assert!(strokes(&node(&s, MASK)).unwrap().paints());
    assert_eq!(s.dispatch("node.mask_set", &set).unwrap(), json!({"changed": false}));
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(strokes(&node(&s, MASK)).unwrap(), Strokes::default());

    let before = s.document().clone();
    for strokes in [
        json!([{"size": 0, "hardness": 0.5, "points": [[0.5, 0.5]]}]),
        json!([{"size": 0.1, "hardness": 0.5, "points": [[9, 0.5]]}]),
        json!([{"size": 0.1, "hardness": 0.5, "points": []}]),
        json!([{"size": 0.1, "hardness": 0.5, "points": [[0.5, 0.5]], "colour": 1}]),
    ] {
        assert!(s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": strokes})).is_err(), "{strokes}");
    }
    assert!(s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": IMAGE, "strokes": []})).is_err(), "only mask nodes");
    assert_eq!(s.document(), &before);
}

#[test]
fn an_edit_needs_something_marked_and_wires_image_and_mask_into_a_model_that_takes_one() {
    let mut s = created();
    let error = s.dispatch("mask.edit", &edit("a red door", None)).unwrap_err();
    assert!(error.message.contains("paint the area"), "{}", error.message);

    // Margins alone are enough: the transparent edge is the area to fill.
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": EXPANDED, "name": "right", "value": {"type": "unsigned", "value": "256"}})).unwrap();
    assert!(s.dispatch("mask.edit", &edit("more beach", None)).is_ok());
    s.dispatch("edit.undo", &json!({})).unwrap();

    s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": serde_json::from_str::<Json>(STROKE).unwrap()})).unwrap();
    let models = inpaint_models(&GenerationCatalog::builtin().unwrap());
    assert!(!models.is_empty(), "the builtin catalog has inpainting models");
    assert_eq!(s.dispatch("mask.edit", &edit("a red door", None)).unwrap(), json!({"id": EDIT}));
    let generate = node(&s, EDIT);
    assert_eq!(generate.kind, KIND);
    assert_eq!(generate.params.get(MODEL), Some(&Value::Text(models[0].clone())));
    assert_eq!(generate.params.get(PROMPT), Some(&Value::Text("a red door".into())));
    let canvas = s.document().canvases().get(&CANVAS).unwrap();
    let into: Vec<(NodeId, String)> = canvas.edges().values().filter(|e| e.to.node == EDIT).map(|e| (e.from.node, e.to.port.clone())).collect();
    assert!(into.contains(&(EXPANDED, "image".into())) && into.contains(&(MASK, "mask".into())), "{into:?}");
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert!(s.document().canvases().get(&CANVAS).unwrap().nodes().get(&EDIT).is_none(), "one undo step");

    // A model without a mask input is refused.
    assert_eq!(s.dispatch("mask.edit", &edit("x", Some("nope"))).unwrap_err().kind, ErrorKind::Unsupported);
}

#[test]
fn the_mask_and_expand_actions_render_through_the_host() {
    use nodecraft_exec::run::ActionExecutor;
    let mut s = created();
    s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": serde_json::from_str::<Json>(STROKE).unwrap()})).unwrap();
    let png = nodecraft_media::encode_png(8, 4, &[200u8, 100, 50, 255].repeat(32), &nodecraft_media::Limits::default()).unwrap();
    let mut assets = nodecraft_format::AssetStore::default();
    let hash = assets.insert(&png).unwrap();
    let source = Value::Media(nodecraft_types::AssetRef { hash, mime: "image/png".parse().unwrap(), meta: Default::default() });
    let actions = crate::action_exec::LocalActions::new(assets);
    let mut margins = ParamValues::new();
    for (side, v) in [("left", 2u64), ("top", 0), ("right", 0), ("bottom", 0)] {
        margins.insert(side.into(), Value::Unsigned(nodecraft_types::Unsigned(v)));
    }
    let Value::Media(expanded) = actions.execute(EXPAND, &margins, std::slice::from_ref(&source)).unwrap() else { panic!() };
    assert_eq!((expanded.meta.width, expanded.meta.height), (Some(10), Some(4)));

    let mask = node(&s, MASK);
    let mut params = s.kinds().get(ID).unwrap().validate_instance(&mask, true).unwrap().into_visible_values();
    params.insert(nodecraft_nodes::mask::SPEC_PARAM.into(), Value::Text(nodecraft_nodes::mask::stored(&mask).unwrap().into()));
    let Value::Media(out) = actions.execute(ID, &params, &[Value::Media(expanded)]).unwrap() else { panic!() };
    assert_eq!((out.meta.width, out.meta.height), (Some(10), Some(4)));
    params.insert(nodecraft_nodes::mask::SPEC_PARAM.into(), Value::Text("{".into()));
    assert!(actions.execute(ID, &params, &[source]).unwrap_err().contains("mask can't be read"));
}

/// A mask over an imported 100×50 image (so its size is known), with one stroke at the centre.
fn painted() -> Session {
    let mut s = session();
    let png = nodecraft_media::encode_png(100, 50, &[90u8; 100 * 50 * 4], &nodecraft_media::Limits::default()).unwrap();
    let picture = NodeId::from_bytes([7; 16]);
    let incoming = [crate::import::Incoming { name: "pic.png", bytes: &png }];
    crate::import::import_files(&mut s, CANVAS, Position { x: 0.0, y: 300.0 }, 300.0, &incoming, &[picture]).unwrap();
    let create = json!({"canvas": CANVAS, "from": {"node": picture, "port": "out"}, "expand": EXPANDED, "mask": MASK, "edges": [edge(1), edge(2)], "pos": {"x": 400, "y": 0}});
    s.dispatch("mask.create", &create).unwrap();
    let stroke = json!([{"size": 0.2, "hardness": 1.0, "points": [[0.5, 0.5]]}]);
    s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": stroke})).unwrap();
    s
}

fn margins_json(left: u32, right: u32) -> Json {
    json!({"canvas": CANVAS, "id": EXPANDED, "margins": {"left": left, "top": 0, "right": right, "bottom": 0}})
}

fn only_stroke(s: &Session) -> Stroke {
    strokes(&node(s, MASK)).unwrap().strokes.into_iter().next().unwrap()
}

#[test]
fn new_margins_move_painted_strokes_to_keep_them_over_the_same_pixels() {
    let mut s = painted();
    // 100×50 → 200×50: the centre is now a quarter across, and the brush keeps its 20 px.
    assert_eq!(s.dispatch("mask.margins_set", &margins_json(0, 100)).unwrap(), json!({"changed": true}));
    let moved = only_stroke(&s);
    assert!((moved.points[0][0] - 0.25).abs() < 1e-9 && (moved.points[0][1] - 0.5).abs() < 1e-9, "{moved:?}");
    assert!((moved.size - 0.1).abs() < 1e-9, "{moved:?}");
    assert_eq!(margins(&node(&s, EXPANDED)), Margins { right: 100, ..Margins::default() });
    // The margin moves to the left: the image (and the stroke) moves right.
    s.dispatch("mask.margins_set", &margins_json(100, 0)).unwrap();
    assert!((only_stroke(&s).points[0][0] - 0.75).abs() < 1e-9);
    assert_eq!(s.dispatch("mask.margins_set", &margins_json(100, 0)).unwrap(), json!({"changed": false}));
    // One undo step puts both the margins and the strokes back.
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert!((only_stroke(&s).points[0][0] - 0.25).abs() < 1e-9);
    assert_eq!(margins(&node(&s, EXPANDED)).right, 100);

    let before = s.document().clone();
    assert!(s.dispatch("mask.margins_set", &margins_json(4097, 0)).is_err());
    assert!(
        s.dispatch("mask.margins_set", &json!({"canvas": CANVAS, "id": MASK, "margins": {"left": 1, "top": 0, "right": 0, "bottom": 0}})).is_err(),
        "only Expand nodes"
    );
    assert_eq!(s.document(), &before);
}

#[test]
fn margins_refuse_to_guess_where_strokes_go_without_the_image_size() {
    let mut s = created();
    // Nothing painted: the margins change on their own.
    s.dispatch("mask.margins_set", &margins_json(0, 64)).unwrap();
    s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": serde_json::from_str::<Json>(STROKE).unwrap()})).unwrap();
    let before = s.document().clone();
    let error = s.dispatch("mask.margins_set", &margins_json(0, 128)).unwrap_err();
    assert!(error.message.contains("run the image first"), "{}", error.message);
    assert_eq!(s.document(), &before);
}

#[test]
fn an_inverted_mask_marks_everything_and_an_erased_one_marks_nothing() {
    let mut s = created();
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": MASK, "name": "invert", "value": {"type": "bool", "value": true}})).unwrap();
    assert!(s.dispatch("mask.edit", &edit("a new sky", None)).is_ok());
    s.dispatch("edit.undo", &json!({})).unwrap();
    s.dispatch("edit.undo", &json!({})).unwrap();
    let erased = json!([{"size": 0.1, "hardness": 1.0, "points": [[0.5, 0.5]]}, {"size": 0.3, "hardness": 1.0, "erase": true, "points": [[0.5, 0.5]]}]);
    s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": erased})).unwrap();
    assert!(s.dispatch("mask.edit", &edit("a door", None)).unwrap_err().message.contains("paint the area"));
}

// Masks bound to the image they were painted over (#546).

const PICTURE: NodeId = NodeId::from_bytes([7; 16]);

/// Imports a `width` × `height` PNG of `rgba` pixels as a new image card.
fn import(s: &mut Session, id: NodeId, width: u32, height: u32, rgba: [u8; 4]) {
    let png = nodecraft_media::encode_png(width, height, &rgba.repeat((width * height) as usize), &nodecraft_media::Limits::default()).unwrap();
    let incoming = [crate::import::Incoming { name: "pic.png", bytes: &png }];
    crate::import::import_files(s, CANVAS, Position { x: 0.0, y: 600.0 }, 300.0, &incoming, &[id]).unwrap();
}

/// Puts a new `width` × `height` image under the mask's Expand canvas, as a re-run would.
fn swap_image(s: &mut Session, width: u32, height: u32) {
    let id = NodeId::from_bytes([8; 16]);
    import(s, id, width, height, [10, 20, 30, 255]);
    let wire = json!({"id": edge(9), "from": {"node": id, "port": "out"}, "to": {"node": EXPANDED, "port": "image"}, "order": 0});
    s.dispatch("edge.rewire", &json!({"canvas": CANVAS, "edge": wire, "replace": [edge(1)]})).unwrap();
}

fn status(s: &mut Session) -> Json {
    s.dispatch("mask.status", &json!({"canvas": CANVAS})).unwrap()
}

fn over(s: &Session) -> Option<Painted> {
    strokes(&node(s, MASK)).unwrap().over
}

/// The steps that render the mask, as a run would plan them.
fn run_params() -> Json {
    json!({"canvas": CANVAS, "mode": "selected", "nodes": [EXPANDED, MASK]})
}

/// Dispatches `command` with what pricing a run needs (the built-in catalog, no budgets, no usage
/// yet) installed just for the call, so the mask commands keep the session they were tested with.
fn priced(s: &mut Session, command: &str, params: &Json) -> Result<Json, nodecraft_types::Error> {
    use crate::run_cmds::{BudgetState, RunCatalog, UsageSnapshot};
    // One snapshot for every call, so a quote's consent still holds when the run starts.
    static CATALOG: std::sync::LazyLock<RunCatalog> = std::sync::LazyLock::new(|| RunCatalog::new(nodecraft_catalog::Catalog::builtin().unwrap()).unwrap());
    let catalog = s.swap_resource(Some(CATALOG.clone()));
    let budgets = s.swap_resource(Some(BudgetState { budgets: Default::default(), spent: Default::default() }));
    let usage = s.swap_resource(Some(UsageSnapshot(std::sync::Arc::new(Default::default()))));
    let result = s.dispatch(command, params);
    s.swap_resource(catalog);
    s.swap_resource(budgets);
    s.swap_resource(usage);
    result
}

fn quote_mask(s: &mut Session) -> Json {
    priced(s, "run.quote", &run_params()).unwrap()
}

#[test]
fn painting_records_the_image_and_keeps_it_until_refit() {
    let mut s = painted();
    let picture = node(&s, PICTURE);
    let image = crate::split::image_of(&picture).unwrap();
    assert_eq!(over(&s), Some(Painted { hash: image.hash.to_string(), width: 100, height: 50 }));
    assert_eq!(status(&mut s), json!({"masks": []}));
    // More strokes over a changed image don't move the record: the change stays visible.
    swap_image(&mut s, 200, 100);
    let more = json!([{"size": 0.2, "hardness": 1.0, "points": [[0.5, 0.5]]}, {"size": 0.1, "hardness": 1.0, "points": [[0.1, 0.1]]}]);
    s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": more})).unwrap();
    assert_eq!(over(&s).unwrap().hash, image.hash.to_string());
    // Clearing forgets it; the next strokes record the image there now.
    s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": []})).unwrap();
    assert_eq!(over(&s), None);
    s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": more})).unwrap();
    assert_eq!((over(&s).unwrap().width, over(&s).unwrap().height), (200, 100));
    // Nothing to record before the image has run.
    let mut s = created();
    s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": serde_json::from_str::<Json>(STROKE).unwrap()})).unwrap();
    assert_eq!(over(&s), None);
}

#[test]
fn a_new_image_of_the_same_shape_marks_the_mask_stale_without_blocking_a_run() {
    let mut s = painted();
    assert_eq!(quote_mask(&mut s)["allowed"], true);
    swap_image(&mut s, 200, 100);
    assert_eq!(status(&mut s), json!({"masks": [{"id": MASK, "binding": "changed"}]}));
    let q = quote_mask(&mut s);
    assert_eq!(q["allowed"], true, "{q}");
    // Fitting onto the same shape has nothing to move.
    let kept = only_stroke(&s);
    assert_eq!(s.dispatch("mask.refit", &json!({"canvas": CANVAS, "id": MASK, "fit": true})).unwrap(), json!({"changed": true}));
    assert_eq!(only_stroke(&s), kept);
    s.dispatch("edit.undo", &json!({})).unwrap();
    // Keeping the strokes binds them to the new image.
    assert_eq!(s.dispatch("mask.refit", &json!({"canvas": CANVAS, "id": MASK, "fit": false})).unwrap(), json!({"changed": true}));
    assert_eq!(status(&mut s), json!({"masks": []}));
    assert_eq!(s.dispatch("mask.refit", &json!({"canvas": CANVAS, "id": MASK, "fit": false})).unwrap(), json!({"changed": false}));
}

#[test]
fn a_reshaped_image_blocks_a_run_until_the_strokes_are_kept_or_fitted() {
    let mut s = painted();
    let corner = json!([{"size": 0.2, "hardness": 1.0, "points": [[0.0, 0.0]]}]);
    s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": corner})).unwrap();
    // 100×50 → 100×100.
    swap_image(&mut s, 100, 100);
    assert_eq!(status(&mut s), json!({"masks": [{"id": MASK, "binding": "reshaped"}]}));
    let q = quote_mask(&mut s);
    assert_eq!(q["allowed"], false, "{q}");
    let [reason] = q["blocked"].as_array().unwrap().as_slice() else { panic!("{q}") };
    assert!(reason.as_str().unwrap().starts_with(&format!("node {MASK} [mask_reshaped]")), "{reason}");
    let mut start = run_params();
    start["accept"] = json!({"token": q["token"], "partial": false, "unpriced_jobs": 0, "amounts": {}});
    s.register_run_host(|_| panic!("a reshaped mask must not reach the host")).unwrap();
    let refused = priced(&mut s, "run.start", &start).unwrap_err();
    assert!(refused.message.contains("[mask_reshaped]"), "{refused}");

    // Fitting keeps the old image whole, centred: its top-left corner is a quarter down.
    let before = s.document().clone();
    assert_eq!(s.dispatch("mask.refit", &json!({"canvas": CANVAS, "id": MASK, "fit": true})).unwrap(), json!({"changed": true}));
    let fitted = only_stroke(&s);
    assert!(fitted.points[0][0].abs() < 1e-9 && (fitted.points[0][1] - 0.25).abs() < 1e-9, "{fitted:?}");
    assert!((fitted.size - 0.2).abs() < 1e-9, "the brush keeps its 20 px: {fitted:?}");
    assert_eq!((over(&s).unwrap().width, over(&s).unwrap().height), (100, 100));
    assert_eq!(quote_mask(&mut s)["allowed"], true);
    // One undo step puts the stretched strokes back; keeping them binds them as they are.
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before);
    s.dispatch("mask.refit", &json!({"canvas": CANVAS, "id": MASK, "fit": false})).unwrap();
    assert_eq!(only_stroke(&s).points[0], [0.0, 0.0]);
    assert_eq!(quote_mask(&mut s)["allowed"], true);
}

#[test]
fn a_mask_inside_a_technique_never_blocks_its_instance() {
    // Published over a 100×50 picture, then fed a square one: the canvas can't refit the
    // version's mask, so the instance runs with the strokes as published.
    let mut s = painted();
    let version = CanvasId::from_bytes([20; 16]);
    let publish = json!({"canvas": CANVAS, "published": version, "seed": NodeId::from_bytes([21; 16]), "technique": nodecraft_types::TechniqueId::from_bytes([22; 16]),
        "name": "Masked", "inputs": [{"node": PICTURE, "name": "Picture"}], "outputs": [{"node": MASK, "name": "Mask"}]});
    s.dispatch("technique.publish", &publish).unwrap();
    let placed = NodeId::from_bytes([23; 16]);
    s.dispatch("technique.place", &json!({"canvas": CANVAS, "version": version, "id": placed, "pos": {"x": 0, "y": 900}})).unwrap();
    let feed = NodeId::from_bytes([24; 16]);
    import(&mut s, feed, 100, 100, [10, 20, 30, 255]);
    let wire =
        json!({"canvas": CANVAS, "edge": {"id": edge(25), "from": {"node": feed, "port": "out"}, "to": {"node": placed, "port": "picture"}, "order": 0}});
    s.dispatch("edge.connect", &wire).unwrap();
    let q = priced(&mut s, "run.quote", &json!({"canvas": CANVAS, "mode": "selected", "nodes": [placed]})).unwrap();
    assert_eq!(q["allowed"], true, "{q}");
}

#[test]
fn fitting_onto_another_shape_keeps_the_margins_in_pixels() {
    let stroke = Stroke { size: 0.1, hardness: 1.0, erase: false, points: vec![[0.25, 0.5]] };
    // 100×50 with 100 px on the right (frame 200×50) → 100×100 (frame 200×100).
    let margins = Margins { right: 100, ..Margins::default() };
    let [fitted] = binding::fit(std::slice::from_ref(&stroke), ((100, 50), margins), ((100, 100), margins)).try_into().unwrap();
    assert!((fitted.points[0][0] - 0.25).abs() < 1e-9 && (fitted.points[0][1] - 0.5).abs() < 1e-9, "{fitted:?}");
    assert!((fitted.size - 0.1).abs() < 1e-9);
    // Fitting a wide image into a narrow one halves it, and the brush with it.
    let [fitted] = binding::fit(&[stroke], ((100, 50), Margins::default()), ((50, 100), Margins::default())).try_into().unwrap();
    assert!((fitted.points[0][0] - 0.25).abs() < 1e-9 && (fitted.points[0][1] - 0.5).abs() < 1e-9, "{fitted:?}");
    assert!((fitted.size - 0.05).abs() < 1e-9, "{fitted:?}");
}

#[test]
fn a_mask_saved_before_images_were_recorded_is_never_stale() {
    let s = painted();
    // As older projects store it: strokes only.
    let mut older = node(&s, MASK);
    older.config.insert(CONFIG.into(), Value::Text(r#"{"strokes":[{"size":0.2,"hardness":1.0,"points":[[0.5,0.5]]}]}"#.into()));
    let mut project = s.document().clone();
    Change::SetNode { canvas: CANVAS, node: older }.apply(&mut project).unwrap();
    let mut s = Session::new(project).unwrap();
    swap_image(&mut s, 100, 100);
    assert_eq!(status(&mut s), json!({"masks": []}));
    assert_eq!(quote_mask(&mut s)["allowed"], true);
    let error = s.dispatch("mask.refit", &json!({"canvas": CANVAS, "id": MASK, "fit": true})).unwrap_err();
    assert!(error.message.contains("keep the strokes"), "{}", error.message);
    s.dispatch("mask.refit", &json!({"canvas": CANVAS, "id": MASK, "fit": false})).unwrap();
    assert_eq!((over(&s).unwrap().width, over(&s).unwrap().height), (100, 100));
}

#[test]
fn refit_needs_a_painted_mask_over_an_image_with_a_size() {
    let mut s = created();
    let refit = json!({"canvas": CANVAS, "id": MASK, "fit": false});
    assert!(s.dispatch("mask.refit", &refit).unwrap_err().message.contains("nothing is painted"));
    s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": serde_json::from_str::<Json>(STROKE).unwrap()})).unwrap();
    assert!(s.dispatch("mask.refit", &refit).unwrap_err().message.contains("run the image"));
    assert!(s.dispatch("mask.refit", &json!({"canvas": CANVAS, "id": IMAGE, "fit": false})).is_err(), "only masks");
    assert_eq!(s.dispatch("mask.status", &json!({"canvas": CanvasId::from_bytes([9; 16])})).unwrap_err().kind, ErrorKind::NotFound);
}

#[test]
fn a_cut_out_counts_as_marked_when_transparent_areas_are_included() {
    for (alpha, accepted) in [(0u8, true), (255, false)] {
        let mut s = session();
        import(&mut s, PICTURE, 16, 16, [10, 20, 30, alpha]);
        let create = json!({"canvas": CANVAS, "from": {"node": PICTURE, "port": "out"}, "expand": EXPANDED, "mask": MASK, "edges": [edge(1), edge(2)], "pos": {"x": 400, "y": 0}});
        s.dispatch("mask.create", &create).unwrap();
        // No margins and no strokes: only the image's own transparency can mark anything.
        let result = s.dispatch("mask.edit", &edit("a new background", None));
        assert_eq!(result.is_ok(), accepted, "alpha {alpha}: {result:?}");
        if accepted {
            s.dispatch("edit.undo", &json!({})).unwrap();
            s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": MASK, "name": "transparent", "value": {"type": "bool", "value": false}})).unwrap();
            assert!(s.dispatch("mask.edit", &edit("a new background", None)).unwrap_err().message.contains("paint the area"));
        }
    }
}

mod bypassed {
    //! A mask fed by a bypassed card (#1258) is painted over what comes past it, as a run reads it.
    use super::*;
    use crate::live_actions::{apply, compute, pending};

    const CROP: NodeId = NodeId::from_bytes([9; 16]);

    /// Live rounds until the local cards have what they make.
    fn settle(s: &mut Session) {
        for _ in 0..12 {
            let Some(job) = pending(s, CANVAS, &std::collections::BTreeMap::new()).unwrap() else { return };
            let outcome = compute(job).unwrap();
            assert!(apply(s, outcome).unwrap(), "the round recorded");
        }
        panic!("still pending");
    }

    fn bypass(s: &mut Session, node: NodeId, bypassed: bool) {
        s.dispatch("node.bypass_set", &json!({"canvas": CANVAS, "nodes": [node], "bypassed": bypassed})).unwrap();
    }

    fn paint(s: &mut Session, points: [f64; 2]) {
        let stroke = json!([{"size": 0.2, "hardness": 1.0, "points": [points]}]);
        s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": stroke})).unwrap();
    }

    fn refit(s: &mut Session, fit: bool) {
        assert_eq!(s.dispatch("mask.refit", &json!({"canvas": CANVAS, "id": MASK, "fit": fit})).unwrap(), json!({"changed": true}));
    }

    fn marked(s: &Session) -> Option<Margins> {
        strokes(&node(s, MASK)).unwrap().margins
    }

    fn mask_hash(s: &Session) -> nodecraft_types::Blake3 {
        nodecraft_exec::staleness::input_hash(s.document().canvases().get(&CANVAS).unwrap(), s.kinds(), MASK).unwrap()
    }

    /// A 100×50 picture → its left half (a Crop) → a mask with one stroke in its middle.
    fn cropped() -> Session {
        let mut s = session();
        import(&mut s, PICTURE, 100, 50, [90, 90, 90, 255]);
        for (id, kind, x) in [(CROP, "image.crop", 400), (MASK, ID, 800)] {
            s.dispatch("node.create", &json!({"canvas": CANVAS, "id": id, "kind": kind, "pos": {"x": x, "y": 0}})).unwrap();
        }
        let half = Value::Number(nodecraft_types::Number::new(0.5).unwrap());
        s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": CROP, "name": "width", "value": half})).unwrap();
        for (n, from, to) in [(1, PICTURE, CROP), (2, CROP, MASK)] {
            let wire = json!({"id": edge(n), "from": {"node": from, "port": "out"}, "to": {"node": to, "port": "image"}, "order": 0});
            s.dispatch("edge.connect", &json!({"canvas": CANVAS, "edge": wire})).unwrap();
        }
        settle(&mut s);
        paint(&mut s, [0.5, 0.5]);
        settle(&mut s);
        assert_eq!((over(&s).unwrap().width, over(&s).unwrap().height), (50, 50));
        s
    }

    /// A 100×50 picture with 100 px more on its right → a mask with one stroke in the picture's middle.
    fn expanded() -> Session {
        let mut s = session();
        import(&mut s, PICTURE, 100, 50, [90, 90, 90, 255]);
        let create = json!({"canvas": CANVAS, "from": {"node": PICTURE, "port": "out"}, "expand": EXPANDED, "mask": MASK, "edges": [edge(1), edge(2)], "pos": {"x": 400, "y": 0}});
        s.dispatch("mask.create", &create).unwrap();
        paint(&mut s, [0.5, 0.5]);
        s.dispatch("mask.margins_set", &margins_json(0, 100)).unwrap();
        settle(&mut s);
        assert!((only_stroke(&s).points[0][0] - 0.25).abs() < 1e-9);
        s
    }

    /// The mask can't be run while it isn't where it was painted. (`mask_edit102.rs` has the paid edit
    /// that uses it.)
    fn refused(s: &mut Session) {
        assert_eq!(status(s), json!({"masks": [{"id": MASK, "binding": "reshaped"}]}));
        let alone = json!({"canvas": CANVAS, "mode": "selected", "nodes": [MASK]});
        let q = priced(s, "run.quote", &alone).unwrap();
        assert_eq!(q["allowed"], false, "{q}");
        let [reason] = q["blocked"].as_array().unwrap().as_slice() else { panic!("{q}") };
        assert!(reason.as_str().unwrap().starts_with(&format!("node {MASK} [mask_reshaped]")), "{reason}");
        let mut start = alone.clone();
        start["accept"] = json!({"token": q["token"], "partial": false, "unpriced_jobs": 0, "amounts": {}});
        let _ = s.register_run_host(|_| panic!("a reshaped mask must not reach the host"));
        let said = priced(s, "run.start", &start).unwrap_err();
        assert!(said.message.contains("[mask_reshaped]"), "{said}");
    }

    fn allowed(s: &mut Session) {
        assert_eq!(status(s), json!({"masks": []}));
        let q = priced(s, "run.quote", &json!({"canvas": CANVAS, "mode": "selected", "nodes": [MASK]})).unwrap();
        assert_eq!(q["allowed"], true, "{q}");
    }

    #[test]
    fn bypassing_a_crop_stops_a_run_until_the_strokes_are_kept_or_fitted() {
        let mut s = cropped();
        allowed(&mut s);
        let (stored, hash) = (node(&s, MASK).config, mask_hash(&s));
        bypass(&mut s, CROP, true);
        refused(&mut s);
        // Switched back, the mask is as it was, and so is what it made.
        bypass(&mut s, CROP, false);
        allowed(&mut s);
        assert_eq!((node(&s, MASK).config, mask_hash(&s)), (stored, hash));
        // 50×50 onto 100×50: centred, the brush keeps its 10 px.
        bypass(&mut s, CROP, true);
        refit(&mut s, true);
        assert_eq!((over(&s).unwrap().width, over(&s).unwrap().height, marked(&s)), (100, 50, None));
        assert!((only_stroke(&s).points[0][0] - 0.5).abs() < 1e-9 && (only_stroke(&s).size - 0.1).abs() < 1e-9, "{:?}", only_stroke(&s));
        allowed(&mut s);
        // Now it is the crop that has another shape.
        bypass(&mut s, CROP, false);
        refused(&mut s);
    }

    #[test]
    fn a_mask_painted_past_a_bypassed_crop_records_the_whole_picture() {
        let mut s = cropped();
        s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": []})).unwrap();
        bypass(&mut s, CROP, true);
        paint(&mut s, [0.9, 0.5]);
        assert_eq!((over(&s).unwrap().width, over(&s).unwrap().height), (100, 50));
        allowed(&mut s);
        bypass(&mut s, CROP, false);
        refused(&mut s);
    }

    /// Without the margins the same strokes are somewhere else, though the image is the same.
    #[test]
    fn bypassing_an_expand_card_with_margins_stops_a_run_until_the_strokes_are_kept_or_fitted() {
        let mut s = expanded();
        allowed(&mut s);
        let (stored, hash) = (node(&s, MASK).config, mask_hash(&s));
        bypass(&mut s, EXPANDED, true);
        refused(&mut s);
        bypass(&mut s, EXPANDED, false);
        allowed(&mut s);
        assert_eq!((node(&s, MASK).config, mask_hash(&s)), (stored, hash));

        bypass(&mut s, EXPANDED, true);
        refit(&mut s, true);
        assert!((only_stroke(&s).points[0][0] - 0.5).abs() < 1e-9 && (only_stroke(&s).size - 0.2).abs() < 1e-9, "{:?}", only_stroke(&s));
        assert_eq!(marked(&s), Some(Margins::default()), "placed on the picture alone");
        allowed(&mut s);
        // Back with its margins, the strokes are to be moved again, and end where they began.
        bypass(&mut s, EXPANDED, false);
        refused(&mut s);
        refit(&mut s, true);
        assert!((only_stroke(&s).points[0][0] - 0.25).abs() < 1e-9 && (only_stroke(&s).size - 0.1).abs() < 1e-9, "{:?}", only_stroke(&s));
        assert_eq!(marked(&s), None);
        allowed(&mut s);
    }

    #[test]
    fn an_expand_card_without_margins_can_be_bypassed_freely() {
        let mut s = painted();
        settle(&mut s);
        bypass(&mut s, EXPANDED, true);
        allowed(&mut s);
        paint(&mut s, [0.5, 0.5]);
        assert_eq!(marked(&s), None);
    }

    #[test]
    fn strokes_painted_while_the_margins_are_bypassed_stay_on_the_picture_when_these_change() {
        let mut s = expanded();
        s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": []})).unwrap();
        bypass(&mut s, EXPANDED, true);
        // The margins there aren't now mark nothing.
        assert!(s.dispatch("mask.edit", &edit("more beach", None)).unwrap_err().message.contains("paint the area"));
        paint(&mut s, [0.5, 0.5]);
        assert_eq!(marked(&s), Some(Margins::default()));
        s.dispatch("mask.margins_set", &margins_json(0, 300)).unwrap();
        assert!((only_stroke(&s).points[0][0] - 0.5).abs() < 1e-9, "they aren't in those margins");
        allowed(&mut s);
        bypass(&mut s, EXPANDED, false);
        refused(&mut s);
        refit(&mut s, true);
        // 100 px of picture and 300 px beside it.
        assert!((only_stroke(&s).points[0][0] - 0.125).abs() < 1e-9, "{:?}", only_stroke(&s));
        // Strokes in the margins move with them, bypassed or not.
        bypass(&mut s, EXPANDED, true);
        s.dispatch("mask.margins_set", &margins_json(0, 100)).unwrap();
        bypass(&mut s, EXPANDED, false);
        allowed(&mut s);
        assert!((only_stroke(&s).points[0][0] - 0.25).abs() < 1e-9, "{:?}", only_stroke(&s));
    }

    /// Strokes saved before masks recorded their image don't say what they were painted over: what the
    /// mask is wired to is what they were painted over, as far as the switch goes.
    #[test]
    fn older_strokes_are_checked_against_the_bypassed_cards_picture() {
        let mut s = cropped();
        let mut older = node(&s, MASK);
        older.config.insert(CONFIG.into(), Value::Text(r#"{"strokes":[{"size":0.2,"hardness":1.0,"points":[[0.5,0.5]]}]}"#.into()));
        s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": []})).unwrap();
        let mut project = s.document().clone();
        Change::SetNode { canvas: CANVAS, node: older }.apply(&mut project).unwrap();
        let mut s = Session::new(project).unwrap();
        allowed(&mut s);
        s.dispatch("node.bypass_set", &json!({"canvas": CANVAS, "nodes": [CROP], "bypassed": true})).unwrap();
        refused(&mut s);
    }

    #[test]
    fn margins_in_a_mask_are_bounded() {
        let stored = |left: u64| {
            format!(r#"{{"strokes":[{{"size":0.2,"hardness":1.0,"points":[[0.5,0.5]]}}],"margins":{{"left":{left},"top":0,"right":0,"bottom":0}}}}"#)
        };
        assert!(Strokes::parse(&stored(4096)).is_ok());
        for bad in [4097, u64::from(u32::MAX), u64::MAX] {
            assert!(Strokes::parse(&stored(bad)).is_err(), "{bad}");
        }
    }
}

/// The image can't be looked at while the storage is in use. That isn't "nothing is marked".
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_cut_out_is_not_called_unmarked_while_the_storage_is_busy() {
    use crate::export::busy::{on_disk, while_busy};
    let mut s = session();
    // Its own colour: what an image is found to be is remembered for the whole process.
    let rgba = [91, 17, 63, 0];
    import(&mut s, PICTURE, 16, 16, rgba);
    let create = json!({"canvas": CANVAS, "from": {"node": PICTURE, "port": "out"}, "expand": EXPANDED, "mask": MASK, "edges": [edge(1), edge(2)], "pos": {"x": 400, "y": 0}});
    s.dispatch("mask.create", &create).unwrap();
    let png = nodecraft_media::encode_png(16, 16, &rgba.repeat(256), &nodecraft_media::Limits::default()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let assets = on_disk(dir.path(), &[&png]);
    let run = |s: &Session| {
        let context = Context { assets: &assets, ..s.context(crate::commands::Phase::Dispatch) };
        (context.commands.get("mask.edit")?.run)(&context, &edit("a new background", None))
    };
    assert_eq!(while_busy(&assets, None, || run(&s)).err(), Some(crate::export::storage_busy()));
    assert!(run(&s).is_ok());
    // Paint is enough: the image isn't asked.
    s.dispatch("node.mask_set", &json!({"canvas": CANVAS, "id": MASK, "strokes": serde_json::from_str::<Json>(STROKE).unwrap()})).unwrap();
    assert!(while_busy(&assets, None, || run(&s)).is_ok());
}
