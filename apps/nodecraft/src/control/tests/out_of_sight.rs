//! A window that isn't drawn (minimised or covered) gets only its frame logic. What a file command
//! started ends there, before the requests that wait are answered.
use super::*;
use crate::shell::Shell;
use egui_kittest::Harness;
use nodecraft_engine::save_runner::{SaveJob, SaveRunner};
use nodecraft_ui_egui::app::storage::StorageSetup;

#[derive(Default)]
struct Gate(std::sync::Mutex<Vec<SaveJob>>);
impl SaveRunner for Gate {
    fn spawn(&self, job: SaveJob) -> Result<(), SaveJob> {
        self.0.lock().unwrap().push(job);
        Ok(())
    }
}

#[test]
fn a_request_after_an_open_has_finished_meets_the_opened_project_though_nothing_is_drawn() {
    let base = tempfile::tempdir().unwrap();
    let file = base.path().join("opened.ncraft");
    let gate = Arc::new(Gate::default());
    let (queued, waiting) = std::sync::mpsc::channel();
    let (mut client, calls) = control::local(Arc::new(move || {
        let _ = queued.send(());
    }));
    let mut calls = Some(calls);
    let mut h = Harness::builder().with_size(egui::vec2(1000.0, 700.0)).build_eframe(|cc| {
        let (store, _) = nodecraft_engine::settings::open(nodecraft_engine::settings::Location::Dir(base.path().join("settings")));
        let setup = StorageSetup { recovery: base.path().join("settings/recovery/session.journal"), locks: None, open: None };
        let mut app = NodeCraftApp::with_settings_and_storage(&cc.egui_ctx, store, Some(setup)).unwrap();
        app.session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap()})).unwrap();
        app.session.set_save_runner(gate.clone());
        let listener = control::Listener { addr: std::net::SocketAddr::from(([127, 0, 0, 1], 0)), calls: calls.take().unwrap() };
        let channel = Channel { listener, pump: CallPump::new(FileRoots::default()), token_file: None };
        let agent = crate::agent_panel::AgentPanel::new(Err("no agent in this test".into()), Default::default());
        Shell { app, agent, channel: Some(channel), storage_window: None, storage_window_pending: None, mcp: None, sweep: None }
    });
    h.step();
    let opening = json!({"location": file.to_str().unwrap(), "background": true});
    assert_eq!(h.state_mut().app.session.dispatch("file.open", &opening).unwrap()["opening"], true);
    std::mem::take(&mut *gate.0.lock().unwrap()).into_iter().for_each(SaveJob::run);
    let reply = std::thread::spawn(move || client.call("command.run", json!({"id": "file.status", "params": {}}).as_object().unwrap().clone()));
    waiting.recv().unwrap();
    let ctx = h.ctx.clone();
    let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| eframe::App::logic(h.state_mut(), ctx, &mut eframe::Frame::_new_kittest()));
    let status = reply.join().unwrap().unwrap().to_string();
    assert!(h.state().app.session.file_status().operation.is_none());
    assert!(status.contains("\"operation\":null"), "it is done by the time it is asked about: {status}");
}
