//! App mode (#95): a technique node shown as a simple form. Its exposed inputs are filled from
//! fields and chosen files, its exposed parameters are set, it runs through the same price
//! confirmation as the canvas, and its results are shown, played and read in it ([`results`]). The
//! form is `app.form`; every change is a command (`app.input_set`, `node.param_set`, `history.*`),
//! so each is one undo step and the canvas shows the same graph.
use super::NodeCraftApp;
use crate::card::{EditTarget, EditorState, states::Act};
use crate::history::HistoryIntent;
use crate::theme::Tokens;
use nodecraft_types::{CanvasId, GenerationId, NodeId, ParamSpec, PortType, Value};
use serde::Deserialize;
use serde_json::{Value as Json, json};

pub(super) struct AppMode {
    canvas: CanvasId,
    pub(super) node: NodeId,
    /// `app.form` as of a document revision.
    form: Option<(u64, Form)>,
    /// The node as of a document revision: its results can be megabytes of text.
    seen: Option<(u64, std::rc::Rc<nodecraft_graph::Node>)>,
    pub(super) editor: EditorState,
    /// A field had focus, or a menu was open, last frame. egui drops a field's focus on Escape
    /// before the frame runs, so this is what says the key was the field's (see the Layer
    /// Editor's `typing`).
    typing: bool,
    /// Which result is looked at.
    stage: results::Stage,
    #[cfg(not(target_arch = "wasm32"))]
    loading: Option<files::Loading>,
}

impl AppMode {
    pub(super) fn new(canvas: CanvasId, node: NodeId) -> Self {
        Self {
            canvas,
            node,
            form: None,
            seen: None,
            editor: EditorState::default(),
            typing: false,
            stage: results::Stage::default(),
            #[cfg(not(target_arch = "wasm32"))]
            loading: None,
        }
    }

    /// Scrolls to the result, as a run does.
    #[cfg(test)]
    pub(super) fn reveal(&mut self) {
        self.stage.reveal = true;
    }

    /// How the 3D model shown is turned.
    #[cfg(test)]
    pub(super) fn stage_orbit(&self) -> nodecraft_gpu::mesh::Orbit {
        self.stage.mesh.orbit
    }
}

#[derive(Deserialize)]
struct Form {
    name: String,
    version: u32,
    #[serde(default)]
    description: String,
    inputs: Vec<Input>,
    params: Vec<Param>,
    ready: bool,
    blocked: Option<String>,
    #[serde(default)]
    issues: Vec<String>,
    /// What a run would cost now, from `run.quote`; none when it can't be priced here.
    #[serde(skip)]
    price: Option<String>,
}

#[derive(Deserialize)]
struct Input {
    port: String,
    name: String,
    /// What it is for, as whoever published the technique put it.
    #[serde(default)]
    description: String,
    port_type: PortType,
    fillable: bool,
    feed: String,
    values: Vec<Value>,
    example: Option<Value>,
}

impl Input {
    /// What the input shows: what the form filled it with, else the version's example.
    fn shown(&self) -> Vec<Value> {
        if self.feed == "form" { self.values.clone() } else { self.example.iter().cloned().collect() }
    }
}

#[derive(Deserialize)]
struct Param {
    spec: ParamSpec,
    value: Option<Value>,
}

/// What the form asked for this frame, applied once it is drawn.
enum Ask {
    Command(&'static str, Json, Option<EditTarget>),
    /// Fill input `port` with these values; the field that asked, if one did.
    Fill(String, Vec<Value>, Option<String>),
    /// Choose a file for input `port`: into slot `n`, or added when `None`.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Choose(String, Option<usize>),
    Run,
    /// Use, copy, save or send on a result, as its card's results do.
    Result(HistoryIntent),
    /// Save each of a result's files: its output, its place there and its file's name.
    ExportAll(GenerationId, Vec<(Option<String>, Option<usize>, String)>),
    /// What the way its run stands offers.
    State(Act),
    Video(crate::video::VideoIntent),
    Audio(crate::audio::AudioIntent),
    /// Look at a picture in the viewer.
    View(super::viewer::Spot),
    /// Read all of a PDF.
    Read(nodecraft_types::AssetRef),
    /// Set up what plays video and sound.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Tools,
}

impl NodeCraftApp {
    /// Opens App mode on technique node `node` of the open canvas.
    pub(super) fn open_app_mode(&mut self, node: NodeId) {
        self.app_mode = Some(AppMode::new(self.canvas, node));
    }

    /// The one selected node, when it is a technique node.
    pub(super) fn selected_technique(&self) -> Option<NodeId> {
        let nodes = self.selection.nodes();
        let id = *nodes.first().filter(|_| nodes.len() == 1)?;
        let canvas = self.session.document().canvases().get(&self.canvas)?;
        canvas.nodes().get(&id).filter(|node| node.kind == nodecraft_nodes::technique::ID).map(|node| node.id)
    }

    /// The form, while it is open. `asked`: a question about files is over it and has the keys. True when it
    /// owns the frame.
    pub(super) fn app_overlay(&mut self, ui: &mut egui::Ui, asked: bool) -> bool {
        let owns = match self.app_mode.take() {
            Some(app) => {
                if !std::mem::replace(&mut self.on_form.open, true) {
                    // What plays on the canvas would go on with nothing in sight to stop it.
                    self.videos.stop();
                    self.audios.quiet();
                }
                self.app_frame(ui, app, asked)
            }
            None => false,
        };
        if self.app_mode.is_none() && std::mem::take(&mut self.on_form.open) {
            self.hush_stage();
            self.lower(ui.ctx(), false);
        }
        owns
    }

    fn app_frame(&mut self, ui: &mut egui::Ui, mut app: AppMode, asked: bool) -> bool {
        let revision = self.session.revision();
        let node = (app.canvas == self.canvas)
            .then(|| self.session.document().canvases().get(&self.canvas).and_then(|c| c.nodes().get(&app.node)))
            .flatten()
            .filter(|n| n.kind == nodecraft_nodes::technique::ID);
        let Some(node) = node else {
            // The node went (undo, another canvas): nothing left to show.
            return false;
        };
        let node = match app.seen.take().filter(|(at, _)| *at == revision) {
            Some((_, seen)) => seen,
            None => std::rc::Rc::new(node.clone()),
        };
        app.seen = Some((revision, std::rc::Rc::clone(&node)));
        if app.form.as_ref().is_none_or(|(r, _)| *r != revision) {
            let read = self.session.dispatch("app.form", &json!({"canvas": app.canvas, "id": app.node})).map_err(|e| e.message);
            match read.and_then(|v| serde_json::from_value::<Form>(v).map_err(|_| "The form can't be read.".to_owned())) {
                Ok(mut form) => {
                    // Priced as Run prices it: the node with whatever upstream is stale.
                    let quote = self
                        .session
                        .dispatch("run.quote", &json!({"canvas": app.canvas, "mode": super::generate::RunKind::Refresh.mode(), "nodes": [app.node]}));
                    form.price = quote.ok().as_ref().and_then(super::generate::Quote::read).map(|quote| quote.price());
                    app.form = Some((revision, form));
                }
                Err(message) => {
                    self.notice = self.notices.error(message);
                    return false;
                }
            }
        }
        let Some((_, form)) = app.form.take() else {
            return false;
        };
        let t = *self.theme.tokens();
        let ctx = ui.ctx().clone();
        // Files dropped while the form is open would land on the canvas behind it.
        ctx.input_mut(|i| {
            i.raw.dropped_files.clear();
            i.raw.hovered_files.clear();
        });
        #[cfg(not(target_arch = "wasm32"))]
        self.poll_app_file(&mut app, &form, &ctx);

        // The price dialog sits on top: its keys and the editor's undo keys are its own.
        let free = self.run_confirm.is_none() && !asked;
        let over = self.over_the_form(&ctx, free && !app.typing);
        let facts = super::card_states::Facts {
            runs: self.runs.as_ref(),
            states: &self.card_states,
            stale: self.stale_badges.as_ref(),
            masks: self.mask_badges.as_ref(),
            session: &self.session,
            live: &self.live,
            videos: &self.videos,
        };
        let said = facts.of(app.canvas, app.node, &t);
        if let Some(work) = super::card_states::told(&said) {
            // The form says it beside what puts it right.
            self.notices.told(((app.canvas, app.node), work), &mut self.notice);
        }
        let made = self.runs.as_ref().map(|runs| runs.made(app.canvas, app.node)).unwrap_or_default().to_vec();
        if app.stage.follow(&node, said.going.is_some()) {
            self.hush_stage();
        }
        if self.runs.as_ref().is_some_and(|runs| !runs.is_busy()) {
            // It was refused, or ended before it was seen.
            app.stage.await_run(false);
        }
        self.name_items(&mut app.stage, &node);
        let locked = self.locked(&node);
        let content = ctx.content_rect();
        let shown = self.shown(&ctx, &app.stage, &node, view::stage_room(content.size(), &t));
        let picture = self.runs.as_ref().and_then(|runs| runs.picture(app.canvas, app.node));
        let status = self.runs.as_ref().and_then(|runs| super::queue_panel::card_status(runs, app.canvas, app.node, &t));
        #[cfg(not(target_arch = "wasm32"))]
        let loading = app.loading.as_ref().map(|loading| loading.port().to_owned());
        #[cfg(target_arch = "wasm32")]
        let loading: Option<String> = None;

        let mut asks = Vec::new();
        let mut close = false;
        let shell = egui::Frame::NONE.fill(t.panel_fill);
        egui::Modal::new(layer().id).frame(shell).backdrop_color(t.canvas_bg).show(&ctx, |ui| {
            let media = results::Media { assets: self.session.assets(), previews: &mut self.previews, videos: &mut self.videos, gpu: self.mesh_gpu };
            let results = results::Results { node: &node, shown, said: &said, made: &made, picture, locked: locked.as_deref() };
            let mut view = view::View { app: &mut app, form: &form, media, results, loading: loading.as_deref(), status: status.as_ref(), t: &t };
            close |= view.window(ui, content.size(), &node.title, &mut asks);
        });
        if free && !over {
            close |= keys(ui, app.typing, &mut asks);
        }
        app.typing = crate::canvas::text_input_focused(&ctx) || egui::Popup::is_any_open(&ctx);
        app.form = Some((revision, form));
        for ask in asks {
            close |= matches!(ask, Ask::State(act) if act.on_canvas());
            if !self.app_ask(&ctx, &mut app, ask, &t) {
                break;
            }
        }
        if !close {
            self.draw_over_the_form(&ctx, &t);
            self.app_mode = Some(app);
        }
        true
    }

    /// A run of `nodes` was accepted: the form goes to what comes of it, if it is of its card.
    pub(super) fn form_awaits(&mut self, canvas: CanvasId, nodes: &[NodeId]) {
        if let Some(app) = self.app_mode.as_mut().filter(|app| app.canvas == canvas && nodes.contains(&app.node)) {
            app.stage.await_run(true);
        }
    }

    /// Applies one thing the form asked for. False when it failed, so nothing after it runs.
    fn app_ask(&mut self, ctx: &egui::Context, app: &mut AppMode, ask: Ask, t: &Tokens) -> bool {
        let (command, params, target) = match ask {
            Ask::Command(command, params, target) => (command, params, target),
            Ask::Fill(port, values, field) => return self.app_fill(app, &port, values, field),
            Ask::Choose(port, slot) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    app.loading = Some(files::Loading::start(&port, slot));
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = (port, slot);
                    self.notice = Some("Choosing a file works in the desktop app.".into());
                }
                return true;
            }
            Ask::Run => {
                self.hush_stage();
                return match self.request_runs(vec![app.node], super::generate::RunKind::Refresh) {
                    Ok(()) => true,
                    Err(error) => {
                        self.notice = self.notices.error(error.message);
                        false
                    }
                };
            }
            Ask::Result(HistoryIntent::Details { generation, port, item }) => {
                let was = self.details.open;
                self.open_details_of(app.node, generation, port.as_deref(), item);
                self.put_over(ctx, Over::Details, was);
                return true;
            }
            Ask::Result(intent) => match self.history_command(app.node, intent, t) {
                Some((command, params)) => (command, params, None),
                // It has begun by itself, or a notice says why not.
                None => return true,
            },
            Ask::ExportAll(generation, targets) => {
                self.start_export_all(app.canvas, app.node, generation, targets);
                return true;
            }
            Ask::State(act) => {
                self.act_on_state(ctx, app.node, act);
                return true;
            }
            Ask::Video(intent) => {
                self.videos.act(ctx, results::PLAYER, intent);
                return true;
            }
            Ask::Audio(intent) => {
                self.audios.act(ctx, results::PLAYER, intent);
                return true;
            }
            Ask::View(spot) => {
                self.view_picture(app.node, Some(spot), None);
                self.put_over(ctx, Over::Viewer, false);
                return true;
            }
            Ask::Read(asset) => {
                self.reader = Some(super::reader::Reader::of_result(app.node, asset));
                self.put_over(ctx, Over::Reader, false);
                return true;
            }
            Ask::Tools => {
                let was = std::mem::replace(&mut self.settings.open, true);
                self.put_over(ctx, Over::Settings, was);
                return true;
            }
        };
        self.app_dispatch(app, command, &params, target)
    }

    /// Fills input `port`, for the field that asked, if one did.
    fn app_fill(&mut self, app: &mut AppMode, port: &str, values: Vec<Value>, field: Option<String>) -> bool {
        match fill(app, port, values) {
            Ok(params) => self.app_dispatch(app, "app.input_set", &params, field.map(EditTarget::Parameter)),
            Err(message) => {
                self.notice = self.notices.error(message);
                false
            }
        }
    }

    fn app_dispatch(&mut self, app: &mut AppMode, command: &str, params: &Json, target: Option<EditTarget>) -> bool {
        if let Some(why) = self.step_needs_asking(command) {
            self.notice = self.notices.warning(why);
            return false;
        }
        match self.session.dispatch(command, params) {
            Ok(_) => {
                self.notice = None;
                if let Some(target) = target {
                    app.editor.accepted(&target);
                }
                true
            }
            Err(error) => {
                if let Some(target) = target {
                    app.editor.failed(target, error.message.clone());
                }
                self.notice = self.notices.error(error.message);
                false
            }
        }
    }

    /// Puts a chosen file into input `port` of the open form, as if read from disk.
    #[cfg(test)]
    pub(super) fn app_file_chosen(&mut self, port: &str, slot: Option<usize>, name: &str, bytes: &[u8]) {
        let Some(mut app) = self.app_mode.take() else {
            return;
        };
        if let Some((revision, form)) = app.form.take() {
            self.app_fill_file(&mut app, &form, port, slot, name, bytes);
            app.form = Some((revision, form));
        }
        self.app_mode = Some(app);
    }

    #[cfg(not(target_arch = "wasm32"))]
    /// Stores a chosen file as an asset and fills input `port` with it (`app.input_set`), into
    /// slot `slot` or added after the others.
    fn app_fill_file(&mut self, app: &mut AppMode, form: &Form, port: &str, slot: Option<usize>, name: &str, bytes: &[u8]) {
        self.app_fill_probed_file(app, form, port, slot, &nodecraft_engine::import::Incoming { name, bytes }, None);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn app_fill_probed_file(
        &mut self,
        app: &mut AppMode,
        form: &Form,
        port: &str,
        slot: Option<usize>,
        file: &nodecraft_engine::import::Incoming<'_>,
        movie: Option<&nodecraft_engine::import::ProbedMovie>,
    ) {
        let Some(input) = form.inputs.iter().find(|i| i.port == port) else {
            return;
        };
        let filled = if input.feed == "form" { input.values.clone() } else { Vec::new() };
        let many = input.port_type.many;
        match nodecraft_engine::import::import_media_with_movie(&mut self.session, file, movie) {
            Ok(asset) => {
                self.app_fill(app, port, placed(filled, many, slot, Value::Media(asset)), None);
            }
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }
}

/// `values` with `value` in slot `slot` (or added): the only value when the input takes one.
fn placed(mut values: Vec<Value>, many: bool, slot: Option<usize>, value: Value) -> Vec<Value> {
    if !many {
        return vec![value];
    }
    match slot.and_then(|n| values.get_mut(n)) {
        Some(at) => *at = value,
        None => values.push(value),
    }
    values
}

/// `app.input_set` for input `port`, under a fresh seed for any source it adds.
fn fill(app: &AppMode, port: &str, values: Vec<Value>) -> Result<Json, String> {
    let seed = crate::ids::random_id(|_| false).map(NodeId::from_bytes).map_err(|error| error.message)?;
    Ok(json!({"canvas": app.canvas, "id": app.node, "port": port, "seed": seed, "values": values}))
}

/// The editor key of slot `n` of input `port`; never a parameter's name, which has no colon.
fn fill_key(port: &str, n: usize) -> String {
    format!("input:{port}:{n}")
}

/// The layer the form is in.
fn layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Foreground, egui::Id::new("app_mode"))
}

/// Undo and redo as on the canvas, and Escape to close; not while a field has focus. `typing`:
/// one had it last frame, or a menu was open, so an Escape now only leaves that.
fn keys(ui: &egui::Ui, typing: bool, asks: &mut Vec<Ask>) -> bool {
    if typing && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        return false;
    }
    if crate::canvas::text_input_focused(ui.ctx()) {
        return false;
    }
    ui.input_mut(|i| {
        for (id, shortcut) in [("edit.redo", "Command+Shift+Z"), ("edit.redo", "Command+Y"), ("edit.undo", "Command+Z")] {
            if super::consume_shortcut(i, shortcut) {
                asks.push(Ask::Command(id, json!({}), None));
            }
        }
        i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
    })
}

#[cfg(not(target_arch = "wasm32"))]
mod files;
mod over;
mod results;
mod view;
pub(super) use over::{OnForm, Over};
pub(super) use results::PLAYER;
pub(super) use view::{band, line, margins, notices};
