//! The window: the egui app, with the agent sidebar beside it and, with `--control`, the control
//! channel answering against the same session.
use crate::agent_panel::AgentPanel;
use crate::control::Channel;
use nodecraft_ui_egui::NodeCraftApp;

pub struct Shell {
    pub app: NodeCraftApp,
    pub agent: AgentPanel,
    pub channel: Option<Channel>,
    pub storage_window: Option<crate::storage_window::StorageWindow>,
    /// The journal whose focus endpoint starts once the startup keep-aside settles (#1053).
    pub storage_window_pending: Option<std::path::PathBuf>,
    /// Settings › Automation's MCP server (#116), and the pump answering its requests.
    pub mcp: Option<(std::rc::Rc<std::cell::RefCell<crate::mcp_server::Server>>, crate::control::CallPump)>,
    /// Removes unused lock files and cut-off writes from the app-data folders meanwhile.
    pub sweep: Option<nodecraft_ui_egui::app::storage::AppDataSweep>,
}

impl Shell {
    /// One frame of the window: the sidebar, then the canvas in what it leaves.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let intents = self.agent.show(ui, &self.app);
        let rest = ui.available_rect_before_wrap();
        // The canvas's cards draw on a layer above the sidebar's and clip only to their parent, so
        // the canvas is clipped to its own rect, not just laid out in it.
        ui.scope_builder(egui::UiBuilder::new().max_rect(rest), |ui| {
            ui.shrink_clip_rect(rest);
            self.app.show(ui);
        });
        self.agent.apply(intents, &mut self.app, ui.ctx());
    }
}

impl Shell {
    /// Once the startup keep-aside has settled, the window that took the journal over listens
    /// for a second window asking it to come forward (#968, #1053).
    pub fn start_storage_window(&mut self, ctx: &egui::Context) {
        if self.app.keeping_aside() {
            return;
        }
        let Some(path) = self.storage_window_pending.take() else {
            return;
        };
        self.storage_window = crate::storage_window::StorageWindow::start(&mut self.app, ctx, &path)
            .map_err(|error| log::warn!("storage window focus unavailable: {}", error.message))
            .ok()
            .flatten();
    }
}

impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // The project named at startup starts opening before any request is pumped, so one sent
        // meanwhile is refused as busy instead of landing on the starter project (#367).
        self.app.begin_startup_open();
        // What the window waited for is done with before a request can change the project again.
        self.app.take_in_files(ctx);
        self.start_storage_window(ctx);
        if let Some(window) = &mut self.storage_window {
            window.pump(&mut self.app, ctx);
        }
        if let Some(channel) = &mut self.channel {
            channel.pump(&mut self.app, ctx);
        }
        if let Some((server, pump)) = &mut self.mcp {
            // Released before answering: a command may ask the server for its status.
            let calls = server.try_borrow_mut().map(|mut server| server.poll()).unwrap_or_default();
            pump.pump(calls, &mut self.app, ctx);
        }
        // Before the app, so the sidebar's shortcuts aren't taken as the canvas's.
        self.agent.logic(&mut self.app, ctx);
        self.app.logic(ctx, frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }

    fn on_exit(&mut self) {
        if let Some(mut sweep) = self.sweep.take() {
            sweep.stop();
            log::debug!("app-data sweep: {:?}", sweep.report());
        }
        self.agent.leave(&mut self.app);
        self.app.on_exit();
        if let Some(channel) = &self.channel {
            channel.close();
        }
        if let Some((server, _)) = &self.mcp
            && let Ok(mut server) = server.try_borrow_mut()
        {
            server.stop();
        }
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        self.app.clear_color(visuals)
    }
}
