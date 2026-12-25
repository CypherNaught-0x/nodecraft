//! The sheet's one row of tools: its name, what can be done with its rows, the filter and the run.
//!
//! What a window has no room for is in the menu at the row's right end, so that nothing is ever cut
//! off. That is worked out here and nowhere else ([`Plan::of`]): the row and the menu are two halves of
//! the same list, and every tool is in exactly one of them.
use super::*;
use crate::controls::{Look, MenuRow, Size};
use crate::type_roles::Role;

/// The button that opens the menu of what isn't in the row.
pub(in crate::app) const MORE: &str = "More sheet tools";
/// Rows from a file, and what else brings a table.
pub(super) const TABLE: &str = "From a table…";
pub(super) const TABLE_ABOUT: &str =
    "Choose a CSV or TSV file and add a row for each of its rows. You can also drop the file on the sheet, or paste cells copied in a spreadsheet";
/// The least the prompt filter is wide, and how wide it gets where there is room.
const FILTER: [f32; 2] = [140.0, 220.0];
/// The sheet's name keeps at least this much.
const NAME: f32 = 96.0;
/// The most characters the filter takes.
const FILTER_CHARS: usize = 256;

/// Something to do with the sheet or its rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Rename,
    Add,
    Template,
    Table,
    All,
    Shown,
    Duplicate,
    Remove,
    Model,
    Settings,
    References,
    RunAll,
    RunSelected,
    Retry,
    Cancel,
    Send,
    Export,
}

/// What stands in the row between the name and the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Piece {
    Tool(Tool),
    /// How many rows there are, or how many of them the filter shows.
    Count,
    Filter,
    Status,
    View,
}

/// The rows as the tools see them.
struct Now {
    all: Vec<NodeId>,
    selected: Vec<NodeId>,
    /// What the filter shows, when it leaves something out.
    shown: Option<Vec<NodeId>>,
    /// The selected rows that have a result.
    chosen: Vec<NodeId>,
    export: ExportChoice,
    retry: Vec<NodeId>,
    running: Vec<NodeId>,
    /// Failed rows that "Retry failed" leaves to the person.
    left: usize,
}

impl Now {
    fn some(&self) -> bool {
        !self.selected.is_empty()
    }

    fn all_selected(&self) -> bool {
        !self.all.is_empty() && self.selected.len() == self.all.len()
    }

    /// What the model, settings and references act on: the selection, else every row.
    fn targets(&self) -> &[NodeId] {
        if self.some() { &self.selected } else { &self.all }
    }

    fn which(&self) -> String {
        match self.selected.len() {
            0 => "every row".to_owned(),
            1 => "the selected row".to_owned(),
            n => format!("the {n} selected rows"),
        }
    }

    fn count(&self) -> String {
        match &self.shown {
            Some(shown) => format!("Showing {} of {}", shown.len(), self.all.len()),
            None if self.all.len() == 1 => "1 row".to_owned(),
            None => format!("{} rows", self.all.len()),
        }
    }

    /// The tool that is the row's one main action.
    fn main(&self) -> Tool {
        if self.some() { Tool::RunSelected } else { Tool::RunAll }
    }

    /// What stands in the row, what is wanted most first.
    fn wanted(&self, renaming: bool) -> Vec<Piece> {
        use Piece::{Count, Filter, Status, View};
        use Tool::*;
        let mut wanted = Vec::new();
        if !self.all.is_empty() {
            // The filter comes before all that comes and goes, or typing in it could take it away.
            wanted.extend([Piece::Tool(Add), Filter]);
            if self.shown.is_some() {
                wanted.extend([Count, Piece::Tool(Shown)]);
            }
            if self.some() {
                wanted.extend([Model, Settings, Duplicate, Remove].map(Piece::Tool));
            }
            if !self.retry.is_empty() {
                wanted.push(Piece::Tool(Retry));
            }
            if !self.running.is_empty() {
                wanted.push(Piece::Tool(Cancel));
            }
            wanted.extend([View, Status]);
            if self.some() {
                wanted.extend([References, Export].map(Piece::Tool));
            }
            if !self.chosen.is_empty() {
                wanted.push(Piece::Tool(Send));
            }
        }
        if !renaming {
            wanted.push(Piece::Tool(Rename));
            wanted.extend(self.shown.is_none().then_some(Count));
        }
        wanted
    }
}

/// A tool in words: what it is called now, what it does, and why it can't be used, if it can't.
struct Offer {
    name: String,
    about: String,
    why_not: Option<String>,
}

impl Tool {
    fn icon(self) -> Icon {
        match self {
            Self::Rename => Icon::Text,
            Self::Add => Icon::Plus,
            Self::Template => Icon::Technique,
            Self::Table => Icon::Table,
            Self::All | Self::Shown => Icon::Check,
            Self::Duplicate => Icon::Copy,
            Self::Remove => Icon::Trash,
            Self::Model => Icon::Wand,
            Self::Settings => Icon::Sliders,
            Self::References => Icon::Image,
            Self::RunAll | Self::RunSelected => Icon::Play,
            Self::Retry => Icon::Retry,
            Self::Cancel => Icon::Stop,
            Self::Send => Icon::Right,
            Self::Export => Icon::Download,
        }
    }

    fn offer(self, now: &Now) -> Offer {
        let offer = |name: String, about: &str, off: Option<&str>| Offer { name, about: about.to_owned(), why_not: off.map(str::to_owned) };
        let n = now.selected.len();
        let needs = |why: &'static str| (!now.some()).then_some(why);
        match self {
            Self::Rename => offer("Rename".into(), "Name this batch; the Canvases panel lists it by name", None),
            Self::Add => offer("Add row".into(), "A new row after the last, with its model and shared references", None),
            Self::Template => offer("From template".into(), "Write a prompt with {{variables}} and make one row per combination of their values", None),
            Self::Table => offer(TABLE.into(), TABLE_ABOUT, None),
            Self::All => offer(all_name(now.all_selected()).into(), "", now.all.is_empty().then_some("Add a row first")),
            Self::Shown => {
                let none = now.shown.as_ref().is_some_and(Vec::is_empty);
                offer("Select shown".into(), "Select exactly the rows the filter shows", none.then_some("No rows match the filter"))
            }
            Self::Duplicate => offer("Duplicate".into(), "Copy the selected rows, each below its own", needs("Select rows to copy them")),
            Self::Remove => offer("Remove".into(), "Take the selected rows off the sheet", needs("Select rows to remove them")),
            Self::Model => Offer {
                name: "Model…".into(),
                about: format!("Choose the model of {}; settings the new model also has are kept, and the picker lists any it drops", now.which()),
                why_not: now.all.is_empty().then(|| "Add a row first".to_owned()),
            },
            Self::Settings => offer(
                "Settings".into(),
                "Edit the selected rows' settings together; a setting they don't share says Mixed",
                needs("Select rows to edit their settings"),
            ),
            Self::References => offer("References".into(), &format!("Wire the sheet's sources into {}, or unwire them", now.which()), None),
            Self::RunAll => offer("Run all".into(), "Quote every row, then run them", now.all.is_empty().then_some("Add a row to run")),
            Self::RunSelected => {
                let name = if now.some() { format!("Run {n} selected") } else { "Run selected".into() };
                offer(name, "Quote the selected rows, then run them", needs("Select at least one row to run"))
            }
            Self::Retry => {
                let mut hint = "Quote and run again only the rows whose last run failed or left a partial result".to_owned();
                if now.left > 0 {
                    let one = now.left == 1;
                    hint.push_str(&format!(
                        ". {} failed {} left out: a held result to place or discard in the queue, or a run that may already have been charged; run {} by hand if you mean to pay again",
                        now.left,
                        if one { "row is" } else { "rows are" },
                        if one { "it" } else { "them" }
                    ));
                }
                let (name, why_not) = match now.retry.len() {
                    0 => ("Retry failed".to_owned(), Some(hint.clone())),
                    n => (format!("Retry {n} failed"), None),
                };
                Offer { name, about: hint, why_not }
            }
            Self::Cancel => {
                let (name, why_not) = match now.running.len() {
                    0 => ("Cancel".to_owned(), Some("No rows are queued or running")),
                    n => (format!("Cancel {n}"), None),
                };
                offer(name, "Stop the rows that are queued or running", why_not)
            }
            Self::Send => {
                let (name, why_not) = match now.chosen.len() {
                    0 => ("Send to canvas".to_owned(), Some("Select rows that have finished to send their results")),
                    n => (format!("Send {n} to canvas"), None),
                };
                offer(name, "Put the selected rows' results on the canvas as source cards", why_not)
            }
            Self::Export => {
                let about = if now.some() && now.chosen.is_empty() {
                    format!("None of the selected rows has a result: save every row's result {}", crate::app::zip_places())
                } else {
                    format!("Save these rows' results {}", crate::app::zip_places())
                };
                Offer { name: now.export.label.clone(), about, why_not: now.export.problem.clone() }
            }
        }
    }

    /// As it stands in the row. `words`: with its name, where that isn't said anyway.
    fn face(self, offer: &Offer) -> controls::Button<'_> {
        let button = controls::button(&offer.name).enabled(offer.why_not.as_deref());
        match self {
            Self::RunAll | Self::RunSelected => button.look(Look::Primary).icon(self.icon()),
            Self::Add | Self::Retry | Self::Cancel => button.icon(self.icon()),
            Self::Remove => button.look(Look::Danger).icon(self.icon()),
            Self::Rename => button.look(Look::Quiet),
            _ => button.look(Look::Quiet).icon(self.icon()),
        }
    }

    /// Whether its sign alone will do in a narrow row. The rest go to the menu rather than lose their words.
    fn shrinks(self) -> bool {
        !matches!(self, Self::Rename | Self::Model | Self::Shown | Self::Send | Self::RunAll | Self::RunSelected)
    }
}

/// What selects every row, or none when all are.
pub(super) fn all_name(all: bool) -> &'static str {
    if all { "Select none" } else { "Select all" }
}

/// What is in the row, and how wide the two parts of it are that give way.
struct Plan {
    pieces: Vec<Piece>,
    /// The tools have their words, not only their signs.
    words: bool,
    name: f32,
    filter: f32,
}

impl Plan {
    /// Shares out `room`, the row less its menu and its run. `name` is how wide the sheet's name wants to
    /// be. A piece that has no room takes those after it along, so that the row grows and shrinks in one
    /// order.
    fn of(room: f32, name: [f32; 2], wanted: &[Piece], width: impl Fn(Piece, bool) -> f32, gap: f32) -> Self {
        let [least, most] = name;
        let fit = |words: bool| {
            let mut left = room - least;
            let mut pieces = Vec::new();
            for piece in wanted {
                let wide = width(*piece, words) + gap;
                if wide > left {
                    break;
                }
                left -= wide;
                pieces.push(*piece);
            }
            (pieces, left.max(0.0))
        };
        let (all, spare) = fit(true);
        let (pieces, spare, words) = if all.len() == wanted.len() {
            (all, spare, true)
        } else {
            let (some, spare) = fit(false);
            (some, spare, false)
        };
        let more = (most - least).min(spare);
        let filter = FILTER[0] + (spare - more).min(FILTER[1] - FILTER[0]);
        Self { pieces, words, name: least + more, filter }
    }

    fn has(&self, piece: Piece) -> bool {
        self.pieces.contains(&piece)
    }
}

impl NodeCraftApp {
    /// Draws the row. `area` is what the sheet has, and the row takes its top.
    pub(super) fn sheet_header(&mut self, ui: &mut egui::Ui, t: &Tokens, rows: &Rows, title: &str, shown: &[usize], actions: &mut Vec<Action>) {
        let now = self.sheet_now(rows, shown);
        let renaming = self.sheet.renaming.is_some();
        let canvases = self.plain_canvases();
        let gap = t.control_gap;
        let main = now.main().offer(&now);
        let run = now.main().face(&main).width(ui, t);
        let side = Size::Panel.side(t);
        let status = t.sheet_column_width + t.space_s;
        let target = canvases.iter().find(|(id, _)| Some(*id) == self.place_target()).map(|(_, title)| format!("to {title}")).unwrap_or_default();
        let count = now.count();
        let name = if renaming {
            let answers = (side + gap) * 2.0;
            [NAME + answers, t.sheet_title_width + answers]
        } else {
            let natural = controls::width_of(ui, title, Role::Title.weight(600.0)).ceil().min(t.sheet_title_width);
            [natural.min(NAME), natural]
        };
        let width = |piece: Piece, words: bool| match piece {
            // With the canvas they go to beside it, when there are several.
            Piece::Tool(Tool::Send) => {
                let picker = if canvases.len() > 1 { gap + controls::small_choice_width(ui, t, &target) } else { 0.0 };
                Tool::Send.face(&Tool::Send.offer(&now)).width(ui, t) + picker
            }
            Piece::Tool(tool) if !words && tool.shrinks() => side,
            Piece::Tool(tool) => tool.face(&tool.offer(&now)).width(ui, t),
            Piece::Count => controls::width_of(ui, &count, Role::Hint.weight(400.0)).ceil() + t.space_xs,
            Piece::Filter => FILTER[0],
            Piece::Status => status,
            Piece::View => controls::segmented_width(ui, t, &VIEWS),
        };
        let room = ui.available_width() - run - side - gap * 2.0;
        let plan = Plan::of(room, name, &now.wanted(renaming), width, gap);
        let ends = [Piece::Filter, Piece::Status, Piece::View, Piece::Tool(Tool::Add)];
        let end: f32 = ends
            .into_iter()
            .filter(|piece| plan.has(*piece))
            .map(|piece| if piece == Piece::Filter { plan.filter } else { width(piece, plan.words) } + gap)
            .sum::<f32>()
            + run
            + side
            + gap;

        let mut asked = None;
        ui.horizontal(|ui| {
            ui.set_height(t.control_height);
            ui.spacing_mut().item_spacing.x = gap;
            ui.spacing_mut().interact_size.y = t.control_height;
            if renaming {
                self.sheet_name_field(ui, t, title, plan.name - (side + gap) * 2.0, actions);
            } else {
                let words = controls::cut(ui, title, Role::Title.weight(600.0), plan.name);
                let cut = words.elided;
                let (place, name) = ui.allocate_exact_size(Vec2::new(plan.name, t.control_height), Sense::hover());
                name.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, title));
                ui.painter().galley(Pos2::new(place.left(), place.center().y - words.size().y / 2.0), words, t.text);
                if cut {
                    name.on_hover_text(title);
                }
            }
            for piece in MIDDLE {
                if !plan.has(piece) {
                    continue;
                }
                match piece {
                    Piece::Count => {
                        ui.label(Role::Hint.text(&count, t.text_muted));
                    }
                    Piece::Tool(tool) => self.sheet_tool(ui, t, tool, &now, plan.words, &mut asked, actions),
                    _ => {}
                }
                if piece == Piece::Tool(Tool::Send) && canvases.len() > 1 {
                    let button = controls::small_choice(ui, t, &target, &target, None);
                    crate::stock::menu_popup(egui::Popup::menu(&button)).show(|ui| self.target_rows(ui, t, &canvases));
                    button.on_hover_text("The canvas results are sent to");
                }
            }
            ui.add_space((ui.available_width() - end).max(0.0));
            if plan.has(Piece::Filter) {
                self.sheet_filter(ui, t, plan.filter);
            }
            if plan.has(Piece::Status) {
                self.sheet_status(ui, t, status);
            }
            if plan.has(Piece::View) {
                controls::segmented(ui, t, "Show the rows as", &mut self.sheet.mode, &VIEWS);
            }
            if plan.has(Piece::Tool(Tool::Add)) {
                self.sheet_tool(ui, t, Tool::Add, &now, plan.words, &mut asked, actions);
            }
            self.sheet_more(ui, t, &now, &plan, &canvases, &mut asked, actions);
            let button = now.main().face(&main).show(ui, t);
            if button.on_hover_text(&main.about).clicked() {
                asked = Some(now.main());
            }
        });
        if let Some(tool) = asked {
            self.sheet_do(tool, &now, title, actions);
        }
    }

    fn sheet_now(&self, rows: &Rows, shown: &[usize]) -> Now {
        let all: Vec<NodeId> = rows.rows.iter().map(|row| row.id).collect();
        let done: Vec<NodeId> = rows.rows.iter().filter(|row| row.generation.is_some()).map(|row| row.id).collect();
        let chosen: Vec<NodeId> = done.iter().copied().filter(|id| self.selection.contains(*id)).collect();
        let (retry, running, left) = self.retry_and_running(rows);
        Now {
            selected: all.iter().copied().filter(|id| self.selection.contains(*id)).collect(),
            shown: (shown.len() != all.len()).then(|| shown.iter().filter_map(|index| all.get(*index)).copied().collect()),
            export: export_choice(chosen.clone(), done),
            all,
            chosen,
            retry,
            running,
            left,
        }
    }

    /// One tool of the row.
    #[allow(clippy::too_many_arguments)]
    fn sheet_tool(&mut self, ui: &mut egui::Ui, t: &Tokens, tool: Tool, now: &Now, words: bool, asked: &mut Option<Tool>, actions: &mut Vec<Action>) {
        let offer = tool.offer(now);
        let lit = tool == Tool::Settings && self.sheet.settings;
        let response = if !words && tool.shrinks() {
            if lit {
                controls::icon_button(ui, t, tool.icon(), &offer.name, None, Size::Panel, true)
            } else {
                controls::tool_button(ui, t, tool.icon(), &offer.name, None, &offer.about, offer.why_not.as_deref())
            }
        } else {
            // While its panel is open, the tool that opened it has a ground.
            let button = if lit { tool.face(&offer).look(Look::Secondary) } else { tool.face(&offer) };
            button.show(ui, t).on_hover_text(&offer.about)
        };
        if tool == Tool::References {
            crate::stock::menu_popup(egui::Popup::menu(&response)).show(|ui| self.reference_rows(ui, t, now.targets(), now.some(), &now.which(), actions));
        } else if response.clicked() {
            *asked = Some(tool);
        }
    }

    /// The menu of all that isn't in the row.
    #[allow(clippy::too_many_arguments)]
    fn sheet_more(
        &mut self,
        ui: &mut egui::Ui,
        t: &Tokens,
        now: &Now,
        plan: &Plan,
        canvases: &[(CanvasId, String)],
        asked: &mut Option<Tool>,
        actions: &mut Vec<Action>,
    ) {
        let id = egui::Id::new("sheet_more");
        let open = egui::Popup::is_id_open(ui.ctx(), id);
        let button = controls::icon_button(ui, t, Icon::More, MORE, None, Size::Panel, open);
        let mut done = false;
        let left = |tool: Tool| tool != now.main() && !plan.has(Piece::Tool(tool));
        let table = self.sheet.mode == ViewMode::Table;
        let groups: [&[Tool]; 5] = [
            &[Tool::Add, Tool::Template, Tool::Table, Tool::All, Tool::Shown, Tool::Duplicate, Tool::Remove],
            &[Tool::Model, Tool::Settings, Tool::References],
            &[Tool::RunSelected, Tool::RunAll, Tool::Retry, Tool::Cancel],
            &[Tool::Send, Tool::Export],
            &[Tool::Rename],
        ];
        crate::stock::lasting_menu_popup(egui::Popup::menu(&button).id(id)).show(|ui| {
            let screen = ui.ctx().content_rect().size() - Vec2::splat(t.navigation_margin * 2.0);
            let wide = t.file_menu_width.min(screen.x.max(t.control_height));
            ui.set_min_width(wide);
            ui.set_max_width(wide);
            let tall = screen.y.max(t.control_height);
            egui::ScrollArea::vertical().max_height(tall).min_scrolled_height(tall).show(ui, |ui| {
                let mut before = false;
                if !now.all.is_empty() {
                    if !plan.has(Piece::Filter) {
                        egui::Frame::NONE.inner_margin(t.space_xs).show(ui, |ui| {
                            let room = ui.available_width();
                            self.sheet_filter(ui, t, room);
                        });
                        before = true;
                    }
                    if !plan.has(Piece::View) {
                        for (mode, name) in VIEWS {
                            if (MenuRow { name, chosen: Some(self.sheet.mode == mode), ..Default::default() }).show(ui, t).clicked() {
                                self.sheet.mode = mode;
                                done = true;
                            }
                        }
                        before = true;
                    }
                    if !plan.has(Piece::Status) {
                        ui.submenu(Icon::Queue, &format!("Status: {}", self.sheet.status.label()), t.choice_menu_width, |ui| done |= self.status_rows(ui, t));
                        before = true;
                    }
                }
                for group in groups {
                    let group = group.iter().copied().filter(|tool| match tool {
                        // The empty table offers them itself.
                        Tool::Add | Tool::Template | Tool::Table if now.all.is_empty() => false,
                        // The head of the table does it.
                        Tool::All => !table && left(*tool),
                        Tool::Shown => now.shown.is_some() && left(*tool),
                        Tool::Rename => self.sheet.renaming.is_none() && left(*tool),
                        _ => left(*tool),
                    });
                    let group: Vec<Tool> = group.collect();
                    let target = canvases.len() > 1;
                    if group.is_empty() {
                        continue;
                    }
                    if std::mem::replace(&mut before, true) {
                        ui.menu_line();
                    }
                    for tool in group {
                        let offer = tool.offer(now);
                        if tool == Tool::References {
                            let targets = now.targets().to_vec();
                            let before = actions.len();
                            ui.submenu(tool.icon(), &offer.name, t.file_menu_width, |ui| {
                                self.reference_rows(ui, t, &targets, now.some(), &now.which(), actions);
                            });
                            done |= actions.len() != before;
                        } else {
                            let lit =
                                (tool == Tool::Settings && self.sheet.settings && now.some()) || (tool == Tool::Template && self.sheet.template.is_some());
                            let row =
                                MenuRow { icon: Some(tool.icon()), name: &offer.name, open: lit, why_not: offer.why_not.as_deref(), ..Default::default() };
                            let row = row.show(ui, t);
                            let row = if offer.about.is_empty() { row } else { row.on_hover_text(&offer.about) };
                            if row.clicked() {
                                *asked = Some(tool);
                                done = true;
                            }
                        }
                        if tool == Tool::Send && target {
                            let shown = canvases.iter().find(|(id, _)| Some(*id) == self.place_target()).map_or("", |(_, title)| title.as_str());
                            ui.submenu(Icon::Map, &format!("to {shown}"), t.choice_menu_width, |ui| self.target_rows(ui, t, canvases));
                        }
                    }
                }
            });
        });
        if done {
            egui::Popup::close_id(ui.ctx(), id);
        }
    }

    fn sheet_do(&mut self, tool: Tool, now: &Now, title: &str, actions: &mut Vec<Action>) {
        actions.push(match tool {
            Tool::Rename => {
                self.sheet.renaming = Some(title.to_owned());
                return;
            }
            Tool::Settings => {
                self.sheet.settings = !self.sheet.settings;
                return;
            }
            Tool::References => return,
            Tool::Add => Action::Add,
            Tool::Template => Action::Template,
            Tool::Table => Action::Table,
            Tool::All => Action::Select(if now.all_selected() { Vec::new() } else { now.all.clone() }),
            Tool::Shown => Action::Select(now.shown.clone().unwrap_or_default()),
            Tool::Duplicate => Action::Duplicate(now.selected.clone()),
            Tool::Remove => Action::Remove(now.selected.clone()),
            Tool::Model => Action::Model(now.targets().to_vec()),
            Tool::RunAll => Action::Run(now.all.clone()),
            Tool::RunSelected => Action::Run(now.selected.clone()),
            Tool::Retry => Action::Retry(now.retry.clone()),
            Tool::Cancel => Action::Cancel(now.running.clone()),
            Tool::Send => Action::Place(now.chosen.clone()),
            Tool::Export => Action::Export(now.export.rows.clone()),
        });
    }

    /// The field that takes the place of the sheet's name while it is given another, `width` wide.
    fn sheet_name_field(&mut self, ui: &mut egui::Ui, t: &Tokens, title: &str, width: f32, actions: &mut Vec<Action>) {
        let Some(name) = self.sheet.renaming.as_mut() else { return };
        let field = ui.add_field(egui::TextEdit::singleline(name).desired_width(width).id(egui::Id::new("sheet_rename")));
        ui.ctx().accesskit_node_builder(field.id, |node| node.set_label("Name"));
        let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let name = name.trim().to_owned();
        let why_not = name.is_empty().then_some("A batch needs a name");
        let save = controls::tool_button(ui, t, Icon::Check, "Save name", None, "Call the batch this", why_not);
        let cancel = controls::tool_button(ui, t, Icon::Close, "Cancel rename", None, "Keep the name it has", None);
        if (save.clicked() || entered) && why_not.is_none() {
            if name == title {
                // Nothing to rename: just stop editing.
                self.sheet.renaming = None;
            } else {
                actions.push(Action::Rename(name));
            }
        } else if cancel.clicked() {
            self.sheet.renaming = None;
        }
    }

    fn sheet_filter(&mut self, ui: &mut egui::Ui, t: &Tokens, width: f32) {
        let field = controls::search_field(ui, t, &mut self.sheet.filter, "Filter prompts", FILTER_CHARS, width);
        ui.ctx().accesskit_node_builder(field.id, |node| node.set_label("Filter"));
    }

    fn sheet_status(&mut self, ui: &mut egui::Ui, t: &Tokens, width: f32) {
        let shown = self.sheet.status.label();
        let status = egui::ComboBox::from_id_salt("sheet_status_filter").width(width).selected_text(shown).show_choice(ui, |ui| self.status_rows(ui, t));
        status.response.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Show rows by status");
            info.current_text_value = Some(shown.to_owned());
            info
        });
    }

    /// Whether one was chosen.
    fn status_rows(&mut self, ui: &mut egui::Ui, t: &Tokens) -> bool {
        let mut chosen = false;
        for status in StatusFilter::ALL {
            if (MenuRow { name: status.label(), chosen: Some(self.sheet.status == status), ..Default::default() }).show(ui, t).clicked() {
                self.sheet.status = status;
                chosen = true;
            }
        }
        chosen
    }

    /// The canvases results can be sent to.
    fn target_rows(&mut self, ui: &mut egui::Ui, t: &Tokens, canvases: &[(CanvasId, String)]) {
        let current = self.place_target();
        for (id, title) in canvases {
            if (MenuRow { name: title, chosen: Some(Some(*id) == current), ..Default::default() }).show(ui, t).clicked() {
                self.sheet.target = Some(*id);
            }
        }
    }
}

/// What stands beside the name, from the left.
const MIDDLE: [Piece; 12] = [
    Piece::Count,
    Piece::Tool(Tool::Rename),
    Piece::Tool(Tool::Shown),
    Piece::Tool(Tool::Model),
    Piece::Tool(Tool::Settings),
    Piece::Tool(Tool::References),
    Piece::Tool(Tool::Duplicate),
    Piece::Tool(Tool::Remove),
    Piece::Tool(Tool::Export),
    Piece::Tool(Tool::Send),
    Piece::Tool(Tool::Retry),
    Piece::Tool(Tool::Cancel),
];

const VIEWS: [(ViewMode, &str); 2] = [(ViewMode::Table, "Table"), (ViewMode::Grid, "Grid")];

#[cfg(test)]
mod tests {
    use super::*;

    const WANTED: [Piece; 5] = [Piece::Tool(Tool::Add), Piece::Filter, Piece::Tool(Tool::Settings), Piece::View, Piece::Count];

    fn width(piece: Piece, words: bool) -> f32 {
        match piece {
            Piece::Tool(_) if !words => 28.0,
            Piece::Filter => FILTER[0],
            _ => 100.0,
        }
    }

    /// A wider window never shows less, and nothing it shows is wider than there is room for.
    #[test]
    fn the_row_gives_way_in_one_order() {
        let mut before = 0;
        for room in 0..900 {
            let room = room as f32;
            let plan = Plan::of(room, [90.0, 200.0], &WANTED, width, 6.0);
            assert_eq!(plan.pieces, WANTED[..plan.pieces.len()], "at {room}");
            assert!(plan.pieces.len() >= before, "at {room}");
            before = plan.pieces.len();
            let wide: f32 = plan.pieces.iter().map(|piece| if *piece == Piece::Filter { plan.filter } else { width(*piece, plan.words) } + 6.0).sum();
            assert!(plan.name + wide <= room.max(90.0) + 0.01, "at {room}");
        }
        assert_eq!(before, WANTED.len());
    }
}
