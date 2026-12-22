//! The list itself: it fills the window, shades each provider, says what it hides, follows the
//! keyboard, and lays out only the rows in view.
use super::*;
use egui_kittest::{Harness, kittest::Queryable};

const T: Tokens = crate::theme::DARK;

fn model(provider: &str, n: usize) -> String {
    format!(
        r#"
[[model]]
id = "{provider}.m{n:03}"
provider = "{provider}"
provider_model = "remote-{n}"
label = "{provider} model {n:03}"
description = "Public-safe catalog fixture"
latency_s = 4
quality = 3
[model.pricing]
type = "free"
[[model.modes]]
id = "generate"
output = "image"
[[model.modes.inputs]]
role = "prompt"
modality = "text"
min = 1
max = 1
inline = true
"#
    )
}

/// `each` models from each of the providers `a`, `b` and `comfyui`; every tenth can't be chosen.
fn picker(each: usize) -> (Catalog, ModelPicker) {
    let toml: String = ["a", "b", "comfyui"].iter().flat_map(|p| (0..each).map(|n| model(p, n))).collect();
    let catalog = Catalog::from_toml(&toml).unwrap();
    let blocked = |m: &ModelDescriptor| if m.id.ends_with("9") { Err("It takes no prompt from this card.".into()) } else { Ok(()) };
    let picker = ModelPicker::for_targets(&catalog, blocked).unwrap();
    (catalog, picker)
}

fn loras(count: usize, unavailable: Option<&str>) -> ServerSection {
    let entry = |n: usize| ServerEntry {
        group: "loras".into(),
        name: format!("lora-{n:04}.safetensors"),
        detail: "Runs through a built-in workflow".into(),
        unavailable: unavailable.map(str::to_owned),
    };
    ServerSection {
        server: Some("studio".into()),
        read: true,
        can_refresh: true,
        error: None,
        missing: Vec::new(),
        groups: vec![ServerGroup { label: "LoRAs".into(), entries: (0..count).map(entry).collect(), more: 0 }],
        workflows: Vec::new(),
    }
}

struct View {
    catalog: Catalog,
    picker: ModelPicker,
    outcome: Outcome,
}

fn harness_at(size: egui::Vec2, (catalog, picker): (Catalog, ModelPicker)) -> Harness<'static, View> {
    let mut h = Harness::builder().with_size(size).with_max_steps(200).build_ui_state(
        |ui, state: &mut View| {
            if state.outcome == Outcome::Open {
                state.outcome = state.picker.show(ui.ctx(), &state.catalog, &T);
            }
        },
        View { catalog, picker, outcome: Outcome::Open },
    );
    h.run();
    h
}
fn harness(content: (Catalog, ModelPicker)) -> Harness<'static, View> {
    harness_at(egui::vec2(1000.0, 1000.0), content)
}

fn window(h: &Harness<'static, View>) -> egui::Rect {
    egui::AreaState::load(&h.ctx, egui::Id::new("model_picker157")).unwrap().rect()
}
/// The model rows drawn, from the accessibility tree: their labels contain `text`.
fn drawn(h: &Harness<'static, View>, text: &str) -> usize {
    h.query_all_by_label_contains(text).count()
}
/// The highlighted row's button is drawn, wholly inside the window's list.
#[track_caller]
fn assert_highlight_in_view(h: &Harness<'static, View>, label: &str) {
    let row = h.get_by_label(label).rect();
    let list = window(h).with_min_y(h.get_by_label("Selectable only").rect().bottom());
    assert!(list.contains_rect(row), "{label} at {row:?} isn't in the list {list:?}");
}
/// Every filled rectangle painted in the groups' colour.
fn groups(h: &Harness<'static, View>) -> Vec<egui::Rect> {
    let filled = |shape: &egui::Shape| match shape {
        egui::Shape::Rect(rect) if rect.fill == T.canvas_bg => Some(rect.rect),
        _ => None,
    };
    let mut rects: Vec<_> = h.output().shapes.iter().filter_map(|clipped| filled(&clipped.shape)).collect();
    rects.sort_by(|a, b| a.top().total_cmp(&b.top()));
    rects
}

#[test]
fn the_list_takes_the_windows_height_and_follows_a_resize() {
    let mut h = harness(picker(40));
    let before = window(&h);
    assert!(before.height() >= T.model_picker_height, "opens at its default height: {before:?}");
    let last = |h: &Harness<'static, View>| h.query_all_by_label_contains("Selection tier 3/5").map(|n| n.rect().bottom()).fold(0.0, f32::max);
    assert!(last(&h) > before.bottom() - T.card_padding - T.control_row_height, "rows reach the bottom of the window");
    let rows = drawn(&h, "a model");

    // Drag the bottom edge down with the pointer.
    let from = before.center_bottom();
    let to = from + egui::vec2(0.0, 150.0);
    let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    for events in [vec![egui::Event::PointerMoved(from)], vec![press(from, true)], vec![egui::Event::PointerMoved(to)], vec![press(to, false)]] {
        h.input_mut().events.extend(events);
        h.step();
    }
    h.run();
    let after = window(&h);
    assert!(after.height() > before.height() + 100.0, "{before:?} to {after:?}");
    assert!(drawn(&h, "a model") > rows, "a taller window shows more models");
    assert!(last(&h) > after.bottom() - T.card_padding - T.control_row_height);
}

#[test]
fn each_provider_and_the_server_section_is_a_shaded_group_with_a_gap_after_it() {
    let (catalog, mut picker) = picker(1);
    picker = picker.with_server(loras(1, None), &catalog);
    let h = harness((catalog, picker));
    let groups = groups(&h);
    let headings = ["a", "b", "comfyui", "From ComfyUI server \"studio\""];
    assert_eq!(groups.len(), headings.len(), "{groups:?}");
    for (group, heading) in groups.iter().zip(headings) {
        assert!(group.contains_rect(h.get_by_label(heading).rect()), "{heading} is in its group");
    }
    assert!(groups[0].contains_rect(h.get_by_label("a model 000").rect()));
    assert!(groups[3].contains_rect(h.get_by_label("lora-0000.safetensors").rect()));
    for pair in groups.windows(2) {
        assert!(pair[1].top() - pair[0].bottom() >= T.control_gap, "{pair:?}");
    }
}

#[test]
fn the_toggle_says_how_many_it_hides_and_reveals_them() {
    let mut h = harness(picker(10));
    let note = "3 choices are hidden because they can't be used here. Turn off \"Selectable only\" to see them with the reason.";
    h.get_by_label(note);
    h.event(egui::Event::Text("model 009".into()));
    h.run();
    h.get_by_label("No matching models");
    h.get_by_label(note);
    h.get_by_label("Selectable only").click();
    h.run();
    assert!(h.query_by_label("No matching models").is_none() && h.query_by_label_contains("hidden because").is_none());
    assert_eq!(drawn(&h, "model 009"), 3);
    // Typing goes on in the search after the click.
    for _ in "model 009".chars() {
        h.key_press(egui::Key::Backspace);
    }
    h.event(egui::Event::Text("a model".into()));
    h.run();
    assert_eq!(h.state().picker.query(), "a model");
    assert_highlight_in_view(&h, "a model 000");
    h.state_mut().picker.set_query("model 009").unwrap();
    h.get_by_label("Selectable only").click();
    h.run();
    assert_eq!(drawn(&h, "model 009"), 0);
    // Nothing hidden and nothing found.
    let (catalog, mut picker) = picker(1);
    picker.set_query("nothing like this").unwrap();
    let h = harness((catalog, picker));
    h.get_by_label("No matching models");
    assert!(h.query_by_label_contains("hidden because").is_none());
    assert_eq!(hidden_note(1).unwrap(), "1 choice is hidden because it can't be used here. Turn off \"Selectable only\" to see it with the reason.");
}

#[test]
fn arrow_keys_scroll_the_highlighted_row_into_view_through_a_long_list() {
    let mut h = harness(picker(60));
    let mut seen = 1;
    assert_highlight_in_view(&h, "a model 000");
    loop {
        let before = h.state().picker.highlighted;
        h.key_press(egui::Key::ArrowDown);
        h.run();
        let now = h.state().picker.highlighted;
        if now == before {
            break;
        }
        seen += 1;
        let id = h.state().picker.choices[now.unwrap()].id.clone();
        let label = h.state().catalog.get(&id).unwrap().label.clone();
        assert_highlight_in_view(&h, &label);
    }
    assert_eq!(seen, 3 * 54, "every model that can be chosen was reached");
    h.key_press(egui::Key::Enter);
    h.run();
    assert_eq!(h.state().outcome, Outcome::Chosen("comfyui.m058".into()));
}

#[test]
fn a_key_press_brings_back_a_highlight_scrolled_far_out_of_view() {
    let mut h = harness(picker(60));
    let over = window(&h).center();
    h.input_mut().events.push(egui::Event::PointerMoved(over));
    for _ in 0..40 {
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        });
        h.run();
    }
    assert!(h.query_by_label("a model 001").is_none(), "scrolled away, so the row isn't laid out");
    h.key_press(egui::Key::ArrowDown);
    h.run();
    assert_highlight_in_view(&h, "a model 001");
}

#[test]
fn the_row_enter_would_take_is_in_view_after_the_list_changes() {
    // Everything from the first provider is unavailable, so with the filter off the highlight is
    // well below the top.
    let (catalog, _) = picker(30);
    let only_b = |m: &ModelDescriptor| if m.provider == "b" { Ok(()) } else { Err("Another card's model.".into()) };
    let picker = ModelPicker::for_targets(&catalog, only_b).unwrap();
    let mut h = harness((catalog, picker));
    assert_highlight_in_view(&h, "b model 000");
    h.get_by_label("Selectable only").click();
    h.run();
    assert_highlight_in_view(&h, "b model 000");
    h.event(egui::Event::Text("model 02".into()));
    h.run();
    assert_highlight_in_view(&h, "b model 020");
}

#[test]
fn a_server_list_of_thousands_lays_out_only_the_rows_in_view() {
    let (catalog, mut picker) = picker(1);
    picker = picker.with_server(loras(5_000, None), &catalog);
    let mut h = harness((catalog, picker));
    let few = 40;
    assert!((1..few).contains(&drawn(&h, ".safetensors")), "{} drawn", drawn(&h, ".safetensors"));
    // Jump the highlight thousands of rows ahead, to a row never drawn; the next key reveals it.
    let at = h.state().picker.rows.iter().position(|row| matches!(row, Row::ServerModel(0, 4_000))).unwrap();
    h.state_mut().picker.highlighted = None;
    h.state_mut().picker.server_highlight = Some(at);
    h.key_press(egui::Key::ArrowDown);
    for _ in 0..200 {
        h.step();
        assert!(drawn(&h, ".safetensors") < few, "{} drawn while scrolling", drawn(&h, ".safetensors"));
    }
    assert_highlight_in_view(&h, "lora-4001.safetensors");
    h.key_press(egui::Key::Enter);
    h.run();
    assert_eq!(h.state().outcome, Outcome::ServerModel { group: "loras".into(), name: "lora-4001.safetensors".into() });

    // The same list unavailable: hidden and counted, then all there without being laid out.
    let (catalog, picker) = self::picker(1);
    let picker = picker.with_server(loras(5_000, Some("A LoRA can't run on its own.")), &catalog);
    let mut h = harness((catalog, picker));
    h.get_by_label_contains("5000 choices are hidden");
    h.get_by_label("Selectable only").click();
    h.run();
    assert_eq!(h.state().picker.rows.iter().filter(|row| matches!(row, Row::ServerModel(..))).count(), 5_000);
    assert!((1..few).contains(&drawn(&h, ".safetensors")));
}

/// The host shows the error above the list, where a long one scrolls rather than pushing the
/// list off a small window.
#[test]
fn a_long_choice_error_leaves_room_for_the_list() {
    let (catalog, picker) = picker(20);
    let error = "The complete model preview could not be read. Nothing was changed. ".repeat(12);
    let size = egui::vec2(500.0, 320.0);
    let show = move |ui: &mut egui::Ui, state: &mut View| state.outcome = state.picker.show_with(ui.ctx(), &state.catalog, Some(&error), &T);
    let mut h = Harness::builder().with_size(size).with_max_steps(200).build_ui_state(show, View { catalog, picker, outcome: Outcome::Open });
    h.run();
    assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, size).contains_rect(window(&h)), "{:?}", window(&h));
    h.key_press(egui::Key::ArrowDown);
    h.run();
    assert_highlight_in_view(&h, "a model 001");
}

#[test]
fn the_list_still_scrolls_in_the_smallest_window() {
    let mut h = harness_at(egui::vec2(640.0, 400.0), picker(20));
    assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 400.0)).contains_rect(window(&h)), "{:?}", window(&h));
    for _ in 0..12 {
        h.key_press(egui::Key::ArrowDown);
        h.run();
    }
    // Eighteen of the first twenty can be chosen (009 and 019 can't).
    assert_highlight_in_view(&h, "a model 013");
}
