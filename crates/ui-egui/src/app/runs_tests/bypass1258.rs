//! Bypass and Run from here (#1258) by pointer and keyboard, against the mock provider: what is charged,
//! what comes back, and what is said before anything runs.
use super::*;
use crate::app::bypass::{BYPASS, FROM_HERE, UNBYPASS};

pub(super) const WRITER: NodeId = NodeId::from_bytes([81; 16]);
pub(super) const GRADE: NodeId = NodeId::from_bytes([82; 16]);
pub(super) const POSTER: NodeId = NodeId::from_bytes([83; 16]);

const MORE: &str = r#"
[[model]]
id = "mock-writer"
provider = "mock"
provider_model = "mock-text"
label = "Mock writer"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.01 USD" }
[[model.modes]]
id = "text-to-text"
output = "text"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]

[[model]]
id = "mock-edit"
provider = "mock"
provider_model = "mock-edit"
label = "Mock edit"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.05 USD" }
[[model.modes]]
id = "image-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }, { role = "image", modality = "image", min = 1, max = 4 }]

[[model]]
id = "mock-touch"
provider = "mock"
provider_model = "mock-touch"
label = "Mock touch"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.02 USD" }
[[model.modes]]
id = "image-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }, { role = "image", modality = "image", min = 1, max = 4 }]
"#;

/// Writer → Dune (`N`) → Grade → Poster. `writer` is the writer's model.
pub(super) fn chain(writer: &str, x: f32) -> (Harness<'static, NodeCraftApp>, MockProvider) {
    chain_with(writer, x, MockModel::new(MockOutput::Image))
}

/// [`chain`], with Dune's model.
pub(super) fn chain_with(writer: &str, x: f32, dune: MockModel) -> (Harness<'static, NodeCraftApp>, MockProvider) {
    let other = |name: &str, output| (name.to_owned(), MockModel::new(output));
    let mock = MockProvider::new(
        "mock",
        [("mock-image".to_owned(), dune), other("mock-touch", MockOutput::Image), other("mock-edit", MockOutput::Image), other("mock-text", MockOutput::Text)],
    );
    let h = scene_in(&models(), "mock-square", making(mock.clone()), |project, kinds| lay(writer, x, project, kinds));
    (h, mock)
}

/// The catalog of the chain.
pub(super) fn models() -> String {
    format!("{MOCK_IMAGE}{MORE}")
}

/// Lays the chain on the canvas that has Dune.
pub(super) fn lay(writer: &str, x: f32, project: &mut Project, kinds: &nodecraft_nodes::Registry) {
    let text = |words: &str| Value::Text(words.into());
    for (id, kind, title, at, values) in [
        (WRITER, "generation.text", "Writer", x, vec![("model", text(writer)), ("prompt", text("Describe a dune"))]),
        (GRADE, "generation.image", "Grade", x + 700.0, vec![("model", text("mock-touch")), ("prompt", text("Warmer"))]),
        (POSTER, "generation.image", "Poster", x + 1050.0, vec![("model", text("mock-edit")), ("prompt", text("A poster of it"))]),
    ] {
        let values = values.into_iter().map(|(name, value)| (name.into(), value)).collect();
        let mut node = kinds.get(kind).unwrap().instantiate_instance(id, Default::default(), &values).unwrap();
        node.title = title.into();
        node.pos = nodecraft_graph::Position { x: at, y: 120.0 };
        Change::AddNode { canvas: C, node }.apply(project).unwrap();
    }
    let mut dune = project.canvases()[&C].nodes()[&N].clone();
    dune.title = "Dune".into();
    dune.pos.x = x + 350.0;
    Change::SetNode { canvas: C, node: dune }.apply(project).unwrap();
    for (n, from, to, port) in [(1, WRITER, N, "prompt"), (2, N, GRADE, "image"), (3, GRADE, POSTER, "image")] {
        let edge = json!({"id": EdgeId::from_bytes([n; 16]), "from": {"node": from, "port": "out"}, "to": {"node": to, "port": port}, "order": 0});
        Change::Connect { canvas: C, edge: serde_json::from_value(edge).unwrap() }.apply(project).unwrap();
    }
}

/// The chain with a result on every card, which cost four calls.
pub(super) fn made() -> (Harness<'static, NodeCraftApp>, MockProvider) {
    let (mut h, mock) = chain("mock-writer", 20.0);
    keys(&mut h, egui::Modifiers::COMMAND, egui::Key::Enter);
    go(&mut h, "Run changed for 0.12 USD");
    assert_eq!(asked(&mock), ["mock-text", "mock-image", "mock-touch", "mock-edit"]);
    (h, mock)
}

pub(super) fn asked(mock: &MockProvider) -> Vec<String> {
    mock.requests().iter().map(|request| request.model.clone()).collect()
}

/// Presses a key once what may still arrive has: a card that works by itself changes the canvas.
pub(super) fn keys(h: &mut Harness<'static, NodeCraftApp>, modifiers: egui::Modifiers, key: egui::Key) {
    settled(h);
    h.key_press_modifiers(modifiers, key);
    h.run_steps(4);
}

pub(super) fn settled(h: &mut Harness<'static, NodeCraftApp>) {
    crate::app::tests::pictures(h);
    crate::app::tests::cards_done(h);
}

/// Accepts the question that comes, whose button is called `label`, and waits for the end of the run.
pub(super) fn go(h: &mut Harness<'static, NodeCraftApp>, label: &str) {
    frames_until(h, |app| app.run_confirm.is_some());
    h.get_by_role_and_label(Role::Button, label);
    press(h, Role::Button, label);
    frames_until(h, |app| idle(app) && app.run_confirm.is_none());
    settled(h);
    h.run_steps(4);
}

pub(super) fn card(h: &Harness<'static, NodeCraftApp>, id: NodeId) -> nodecraft_graph::Node {
    h.state().session.document().canvases()[&C].nodes()[&id].clone()
}

pub(super) fn bypassed(h: &Harness<'static, NodeCraftApp>) -> Vec<NodeId> {
    h.state().session.document().canvases()[&C].nodes().values().filter(|node| node.bypass_switch()).map(|node| node.id).collect()
}

pub(super) fn choose(h: &mut Harness<'static, NodeCraftApp>, cards: &[NodeId]) {
    settled(h);
    h.state_mut().selection.replace(cards.iter().copied().collect());
    h.run_steps(4);
}

/// Opens the menu of `id` with a secondary click on its card.
fn menu(h: &mut Harness<'static, NodeCraftApp>, id: NodeId) {
    settled(h);
    let app = h.state();
    let pos = app.view.rect_to_screen(app.viewport.min, app.painted[&id]).min + Vec2::splat(6.0);
    h.hover_at(pos);
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }
    h.run_steps(4);
}

#[test]
fn a_card_is_bypassed_by_key_in_its_menu_on_its_toolbar_and_in_the_palette() {
    let (mut h, _) = chain("mock-writer", 20.0);
    choose(&mut h, &[GRADE]);
    keys(&mut h, egui::Modifiers::COMMAND, egui::Key::B);
    assert_eq!(bypassed(&h), [GRADE]);
    assert!(h.query_by_role_and_label(Role::Button, "Rename Grade, bypassed").is_some(), "the card says so");
    crate::app::card_toolbar::press(&mut h, UNBYPASS);
    assert!(bypassed(&h).is_empty());
    crate::app::card_toolbar::press(&mut h, BYPASS);
    assert_eq!(bypassed(&h), [GRADE]);
    // One undo step each.
    keys(&mut h, egui::Modifiers::COMMAND, egui::Key::Z);
    assert!(bypassed(&h).is_empty());

    // The menu and the key are for all chosen cards: only when every one is bypassed do they switch it off.
    choose(&mut h, &[N, GRADE]);
    menu(&mut h, GRADE);
    h.get_by_role_and_label(Role::Button, "Bypass (2 cards)").click();
    h.run_steps(4);
    assert_eq!(bypassed(&h), [GRADE, N]);
    choose(&mut h, &[N, GRADE, POSTER]);
    keys(&mut h, egui::Modifiers::COMMAND, egui::Key::B);
    assert_eq!(bypassed(&h), [GRADE, POSTER, N]);
    menu(&mut h, GRADE);
    h.get_by_role_and_label(Role::Button, "Switch bypass off (3 cards)").click();
    h.run_steps(4);
    assert!(bypassed(&h).is_empty());

    choose(&mut h, &[POSTER]);
    assert!(h.state_mut().dispatch_palette_command("node.bypass_set"));
    assert_eq!(bypassed(&h), [POSTER]);
}

#[test]
fn nothing_is_bypassed_where_the_switch_means_nothing_or_text_is_being_written() {
    let (mut h, _) = chain("mock-writer", 20.0);
    choose(&mut h, &[]);
    keys(&mut h, egui::Modifiers::COMMAND, egui::Key::B);
    assert!(h.state().notice.as_deref().is_some_and(|notice| notice.contains("Select a card")), "{:?}", h.state().notice);
    let params = h.state().palette_command_params("node.bypass_set");
    assert_eq!(params, json!({}), "the palette doesn't list it then");
    choose(&mut h, &[N]);
    let field = h.get_all_by_role_and_label(Role::TextInput, "Prompt").next().unwrap().rect().center();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: field, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }
    assert!(crate::canvas::text_input_focused(&h.ctx), "the click went into a prompt");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::B);
    h.run_steps(4);
    assert!(bypassed(&h).is_empty());
}

#[test]
fn a_bypassed_card_is_not_charged_and_switching_it_back_finds_the_earlier_result() {
    let (mut h, mock) = made();
    let (first, spent) = (card(&h, POSTER).active, mock.billed());
    choose(&mut h, &[GRADE]);
    keys(&mut h, egui::Modifiers::COMMAND, egui::Key::B);
    let outdated = |h: &Harness<'static, NodeCraftApp>| h.state().stale_badges.as_ref().unwrap().nodes.iter().copied().collect::<Vec<_>>();
    assert_eq!(outdated(&h), [POSTER], "what follows is out of date, the bypassed card isn't");
    // Dune's picture itself goes to the poster now.
    keys(&mut h, egui::Modifiers::COMMAND, egui::Key::Enter);
    go(&mut h, "Run changed for 0.05 USD");
    assert_eq!(mock.billed(), spent + 1);
    let second = card(&h, POSTER).active;
    assert_ne!(first, second);
    // Back and forth: each side was bought once.
    for shown in [first, second, first] {
        choose(&mut h, &[GRADE]);
        keys(&mut h, egui::Modifiers::COMMAND, egui::Key::B);
        assert_eq!((card(&h, POSTER).active, outdated(&h)), (shown, vec![]));
        keys(&mut h, egui::Modifiers::COMMAND, egui::Key::Enter);
        frames_until(&mut h, |app| app.notice.is_some());
        assert_eq!(h.state().notice.as_deref(), Some(crate::app::generate::NOTHING_TO_RUN));
        h.state_mut().notice = None;
    }
    assert_eq!(mock.billed(), spent + 1);
}

#[test]
fn run_from_here_runs_the_card_and_what_follows_at_the_price_it_said() {
    let (mut h, mock) = made();
    let spent = mock.billed();
    choose(&mut h, &[N]);
    keys(&mut h, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Enter);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.get_by_label("Runs 3 cards: Dune, Grade, Poster.");
    assert_eq!(mock.billed(), spent, "it asks first");
    go(&mut h, "Run from here for 0.11 USD");
    assert_eq!(asked(&mock)[4..], ["mock-image", "mock-touch", "mock-edit"], "the writer isn't asked again");
    assert_eq!([WRITER, N, GRADE, POSTER].map(|id| card(&h, id).history.len()), [1, 2, 2, 2]);

    // From the menu, of the last card.
    choose(&mut h, &[POSTER]);
    menu(&mut h, POSTER);
    h.get_by_role_and_label(Role::Button, FROM_HERE).click();
    h.run_steps(4);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.get_by_role_and_label(Role::Button, "Run from here for 0.05 USD");
    press(&mut h, Role::Button, "Cancel");
    assert_eq!(mock.billed(), spent + 3);
}

/// Run from here finds cards nobody chose, one of which may be running already: made again beside that,
/// it would be charged twice.
#[test]
fn run_from_here_waits_for_a_card_of_its_own_that_is_running() {
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let (mut h, mock) = chain_with("mock-writer", 20.0, slow);
    settled(&mut h);
    h.state_mut().request_generate(WRITER).unwrap();
    go(&mut h, "Generate for 0.01 USD");
    h.state_mut().request_generate(N).unwrap();
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.is_running(C, N) && runs.jobs().iter().any(|job| job.sent)));
    let (sent, billed) = (asked(&mock), mock.billed());
    assert_eq!(sent, ["mock-text", "mock-image"]);
    // From the running card, and from the one before it, which isn't running itself.
    for (from, price) in [(N, "0.11"), (WRITER, "0.12")] {
        choose(&mut h, &[from]);
        keys(&mut h, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Enter);
        frames_until(&mut h, |app| app.run_confirm.is_some());
        h.get_by_label_contains("1 card in this run is still running from an earlier run.");
        let label = format!("Run from here for {price} USD");
        assert!(h.get_by_role_and_label(Role::Button, &label).accesskit_node().is_disabled());
        press(&mut h, Role::Button, &label);
        h.run_steps(4);
        assert!(h.state().run_confirm.is_some(), "it is still only asked");
        press(&mut h, Role::Button, "Cancel");
        h.run_steps(4);
    }
    assert_eq!((asked(&mock), mock.billed()), (sent, billed), "nothing more was sent or charged");
}

#[test]
fn run_from_here_names_what_is_missing_or_out_of_date_before_it() {
    let (mut h, mock) = chain("mock-writer", 20.0);
    choose(&mut h, &[N]);
    assert!(h.state_mut().dispatch_palette_command("run.from_here"));
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.get_by_label("“Dune” needs a result from “Writer”, which has none. Run “Writer” first.");
    assert!(h.query_by_label_contains("input_unavailable").is_none(), "once, and by name");
    assert!(h.query_by_label_contains("Run from here for").is_none(), "there is nothing to accept");
    press(&mut h, Role::Button, "Cancel");
    assert!(mock.requests().is_empty());

    let (mut h, mock) = made();
    let prompt = json!({"canvas": C, "id": WRITER, "name": "prompt", "value": Value::Text("Describe a wave".into())});
    h.state_mut().session.dispatch("node.param_set", &prompt).unwrap();
    choose(&mut h, &[N]);
    keys(&mut h, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Enter);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.get_by_label("“Writer” is out of date. Its result is used as it is.");
    go(&mut h, "Run from here for 0.11 USD");
    assert_eq!(asked(&mock).iter().filter(|model| *model == "mock-text").count(), 1);
}

#[test]
fn shift_in_the_prompt_asks_for_a_run_from_here_with_what_was_typed() {
    let (mut h, mock) = made();
    choose(&mut h, &[POSTER]);
    let title = h.get_by_role_and_label(Role::Button, "Rename Poster").rect();
    let fields: Vec<Rect> = h.get_all_by_role_and_label(Role::TextInput, "Prompt").map(|field| field.rect()).collect();
    let field = fields.iter().find(|field| field.left() < title.right() && field.right() > title.left()).unwrap().center();
    h.hover_at(field);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: field, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }
    h.event(egui::Event::Text(" in red".into()));
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Enter);
    h.run_steps(4);
    go(&mut h, "Run from here for 0.05 USD");
    let sent = format!("{:?}", mock.requests().last().unwrap());
    assert!(sent.contains("in red"), "{sent}");
}

#[test]
fn a_card_with_nothing_to_pass_on_says_so_and_offers_the_way_back() {
    // Dune takes a text and makes a picture: past it there is no picture for Grade.
    let (mut h, mock) = made();
    choose(&mut h, &[N]);
    keys(&mut h, egui::Modifiers::COMMAND, egui::Key::B);
    h.state_mut().selection.only(WRITER);
    h.run_steps(4);
    assert!(h.query_by_label_contains("“Grade” needs an image from here").is_some());
    assert!(h.query_by_label("An input gets nothing").is_some(), "the card that waits says it too");
    // The keyboard's Generate says why not, and nothing is asked for.
    h.state_mut().request_generate(N).unwrap_err();
    choose(&mut h, &[POSTER]);
    keys(&mut h, egui::Modifiers::COMMAND, egui::Key::Enter);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.get_by_label("“Grade” gets nothing from “Dune”, which is bypassed and has nothing to pass on.");
    press(&mut h, Role::Button, "Cancel");
    let buttons: Vec<_> = h.get_all_by_role_and_label(Role::Button, UNBYPASS).map(|button| button.rect().center()).collect();
    assert_eq!(buttons.len(), 1, "on the card; the toolbar is another card's");
    h.get_by_role_and_label(Role::Button, UNBYPASS).click();
    h.run_steps(4);
    assert!(bypassed(&h).is_empty());
    assert!(h.query_by_label("An input gets nothing").is_none());
    assert_eq!(mock.requests().len(), 4);
}

#[test]
fn a_bypassed_cards_run_button_is_off_and_needs_no_provider() {
    // The writer's provider isn't set up: bypassed, nobody asks for it.
    let (mut h, mock) = chain("other-writer", 20.0);
    let source = json!({"canvas": C, "node": h.state().session.kinds().get("source.text").unwrap().instantiate_instance(
        NodeId::from_bytes([84; 16]), Default::default(), &[("text".into(), Value::Text("A long dune".into()))].into()).unwrap()});
    h.state_mut().session.dispatch("node.add", &source).unwrap();
    let edge = json!({"id": EdgeId::from_bytes([4; 16]), "from": {"node": NodeId::from_bytes([84; 16]), "port": "out"}, "to": {"node": WRITER, "port": "prompt"}, "order": 0});
    h.state_mut().session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    choose(&mut h, &[WRITER]);
    keys(&mut h, egui::Modifiers::COMMAND, egui::Key::B);
    let off: Vec<_> = h.get_all_by_role_and_label(Role::Button, "Generate").filter(|key| key.accesskit_node().is_disabled()).collect();
    assert_eq!(off.iter().map(|key| key.accesskit_node().value()).collect::<Vec<_>>(), [Some("Not run".to_owned())]);
    keys(&mut h, egui::Modifiers::COMMAND, egui::Key::Enter);
    go(&mut h, "Run changed for 0.11 USD");
    let sent = format!("{:?}", mock.requests()[0]);
    assert!(sent.contains("A long dune"), "the text went on past the writer: {sent}");
}

#[test]
fn the_minimap_shows_a_bypassed_card_as_an_outline() {
    let (mut h, _) = chain("mock-writer", 20.0);
    choose(&mut h, &[]);
    let map = crate::app::tests::opened_map(&mut h);
    h.run_steps(30);
    // The cards on the map: (filled, only an outline).
    let cards = |h: &Harness<'static, NodeCraftApp>| {
        let t = h.state().theme.tokens();
        let (picture, muted) = (t.wire(nodecraft_types::Modality::Image), t.text_muted);
        let mut found = (0, 0);
        for clipped in &h.output().shapes {
            if let egui::Shape::Rect(rect) = &clipped.shape
                && map.contains_rect(rect.rect)
                && rect.rect.width() < map.width() / 2.0
            {
                found.0 += usize::from(rect.fill == picture);
                found.1 += usize::from(rect.fill == egui::Color32::TRANSPARENT && rect.stroke.color == muted);
            }
        }
        found
    };
    assert_eq!(cards(&h), (3, 0));
    choose(&mut h, &[GRADE]);
    keys(&mut h, egui::Modifiers::COMMAND, egui::Key::B);
    assert_eq!(cards(&h), (2, 1));
}

/// What went wrong on a card is no longer told once that card is left out; what went wrong on another one is.
#[test]
fn a_failure_is_no_longer_told_once_its_card_is_bypassed() {
    use crate::app::notices::{NoticeKind, Work};
    let (mut h, _) = made();
    let app = h.state_mut();
    for (text, card) in [("Grade went wrong.", GRADE), ("Poster went wrong.", POSTER)] {
        app.notice = app.notices.failure(NoticeKind::Error, text, [((C, card), Work::Run)], None);
    }
    let told = |h: &Harness<'static, NodeCraftApp>| ["Grade went wrong.", "Poster went wrong."].map(|text| h.state().notices.kind_of(text).is_some());
    choose(&mut h, &[GRADE]);
    keys(&mut h, egui::Modifiers::COMMAND, egui::Key::B);
    assert_eq!((bypassed(&h), told(&h)), (vec![GRADE], [false, true]));
    keys(&mut h, egui::Modifiers::COMMAND, egui::Key::B);
    assert_eq!((bypassed(&h), told(&h)), (vec![], [false, true]));
}

/// One that may have been charged is told on until somebody has looked: leaving the card out settles nothing.
#[test]
fn a_failure_that_may_have_been_charged_is_told_over_the_switch() {
    use crate::app::notices::{NoticeKind, Work};
    let (mut h, _) = made();
    let app = h.state_mut();
    app.runs.as_mut().unwrap().test_failed(C, GRADE, "the connection broke, and the job may have been charged");
    app.notice = app.notices.failure(NoticeKind::Error, "Grade may have been charged.", [((C, GRADE), Work::Run)], None);
    choose(&mut h, &[GRADE]);
    for off in [vec![GRADE], vec![]] {
        keys(&mut h, egui::Modifiers::COMMAND, egui::Key::B);
        assert_eq!((bypassed(&h), h.state().notices.kind_of("Grade may have been charged.").is_some()), (off, true));
    }
}

/// Gives the picture cards results with something to see: a dune at dusk, and the same warmer.
fn painted(h: &mut Harness<'static, NodeCraftApp>) {
    let session = &mut h.state_mut().session;
    for (n, card) in (1u8..).zip([N, GRADE, POSTER]) {
        let warm = if card == N { 0.0 } else { 60.0 };
        let pixels = (0..360 * 270).flat_map(|at: u32| {
            let (x, y) = ((at % 360) as f32 / 360.0, (at / 360) as f32 / 270.0);
            let ridge = 0.62 + 0.14 * (x * 5.0 + 0.6).sin();
            let sand = y > ridge;
            let (r, g, b) = if sand { (206.0 - y * 90.0, 150.0 - y * 70.0, 98.0) } else { (70.0 + y * 150.0, 90.0 + y * 90.0, 150.0 - y * 20.0) };
            [r + warm, g, b - warm, 255.0].map(|channel| channel as u8)
        });
        let png = nodecraft_media::encode_png(360, 270, &pixels.collect::<Vec<_>>(), &Default::default()).unwrap();
        let file = nodecraft_types::AssetRef { hash: session.import_asset(&png).unwrap(), mime: "image/png".parse().unwrap(), meta: Default::default() };
        let canvas = &session.document().canvases()[&C];
        let mut result = nodecraft_graph::Generation::new(nodecraft_types::GenerationId::from_bytes([n; 16]), vec![Value::List(vec![Value::Media(file)])]);
        result.input_hash = Some(nodecraft_exec::staleness::input_hash(canvas, session.kinds(), card).unwrap());
        session.dispatch("run.record", &json!({"canvas": C, "results": [{"node": card, "generation": result}]})).unwrap();
    }
}

/// `NODECRAFT_SHOTS=<folder> cargo nextest run … pictures_of_bypass --run-ignored only`.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_bypass_and_run_from_here() {
    use crate::app::appearance::look_tests::{save_both, shell};
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS").map(std::path::PathBuf::from) else { return };
    type Do = fn(&mut Harness<'static, NodeCraftApp>);
    let grade: Do = |h| {
        choose(h, &[GRADE]);
        keys(h, egui::Modifiers::COMMAND, egui::Key::B);
        choose(h, &[N]);
    };
    let dune: Do = |h| {
        choose(h, &[N]);
        keys(h, egui::Modifiers::COMMAND, egui::Key::B);
        choose(h, &[POSTER]);
    };
    let price: Do = |h| {
        let plain = json!({"canvas": C, "id": WRITER, "name": "prompt", "value": Value::Text("Describe a wave".into())});
        h.state_mut().session.dispatch("node.param_set", &plain).unwrap();
        choose(h, &[N]);
        keys(h, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Enter);
        frames_until(h, |app| app.run_confirm.is_some());
    };
    let (wide, small) = (Vec2::new(1500.0, 850.0), Vec2::new(640.0, 400.0));
    for (name, size, zoom, pan, act) in [
        ("chain", wide, 1.0, Vec2::new(20.0, 40.0), grade),
        ("chain-far", wide, 0.4, Vec2::new(200.0, 200.0), grade),
        ("chain-farther", wide, 0.15, Vec2::new(300.0, 300.0), grade),
        ("nothing-to-pass-on", wide, 1.0, Vec2::new(20.0, 40.0), dune),
        ("price", wide, 1.0, Vec2::new(20.0, 40.0), price),
        ("small-chain", small, 1.0, Vec2::new(-650.0, -30.0), grade),
        ("small-price", small, 1.0, Vec2::new(-300.0, -30.0), price),
    ] {
        // Into the window first: a picture is shown by the window that read it.
        let mut h = shell(made().0.into_state(), size, crate::theme::ThemeKind::Dark);
        painted(&mut h);
        // The mock needs no key; without the name of any the question would say that no provider is set up.
        h.state_mut().key_accounts.remember(&nodecraft_engine::secrets::Account::new("openai").unwrap());
        act(&mut h);
        h.state_mut().set_agent_open(false);
        h.state_mut().view = CanvasView { zoom, pan };
        h.state_mut().navigation.visible = size == wide;
        h.run_steps(30);
        save_both(&mut h, &folder, name);
        if name == "chain" {
            let app = h.state();
            let rect = app.view.rect_to_screen(app.viewport.min, app.painted[&GRADE]);
            h.state_mut().selection.only(GRADE);
            let pos = rect.min + Vec2::splat(6.0);
            h.hover_at(pos);
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
                h.run_steps(2);
            }
            h.run_steps(20);
            save_both(&mut h, &folder, "menu");
        }
    }
}
