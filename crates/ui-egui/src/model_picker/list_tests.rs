//! The list itself: it fills the window, heads each provider, says what it hides, follows the
//! keyboard, and lays out only the rows in view.
use super::*;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};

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
        current: false,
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
    let list = window(h).with_min_y(h.get_by_label("All").rect().bottom());
    assert!(list.contains_rect(row), "{label} at {row:?} isn't in the list {list:?}");
}
#[test]
fn the_list_takes_the_windows_height_and_follows_a_resize() {
    let mut h = harness(picker(40));
    let before = window(&h);
    assert!(before.height() >= T.model_picker_height, "opens at its default height: {before:?}");
    let last = |h: &Harness<'static, View>| h.query_all_by_label_contains(" model 0").map(|n| n.rect().bottom()).fold(0.0, f32::max);
    let footer = |h: &Harness<'static, View>| h.get_by_label("12 models don't fit this card.").rect().top();
    assert!(last(&h) > footer(&h) - T.object_row_low, "rows reach the notes at the bottom of the window");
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
    assert!(last(&h) > footer(&h) - T.object_row_low);
}

/// A provider's name heads its rows, and lines up with the words at the top of the panel. Several
/// adapters of one service share one head.
#[test]
fn each_provider_and_the_server_section_has_a_head_above_its_rows() {
    let (catalog, mut picker) = picker(1);
    picker = picker.with_server(loras(1, None), &catalog);
    let h = harness((catalog, picker));
    let order = ["a", "a model 000", "b", "b model 000", "comfyui", "comfyui model 000", "From ComfyUI server \"studio\"", "LoRAs", "lora-0000.safetensors"];
    let shown = order.map(|label| if label == "comfyui" { "ComfyUI" } else { label }).map(|label| h.get_by_label(label).rect());
    for (pair, labels) in shown.windows(2).zip(order.windows(2)) {
        assert!(pair[0].bottom() <= pair[1].top() + 1.0, "{labels:?}: {pair:?}");
    }
    let search = h.get_by_role(egui::accesskit::Role::TextInput).rect();
    assert_eq!(shown[0].left(), search.left());
    assert_eq!(shown[1].left(), search.left() - T.space_s, "a row is wider by its own inset");

    let toml: String = ["openai", "openai-audio", "openai-images"].iter().map(|p| model(p, 0)).collect();
    let catalog = Catalog::from_toml(&toml).unwrap();
    let mut picker = ModelPicker::for_targets(&catalog, |_| Ok(())).unwrap();
    assert_eq!(picker.rows.iter().filter(|row| matches!(row, Row::Provider(_))).count(), 1);
    picker.set_query("OpenAI").unwrap();
    picker.refilter(&catalog);
    assert_eq!(picker.filtered.len(), 3, "found by the name people know");
}

#[test]
fn the_footer_says_how_many_dont_fit_and_shows_why() {
    let mut h = harness(picker(10));
    let note = "3 models don't fit this card.";
    h.get_by_label(note);
    h.event(egui::Event::Text("model 009".into()));
    h.run();
    h.get_by_label("No matching models");
    h.get_by_label(note);
    h.get_by_label("Model rates only. Run quotes and budgets are checked separately.");
    h.get_by_label("Show why").click();
    h.run();
    assert!(!h.state().picker.selectable_only());
    assert!(h.query_by_label("No matching models").is_none() && h.query_by_label_contains("don't fit").is_none());
    assert_eq!(drawn(&h, "model 009"), 3);
    let row = h.get_by_label("a model 009");
    assert!(row.accesskit_node().is_disabled());
    assert!(
        row.accesskit_node().value().is_some_and(|facts| facts.starts_with("It takes no prompt from this card.")),
        "the reason, before anything is hovered"
    );
    // Typing goes on in the search after the click.
    for _ in "model 009".chars() {
        h.key_press(egui::Key::Backspace);
    }
    h.event(egui::Event::Text("a model".into()));
    h.run();
    assert_eq!(h.state().picker.query(), "a model");
    assert_highlight_in_view(&h, "a model 000");
    h.state_mut().picker.set_query("model 009").unwrap();
    h.get_by_label("Fits").click();
    h.run();
    assert_eq!(drawn(&h, "model 009"), 0);
    // Nothing hidden and nothing found.
    let (catalog, mut picker) = picker(1);
    picker.set_query("nothing like this").unwrap();
    let h = harness((catalog, picker));
    h.get_by_label("No matching models");
    assert!(h.query_by_label_contains("fit this card").is_none());
    assert_eq!(hidden_note(1, 2).unwrap(), "1 model doesn't fit these cards.");
}

/// The details of a choice that is off can be read while the pointer is on it; what Enter takes
/// stays where it was.
#[test]
fn the_details_follow_the_pointer_and_the_arrow_keys() {
    let mut h = harness(picker(10));
    h.get_by_label("All").click();
    h.get_by_label("Model details").click();
    h.run();
    h.get_by_label("a · a.m000");
    h.key_press(egui::Key::ArrowDown);
    h.run();
    h.get_by_label("a · a.m001");
    let point = |h: &mut Harness<'static, View>, label: &str| {
        let at = h.get_by_role_and_label(egui::accesskit::Role::Button, label).rect().center();
        for x in [0.0, 3.0] {
            h.hover_at(at + egui::vec2(x, 0.0));
            h.run();
        }
    };
    point(&mut h, "a model 003");
    h.get_by_label("a · a.m003");
    h.state_mut().picker.set_query("a model 00").unwrap();
    h.run();
    h.get_by_label("a · a.m000");
    let last = h.state().picker.rows.len() - 1;
    h.state_mut().picker.reveal = Some(last);
    h.run();
    point(&mut h, "a model 009");
    h.get_by_label("a · a.m009");
    h.get_by_label("Unavailable: It takes no prompt from this card.");
    h.key_press(egui::Key::Enter);
    h.run();
    assert_eq!(h.state().outcome, Outcome::Chosen("a.m000".into()));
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
    h.get_by_label("All").click();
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
    h.get_by_label("5000 models don't fit this card.");
    h.get_by_label("All").click();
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

/// Where a list has no room for one row of the usual height, a lower one still marks the one in use and
/// says what its price is for.
#[test]
fn a_low_row_keeps_the_unit_and_the_one_in_use() {
    let toml = model("a", 1).replace("type = \"free\"", "type = \"per_call\"\nprice = \"0.04 USD\"");
    let (catalog, picker) = {
        let catalog = Catalog::from_toml(&toml).unwrap();
        let picker = ModelPicker::for_targets(&catalog, |_| Ok(())).unwrap();
        (catalog, ModelPicker { current: ["a.m001".to_owned()].into_iter().collect(), ..picker })
    };
    let h = Harness::builder().with_size(egui::vec2(300.0, 60.0)).build_ui(move |ui| {
        picker.model_row(ui, catalog.get("a.m001").unwrap(), None, false, true, &T);
    });
    let row = h.get_by_label("a model 001");
    assert_eq!(row.rect().height(), T.control_height);
    assert_eq!(row.accesskit_node().value().as_deref(), Some("In use, 0.04 USD per call"));
}

/// Under its provider a model's name and description don't say again who makes it.
#[test]
fn a_row_says_only_what_its_head_doesnt() {
    for (label, provider, wanted) in [
        ("FLUX.2 max (BFL)", "bfl", "FLUX.2 max"),
        ("LTX 2.3 Pro (fal)", "fal", "LTX 2.3 Pro"),
        ("GPT OSS 120B (Groq)", "huggingface", "GPT OSS 120B (Groq)"),
        ("SDXL (local)", "comfyui", "SDXL (local)"),
        ("Veo 3.1", "google-veo", "Veo 3.1"),
        ("(BFL)", "bfl", "(BFL)"),
    ] {
        assert_eq!(list::own_name(label, provider), wanted, "{label}");
    }
    assert_eq!(list::without_name("FLUX.2 max image generation from a prompt.", "FLUX.2 max"), "Image generation from a prompt.");
    assert_eq!(list::without_name("FLUX.2 max, BFL's best.", "FLUX.2 max"), "BFL's best.");
    for whole in ["FLUX.2 max.", "FLUX.2 maximal pictures.", "Pictures from a prompt.", "é"] {
        assert_eq!(list::without_name(whole, "FLUX.2 max"), whole);
    }
}

/// `b` is set up, `a` needs a key and ComfyUI a server.
fn with_setups(ready_only: bool) -> (Catalog, ModelPicker) {
    use nodecraft_engine::provider_guide::Needs;
    let (catalog, picker) = picker(10);
    let needs = |provider: &str| match provider {
        "a" => Some(Needs::Key),
        "comfyui" => Some(Needs::Server),
        _ => None,
    };
    let setups = Setups::of(&catalog, needs);
    let picker = picker.with_setups(setups, ready_only, &catalog);
    (catalog, picker)
}

#[test]
fn providers_are_marked_and_only_the_ready_ones_can_be_listed() {
    let mut h = harness(with_setups(false));
    let mark = |h: &Harness<'static, View>, name: &str| h.get_by_label(name).accesskit_node().data().description().map(str::to_owned);
    assert_eq!(mark(&h, "a").as_deref(), Some("No key yet"));
    h.get_by_label("Ready").click();
    h.run();
    assert!(h.state().picker.ready_only() && h.state().picker.selectable_only());
    assert_eq!(mark(&h, "b").as_deref(), Some("Ready"));
    assert_eq!((drawn(&h, "a model 000"), drawn(&h, "b model 000"), drawn(&h, "b model 009")), (0, 1, 0), "what doesn't fit stays out too");
    h.get_by_label("18 more models aren't set up yet.");
    // Enter takes one that is ready.
    assert_highlight_in_view(&h, "b model 000");
    let carried = h.state().picker.carried();
    assert!(carried.ready_only);
    // A search that only finds others says why nothing is listed, and shows them when asked.
    h.event(egui::Event::Text("a model 003".into()));
    h.run();
    h.get_by_label("No model is ready");
    h.get_by_label("1 more model isn't set up yet.");
    h.get_by_label("Show them").click();
    h.run();
    assert!(!h.state().picker.ready_only() && h.state().picker.selectable_only());
    assert_eq!(drawn(&h, "a model 003"), 1);

    let h = harness(with_setups(true));
    assert_eq!(drawn(&h, "a model 000"), 0, "as the host remembered it");
    // A host that says nothing of its providers offers no such list.
    assert!(harness(picker(1)).query_by_label("Ready").is_none());
}
