//! Batch Generate sheets (#163): a sheet canvas opens as a table, one row per Generate card, and
//! the "Sheets" panel switches between the project's canvases and makes new sheets. Every edit
//! dispatches a `sheet.*` or node command; running rows quotes them first like Generate does.
use super::*;
use crate::controls;
use crate::icons::Icon;
use crate::stock::StockChoice as _;
use nodecraft_types::GenerationId;
use serde_json::Value as Json;

/// The most characters of a title, model or reason shown on one line.
const LINE_CHARS: usize = 80;

/// The sheet view's own state: which panel is open, the new sheet's title, and unsaved prompts.
#[derive(Default)]
pub(super) struct SheetView {
    /// The canvas and sheets panel is open.
    pub(super) open: bool,
    /// The title typed for a new sheet.
    title: String,
    /// Prompts being edited, by row, committed when the field loses focus.
    drafts: BTreeMap<NodeId, String>,
    /// The last `sheet.rows` result, with the canvas and revision it describes.
    rows: Option<(CanvasId, u64, Arc<Rows>)>,
    /// The open canvas, when it was last seen in the document.
    present: Option<CanvasId>,
    /// Only rows whose prompt holds this text are shown (ignoring case).
    pub(super) filter: String,
    /// Only rows in this state are shown.
    pub(super) status: StatusFilter,
    /// The template being expanded into rows, while its panel is open.
    pub(super) template: Option<TemplateDraft>,
    /// Whether the rows show as the table or as a grid of their results.
    pub(super) mode: ViewMode,
    /// The plain canvas open before the sheet: where results are sent unless one is picked.
    pub(super) last_plain: Option<CanvasId>,
    /// The plain canvas picked to send results to.
    pub(super) target: Option<CanvasId>,
    /// The open sheet's image sources an image variable can list, with the canvas and revision
    /// they were read at.
    sources: Option<(CanvasId, u64, Sources)>,
    /// The row settings panel is open for the selected rows.
    pub(super) settings: bool,
    /// The sheet's new name while it is being renamed.
    pub(super) renaming: Option<String>,
}

/// Image sources on a sheet with their titles, top to bottom.
type Sources = Arc<Vec<(NodeId, String)>>;

/// Most rows one export takes: the workflow-result save's limit on nodes (#966).
pub(super) const MAX_EXPORT_ROWS: usize = 256;

/// What the Export button offers: its label, the rows it saves, and why it can't, if it can't.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct ExportChoice {
    pub(super) label: String,
    pub(super) rows: Vec<NodeId>,
    pub(super) problem: Option<String>,
}

/// The selected rows with a result when there are any, else every row with one (`done`, top to
/// bottom), refused past [`MAX_EXPORT_ROWS`].
pub(super) fn export_choice(chosen: Vec<NodeId>, done: Vec<NodeId>) -> ExportChoice {
    let (label, rows) = if chosen.is_empty() { ("Export all".to_owned(), done) } else { (format!("Export {}", chosen.len()), chosen) };
    let problem = if rows.is_empty() {
        Some("No row has a result to export yet".to_owned())
    } else if rows.len() > MAX_EXPORT_ROWS {
        Some(format!("One export saves at most {MAX_EXPORT_ROWS} rows; select fewer (the filter's Select shown helps)"))
    } else {
        None
    };
    ExportChoice { label, rows, problem }
}

/// How the sheet shows its rows: the table of cells, or a grid of their results to review.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ViewMode {
    #[default]
    Table,
    Grid,
}

/// Which rows the table shows by their state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum StatusFilter {
    #[default]
    All,
    NotRun,
    Running,
    Done,
    OutOfDate,
    Partial,
    Failed,
    /// A paid result is held for a decision (#369): place or discard it in the queue panel.
    Held,
    Cancelled,
}

impl StatusFilter {
    const ALL: [Self; 9] = [Self::All, Self::NotRun, Self::Running, Self::Done, Self::OutOfDate, Self::Partial, Self::Failed, Self::Held, Self::Cancelled];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All statuses",
            Self::NotRun => "Not run",
            Self::Running => "Running",
            Self::Done => "Done",
            Self::OutOfDate => "Out of date",
            Self::Partial => "Partial",
            Self::Failed => "Failed",
            Self::Held => "Held",
            Self::Cancelled => "Cancelled",
        }
    }
}

/// A prompt template with its variables, expanded by `sheet.expand`.
pub(super) struct TemplateDraft {
    pub(super) text: String,
    pub(super) variables: Vec<VariableDraft>,
    pub(super) copies: u32,
    /// The seed the expansion's ids derive from: the preview and the expansion use the same one.
    seed: NodeId,
    /// The last dry run: the params it was for, and its result or error.
    preview: Option<(u64, String, Result<Json, String>)>,
}

impl TemplateDraft {
    fn new(text: String, seed: NodeId) -> Self {
        Self { text, variables: vec![VariableDraft::default()], copies: 1, seed, preview: None }
    }

    /// The `sheet.expand` params this draft stands for. Blank lines are not values; a variable
    /// with no name and no values is left out.
    fn params(&self, canvas: CanvasId) -> Json {
        let variables: Vec<Json> = self
            .variables
            .iter()
            .filter(|variable| !variable.is_blank())
            .map(|variable| match &variable.images {
                Some(images) => json!({"name": variable.name.trim(), "images": images}),
                None => {
                    let mut values: Vec<&str> = variable.values.lines().map(str::trim).filter(|value| !value.is_empty()).collect();
                    if variable.empty {
                        values.push("");
                    }
                    json!({"name": variable.name.trim(), "text": values})
                }
            })
            .collect();
        json!({"canvas": canvas, "seed": self.seed, "template": self.text, "variables": variables, "copies": self.copies})
    }
}

/// One variable of a template being written.
#[derive(Default)]
pub(super) struct VariableDraft {
    pub(super) name: String,
    /// A text variable's values, one per line.
    pub(super) values: String,
    /// A text variable also has the empty value, which inserts nothing.
    pub(super) empty: bool,
    /// An image variable's image sources on the sheet, in the sheet's order; `None` for text.
    pub(super) images: Option<Vec<NodeId>>,
}

impl VariableDraft {
    /// Nothing typed or chosen: left out of the expansion.
    fn is_blank(&self) -> bool {
        self.name.trim().is_empty() && self.values.trim().is_empty() && !self.empty && self.images.as_ref().is_none_or(Vec::is_empty)
    }
}

/// One `sheet.rows` result, read into what the table shows.
#[derive(Clone, Debug, Default)]
struct Rows {
    rows: Vec<Row>,
    error: Option<String>,
}

#[derive(Clone, Debug)]
struct Row {
    id: NodeId,
    model: String,
    prompt: String,
    /// The prompt lowercased for the filter, once per document revision rather than per frame.
    folded: String,
    /// The references' titles, read once per document revision.
    references: String,
    result: String,
    stale: bool,
    /// The active result, how many results the row's history holds and the active one's place
    /// in it (1 is the oldest).
    generation: Option<GenerationId>,
    results: usize,
    position: Option<usize>,
    /// What the grid shows of the active result: its first image, or the start of its text.
    preview: Preview,
    /// The row's aspect-ratio setting, when its model's parameter contract has one (#162).
    aspect: Option<Aspect>,
    /// Something is wired into the row.
    wired: bool,
    /// Why no mode of the row's model takes what is wired into it.
    problem: Option<String>,
}

/// A row's aspect-ratio parameter, found by its meaning in the model's contract rather than by
/// name, with its choices and the value it has now.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Aspect {
    pub(super) name: String,
    pub(super) options: Vec<(String, String)>,
    pub(super) current: String,
    /// The schema default, shown while the row sets none.
    pub(super) default: String,
}

impl Aspect {
    /// This model's aspect setting as `node` has it.
    fn of(&self, node: &Node) -> Self {
        let current = match node.params.get(&self.name) {
            Some(Value::Text(value)) => value.clone(),
            _ => self.default.clone(),
        };
        Self { current, ..self.clone() }
    }
}

/// What a grid tile shows of a row's active result.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Preview {
    #[default]
    Nothing,
    Image(nodecraft_types::AssetRef),
    Text(String),
}

impl Rows {
    fn read(value: &Json, label: impl Fn(&[(NodeId, bool)]) -> String) -> Self {
        let rows = value.get("rows").and_then(Json::as_array).into_iter().flatten().filter_map(|row| Row::read(row, &label)).collect();
        Self { rows, error: None }
    }
}

impl Row {
    fn read(value: &Json, label: impl Fn(&[(NodeId, bool)]) -> String) -> Option<Self> {
        let text = |key: &str| value.get(key).and_then(Json::as_str).unwrap_or_default().to_owned();
        let references: Vec<(NodeId, bool)> = value
            .get("references")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(|wire| {
                let node = serde_json::from_value(wire.get("node")?.clone()).ok()?;
                Some((node, wire.get("shared").and_then(Json::as_bool).unwrap_or(false)))
            })
            .collect();
        Some(Self {
            id: serde_json::from_value(value.get("id")?.clone()).ok()?,
            model: text("model"),
            prompt: text("prompt"),
            folded: text("prompt").to_lowercase(),
            references: label(&references),
            result: text("result"),
            stale: value.get("stale").and_then(Json::as_bool).unwrap_or(false),
            generation: value.get("generation").and_then(|id| serde_json::from_value(id.clone()).ok()),
            results: value.get("results").and_then(Json::as_u64).and_then(|n| usize::try_from(n).ok()).unwrap_or(0),
            position: value.get("position").and_then(Json::as_u64).and_then(|n| usize::try_from(n).ok()),
            preview: Preview::Nothing,
            aspect: None,
            wired: !references.is_empty(),
            problem: None,
        })
    }
}

/// The canvas a project opens on: its first plain canvas, or its first sheet if it has no other.
/// A published technique is never opened as a working canvas.
pub(super) fn home_canvas(project: &Project) -> Option<CanvasId> {
    let canvases = project.canvases();
    let first = |kind| canvases.values().find(|canvas| canvas.kind() == kind);
    first(nodecraft_graph::CanvasKind::Canvas).or_else(|| first(nodecraft_graph::CanvasKind::Sheet)).map(|canvas| canvas.id())
}

/// What a click asked for, applied after the frame is drawn.
enum Action {
    Open(CanvasId),
    Create(String),
    Add,
    Duplicate(Vec<NodeId>),
    Remove(Vec<NodeId>),
    Move(NodeId, usize),
    Prompt(CanvasId, NodeId, String),
    Run(Vec<NodeId>),
    /// Opens the template panel, or closes it.
    Template,
    Expand(Json),
    Select(Vec<NodeId>),
    /// Selects the row, or unselects it.
    Toggle(NodeId),
    /// Places these rows' results on the home canvas (`sheet.place`).
    Place(Vec<NodeId>),
    /// Asks for a folder and saves these rows' results into it.
    Export(Vec<NodeId>),
    /// Makes the row's newer (true) or older result active.
    Step(NodeId, bool),
    /// Opens the model picker for these rows.
    Model(Vec<NodeId>),
    /// Sets one row's parameter.
    Param(NodeId, String, Value),
    /// Wires the reference into these rows, or every row (a shared reference).
    Wire(NodeId, Option<Vec<NodeId>>),
    /// Unwires the reference from these rows, or every row.
    Unwire(NodeId, Option<Vec<NodeId>>),
    /// Runs again the rows whose last run failed or left a partial result.
    Retry(Vec<NodeId>),
    /// Cancels these rows' queued and running jobs.
    Cancel(Vec<NodeId>),
    /// Renames the sheet.
    Rename(String),
}

impl NodeCraftApp {
    /// Whether the open canvas is a sheet, which draws as a table.
    pub(super) fn on_sheet(&self) -> bool {
        self.session.document().canvases().get(&self.canvas).is_some_and(|canvas| canvas.kind() == nodecraft_graph::CanvasKind::Sheet)
    }

    /// Opens `canvas`, leaving the old one's selection, editors, drafts and menus behind.
    pub(super) fn open_canvas(&mut self, canvas: CanvasId) {
        if canvas == self.canvas {
            return;
        }
        if self.session.document().canvases().get(&self.canvas).is_some_and(|open| open.kind() == nodecraft_graph::CanvasKind::Canvas) {
            self.sheet.last_plain = Some(self.canvas);
        }
        self.sheet.target = None;
        self.canvas = canvas;
        // Like a menu, the panel closes once it has done its job.
        self.sheet.open = false;
        self.selection.clear();
        self.editors.clear();
        self.sheet.drafts.clear();
        self.sheet.template = None;
        self.sheet.filter.clear();
        self.sheet.status = StatusFilter::All;
        self.sheet.mode = ViewMode::Table;
        self.sheet.settings = false;
        self.sheet.renaming = None;
        self.palette = None;
        self.turn_into = None;
        self.centred = false;
    }

    /// Goes back to the project's home canvas when the open one is removed, as by undoing the
    /// `sheet.create` that made it.
    pub(super) fn keep_canvas(&mut self) {
        let document = self.session.document();
        if document.canvases().contains_key(&self.canvas) {
            self.sheet.present = Some(self.canvas);
        } else if self.sheet.present == Some(self.canvas)
            && let Some(home) = home_canvas(document)
        {
            self.open_canvas(home);
        }
    }

    /// Whether row `id` has a prompt typed but not yet committed.
    pub(super) fn sheet_draft_pending(&self, id: NodeId) -> bool {
        self.sheet.drafts.get(&id).is_some_and(|draft| self.committed_prompt(id) != Some(draft.as_str()))
    }

    /// Whether any row has a prompt typed but not yet committed.
    pub(super) fn sheet_drafts_pending(&self) -> bool {
        self.sheet.drafts.keys().any(|id| self.sheet_draft_pending(*id))
    }

    fn committed_prompt(&self, id: NodeId) -> Option<&str> {
        let node = self.session.document().canvases().get(&self.canvas)?.nodes().get(&id)?;
        match node.params.get("prompt") {
            Some(Value::Text(text)) => Some(text),
            _ => Some(""),
        }
    }

    /// Commits every typed prompt, so saving or opening keeps it; false, with the error shown, if
    /// one could not be.
    fn commit_sheet_drafts(&mut self) -> bool {
        let drafts = std::mem::take(&mut self.sheet.drafts);
        let canvas = self.canvas;
        let changed: Vec<(NodeId, String)> =
            drafts.into_iter().filter(|(id, draft)| self.committed_prompt(*id).is_some_and(|prompt| prompt != draft)).collect();
        changed.into_iter().all(|(id, text)| self.sheet_action(Action::Prompt(canvas, id, text)))
    }

    /// A frame on a sheet: the table and the floating controls, without the node graph's input.
    pub(super) fn sheet_frame(&mut self, ui: &mut egui::Ui, viewport: Rect, blocked: bool) {
        let t = self.theme.tokens();
        // Taken before the table reads the keys, as on a canvas (#1116).
        self.tool_escape = self.take_sheet_escape(ui.ctx(), blocked);
        if !blocked {
            self.sheet_keys(ui);
        }
        self.keep_canvas();
        if !self.on_sheet() {
            // An undo took the sheet away; the next frame draws the canvas it went back to.
            ui.ctx().request_repaint();
            return;
        }
        self.shell(ui);
        self.sheet_table(ui, viewport, t, blocked);
        self.sheet_settings(ui, !blocked, t);
        self.bulk.finish_frame(ui.ctx());
        // Files dropped onto a sheet become sources on it, to wire into rows as references.
        self.poll_drop(ui, t);
        if !blocked {
            self.drop_files(ui, viewport, t);
        }
        self.show_notices(ui, t);
        #[cfg(not(target_arch = "wasm32"))]
        self.show_update_banner(ui, t);
        self.text_focused = canvas::text_input_focused(ui.ctx());
        self.last_text_focus = self.text_focused.then(|| ui.ctx().memory(|m| m.focused())).flatten();
        self.arrange_dock(ui.ctx());
        self.publish_floating_bounds(ui.ctx());
        self.shared_panels(ui.ctx(), t);
        self.dock_drawn(ui.ctx());
    }

    /// The document keys a sheet keeps: save and open, and undo and redo outside a text field.
    fn sheet_keys(&mut self, ui: &mut egui::Ui) {
        let (save_as, save, open) =
            ui.input_mut(|i| (consume_shortcut(i, "Command+Shift+S"), consume_shortcut(i, "Command+S"), consume_shortcut(i, "Command+O")));
        if (save || save_as || open) && self.commit_sheet_drafts() {
            self.notice = self.file_shortcut(ui.ctx(), save, save_as);
        }
        if canvas::text_input_focused(ui.ctx()) {
            return;
        }
        let command = ui.input_mut(|input| {
            self.session.registry().specs().filter(|spec| matches!(spec.id, "edit.undo" | "edit.redo")).find_map(|spec| {
                spec.shortcut.into_iter().chain(spec.alternate_shortcuts.iter().copied()).any(|shortcut| consume_shortcut(input, shortcut)).then_some(spec.id)
            })
        });
        if let Some(command) = command {
            // "Nothing to undo" is the engine refusing with a conflict: a state, not a fault.
            self.notice = self.session.dispatch(command, &json!({})).err().and_then(|error| {
                let kind = if error.kind == ErrorKind::Conflict { NoticeKind::Warning } else { NoticeKind::Error };
                self.notices.notify(kind, error.message)
            });
        }
    }

    /// The panel listing the project's canvases and sheets, with a field to make a new sheet.
    pub(super) fn sheets_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        if !self.sheet.open {
            return;
        }
        let canvases: Vec<(CanvasId, String, bool, usize)> = self
            .session
            .document()
            .canvases()
            .values()
            .filter(|canvas| canvas.kind() != nodecraft_graph::CanvasKind::Technique)
            .map(|canvas| {
                let sheet = canvas.kind() == nodecraft_graph::CanvasKind::Sheet;
                let title = if canvas.title().trim().is_empty() { if sheet { "Untitled sheet" } else { "Canvas" }.to_owned() } else { line(canvas.title()) };
                (canvas.id(), title, sheet, canvas.nodes().len())
            })
            .collect();
        let mut open = true;
        let mut action = None;
        let width = t.side_panel_width.min(crate::floating::body_width(ctx, t));
        let panel = crate::floating::panel(ctx, "Sheets", egui::Id::new("nodecraft.sheets"), crate::floating::Home::RightTop, t);
        panel.open(&mut open).default_width(width).show(ctx, |ui| {
            let why_not = self.sheet.title.trim().is_empty().then_some("Type a title first");
            let mut made = false;
            // As tall as the field: its label, the gap below that and its line.
            let label = crate::type_roles::Role::Label.line_height() + t.space_xs;
            let row = Vec2::new(ui.available_width(), label + t.control_height);
            ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Max), |ui| {
                ui.spacing_mut().item_spacing.x = t.space_s;
                made = controls::button("New sheet").enabled(why_not).show(ui, t).clicked();
                let field = controls::Field { label: "Title", empty: Some("New sheet"), ..Default::default() }.text(ui, t, &mut self.sheet.title);
                made |= field.lost_focus() && why_not.is_none() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
            if made {
                action = Some(Action::Create(self.sheet.title.trim().to_owned()));
            }
            controls::section_head(ui, t, "This project", "");
            ui.spacing_mut().item_spacing.y = 0.0;
            for (id, title, sheet, count) in &canvases {
                let (icon, kind, one, say) =
                    if *sheet { (Icon::Table, "Sheet", "row", format!("{title} (sheet)")) } else { (Icon::Apps, "Canvas", "card", title.clone()) };
                let hint = format!("{kind} · {count} {one}{}", if *count == 1 { "" } else { "s" });
                let tile = controls::Tile::Kind(icon, t.text_muted);
                let row = controls::ChoiceRow { tile, name: title, say: Some(&say), hint: &hint, lit: *id == self.canvas, ..Default::default() };
                if row.show(ui, t).clicked() {
                    action = Some(Action::Open(*id));
                }
            }
        });
        self.sheet.open = open;
        if let Some(action) = action {
            self.sheet_action(action);
        }
    }

    /// Where the sheet is: beside the rail and below the bars, clear of the window's edges.
    pub(super) fn sheet_area(&self, viewport: Rect, t: &Tokens) -> Rect {
        let frame = self.shell_frame();
        frame.content.intersect(viewport.shrink(frame.room.margin(t)))
    }

    /// The open sheet, drawn over the whole viewport in place of the node graph: one row of tools, and
    /// below it the rows or their results. Only the rows in view are laid out, so a full sheet costs
    /// what a screenful does.
    pub(super) fn sheet_table(&mut self, ui: &mut egui::Ui, viewport: Rect, t: &Tokens, blocked: bool) {
        ui.painter().rect_filled(viewport, 0.0, t.canvas_bg);
        let area = self.sheet_area(viewport, t);
        if !area.is_positive() {
            return;
        }
        let rows = self.sheet_rows();
        let title = self.session.document().canvases().get(&self.canvas).map(|canvas| line(canvas.title())).unwrap_or_default();
        let mut actions = Vec::new();
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            crate::stock::live_ui(ui, !blocked, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let shown = self.shown_rows(&rows);
                self.sheet_header(ui, t, &rows, &title, &shown, &mut actions);
                ui.add_space(t.space_s);
                // The rows end where the settings of the selected ones begin, when that leaves them room.
                let panel = t.side_panel_width + t.space_s;
                let settings = self.sheet.settings && !self.selection.nodes().is_empty();
                let beside = settings && area.width() - panel >= t.sheet_column_width * 6.0;
                let place = Rect::from_min_max(ui.cursor().min, area.max - Vec2::new(if beside { panel } else { 0.0 }, 0.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(place), |ui| self.sheet_body(ui, t, &rows, &shown, &mut actions));
            });
        });
        // Prompts first, so that one committed by clicking Run is in that run; one that fails stops the
        // rest. A prompt is committed even while a dialog holds the input: the dialog opening is what
        // took its field's focus, and dropping it would lose what was typed.
        actions.sort_by_key(|action| !matches!(action, Action::Prompt(..)));
        for action in actions {
            if blocked && !matches!(action, Action::Prompt(..)) {
                continue;
            }
            if !self.sheet_action(action) {
                break;
            }
        }
    }

    /// What is below the tools: a template being written, and the rows as a table or as their results.
    fn sheet_body(&mut self, ui: &mut egui::Ui, t: &Tokens, rows: &Rows, shown: &[usize], actions: &mut Vec<Action>) {
        if self.sheet.template.is_some() {
            let alone = template::table_room(ui.available_height(), t).is_none();
            self.template_panel(ui, t, rows.rows.len(), actions);
            if alone {
                return;
            }
            ui.add_space(t.space_s);
        }
        if let Some(error) = &rows.error {
            crate::feedback::inline_error(ui, t, error);
        }
        if rows.rows.is_empty() {
            if self.sheet.template.is_none() {
                self.sheet_empty(ui, t, actions);
            }
        } else if self.sheet.mode == ViewMode::Grid {
            self.sheet_grid(ui, t, rows, shown, actions);
        } else {
            self.sheet_rows_table(ui, t, rows, shown, actions);
        }
    }

    /// The indices of the rows the filter shows, top to bottom.
    fn shown_rows(&self, rows: &Rows) -> Vec<usize> {
        let needle = self.sheet.filter.trim().to_lowercase();
        rows.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| needle.is_empty() || row.folded.contains(&needle))
            .filter(|(_, row)| self.sheet.status == StatusFilter::All || self.row_state(row) == self.sheet.status)
            .map(|(index, _)| index)
            .collect()
    }

    /// The state the status filter sorts `row` by: a live run first, then its last failure, then
    /// its result. A failure is forgotten when the row's next run starts, is recorded, cancelled
    /// or placed (`Runs::tick`), so a later success is never filtered as failed.
    fn row_state(&self, row: &Row) -> StatusFilter {
        if let Some(runs) = &self.runs {
            // Map lookups only: this runs for every row each frame while a filter is on.
            let card = runs.card(self.canvas, row.id);
            if card.live {
                return StatusFilter::Running;
            }
            if card.held {
                return StatusFilter::Held;
            }
            if runs.failure(self.canvas, row.id).is_some() {
                return StatusFilter::Failed;
            }
            if card.cancelled {
                return StatusFilter::Cancelled;
            }
        }
        match row.result.as_str() {
            "complete" if row.stale => StatusFilter::OutOfDate,
            "complete" => StatusFilter::Done,
            "partial" => StatusFilter::Partial,
            _ => StatusFilter::NotRun,
        }
    }

    /// Opens the template panel on the last row's prompt, or closes it.
    fn toggle_template(&mut self) -> Result<(), Error> {
        if self.sheet.template.take().is_some() {
            return Ok(());
        }
        let text = self.sheet_rows().rows.last().map(|row| row.prompt.clone()).unwrap_or_default();
        self.sheet.template = Some(TemplateDraft::new(text, self.sheet_seed()?));
        Ok(())
    }

    /// The image sources on the open sheet that aren't rows, top to bottom, with their titles:
    /// what an image variable can list.
    fn image_sources(&mut self, revision: u64) -> Sources {
        if let Some((canvas, seen, sources)) = &self.sheet.sources
            && *canvas == self.canvas
            && *seen == revision
        {
            return Arc::clone(sources);
        }
        let sources = Arc::new(self.read_image_sources());
        self.sheet.sources = Some((self.canvas, revision, Arc::clone(&sources)));
        sources
    }

    fn read_image_sources(&self) -> Vec<(NodeId, String)> {
        let Some(sheet) = self.session.document().canvases().get(&self.canvas) else { return Vec::new() };
        let mut found: Vec<&Node> = sheet
            .nodes()
            .values()
            .filter(|node| !nodecraft_nodes::generation::is_generation(&node.kind))
            .filter(|node| matches!(node.outputs.as_slice(), [port] if port.port_type.modality == Modality::Image))
            .collect();
        found.sort_by(|a, b| a.pos.y.total_cmp(&b.pos.y).then(a.id.cmp(&b.id)));
        found.into_iter().map(|node| (node.id, line(&card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor()))))).collect()
    }

    /// The titles of a row's references, marking those wired into every row.
    fn references_label(&self, canvas: CanvasId, references: &[(NodeId, bool)]) -> String {
        if references.is_empty() {
            return "None".into();
        }
        let canvas = self.session.document().canvases().get(&canvas);
        let names: Vec<String> = references
            .iter()
            .map(|(id, shared)| {
                let title = canvas
                    .and_then(|canvas| canvas.nodes().get(id))
                    .map_or_else(|| "Deleted".to_owned(), |node| card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor())));
                if *shared { format!("{} (shared)", line(&title)) } else { line(&title) }
            })
            .collect();
        names.join(", ")
    }

    /// The open sheet's rows, read again only when the document has changed.
    fn sheet_rows(&mut self) -> Arc<Rows> {
        let revision = self.session.revision();
        if let Some((canvas, seen, rows)) = &self.sheet.rows
            && *canvas == self.canvas
            && *seen == revision
        {
            return Arc::clone(rows);
        }
        let canvas = self.canvas;
        let mut rows = match self.session.dispatch("sheet.rows", &json!({"canvas": canvas})) {
            Ok(value) => Rows::read(&value, |references| self.references_label(canvas, references)),
            Err(error) => Rows { rows: Vec::new(), error: Some(error.message) },
        };
        if let Some(sheet) = self.session.document().canvases().get(&canvas) {
            let chars = self.theme.tokens().preview_chars;
            // Rows mostly share a few models: read each model's contract once per revision.
            let mut contracts = BTreeMap::new();
            for row in &mut rows.rows {
                if let Some(node) = sheet.nodes().get(&row.id) {
                    row.preview = preview_of(node, chars);
                    let model = match node.params.get(nodecraft_nodes::generation::MODEL) {
                        Some(Value::Text(model)) => model.as_str(),
                        _ => "",
                    };
                    // An instance's contract follows its kind and model, and its ports: a row whose
                    // saved model is unavailable keeps the ports it had, so two rows naming one
                    // model with different ports don't share a contract.
                    let ports: Vec<&str> = node.inputs.iter().map(|port| port.name.as_str()).collect();
                    let key = (node.kind.as_str(), model, ports);
                    let found = contracts.entry(key).or_insert_with(|| {
                        tools::row_contract(&self.session, node).map(|contract| {
                            let aspect = tools::aspect_in(&contract);
                            (contract, aspect)
                        })
                    });
                    if let Some((contract, aspect)) = found {
                        row.aspect = aspect.as_ref().map(|aspect| aspect.of(node));
                        // References are checked with the model's input roles and counts here,
                        // as a quote would check them, so a row that can't run says so first.
                        if row.wired {
                            row.problem = tools::wiring_problem(&self.session, sheet, contract, node);
                        }
                    }
                }
            }
        }
        let rows = Arc::new(rows);
        self.sheet.rows = Some((canvas, revision, Arc::clone(&rows)));
        rows
    }

    /// Applies `action`; false, with the error shown, if it failed.
    fn sheet_action(&mut self, action: Action) -> bool {
        let canvas = self.canvas;
        let result = match action {
            Action::Open(id) => {
                self.open_canvas(id);
                Ok(())
            }
            Action::Create(title) => self.create_sheet(title),
            Action::Add => self.sheet_seed().and_then(|seed| self.dispatch_sheet("sheet.rows_add", json!({"canvas": canvas, "seed": seed, "prompts": [""]}))),
            Action::Duplicate(rows) => {
                self.sheet_seed().and_then(|seed| self.dispatch_sheet("sheet.rows_duplicate", json!({"canvas": canvas, "seed": seed, "rows": rows})))
            }
            Action::Remove(rows) => self.dispatch_sheet("sheet.rows_remove", json!({"canvas": canvas, "rows": rows})).map(|()| self.selection.clear()),
            Action::Move(row, index) => self.dispatch_sheet("sheet.row_move", json!({"canvas": canvas, "row": row, "index": index})),
            Action::Prompt(on, row, text) => {
                self.dispatch_sheet("node.param_set", json!({"canvas": on, "id": row, "name": "prompt", "value": Value::Text(text)}))
            }
            Action::Run(rows) => self.request_runs(rows, super::generate::RunKind::Generate),
            Action::Template => self.toggle_template(),
            Action::Expand(params) => self.dispatch_sheet("sheet.expand", params).map(|()| self.sheet.template = None),
            Action::Select(rows) => {
                self.selection.clear();
                for row in rows {
                    self.selection.toggle(row);
                }
                Ok(())
            }
            Action::Toggle(row) => {
                self.selection.toggle(row);
                Ok(())
            }
            Action::Place(rows) => self.place_results(rows),
            Action::Export(rows) => {
                self.start_results_save_nodes(rows, true);
                Ok(())
            }
            Action::Step(row, newer) => self.dispatch_sheet(if newer { "history.next" } else { "history.previous" }, json!({"canvas": canvas, "id": row})),
            Action::Model(rows) => {
                // The picker belongs to exactly the rows it was opened for.
                self.selection.clear();
                for row in &rows {
                    self.selection.toggle(*row);
                }
                let revision = self.session.revision();
                self.open_model_picker(canvas, rows, revision)
            }
            Action::Param(row, name, value) => self.dispatch_sheet("node.param_set", json!({"canvas": canvas, "id": row, "name": name, "value": value})),
            Action::Wire(reference, rows) => self.sheet_seed().and_then(|seed| {
                let mut params = json!({"canvas": canvas, "seed": seed, "reference": reference});
                if let Some(rows) = rows {
                    params["rows"] = json!(rows);
                }
                self.dispatch_sheet("sheet.reference_wire", params)
            }),
            Action::Unwire(reference, rows) => {
                let mut params = json!({"canvas": canvas, "reference": reference});
                if let Some(rows) = rows {
                    params["rows"] = json!(rows);
                }
                self.dispatch_sheet("sheet.reference_unwire", params)
            }
            Action::Retry(rows) => self.request_runs(rows, super::generate::RunKind::Generate),
            Action::Cancel(rows) => self.cancel_rows(&rows),
            Action::Rename(title) => self.dispatch_sheet("sheet.rename", json!({"canvas": canvas, "title": title})).map(|()| self.sheet.renaming = None),
        };
        match result {
            Ok(()) => true,
            Err(error) => {
                self.notice = self.notices.error(error.message);
                false
            }
        }
    }

    /// The project's plain canvases, with their titles.
    fn plain_canvases(&self) -> Vec<(CanvasId, String)> {
        let canvases = self.session.document().canvases().values();
        canvases
            .filter(|canvas| canvas.kind() == nodecraft_graph::CanvasKind::Canvas)
            .map(|canvas| (canvas.id(), if canvas.title().trim().is_empty() { "Canvas".to_owned() } else { line(canvas.title()) }))
            .collect()
    }

    /// Where results are sent: the canvas picked, else the plain canvas open before the sheet,
    /// else the project's first plain canvas.
    pub(super) fn place_target(&self) -> Option<CanvasId> {
        let canvases = self.session.document().canvases();
        let plain = |id: &CanvasId| canvases.get(id).is_some_and(|canvas| canvas.kind() == nodecraft_graph::CanvasKind::Canvas);
        self.sheet.target.filter(plain).or(self.sheet.last_plain.filter(plain)).or_else(|| home_canvas(self.session.document()).filter(plain))
    }

    /// Places `rows`' results on the target canvas, right of what it holds, and says so.
    fn place_results(&mut self, rows: Vec<NodeId>) -> Result<(), Error> {
        let target = self.place_target().ok_or_else(|| Error::new(ErrorKind::Unsupported, "the project has no canvas to send results to"))?;
        let document = self.session.document();
        let title = document.canvases().get(&target).map(|canvas| line(canvas.title())).unwrap_or_default();
        let seed = self.sheet_seed()?;
        let placed = self.session.dispatch("sheet.place", &json!({"canvas": self.canvas, "seed": seed, "rows": rows, "target": target}))?;
        let count = placed["placed"].as_array().map_or(0, Vec::len);
        let skipped = placed["skipped"].as_array().map_or(0, Vec::len);
        let cards = if count == 1 { "1 result".to_owned() } else { format!("{count} results") };
        let title = if title.trim().is_empty() { "the canvas".to_owned() } else { format!("\"{title}\"") };
        let kind = if skipped == 0 { NoticeKind::Success } else { NoticeKind::Warning };
        self.notify(
            kind,
            match skipped {
                0 => format!("Sent {cards} to {title}."),
                1 => format!("Sent {cards} to {title}; 1 had nothing to send."),
                n => format!("Sent {cards} to {title}; {n} had nothing to send."),
            },
        );
        Ok(())
    }

    fn dispatch_sheet(&mut self, id: &str, params: Json) -> Result<(), Error> {
        self.session.dispatch(id, &params)?;
        self.notice = None;
        Ok(())
    }

    /// A fresh seed for the ids a multi-node sheet command makes.
    fn sheet_seed(&self) -> Result<NodeId, Error> {
        ids::random_id(|_| false).map(NodeId::from_bytes)
    }

    fn create_sheet(&mut self, title: String) -> Result<(), Error> {
        let document = self.session.document();
        let id = ids::random_id(|bytes| document.canvases().contains_key(&CanvasId::from_bytes(*bytes))).map(CanvasId::from_bytes)?;
        self.dispatch_sheet("sheet.create", json!({"canvas": id, "title": title}))?;
        self.sheet.title.clear();
        self.open_canvas(id);
        Ok(())
    }
}

mod grid;
mod header;
mod table;
mod template;
mod tools;
#[cfg(test)]
pub(super) use header::MORE;
#[cfg(test)]
pub(super) use tools::CONTRACTS_READ;

/// What a grid tile shows of `node`'s active result: its first image, else the start of its text.
pub(super) fn preview_of(node: &Node, chars: usize) -> Preview {
    let (images, _) = nodecraft_engine::split::image_rows(node);
    if let Some(asset) = images.first().and_then(|row| row.first()) {
        return Preview::Image((*asset).clone());
    }
    let active = node.active.and_then(|id| node.history.iter().find(|g| g.id == id));
    match active.and_then(|generation| generation.outputs.first()) {
        Some(Value::Text(text)) => Preview::Text(text.chars().take(chars).collect()),
        _ => Preview::Nothing,
    }
}

/// `text` on one line, cut to a readable length.
pub(super) fn line(text: &str) -> String {
    let first = text.lines().next().unwrap_or_default();
    let mut chars = first.chars();
    let mut out: String = chars.by_ref().take(LINE_CHARS).collect();
    if chars.next().is_some() || text.lines().nth(1).is_some() {
        out.push('…');
    }
    out
}
