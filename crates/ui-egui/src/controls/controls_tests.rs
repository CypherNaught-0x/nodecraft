//! What the controls promise: sizes, names and roles, the keyboard, contrast in every state; and a
//! picture of all of them (`NODECRAFT_SHOTS=/abs/folder … -E 'test(pictures_)'`).
use egui::accesskit::{Role as Kind, Toggled};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, Node};

use super::*;
use crate::theme::ThemeKind;

fn state_id() -> egui::Id {
    egui::Id::new("nodecraft.test.controls.state")
}

fn focus_id() -> egui::Id {
    egui::Id::new("nodecraft.test.controls.focus")
}

/// The state a picture asks for.
pub(super) fn forced(ui: &Ui) -> Option<State> {
    ui.data(|data| data.get_temp(state_id()))
}

/// Every test that draws a surface checks this: a bar, panel, menu or question has at most one main
/// action. What is drawn straight onto the window is a page of samples.
pub(super) fn only_primary(ui: &Ui, response: &Response) {
    let layer = response.layer_id;
    if layer == egui::LayerId::background() {
        return;
    }
    let now = ui.ctx().cumulative_pass_nr();
    let seen = ui.ctx().data_mut(|data| {
        let last = data.get_temp_mut_or_default::<Option<(u64, egui::Id)>>(egui::Id::new(("only_primary", layer)));
        last.replace((now, response.id))
    });
    let another = seen.filter(|(at, id)| *at == now && *id != response.id);
    assert!(another.is_none(), "{layer:?} has two main actions: one is {:?}", response.rect);
}

pub(super) fn forced_focus(ui: &Ui) -> bool {
    ui.data(|data| data.get_temp(focus_id())).unwrap_or(false)
}

/// Draws `add` as if the pointer were doing `state`, or the keyboard were on it.
fn posed<R>(ui: &mut Ui, state: State, focus: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.data_mut(|data| {
        data.insert_temp(state_id(), state);
        data.insert_temp(focus_id(), focus);
    });
    let added = add(ui);
    ui.data_mut(|data| {
        data.remove::<State>(state_id());
        data.remove::<bool>(focus_id());
    });
    added
}

/// A panel in `kind` that shows `add` over a state of its own.
fn panel<S: 'static>(kind: ThemeKind, size: Vec2, state: S, add: impl Fn(&mut Ui, &Tokens, &mut S) + 'static) -> Harness<'static, S> {
    let mut h = Harness::builder().with_size(size).with_pixels_per_point(2.0).build_ui_state(
        move |ui, state: &mut S| {
            crate::theme::apply(ui.ctx(), kind);
            ui.set_style(ui.ctx().global_style());
            let t = kind.tokens();
            egui::Frame::NONE.fill(t.panel_fill).inner_margin(t.dialog_padding).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                add(ui, t, state);
            });
        },
        state,
    );
    h.run();
    h
}

/// The width inside [`small`]: the test window keeps 8 points clear on each side.
pub(super) const INNER: f32 = 400.0 - 2.0 * (8.0 + 20.0);

pub(super) fn small<S: 'static>(state: S, add: impl Fn(&mut Ui, &Tokens, &mut S) + 'static) -> Harness<'static, S> {
    panel(ThemeKind::Dark, vec2(400.0, 500.0), state, add)
}

pub(super) fn key<S>(h: &mut Harness<'_, S>, key: egui::Key) {
    h.key_press(key);
    h.run();
}

fn height<S>(h: &Harness<'_, S>, name: &str) -> f32 {
    h.get_by_label(name).rect().height()
}

fn toggled(node: &Node<'_>) -> Option<Toggled> {
    node.accesskit_node().toggled()
}

#[test]
fn buttons_have_three_heights_and_keep_their_names() {
    let h = small((), |ui, t, ()| {
        button("On a card").size(Size::Card).show(ui, t);
        button("In a panel").look(Look::Primary).show(ui, t);
        button("In the rail").size(Size::Rail).icon(Icon::Plus).show(ui, t);
        button("Run changed").detail("up to 0.26 USD").show(ui, t);
        button("Remove").look(Look::Danger).name("Remove the relay key").show(ui, t);
        button("Wide").at_least(200.0).show(ui, t);
        icon_button(ui, t, Icon::Close, "Close window", None, Size::Panel, false);
        icon_button(ui, t, Icon::Comments, "Comments", None, Size::Rail, true);
        icon_button(ui, t, Icon::More, "More", None, Size::Card, false);
    });
    assert_eq!([height(&h, "On a card"), height(&h, "In a panel"), height(&h, "In the rail")], [28.0, 32.0, 36.0]);
    assert_eq!([height(&h, "More"), height(&h, "Close window"), height(&h, "Comments")], [24.0, 28.0, 36.0]);
    assert_eq!(h.get_by_label("Wide").rect().width(), 200.0);
    for name in ["On a card", "In a panel", "In the rail", "Run changed", "Remove the relay key", "Close window", "Comments", "More"] {
        assert_eq!(h.get_by_label(name).accesskit_node().role(), Kind::Button, "{name}");
    }
    assert_eq!(h.get_by_label("Run changed").accesskit_node().value().as_deref(), Some("up to 0.26 USD"));
    assert_eq!(toggled(&h.get_by_label("Comments")), Some(Toggled::True), "what it opens is open");
    assert_eq!(toggled(&h.get_by_label("Close window")), None, "not something that is on or off");
}

/// Words are never cut: a label wider than its surface goes on on a second line.
#[test]
fn a_long_button_wraps_inside_its_surface() {
    let name = "Generate for up to 0.26 USD and 0.12 EUR plus 3 jobs whose price is not known before they run";
    let h = panel(ThemeKind::Dark, vec2(320.0, 200.0), (), move |ui, t, ()| {
        button(name).look(Look::Primary).show(ui, t);
    });
    let rect = h.get_by_label(name).rect();
    assert!(rect.right() <= 320.0 - 20.0 && rect.height() > 40.0, "{rect:?}");
}

#[test]
fn a_press_enter_and_space_all_click_and_a_reason_switches_off() {
    let mut h = small((0, 0), |ui, t, (on, off): &mut (i32, i32)| {
        *on += i32::from(button("Go").show(ui, t).clicked());
        *off += i32::from(button("Stuck").look(Look::Primary).enabled(Some("Pick a row first")).show(ui, t).clicked());
    });
    h.get_by_label("Go").click();
    h.run();
    h.get_by_label("Go").focus();
    h.run();
    key(&mut h, egui::Key::Enter);
    key(&mut h, egui::Key::Space);
    assert_eq!(h.state().0, 3);
    assert!(h.get_by_label("Stuck").accesskit_node().is_disabled());
    h.get_by_label("Stuck").click();
    h.run();
    assert_eq!(h.state().1, 0);
    h.get_by_label("Stuck").hover();
    h.run_steps(8);
    h.get_by_label("Pick a row first");
}

/// Every control takes the focus from Tab, in the order it is drawn, and shows its ring.
#[test]
fn tab_goes_through_every_control_and_shows_where_it_is() {
    let mut h = small((false, false, 0u8, 0.5f64), |ui, t, (a, b, which, amount)| {
        button("First").show(ui, t);
        icon_button(ui, t, Icon::Close, "Second", None, Size::Panel, false);
        segmented(ui, t, "Which", which, &[(0, "Third"), (1, "Fourth")]);
        switch(ui, t, "Fifth", a);
        checkbox(ui, t, "Sixth", b);
        setting_row(ui, t, "Seventh", Setting::Slider { value: amount, range: 0.0..=1.0, step: 0.1 }, None);
        price_key(ui, t, Price::Free, KeyState::Lit);
        MenuRow { name: "Eighth", ..Default::default() }.show(ui, t);
    });
    for name in ["First", "Second", "Third", "Fourth", "Fifth", "Sixth", "Seventh", "Generate", "Eighth"] {
        key(&mut h, egui::Key::Tab);
        assert!(h.get_by_label(name).is_focused(), "{name}");
        let ring = crate::theme::DARK.accent;
        let shapes = &h.output().shapes;
        let drawn = shapes.iter().any(|clipped| matches!(&clipped.shape, egui::Shape::Rect(rect) if rect.stroke == Stroke::new(2.0, ring)));
        assert!(drawn, "{name} shows no focus ring");
    }
}

#[test]
fn segments_choose_one_and_keep_the_role_of_a_selectable_label() {
    let mut h = small((0u8, 0), |ui, t, (value, changes)| {
        *changes += i32::from(segmented(ui, t, "Models", value, &[(0, "Fits"), (1, "All")]).changed());
        let _ = ui.selectable_label(true, "Stock");
    });
    let (fits, all) = (h.get_by_label("Fits"), h.get_by_label("All"));
    assert_eq!(fits.accesskit_node().role(), h.get_by_label("Stock").accesskit_node().role());
    assert_eq!((toggled(&fits), toggled(&all)), (Some(Toggled::True), Some(Toggled::False)));
    assert!(fits.rect().right() <= all.rect().left());
    assert_eq!(fits.rect().height(), 28.0);
    all.click();
    h.run();
    assert_eq!(*h.state(), (1, 1));
    // The one already chosen changes nothing.
    h.get_by_label("All").click();
    h.run();
    assert_eq!(*h.state(), (1, 1));
}

#[test]
fn segments_give_way_when_there_is_no_room() {
    let h = panel(ThemeKind::Dark, vec2(180.0, 100.0), 0u8, |ui, t, value| {
        segmented(ui, t, "What", value, &[(0, "All history"), (1, "Active results only")]);
    });
    let last = h.get_by_label("Active results only").rect();
    assert!(last.right() <= 160.5, "{last:?}");
}

#[test]
fn switches_and_checkboxes_say_what_they_are_and_turn() {
    let mut h = small((false, true), |ui, t, (a, b)| {
        switch(ui, t, "Always run again", a);
        checkbox(ui, t, "Accept the unknown part of the price", b);
    });
    for (name, on) in [("Always run again", Toggled::False), ("Accept the unknown part of the price", Toggled::True)] {
        let node = h.get_by_label(name);
        assert_eq!((node.accesskit_node().role(), toggled(&node)), (Kind::CheckBox, Some(on)), "{name}");
        assert!(node.rect().height() >= 24.0 && node.rect().width() >= 24.0, "{name}");
    }
    h.get_by_label("Always run again").click();
    h.run();
    h.get_by_label("Accept the unknown part of the price").focus();
    h.run();
    key(&mut h, egui::Key::Space);
    assert_eq!(*h.state(), (true, false));
}

#[test]
fn a_stepper_stops_at_its_ends() {
    let mut h = small(1u32, |ui, t, value| {
        let step = stepper(ui, t, *value, 1..=2, ["Fewer variations", "More variations"]);
        *value = value.saturating_add_signed(step);
    });
    assert!(h.get_by_label("Fewer variations").accesskit_node().is_disabled());
    h.get_by_label("More variations").click();
    h.run();
    assert_eq!(*h.state(), 2);
    assert!(h.get_by_label("More variations").accesskit_node().is_disabled());
    h.get_by_label("Fewer variations").click();
    h.run();
    assert_eq!(*h.state(), 1);
}

#[test]
fn a_field_is_named_by_its_label_and_says_what_is_wrong() {
    let mut h = small((String::new(), String::from("-4")), |ui, t, (relay, cap)| {
        Field { label: "Relay address", hint: Some("Everyone who joins needs the same address."), empty: Some("wss://"), ..Default::default() }
            .text(ui, t, relay);
        Field { label: "Session budget", error: Some("Enter an amount of 0 or more."), unit: Some("USD"), limit: Some(6), ..Default::default() }
            .text(ui, t, cap);
        Field { label: "Fit", ..Default::default() }.choice(ui, t, "Crop to fill", |ui| {
            let _ = ui.button("Whole picture");
        });
    });
    let relay = h.get_by_role_and_label(Kind::TextInput, "Relay address").rect();
    assert_eq!((relay.height(), relay.width()), (32.0, INNER));
    h.get_by_label("Everyone who joins needs the same address.");
    h.get_by_label("Enter an amount of 0 or more.");
    assert_eq!(h.get_by_role_and_label(Kind::ComboBox, "Fit").accesskit_node().value().as_deref(), Some("Crop to fill"));
    h.get_by_role_and_label(Kind::TextInput, "Session budget").focus();
    h.run();
    h.get_by_role_and_label(Kind::TextInput, "Session budget").type_text("123456789");
    h.run();
    assert_eq!(h.state().1.chars().count(), 6, "{:?}", h.state().1);
    h.get_by_role_and_label(Kind::ComboBox, "Fit").click();
    h.run();
    h.get_by_label("Whole picture");
}

/// "No cap USD" would say nothing: the unit is there with a number, and while one is typed.
#[test]
fn an_empty_field_says_what_that_means_without_a_unit() {
    let mut h = small(String::new(), |ui, t, cap| {
        Field { label: "Session", empty: Some("No cap"), unit: Some("USD"), ..Default::default() }.text(ui, t, cap);
    });
    let shows = |h: &Harness<'_, String>, wanted: &str| {
        h.output().shapes.iter().any(|clipped| matches!(&clipped.shape, egui::Shape::Text(text) if text.galley.text() == wanted))
    };
    assert!(shows(&h, "No cap") && !shows(&h, "USD"));
    let field = h.get_by_role_and_label(Kind::TextInput, "Session").rect();
    h.get_by_role_and_label(Kind::TextInput, "Session").focus();
    h.run();
    assert!(shows(&h, "USD"));
    h.get_by_role_and_label(Kind::TextInput, "Session").type_text("5");
    h.run();
    h.state_mut().push('0');
    h.run();
    assert_eq!(h.state(), "50", "typing went on in the same field");
    assert!(shows(&h, "USD") && !shows(&h, "No cap"));
    assert_eq!(h.get_by_role_and_label(Kind::TextInput, "Session").rect(), field);
}

/// A screen reader hears of the mistake too, and finds the words for it.
#[test]
fn a_mistake_is_marked_on_the_field_itself() {
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx, ThemeKind::Dark);
    ctx.enable_accesskit();
    let t = ThemeKind::Dark.tokens();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        Field { label: "Name", hint: Some("Shown to others."), ..Default::default() }.text(ui, t, &mut String::from("Dune"));
        Field { label: "Budget", error: Some("Enter an amount."), ..Default::default() }.text(ui, t, &mut String::from("-4"));
    });
    output.textures_delta.clear();
    let nodes = output.platform_output.accesskit_update.unwrap().nodes;
    let fields = nodes.iter().filter(|(_, node)| node.role() == Kind::TextInput);
    let mut told: Vec<_> = fields.map(|(_, node)| (node.value(), node.invalid().is_some(), node.described_by().len())).collect();
    told.sort();
    assert_eq!(told, [(Some("-4"), true, 1), (Some("Dune"), false, 1)]);
}

fn amount(why_not: Option<&'static str>) -> Harness<'static, f64> {
    small(0.5, move |ui, t, value| {
        setting_row(ui, t, "Warmth", Setting::Slider { value, range: 0.0..=2.0, step: 0.05 }, why_not);
    })
}

#[test]
fn a_slider_row_is_dragged_stepped_and_typed_into() {
    let mut h = amount(None);
    let node = h.get_by_role_and_label(Kind::Slider, "Warmth");
    let (rect, at) = (node.rect(), node.accesskit_node().numeric_value());
    assert_eq!((rect.height(), at), (28.0, Some(0.5)));
    // One press moves nothing: it may be the first of a double-click.
    node.click();
    h.run();
    assert_eq!(*h.state(), 0.5);
    h.drag_at(rect.center());
    h.run();
    h.hover_at(rect.left_center() + vec2(rect.width() * 0.75, 0.0));
    h.run();
    h.drop_at(rect.left_center() + vec2(rect.width() * 0.75, 0.0));
    h.run();
    assert!((*h.state() - 1.5).abs() < 1e-9, "{}", h.state());
    h.get_by_role_and_label(Kind::Slider, "Warmth").focus();
    h.run();
    key(&mut h, egui::Key::ArrowRight);
    assert!((*h.state() - 1.55).abs() < 1e-9, "{}", h.state());
    key(&mut h, egui::Key::ArrowLeft);
    key(&mut h, egui::Key::ArrowLeft);
    assert!((*h.state() - 1.45).abs() < 1e-9, "{}", h.state());
    // Enter opens the number for typing, all of it marked.
    key(&mut h, egui::Key::Enter);
    h.get_by_role_and_label(Kind::TextInput, "Warmth").type_text("0,83");
    h.run();
    key(&mut h, egui::Key::Enter);
    assert!((*h.state() - 0.85).abs() < 1e-9, "on the nearest step: {}", h.state());
    assert!(h.get_by_role_and_label(Kind::Slider, "Warmth").is_focused(), "back on the row");
    // Escape and what isn't a number leave it alone; too much is the most there is.
    for (typed, end, expected) in
        [("9", egui::Key::Escape, 0.85), ("warm", egui::Key::Enter, 0.85), ("NaN", egui::Key::Enter, 0.85), ("99", egui::Key::Enter, 2.0)]
    {
        key(&mut h, egui::Key::Enter);
        h.get_by_role_and_label(Kind::TextInput, "Warmth").type_text(typed);
        h.run();
        key(&mut h, end);
        assert!((*h.state() - expected).abs() < 1e-9, "{typed}: {}", h.state());
        assert!(h.query_by_role(Kind::TextInput).is_none(), "{typed}");
    }
}

#[test]
fn a_setting_that_is_off_says_why_and_doesnt_move() {
    let mut h = amount(Some("Connected to Strength"));
    let node = h.get_by_role_and_label(Kind::Slider, "Warmth");
    assert!(node.accesskit_node().is_disabled());
    let rect = node.rect();
    h.drag_at(rect.center());
    h.run();
    h.drop_at(rect.right_center() - vec2(4.0, 0.0));
    h.run();
    assert_eq!(*h.state(), 0.5);
    h.hover_at(rect.center());
    h.run_steps(8);
    h.get_by_label("Connected to Strength");
}

#[test]
fn the_other_settings_keep_the_roles_of_what_they_replace() {
    let mut h = small(false, |ui, t, on| {
        setting_row(ui, t, "Blend mode", Setting::Choice { shown: "Soft light" }, None);
        setting_row(ui, t, "Always run again", Setting::Switch(on), None);
        setting_row(ui, t, "Font", Setting::Text("Geist"), None);
    });
    let blend = h.get_by_role_and_label(Kind::ComboBox, "Blend mode");
    assert_eq!(blend.accesskit_node().value().as_deref(), Some("Soft light"));
    h.get_by_role_and_label(Kind::Button, "Font");
    h.get_by_role_and_label(Kind::CheckBox, "Always run again").click();
    h.run();
    assert!(*h.state());
}

#[test]
fn a_run_button_is_one_button_that_says_its_price() {
    for (price, words) in
        [(Price::UpTo("0.08 USD"), Some("up to 0.08 USD")), (Price::Free, Some("Free")), (Price::Unknown, Some("Price not known")), (Price::Pending, None)]
    {
        for (key, name) in [(KeyState::Lit, "Generate"), (KeyState::Quiet, "Generate"), (KeyState::Stop, "Stop"), (KeyState::Off, "Generate")] {
            let mut h = small(0, move |ui, t, clicks| {
                *clicks += i32::from(price_key(ui, t, price, key).clicked());
            });
            let node = h.get_by_role_and_label(Kind::Button, name);
            assert_eq!(node.accesskit_node().value().as_deref(), words);
            assert_eq!(node.rect().height(), 32.0);
            assert_eq!(node.accesskit_node().is_disabled(), key == KeyState::Off);
            // The price is part of it.
            let left = node.rect().left_center() + vec2(6.0, 0.0);
            h.hover_at(left);
            h.event(egui::Event::PointerButton { pos: left, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
            h.event(egui::Event::PointerButton { pos: left, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
            h.run();
            assert_eq!(*h.state(), i32::from(key != KeyState::Off), "{price:?} {key:?}");
        }
    }
}

#[test]
fn rows_are_one_button_each_and_as_tall_as_they_should_be() {
    let h = small((), |ui, t, ()| {
        let detail = Some("up to 0.08 USD");
        MenuRow { icon: Some(Icon::Run), name: "Generate", detail, keys: Some("⌘↵"), ..Default::default() }.show(ui, t);
        MenuRow { name: "Rename", why_not: Some("Select one card"), ..Default::default() }.show(ui, t);
        ChoiceRow { tile: Tile::Kind(Icon::Image, t.wire_image), name: "Generate image", hint: "Restyle it", key: Some("G"), lit: true, ..Default::default() }
            .show(ui, t);
        ChoiceRow { name: "Undo", say: Some("Undo (⌘Z)"), hint: "Takes it back", why_not: Some("Nothing to undo"), ..Default::default() }.show(ui, t);
        let right = ["0.04 USD", "about 30 s"];
        ObjectRow { picture: Tile::Letter("flux"), name: "FLUX.2 max", hint: "Best detail", right, chosen: Some("In use"), ..Default::default() }.show(ui, t);
        ObjectRow { name: "FLUX.2 flash", hint: "Quick", low: true, why_not: Some("It takes no pictures"), ..Default::default() }.show(ui, t);
    });
    assert_eq!([height(&h, "Generate"), height(&h, "Generate image"), height(&h, "FLUX.2 max")], [32.0, 44.0, 56.0]);
    assert_eq!([height(&h, "Undo (⌘Z)"), height(&h, "FLUX.2 flash")], [44.0, 52.0]);
    for name in ["Generate", "Rename", "Generate image", "Undo (⌘Z)", "FLUX.2 max", "FLUX.2 flash"] {
        let node = h.get_by_label(name);
        assert_eq!((node.accesskit_node().role(), node.rect().width()), (Kind::Button, INNER), "{name}");
    }
    for (name, off) in [("Rename", true), ("Undo (⌘Z)", true), ("FLUX.2 flash", true), ("Generate image", false), ("FLUX.2 max", false)] {
        assert_eq!(h.get_by_label(name).accesskit_node().is_disabled(), off, "{name}");
    }
    assert_eq!(h.get_by_label("Undo (⌘Z)").accesskit_node().description().as_deref(), Some("Nothing to undo"));
    assert_eq!(h.get_by_label("FLUX.2 flash").accesskit_node().value().as_deref(), Some("It takes no pictures"));
    assert_eq!(h.get_by_label("FLUX.2 max").accesskit_node().value().as_deref(), Some("In use, Best detail, 0.04 USD, about 30 s"));
    assert_eq!(toggled(&h.get_by_label("FLUX.2 max")), Some(Toggled::True));
}

/// Where it is one of several, a row is taken as it was: a press does what it says, and a row that is
/// off does nothing and says why on hover.
#[test]
fn a_row_that_is_off_says_why_and_does_nothing() {
    let mut h = small((0, 0), |ui, t, (on, off): &mut (i32, i32)| {
        *on += i32::from(ObjectRow { name: "Fits", hint: "Quick", ..Default::default() }.show(ui, t).clicked());
        *off += i32::from(ObjectRow { name: "Not here", why_not: Some("It takes no pictures"), ..Default::default() }.show(ui, t).clicked());
    });
    for name in ["Fits", "Not here"] {
        h.get_by_label(name).click();
        h.run();
    }
    assert_eq!(*h.state(), (1, 0));
    h.get_by_label("Not here").hover();
    h.run_steps(8);
    h.get_by_label("It takes no pictures");
}

/// "In use" is never lost: beside the price where there is room, else first in the line below.
#[test]
fn the_word_for_the_one_in_use_is_always_painted() {
    for (width, wanted) in [(400.0, "In use"), (240.0, "In use. Best detail")] {
        let h = panel(ThemeKind::Dark, vec2(width, 120.0), (), |ui, t, ()| {
            ObjectRow { name: "FLUX.2 max", hint: "Best detail", right: ["0.04 USD", ""], chosen: Some("In use"), low: true, ..Default::default() }.show(ui, t);
        });
        let painted = |shape: &egui::Shape| matches!(shape, egui::Shape::Text(text) if text.galley.text() == wanted);
        assert!(h.output().shapes.iter().any(|clipped| painted(&clipped.shape)), "{width}: {wanted}");
    }
}

/// A row that has no room for its second line says it all on hover, and only then.
#[test]
fn what_a_row_cuts_short_is_said_on_hover() {
    const LONG: &str = "Follows long instructions, and failures of its moderation may be billed as well as pictures";
    for (hint, times) in [(LONG, 1), ("Quick drafts", 0)] {
        let mut h = small((), |ui, t, ()| {
            ObjectRow { name: "GPT Image 2", hint, right: ["0.05 USD", ""], low: true, ..Default::default() }.show(ui, t);
        });
        h.get_by_label("GPT Image 2").hover();
        h.run_steps(60);
        assert_eq!(h.query_all_by_label(hint).count(), times, "{hint}");
    }
}

#[test]
fn a_section_head_is_a_label_in_its_own_words() {
    let h = small((), |ui, t, ()| {
        section_head(ui, t, "Black Forest Labs", "3 more");
    });
    let head = h.get_by_label("Black Forest Labs");
    assert_eq!((head.accesskit_node().role(), head.rect().height()), (Kind::Label, 30.0));
    assert_eq!(head.accesskit_node().description().as_deref(), Some("3 more"));
    assert!(h.output().shapes.iter().any(|clipped| matches!(&clipped.shape, egui::Shape::Text(text) if text.galley.text() == "BLACK FOREST LABS")));
}

#[test]
fn a_list_says_that_it_loads_is_empty_or_cant_be_read() {
    let mut h = small((0, 0), |ui, t, (added, tried): &mut (i32, i32)| {
        ui.spacing_mut().item_spacing.y = 0.0;
        loading(ui, t, "Loading models…", 3, 52.0);
        *added += i32::from(empty(ui, t, Icon::Comments, "No comments yet", "Click a card to start one.", Some("Add a comment")));
        *tried += i32::from(cant_load(ui, t, "The list couldn't be read", "The server didn't answer.", true));
    });
    assert_eq!(height(&h, "Loading models…"), 3.0 * 52.0, "as tall as the rows to come");
    for words in ["No comments yet", "Click a card to start one.", "The list couldn't be read", "The server didn't answer."] {
        let words = h.get_by_label(words).rect();
        assert!((words.center().x - 200.0).abs() < 1.0, "centred: {words:?}");
    }
    for name in ["Add a comment", "Try again"] {
        h.get_by_role_and_label(Kind::Button, name).click();
        h.run();
    }
    h.get_by_role_and_label(Kind::Button, "Copy details").click();
    let copies = |command: &egui::OutputCommand| matches!(command, egui::OutputCommand::CopyText(text) if text == "The list couldn't be read\nThe server didn't answer.");
    let copied = (0..4).any(|_| {
        h.step();
        h.output().platform_output.commands.iter().any(copies)
    });
    assert!(copied);
    assert_eq!(*h.state(), (1, 1));
}

/// Nothing keeps drawing once the pointer rests.
#[test]
fn a_hovered_control_comes_to_rest() {
    let mut h = small(false, |ui, t, on| {
        button("Go").show(ui, t);
        switch(ui, t, "On", on);
    });
    h.get_by_label("Go").hover();
    h.run_steps(8);
    let delay = h.output().viewport_output.values().map(|viewport| viewport.repaint_delay).min();
    assert!(delay.is_some_and(|delay| delay > std::time::Duration::from_secs(1)), "{delay:?}");
}

fn caps(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.add_space(t.space_m);
    ui.label(Role::Caps.text(text.to_uppercase(), t.text_muted));
}

const POSES: [(&str, State, bool); 4] =
    [("Rest", State::Rest, false), ("Hover", State::Hovered, false), ("Pressed", State::Pressed, false), ("Focus", State::Rest, true)];

fn gallery(ui: &mut Ui, t: &Tokens, (fields, amounts): &mut ([String; 3], [f64; 3])) {
    ui.label(Role::Title.text("Controls", t.text));
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(520.0);
            caps(ui, t, "Buttons");
            egui::Grid::new("buttons").num_columns(6).spacing([t.space_l, t.space_m]).show(ui, |ui| {
                ui.label("");
                for name in POSES.map(|(name, ..)| name).into_iter().chain(["Off"]) {
                    ui.label(Role::Label.text(name, t.text_muted));
                }
                ui.end_row();
                let looks = [
                    ("Primary", Look::Primary, "Copy"),
                    ("Secondary", Look::Secondary, "Open"),
                    ("Quiet", Look::Quiet, "Details"),
                    ("Danger", Look::Danger, "Remove"),
                    ("Final step", Look::DangerFinal, "Remove"),
                ];
                for (name, look, words) in looks {
                    ui.label(Role::Label.text(name, t.text_muted));
                    for (_, state, focus) in POSES {
                        posed(ui, state, focus, |ui| button(words).look(look).show(ui, t));
                    }
                    button(words).look(look).enabled(Some("")).show(ui, t);
                    ui.end_row();
                }
            });
            caps(ui, t, "Sizes, with an icon, with a price");
            ui.horizontal(|ui| {
                button("28 in cards").size(Size::Card).show(ui, t);
                button("32 in panels").show(ui, t);
                button("36 in the rail").size(Size::Rail).show(ui, t);
            });
            ui.horizontal(|ui| {
                button("Run changed").icon(Icon::Play).detail("up to 0.26 USD").show(ui, t);
                button("Generate for up to 0.26 USD").look(Look::Primary).show(ui, t);
                button("Clear finished").look(Look::Quiet).size(Size::Card).show(ui, t);
            });
            caps(ui, t, "Icon buttons: rest, hover, pressed, focus, on; 24, 28, 36");
            ui.horizontal(|ui| {
                for (_, state, focus) in POSES {
                    posed(ui, state, focus, |ui| icon_button(ui, t, Icon::Download, "Download", None, Size::Panel, false));
                }
                icon_button(ui, t, Icon::Download, "Download", None, Size::Panel, true);
                ui.add_space(t.space_l);
                icon_button(ui, t, Icon::More, "More", None, Size::Card, false);
                icon_button(ui, t, Icon::Close, "Close", None, Size::Panel, false);
                icon_button(ui, t, Icon::Search, "Search", None, Size::Rail, true);
            });
            caps(ui, t, "Segments, stepper, key cap");
            ui.horizontal(|ui| {
                segmented(ui, t, "Shown as", &mut 0, &[(0, "Table"), (1, "Grid")]);
                posed(ui, State::Hovered, false, |ui| segmented(ui, t, "Shown as", &mut 1, &[(0, "Table"), (1, "Grid")]));
                stepper(ui, t, 2, 1..=4, ["Fewer variations", "More variations"]);
                stepper(ui, t, 1, 1..=4, ["Fewer variations", "More variations"]);
                key_cap(ui, t, "⌘K");
                key_cap(ui, t, "esc");
            });
            caps(ui, t, "Switches and checkboxes: rest, hover, pressed, focus");
            for on in [true, false] {
                ui.horizontal(|ui| {
                    for (_, state, focus) in POSES {
                        posed(ui, state, focus, |ui| switch(ui, t, "On", &mut on.clone()));
                    }
                    ui.add_space(t.space_l);
                    for (name, state, focus) in POSES {
                        posed(ui, state, focus, |ui| checkbox(ui, t, name, &mut on.clone()));
                    }
                });
            }
            caps(ui, t, "Run button: selected card, others, running, off");
            ui.horizontal(|ui| {
                price_key(ui, t, Price::UpTo("0.08 USD"), KeyState::Lit);
                price_key(ui, t, Price::UpTo("0.08 USD"), KeyState::Quiet);
                price_key(ui, t, Price::UpTo("0.60 USD"), KeyState::Stop);
            });
            ui.horizontal(|ui| {
                price_key(ui, t, Price::Free, KeyState::Quiet);
                price_key(ui, t, Price::Unknown, KeyState::Off);
                price_key(ui, t, Price::Pending, KeyState::Quiet);
                posed(ui, State::Hovered, false, |ui| price_key(ui, t, Price::Free, KeyState::Lit));
                posed(ui, State::Pressed, true, |ui| price_key(ui, t, Price::Free, KeyState::Lit));
            });
        });
        ui.add_space(t.space_xl);
        ui.vertical(|ui| {
            ui.set_width(330.0);
            caps(ui, t, "Fields");
            let [relay, name, cap] = fields;
            ui.spacing_mut().item_spacing.y = t.space_m;
            Field { label: "Relay address", hint: Some("Everyone who joins needs the same address."), ..Default::default() }.text(ui, t, relay);
            Field { label: "Project name", empty: Some("Untitled"), ..Default::default() }.text(ui, t, name).request_focus();
            Field { label: "Budget for each session", unit: Some("USD"), error: Some("Enter an amount of 0 or more."), ..Default::default() }.text(ui, t, cap);
            Field { label: "Fit", ..Default::default() }.choice(ui, t, "Crop to fill", |_| {});
            caps(ui, t, "Settings on a card");
            ui.spacing_mut().item_spacing.y = t.space_xs;
            let [contrast, grain, warmth] = amounts;
            setting_row(ui, t, "Contrast", Setting::Slider { value: contrast, range: 0.0..=2.0, step: 0.01 }, None);
            setting_row(ui, t, "Grain", Setting::Slider { value: grain, range: 0.0..=1.0, step: 0.01 }, None);
            posed(ui, State::Hovered, false, |ui| setting_row(ui, t, "Warmth", Setting::Slider { value: warmth, range: 0.0..=1.0, step: 0.01 }, None));
            setting_row(ui, t, "Blend mode", Setting::Choice { shown: "Soft light" }, None);
            setting_row(ui, t, "Always run again", Setting::Switch(&mut true), None);
            setting_row(ui, t, "Keep the seed", Setting::Switch(&mut false), None);
            setting_row(ui, t, "Font", Setting::Text("A family with quite a long name, Condensed"), None);
            ui.add_space(t.space_xs);
            posed(ui, State::Rest, true, |ui| setting_row(ui, t, "With the keyboard", Setting::Choice { shown: "Focus" }, None));
            ui.add_space(t.space_xs);
            setting_row(ui, t, "Strength", Setting::Slider { value: &mut 0.4, range: 0.0..=1.0, step: 0.1 }, Some("Connected"));
            setting_row(ui, t, "Loop", Setting::Switch(&mut false), Some("Connected"));
        });
        ui.add_space(t.space_xl);
        ui.vertical(|ui| {
            ui.set_width(330.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            caps(ui, t, "Menu");
            ui.add_space(t.space_xs);
            MenuRow { icon: Some(Icon::File), name: "New project", ..Default::default() }.show(ui, t);
            posed(ui, State::Hovered, false, |ui| {
                MenuRow { icon: Some(Icon::Run), name: "Generate", detail: Some("up to 0.08 USD"), keys: Some("⌘↵"), ..Default::default() }.show(ui, t)
            });
            posed(ui, State::Pressed, false, |ui| MenuRow { icon: Some(Icon::Copy), name: "Duplicate", keys: Some("⌘D"), ..Default::default() }.show(ui, t));
            posed(ui, State::Rest, true, |ui| MenuRow { icon: Some(Icon::Tag), name: "Tag", submenu: true, ..Default::default() }.show(ui, t));
            MenuRow { name: "Save as…", keys: Some("⇧⌘S"), ..Default::default() }.show(ui, t);
            MenuRow { icon: Some(Icon::Text), name: "Rename", keys: Some("F2"), why_not: Some("Select one card"), ..Default::default() }.show(ui, t);
            caps(ui, t, "Choices");
            ui.add_space(t.space_xs);
            for (n, (icon, color, name, hint, key)) in [
                (Icon::Image, t.wire_image, "Generate image", "Change or restyle it with a model", "G"),
                (Icon::Video, t.wire_video, "Generate video", "Set it moving from this frame", "V"),
                (Icon::Audio, t.wire_audio, "Generate sound", "A voice, music or an effect that is described at some length", "A"),
                (Icon::Mesh, t.wire_mesh, "Make 3D", "A model you can turn around", "D"),
            ]
            .into_iter()
            .enumerate()
            {
                ChoiceRow { tile: Tile::Kind(icon, color), name, hint, key: Some(key), lit: n == 0, ..Default::default() }.show(ui, t);
            }
            let why_not = Some("Select a card first");
            ChoiceRow { tile: Tile::Kind(Icon::Bypass, t.text_muted), name: "Bypass", sort: Some("Command"), why_not, ..Default::default() }.show(ui, t);
            caps(ui, t, "Objects");
            ui.add_space(t.space_xs);
            let flux =
                ObjectRow { picture: Tile::Letter("B"), name: "FLUX.2 max", hint: "Best detail", right: ["0.04 USD", "about 30 s"], ..Default::default() };
            ObjectRow { chosen: Some("In use"), low: true, ..flux }.show(ui, t);
            posed(ui, State::Hovered, false, |ui| ObjectRow { name: "FLUX.2 flash", hint: "Quick drafts", low: true, ..flux }.show(ui, t));
            ObjectRow { name: "FLUX.1 fill", low: true, why_not: Some("It needs a mask"), ..flux }.show(ui, t);
            ObjectRow { picture: Tile::Kind(Icon::Text, t.wire_text), name: "Narration", hint: "Waits for Slow push-in", ..Default::default() }.show(ui, t);
            caps(ui, t, "Icons");
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(t.space_m);
                for icon in Icon::ALL {
                    ui.add(icon.image(ui.ctx(), t.icon_size, t));
                }
            });
        });
    });
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_controls() {
    let Some(dir) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    for (kind, name) in [(ThemeKind::Dark, "dark"), (ThemeKind::Light, "light")] {
        let state = (["wss://relay.example".to_owned(), "Dune fi".to_owned(), "-4".to_owned()], [1.28, 0.1, 0.34]);
        let mut h = panel(kind, vec2(1310.0, 980.0), state, gallery);
        h.run_steps(4);
        h.render().unwrap().save(std::path::Path::new(&dir).join(format!("controls-{name}.png"))).unwrap();
    }
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_lists_with_nothing_in_them() {
    let Some(dir) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    for (kind, name) in [(ThemeKind::Dark, "dark"), (ThemeKind::Light, "light")] {
        let mut h = panel(kind, vec2(1200.0, 300.0), (), |ui, t, ()| {
            ui.columns(3, |columns| {
                let [first, second, third] = columns else { return };
                first.spacing_mut().item_spacing.y = 0.0;
                section_head(first, t, "Models", "");
                loading(first, t, "Loading models…", 4, t.object_row_low);
                empty(second, t, Icon::Comments, "No comments yet", "Click a card to start one. Everyone in the project can read it.", Some("Add a comment"));
                cant_load(third, t, "The server's models couldn't be listed", "The server at 127.0.0.1:8188 didn't answer in 10 seconds.", true);
            });
        });
        h.run_steps(4);
        h.render().unwrap().save(std::path::Path::new(&dir).join(format!("blank-{name}.png"))).unwrap();
    }
}

#[test]
#[should_panic(expected = "two main actions")]
fn a_surface_with_two_main_actions_fails_its_tests() {
    let mut h = Harness::builder().build_ui(|ui| {
        egui::Area::new(egui::Id::new("surface")).show(ui.ctx(), |ui| {
            button("Save").look(Look::Primary).show(ui, &crate::theme::DARK);
            button("Share").look(Look::Primary).show(ui, &crate::theme::DARK);
        });
    });
    h.run();
}

/// A field in a row with small buttons is still as tall as a field.
#[test]
fn a_field_is_as_tall_inside_a_row_with_small_buttons() {
    let h = small(String::new(), |ui, t, text: &mut String| {
        crate::controls::entry(ui, t, Tile::Letter("s"), 0.0, |ui| {
            ui.spacing_mut().interact_size.y = t.card_row_height;
            Field { label: "Address", ..Default::default() }.text(ui, t, text);
        });
    });
    assert_eq!(h.get_by_role_and_label(Kind::TextInput, "Address").rect().height(), 32.0);
}

/// Where the place already says a part of it, a row draws fewer words, whole sentences as long as they
/// fit; a screen reader and the hover have all of them.
#[test]
fn a_row_draws_short_words_and_says_the_long_ones() {
    let long = "FLUX.2 pro makes pictures from a prompt. Priced by output megapixels; requires an account of your own.";
    let brief = "Makes pictures from a prompt. Priced by output megapixels; requires an account of your own.";
    let mut h = small((), move |ui, t, ()| {
        let short = Some(["FLUX.2 pro", brief]);
        ObjectRow { name: "FLUX.2 pro (BFL)", hint: long, short, right: ["0.05 USD", ""], low: true, ..Default::default() }.show(ui, t);
    });
    let painted = |h: &Harness<'_, ()>, wanted: &str| {
        let is = |shape: &egui::Shape| matches!(shape, egui::Shape::Text(text) if text.galley.text() == wanted);
        h.output().shapes.iter().any(|clipped| is(&clipped.shape))
    };
    assert!(painted(&h, "FLUX.2 pro") && painted(&h, "Makes pictures from a prompt"));
    let row = h.get_by_label("FLUX.2 pro (BFL)");
    assert_eq!(row.accesskit_node().value(), Some(format!("{long}, 0.05 USD")));
    row.hover();
    h.run_steps(60);
    h.get_by_label(long);
}

/// Of a long list only what is in sight is drawn, and all of it has its room.
#[test]
fn a_long_list_draws_only_what_is_in_sight() {
    let mut h = small(0usize, |ui, t, drawn: &mut usize| {
        *drawn = 0;
        egui::ScrollArea::vertical().show(ui, |ui| {
            rows_in_view(
                ui,
                30.0,
                1000,
                |at| at,
                |ui, at| {
                    *drawn += 1;
                    button(format!("Row {at}")).size(Size::Card).show(ui, t);
                },
            );
            ui.label("The end");
        });
    });
    assert!((10..30).contains(h.state()), "{}", h.state());
    let (first, second) = (h.get_by_label("Row 0").rect(), h.get_by_label("Row 1").rect());
    assert!(first.bottom() <= second.top());
    h.get_by_label("The end").scroll_to_me();
    h.run();
    h.get_by_label("Row 999");
    assert!(h.query_by_label("Row 0").is_none() && (10..30).contains(h.state()), "{}", h.state());
}

/// What a row has no room for goes at the end of a phrase, never in the middle of one while there is a
/// better place.
#[test]
fn a_hint_ends_where_a_phrase_does() {
    let h = panel(ThemeKind::Dark, vec2(240.0, 400.0), (), |ui, t, ()| {
        for (name, hint) in [
            ("a", "Compact pictures from a prompt that says all of what is wanted"),
            ("b", "Edits one image (PNG, JPEG or WebP, up to 10 MiB) as a prompt describes"),
            ("c", "Quick drafts. Priced by the megapixel of what comes out."),
            ("d", "Uninterruptedly long-winded description without anywhere to stop"),
        ] {
            ObjectRow { name, hint, low: true, ..Default::default() }.show(ui, t);
        }
    });
    let painted = |wanted: &str| {
        let is = |shape: &egui::Shape| matches!(shape, egui::Shape::Text(text) if text.galley.text() == wanted);
        h.output().shapes.iter().any(|clipped| is(&clipped.shape))
    };
    for wanted in ["Compact pictures", "Edits one image", "Quick drafts", "Uninterruptedly long-winded description without anywhere to stop"] {
        assert!(painted(wanted), "{wanted}");
    }
}
