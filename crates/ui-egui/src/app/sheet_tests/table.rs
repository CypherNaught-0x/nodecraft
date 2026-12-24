//! Rows from a table (#1251): cells pasted, files dropped or chosen, the dialog that shows where the
//! columns go, and what comes of them. Real files, keys and clicks; no provider is ever asked.
use super::super::appearance::look_tests::{Shell, save_both, shell};
use super::super::tool_escape_tests::while_workers_ask;
use super::batch::batch_making;
use super::*;
use crate::theme::ThemeKind;

/// Two free models: one with settings of several kinds, one with none.
const MODELS: &str = r#"
[[model]]
id = "mock-sketch"
provider = "mock"
provider_model = "mock-image"
label = "Mock sketch"
description = "Public deterministic test fixture with settings"
quality = 1
latency_s = 0
pricing = { type = "free" }
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]
[[model.params.params]]
name = "aspect"
label = "Aspect"
control = { type = "choice", options = [{ value = "1:1", label = "Square" }, { value = "16:9", label = "Wide" }] }
default = { type = "text", value = "1:1" }
[[model.params.params]]
name = "steps"
label = "Steps"
control = { type = "unsigned", min = "1", max = "80" }
default = { type = "unsigned", value = "30" }
[[model.params.params]]
name = "cfg"
label = "Guidance"
control = { type = "slider", min = 1.0, max = 15.0, step = 0.5 }
default = { type = "number", value = 7.0 }
[[model.params.params]]
name = "seed"
label = "Seed"
control = { type = "seed" }

[[model]]
id = "mock-plain"
provider = "mock"
provider_model = "mock-image"
label = "Mock plain"
description = "Public deterministic test fixture without settings"
quality = 1
latency_s = 0
pricing = { type = "free" }
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]
"#;
const CELLS: &str = "Prompt\tSteps\tAspect\tNotes\r\na red fox\t20\tWide\tfor the cover\r\n\"two foxes,\none asleep\"\t40\tSquare\t\r\n";

fn table_app(prompts: &[&str]) -> NodeCraftApp {
    let prompts: Vec<String> = prompts.iter().map(|prompt| (*prompt).to_owned()).collect();
    let mut app = app_with(MODELS, "mock-sketch", batch_making(), &[], &prompts);
    if prompts.is_empty() {
        app.session.dispatch("sheet.create", &json!({"canvas": S, "title": "Foxes"})).unwrap();
    }
    app
}

/// The sheet with these rows, open.
fn table(prompts: &[&str]) -> Harness<'static, NodeCraftApp> {
    let app = table_app(prompts);
    let mut h = Harness::builder().with_size(Vec2::new(1200.0, 850.0)).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.state_mut().open_canvas(S);
    h.run_steps(6);
    h
}

fn paste(h: &mut Harness<'static, NodeCraftApp>, text: &str) {
    h.event(egui::Event::Paste(text.into()));
    h.run_steps(6);
}

/// Frames until a dialog or a notice says what became of a file. The window that says a file is still
/// being read, which a slow computer shows, has a Cancel too.
fn read(h: &mut Harness<'static, NodeCraftApp>) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while h.state().sheet.import.is_reading() || (h.query_by_label("Cancel").is_none() && h.state().notice.is_none()) {
        assert!(Instant::now() < deadline, "the table is never read");
        std::thread::sleep(Duration::from_millis(5));
        h.run_steps(2);
    }
    h.run_steps(6);
}

fn open(h: &Harness<'static, NodeCraftApp>) -> bool {
    h.query_by_label("Cancel").is_some()
}

fn says(h: &Harness<'static, NodeCraftApp>, words: &str) -> bool {
    h.query_all_by_label_contains(words).next().is_some()
}

/// Where the column `name` goes, as a screen reader hears it.
fn goes(h: &Harness<'static, NodeCraftApp>, name: &str) -> String {
    h.get_by_role_and_label(Role::ComboBox, &format!("{name} goes to")).value().unwrap_or_default()
}

/// Brings a part of the dialog into view and clicks it.
fn choose(h: &mut Harness<'static, NodeCraftApp>, role: Role, label: &str) {
    h.get_by_role_and_label(role, label).scroll_to_me();
    h.run_steps(30);
    let at = h.get_by_role_and_label(role, label).rect().center();
    h.hover_at(at);
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
    }
    h.run_steps(8);
}

/// Asks for a file with a table. A fixed number of frames follows: the window doesn't come to rest while a
/// slow computer shows that it reads.
fn from_table(h: &mut Harness<'static, NodeCraftApp>) {
    reach(h, "From a table\u{2026}");
    choose(h, Role::Button, "From a table\u{2026}");
}

fn param(h: &Harness<'static, NodeCraftApp>, row: usize, name: &str) -> Option<Value> {
    let session = &h.state().session;
    let id = rows_of(session)[row];
    session.document().canvases().get(&S).unwrap().nodes().get(&id).unwrap().params.get(name).cloned()
}

fn unsigned(value: u64) -> Option<Value> {
    Some(Value::Unsigned(nodecraft_types::Unsigned(value)))
}

fn text(value: &str) -> Option<Value> {
    Some(Value::Text(value.into()))
}

/// A file in the system's folder for such things, gone with the test.
fn file(name: &str, bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(name);
    std::fs::write(&path, bytes).unwrap();
    (folder, path)
}

#[derive(Debug)]
struct Dropped(std::path::PathBuf);
impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        Err("a table is read by its path".into())
    }
}

fn drop_on(h: &mut Harness<'static, NodeCraftApp>, paths: &[&std::path::Path]) {
    for path in paths {
        h.input_mut().dropped_files.push(Arc::new(Dropped(path.to_path_buf())));
    }
    h.run_steps(1);
    read(h);
}

/// Like any dropped file, a table is looked at outside of egui's input lock, which a release build would
/// otherwise wait for without end.
#[test]
fn a_dropped_table_is_looked_at_with_egui_unlocked() {
    #[derive(Debug)]
    struct Asking(egui::Context, std::path::PathBuf);
    impl egui::DroppedFile for Asking {
        fn path(&self) -> &std::path::Path {
            self.0.input(|i| i.time);
            &self.1
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            panic!("a dropped file must not be read whole")
        }
    }
    let mut h = table(&["first"]);
    let (_folder, path) = file("a.csv", b"Prompt\na fox\n");
    let ctx = h.ctx.clone();
    h.input_mut().dropped_files.push(Arc::new(Asking(ctx, path)));
    h.run_steps(1);
    read(&mut h);
    assert!(open(&h) && says(&h, "a fox"));
}

#[test]
fn copied_cells_become_rows_in_one_undo_step_with_the_keyboard_alone() {
    let mut h = table(&["first"]);
    let before = h.state().session.document().clone();
    paste(&mut h, CELLS);
    assert!(says(&h, "Rows from a table") && says(&h, "2 rows, 4 columns"));
    assert_eq!(["Prompt", "Steps", "Aspect", "Notes"].map(|name| goes(&h, name)), ["Prompt", "Steps", "Aspect", "Leave out"]);
    assert!(says(&h, "two foxes"), "the first rows are shown");
    assert_eq!(h.state().session.document(), &before, "nothing is added before the answer");
    h.key_press(egui::Key::Enter);
    h.run_steps(6);
    assert!(!open(&h));
    assert_eq!(prompts(h.state(), S), ["first", "a red fox", "two foxes,\none asleep"]);
    assert_eq!((param(&h, 1, "steps"), param(&h, 1, "aspect")), (unsigned(20), text("16:9")));
    assert_eq!((param(&h, 2, "steps"), param(&h, 2, "aspect")), (unsigned(40), text("1:1")));
    assert_eq!(h.state().notice.as_deref(), Some("Added 2 rows."));
    assert_eq!(h.state().notices.kind_of("Added 2 rows."), Some(super::notices::NoticeKind::Success));
    // Nothing runs, and nothing asks to.
    assert!(h.state().run_confirm.is_none() && h.state().runs.as_ref().unwrap().jobs().is_empty());
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(6);
    assert_eq!(h.state().session.document().canvases(), before.canvases(), "one step takes all of it back");
}

#[test]
fn a_paste_into_a_field_goes_into_the_field() {
    let mut h = table(&["first"]);
    h.get_by_role(Role::MultilineTextInput).focus();
    h.run_steps(4);
    h.key_press(egui::Key::End);
    paste(&mut h, " one\ttwo");
    assert!(!open(&h));
    assert!(h.get_by_role(Role::MultilineTextInput).value().unwrap().starts_with("first one"));
    assert_eq!(prompts(h.state(), S).len(), 1);
}

#[test]
fn escape_and_cancel_leave_the_sheet_as_it_was() {
    let mut h = table(&["first"]);
    let before = h.state().session.document().clone();
    paste(&mut h, CELLS);
    h.key_press(egui::Key::Escape);
    h.run_steps(6);
    assert!(!open(&h));
    paste(&mut h, CELLS);
    choose(&mut h, Role::Button, "Cancel");
    assert!(!open(&h) && h.state().notice.is_none());
    assert_eq!(h.state().session.document(), &before);
    // Copied cards are no table, and blank text is nothing.
    paste(&mut h, " \r\n\t\n");
    assert!(!open(&h));
}

#[test]
fn a_chosen_file_is_read_as_spreadsheet_programs_write_it() {
    let mut h = table(&["first"]);
    // UTF-16 with a byte order mark, as "Unicode text" is saved; then semicolons in Windows-1252.
    let wide: Vec<u8> = [0xFF, 0xFE].into_iter().chain("Prompt\tSteps\r\nein Füchslein\t12\r\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
    let (_folder, path) = file("wide.txt", &wide);
    h.state_mut().sheet.import.answer = Some(path);
    from_table(&mut h);
    read(&mut h);
    choose(&mut h, Role::Button, "Add 1 row");
    let (_folder, path) = file("shots.csv", b"Beschreibung;Guidance;Steps\r\n\"M\xE4rchen; \"\"alt\"\"\";7,5;15\r\n");
    h.state_mut().notice = None;
    drop_on(&mut h, &[&path]);
    assert!(says(&h, "shots.csv") && says(&h, "Windows-1252"));
    assert_eq!(goes(&h, "Guidance"), "Guidance");
    choose(&mut h, Role::Button, "Add 1 row");
    assert_eq!(prompts(h.state(), S), ["first", "ein Füchslein", "Märchen; \"alt\""]);
    assert_eq!(param(&h, 1, "steps"), unsigned(12));
    let Some(Value::Number(cfg)) = param(&h, 2, "cfg") else { panic!("{:?}", param(&h, 2, "cfg")) };
    assert!((f64::from(cfg) - 7.5).abs() < 1e-9);
}

#[test]
fn what_a_setting_does_not_take_is_named_with_its_row_and_column() {
    let mut h = table(&["first"]);
    paste(&mut h, "Prompt\tSteps\tAspect\na fox\t500\tWide\nan owl\t20\tTall\na cat\t20\tWide\n\t\t\n");
    assert!(says(&h, "2 rows can\u{2019}t be used"));
    assert!(says(&h, "Row 2, Steps: \u{201c}500\u{201d}") && says(&h, "Row 3, Aspect: \u{201c}Tall\u{201d}"), "rows count as in the table");
    choose(&mut h, Role::Button, "Add 1 row");
    assert_eq!(prompts(h.state(), S), ["first", "a cat"]);
    assert!(h.state().notice.as_deref().unwrap().starts_with("Added 1 row."), "{:?}", h.state().notice);
    let said = h.state().notice.clone().unwrap();
    assert_eq!(h.state().notices.kind_of(&said), Some(super::notices::NoticeKind::Warning), "some were left out: {said}");
    // With none left there is nothing to add, and Enter doesn't.
    h.state_mut().notice = None;
    paste(&mut h, "Prompt\tSteps\na fox\t500\n");
    assert!(h.get_by_role_and_label(Role::Button, "Add rows").accesskit_node().is_disabled());
    h.key_press(egui::Key::Enter);
    h.run_steps(6);
    assert!(open(&h) && prompts(h.state(), S).len() == 2);
}

#[test]
fn columns_are_placed_by_hand_and_a_place_takes_one() {
    let mut h = table(&["first"]);
    paste(&mut h, "Idea\tCount\tOther\na fox\t20\tan owl\n");
    assert_eq!(["Idea", "Count", "Other"].map(|name| goes(&h, name)), ["Leave out", "Leave out", "Prompt"]);
    choose(&mut h, Role::ComboBox, "Idea goes to");
    choose(&mut h, Role::RadioButton, "Prompt");
    assert_eq!(["Idea", "Count", "Other"].map(|name| goes(&h, name)), ["Prompt", "Leave out", "Leave out"]);
    // The list by keyboard: Escape closes it and not the dialog.
    h.get_by_role_and_label(Role::ComboBox, "Count goes to").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Space);
    h.run_steps(6);
    assert!(egui::Popup::is_any_open(&h.ctx));
    h.key_press(egui::Key::Escape);
    h.run_steps(6);
    assert!(!egui::Popup::is_any_open(&h.ctx) && open(&h));
    choose(&mut h, Role::ComboBox, "Count goes to");
    choose(&mut h, Role::RadioButton, "Steps");
    assert_eq!(goes(&h, "Count"), "Steps");
    choose(&mut h, Role::Button, "Add 1 row");
    assert_eq!((prompts(h.state(), S), param(&h, 1, "steps")), (vec!["first".to_owned(), "a fox".to_owned()], unsigned(20)));
}

#[test]
fn the_first_row_and_the_split_are_the_persons_to_say() {
    let mut h = table(&["first"]);
    paste(&mut h, "a fox, asleep\nan owl, awake\n");
    assert!(says(&h, "Rows from a table"));
    choose(&mut h, Role::ComboBox, "What separates the columns");
    choose(&mut h, Role::RadioButton, "Nothing: each line is one prompt");
    let headed = h.get_by_role_and_label(Role::CheckBox, "The first row is headings").accesskit_node().toggled();
    assert_eq!(headed, Some(egui::accesskit::Toggled::False));
    choose(&mut h, Role::CheckBox, "The first row is headings");
    assert!(says(&h, "1 row, 1 column"));
    choose(&mut h, Role::CheckBox, "The first row is headings");
    choose(&mut h, Role::Button, "Add 2 rows");
    assert_eq!(prompts(h.state(), S), ["first", "a fox, asleep", "an owl, awake"]);
}

#[test]
fn a_template_writes_the_prompts_from_the_columns() {
    let mut h = table(&["first"]);
    paste(&mut h, "Colour\tPlace\tSteps\nred\tsnow\t20\nblue\t\t25\n");
    choose(&mut h, Role::CheckBox, "Write the prompts from a template");
    let field = h.get_by_role_and_label(Role::TextInput, "Template");
    assert!(field.value().unwrap().contains("{{Colour}}"), "it starts with the columns");
    field.focus();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.event(egui::Event::Text("a {{colour}} fox".into()));
    h.run_steps(6);
    assert_eq!(goes(&h, "Colour"), "{{colour}}");
    assert!(says(&h, "a red fox"));
    // Pasting into the template goes there.
    paste(&mut h, " in {{place}}");
    assert_eq!((goes(&h, "Place"), goes(&h, "Steps")), ("{{place}}".into(), "Steps".into()));
    // Off and on again: the settings stay where they are.
    choose(&mut h, Role::CheckBox, "Write the prompts from a template");
    assert_eq!(goes(&h, "Steps"), "Steps");
    choose(&mut h, Role::CheckBox, "Write the prompts from a template");
    choose(&mut h, Role::Button, "Add 2 rows");
    assert_eq!(prompts(h.state(), S)[1], "a red fox in snow");
}

#[test]
fn a_column_that_was_left_out_stays_out() {
    let mut h = table(&["first"]);
    paste(&mut h, "Colour\tPlace\tSteps\nred\tsnow\t20\n");
    choose(&mut h, Role::CheckBox, "Write the prompts from a template");
    choose(&mut h, Role::ComboBox, "Steps goes to");
    choose(&mut h, Role::RadioButton, "Leave out");
    assert_eq!(goes(&h, "Steps"), "Leave out");
    h.get_by_role_and_label(Role::TextInput, "Template").focus();
    h.run_steps(2);
    h.key_press(egui::Key::End);
    h.event(egui::Event::Text(" fox".into()));
    h.run_steps(6);
    assert!(says(&h, "red snow fox"));
    assert_eq!((goes(&h, "Colour"), goes(&h, "Steps")), ("{{Colour}}".into(), "Leave out".into()));
    for _ in 0..2 {
        choose(&mut h, Role::CheckBox, "Write the prompts from a template");
        assert_eq!(goes(&h, "Steps"), "Leave out");
    }
    choose(&mut h, Role::Button, "Add 1 row");
    assert_eq!((prompts(h.state(), S)[1].as_str(), param(&h, 1, "steps")), ("red snow fox", param(&h, 0, "steps")));
}

#[test]
fn a_column_put_on_a_variable_is_the_prompt_again_without_the_template() {
    let mut h = table(&["first"]);
    paste(&mut h, "Idea\tNotes\tSteps\na fox\tfor the cover of the spring issue\t20\nan owl\tfor the back page\t25\n");
    choose(&mut h, Role::ComboBox, "Notes goes to");
    choose(&mut h, Role::RadioButton, "Leave out");
    let switch = "Write the prompts from a template";
    choose(&mut h, Role::CheckBox, switch);
    h.get_by_role_and_label(Role::TextInput, "Template").focus();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.event(egui::Event::Text("{{subject}} asleep".into()));
    h.run_steps(6);
    choose(&mut h, Role::ComboBox, "Idea goes to");
    choose(&mut h, Role::RadioButton, "{{subject}}");
    assert!(says(&h, "a fox asleep"));
    let places = |h: &Harness<'static, NodeCraftApp>| ["Idea", "Notes", "Steps"].map(|name| goes(h, name));
    for _ in 0..2 {
        choose(&mut h, Role::CheckBox, switch);
        assert_eq!(places(&h), ["Prompt", "Leave out", "Steps"], "what was left out stays out, though it has more to say");
        choose(&mut h, Role::CheckBox, switch);
        assert_eq!(places(&h), ["{{subject}}", "Leave out", "Steps"]);
    }
    choose(&mut h, Role::CheckBox, switch);
    choose(&mut h, Role::Button, "Add 2 rows");
    assert_eq!(prompts(h.state(), S), ["first", "a fox", "an owl"]);
}

#[test]
fn a_variable_that_is_gone_takes_nothing_from_a_new_guess() {
    let mut h = table(&["first"]);
    paste(&mut h, "Idea\tSteps\na fox\t20\nan owl\t25\n");
    choose(&mut h, Role::CheckBox, "Write the prompts from a template");
    choose(&mut h, Role::ComboBox, "Idea goes to");
    choose(&mut h, Role::RadioButton, "{{Idea}}");
    choose(&mut h, Role::CheckBox, "Write the prompts from a template");
    for _ in 0..2 {
        choose(&mut h, Role::CheckBox, "The first row is headings");
    }
    assert_eq!((goes(&h, "Idea"), goes(&h, "Steps")), ("Prompt".into(), "Steps".into()));
}

#[test]
fn copied_cells_under_a_word_for_files_have_headings() {
    let mut h = table(&["first"]);
    paste(&mut h, "Image\tIdea\nfox.png\ta red fox in snow\nowl.png\tan owl\n");
    assert_eq!((goes(&h, "Image"), goes(&h, "Idea")), ("Leave out".into(), "Prompt".into()));
    choose(&mut h, Role::Button, "Add 2 rows");
    assert_eq!(prompts(h.state(), S), ["first", "a red fox in snow", "an owl"]);
    // Where they stand for a style they are a cell like any other, and with commas part of a prompt.
    paste(&mut h, "photo\ta red fox\npainting\tan owl\n");
    choose(&mut h, Role::Button, "Add 2 rows");
    paste(&mut h, "photo, a red fox\nowl.png, an owl\n");
    choose(&mut h, Role::Button, "Add 2 rows");
    assert_eq!(prompts(h.state(), S)[3..], ["a red fox", "an owl", "photo, a red fox", "owl.png, an owl"]);
}

/// The form of App mode has the window: what is dropped then belongs to nothing behind it.
#[test]
fn a_table_dropped_on_an_open_form_changes_nothing() {
    let mut h = super::super::app_mode_tests::opened();
    let before = h.state().session.document().clone();
    let (_folder, path) = file("a.csv", b"Prompt\na fox\n");
    h.input_mut().dropped_files.push(Arc::new(Dropped(path)));
    h.run_steps(6);
    assert!(h.state().app_mode.is_some() && !h.state().drop_pending());
    assert!(h.state().sheet.import.waits_for_nothing() && h.query_by_label("Rows from a table").is_none());
    assert_eq!(h.state().session.document(), &before);
}

#[test]
fn a_column_of_prompts_wins_over_the_template_of_the_last_row() {
    let mut h = table(&["first"]);
    paste(&mut h, "Colour\tSteps\nred\t20\n");
    choose(&mut h, Role::CheckBox, "Write the prompts from a template");
    choose(&mut h, Role::Button, "Add 1 row");
    assert_eq!(prompts(h.state(), S), ["first", "red"]);
    let template = |h: &Harness<'static, NodeCraftApp>| h.get_by_role_and_label(Role::CheckBox, "Write the prompts from a template").accesskit_node().toggled();
    paste(&mut h, "Colour\tSteps\nblue\t20\n");
    assert_eq!(template(&h), Some(egui::accesskit::Toggled::True), "the last row came from one");
    h.key_press(egui::Key::Escape);
    h.run_steps(6);
    paste(&mut h, "Prompt\tColour\nan owl\tblue\n");
    assert_eq!((template(&h), goes(&h, "Prompt")), (Some(egui::accesskit::Toggled::False), "Prompt".into()));
    choose(&mut h, Role::Button, "Add 1 row");
    assert_eq!(prompts(h.state(), S)[2], "an owl");
}

#[test]
fn pasted_lines_with_commas_and_quotes_are_prompts_as_they_are() {
    let mut h = table(&["first"]);
    let lines = ["a red fox in snow, photo, 35mm", "a cat on a sofa, painting, soft light", "an owl, sketch", "\"STOP\""];
    paste(&mut h, &lines.join("\n"));
    choose(&mut h, Role::Button, "Add 4 rows");
    assert_eq!(prompts(h.state(), S)[1..], lines);
}

#[test]
fn an_empty_sheet_offers_it_and_a_column_names_the_model() {
    let mut h = table(&[]);
    let (_folder, path) = file("start.csv", b"Prompt,Model,Steps\na fox,Mock sketch,9\nan owl,mock-plain,\na cat,Somebody else,\n");
    h.state_mut().sheet.import.answer = Some(path);
    from_table(&mut h);
    read(&mut h);
    assert_eq!((goes(&h, "Model"), goes(&h, "Steps")), ("Model".into(), "Steps".into()), "the settings of the models it names");
    assert!(says(&h, "Row 4, Model: \u{201c}Somebody else\u{201d}"));
    assert_eq!(h.get_by_role_and_label(Role::ComboBox, "What the rows make").value().as_deref(), Some("Images"));
    choose(&mut h, Role::Button, "Add 2 rows");
    assert_eq!(prompts(h.state(), S), ["a fox", "an owl"]);
    assert_eq!((param(&h, 0, "model"), param(&h, 0, "steps")), (text("mock-sketch"), unsigned(9)));
}

#[test]
fn files_that_are_no_table_say_what_to_do() {
    let mut h = table(&["first"]);
    let before = h.state().session.document().clone();
    let (folder, csv) = file("a.csv", b"Prompt\na fox\n");
    let other = folder.path().join("b.png");
    std::fs::write(&other, b"no picture").unwrap();
    let movie = folder.path().join("IMG_0001.MOV");
    std::fs::write(&movie, b"no video").unwrap();
    let book = folder.path().join("c.xlsx");
    std::fs::write(&book, b"PK\x03\x04").unwrap();
    let binary = folder.path().join("d.csv");
    std::fs::write(&binary, b"PK\x03\x04\x00\x00\x00\x00\x00").unwrap();
    let empty = folder.path().join("e.csv");
    std::fs::write(&empty, b"").unwrap();
    let gone = folder.path().join("gone.csv");
    let inside = folder.path().join("folder.csv");
    std::fs::create_dir(&inside).unwrap();
    let cases: [(&[&std::path::Path], &str); 7] = [
        (&[&csv, &other], "without other files"),
        (&[&movie, &csv], "without other files"),
        (&[&book], "save the sheet as CSV"),
        (&[&binary], "d.csv can\u{2019}t be used"),
        (&[&empty], "e.csv is empty"),
        (&[&gone], "gone.csv can\u{2019}t be read"),
        (&[&inside], "isn\u{2019}t a file"),
    ];
    for (paths, words) in cases {
        h.state_mut().notice = None;
        drop_on(&mut h, paths);
        let said = h.state().notice.clone().unwrap_or_default();
        assert!(said.contains(words) && !open(&h), "{words}: {said}");
        assert!(!said.contains(&*folder.path().to_string_lossy()), "no folders in a message");
    }
    assert_eq!(h.state().session.document(), &before);
    // A table that is broken inside opens the dialog, where it can be split in another way.
    h.state_mut().notice = None;
    let broken = folder.path().join("f.csv");
    std::fs::write(&broken, b"Prompt,Steps\n\"a fox,20\n").unwrap();
    drop_on(&mut h, &[&broken]);
    assert!(open(&h) && h.get_by_role_and_label(Role::Button, "Add rows").accesskit_node().is_disabled());
    h.key_press(egui::Key::Escape);
    h.run_steps(6);
    assert_eq!(h.state().session.document(), &before);
}

#[test]
fn a_table_opened_while_a_sheet_is_shown_is_rows_and_a_canvas_keeps_it_as_a_source() {
    let (_folder, path) = file("a.csv", b"Prompt\na fox\n");
    let mut h = table(&["first"]);
    assert!(h.state_mut().take_table(&egui::Context::default(), std::slice::from_ref(&path)));
    h.state_mut().open_canvas(C);
    assert!(!h.state_mut().take_table(&egui::Context::default(), &[path]));
    h.run_steps(4);
    assert!(!open(&h), "a sheet that was left asks nothing");
}

#[test]
fn somebody_who_may_only_look_is_told_before_anything_is_read() {
    let mut h = table(&["first"]);
    h.state_mut().session.set_access(nodecraft_engine::access::Access::new(nodecraft_sync::Role::View, None).unwrap());
    h.run_steps(4);
    let (_folder, path) = file("a.csv", b"Prompt\na fox\n");
    type Way<'a> = &'a dyn Fn(&mut Harness<'static, NodeCraftApp>);
    let ways: [Way<'_>; 3] = [&|h| paste(h, CELLS), &|h| drop_on(h, &[&path]), &|h| h.state_mut().choose_table()];
    for way in ways {
        h.state_mut().notice = None;
        way(&mut h);
        assert!(!open(&h) && h.state().notice.as_deref().unwrap_or_default().contains("view"), "{:?}", h.state().notice);
    }
    // Taken away while the dialog is open, the command itself refuses.
    h.state_mut().session.set_access(nodecraft_engine::access::Access::new(nodecraft_sync::Role::Edit, None).unwrap());
    paste(&mut h, CELLS);
    h.state_mut().session.set_access(nodecraft_engine::access::Access::new(nodecraft_sync::Role::View, None).unwrap());
    h.key_press(egui::Key::Enter);
    h.run_steps(6);
    assert_eq!(prompts(h.state(), S), ["first"]);
}

#[test]
fn a_large_table_is_read_by_a_worker_and_its_limit_is_named() {
    let mut h = table(&["first"]);
    let mut cells = String::from("Prompt\tSteps\n");
    for n in 0..900 {
        cells.push_str(&format!("a fox number {n} in a wide field of tall grass, seen from the side, at the end of the day\t{}\n", n % 80 + 1));
    }
    h.event(egui::Event::Paste(cells));
    h.step();
    read(&mut h);
    while_workers_ask(&mut h, 6);
    choose(&mut h, Role::Button, "Add 900 rows");
    assert_eq!(prompts(h.state(), S).len(), 901);
    // More rows than the sheet has room for: said, and nothing is cut off.
    let more: String = (0..200).map(|n| format!("one more fox {n}\n")).collect();
    paste(&mut h, &more);
    assert!(open(&h) && h.get_by_role_and_label(Role::Button, "Add rows").accesskit_node().is_disabled());
    assert!(says(&h, "1000"), "the limit is named");
}

/// The answers can be pressed and every part reached in the smallest windows and at twice the size.
#[test]
fn the_dialog_fits_small_windows() {
    for (size, scale) in [(Vec2::new(640.0, 400.0), 1.0), (Vec2::new(320.0, 200.0), 1.0), (Vec2::new(640.0, 400.0), 2.0), (Vec2::new(1200.0, 850.0), 2.0)] {
        let mut h = table(&["first"]);
        h.set_size(size);
        h.ctx.set_zoom_factor(scale);
        h.run_steps(8);
        paste(&mut h, CELLS);
        let screen = h.ctx.content_rect();
        for (role, label) in
            [(Role::ComboBox, "Aspect goes to"), (Role::CheckBox, "The first row is headings"), (Role::Button, "Cancel"), (Role::Button, "Add 2 rows")]
        {
            h.get_by_role_and_label(role, label).scroll_to_me();
            h.run_steps(30);
            let rect = h.get_by_role_and_label(role, label).rect();
            assert!(screen.expand(0.5).contains_rect(rect), "{label} at {rect:?} in {screen:?} at {scale}");
        }
        choose(&mut h, Role::ComboBox, "Notes goes to");
        assert!(egui::Popup::is_any_open(&h.ctx));
        choose(&mut h, Role::RadioButton, "Guidance");
        assert_eq!(goes(&h, "Notes"), "Guidance", "{size:?}");
        h.key_press(egui::Key::Escape);
        h.run_steps(6);
        assert!(!open(&h));
        // Without rows the sheet offers all its ways in, however little room there is.
        let rows = rows_of(&h.state().session);
        h.state_mut().session.dispatch("sheet.rows_remove", &json!({"canvas": S, "rows": rows})).unwrap();
        h.run_steps(8);
        let (_folder, path) = file("a.csv", b"Prompt\na fox\n");
        h.state_mut().sheet.import.answer = Some(path);
        choose(&mut h, Role::Button, "From a table\u{2026}");
        read(&mut h);
        assert!(open(&h), "{size:?} at {scale}");
    }
}

/// `NODECRAFT_SHOTS=/abs/folder … nextest run --run-ignored only -E 'test(pictures_of_rows_from_a_table)'`.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_rows_from_a_table() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS").map(std::path::PathBuf::from) else { return };
    const FOXES: &str = "Prompt\tAspect\tSteps\tGuidance\tReference\tNotes\nA red fox asleep under a fern, soft morning light\tWide\t30\t7\tfern.png\tcover\nTwo foxes playing in tall grass, backlit\tSquare\t40\t6,5\tgrass.png\t\nA fox looking out of a train window in the rain\tWide\t24\t\t\tpage 4\nA fox made of folded paper on a wooden desk\tSquare\t30\t8\t\t\n";
    const BAD: &str = "Prompt\tAspect\tSteps\tSeed\nA red fox asleep under a fern\tWide\t30\t1\nTwo foxes in tall grass\tTall\t40\t2\nA fox in a train\tWide\t500\t3\nA fox of folded paper\tSquare\tmany\t4\nA fox at a night market\tWide\t30\t-5\nFox tracks in snow\tPanorama\t30\t6\nAn old fox\tSquare\t30\t7\n";
    let at = |size: Vec2, scale: f32, prompts: &[&str]| -> Shell {
        let mut h = shell(table_app(prompts), size, ThemeKind::Dark);
        h.state_mut().open_canvas(S);
        h.ctx.set_zoom_factor(scale);
        h.run_steps(8);
        h
    };
    let large = Vec2::new(1200.0, 850.0);
    let rows = ["A fox crossing a frozen river at dusk, wide shot"];
    let mut h = at(large, 1.0, &rows);
    paste(&mut h, FOXES);
    save_both(&mut h, &folder, "preview");
    h.get_by_role_and_label(Role::ComboBox, "Notes goes to").scroll_to_me();
    h.run_steps(30);
    choose(&mut h, Role::ComboBox, "Notes goes to");
    save_both(&mut h, &folder, "places");
    h.key_press(egui::Key::Escape);
    h.run_steps(8);
    choose(&mut h, Role::Button, "Add 4 rows");
    h.hover_at(Pos2::new(1.0, 1.0));
    h.run_steps(20);
    save_both(&mut h, &folder, "sheet-afterwards");
    let mut h = at(large, 1.0, &rows);
    paste(&mut h, BAD);
    h.get_all_by_label_contains("Row 3").next().unwrap().scroll_to_me();
    h.run_steps(30);
    save_both(&mut h, &folder, "unusable-rows");
    let mut h = at(large, 1.0, &rows);
    paste(&mut h, "Colour\tPlace\tSteps\nred\tsnow\t20\nsilver\ta train\t25\n");
    choose(&mut h, Role::CheckBox, "Write the prompts from a template");
    save_both(&mut h, &folder, "template");
    let mut h = at(large, 1.0, &[]);
    save_both(&mut h, &folder, "empty-sheet");
    paste(&mut h, FOXES);
    save_both(&mut h, &folder, "preview-empty-sheet");
    for (name, size, scale) in [("small-640", Vec2::new(640.0, 400.0), 1.0), ("small-320", Vec2::new(320.0, 200.0), 1.0), ("twice", large, 2.0)] {
        let mut h = at(size, scale, &rows);
        paste(&mut h, FOXES);
        save_both(&mut h, &folder, name);
        h.get_by_role_and_label(Role::ComboBox, "Steps goes to").scroll_to_me();
        h.run_steps(30);
        save_both(&mut h, &folder, &format!("{name}-columns"));
        let mut h = at(size, scale, &[]);
        save_both(&mut h, &folder, &format!("{name}-empty-sheet"));
    }
}
