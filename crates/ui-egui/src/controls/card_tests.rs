//! What the controls that only cards use promise.
use super::controls_tests::{INNER, key, small};
use super::*;
use egui::accesskit::Role as Kind;
use egui_kittest::kittest::{NodeT, Queryable};

/// The card keeps what is typed, so it is told when to start.
#[test]
fn a_slider_row_asks_its_card_to_type() {
    let mut h = small((0.5f64, 0), |ui, t, (value, asked)| {
        *asked += i32::from(slider_row(ui, t, "Warmth", value, 0.0..=2.0, 0.05, None).1);
        slider_row(ui, t, "Strength", &mut 0.333, 0.0..=1.0, 0.1, Some("Connected"));
    });
    let warmth = h.get_by_role_and_label(Kind::Slider, "Warmth");
    assert_eq!(warmth.accesskit_node().numeric_value(), Some(0.5));
    warmth.focus();
    h.run();
    key(&mut h, egui::Key::ArrowRight);
    assert!((h.state().0 - 0.55).abs() < 1e-9 && h.state().1 == 0);
    key(&mut h, egui::Key::Enter);
    assert_eq!(h.state().1, 1);
    assert!(h.query_by_role(Kind::TextInput).is_none(), "the row types nothing itself");
    let off = h.get_by_role_and_label(Kind::Slider, "Strength");
    assert!(off.accesskit_node().is_disabled());
    let place = off.rect().center();
    h.hover_at(place);
    h.run_steps(8);
    h.get_by_label("Connected");
}

#[test]
fn a_row_that_is_typed_in_is_as_tall_as_any_other() {
    let mut h = small((String::from("0.5"), String::from("Geist")), |ui, t, (number, words)| {
        typed_row(ui, t, "Warmth", false, egui::TextEdit::singleline(number).id_salt("warmth"));
        typed_row(ui, t, "Font", true, egui::TextEdit::singleline(words).id_salt("font"));
        setting_row(ui, t, "Blend mode", Setting::Choice { shown: "Soft light" }, None);
    });
    let rects: Vec<_> = h.get_all_by_role(Kind::TextInput).map(|field| field.rect()).collect();
    let blend = h.get_by_label("Blend mode").rect();
    let [number, words] = rects.as_slice() else { panic!("{rects:?}") };
    assert!(number.height() <= blend.height() && words.height() <= blend.height(), "{rects:?}");
    assert!(words.width() > number.width() && words.right() <= blend.right() && number.right() <= blend.right());
    let (row, spacing) = (blend.height(), 28.0);
    assert_eq!(row, spacing);
    h.get_all_by_role(Kind::TextInput).last().unwrap().focus();
    h.run();
    h.get_all_by_role(Kind::TextInput).last().unwrap().type_text(" Mono");
    h.run();
    assert!(h.state().1.contains(" Mono"), "{}", h.state().1);
}

/// "Not set" is no value of the setting, so it doesn't look like one, but it is said.
#[test]
fn a_setting_without_a_value_says_so() {
    let h = small((), |ui, t, ()| {
        setting_row(ui, t, "Font", Setting::Unset("Not set"), None);
        setting_row(ui, t, "Folder", Setting::Text("Renders"), None);
    });
    let color = |words: &str| {
        h.output().shapes.iter().find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == words => Some(text.override_text_color.unwrap_or(text.fallback_color)),
            _ => None,
        })
    };
    let t = crate::theme::DARK;
    assert_eq!(h.get_by_role_and_label(Kind::Button, "Font").accesskit_node().value().as_deref(), Some("Not set"));
    assert_eq!((color("Not set"), color("Renders")), (Some(t.text_muted), Some(t.text)));
}

#[test]
fn a_small_choice_is_a_box_with_a_name_and_a_value() {
    let mut h = small(0, |ui, t, clicks| {
        *clicks += i32::from(small_choice(ui, t, "Aspect", "16:9", None).clicked());
        small_choice(ui, t, "Quality", "High", Some("Connected"));
        let width = small_choice_width(ui, t, "16:9");
        ui.allocate_exact_size(vec2(width, 1.0), Sense::hover()).1.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, "as wide"));
    });
    let aspect = h.get_by_role_and_label(Kind::ComboBox, "Aspect");
    assert_eq!(aspect.accesskit_node().value().as_deref(), Some("16:9"));
    assert_eq!((aspect.rect().height(), aspect.rect().width()), (24.0, h.get_by_label("as wide").rect().width()));
    aspect.click();
    h.run();
    h.get_by_role_and_label(Kind::ComboBox, "Aspect").focus();
    h.run();
    key(&mut h, egui::Key::Enter);
    assert_eq!(*h.state(), 2);
    assert!(h.get_by_role_and_label(Kind::ComboBox, "Quality").accesskit_node().is_disabled());
}

#[test]
fn a_counted_setting_goes_as_far_as_it_may() {
    let mut h = small(1, |ui, t, count| {
        *count += count_row(ui, t, "Images per request", &count.to_string(), [*count > 1, *count < 2], ["Fewer images", "More images"]);
    });
    let row = h.get_by_label("Images per request: 1").rect();
    assert_eq!((row.height(), row.width()), (28.0, INNER));
    assert!(h.get_by_label("Fewer images").accesskit_node().is_disabled());
    h.get_by_label("More images").click();
    h.run();
    h.get_by_label("Images per request: 2");
    assert!(h.get_by_label("More images").accesskit_node().is_disabled());
    for name in ["Fewer images", "More images"] {
        let rect = h.get_by_label(name).rect();
        assert!(row.contains_rect(rect) && rect.width() >= 24.0 && rect.height() >= 24.0, "{name}: {rect:?}");
    }
    h.get_by_label("Fewer images").click();
    h.run();
    assert_eq!(*h.state(), 1);
}

/// Words that say themselves how sure they are stay as they are.
#[test]
fn a_run_button_can_say_the_confirmations_words() {
    let h = small(0.0, |ui, t, width| {
        let price = Price::Said("up to 0.08 USD so far");
        price_key(ui, t, price, KeyState::Quiet);
        *width = price_key_width(ui, t, price);
        assert!(price_key_width(ui, t, Price::Pending) < *width);
    });
    let key = h.get_by_role_and_label(Kind::Button, "Generate");
    assert_eq!(key.accesskit_node().value().as_deref(), Some("up to 0.08 USD so far"));
    assert_eq!((key.rect().width(), key.rect().height()), (*h.state(), price_key_height(&crate::theme::DARK)));
}
