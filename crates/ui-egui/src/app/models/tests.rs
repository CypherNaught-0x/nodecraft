use super::*;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_types::ParamValues;
const C: CanvasId = CanvasId::from_bytes([157; 16]);
const A: NodeId = NodeId::from_bytes([1; 16]);
const SOURCE: &str = "openai-images.sunburst";
const DESTINATION: &str = "openai-images.flare";
fn app() -> NodeCraftApp {
    let mut project = Project::new(ProjectId::from_bytes([157; 16]), "Public model choice").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut session = Session::new(project).unwrap();
    let values: ParamValues = [("model".into(), Value::Text(SOURCE.into())), ("prompt".into(), Value::Text("Two circles".into()))].into();
    let node = session.kinds().get("generation.image").unwrap().instantiate_instance(A, Default::default(), &values).unwrap();
    session.dispatch("node.add", &json!({"canvas":C,"node":node})).unwrap();
    NodeCraftApp::from_session(session, C).unwrap()
}
fn harness() -> Harness<'static, NodeCraftApp> {
    Harness::builder().with_size(Vec2::new(1200.0, 900.0)).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app())
}
fn choose(h: &mut Harness<'static, NodeCraftApp>) {
    h.event(egui::Event::Text(DESTINATION.into()));
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert!(matches!(h.state().model_choice.as_ref().unwrap().step, Step::Review(_)));
}
#[test]
fn actual_card_pointer_preview_apply_is_one_atomic_undo_without_run_consent() {
    let mut h = harness();
    let before = h.state().session.document().clone();
    h.get_by_label("Change model…").click();
    h.run();
    assert!(h.state().model_choice.is_some());
    choose(&mut h);
    assert_eq!(h.state().session.document(), &before);
    crate::app::panel_check::check_question(&h, egui::Id::new("nodecraft.model_review"), "Review model change");
    crate::app::panel_check::check_answers(&h, "Apply model change", &["Cancel model change"], "Back to models");
    h.get_by_label("Apply model change").click();
    h.run();
    assert!(h.state().model_choice.is_none());
    let after = h.state().session.document().clone();
    let node = after.canvases().get(&C).unwrap().nodes().get(&A).unwrap();
    assert_eq!(node.params.get("model"), Some(&Value::Text(DESTINATION.into())));
    assert_eq!(node.params.get("prompt"), Some(&Value::Text("Two circles".into())));
    assert!(node.history.is_empty());
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run();
    assert_eq!(h.state().session.document(), &before);
    h.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z);
    h.run();
    assert_eq!(h.state().session.document(), &after);
}
#[test]
fn cancel_closing_frame_owns_undo_delete_and_navigation() {
    let mut h = harness();
    h.get_by_label("Change model…").click();
    h.run();
    let before = h.state().session.document().clone();
    let view = h.state().view;
    let ctx = h.ctx.clone();
    assert!(h.state_mut().navigation_enabled(&ctx, "canvas.fit_all", &json!({})).is_err());
    h.input_mut().events.extend([
        egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE },
        egui::Event::Key { key: egui::Key::Delete, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE },
        egui::Event::Key { key: egui::Key::Z, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND },
    ]);
    h.run();
    assert!(h.state().model_choice.is_none());
    assert_eq!(h.state().session.document(), &before);
    assert_eq!(h.state().view, view);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run();
    assert!(!h.state().session.document().canvases().get(&C).unwrap().nodes().contains_key(&A), "normal Undo works after the closing frame");
}
#[test]
fn external_document_or_same_revision_catalog_replacement_keeps_preview_stale() {
    for catalog in [false, true] {
        let mut h = harness();
        h.get_by_label("Change model…").click();
        h.run();
        choose(&mut h);
        if catalog {
            let next = GenerationCatalog::builtin().unwrap();
            h.state_mut().session.swap_resource(Some(next.run_catalog()));
            h.state_mut().session.swap_resource(Some(next));
        } else {
            h.state_mut().session.dispatch("node.title", &json!({"canvas":C,"id":A,"title":"External change"})).unwrap();
        }
        let before = h.state().session.document().clone();
        h.run();
        assert!(h.state().model_choice.as_ref().unwrap().stale);
        assert!(h.query_by_label("Apply model change").is_none());
        crate::app::panel_check::check_question(&h, egui::Id::new("nodecraft.model_stale"), "Model preview changed");
        h.get_by_label("Cancel model change").click();
        h.run();
        assert_eq!(h.state().session.document(), &before);
    }
}
#[test]
fn opening_picker_preserves_real_unsaved_prompt_and_apply_stays_disabled() {
    let mut h = harness();
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Prompt").click();
    h.run();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run();
    h.event(egui::Event::Text("Recover this private draft".into()));
    h.run();
    assert!(h.state().editors.get(&A).unwrap().has_uncommitted());
    let before = h.state().session.document().clone();
    h.get_by_label("Change model…").click();
    h.run();
    assert_eq!(h.state().session.document(), &before, "opening does not submit a lost-focus draft");
    choose(&mut h);
    let apply = h.get_by_label("Apply model change");
    assert!(apply.accesskit_node().is_disabled());
    h.get_by_label("Cancel model change").click();
    h.run();
    assert!(h.state().editors.get(&A).unwrap().has_uncommitted());
    assert_eq!(h.state().session.document(), &before);
}

#[test]
fn actual_role_filter_keeps_incompatible_models_visible_but_disabled() {
    use nodecraft_graph::Edge;
    let mut h = harness();
    let image = NodeId::from_bytes([12; 16]);
    h.state_mut().session.dispatch("node.create", &json!({"canvas":C,"id":image,"kind":"source.image","pos":{"x":0,"y":0}})).unwrap();
    h.state_mut().session.dispatch("edge.connect",&json!({"canvas":C,"edge":Edge{id:EdgeId::from_bytes([12;16]),from:Endpoint{node:image,port:"out".into()},to:Endpoint{node:A,port:"image".into()},order:0}})).unwrap();
    let revision = h.state().session.revision();
    h.state_mut().open_model_picker(C, vec![A], revision).unwrap();
    h.run();
    h.event(egui::Event::Text("fal.flux-schnell".into()));
    h.run();
    let label = nodecraft_catalog::Catalog::builtin().unwrap().get("fal.flux-schnell").unwrap().label.clone();
    assert!(h.query_by_label(&label).is_none(), "selectable-only is on by default and hides the incompatible model");
    h.get_by_role_and_label(egui::accesskit::Role::Window, "Choose a model").get_by_label("All").click();
    h.run();
    assert!(h.get_by_label(&label).accesskit_node().is_disabled());
    h.key_press(egui::Key::Enter);
    h.run();
    assert!(matches!(h.state().model_choice.as_ref().unwrap().step, Step::Picking(_)));
    assert_eq!(h.state().session.revision(), revision);
}

#[test]
fn unavailable_saved_model_card_uses_explicit_recovery_picker_not_raw_parameter_edit() {
    let original = app();
    let mut project = original.session.document().clone();
    let mut node = project.canvases().get(&C).unwrap().nodes().get(&A).unwrap().clone();
    let saved = Value::Text("LegacyModel:v2".into());
    nodecraft_types::ParamControl::Model.validate_value(&saved).unwrap();
    node.params.insert("model".into(), saved);
    Change::SetNode { canvas: C, node }.apply(&mut project).unwrap();
    let before = project.clone();
    let app = NodeCraftApp::from_session(Session::new(project).unwrap(), C).unwrap();
    let mut h = Harness::builder().with_size(Vec2::new(1200.0, 900.0)).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.get_by_label("Choose supported model…").click();
    h.run();
    choose(&mut h);
    let Step::Review(preview) = &h.state().model_choice.as_ref().unwrap().step else { panic!() };
    assert!(preview.targets.iter().all(|target| target.dropped.iter().all(|drop| drop.reason == "source_unavailable")));
    h.get_by_label("Apply model change").click();
    h.run();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run();
    assert_eq!(h.state().session.document(), &before);
}

#[test]
fn router949_model_picker_matches_all_direct_candidate_states_and_headless_checks() {
    const MODELS: [&str; 3] = ["fal.grok-image2-edit", "fal.qwen-image3-edit", "fal.grok-image2"];
    for theme in [ThemeKind::Dark, ThemeKind::Light] {
        let mut expected = None;
        for routed in [false, true] {
            let builtin = nodecraft_catalog::Catalog::builtin().unwrap();
            let catalog = nodecraft_catalog::Catalog::from_models(MODELS.iter().map(|id| builtin.get(id).unwrap().clone())).unwrap();
            let snapshot = GenerationCatalog::new(nodecraft_engine::run_cmds::RunCatalog::new(catalog).unwrap()).unwrap();
            let kinds = snapshot.registry().unwrap();
            let mut project = Project::new(ProjectId::from_bytes([149; 16]), "Public Router model choices").unwrap();
            Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
            let params = [("model".into(), Value::Text(MODELS[0].into())), ("prompt".into(), Value::Text("Public sample".into()))].into();
            let node = kinds.get("generation.image").unwrap().instantiate_instance(A, Default::default(), &params).unwrap();
            Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
            let mut resources = nodecraft_engine::commands::Resources::default();
            resources.insert(snapshot.clone());
            resources.insert(snapshot.run_catalog());
            let mut session =
                Session::with_registries(project, nodecraft_engine::commands::Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources);
            let hub = NodeId::from_bytes([40; 16]);
            if routed {
                let node = session
                    .kinds()
                    .get(nodecraft_nodes::router::ID)
                    .unwrap()
                    .instantiate_instance(hub, nodecraft_nodes::router::config(nodecraft_types::Modality::Image), &Default::default())
                    .unwrap();
                session.dispatch("node.add", &json!({"canvas":C,"node":node})).unwrap();
                session.dispatch("edge.connect",&json!({"canvas":C,"edge":{"id":EdgeId::from_bytes([40;16]),"from":{"node":hub,"port":"out"},"to":{"node":A,"port":"images"},"order":0}})).unwrap();
            }
            for n in 10..14 {
                let id = NodeId::from_bytes([n; 16]);
                session.dispatch("node.create", &json!({"canvas":C,"id":id,"kind":"source.image","pos":{"x":0,"y":0}})).unwrap();
                session.dispatch("edge.connect",&json!({"canvas":C,"edge":{"id":EdgeId::from_bytes([n;16]),"from":{"node":id,"port":"out"},"to":{"node":if routed {hub}else{A},"port":if routed {"in"}else{"images"}},"order":n}})).unwrap();
            }
            let before = session.document().clone();
            let refused = session.dispatch("node.model_preview", &json!({"canvas":C,"nodes":[A],"model":MODELS[1]}));
            assert!(refused.is_err(), "four images cannot fit Qwen's three-image maximum through either path");
            assert_eq!(session.document(), &before);
            let mut app = NodeCraftApp::from_session(session, C).unwrap();
            app.theme = theme;
            let revision = app.session.revision();
            app.open_model_picker(C, vec![A], revision).unwrap();
            let mut h = Harness::builder().with_size(Vec2::new(1200.0, 900.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
            theme::apply(&h.ctx, theme);
            h.run();
            h.get_by_role_and_label(egui::accesskit::Role::Window, "Choose a model").get_by_label("All").click();
            h.run();
            let states: Vec<_> = MODELS
                .iter()
                .map(|id| {
                    let label = &builtin.get(id).unwrap().label;
                    ((*id).to_owned(), h.get_by_label(label).accesskit_node().is_disabled())
                })
                .collect();
            assert_eq!(states.iter().map(|s| s.1).collect::<Vec<_>>(), vec![false, true, true]);
            if let Some(expected) = &expected {
                assert_eq!(&states, expected);
            } else {
                expected = Some(states);
            }
        }
    }
}

/// A picker-stage failure shows at the top of the picker panel (#1116; its own window before),
/// which keeps its layout in the floating panel area (#959).
#[test]
fn a_picker_failure_shows_in_the_picker_panel_that_keeps_its_layout() {
    let mut h = harness();
    h.get_by_label("Change model…").click();
    h.run();
    h.state_mut().model_choice.as_mut().unwrap().error = Some("The model catalog could not be read. Nothing was changed.".into());
    h.run();
    h.get_by_role_and_label(egui::accesskit::Role::Window, "Choose a model").get_by_label("The model catalog could not be read. Nothing was changed.");
    crate::app::panel_check::check_open_panels(&h, "Choose a model, with a failure");
}

/// At the size the app opens in, the list used to go on under the map, which lies over the panels.
#[test]
fn the_picker_opens_above_the_map() {
    for size in [Vec2::new(1000.0, 700.0), Vec2::new(1440.0, 900.0)] {
        let mut h = Harness::builder().with_size(size).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app());
        h.state_mut().navigation.visible = true;
        h.run();
        open_small(&mut h);
        let map = crate::navigation::layout(h.state().viewport, true, h.state().theme.tokens()).overlay;
        let window = h.get_by_role_and_label(egui::accesskit::Role::Window, "Choose a model").rect();
        assert!(window.bottom() < map.top(), "{size:?}: {window:?} reaches the map {map:?}");
    }
}

/// A real Generate 3D card: the list takes the window's height, shows only what the card can use,
/// and says how much it left out.
#[test]
fn a_3d_cards_picker_fills_its_window_with_the_models_it_can_use() {
    let mut h = harness();
    let mesh = NodeId::from_bytes([3; 16]);
    h.state_mut().session.dispatch("node.create", &json!({"canvas":C,"id":mesh,"kind":"generation.mesh","pos":{"x":0,"y":0}})).unwrap();
    h.run();
    let revision = h.state().session.revision();
    h.state_mut().open_model_picker(C, vec![mesh], revision).unwrap();
    h.run();
    crate::app::panel_check::check_open_panels(&h, "Choose a model for a 3D card");
    let tokens = h.state().theme.tokens();
    let window = h.get_by_role_and_label(egui::accesskit::Role::Window, "Choose a model");
    let opens = tokens.model_picker_height.min(h.state().floating_bounds().opens);
    assert!(window.rect().height() >= opens - 1.0, "{:?}", window.rect());
    window.get_by_label_contains("models don't fit this card.");
    let catalog = nodecraft_catalog::Catalog::builtin().unwrap();
    let shown: Vec<_> = catalog.card_models().filter(|model| window.query_by_label(&model.label).is_some()).collect();
    assert!(!shown.is_empty());
    for model in shown {
        assert!(model.modes.iter().any(|mode| mode.output == nodecraft_types::Modality::Mesh), "{} makes no 3D", model.id);
        assert!(!window.get_by_label(&model.label).accesskit_node().is_disabled());
    }
}

/// The highlighted model's row is drawn, inside the picker and below its toggle.
#[track_caller]
fn assert_highlight_in_view(h: &Harness<'static, NodeCraftApp>, what: &str) {
    let Step::Picking(picker) = &h.state().model_choice.as_ref().unwrap().step else { panic!("{what}: not picking") };
    let Some(Outcome::Chosen(id)) = picker.carried().highlighted else { panic!("{what}: no model is highlighted") };
    let catalog = nodecraft_catalog::Catalog::builtin().unwrap();
    let label = &catalog.get(&id).unwrap().label;
    let window = h.get_by_role_and_label(egui::accesskit::Role::Window, "Choose a model");
    let list = window.rect().with_min_y(window.get_by_label("All").rect().bottom());
    let row = window.query_by_label(label).unwrap_or_else(|| panic!("{what}: {label} isn't drawn")).rect();
    assert!(list.contains_rect(row), "{what}: {label} at {row:?} isn't in {list:?}");
}

/// egui keeps the list's scroll position while the picker is closed; a new picker highlights its
/// first model, which must be in view because Enter takes it.
#[test]
fn reopening_a_scrolled_picker_shows_the_row_enter_would_take() {
    let mut h = harness();
    h.get_by_label("Change model…").click();
    h.run();
    assert_highlight_in_view(&h, "opened");
    let Step::Picking(picker) = &h.state().model_choice.as_ref().unwrap().step else { panic!() };
    let first = picker.carried().highlighted;
    for _ in 0..40 {
        h.key_press(egui::Key::ArrowDown);
        h.run();
    }
    assert_highlight_in_view(&h, "after 40 arrow downs");
    h.key_press(egui::Key::Escape);
    h.run();
    h.get_by_label("Change model…").click();
    h.run();
    let Step::Picking(picker) = &h.state().model_choice.as_ref().unwrap().step else { panic!() };
    assert_eq!(picker.carried().highlighted, first);
    assert_highlight_in_view(&h, "reopened");
}

/// Smaller than the desktop app's smallest window, as an enlarged interface makes it (640 × 400 at
/// 150 % and 200 %): the picker stays in the panel area with its search, toggle and list, and
/// settles. With no room for the list at all it still settles.
#[test]
fn the_picker_fits_and_settles_in_a_strongly_scaled_window() {
    for (size, has_list) in [((500.0, 320.0), true), ((427.0, 267.0), true), ((320.0, 200.0), true), ((320.0, 110.0), false)] {
        let mut h = Harness::builder().with_size(Vec2::from(size)).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app());
        h.run();
        open_small(&mut h);
        let what = format!("Choose a model at {size:?}");
        if has_list {
            crate::app::panel_check::check_open_panels(&h, &what);
            assert_highlight_in_view(&h, &what);
        }
        // `run` fails if the picker keeps repainting.
        h.key_press(egui::Key::ArrowDown);
        h.run();
        if has_list {
            assert_highlight_in_view(&h, &what);
            let window = h.get_by_role_and_label(egui::accesskit::Role::Window, "Choose a model");
            let search = window.get_by_role(egui::accesskit::Role::TextInput).rect();
            assert!(window.rect().contains_rect(search), "{what}: the search at {search:?}");
            let toggle = window.get_by_label("All").rect();
            assert!(window.rect().contains_rect(toggle) && search.right() <= toggle.left(), "{what}: {search:?} then {toggle:?}");
            assert!(window.rect().bottom() - toggle.bottom() > theme::DARK.card_padding + theme::DARK.body_size, "{what}: a line of the list shows");
            assert!(h.state().floating_bounds().area.expand(1.0).contains_rect(window.rect()), "{what}: {:?}", window.rect());
        }
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.state().model_choice.is_none());
    }
}

/// The desktop app's smallest window (#1115), where every dialog must stay on the screen.
fn small() -> Harness<'static, NodeCraftApp> {
    let mut h = Harness::builder().with_size(Vec2::new(640.0, 400.0)).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app());
    h.run();
    h
}
/// Opens the picker on the selected card, as its Change model… does.
fn open_small(h: &mut Harness<'static, NodeCraftApp>) {
    h.state_mut().selection.only(A);
    let revision = h.state().session.revision();
    h.state_mut().open_model_picker(C, vec![A], revision).unwrap();
    h.run();
}
fn selected(h: &Harness<'static, NodeCraftApp>) -> bool {
    h.state().selection.nodes().contains(&A)
}

/// #1116: Choose a model is a tool, a floating panel kept in the panel area at 640 × 400; Escape
/// closes it and doesn't also clear the canvas selection.
#[test]
fn dialogs1116_the_picker_is_a_panel_on_screen_and_escape_closes_only_it() {
    let mut h = small();
    open_small(&mut h);
    h.run_steps(4);
    crate::app::panel_check::check_open_panels(&h, "Choose a model at 640 × 400");
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.state().model_choice.is_none());
    assert!(selected(&h), "Escape closed the picker without reaching the canvas");
}

/// #1116: Review model change is a question at 640 × 400: Escape cancels (nothing changes, the
/// canvas keeps its selection) and Enter applies.
#[test]
fn dialogs1116_review_is_a_question_enter_applies_escape_cancels() {
    let mut h = small();
    let before = h.state().session.document().clone();
    open_small(&mut h);
    choose(&mut h);
    h.run_steps(4);
    crate::app::panel_check::check_question(&h, egui::Id::new("nodecraft.model_review"), "Review model change at 640 × 400");
    let apply = h.get_by_label("Apply model change").rect();
    assert!(h.ctx.content_rect().contains_rect(apply), "Apply {apply:?} is on the screen");
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Review model change");
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.state().model_choice.is_none());
    assert_eq!(h.state().session.document(), &before);
    assert!(selected(&h), "Escape cancelled without reaching the canvas");

    open_small(&mut h);
    choose(&mut h);
    h.key_press(egui::Key::Enter);
    h.run();
    assert!(h.state().model_choice.is_none());
    let node = h.state().session.document().canvases().get(&C).unwrap().nodes().get(&A).unwrap().clone();
    assert_eq!(node.params.get("model"), Some(&Value::Text(DESTINATION.into())));
}

/// #1116: Model preview changed is a question at 640 × 400: Enter refreshes the models, Escape
/// cancels the change.
#[test]
fn dialogs1116_preview_changed_is_a_question_enter_refreshes_escape_cancels() {
    for escape in [true, false] {
        let mut h = small();
        open_small(&mut h);
        choose(&mut h);
        h.state_mut().session.dispatch("node.title", &json!({"canvas":C,"id":A,"title":"External change"})).unwrap();
        h.run();
        assert!(h.state().model_choice.as_ref().unwrap().stale);
        crate::app::panel_check::check_question(&h, egui::Id::new("nodecraft.model_stale"), "Model preview changed at 640 × 400");
        let before = h.state().session.document().clone();
        h.key_press(if escape { egui::Key::Escape } else { egui::Key::Enter });
        h.run();
        assert_eq!(h.state().session.document(), &before);
        if escape {
            assert!(h.state().model_choice.is_none());
            assert!(selected(&h), "Escape cancelled without reaching the canvas");
        } else {
            let choice = h.state().model_choice.as_ref().unwrap();
            assert!(!choice.stale && matches!(choice.step, Step::Picking(_)), "Enter refreshed the models");
        }
    }
}

/// #1116: Enter held to choose a model in the picker doesn't also apply it; key repeats never
/// answer the review. After a release, a fresh Enter applies.
#[test]
fn dialogs1116_a_held_enter_from_the_picker_does_not_apply_the_review() {
    let key = |pressed: bool, repeat: bool| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat, modifiers: egui::Modifiers::NONE };
    let mut h = small();
    let before = h.state().session.document().clone();
    open_small(&mut h);
    h.event(egui::Event::Text(DESTINATION.into()));
    h.run();
    h.event(key(true, false));
    h.run();
    assert!(matches!(h.state().model_choice.as_ref().unwrap().step, Step::Review(_)));
    for _ in 0..3 {
        h.event(key(true, true));
        h.run();
    }
    assert!(matches!(h.state().model_choice.as_ref().unwrap().step, Step::Review(_)), "a held Enter answers nothing");
    assert_eq!(h.state().session.document(), &before);
    h.event(key(false, false));
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert!(h.state().model_choice.is_none());
    assert_ne!(h.state().session.document(), &before, "a fresh Enter applies");
}

/// #1116: with the review's Cancel focused, Enter presses Cancel rather than applying.
#[test]
fn dialogs1116_enter_on_a_focused_cancel_cancels() {
    let mut h = small();
    let before = h.state().session.document().clone();
    open_small(&mut h);
    choose(&mut h);
    h.run();
    h.get_by_label("Cancel model change").focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert!(h.state().model_choice.is_none());
    assert_eq!(h.state().session.document(), &before, "Enter on Cancel cancels");
}

/// A canvas with one image generation card whose `model` is `model`, or none at all.
fn card_with(model: Option<&str>) -> Harness<'static, NodeCraftApp> {
    let catalog = GenerationCatalog::builtin().unwrap();
    let kinds = catalog.registry().unwrap();
    let mut node = kinds.get("generation.image").unwrap().instantiate_instance(A, Default::default(), &Default::default()).unwrap();
    assert!(!node.params.contains_key("model"), "a new card has no model");
    if let Some(id) = model {
        node.params.insert("model".into(), Value::Text(id.into()));
    }
    let mut project = Project::new(ProjectId::from_bytes([158; 16]), "Public model choice").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    let mut session = Session::with_registries(project, nodecraft_engine::commands::Registry::builtins().unwrap(), kinds).unwrap();
    session.swap_resource(Some(catalog.run_catalog()));
    session.swap_resource(Some(catalog));
    session.swap_resource(Some(nodecraft_engine::run_cmds::BudgetState {
        budgets: nodecraft_exec::cost::Budgets::default(),
        spent: nodecraft_exec::cost::Spent::default(),
    }));
    let app = NodeCraftApp::from_session(session, C).unwrap();
    Harness::builder().with_size(Vec2::new(1200.0, 900.0)).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app)
}

/// What the card's quote says stops it from running.
fn quote_blocked(h: &mut Harness<'static, NodeCraftApp>) -> String {
    let quote = h.state_mut().session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [A]})).unwrap();
    assert_eq!(quote["allowed"], false);
    quote["blocked"].to_string()
}

#[test]
fn a_new_card_says_no_model_is_chosen_and_offers_to_choose_one() {
    let mut h = card_with(None);
    h.run();
    assert_eq!(h.get_by_label("Choose model…").accesskit_node().value().as_deref(), Some("No model chosen"));
    assert!(h.query_by_label_contains("navailable").is_none(), "nothing is unavailable: nobody chose a model yet");
    let said = quote_blocked(&mut h);
    assert!(said.contains("no image model is chosen"), "{said}");
    assert!(!said.contains("unavailable"), "{said}");
    h.get_by_label("Choose model…").click();
    h.run();
    assert!(h.state().model_choice.is_some(), "the button opens the picker");
    choose(&mut h);
    h.get_by_label("Apply model change").click();
    h.run();
    assert!(h.query_by_label("Choose model…").is_none());
    assert!(h.query_by_label("Change model…").is_some(), "with a model chosen the button changes it");
}

#[test]
fn a_card_whose_model_left_the_catalog_still_says_it_is_unavailable() {
    let mut h = card_with(Some("gone.model-of-last-year"));
    h.run();
    assert_eq!(h.get_by_label("Change model…").accesskit_node().value().as_deref(), Some("Unavailable: gone.model-of-last-year"));
    let said = quote_blocked(&mut h);
    assert!(said.contains("model") && said.contains("unavailable") && !said.contains("chosen"), "{said}");
}

/// Settings lost for one reason are said in one sentence, and none is left out.
#[test]
fn lost_settings_are_gathered_by_reason() {
    let lost = |param: &str, reason: &str| nodecraft_engine::model_swap::Dropped { param: param.into(), reason: reason.into() };
    let all = [lost("seed", "not_in_target"), lost("image_size", "invalid_in_target"), lost("safety_level", "not_in_target"), lost("x", "new")];
    let said = by_reason(&all);
    assert_eq!(said.len(), 3);
    assert_eq!(said[0], ("The new model doesn't have this.", "seed, safety level".to_owned()));
    assert_eq!(said[1].1, "image size");
    assert_eq!(said[2].1, "x");
}

/// Over the model list the wheel scrolls the list, never the canvas behind it.
#[test]
fn the_model_picker_keeps_the_scroll_from_the_canvas() {
    let mut h = harness();
    h.get_by_label("Change model…").click();
    h.run();
    assert!(h.state().model_choice.is_some());
    let picker = h.ctx.memory(|m| m.areas().visible_layer_ids()).into_iter().filter(|layer| layer.order == crate::floating::PANEL_ORDER);
    let rect = picker.filter_map(|layer| egui::AreaState::load(&h.ctx, layer.id)).map(|area| area.rect()).max_by(|a, b| a.area().total_cmp(&b.area())).unwrap();
    crate::app::panel_scroll_tests::stays(&mut h, rect.center(), "the model picker");
}
