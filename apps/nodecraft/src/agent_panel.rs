//! The agent sidebar (#114): a chat with the in-canvas agent beside the canvas, opened and closed
//! with Ctrl/Cmd+/. The person's message goes to the agent with what they have selected (and the
//! nodes they mention with @); the agent works through the same tools as the MCP server, over the
//! window's live session, so each step shows on the canvas as it happens and is undoable. In
//! assist mode changes and runs wait for Approve, each saying in words what it would do to which
//! cards and files, and what it may cost; in auto mode runs go ahead within the budget in
//! `[agent]` settings. Esc cancels whatever is in progress.
//!
//! The panel holds the [`Agent`] and its worker thread; the shell draws it and passes the app in,
//! so it never holds the app across frames.
use nodecraft_agent::{Agent, Config, Effects, Focus, FocusNode, Impact, Mode, Next, Status, Step, StepKind, Ticket, ToolStatus, ToolStep};
use nodecraft_engine::run_host::{AgentChat, ChatEnd};
use nodecraft_engine::settings::{AgentEndpoint, AgentMode, AgentSettings};
use nodecraft_types::{Currency, NodeId};
use nodecraft_ui_egui::NodeCraftApp;
use nodecraft_ui_egui::controls::{self, Look, Size};
use nodecraft_ui_egui::feedback;
use nodecraft_ui_egui::icons::Icon;
use nodecraft_ui_egui::stock::StockUi as _;
use nodecraft_ui_egui::theme::Tokens;
use nodecraft_ui_egui::type_roles::Role;
use std::collections::BTreeMap;

mod toolbox;
mod worker;

use toolbox::LiveTools;
#[cfg(test)]
use worker::SendFn;
use worker::Worker;

/// Most nodes offered in the @ menu, and most mentions kept on one message.
const MAX_MENTIONS: usize = 100;
/// Longest node name shown on a mention, in characters.
const MAX_NAME_CHARS: usize = 40;

/// What the person did in the panel this frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Intent {
    Ask,
    /// Approve every step that waits.
    Approve,
    /// Approve the first step that waits; the next then asks for itself.
    ApproveNext,
    Decline,
    Cancel,
    Mode(Mode),
    Clear,
    Mention(NodeId),
    Unmention(NodeId),
    /// Open the agent's settings, or close them without saving (#1063).
    Settings(bool),
    /// Save the settings form as one settings write.
    SaveSettings,
}

/// The settings form while it is open (#1063): what the person has chosen, not yet saved.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub endpoint: AgentEndpoint,
    pub model: String,
    pub base_url: String,
    /// Why the last Save was refused.
    pub problem: Option<String>,
}

impl Draft {
    fn of(settings: &AgentSettings) -> Self {
        Self { endpoint: settings.endpoint, model: settings.model.clone(), base_url: settings.base_url.clone().unwrap_or_default(), problem: None }
    }

    /// The settings this form saves over `current`, or why it can't.
    fn apply(&self, current: &AgentSettings) -> Result<AgentSettings, String> {
        let model = self.model.trim();
        let url = self.base_url.trim();
        let next = AgentSettings {
            endpoint: self.endpoint,
            model: model.to_owned(),
            // A cloud endpoint keeps the local server's address for when it is chosen again.
            base_url: if local(self.endpoint) { (!url.is_empty()).then(|| url.to_owned()) } else { current.base_url.clone() },
            ..current.clone()
        };
        if !model.is_empty() && next.model().is_none() {
            return Err(format!("The model name must be at most {} bytes, with no control characters.", AgentSettings::MAX_TEXT_BYTES));
        }
        if worker::model(&next).is_none() {
            return Err(format!("Choose a model for {}.", endpoint_label(self.endpoint)));
        }
        if local(self.endpoint) && next.base_url.is_some() && next.base_url().is_none() {
            return Err("The server address must start with http:// or https://.".into());
        }
        Ok(next)
    }
}

/// The endpoints the agent can ask, in the order the form lists them.
const ENDPOINTS: [AgentEndpoint; 5] =
    [AgentEndpoint::Anthropic, AgentEndpoint::Openai, AgentEndpoint::Openrouter, AgentEndpoint::Ollama, AgentEndpoint::LmStudio];

fn endpoint_label(endpoint: AgentEndpoint) -> &'static str {
    match endpoint {
        AgentEndpoint::Anthropic => "Anthropic",
        AgentEndpoint::Openai => "OpenAI",
        AgentEndpoint::Openrouter => "OpenRouter",
        AgentEndpoint::Ollama => "Ollama",
        AgentEndpoint::LmStudio => "LM Studio",
    }
}

/// A server on this machine, at an address the person may set; it needs no key.
fn local(endpoint: AgentEndpoint) -> bool {
    endpoint.account().is_none()
}

pub struct AgentPanel {
    pub open: bool,
    agent: Agent,
    worker: Result<Worker, String>,
    /// The settings the last request was sent with; the worker reads the endpoint from them.
    settings: AgentSettings,
    /// The requests that are out and cost money.
    out: Vec<(Ticket, AgentChat)>,
    pub input: String,
    mentions: Vec<NodeId>,
    /// A problem outside the conversation (no model chosen, the worker is busy).
    notice: Option<String>,
    new_id: Box<dyn FnMut() -> [u8; 16]>,
    focus_input: bool,
    /// The settings form, while it is open. While steps wait for a yes it is folded away and keeps what was
    /// typed.
    pub draft: Option<Draft>,
    /// The first of the steps that wait for a yes, once the list was scrolled to it, and in a low window how high the list was.
    shown: Option<(u64, i32)>,
}

/// The sidebar's opening width and the range it can be dragged in, for a window `width` wide:
/// `agent_width` to open, at least `agent_min_width`, at most `agent_max_fraction` of the window
/// (but never below the minimum, so the sidebar's controls stay usable).
fn sidebar_width(width: f32, t: &Tokens) -> (f32, egui::Rangef) {
    let half = if width.is_finite() { width * t.agent_max_fraction } else { t.agent_width };
    let max = half.max(t.agent_min_width);
    (t.agent_width.clamp(t.agent_min_width, max), egui::Rangef::new(t.agent_min_width, max))
}

impl AgentPanel {
    /// The panel over `worker` (or why there is none), starting in the settings' mode.
    pub fn new(worker: Result<Worker, String>, settings: AgentSettings) -> Self {
        let config = Config { model: worker::model(&settings).unwrap_or_default(), mode: mode(settings.mode), budget: budget(&settings), max_tokens: None };
        Self {
            open: settings.open,
            agent: Agent::new(config),
            worker,
            settings,
            out: Vec::new(),
            input: String::new(),
            mentions: Vec::new(),
            notice: None,
            new_id: Box::new(toolbox::id_source()),
            focus_input: false,
            draft: None,
            shown: None,
        }
    }

    /// The live panel: requests go to the endpoint in `settings` with keys from the keychain.
    /// `providers` is the provider settings the app started with (#960).
    pub fn live(ctx: &egui::Context, settings: AgentSettings, providers: nodecraft_engine::settings::ProviderSettings) -> Self {
        let waker = ctx.clone();
        let worker = Worker::live(std::sync::Arc::new(move || waker.request_repaint()), providers).map_err(|e| e.message);
        Self::new(worker, settings)
    }

    #[cfg(test)]
    pub fn agent(&self) -> &Agent {
        &self.agent
    }

    #[cfg(test)]
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    #[cfg(test)]
    pub fn mentions(&self) -> &[NodeId] {
        &self.mentions
    }

    fn input_id() -> egui::Id {
        egui::Id::new("nodecraft-agent-input")
    }

    /// Before the app's own frame: the panel's shortcuts, and replies that have arrived.
    pub fn logic(&mut self, app: &mut NodeCraftApp, ctx: &egui::Context) {
        // A dialog keeps its keys: Cmd+/ and Esc mean nothing to the sidebar while one is open.
        let modal = ctx.memory(|m| m.top_modal_layer()).is_some() || egui::Popup::is_any_open(ctx);
        let key = !modal && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Slash));
        // Its button in the tool rail and its command in the palette ask the same.
        if app.take_agent_toggle() || key {
            self.open = !self.open;
            // Only take focus that nobody else holds, so a half-typed edit elsewhere stays put.
            self.focus_input = self.open && ctx.memory(|m| m.focused()).is_none();
            let open = self.open;
            app.update_agent_settings(|s| s.open = open);
        }
        app.set_agent_open(self.open);
        // Esc stops the agent only from the sidebar's own text field; elsewhere it keeps its
        // meaning (closing a dialog, cancelling a drag on the canvas).
        // egui drops focus as Esc arrives, so the input counts as focused if it was last frame.
        let ours = ctx.memory(|m| m.has_focus(Self::input_id()) || m.had_focus_last_frame(Self::input_id()));
        if self.open && ours && !modal && self.agent.status() != Status::Idle && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.apply(vec![Intent::Cancel], app, ctx);
        }
        // While a background save, open or recovery runs, every change a reply asks for would be
        // refused as busy and the model would spend a paid turn retrying it (#367): replies wait
        // in the worker until it has settled. Likewise while the startup keep-aside holds the
        // session (#1053).
        let busy = app.session.file_status().operation.is_some() || app.keeping_aside();
        if let Ok(worker) = &self.worker
            && !busy
        {
            let mut replies = Vec::new();
            while let Some(reply) = worker.poll() {
                replies.push(reply);
            }
            for (ticket, reply) in replies {
                // Also of one that nobody waits for any more: it was paid for all the same.
                self.charge(ticket, reply.as_ref(), app);
                let Some(reply) = reply.map(|reply| reply.map_err(|failure| failure.error)) else { continue };
                let mut tools = LiveTools { commands: crate::control::LiveCommands { app: &mut *app, ctx, roots: None }, new_id: &mut *self.new_id };
                let next = self.agent.on_reply(ticket, reply, &mut tools);
                self.follow(next, app);
            }
        }
        self.forget_unwanted();
        app.set_agent_run_waits(self.run_waits());
    }

    /// Whether a run waits for a yes.
    fn run_waits(&self) -> bool {
        let planned =
            |step: &Step| matches!(&step.kind, StepKind::Tool(tool) if tool.status == ToolStatus::Planned && matches!(tool.impact, Some(Impact::Run(_))));
        self.agent.status() == Status::Waiting && self.agent.timeline().any(planned)
    }

    /// Once the agent no longer waits for a reply (cancelled, cleared, answered), the worker drops
    /// the request it was sending and any queued behind it, so nothing stale is paid for.
    fn forget_unwanted(&self) {
        if self.agent.status() != Status::Thinking
            && let Ok(worker) = &self.worker
        {
            worker.forget();
        }
    }

    /// Carries out what the person did, with the app as the agent's tools.
    pub fn apply(&mut self, intents: Vec<Intent>, app: &mut NodeCraftApp, ctx: &egui::Context) {
        for intent in intents {
            match intent {
                Intent::Ask => self.ask(app, ctx),
                Intent::Cancel => self.agent.cancel(),
                // Approved steps would be refused as busy while a file operation runs: the
                // approval stays to be given once it has finished (#367).
                Intent::Approve | Intent::ApproveNext if app.session.file_status().operation.is_some() || app.keeping_aside() => {}
                Intent::Approve | Intent::ApproveNext | Intent::Decline => {
                    let mut tools = LiveTools { commands: crate::control::LiveCommands { app: &mut *app, ctx, roots: None }, new_id: &mut *self.new_id };
                    let next = match intent {
                        Intent::Approve => self.agent.approve(&mut tools),
                        Intent::ApproveNext => self.agent.approve_next(&mut tools),
                        _ => self.agent.decline(&mut tools),
                    };
                    self.follow(next, app);
                }
                Intent::Mode(mode) => {
                    self.agent.set_mode(mode);
                    let saved = match mode {
                        Mode::Assist => AgentMode::Assist,
                        Mode::Auto => AgentMode::Auto,
                    };
                    app.update_agent_settings(|s| s.mode = saved);
                }
                Intent::Clear => {
                    if let Err(e) = self.agent.clear() {
                        self.notice = Some(e.message);
                    } else {
                        self.notice = None;
                    }
                }
                Intent::Mention(id) => {
                    if !self.mentions.contains(&id) && self.mentions.len() < MAX_MENTIONS {
                        self.mentions.push(id);
                    }
                    self.focus_input = true;
                }
                Intent::Unmention(id) => self.mentions.retain(|m| *m != id),
                Intent::Settings(true) => self.draft = Some(Draft::of(&app.agent_settings())),
                Intent::Settings(false) => self.draft = None,
                Intent::SaveSettings => self.save_settings(app),
            }
        }
        self.forget_unwanted();
    }

    /// Saves the form as one settings write, or says why it can't; the next message uses it.
    fn save_settings(&mut self, app: &mut NodeCraftApp) {
        let Some(draft) = &mut self.draft else { return };
        match draft.apply(&app.agent_settings()) {
            Ok(next) => {
                let written = app.save_agent_settings(next.clone());
                if let Some(model) = worker::model(&next) {
                    self.agent.set_model(model);
                }
                self.settings = next;
                self.draft = None;
                self.notice = written.err().map(|why| format!("Settings changed, but {why}."));
            }
            Err(problem) => draft.problem = Some(problem),
        }
    }

    fn ask(&mut self, app: &mut NodeCraftApp, ctx: &egui::Context) {
        if let Err(e) = &self.worker {
            self.notice = Some(format!("The agent can't reach a model: {e}"));
            return;
        }
        // Hand edits to `[agent]` apply from the next message; the mode only when the file's
        // changed, so a switch made here stands where settings aren't saved (the browser).
        let read = app.agent_settings();
        if read.mode != self.settings.mode {
            self.agent.set_mode(mode(read.mode));
        }
        self.settings = read;
        let Some(model) = worker::model(&self.settings) else {
            self.notice = Some("Choose a model for this endpoint in the agent's Settings.".into());
            return;
        };
        self.agent.set_model(model);
        self.agent.set_budget(budget(&self.settings));
        let focus = focus(app, &self.mentions);
        let tools = LiveTools { commands: crate::control::LiveCommands { app: &mut *app, ctx, roots: None }, new_id: &mut *self.new_id };
        let next = self.agent.ask(&self.input, &focus, &tools);
        match next {
            Ok(next) => {
                self.input.clear();
                self.mentions.clear();
                self.notice = None;
                self.follow(next, app);
            }
            Err(e) => self.notice = Some(e.message),
        }
    }

    /// Sends the request the agent asked for. If it can't be sent, the agent stops, so it never
    /// waits for a reply that won't come.
    fn follow(&mut self, next: Next, app: &NodeCraftApp) {
        if matches!(next, Next::Approval) {
            // A step waiting for approval is never hidden.
            self.open = true;
        }
        let Next::Send(ticket, request) = next else { return };
        let chat = chat(&self.settings, &request.model, app);
        // A budget that is used up holds for the agent's own model as well.
        let refused = chat.as_ref().and_then(|_| app.agent_chat_refusal());
        let sent = match &self.worker {
            _ if refused.is_some() => Err(refused.unwrap_or_default()),
            Ok(worker) => worker.send(ticket, &self.settings, request).map_err(|e| e.message),
            Err(e) => Err(e.clone()),
        };
        match sent {
            Ok(()) => self.out.extend(chat.map(|chat| (ticket, chat))),
            Err(e) => {
                self.agent.cancel();
                self.notice = Some(e);
            }
        }
    }

    /// Puts what came of the request `ticket` into Spending.
    fn charge(&mut self, ticket: Ticket, reply: Option<&Result<nodecraft_providers::llm::ChatResponse, worker::Failure>>, app: &mut NodeCraftApp) {
        let Some(at) = self.out.iter().position(|(out, _)| *out == ticket) else { return };
        let (_, chat) = self.out.swap_remove(at);
        match reply {
            Some(Ok(reply)) => app.charge_agent_chat(&chat, ChatEnd::Answered(&reply.usage)),
            Some(Err(failure)) => app.charge_agent_chat(&chat, ChatEnd::Failed { kind: failure.error.kind, unsent: failure.unsent }),
            None => {}
        }
    }

    /// The window closes: what is still out may be charged, and nobody will hear of it.
    pub fn leave(&mut self, app: &mut NodeCraftApp) {
        let done: Vec<_> = self.worker.iter().flat_map(|worker| std::iter::from_fn(|| worker.poll())).collect();
        for (ticket, reply) in done {
            self.charge(ticket, reply.as_ref(), app);
        }
        for (_, chat) in std::mem::take(&mut self.out) {
            app.charge_agent_chat(&chat, ChatEnd::Failed { kind: nodecraft_providers::ErrorKind::Cancelled, unsent: false });
        }
    }

    /// Draws the sidebar (when open) at the right of `ui`; what the person did, for
    /// [`Self::apply`].
    pub fn show(&mut self, ui: &mut egui::Ui, app: &NodeCraftApp) -> Vec<Intent> {
        let mut intents = Vec::new();
        if !self.open {
            // The open panel takes one automatic id; so does the closed one, so the canvas's
            // widgets keep their ids (and their state) when the sidebar opens or closes.
            ui.skip_ahead_auto_ids(1);
            return intents;
        }
        let t = app.theme.tokens();
        let frame = egui::Frame::NONE.fill(t.panel_fill).stroke(egui::Stroke::new(t.handle_stroke, t.panel_stroke)).inner_margin(t.card_padding);
        // Resizable between its narrowest and half the window, so a small window keeps a canvas (#1115).
        let (default, range) = sidebar_width(ui.max_rect().width(), t);
        egui::Panel::right("nodecraft-agent").frame(frame).resizable(true).default_size(default).size_range(range).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = t.space_s;
            let status = self.agent.status();
            // A window too short for a list between fixed parts keeps only the message at the bottom: the rest
            // scrolls, down to what waits for an answer.
            let short = ui.available_height() < t.agent_roomy_height;
            self.title(ui, status, &mut intents, t);
            if !short {
                self.head(ui, app, status, &mut intents, t);
            }
            nodecraft_ui_egui::floating::rule(ui, t);
            egui::Panel::bottom("nodecraft-agent-input").frame(egui::Frame::NONE).resizable(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = t.space_s;
                ui.add_space(t.space_s);
                if status == Status::Waiting && !short {
                    nodecraft_ui_egui::floating::facts(ui, t, |ui| self.approval(ui, app, false, &mut intents, t));
                }
                self.message(ui, app, status, if short { 1 } else { 3 }, &mut intents);
            });
            // A conversation is read from its end; the settings in its place, and the words before the first
            // question, from their start. Each keeps where it was scrolled to. Steps that wait for a yes are
            // always told, settings or not: nobody can agree to what isn't in sight.
            let settings = short && self.draft.is_some() && status != Status::Waiting;
            let any = self.agent.timeline().next().is_some();
            // More steps than the list can hold: the first that waits is the one “Approve next” runs. In a low
            // window its answers stand right under it, the others follow, and what agrees to all is below them.
            let planned = |step: &&Step| matches!(&step.kind, StepKind::Tool(tool) if tool.status == ToolStatus::Planned);
            let first = self.agent.timeline().find(planned).map(|step| step.id);
            let last = self.agent.timeline().filter(planned).last().map(|step| step.id).filter(|last| short && Some(*last) != first);
            // Again when the message below leaves the list another height, which it does as cards are mentioned.
            let shown = first.map(|step| (step, if short { ui.available_height().round() as i32 } else { 0 }));
            let turn = std::mem::replace(&mut self.shown, shown) != shown;
            let list = egui::ScrollArea::vertical().id_salt(("nodecraft-agent-list", settings, any)).auto_shrink([false, false]);
            list.stick_to_bottom(any && !settings && !turn && first.is_none()).show(ui, |ui| {
                if short {
                    ui.add_space(t.space_s);
                    self.head(ui, app, status, &mut intents, t);
                }
                if !settings {
                    for step in self.agent.timeline() {
                        let top = ui.cursor().min;
                        step_row(ui, step, t);
                        if Some(step.id) != first {
                            step_details(ui, step, t);
                            if Some(step.id) == last {
                                ui.add_space(t.space_xs);
                                nodecraft_ui_egui::floating::answers(ui, t, |ui| self.approve_all(ui, app, &mut intents, t));
                            }
                            continue;
                        }
                        if short {
                            // As close as can be: it all has to be in sight at once.
                            ui.add_space(t.space_xs);
                            self.approval(ui, app, true, &mut intents, t);
                        }
                        let row = egui::Rect::from_min_max(top, egui::pos2(ui.max_rect().right(), ui.min_rect().bottom()));
                        step_details(ui, step, t);
                        if turn {
                            // A step longer than the list is read up from its answers.
                            let end = if short && row.height() > ui.clip_rect().height() { egui::Align::BOTTOM } else { egui::Align::TOP };
                            ui.scroll_to_rect_animation(row, Some(end), egui::style::ScrollAnimation::none());
                        }
                    }
                }
                if !any && self.draft.is_none() {
                    controls::empty(
                        ui,
                        t,
                        Icon::Agent,
                        "Nothing asked yet",
                        "Ask the agent to build, change or run your workflow. It sees what you have selected; mention other cards with @.",
                        None,
                    );
                }
                if status == Status::Thinking {
                    ui.add_space(t.space_s);
                    controls::busy(ui, t, "Thinking…");
                }
                if turn && first.is_none() {
                    // Answered: what comes next is read from its end again.
                    ui.scroll_to_cursor_animation(Some(egui::Align::BOTTOM), egui::style::ScrollAnimation::none());
                }
            });
        });
        intents
    }

    /// The sidebar's name, how it works, and what is set or cleared seldom.
    fn title(&self, ui: &mut egui::Ui, status: Status, intents: &mut Vec<Intent>, t: &Tokens) {
        ui.horizontal(|ui| {
            ui.title("Agent");
            ui.add_space(t.space_xs);
            let mut chosen = self.agent.config().mode;
            if controls::segmented(ui, t, "Mode", &mut chosen, &[(Mode::Assist, "Assist"), (Mode::Auto, "Auto")]).changed() {
                intents.push(Intent::Mode(chosen));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = t.space_xs;
                let busy = status != Status::Idle;
                const WAITS: &str = "Available once the agent has finished";
                let clear = ui.add_enabled_ui(!busy, |ui| controls::icon_button(ui, t, Icon::Trash, "Clear", None, Size::Panel, false)).inner;
                if clear.on_hover_text("Start a new conversation").on_disabled_hover_text(WAITS).clicked() {
                    intents.push(Intent::Clear);
                }
                let editing = self.draft.is_some() && status != Status::Waiting;
                let settings =
                    ui.add_enabled_ui(!busy || editing, |ui| controls::icon_button(ui, t, Icon::Sliders, "Settings", None, Size::Panel, editing)).inner;
                if settings.on_hover_text("Which endpoint and model the agent asks").on_disabled_hover_text(WAITS).clicked() {
                    intents.push(Intent::Settings(!editing));
                }
            });
        });
    }

    /// What the mode means, who is asked and at what cost; a problem, and the settings while open.
    fn head(&mut self, ui: &mut egui::Ui, app: &NodeCraftApp, status: Status, intents: &mut Vec<Intent>, t: &Tokens) {
        let mode = match self.agent.config().mode {
            Mode::Assist => "Changes and runs wait for your approval",
            Mode::Auto => "Changes happen as the agent makes them; runs start while they fit the budget",
        };
        let model = if self.agent.config().model.is_empty() { "no model chosen".to_owned() } else { self.agent.config().model.clone() };
        let uncounted = endpoint_account(&self.settings)
            .is_some_and(|account| !self.agent.config().model.is_empty() && !app.agent_chat_has_price(account, &self.agent.config().model));
        let spent = self.agent.accepted().get(&Currency::USD).copied().unwrap_or(0);
        let limit = self.agent.config().budget.get(&Currency::USD).copied().unwrap_or(0);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            controls::note(ui, t, mode);
            controls::note(ui, t, &format!("{model} · runs accepted {} of {} budget", usd(spent), usd(limit)));
            if uncounted {
                controls::note(ui, t, "This model's price isn't known: what the chat costs isn't in Spending");
            }
        });
        if let Some(notice) = &self.notice {
            feedback::inline_error(ui, t, notice);
        }
        // Nobody can agree to what isn't in sight: they leave the room to the steps that wait.
        if let Some(draft) = self.draft.as_mut().filter(|_| status != Status::Waiting) {
            settings_form(ui, draft, status == Status::Idle, intents, t);
        }
    }

    /// The next message, over `rows` lines, and which nodes it is about.
    fn message(&mut self, ui: &mut egui::Ui, app: &NodeCraftApp, status: Status, rows: usize, intents: &mut Vec<Intent>) {
        let t = app.theme.tokens();
        let canvas = app.session.document().canvases().get(&app.canvas);
        // While steps wait in a low window, they need the room more: nothing can be asked until they are answered.
        if !(self.mentions.is_empty() || rows == 1 && status == Status::Waiting) {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::splat(t.space_xs);
                for id in &self.mentions {
                    let name = canvas.and_then(|c| c.nodes().get(id)).map_or_else(|| "a removed card".to_owned(), |n| node_name(&n.title, &n.kind));
                    let (words, say) = (format!("@{name}"), format!("@{name} ×"));
                    let mention = controls::button(words).name(&say).icon_after(Icon::Close).size(Size::Card).show(ui, t);
                    if mention.on_hover_text("Don't mention this card").clicked() {
                        intents.push(Intent::Unmention(*id));
                    }
                }
            });
        }
        let input = egui::TextEdit::multiline(&mut self.input)
            .id(Self::input_id())
            .desired_rows(rows)
            .desired_width(f32::INFINITY)
            .hint_text("Ask the agent… (Enter to send, Shift+Enter for a new line)");
        // Enter sends, so it's taken before the text field would type it wherever the cursor is.
        let focused = ui.memory(|m| m.has_focus(Self::input_id()));
        let enter = focused && ui.input_mut(|i| !i.modifiers.shift && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let response = ui.add_field(input);
        if std::mem::take(&mut self.focus_input) {
            response.request_focus();
        }
        let can_ask = status == Status::Idle && !self.input.trim().is_empty();
        ui.horizontal(|ui| {
            ui.menu(controls::button("@"), |ui| {
                egui::ScrollArea::vertical().max_height(t.comments_height).show(ui, |ui| {
                    let nodes = canvas.map(|c| c.nodes().values().take(MAX_MENTIONS).collect::<Vec<_>>()).unwrap_or_default();
                    if nodes.is_empty() {
                        ui.menu_note("No cards on this canvas");
                    }
                    for node in nodes {
                        let icon = node.outputs.first().map_or(Icon::File, |port| Icon::of(port.port_type.modality));
                        if ui.menu_row(icon, &node_name(&node.title, &node.kind), None).clicked() {
                            intents.push(Intent::Mention(node.id));
                            ui.close();
                        }
                    }
                });
            })
            .on_hover_text("Mention a card");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // The one strong button is what is asked for now.
                let look = if status == Status::Waiting || self.draft.is_some() { Look::Secondary } else { Look::Primary };
                let send = controls::button("Send").look(look).enabled((!can_ask).then_some("")).show(ui, t).clicked();
                if (enter && can_ask) || send {
                    intents.push(Intent::Ask);
                }
                // It ends the whole answer, so it isn't among the answers to a step.
                if status != Status::Idle && controls::button("Cancel").look(Look::Quiet).show(ui, t).on_hover_text("Esc").clicked() {
                    intents.push(Intent::Cancel);
                }
            });
        });
        ui.add_space(t.space_xs);
    }

    /// The steps that wait for a yes.
    fn planned(&self) -> Vec<&ToolStep> {
        let planned = self.agent.timeline().filter_map(|step| match &step.kind {
            StepKind::Tool(tool) if tool.status == ToolStatus::Planned => Some(tool),
            _ => None,
        });
        planned.collect()
    }

    /// Agrees to every step that waits: it stands below all of them, since nobody can agree to what isn't in sight.
    fn approve_all(&self, ui: &mut egui::Ui, app: &NodeCraftApp, intents: &mut Vec<Intent>, t: &Tokens) {
        if approve(ui, app, &all_of(self.planned().len()), Look::Secondary, "Run every step as it is described above", t) {
            intents.push(Intent::Approve);
        }
    }

    /// The steps that wait for a yes: what they come to, and the answers. `low`: they stand under the first of
    /// several, and [`Self::approve_all`] under the last.
    fn approval(&self, ui: &mut egui::Ui, app: &NodeCraftApp, low: bool, intents: &mut Vec<Intent>, t: &Tokens) {
        let planned = self.planned();
        let several = planned.len() > 1;
        let mut words = waiting_text(&planned);
        if low && several {
            words.push_str(" The others follow below.");
        }
        ui.add(egui::Label::new(Role::Body.text(words, t.text)).wrap());
        let (all, next) = (all_of(planned.len()), "Approve next");
        let wide = |ui: &egui::Ui, name: &str| controls::button(name).size(Size::Card).width(ui, t) + t.space_s;
        // In a sidebar too narrow for the three of them, No goes on a line of its own, at the left as ever.
        let below = several && !low && wide(ui, next) + wide(ui, &all) + wide(ui, "Decline") - t.space_s > ui.available_width();
        nodecraft_ui_egui::floating::answers(ui, t, |ui| {
            if several {
                if approve(ui, app, next, Look::Primary, "Run the first step that waits; the others ask again", t) {
                    intents.push(Intent::ApproveNext);
                }
                if !low {
                    self.approve_all(ui, app, intents, t);
                }
            } else if approve(ui, app, "Approve", Look::Primary, "Run the step as it is described above", t) {
                intents.push(Intent::Approve);
            }
            if !below && controls::button("Decline").size(Size::Card).show(ui, t).clicked() {
                intents.push(Intent::Decline);
            }
        });
        if below && controls::button("Decline").size(Size::Card).show(ui, t).clicked() {
            intents.push(Intent::Decline);
        }
    }
}

/// The account that pays for the agent's model; a server on this computer costs nothing.
fn endpoint_account(settings: &AgentSettings) -> Option<&'static str> {
    settings.endpoint.account()
}

/// What a request to `model` is written down as, if it costs money.
fn chat(settings: &AgentSettings, model: &str, app: &NodeCraftApp) -> Option<AgentChat> {
    let provider = endpoint_account(settings)?;
    // An address that can't be used is refused before anything is sent.
    let base = nodecraft_engine::custom_endpoints::base_url(&app.loaded_provider_settings(), provider);
    Some(AgentChat { provider: provider.into(), model: model.into(), project: app.session.document().id(), custom_endpoint: !matches!(base, Ok(None)) })
}

fn all_of(steps: usize) -> String {
    format!("Approve all {steps}")
}

/// A yes, which waits for the project's file.
fn approve(ui: &mut egui::Ui, app: &NodeCraftApp, label: &str, look: Look, hint: &str, t: &Tokens) -> bool {
    let busy = app.session.file_status().operation.is_some() || app.keeping_aside();
    let why_not = busy.then_some("Available once the project has finished saving or opening");
    controls::button(label).look(look).size(Size::Card).enabled(why_not).show(ui, t).on_hover_text(hint).clicked()
}

fn step_row(ui: &mut egui::Ui, step: &Step, t: &Tokens) {
    ui.add_space(t.space_s);
    match &step.kind {
        StepKind::Asked(text) => nodecraft_ui_egui::floating::facts(ui, t, |ui| {
            ui.label(Role::Label.text("You", t.text_muted));
            ui.add(egui::Label::new(Role::Body.text(text, t.text)).wrap());
        }),
        StepKind::Said(text) => {
            ui.add(egui::Label::new(Role::Body.text(text, t.text)).wrap());
        }
        StepKind::Tool(tool) => tool_row(ui, tool, t),
        StepKind::Error(why) => {
            feedback::inline_error(ui, t, why);
        }
        StepKind::Cancelled => {
            controls::standing(ui, t, Icon::Stop, t.text_muted, "Cancelled");
        }
    }
}

/// A step the agent took or asks for: what it is and how it stands.
fn tool_row(ui: &mut egui::Ui, tool: &ToolStep, t: &Tokens) {
    ui.spacing_mut().item_spacing.y = t.space_xs;
    let what = tool.impact.as_ref().map(impact_text).unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = t.space_xs;
        controls::mark(ui, t, Icon::Agent, t.text_muted, Role::Name.line_height());
        ui.label(Role::Name.text(&tool.label, t.text));
        if !what.is_empty() {
            ui.label(Role::Hint.text(what, t.text_muted));
        }
    });
    // What an approval agrees to is in sight; afterwards it is there to look up.
    if tool.status == ToolStatus::Planned {
        match &tool.impact {
            Some(impact) => effect_lines(ui, impact, t),
            None => {
                controls::note(ui, t, "What it would do shows once the steps before it have run. It asks again then.");
            }
        }
    }
    let (icon, color, status) = match &tool.status {
        ToolStatus::Queued => (Icon::Clock, t.text_muted, "waiting".to_owned()),
        ToolStatus::Planned => (Icon::Warning, t.stale, "needs your approval".to_owned()),
        ToolStatus::Ran(summary) => (Icon::Check, t.text_muted, if summary.is_empty() { "done".to_owned() } else { summary.clone() }),
        ToolStatus::Failed(why) => (Icon::Error, t.danger, format!("failed: {why}")),
        ToolStatus::Declined => (Icon::Close, t.text_muted, "declined".to_owned()),
        ToolStatus::Cancelled => (Icon::Stop, t.text_muted, "cancelled".to_owned()),
    };
    controls::standing(ui, t, icon, color, &status);
}

/// What exactly it asks for, on request.
fn step_details(ui: &mut egui::Ui, step: &Step, t: &Tokens) {
    let StepKind::Tool(tool) = &step.kind else { return };
    let id = egui::Id::new(("nodecraft-agent-step", step.id));
    controls::fold(ui, t, id, "Details", |ui| {
        if let Some(impact) = tool.impact.as_ref().filter(|_| tool.status != ToolStatus::Planned) {
            effect_lines(ui, impact, t);
        }
        nodecraft_ui_egui::floating::facts(ui, t, |ui| {
            egui::ScrollArea::vertical().id_salt(id.with("input")).max_height(t.comments_height).min_scrolled_height(t.card_row_height * 4.0).show(ui, |ui| {
                ui.add(egui::Label::new(egui::RichText::new(&tool.input).monospace().size(t.label_size).color(t.text_muted)).wrap());
            });
        });
    });
}

/// What the person is asked to agree to: how many steps, whether any takes something away, and
/// what they may cost together.
fn waiting_text(planned: &[&ToolStep]) -> String {
    let mut out = if planned.len() == 1 { "A step waits for your approval".to_owned() } else { format!("{} steps wait for your approval", planned.len()) };
    let mut cost = BTreeMap::new();
    let (mut runs, mut unknown, mut removes, mut again) = (false, false, false, 0u64);
    for step in planned {
        match &step.impact {
            Some(Impact::Run(run)) => {
                runs = true;
                for (currency, micros) in &run.ceiling {
                    let sum = cost.entry(*currency).or_insert(0u64);
                    *sum = sum.saturating_add(*micros);
                }
                unknown |= run.partial || run.unpriced_jobs > 0;
                again = again.saturating_add(run.pays_again);
            }
            Some(Impact::Edit(effects) | Impact::Host(effects)) => removes |= effects.lines.iter().any(|line| line.removes),
            Some(Impact::Read) => {}
            // Not known until the steps before it have run; it asks again then.
            None => {}
        }
    }
    if runs {
        out.push_str(&format!(", and may cost up to {}", amounts(&cost).unwrap_or_else(|| usd(0))));
        if unknown {
            out.push_str(" plus a part whose price is unknown");
        }
    }
    out.push('.');
    if again > 0 {
        let (requests, them) = if again == 1 { ("1 request".to_owned(), "it") } else { (format!("{again} requests"), "them") };
        out.push_str(&format!(" That buys {requests} again that may already have been charged. Look for {them} in your account at the provider first."));
    }
    if removes {
        out.push_str(" Some of it removes or replaces something.");
    }
    out
}

/// What a step would do, a line each; what it takes away stands out.
fn effect_lines(ui: &mut egui::Ui, impact: &Impact, t: &Tokens) {
    let effects: &Effects = match impact {
        Impact::Read => return,
        Impact::Edit(effects) | Impact::Host(effects) => effects,
        Impact::Run(run) => &run.effects,
    };
    for line in &effects.lines {
        if line.removes {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = t.space_xs;
                controls::mark(ui, t, Icon::Trash, t.danger, Role::Label.line_height());
                ui.add(egui::Label::new(Role::Label.text(&line.text, t.text)).wrap());
            });
        } else {
            ui.add(egui::Label::new(Role::Label.text(&line.text, t.text)).wrap());
        }
    }
    if effects.more > 0 {
        ui.label(Role::Label.text(format!("and {} more changes", effects.more), t.text));
    }
}

/// What a step would do, in a few words.
fn impact_text(impact: &Impact) -> String {
    match impact {
        Impact::Read => "reads".into(),
        Impact::Edit(_) => "changes the project".into(),
        Impact::Host(_) => "asks the app".into(),
        Impact::Run(run) => {
            let mut out = amounts(&run.ceiling).map_or_else(|| "runs".to_owned(), |most| format!("runs, up to {most}"));
            if run.unpriced_jobs > 0 || run.partial {
                out.push_str(", part of the price unknown");
            }
            if run.pays_again > 0 {
                out.push_str(", may charge a second time");
            }
            out
        }
    }
}

/// Every amount of `most`, `None` when there is none.
fn amounts(most: &BTreeMap<Currency, u64>) -> Option<String> {
    let each =
        most.iter().map(|(currency, micros)| if *currency == Currency::USD { usd(*micros) } else { format!("{} {}", cents(*micros), String::from(*currency)) });
    (!most.is_empty()).then(|| each.collect::<Vec<_>>().join(" and "))
}

/// Micro-dollars as dollars and cents, rounded up so a cost never shows as less than it is.
fn usd(micros: u64) -> String {
    format!("${}", cents(micros))
}

fn cents(micros: u64) -> String {
    let cents = micros.div_ceil(10_000);
    format!("{}.{:02}", cents / 100, cents % 100)
}

fn node_name(title: &str, kind: &str) -> String {
    let name = if title.trim().is_empty() { kind } else { title };
    let clipped: String = name.chars().take(MAX_NAME_CHARS).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if name.chars().nth(MAX_NAME_CHARS).is_some() { format!("{clipped}…") } else { clipped }
}

/// The agent's settings form (#1063): the endpoint, its model and, for a local server, its
/// address. Saved only with Save; keys stay in the keychain (the API keys window).
fn settings_form(ui: &mut egui::Ui, draft: &mut Draft, idle: bool, intents: &mut Vec<Intent>, t: &Tokens) {
    nodecraft_ui_egui::floating::facts(ui, t, |ui| {
        ui.spacing_mut().item_spacing.y = t.space_s;
        controls::Field { label: "Endpoint", ..Default::default() }.choice(ui, t, endpoint_label(draft.endpoint), |ui| {
            for endpoint in ENDPOINTS {
                let row = controls::MenuRow { name: endpoint_label(endpoint), chosen: Some(draft.endpoint == endpoint), ..Default::default() };
                if row.show(ui, t).clicked() {
                    draft.endpoint = endpoint;
                }
            }
        });
        let empty = if draft.endpoint == AgentEndpoint::Anthropic { "the endpoint's default" } else { "the model's name, as the endpoint lists it" };
        let model = controls::Field { label: "Model", empty: Some(empty), limit: Some(AgentSettings::MAX_TEXT_BYTES), ..Default::default() };
        model.text(ui, t, &mut draft.model);
        if local(draft.endpoint) {
            let limit = Some(AgentSettings::MAX_TEXT_BYTES);
            let address = controls::Field { label: "Server address", empty: Some("its default address"), limit, ..Default::default() };
            address.text(ui, t, &mut draft.base_url);
        } else {
            controls::note(ui, t, "Its key is the one in the API keys window, kept in the system keychain.");
        }
        if let Some(problem) = &draft.problem {
            feedback::inline_error(ui, t, problem);
        }
        nodecraft_ui_egui::floating::answers(ui, t, |ui| {
            let why_not = (!idle).then_some("Available once the agent has finished");
            let look = if idle { Look::Primary } else { Look::Secondary };
            if controls::button("Save").look(look).size(Size::Card).enabled(why_not).show(ui, t).clicked() {
                intents.push(Intent::SaveSettings);
            }
            if controls::button("Cancel").look(Look::Quiet).size(Size::Card).show(ui, t).clicked() {
                intents.push(Intent::Settings(false));
            }
        });
    });
}

fn mode(mode: AgentMode) -> Mode {
    match mode {
        AgentMode::Assist => Mode::Assist,
        AgentMode::Auto => Mode::Auto,
    }
}

fn budget(settings: &AgentSettings) -> BTreeMap<Currency, u64> {
    BTreeMap::from([(Currency::USD, settings.budget_usd_micros())])
}

/// The canvas the person is on, and the nodes they selected or mentioned (selection first).
fn focus(app: &NodeCraftApp, mentions: &[NodeId]) -> Focus {
    let canvas = app.session.document().canvases().get(&app.canvas);
    let mut ids: Vec<NodeId> = app.selection.nodes().iter().copied().collect();
    for id in mentions {
        if !ids.contains(id) {
            ids.push(*id);
        }
    }
    let selection = ids
        .into_iter()
        .filter_map(|id| canvas?.nodes().get(&id))
        .map(|node| FocusNode { id: node.id, kind: node.kind.clone(), title: node.title.clone() })
        .collect();
    Focus { canvas: canvas.map(|_| app.canvas), selection }
}

#[cfg(test)]
mod tests;
