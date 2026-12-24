//! App mode (#95): a technique node shown as a simple form. Its exposed inputs are filled from
//! fields and chosen files, its exposed parameters are set, it runs through the same price
//! confirmation as the canvas, and its results are browsed in a gallery. The form is
//! `app.form`; every change is a command (`app.input_set`, `node.param_set`, `history.*`), so
//! each is one undo step and the canvas shows the same graph.
use super::NodeCraftApp;
use crate::card::{EditTarget, EditorState};
use crate::theme::Tokens;
use nodecraft_graph::Generation;
use nodecraft_types::{CanvasId, GenerationId, NodeId, ParamSpec, PortType, Value};
use serde::Deserialize;
use serde_json::{Value as Json, json};

pub(super) struct AppMode {
    canvas: CanvasId,
    pub(super) node: NodeId,
    /// `app.form` as of a document revision.
    form: Option<(u64, Form)>,
    pub(super) editor: EditorState,
    /// A field had focus, or a menu was open, last frame. egui drops a field's focus on Escape
    /// before the frame runs, so this is what says the key was the field's (see the Layer
    /// Editor's `typing`).
    typing: bool,
    #[cfg(not(target_arch = "wasm32"))]
    loading: Option<files::Loading>,
}

impl AppMode {
    pub(super) fn new(canvas: CanvasId, node: NodeId) -> Self {
        Self {
            canvas,
            node,
            form: None,
            editor: EditorState::default(),
            typing: false,
            #[cfg(not(target_arch = "wasm32"))]
            loading: None,
        }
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
    History(GenerationId, bool),
    /// Save a result's first output (item `item` of a list) to a file named like `name`.
    Export(GenerationId, Option<usize>, String),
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

    /// The form, while it is open. True when it owns the frame.
    pub(super) fn app_overlay(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(mut app) = self.app_mode.take() else {
            return false;
        };
        let node = (app.canvas == self.canvas)
            .then(|| self.session.document().canvases().get(&self.canvas).and_then(|c| c.nodes().get(&app.node)))
            .flatten()
            .filter(|n| n.kind == nodecraft_nodes::technique::ID)
            .cloned();
        let Some(node) = node else {
            // The node went (undo, another canvas): nothing left to show.
            return false;
        };
        let revision = self.session.revision();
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

        let edge = t.app_thumbnail * ctx.pixels_per_point();
        let mut thumbnails = std::collections::HashMap::new();
        let shown = form.inputs.iter().flat_map(Input::shown);
        let results = node.history.iter().rev().filter_map(|g| first_output(g).cloned());
        for value in shown.chain(results) {
            if let Value::Media(asset) = value
                && (asset.mime.essence().starts_with("image/") || asset.mime.essence() == "application/pdf")
            {
                let assets = self.session.assets();
                let preview = self.previews.request_asset(&ctx, asset.hash, edge, || assets.preview_read(&asset));
                thumbnails.insert(asset.hash, preview);
            }
        }
        let status = self.runs.as_ref().and_then(|runs| super::queue_panel::card_status(runs, app.canvas, app.node, &t));
        #[cfg(not(target_arch = "wasm32"))]
        let loading = app.loading.as_ref().map(|loading| loading.port().to_owned());
        #[cfg(target_arch = "wasm32")]
        let loading: Option<String> = None;

        let mut asks = Vec::new();
        let mut close = false;
        let content = ctx.content_rect();
        let shell = egui::Frame::NONE.fill(t.panel_fill);
        egui::Modal::new(egui::Id::new("app_mode")).frame(shell).backdrop_color(t.canvas_bg).show(&ctx, |ui| {
            let mut view = view::View { app: &mut app, form: &form, thumbnails: &thumbnails, loading: loading.as_deref(), status: status.as_ref(), t: &t };
            close |= view.window(ui, content.size(), &node.title, (&node.history, node.active), &mut asks);
        });
        // The price dialog sits on top: its Escape and the editor's undo keys are its own.
        if self.run_confirm.is_none() {
            close |= keys(ui, app.typing, &mut asks);
        }
        app.typing = crate::canvas::text_input_focused(&ctx) || egui::Popup::is_any_open(&ctx);
        app.form = Some((revision, form));
        for ask in asks {
            if !self.app_ask(&mut app, ask, &t) {
                break;
            }
        }
        if !close {
            self.app_mode = Some(app);
        }
        true
    }

    /// Applies one thing the form asked for. False when it failed, so nothing after it runs.
    fn app_ask(&mut self, app: &mut AppMode, ask: Ask, t: &Tokens) -> bool {
        let (command, params, target) = match ask {
            Ask::Command(command, params, target) => (command, params, target),
            Ask::Fill(port, values, field) => match fill(app, &port, values) {
                Ok(params) => ("app.input_set", params, field.map(EditTarget::Parameter)),
                Err(message) => {
                    self.notice = self.notices.error(message);
                    return false;
                }
            },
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
                return match self.request_runs(vec![app.node], super::generate::RunKind::Refresh) {
                    Ok(()) => true,
                    Err(error) => {
                        self.notice = self.notices.error(error.message);
                        false
                    }
                };
            }
            Ask::History(generation, extract) => {
                let intent =
                    if extract { super::HistoryIntent::Extract { generation, port: None, item: None } } else { super::HistoryIntent::Select(generation) };
                match self.history_command(app.node, intent, t) {
                    Some((command, params)) => (command, params, None),
                    None => return false,
                }
            }
            Ask::Export(generation, item, name) => {
                self.start_export(app.canvas, app.node, generation, None, item, &name);
                return true;
            }
        };
        if let Some(why) = self.step_needs_asking(command) {
            self.notice = self.notices.warning(why);
            return false;
        }
        match self.session.dispatch(command, &params) {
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

    /// Stores a chosen file as an asset and fills input `port` with it (`app.input_set`), into
    /// slot `slot` or added after the others.
    fn app_fill_file(&mut self, app: &mut AppMode, form: &Form, port: &str, slot: Option<usize>, name: &str, bytes: &[u8]) {
        self.app_fill_probed_file(app, form, port, slot, &nodecraft_engine::import::Incoming { name, bytes }, None);
    }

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
        let t = *self.theme.tokens();
        match nodecraft_engine::import::import_media_with_movie(&mut self.session, file, movie) {
            Ok(asset) => {
                self.app_ask(app, Ask::Fill(port.to_owned(), placed(filled, many, slot, Value::Media(asset)), None), &t);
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

/// A result's first output, or the first item of a list.
fn first_output(generation: &Generation) -> Option<&Value> {
    match generation.outputs.first()? {
        Value::List(items) => items.first(),
        value => Some(value),
    }
}

/// The media a result's first output exports (item `Some(0)` of a list), and its file name.
fn exportable(generation: &Generation) -> Result<Option<(Option<usize>, String)>, nodecraft_types::Error> {
    let Some(value) = generation.outputs.first() else { return Ok(None) };
    let mut first = None;
    for leaf in nodecraft_engine::export_leaves::iter(value, !generation.items.is_empty(), &mut Default::default()) {
        let leaf = leaf?;
        if let Value::Media(asset) = leaf.value
            && first.is_none()
        {
            first = Some((leaf.item, crate::history::suggested_name(asset.mime.essence())));
        }
    }
    Ok(first)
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
mod view;
pub(super) use view::{band, line, margins, notices};
