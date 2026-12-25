//! Pictures of the sidebar beside Spending, for a person to look at (#1264):
//! `NODECRAFT_SHOTS=/abs/folder NODECRAFT_SAMPLE_PICTURE=/abs/file.png … --run-ignored only -E 'test(pictures_of_what_the_agent_costs)'`.
use super::*;
use egui_kittest::Harness;
use nodecraft_ui_egui::theme::ThemeKind;

/// The window as it is with a folder for its files and a key for `provider`.
fn window(ctx: &egui::Context, dir: &std::path::Path, store: nodecraft_engine::settings::SettingsStore, provider: &str) -> NodeCraftApp {
    let storage = nodecraft_ui_egui::app::storage::StorageSetup { recovery: dir.join("recovery/session.journal"), locks: None, open: None };
    let mut app = NodeCraftApp::with_settings_and_storage(ctx, store, Some(storage)).unwrap();
    app.key_accounts.remember(&nodecraft_engine::secrets::Account::new(provider).unwrap());
    app
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_what_the_agent_costs() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS").map(std::path::PathBuf::from) else { return };
    let priced = AgentSettings { open: true, ..AgentSettings::default() };
    let unknown = AgentSettings { endpoint: AgentEndpoint::Openrouter, model: "someone/new-model".into(), ..priced.clone() };
    for (name, settings) in [("agent-chat-counted", priced), ("agent-chat-uncounted", unknown)] {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, _) = nodecraft_engine::settings::open(nodecraft_engine::settings::Location::Dir(dir.path().to_path_buf()));
        store.update(|all| all.agent = settings.clone());
        let ctx = egui::Context::default();
        let mut app = window(&ctx, dir.path(), store, "anthropic");
        let picture = std::env::var_os("NODECRAFT_SAMPLE_PICTURE").map(|file| std::fs::read(file).unwrap());
        if let Some(bytes) = &picture {
            let files = [nodecraft_engine::import::Incoming { name: "Dune reference.png", bytes }];
            let at = serde_json::from_value(json!({"x": 0.0, "y": 180.0})).unwrap();
            nodecraft_engine::import::import_files(&mut app.session, app.canvas, at, 300.0, &files, &[NodeId::from_bytes([5; 16])]).unwrap();
        }
        let (mut panel, script) = panel(settings);
        for (question, answer, tokens) in [
            ("What is on my canvas?", "One card: the picture of a dune at dusk, with a low sun behind the ridge.", (21_400, 180)),
            ("Write a prompt for the same dune by night.", "Same ridge an hour after sunset, deep blue sky, first stars, no haze.", (22_900, 640)),
        ] {
            panel.input = question.into();
            panel.apply(vec![Intent::Ask], &mut app, &ctx);
            let mut reply = say(answer).unwrap();
            (reply.usage.input_tokens, reply.usage.output_tokens) = (Some(tokens.0), Some(tokens.1));
            script.release.send(Ok(reply)).unwrap();
            pump_until(&mut panel, &mut app, &ctx, |p| said(p, answer));
        }
        let mut shell = shell(panel);
        shell.app = app;
        let mut h = Harness::builder().with_size(egui::vec2(1500.0, 900.0)).with_pixels_per_point(2.0).wgpu().build_ui_state(frame, shell);
        h.run_steps(8);
        h.state_mut().app.session.dispatch("view.spending", &json!({})).unwrap();
        for (kind, theme) in [(ThemeKind::Dark, "dark"), (ThemeKind::Light, "light")] {
            h.state_mut().app.theme = kind;
            for _ in 0..40 {
                h.run_steps(1);
                std::thread::sleep(Duration::from_millis(5));
            }
            h.render().unwrap().save(folder.join(format!("{name}-{theme}.png"))).unwrap();
        }
    }
}

/// What the agent asks of a person: a run alone (`agent-run`), and the same after a request of the card's
/// last run may have been charged (`agent-paying-again`).
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_what_the_agent_asks_before_paying_again() {
    use nodecraft_engine::spending::LastRuns;
    use nodecraft_exec::cost::{Charge, UsageEntry, UsageLog};
    use nodecraft_types::{Money, Value as Typed};
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS").map(std::path::PathBuf::from) else { return };
    for (name, lost) in [("agent-run", false), ("agent-paying-again", true)] {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = nodecraft_engine::settings::open(nodecraft_engine::settings::Location::Dir(dir.path().to_path_buf()));
        let ctx = egui::Context::default();
        let mut app = window(&ctx, dir.path(), store, "fal");
        let (canvas, card) = (app.canvas, NodeId::from_bytes([0x31; 16]));
        app.session.dispatch("node.create", &json!({"canvas": canvas, "id": card, "kind": "generation.image", "pos": {"x": 0.0, "y": 180.0}})).unwrap();
        let mut model = json!({"canvas": canvas, "nodes": [card], "model": "fal.ideogram-v3"});
        let preview = app.session.dispatch("node.model_preview", &model).unwrap();
        (model["expected_revision"], model["preview_binding"]) = (preview["revision"].clone(), preview["binding"].clone());
        app.session.dispatch("node.set_model", &model).unwrap();
        let prompt = Typed::Text("A dune at dusk, a low sun behind the ridge".into());
        app.session.dispatch("node.param_set", &json!({"canvas": canvas, "id": card, "name": "prompt", "value": prompt})).unwrap();
        let mut routing = nodecraft_engine::provider_routing::ProviderRouting::new();
        let provider = nodecraft_providers::mock::MockProvider::new("fal", []);
        let binding = routing.bind_default(Arc::new(provider)).unwrap();
        routing.select(card, "fal", binding.target()).unwrap();
        app.session.set_provider_routing(routing).unwrap();
        let (mut panel, script) = panel(AgentSettings { open: true, ..AgentSettings::default() });
        panel.input = "Make the dune picture.".into();
        panel.apply(vec![Intent::Ask], &mut app, &ctx);
        if lost {
            let mut log = UsageLog::default();
            log.record(UsageEntry {
                at_ms: 1,
                session: "earlier".into(),
                node: card,
                provider: "fal".into(),
                instance: None,
                project: Some(app.session.document().id()),
                model: "fal.ideogram-v3".into(),
                cost: Money::new(Currency::USD, 60_000),
                idempotency_key: "earlier:1".into(),
                status: Charge::Unresolved,
                basis: None,
                quoted: None,
            })
            .unwrap();
            LastRuns::of(&log, true).show(&mut app.session);
        }
        let mut start = json!({"canvas": canvas, "mode": "selected", "nodes": [card]});
        let quote = app.session.dispatch("run.quote", &start).unwrap();
        assert_eq!(quote["may_pay_again"] != json!([]), lost, "{quote}");
        start["accept"] = json!({"token": quote["token"], "amounts": {"USD": quote["totals"]["USD"]["micros"]}});
        let run = Part::ToolUse { id: "run".into(), name: "command_run".into(), input: json!({"id": "run.start", "params": start}) };
        // Handed over here: the window would first charge the answer, and read its own empty log again.
        let answer = reply(vec![Part::Text("I'll run the card. It costs $0.06.".into()), run]);
        let ticket = panel.out[0].0;
        let mut tools = LiveTools { commands: crate::control::LiveCommands { app: &mut app, ctx: &ctx, roots: None }, new_id: &mut *panel.new_id };
        assert_eq!(panel.agent.on_reply(ticket, answer, &mut tools), Next::Approval);
        drop(script);
        let mut shell = shell(panel);
        shell.app = app;
        let mut h = Harness::builder().with_size(egui::vec2(1500.0, 900.0)).with_pixels_per_point(2.0).wgpu().build_ui_state(frame, shell);
        for (kind, theme) in [(ThemeKind::Dark, "dark"), (ThemeKind::Light, "light")] {
            h.state_mut().app.theme = kind;
            h.run_steps(40);
            h.render().unwrap().save(folder.join(format!("{name}-{theme}.png"))).unwrap();
        }
    }
}
