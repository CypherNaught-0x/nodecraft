//! Pictures of the sidebar beside Spending, for a person to look at (#1264):
//! `NODECRAFT_SHOTS=/abs/folder NODECRAFT_SAMPLE_PICTURE=/abs/file.png … --run-ignored only -E 'test(pictures_of_what_the_agent_costs)'`.
use super::*;
use egui_kittest::Harness;
use nodecraft_ui_egui::theme::ThemeKind;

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
        let mut app = NodeCraftApp::with_settings(&ctx, store).unwrap();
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
