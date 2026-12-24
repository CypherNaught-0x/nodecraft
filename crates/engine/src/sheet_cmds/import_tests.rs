use super::{MAX_COLUMNS, MAX_PROBLEMS};
use crate::sheet_cmds::MAX_ROWS;
use crate::{
    Session,
    calendar::Calendar,
    commands::{Registry, Resources},
    generation_catalog::GenerationCatalog,
};
use nodecraft_graph::{Canvas, Change, Project};
use nodecraft_types::{CanvasId, ErrorKind, NodeId, Number, ProjectId, Unsigned, Value};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

const SHEET: CanvasId = CanvasId::from_bytes([1; 16]);
const PLAIN: CanvasId = CanvasId::from_bytes([2; 16]);
const PICTURE: NodeId = NodeId::from_bytes([4; 16]);
const SDXL: &str = "comfyui.sdxl";
const FLUX: &str = "comfyui.flux-dev";

fn session() -> Session {
    let catalog = GenerationCatalog::builtin().unwrap();
    let kinds = catalog.registry().unwrap();
    let mut resources = Resources::default();
    resources.insert(catalog.run_catalog());
    resources.insert(catalog);
    let mut project = Project::new(ProjectId::from_bytes([9; 16]), "Sheets").unwrap();
    Change::AddCanvas { canvas: Canvas::new(PLAIN, "Canvas") }.apply(&mut project).unwrap();
    let mut s = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources);
    s.dispatch("sheet.create", &json!({"canvas": SHEET, "title": "Shots"})).unwrap();
    s
}

/// A sheet with one SDXL row, "first".
fn with_row() -> (Session, NodeId) {
    let mut s = session();
    let made = import(&mut s, 5, json!([{"to": "prompt"}, {"to": "model"}]), json!([["first", SDXL]]), json!({})).unwrap();
    let row = serde_json::from_value(made["rows"][0].clone()).unwrap();
    (s, row)
}

fn seed(n: u8) -> NodeId {
    NodeId::from_bytes([n; 16])
}

fn import(s: &mut Session, n: u8, columns: Json, rows: Json, more: Json) -> Result<Json, nodecraft_types::Error> {
    let mut params = json!({"canvas": SHEET, "seed": seed(n), "columns": columns, "rows": rows});
    for (name, value) in more.as_object().unwrap() {
        params[name] = value.clone();
    }
    s.dispatch("sheet.rows_import", &params)
}

fn listed(s: &mut Session) -> Vec<Json> {
    s.dispatch("sheet.rows", &json!({"canvas": SHEET})).unwrap()["rows"].as_array().unwrap().clone()
}

fn prompts(s: &mut Session) -> Vec<String> {
    listed(s).iter().map(|row| row["prompt"].as_str().unwrap_or_default().to_owned()).collect()
}

fn param(s: &Session, id: &Json, name: &str) -> Option<Value> {
    let id: NodeId = serde_json::from_value(id.clone()).unwrap();
    s.document().canvases().get(&SHEET).unwrap().nodes().get(&id).unwrap().params.get(name).cloned()
}

fn setting(name: &str) -> Json {
    json!({"to": "setting", "name": name})
}

/// Wires a picture into every row.
fn share_a_picture(s: &mut Session) {
    let node = s.kinds().get("source.image").unwrap().descriptor().instantiate(PICTURE, &BTreeMap::new()).unwrap();
    s.dispatch("node.add", &json!({"canvas": SHEET, "node": node})).unwrap();
    s.dispatch("sheet.reference_wire", &json!({"canvas": SHEET, "seed": seed(90), "reference": PICTURE})).unwrap();
}

#[test]
fn rows_come_with_their_prompt_model_and_settings_in_one_undo_step() {
    let (mut s, first) = with_row();
    let revision = s.revision();
    let made = import(
        &mut s,
        10,
        json!([{"to": "prompt"}, setting("cfg"), setting("steps"), setting("seed"), {"to": "model"}]),
        json!([["=HYPERLINK(\"x\")", "7,5", "20.0", "42", ""], ["", null, "", "", ""], ["שלום @fox", 8, 30, true, "flux.1 [DEV] (local)"], ["two\nlines"]]),
        json!({"skip_unusable": true}),
    )
    .unwrap();
    assert_eq!((&made["count"], &made["blank"], &made["unusable"]), (&json!(2), &json!(1), &json!(1)));
    // FLUX has no guidance, so its cell can't mean anything; `true` is no seed.
    let problems = made["problems"].as_array().unwrap();
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert_eq!(problems[0], json!({"row": 3, "column": 2, "value": "8", "problem": "FLUX.1 [dev] (local) has no setting `cfg`"}));
    assert_eq!((&problems[1]["column"], &problems[1]["value"]), (&json!(4), &json!("true")));
    assert_eq!(prompts(&mut s), ["first", "=HYPERLINK(\"x\")", "two\nlines"], "nothing is evaluated");
    let rows = made["rows"].as_array().unwrap();
    assert_eq!(param(&s, &rows[0], "cfg"), Some(Value::Number(Number::new(7.5).unwrap())));
    assert_eq!(param(&s, &rows[0], "steps"), Some(Value::Unsigned(Unsigned(20))));
    assert_eq!(param(&s, &rows[0], "seed"), Some(Value::Unsigned(Unsigned(42))));
    assert_eq!(param(&s, &rows[1], "steps"), Some(Value::Unsigned(Unsigned(30))), "a blank cell keeps what the copied row has");
    assert!(listed(&mut s).iter().all(|row| row["result"] == "none"), "nothing ran");
    assert_eq!(s.revision(), revision + 1);
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(listed(&mut s)[0]["id"], json!(first));
    assert_eq!(listed(&mut s).len(), 1, "one undo step");
}

#[test]
fn an_unusable_row_refuses_them_all_unless_it_may_be_left_out() {
    let (mut s, _) = with_row();
    let columns = json!([{"to": "prompt"}, setting("steps")]);
    let rows = json!([["a", "20"], ["b", "500"], ["", "20"]]);
    let refused = import(&mut s, 10, columns.clone(), rows.clone(), json!({})).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::InvalidInput);
    assert!(refused.message.contains("row 2, column 2 (\"500\"): Steps is a whole number from 1 to 80; 2 rows can't be used"), "{}", refused.message);
    assert_eq!(prompts(&mut s), ["first"]);
    let revision = s.revision();
    let dry = import(&mut s, 10, columns.clone(), rows.clone(), json!({"dry_run": true})).unwrap();
    assert_eq!((dry["count"].as_u64(), dry["unusable"].as_u64(), dry["fits"].as_bool(), dry["room"].as_u64()), (Some(1), Some(2), Some(true), Some(999)));
    assert_eq!(dry["problems"][1], json!({"row": 3, "column": 1, "value": null, "problem": "the prompt is empty"}));
    assert_eq!(dry["preview"], json!([{"row": 1, "prompt": "a", "model": "SDXL (local)", "settings": [{"label": "Steps", "value": "20"}]}]));
    assert_eq!(s.revision(), revision);
    let made = import(&mut s, 10, columns.clone(), rows, json!({"skip_unusable": true})).unwrap();
    assert_eq!(made["rows"].as_array().unwrap().len(), 1);
    assert_eq!(prompts(&mut s), ["first", "a"]);
    // The same seed again, and a table with nothing usable at all.
    assert_eq!(import(&mut s, 10, columns.clone(), json!([["a", "20"]]), json!({})).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(import(&mut s, 11, columns.clone(), json!([["", ""]]), json!({})).unwrap_err().message, "no row of the table can be used");
    assert_eq!(import(&mut s, 11, columns, json!([["", ""]]), json!({"dry_run": true})).unwrap()["fits"], false);
}

#[test]
fn a_model_is_found_by_name_and_named_when_it_cannot_be() {
    let (mut s, _) = with_row();
    s.swap_resource(Some(Calendar::fixed("2030-01-01".parse().unwrap())));
    let video = GenerationCatalog::builtin().unwrap().models("generation.video").next().unwrap().id.clone();
    let retired = "google-gemini-images.2.5-flash";
    let table = json!([["a", "SDXL (LOCAL)"], ["b", FLUX], ["c", "no such model"], ["d", video], ["e", retired]]);
    let made = import(&mut s, 10, json!([{"to": "prompt"}, {"to": "model"}]), table, json!({"skip_unusable": true})).unwrap();
    let models: Vec<Json> = listed(&mut s).iter().map(|row| row["model"].clone()).collect();
    assert_eq!(models, [SDXL, SDXL, FLUX]);
    let says: Vec<&str> = made["problems"].as_array().unwrap().iter().map(|problem| problem["problem"].as_str().unwrap()).collect();
    assert_eq!(says[0], "there is no model called no such model");
    assert!(says[1].ends_with("makes videos, and these rows make images"), "{}", says[1]);
    assert!(says[2].contains("was switched off by its provider"), "{}", says[2]);
    // What both models have carries over; the rest is the new model's own.
    let steps = import(&mut s, 11, json!([{"to": "prompt"}, {"to": "model"}, setting("aspect_ratio")]), json!([["a", FLUX, "wide 16:9"]]), json!({})).unwrap();
    assert_eq!(param(&s, &steps["rows"][0], "aspect_ratio"), Some(Value::Text("16:9".into())));
}

#[test]
fn a_model_without_room_for_the_shared_reference_is_a_problem_of_its_row() {
    let mut s = session();
    let columns = json!([{"to": "prompt"}, {"to": "model"}]);
    import(&mut s, 5, columns.clone(), json!([["one", FLUX], ["two", FLUX]]), json!({})).unwrap();
    share_a_picture(&mut s);
    let made = import(&mut s, 10, columns, json!([["three", ""], ["four", SDXL]]), json!({"skip_unusable": true})).unwrap();
    assert_eq!(made["problems"][0]["problem"], "SDXL (local) can't take a reference that every row has");
    let rows = listed(&mut s);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2]["references"][0]["node"], json!(PICTURE), "new rows get the shared reference");
}

#[test]
fn columns_fill_the_variables_of_a_template() {
    let (mut s, _) = with_row();
    let columns = json!([{"to": "variable", "name": "colour"}, {"to": "variable", "name": "animal"}, setting("steps")]);
    let table = json!([["red", "{{fox}}", "20"], ["", "cat", ""]]);
    let made = import(&mut s, 10, columns.clone(), table.clone(), json!({"template": "a {{colour}} {{ animal }}"})).unwrap();
    assert_eq!(prompts(&mut s), ["first", "a red {{fox}}", "a  cat"], "a value is never read as a template");
    let rows = listed(&mut s);
    assert_eq!(rows[1]["expansion"], json!({"values": {"colour": "red", "animal": "{{fox}}"}, "copy": null}));
    assert_eq!(param(&s, &made["rows"][0], "steps"), Some(Value::Unsigned(Unsigned(20))));
    for (template, says) in [
        (json!({}), "need the `template`"),
        (json!({"template": "a {{colour}} {{animal}} {{size}}"}), "`{{size}}`, which no column fills"),
        (json!({"template": "a {{colour}}"}), "doesn't use `{{animal}}`"),
        (json!({"template": "a {{colour"}), "no closing"),
    ] {
        let refused = import(&mut s, 11, columns.clone(), table.clone(), template).unwrap_err();
        assert!(refused.message.contains(says), "{}", refused.message);
    }
    let both = import(&mut s, 11, json!([{"to": "prompt"}]), json!([["x"]]), json!({"template": "y"})).unwrap_err();
    assert!(both.message.contains("not both"));
    let long = import(&mut s, 11, json!([{"to": "variable", "name": "x"}]), json!([["x".repeat(4097)]]), json!({"template": "{{x}}"})).unwrap_err();
    assert!(long.message.contains("4096 bytes"));
    // Rows can also keep the prompt of the row they copy, or all say the template.
    import(&mut s, 12, json!([setting("steps")]), json!([["21"], ["22"]]), json!({})).unwrap();
    assert_eq!(prompts(&mut s)[3..], ["a  cat", "a  cat"]);
    assert_eq!(listed(&mut s)[3]["expansion"], Json::Null);
    import(&mut s, 13, json!([setting("steps")]), json!([["21"]]), json!({"template": "all"})).unwrap();
    assert_eq!(prompts(&mut s)[5], "all");
}

#[test]
fn rows_go_after_the_one_named_and_an_empty_sheet_takes_a_kind() {
    let mut s = session();
    let made = import(&mut s, 5, json!([{"to": "prompt"}]), json!([["one"], ["three"]]), json!({"kind": "generation.video"})).unwrap();
    assert!(listed(&mut s).iter().all(|row| row["kind"] == "generation.video"));
    import(&mut s, 6, json!([{"to": "prompt"}]), json!([["two"]]), json!({"after": made["rows"][0]})).unwrap();
    assert_eq!(prompts(&mut s), ["one", "two", "three"]);
    assert!(import(&mut s, 7, json!([{"to": "prompt"}]), json!([["x"]]), json!({"kind": "generation.image"})).is_err());
}

#[test]
fn hostile_and_oversized_tables_are_refused_with_the_reason() {
    let (mut s, _) = with_row();
    let prompt = json!([{"to": "prompt"}]);
    let refused = |s: &mut Session, columns: &Json, rows: Json| import(s, 10, columns.clone(), rows, json!({})).unwrap_err();
    for (columns, rows, says) in [
        (json!([]), json!([["x"]]), "1 to 64 columns"),
        (json!(vec![json!({"to": "prompt"}); MAX_COLUMNS + 1]), json!([["x"]]), "1 to 64 columns"),
        (json!([{"to": "prompt"}, {"to": "prompt"}]), json!([["x"]]), "same place"),
        (json!([setting("steps"), setting("steps")]), json!([["1"]]), "same place"),
        (json!([setting("prompt")]), json!([["x"]]), "aren't settings"),
        (json!([{"to": "setting"}]), json!([["x"]]), "needs a `name`"),
        (json!([{"to": "model", "name": "x"}]), json!([["x"]]), "no `name`"),
        (json!([{"to": "variable", "name": "a b"}]), json!([["x"]]), "can't name a variable"),
        (prompt.clone(), json!([]), "no rows"),
        (prompt.clone(), json!([["a", "b"]]), "2 cells for 1 columns"),
        (prompt.clone(), json!(vec![json!(["x"]); MAX_ROWS + 1]), "at most 1000 rows"),
        (json!([setting("nothing")]), json!([["x"]]), "no setting `nothing`"),
    ] {
        let error = refused(&mut s, &columns, rows);
        assert!(error.message.contains(says), "{says}: {}", error.message);
    }
    for (rows, says) in [
        (json!([["x"], [["nested"]]]), "params.rows[1]: a row is a list of texts"),
        (json!([["x"], "y"]), "params.rows[1]"),
        (json!({"0": ["x"]}), "params.rows: wrong type"),
    ] {
        let error = refused(&mut s, &prompt, rows);
        assert!(error.kind == ErrorKind::InvalidInput && error.message.contains(says), "{says}: {}", error.message);
    }
    assert!(import(&mut s, 10, prompt.clone(), json!([["x"]]), json!({"canvas": PLAIN})).unwrap_err().message.contains("isn't a sheet"));
    assert!(super::check_size(&json!({"rows": [["x".repeat(1024 * 1024)]]})).is_ok());
    for rows in [json!([["x".repeat(1024 * 1024 + 2048)]]), json!(vec![json!(vec!["x"; 20]); 1000])] {
        assert!(super::check_size(&json!({"rows": rows})).unwrap_err().message.contains("too large for one step"));
        assert!(import(&mut s, 10, prompt.clone(), rows, json!({})).is_err());
    }
    // Each of many rows of a long template is another copy of it.
    let long = "x".repeat(16 * 1024);
    let many = import(&mut s, 10, json!([setting("steps")]), json!(vec![json!(["20"]); 999]), json!({"template": long})).unwrap_err();
    assert_eq!(many.kind, ErrorKind::Overflow, "{}", many.message);
    // As many as fit, and not one more; every one of them wrong is told, in part.
    let full = import(&mut s, 10, prompt.clone(), json!(vec![json!(["x"]); 1000]), json!({"dry_run": true})).unwrap();
    assert_eq!((full["fits"].as_bool(), full["problem"].as_str().unwrap().contains("room for 999 more")), (Some(false), true));
    let wrong = import(&mut s, 10, json!([setting("steps")]), json!(vec![json!(["none"]); 1000]), json!({"dry_run": true})).unwrap();
    assert_eq!((wrong["unusable"].as_u64(), wrong["problems"].as_array().unwrap().len()), (Some(1000), MAX_PROBLEMS));
    let started = std::time::Instant::now();
    import(&mut s, 10, json!([{"to": "prompt"}, setting("steps"), setting("cfg")]), json!(vec![json!(["x", "20", "7,5"]); 999]), json!({})).unwrap();
    eprintln!("999 rows took {:?}", started.elapsed());
    assert_eq!(listed(&mut s).len(), MAX_ROWS);
    assert_eq!(import(&mut s, 11, prompt, json!([["x"]]), json!({})).unwrap_err().kind, ErrorKind::Overflow);
}
