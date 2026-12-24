//! Pictures of a sheet at work, for a person to look at beside the design:
//! `NODECRAFT_SHOTS=/abs/folder cargo xtask … nextest run --run-ignored only -E 'test(pictures_of_a_sheet)'`.
use super::super::appearance::look_tests::{Shell, save_both, shell};
use super::batch::{batch_making, images, models, set_model};
use super::*;
use crate::theme::ThemeKind;

const PROMPTS: [&str; 9] = [
    "A red fox asleep under a fern, soft morning light, shallow depth of field",
    "A red fox crossing a frozen river at dusk, wide shot",
    "Two foxes playing in tall grass, backlit",
    "Portrait of one old fox, studio light, plain ground",
    "A fox looking out of a train window in the rain",
    "A fox made of folded paper on a wooden desk, one lamp, long shadows, dust in the air, seen from slightly above",
    "Fox tracks in fresh snow, seen from above",
    "A fox at a night market, neon signs",
    "",
];

/// A picture that goes from one colour to another, so that a thumbnail can be told from a blank.
fn gradient(tint: [u8; 3]) -> Vec<u8> {
    let (w, h) = (96u32, 64u32);
    let shade = |tint: u8, part: u32| u8::try_from((u32::from(tint) * (40 + part)) / 200).unwrap_or(u8::MAX);
    let pixels: Vec<u8> = (0..h).flat_map(|y| (0..w).flat_map(move |x| [shade(tint[0], x + y), shade(tint[1], 160 - x), shade(tint[2], x), 255])).collect();
    nodecraft_media::encode_png(w, h, &pixels, &Default::default()).unwrap()
}

/// A result of `row` that shows `picture`.
fn result(session: &mut Session, row: NodeId, id: u8, picture: &[u8]) {
    let hash = session.import_asset(picture).unwrap();
    let image = Value::Media(nodecraft_types::AssetRef { hash, mime: "image/png".parse().unwrap(), meta: Default::default() });
    let node = session.document().canvases().get(&S).unwrap().nodes().get(&row).unwrap().clone();
    let outputs = node.outputs.iter().map(|port| if port.port_type.many { Value::List(vec![image.clone()]) } else { image.clone() }).collect();
    let made = nodecraft_graph::Generation::new(nodecraft_types::GenerationId::from_bytes([id; 16]), outputs);
    session.dispatch("run.record", &json!({"canvas": S, "results": [{"node": row, "generation": made}]})).unwrap();
}

/// A sheet in the middle of its work: results, one of them older, a row that failed, one that waits
/// for a decision, one that runs, and some that never ran.
pub(super) fn at_work(size: Vec2) -> Shell {
    let board = CanvasId::from_bytes([105; 16]);
    let prompts: Vec<String> = PROMPTS.map(str::to_owned).to_vec();
    let app = app_with(&models(), "mock-wide", batch_making(), &[(board, "Moodboard")], &prompts);
    let mut h = shell(app, Vec2::new(1200.0, 850.0), ThemeKind::Dark);
    h.state_mut().open_canvas(S);
    h.run_steps(4);
    let rows = rows_of(&h.state().session);
    set_model(&mut h, &rows[2..3], "mock-square");
    let shared = images(&mut h, 160, &["Fur study", "Palette"]);
    let session = &mut h.state_mut().session;
    session.dispatch("sheet.reference_wire", &json!({"canvas": S, "seed": NodeId::from_bytes([170; 16]), "reference": shared[0], "rows": [rows[0]]})).unwrap();
    for (n, (row, tint)) in [(0, [250, 150, 60]), (1, [90, 150, 230]), (1, [120, 180, 250]), (2, [160, 210, 90]), (3, [230, 120, 160])].into_iter().enumerate()
    {
        result(session, rows[row], u8::try_from(n + 1).unwrap(), &gradient(tint));
    }
    // Changed since: its result is out of date.
    session
        .dispatch("node.param_set", &json!({"canvas": S, "id": rows[3], "name": "prompt", "value": Value::Text(PROMPTS[3].replace("old", "very old"))}))
        .unwrap();
    for (row, model) in [(4, "mock-broken"), (5, "mock-mismatch"), (6, "mock-slow")] {
        set_model(&mut h, &rows[row..=row], model);
        h.state_mut().request_runs(vec![rows[row]], super::super::generate::RunKind::Generate).unwrap();
        frames_until(&mut h, |app| app.run_confirm.is_some());
        let label = h.get_by_label_contains("Generate for").accesskit_node().label().unwrap_or_default();
        h.get_by_role_and_label(Role::Button, &label).click();
        frames_until(&mut h, |app| {
            let runs = app.runs.as_ref().unwrap();
            runs.failure(S, rows[row]).is_some() || runs.card(S, rows[row]).held || (row == 6 && runs.card_status(S, rows[row]).is_some())
        });
    }
    h.state_mut().notice = None;
    h.state_mut().notices = Default::default();
    h.set_size(size);
    h.run_steps(8);
    h
}

fn shown(h: &mut Shell, name: &str) {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    let ctx = h.ctx.clone();
    for _ in 0..30 {
        h.state_mut().tick_runs(&ctx);
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    save_both(h, std::path::Path::new(&folder), name);
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_a_sheet() {
    for (at, size) in
        [("1440", Vec2::new(1440.0, 900.0)), ("1000", Vec2::new(1000.0, 700.0)), ("640", Vec2::new(640.0, 400.0)), ("320", Vec2::new(320.0, 200.0))]
    {
        let mut h = at_work(size);
        shown(&mut h, &format!("sheet-{at}"));
        for row in rows_of(&h.state().session).into_iter().take(2) {
            h.state_mut().selection.toggle(row);
        }
        shown(&mut h, &format!("sheet-{at}-chosen"));
        h.state_mut().sheet.mode = super::super::sheet_view::ViewMode::Grid;
        shown(&mut h, &format!("sheet-{at}-grid"));
    }
}

/// The menu of the sheet's tools, the settings beside the table and a template being written.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_a_sheets_tools() {
    for (at, size) in [("1440", Vec2::new(1440.0, 900.0)), ("640", Vec2::new(640.0, 400.0)), ("320", Vec2::new(320.0, 200.0))] {
        let mut h = at_work(size);
        for row in rows_of(&h.state().session).into_iter().take(2) {
            h.state_mut().selection.toggle(row);
        }
        h.run_steps(4);
        h.get_by_label(super::super::sheet_view::MORE).click();
        shown(&mut h, &format!("sheet-{at}-more"));
        h.key_press(egui::Key::Escape);
        h.run_steps(8);
        h.state_mut().sheet.settings = true;
        shown(&mut h, &format!("sheet-{at}-settings"));
        h.state_mut().sheet.settings = false;
        h.state_mut().selection.clear();
        h.run_steps(4);
        press(&mut h, Role::Button, "From template");
        let draft = h.state_mut().sheet.template.as_mut().unwrap();
        draft.text = "a {{colour}} fox at {{time}}".into();
        draft.variables[0].name = "colour".into();
        draft.variables[0].values = "red\nsilver".into();
        draft.variables.push(Default::default());
        draft.variables[1].name = "time".into();
        draft.variables[1].values = "dawn\ndusk".into();
        shown(&mut h, &format!("sheet-{at}-template"));
        h.state_mut().sheet.template = None;
        h.state_mut().sheet.filter = "nothing like it".into();
        shown(&mut h, &format!("sheet-{at}-none"));
        let rows = rows_of(&h.state().session);
        h.state_mut().session.dispatch("sheet.rows_remove", &json!({"canvas": S, "rows": rows})).unwrap();
        h.state_mut().sheet.filter.clear();
        shown(&mut h, &format!("sheet-{at}-empty"));
    }
}
