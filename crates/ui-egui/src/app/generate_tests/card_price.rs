//! The price on a card's run button: the confirmation's own, from the read-only quote, worked out
//! only for cards in sight, one a frame, and never again once it is known.
use super::*;

const M: NodeId = NodeId::from_bytes([88; 16]);
const L: NodeId = NodeId::from_bytes([89; 16]);

/// Frames as a window draws them, 60 a second, over `app`.
fn window(app: NodeCraftApp) -> Harness<'static, NodeCraftApp> {
    Harness::builder()
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(120)
        .with_size(Vec2::new(1200.0, 850.0))
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app)
}

/// The scene with two more cards like its first, none of them quoted yet.
fn three() -> Harness<'static, NodeCraftApp> {
    let (mut h, _) = scene("mock-square");
    for (id, x) in [(M, 500.0), (L, 850.0)] {
        let mut more = node(h.state()).clone();
        more.id = id;
        more.pos = nodecraft_graph::Position { x, y: 120.0 };
        h.state_mut().session.dispatch("node.add", &json!({"canvas": C, "node": more})).unwrap();
    }
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(nodecraft_provider_testkit::mock::MockProvider::standard())).unwrap();
    for id in [N, M, L] {
        routing.select(id, "mock", binding.target()).unwrap();
    }
    h.state_mut().session.set_provider_routing(routing).unwrap();
    let mut app = h.into_state();
    app.prices = Default::default();
    app.selection.clear();
    window(app)
}

/// Long enough for every price there will be.
fn settle(h: &mut Harness<'static, NodeCraftApp>) {
    for _ in 0..40 {
        h.step();
    }
}

fn quoted<'a>(h: &'a Harness<'static, NodeCraftApp>) -> &'a [NodeId] {
    &h.state().prices.quoted
}

fn next_frame(h: &Harness<'static, NodeCraftApp>) -> std::time::Duration {
    h.output().viewport_output.get(&egui::ViewportId::ROOT).unwrap().repaint_delay
}

/// What the run button of the only card in sight says.
fn on_the_key(h: &Harness<'static, NodeCraftApp>) -> Option<String> {
    h.get_by_role_and_label(Role::Button, "Generate").accesskit_node().value()
}

fn prompt(h: &mut Harness<'static, NodeCraftApp>, id: NodeId, words: &str) {
    let set = json!({"canvas": C, "id": id, "name": "prompt", "value": {"type": "text", "value": words}});
    h.state_mut().session.dispatch("node.param_set", &set).unwrap();
}

#[test]
fn the_run_button_says_what_the_confirmation_will_ask_for() {
    let bound = MOCK_IMAGE.replace(r#"price = "0.04 USD" }"#, "price = \"0.04 USD\" }\nup_to = true");
    let free = MOCK_IMAGE.replace(r#"{ type = "per_call", price = "0.04 USD" }"#, r#"{ type = "free" }"#);
    let unsure = MOCK_IMAGE.replace(r#"{ type = "per_call", price = "0.04 USD" }"#, r#"{ type = "by_usage", currency = "USD" }"#);
    for (catalog, key, asked) in [
        (MOCK_IMAGE, "0.04 USD est.", "0.04 USD"),
        (&bound, "up to 0.04 USD", "Up to 0.04 USD"),
        (&free, "Free", "No charge"),
        (&unsure, "Price not known", "Unknown price"),
    ] {
        let (mut h, runs) = scene_in_catalog("mock-square", false, catalog);
        settle(&mut h);
        assert_eq!(on_the_key(&h).as_deref(), Some(key));
        assert!(h.state().run_confirm.is_none() && runs.lock().unwrap().is_empty(), "a price on a card asks nothing and starts nothing");
        press(&mut h, Role::Button, "Generate");
        assert!(h.state().run_confirm.is_some(), "the question comes all the same");
        assert!(h.query_all_by_label(asked).next().is_some(), "{asked}");
        assert!(runs.lock().unwrap().is_empty());
    }
}

#[test]
fn how_many_a_run_makes_is_on_the_card_when_the_price_takes_the_counters_room() {
    let dear = MOCK_IMAGE.replace(r#"price = "0.04 USD" }"#, "price = \"123456789.01 USD\" }\nup_to = true");
    let (mut h, _) = scene_in_catalog("mock-square", false, &dear);
    settle(&mut h);
    assert!(h.query_by_label_contains(" variations").is_none(), "one for one press goes without saying");
    h.state_mut().session.dispatch("node.variations_set", &json!({"canvas": C, "id": N, "count": 4})).unwrap();
    settle(&mut h);
    assert_eq!(on_the_key(&h).as_deref(), Some("up to 493827156.04 USD"));
    assert!(h.query_by_label("More variations").is_none(), "the counter is in the run settings");
    assert!(h.query_by_role_and_label(Role::ComboBox, "Aspect").is_some(), "what the ratio is nothing else says");
    assert!(h.get_by_label("4 variations").rect().bottom() <= h.get_by_role_and_label(Role::Button, "Generate").rect().top());
}

#[test]
fn the_ratio_and_the_counter_have_room_beside_every_usual_price() {
    let bound = MOCK_IMAGE.replace(r#"price = "0.04 USD" }"#, "price = \"0.04 USD\" }\nup_to = true");
    let unsure = MOCK_IMAGE.replace(r#"{ type = "per_call", price = "0.04 USD" }"#, r#"{ type = "by_usage", currency = "USD" }"#);
    let mut places = Vec::new();
    for catalog in [MOCK_IMAGE, &bound, &unsure] {
        let (mut h, _) = scene_in_catalog("mock-square", false, catalog);
        for ratio in ["1:1", "16:9"] {
            let set = json!({"canvas": C, "id": N, "name": "aspect", "value": {"type": "text", "value": ratio}});
            h.state_mut().session.dispatch("node.param_set", &set).unwrap();
            settle(&mut h);
            let choice = h.get_by_role_and_label(Role::ComboBox, "Aspect");
            assert_eq!(choice.accesskit_node().value().as_deref(), Some(ratio));
            let more = h.get_by_label("More variations").rect();
            let settings = h.get_by_label("Run settings").rect();
            let key = h.get_by_role_and_label(Role::Button, "Generate").rect();
            let parts = [choice.rect(), h.get_by_label("Fewer variations").rect(), more, settings, key];
            for pair in parts.windows(2) {
                assert!(pair[0].right() <= pair[1].left() + 0.5, "{ratio}: {:?} is over what follows it: {parts:?}", pair[0]);
            }
            places.push((ratio, choice.rect().left(), settings.left()));
        }
    }
    let first = &places[..2];
    assert!(places.chunks(2).all(|one| one == first), "whatever a run costs, they stay where they are: {places:?}");
}

/// Every variation is in the price, and a run that is refused has none.
#[test]
fn the_price_follows_the_card() {
    let (h, _) = scene("mock-square");
    let mut h = window(h.into_state());
    settle(&mut h);
    h.state_mut().session.dispatch("node.variations_set", &json!({"canvas": C, "id": N, "count": 3})).unwrap();
    h.step();
    assert_eq!(on_the_key(&h), None, "the old price is gone with the first frame");
    settle(&mut h);
    assert_eq!(on_the_key(&h).as_deref(), Some("0.12 USD est."));
    prompt(&mut h, N, "");
    settle(&mut h);
    assert_eq!(on_the_key(&h).as_deref(), Some("Price not known"), "not a run that costs nothing");
}

#[test]
fn prices_wait_for_a_pause_and_come_one_a_frame_the_selected_card_first() {
    let mut h = three();
    h.state_mut().selection.only(L);
    prompt(&mut h, M, "A green square");
    h.state_mut().prices.quoted.clear();
    for frame in 0..14 {
        h.step();
        assert!(quoted(&h).is_empty(), "frame {frame}: a quarter of a second passes first");
    }
    h.step();
    for frame in 0..10 {
        let before = quoted(&h).len();
        h.step();
        assert!(quoted(&h).len() <= before + 1, "frame {frame}: {:?}", quoted(&h));
    }
    assert_eq!(quoted(&h).first(), Some(&L));
    let mut all = quoted(&h).to_vec();
    all.sort();
    assert_eq!(all, [N, M, L], "each of them once");

    // While the document keeps changing nothing is quoted.
    for turn in 0..30 {
        prompt(&mut h, N, &format!("A red square, take {turn}"));
        h.step();
    }
    assert_eq!(quoted(&h).len(), 3);
    settle(&mut h);
    assert_eq!(quoted(&h).len(), 6);
}

#[test]
fn a_card_out_of_sight_is_never_quoted() {
    // Panned away, zoomed out to where cards are blocks, and in the overview.
    for view in [CanvasView { zoom: 1.0, pan: Vec2::new(-4000.0, 0.0) }, CanvasView { zoom: 0.54, pan: Vec2::ZERO }, CanvasView { zoom: 0.15, pan: Vec2::ZERO }]
    {
        let mut h = three();
        h.state_mut().view = view;
        h.state_mut().selection.only(M);
        settle(&mut h);
        assert_eq!(quoted(&h), [], "{view:?}");
        assert_eq!(next_frame(&h), std::time::Duration::MAX, "{view:?}: and nothing waits for one");
    }
    // One that is in sight among others that aren't.
    let mut h = three();
    h.state_mut().view = CanvasView { zoom: 1.0, pan: Vec2::new(-850.0, 0.0) };
    settle(&mut h);
    assert_eq!(quoted(&h), [L]);
}

#[test]
fn a_still_canvas_with_known_prices_asks_for_nothing() {
    let mut h = three();
    settle(&mut h);
    assert_eq!(quoted(&h).len(), 3);
    for _ in 0..30 {
        h.step();
        assert_eq!(next_frame(&h), std::time::Duration::MAX, "no frame is asked for");
    }
    assert_eq!(quoted(&h).len(), 3, "and nothing quoted twice");
}

#[test]
fn a_card_that_only_moves_keeps_its_price_and_an_edit_takes_only_its_own() {
    let mut h = three();
    settle(&mut h);
    let known = |h: &Harness<'static, NodeCraftApp>| [N, M, L].map(|id| h.state().prices.shown(id).words());
    let price = || Some("0.04 USD est.".to_owned());
    h.state_mut().session.dispatch("node.move", &json!({"canvas": C, "id": M, "pos": {"x": 510.0, "y": 130.0}})).unwrap();
    h.step();
    assert_eq!(known(&h), [price(), price(), price()]);
    prompt(&mut h, M, "A blue square");
    h.step();
    assert_eq!(known(&h), [price(), None, price()], "the others don't depend on it");
    settle(&mut h);
    assert_eq!(known(&h), [price(), price(), price()]);
}

/// A result that may be reused, and the words that are wired in, count as well.
#[test]
fn what_feeds_a_card_is_part_of_its_price() {
    let mut h = three();
    let words = NodeId::from_bytes([90; 16]);
    let mut source = h
        .state()
        .session
        .kinds()
        .get("source.text")
        .unwrap()
        .instantiate_instance(words, Default::default(), &[("text".into(), Value::Text("A blue square".into()))].into())
        .unwrap();
    source.pos = nodecraft_graph::Position { x: 150.0, y: 700.0 };
    let edge = nodecraft_graph::Edge {
        id: EdgeId::from_bytes([1; 16]),
        from: nodecraft_graph::Endpoint { node: words, port: "out".into() },
        to: nodecraft_graph::Endpoint { node: M, port: "prompt".into() },
        order: 0,
    };
    let session = &mut h.state_mut().session;
    session.dispatch("node.add", &json!({"canvas": C, "node": source})).unwrap();
    session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    session.dispatch("node.cache_set", &json!({"canvas": C, "id": N, "enabled": true})).unwrap();
    settle(&mut h);
    let known = |h: &Harness<'static, NodeCraftApp>| [N, M, L].map(|id| h.state().prices.shown(id).words().is_some());
    assert_eq!(known(&h), [true; 3]);
    h.state_mut()
        .session
        .dispatch("node.param_set", &json!({"canvas": C, "id": words, "name": "text", "value": {"type": "text", "value": "A green one"}}))
        .unwrap();
    h.step();
    assert_eq!(known(&h), [false, false, true], "one looks at every result there is, one reads the words, one does neither");
}

/// A key, a server or an address changed: the price is asked again, with no edit of the project.
#[test]
fn another_routing_has_the_prices_asked_again() {
    let mut h = three();
    settle(&mut h);
    h.state_mut().session.set_provider_routing(ProviderRouting::default()).unwrap();
    h.step();
    assert!([N, M, L].iter().all(|id| h.state().prices.shown(*id).words().is_some()), "none of them blinks");
    settle(&mut h);
    assert_eq!(quoted(&h).len(), 6);
    assert!([N, M, L].iter().all(|id| h.state().prices.shown(*id).words().as_deref() == Some("0.04 USD est.")), "and none needs its provider set up");
}

#[test]
fn nothing_is_quoted_under_the_question_and_its_answer_may_change_the_price() {
    let (h, _) = scene("mock-square");
    let mut h = window(h.into_state());
    settle(&mut h);
    let before = quoted(&h).len();
    press(&mut h, Role::Button, "Generate");
    settle(&mut h);
    assert_eq!(quoted(&h).len(), before);
    press(&mut h, Role::Button, "Cancel");
    settle(&mut h);
    assert_eq!(quoted(&h).len(), before + 1, "asked once more: a provider may have said its price");
    assert_eq!(on_the_key(&h).as_deref(), Some("0.04 USD est."));
}

/// Cards to generate with, as they are made and once they have results, with their prices known.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_cards_with_prices() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    let bound = MOCK_IMAGE.replace(r#"price = "0.01 USD" }"#, "price = \"0.01 USD\" }\nup_to = true");
    let (h, _) = scene_in_catalog("mock-square", false, &bound);
    let mut app = h.into_state();
    let ids: [NodeId; 6] = std::array::from_fn(|i| NodeId::from_bytes([i as u8 + 1; 16]));
    let text = |words: &str| Value::Text(words.into());
    let picture = Value::Media(nodecraft_types::AssetRef {
        hash: app.session.import_asset(&super::super::card_surface_tests::picture()).unwrap(),
        mime: "image/png".parse().unwrap(),
        meta: nodecraft_types::MediaMeta { width: Some(480), height: Some(270), ..Default::default() },
    });
    let answer = text("Low sun over a long ridge. The wind has just dropped, and the haze sits in the hollows between the dunes.");
    let cards = [
        (0, "source.text", "Mood", (0.0, 440.0), vec![("text", text("Dunes at dusk, low sun behind the ridge."))], None),
        (
            1,
            "generation.image",
            "Dune at dusk",
            (360.0, 0.0),
            vec![("model", text("mock-square")), ("prompt", text("Same ridge, later. Keep the haze."))],
            Some(&picture),
        ),
        (2, "generation.image", "From the mood", (720.0, 0.0), vec![("model", text("mock-square"))], None),
        (3, "generation.image", "Restyle", (360.0, 440.0), vec![("model", text("mock-edit")), ("prompt", text("As an old postcard"))], None),
        (4, "generation.text", "Scene", (720.0, 440.0), vec![("model", text("mock-writer")), ("prompt", text("Describe the scene."))], Some(&answer)),
        (5, "generation.image", "No model yet", (1080.0, 0.0), vec![], None),
    ];
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(nodecraft_provider_testkit::mock::MockProvider::standard())).unwrap();
    routing.select(N, "mock", binding.target()).unwrap();
    for (i, kind, title, (x, y), params, result) in cards {
        let values = params.into_iter().map(|(name, value)| (name.into(), value)).collect();
        let mut card = app.session.kinds().get(kind).unwrap().instantiate_instance(ids[i], Default::default(), &values).unwrap();
        card.title = title.into();
        card.pos = nodecraft_graph::Position { x, y };
        app.session.dispatch("node.add", &json!({"canvas": C, "node": card})).unwrap();
        if let Some(result) = result {
            let generation = nodecraft_graph::Generation::new(nodecraft_types::GenerationId::from_bytes([i as u8 + 1; 16]), vec![result.clone()]);
            app.session.dispatch("run.record", &json!({"canvas": C, "results": [{"node": ids[i], "generation": generation}]})).unwrap();
        }
        if kind != "source.text" {
            routing.select(ids[i], "mock", binding.target()).unwrap();
        }
    }
    app.session.set_provider_routing(routing).unwrap();
    let edge = json!({"id": EdgeId::from_bytes([1; 16]), "from": {"node": ids[0], "port": "out"}, "to": {"node": ids[2], "port": "prompt"}, "order": 0});
    app.session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    app.session.dispatch("node.variations_set", &json!({"canvas": C, "id": ids[2], "count": 2})).unwrap();
    app.session.dispatch("node.cache_set", &json!({"canvas": C, "id": ids[2], "enabled": true})).unwrap();
    app.session.dispatch("node.move", &json!({"canvas": C, "id": N, "pos": {"x": 0.0, "y": 0.0}})).unwrap();
    app.selection.only(ids[3]);
    app.view = CanvasView { zoom: 1.0, pan: Vec2::new(40.0, 130.0) };
    let mut h = appearance::look_tests::shell(app, Vec2::new(1440.0, 1000.0), ThemeKind::Dark);
    let ctx = h.ctx.clone();
    h.state_mut().dispatch_navigation(&ctx, "canvas.minimap_toggle", &json!({})).unwrap();
    for _ in 0..80 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let folder = std::path::Path::new(&folder);
    appearance::look_tests::save_both(&mut h, folder, "priced");
    let settings = h.get_all_by_label(card::composer::RUN_SETTINGS).nth(1).unwrap().rect().center();
    click_at(&mut h, settings);
    appearance::look_tests::save_both(&mut h, folder, "priced-run-settings");
}

fn click_at(h: &mut Harness<'static, NodeCraftApp>, pos: Pos2) {
    h.hover_at(pos);
    h.step();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    h.run_steps(8);
}
