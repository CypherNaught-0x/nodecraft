//! The Canvases panel (#1226): every canvas and Batch Generate sheet of the project in one list, to
//! open, make, rename, copy and remove them. Each change is one `canvas.*` or `sheet.*` command and
//! one undo step. A published Technique's canvas isn't listed: it is never opened as a working canvas.
use super::notices::Target;
use super::sheet_view::{home_canvas, line};
use super::*;
use crate::controls::{self, MenuRow, Size};
use crate::icons::Icon;
use crate::palette::sentence;
use nodecraft_engine::canvas_cmds::{self, MAX_TITLE_BYTES};
use nodecraft_graph::CanvasKind;

/// With more rows than this, the list has a line to find one.
const FIND_FROM: usize = 8;

/// Said when the open canvas is gone.
const OPEN_REMOVED: &str = "The canvas you had open was removed.";

/// Said when the canvas that was open is there again, and the view stays where it is.
pub(super) fn is_back(title: &str) -> String {
    format!("“{title}” is back.")
}

/// What the panel is in the middle of.
#[derive(Default)]
pub(super) struct List {
    /// It was open the frame before.
    shown: bool,
    /// What is typed to find a canvas by its name.
    find: String,
    /// The find line takes the keyboard in the next frame.
    focus_find: bool,
    pub(super) renaming: Option<Renaming>,
    /// The row that takes the keyboard in the next frame.
    focus: Option<CanvasId>,
    /// The row to bring into view.
    reveal: Option<CanvasId>,
    /// The canvas that was open when it was removed. The person's own undo opens it again.
    pub(super) left: Option<CanvasId>,
    /// The person took a step back or forth in this window, and the view has yet to follow it.
    stepped: bool,
    /// Where each canvas left was looked at, so that it opens there again.
    places: std::collections::HashMap<CanvasId, Place>,
}

/// What was in the middle of the window, and how large: that holds when the window changes its size.
#[derive(Clone, Copy)]
struct Place {
    middle: Pos2,
    zoom: f32,
}

/// A canvas getting another name, in its row.
pub(super) struct Renaming {
    canvas: CanvasId,
    text: String,
    /// The field has yet to take the keyboard.
    fresh: bool,
}

/// A row: a canvas, or a sheet.
pub(super) struct Listed {
    pub(super) id: CanvasId,
    pub(super) title: String,
    pub(super) sheet: bool,
}

/// What a row or a button asked for, done once the panel is drawn.
enum Ask {
    Open(CanvasId),
    New {
        sheet: bool,
    },
    Rename(CanvasId),
    /// The typed name, and whether Enter ended it: a refused one is then still being typed.
    Name(CanvasId, String, bool),
    Duplicate(CanvasId),
    KeepPrivate(CanvasId, bool),
    Remove(CanvasId),
}

impl NodeCraftApp {
    /// Every canvas and sheet, by name as people count ("Canvas 2" before "Canvas 10").
    pub(super) fn listed_canvases(&self) -> Vec<Listed> {
        let mut rows: Vec<Listed> = self
            .session
            .document()
            .canvases()
            .values()
            .filter(|canvas| canvas.kind() != CanvasKind::Technique)
            .map(|canvas| Listed { id: canvas.id(), title: self.canvas_name(canvas.id()), sheet: canvas.kind() == CanvasKind::Sheet })
            .collect();
        rows.sort_by(|a, b| nodecraft_nodes::folder::natural(&a.title, &b.title).then_with(|| a.id.cmp(&b.id)));
        rows
    }

    /// What canvas `id` is called, on one line.
    pub(super) fn canvas_name(&self, id: CanvasId) -> String {
        match self.session.document().canvases().get(&id) {
            Some(canvas) if !canvas.title().trim().is_empty() => line(canvas.title()),
            Some(canvas) if canvas.kind() == CanvasKind::Sheet => "Untitled sheet".to_owned(),
            _ => "Untitled canvas".to_owned(),
        }
    }

    /// "3 cards", or a sheet's "3 rows".
    fn canvas_size(&self, row: &Listed) -> String {
        let count = self
            .session
            .document()
            .canvases()
            .get(&row.id)
            .map_or(0, |canvas| if row.sheet { nodecraft_engine::sheet_cmds::rows(canvas).len() } else { canvas.nodes().len() });
        let what = if row.sheet { "row" } else { "card" };
        let size = format!("{count} {what}{}", if count == 1 { "" } else { "s" });
        if self.is_private(row.id) { format!("Private · {size}") } else { size }
    }

    /// Whether canvas `id` stays with this person when the project is shared live.
    fn is_private(&self, id: CanvasId) -> bool {
        self.session.document().canvases().get(&id).is_some_and(|canvas| canvas.is_private())
    }

    /// Why command `id` can't run with `params` now, if it can't.
    fn canvas_why_not(&self, id: &str, params: serde_json::Value) -> Option<String> {
        self.session.enabled(id, &params).err().map(|error| sentence(&error.message))
    }

    fn fresh_canvas(&self) -> Result<CanvasId, Error> {
        let document = self.session.document();
        ids::random_id(|bytes| document.canvases().contains_key(&CanvasId::from_bytes(*bytes))).map(CanvasId::from_bytes)
    }

    /// The panel with the project's canvases and sheets.
    pub(super) fn canvases_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        let mut list = std::mem::take(&mut self.sheet.list);
        if !self.sheet.open {
            self.sheet.list = List { left: list.left, stepped: list.stepped, places: list.places, ..List::default() };
            return;
        }
        let rows = self.listed_canvases();
        let finds = rows.len() > FIND_FROM;
        if !std::mem::replace(&mut list.shown, true) {
            // Opened to go somewhere: type where. The one that is open is in view.
            list.focus_find = finds && list.renaming.is_none();
            list.reveal = list.reveal.or(Some(self.canvas));
        }
        if !finds {
            list.find.clear();
        }
        let wanted = list.find.trim().to_lowercase();
        let mut shown: Vec<&Listed> = rows.iter().filter(|row| wanted.is_empty() || row.title.to_lowercase().contains(&wanted)).collect();
        // One being named stays, whatever is looked for.
        if let Some(naming) = &list.renaming
            && !shown.iter().any(|row| row.id == naming.canvas)
        {
            shown.extend(rows.iter().find(|row| row.id == naming.canvas));
        }
        let mut open = true;
        let mut ask = None;
        let width = t.side_panel_width.min(crate::floating::body_width(ctx, t));
        let panel = crate::floating::panel(ctx, "Canvases", egui::Id::new("nodecraft.sheets"), crate::floating::Home::RightTop, t);
        panel.open(&mut open).hint(rows.len().to_string()).default_width(width).show(ctx, |ui| {
            // The same for both: view only, or no room for another.
            let why_not = self.fresh_canvas().ok().and_then(|id| self.canvas_why_not("canvas.create", json!({"canvas": id})));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(t.space_s);
                for (words, sheet, hint) in
                    [("New canvas", false, "Another canvas for cards in this project"), ("New sheet", true, "A Batch Generate sheet: one result per row")]
                {
                    let button = controls::button(words).icon(Icon::Plus).enabled(why_not.as_deref()).show(ui, t);
                    if button.on_hover_text(hint).clicked() {
                        ask = Some(Ask::New { sheet });
                    }
                }
            });
            if finds {
                ui.add_space(t.space_xs);
                let field = controls::search_field(ui, t, &mut list.find, "Find a canvas or sheet", MAX_TITLE_BYTES, ui.available_width());
                ui.ctx().accesskit_node_builder(field.id, |node| node.set_label("Find a canvas or sheet"));
                if std::mem::take(&mut list.focus_find) {
                    field.request_focus();
                }
                if field.lost_focus()
                    && !wanted.is_empty()
                    && ui.input(|input| input.key_pressed(egui::Key::Enter))
                    && let Some(first) = shown.first()
                {
                    ask = Some(Ask::Open(first.id));
                }
            }
            ui.add_space(t.space_xs);
            if shown.is_empty() {
                controls::note(ui, t, if rows.is_empty() { "This project has no canvas." } else { "No canvas or sheet is called that." });
                return;
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            let height = t.bar_height;
            if let Some(at) = list.reveal.take().and_then(|id| shown.iter().position(|row| row.id == id)) {
                let top = ui.cursor().min + Vec2::new(0.0, at as f32 * height);
                ui.scroll_to_rect(Rect::from_min_size(top, Vec2::new(ui.available_width(), height)), None);
            }
            controls::rows_in_view(
                ui,
                height,
                shown.len(),
                |at| shown.get(at).map(|row| row.id),
                |ui, at| {
                    if let Some(row) = shown.get(at)
                        && let Some(asked) = self.canvas_row(ui, t, row, &mut list)
                    {
                        ask = Some(asked);
                    }
                },
            );
        });
        self.sheet.open = open;
        self.sheet.list = list;
        if let Some(ask) = ask {
            self.canvas_ask(ask);
            ctx.request_repaint();
        }
    }

    /// One row: open it, or what else can be done with it from the menu at its end.
    fn canvas_row(&self, ui: &mut egui::Ui, t: &Tokens, row: &Listed, list: &mut List) -> Option<Ask> {
        let whole = ui.max_rect();
        let side = t.min_target.max(t.card_row_height);
        let words = whole.with_max_x((whole.right() - side - t.space_xs).max(whole.left()));
        let icon = if row.sheet { Icon::Table } else { Icon::Canvas };
        let mut ask = None;
        if list.renaming.as_ref().is_some_and(|naming| naming.canvas == row.id) {
            return Self::canvas_name_field(ui, t, row, icon, words, list);
        }
        let current = row.id == self.canvas;
        // Said apart from another that is called the same.
        let say = if row.sheet { format!("{} (sheet)", row.title) } else { row.title.clone() };
        // A lock in the picture's place, and the word below: seen without opening anything.
        let icon = if self.is_private(row.id) { Icon::Lock } else { icon };
        let choice = controls::ChoiceRow {
            tile: controls::Tile::Kind(icon, if current { t.accent_text } else { t.text_muted }),
            name: &row.title,
            say: Some(&say),
            hint: &self.canvas_size(row),
            sort: current.then_some("Current"),
            lit: current,
            ..Default::default()
        };
        let shown = ui.scope_builder(egui::UiBuilder::new().max_rect(words), |ui| choice.show(ui, t)).inner;
        if list.focus == Some(row.id) {
            list.focus = None;
            shown.request_focus();
        }
        if shown.clicked() {
            ask = Some(Ask::Open(row.id));
        }
        if shown.has_focus() && ui.input(|input| input.key_pressed(egui::Key::F2)) {
            ask = Some(Ask::Rename(row.id));
        }
        let end = Rect::from_center_size(Pos2::new(whole.right() - side / 2.0, whole.center().y), Vec2::splat(side));
        let more = ui
            .scope_builder(egui::UiBuilder::new().max_rect(end).layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight)), |ui| {
                controls::icon_button(ui, t, Icon::More, &format!("Options for {say}"), None, Size::Card, false)
            })
            .inner;
        crate::stock::menu_popup(egui::Popup::menu(&more)).show(|ui| {
            ui.set_width(t.file_menu_width.min(ui.ctx().content_rect().width() - t.navigation_margin * 2.0));
            ask = ask.take().or(self.canvas_row_menu(ui, t, row));
        });
        crate::stock::context_menu(&shown, None, |ui| ask = ask.take().or(self.canvas_row_menu(ui, t, row)));
        ask
    }

    fn canvas_row_menu(&self, ui: &mut egui::Ui, t: &Tokens, row: &Listed) -> Option<Ask> {
        let mut ask = None;
        let mut entry = |ui: &mut egui::Ui, icon, name, keys, why_not: Option<String>, asked| {
            if (MenuRow { icon: Some(icon), name, keys, why_not: why_not.as_deref(), ..Default::default() }).show(ui, t).clicked() {
                ask = Some(asked);
                ui.close();
            }
        };
        // Any other name: only whether it may be renamed is asked.
        let rename = self.canvas_why_not("canvas.rename", json!({"canvas": row.id, "title": "…"}));
        entry(ui, Icon::Text, "Rename", Some("F2"), rename, Ask::Rename(row.id));
        let copy = self.fresh_canvas().ok().and_then(|copy| self.canvas_why_not("canvas.duplicate", json!({"canvas": row.id, "copy": copy})));
        entry(ui, Icon::Copy, "Duplicate", None, copy, Ask::Duplicate(row.id));
        let private = self.is_private(row.id);
        let why_not = self.canvas_why_not("canvas.set_private", json!({"canvas": row.id, "private": !private}));
        let keep = MenuRow { name: "Keep private", ticked: Some(private), why_not: why_not.as_deref(), ..Default::default() }.show(ui, t);
        let keep = keep.on_hover_text(super::sharing::visible::KEEP_PRIVATE).clicked();
        entry(ui, Icon::Trash, "Remove", None, self.canvas_why_not("canvas.remove", json!({"canvas": row.id})), Ask::Remove(row.id));
        if keep {
            ask = Some(Ask::KeepPrivate(row.id, !private));
            ui.close();
        }
        ask
    }

    /// The field a canvas is renamed in: Enter or leaving it keeps the name, Escape doesn't.
    fn canvas_name_field(ui: &mut egui::Ui, t: &Tokens, row: &Listed, icon: Icon, words: Rect, list: &mut List) -> Option<Ask> {
        let naming = list.renaming.as_mut()?;
        let mut place = ui.new_child(egui::UiBuilder::new().max_rect(words).layout(egui::Layout::left_to_right(egui::Align::Center)));
        place.spacing_mut().item_spacing.x = t.space_s;
        // The picture stays where the row had it.
        place.add_space(controls::TILE_INSET);
        place.spacing_mut().interact_size.y = t.control_height;
        controls::tile(&mut place, t, controls::Tile::Kind(icon, t.text_muted), t.control_height);
        let id = egui::Id::new(("nodecraft.canvases.name", row.id));
        let edit = egui::TextEdit::singleline(&mut naming.text).id(id).char_limit(MAX_TITLE_BYTES).desired_width(f32::INFINITY);
        let field = place.add_field(edit);
        ui.ctx().accesskit_node_builder(field.id, |node| node.set_label(format!("New name of {}", row.title)));
        if std::mem::take(&mut naming.fresh) {
            field.request_focus();
            controls::select_all(ui, id, &naming.text);
            return None;
        }
        if field.has_focus() {
            return None;
        }
        let (text, canvas) = (std::mem::take(&mut naming.text), naming.canvas);
        list.renaming = None;
        let [enter, escape] = ui.input(|input| [egui::Key::Enter, egui::Key::Escape].map(|key| input.key_pressed(key)));
        if enter || escape {
            list.focus = Some(canvas);
        }
        // Without a name it keeps the one it has.
        (!escape && !text.trim().is_empty()).then_some(Ask::Name(canvas, text, enter))
    }

    fn canvas_ask(&mut self, ask: Ask) {
        match ask {
            Ask::Open(id) => self.open_canvas(id),
            Ask::New { sheet } => {
                self.create_canvas(sheet);
            }
            Ask::Rename(id) => self.name_canvas(id),
            Ask::Name(id, title, entered) => {
                if self.session.document().canvases().get(&id).is_some_and(|canvas| canvas.title() == title.trim()) {
                    return;
                }
                match self.session.dispatch("canvas.rename", &json!({"canvas": id, "title": title})) {
                    Ok(_) => self.notice = None,
                    Err(error) => {
                        self.notice = self.notices.error(sentence(&error.message));
                        if entered {
                            self.sheet.list.renaming = Some(Renaming { canvas: id, text: title, fresh: true });
                        }
                    }
                }
            }
            Ask::Duplicate(id) => {
                self.duplicate_canvas(id);
            }
            Ask::KeepPrivate(id, private) => self.keep_private(id, private),
            Ask::Remove(id) => {
                self.remove_canvas(id);
            }
        }
    }

    /// Opens the panel with canvas `id`'s name ready to be typed over.
    fn name_canvas(&mut self, id: CanvasId) {
        let Some(canvas) = self.session.document().canvases().get(&id) else { return };
        self.sheet.list.renaming = Some(Renaming { canvas: id, text: canvas.title().to_owned(), fresh: true });
        self.sheet.list.reveal = Some(id);
        self.sheet.open = true;
    }

    /// Remembers where the open canvas is looked at, before another is opened. A sheet has no such place.
    pub(super) fn keep_place(&mut self) {
        if !self.centred || self.on_sheet() {
            return;
        }
        let canvases = self.session.document().canvases();
        let places = &mut self.sheet.list.places;
        places.retain(|id, _| canvases.contains_key(id));
        places.insert(self.canvas, Place { middle: self.view.to_world(self.viewport.min, self.viewport.center()), zoom: self.view.zoom });
    }

    /// Looks at the canvas just opened as it was left; one not seen before centres on its cards.
    pub(super) fn return_to_place(&mut self) {
        self.centred = self.sheet.list.places.get(&self.canvas).is_some_and(|place| {
            let mut view = CanvasView { zoom: place.zoom, ..self.view };
            let found = view.center_on(self.viewport, f64::from(place.middle.x), f64::from(place.middle.y));
            if found {
                self.view = view;
            }
            found
        });
    }

    /// Forgets the places of another project's canvases, whose ids can be the same.
    pub(super) fn forget_places(&mut self) {
        self.sheet.list.places.clear();
    }

    /// Opens `canvas`, keeping the panel as it is: more may be done there.
    fn turn_to_canvas(&mut self, canvas: CanvasId) {
        let open = self.sheet.open;
        self.open_canvas(canvas);
        self.sheet.open = open;
        self.sheet.list.reveal = Some(canvas);
    }

    /// Adds a canvas, or a sheet, and opens it. In the panel its name can be typed at once.
    pub(super) fn create_canvas(&mut self, sheet: bool) -> bool {
        let (document, id) = (self.session.document(), self.fresh_canvas());
        let title = if sheet { canvas_cmds::new_sheet_title(document) } else { canvas_cmds::new_title(document) };
        let command = if sheet { "sheet.create" } else { "canvas.create" };
        match id.and_then(|id| self.session.dispatch(command, &json!({"canvas": id, "title": title})).map(|_| id)) {
            Ok(id) => {
                self.notice = None;
                self.turn_to_canvas(id);
                if self.sheet.open {
                    self.name_canvas(id);
                }
                true
            }
            Err(error) => {
                self.notice = self.notices.error(sentence(&error.message));
                false
            }
        }
    }

    /// Copies canvas `id` and opens the copy.
    pub(super) fn duplicate_canvas(&mut self, id: CanvasId) -> bool {
        let title = self.canvas_name(id);
        // What keeps a canvas from being removed now is what a copy doesn't get.
        let busy = self.session.enabled("canvas.remove", &json!({"canvas": id})).is_err_and(|error| error.kind == ErrorKind::Busy);
        match self.fresh_canvas().and_then(|copy| self.session.dispatch("canvas.duplicate", &json!({"canvas": id, "copy": copy})).map(|_| copy)) {
            Ok(copy) => {
                self.turn_to_canvas(copy);
                let mut text = format!("“{title}” is copied as “{}”.", self.canvas_name(copy));
                if busy {
                    text.push_str(" Running jobs and held results stay with the original.");
                }
                self.notice = self.notices.with_target(NoticeKind::Success, text, "Undo", Target::UndoCanvas(copy));
                true
            }
            Err(error) => {
                self.notice = self.notices.error(sentence(&error.message));
                false
            }
        }
    }

    /// Removes canvas `id`. An undo brings all of it back, so nothing is asked first.
    pub(super) fn remove_canvas(&mut self, id: CanvasId) -> bool {
        let title = self.canvas_name(id);
        if let Err(error) = self.session.dispatch("canvas.remove", &json!({"canvas": id})) {
            self.notice = self.notices.error(sentence(&error.message));
            return false;
        }
        self.leave_missing_canvas();
        let with =
            if self.set_publishing_aside() { " What you filled in to publish from it is kept while this project is open, and comes back with it." } else { "" };
        self.notice = self.notices.with_target(NoticeKind::Success, format!("“{title}” is removed.{with}"), "Undo", Target::UndoCanvas(id));
        true
    }

    /// Takes back the copy or the removal of canvas `id`, unless something was done after it.
    pub(super) fn undo_canvas(&mut self, id: CanvasId) {
        if !self.session.undoes_canvas(id) {
            self.notice = self.notices.warning("Something else was changed since. Undo that first, then this.");
            return;
        }
        match self.step_history("edit.undo") {
            Ok(()) => {
                self.notice = None;
                self.keep_canvas();
            }
            // It can go once its run is over, so the button stays.
            Err(error) if error.kind == ErrorKind::Busy => {
                self.notice = self.notices.with_target(NoticeKind::Warning, sentence(&error.message), "Undo", Target::UndoCanvas(id));
            }
            Err(error) => self.notice = self.notices.error(sentence(&error.message)),
        }
    }

    /// Runs `edit.undo` or `edit.redo` as the person asked for it in this window: a canvas it brings back
    /// is opened again, if it was open when it went. A step that would show a private canvas to the
    /// others in a live session is asked about first.
    pub(super) fn step_history(&mut self, command: &str) -> Result<(), Error> {
        if self.asks_before_step(command == "edit.redo") {
            return Ok(());
        }
        self.step_history_now(command)
    }

    /// The same, asked about or with nothing to ask.
    pub(super) fn step_history_now(&mut self, command: &str) -> Result<(), Error> {
        self.session.dispatch(command, &json!({}))?;
        self.sheet.list.stepped = true;
        Ok(())
    }

    /// Whether going to another canvas now would lose something typed or close an editor.
    pub(super) fn at_work(&self) -> bool {
        self.editors.values().any(EditorState::has_uncommitted)
            || self.bulk.has_uncommitted()
            || self.sheet_drafts_pending()
            || self.sheet.renaming.is_some()
            || self.app_mode.is_some()
            || self.mask_editor.is_some()
            || self.layer_editor.is_some()
            || self.deck_editor.is_some()
            || self.timeline_editor.is_some()
            || self.shader_editor.is_some()
    }

    /// Goes to canvas `id` from a notice about it.
    pub(super) fn show_canvas(&mut self, id: CanvasId) {
        if self.session.document().canvases().contains_key(&id) {
            self.open_canvas(id);
        } else {
            self.notice = self.notices.warning("That canvas is no longer in the project.");
        }
    }

    /// Runs a command about canvases chosen in the palette, on the open one; whether it ran. `None`
    /// for any other command.
    pub(super) fn canvas_command(&mut self, id: &str) -> Option<bool> {
        Some(match id {
            "canvas.create" => self.create_canvas(false),
            "sheet.create" => self.create_canvas(true),
            "canvas.duplicate" => self.duplicate_canvas(self.canvas),
            "canvas.remove" => self.remove_canvas(self.canvas),
            "canvas.rename" => {
                self.name_canvas(self.canvas);
                true
            }
            "canvas.set_private" => {
                self.keep_private(self.canvas, true);
                true
            }
            _ => return None,
        })
    }

    /// Params to ask with whether one of those can run now.
    pub(super) fn canvas_command_params(&self, id: &str) -> Option<serde_json::Value> {
        let fresh = || self.fresh_canvas().ok();
        Some(match id {
            "canvas.create" => json!({"canvas": fresh()?}),
            "sheet.create" => json!({"canvas": fresh()?, "title": "…"}),
            "canvas.duplicate" => json!({"canvas": self.canvas, "copy": fresh()?}),
            "canvas.remove" => json!({"canvas": self.canvas}),
            "canvas.rename" => json!({"canvas": self.canvas, "title": "…"}),
            "canvas.set_private" => json!({"canvas": self.canvas, "private": true}),
            _ => return None,
        })
    }

    /// Keeps the view on a canvas that exists: the open one can go by an undo, an agent, or someone
    /// sharing the project. When it comes back, the person's own undo goes back to it; if someone else
    /// did that, or there is something under way here, the view stays and a notice offers it.
    pub(super) fn keep_canvas(&mut self) {
        let stepped = std::mem::take(&mut self.sheet.list.stepped);
        if let Some(left) = self.sheet.list.left.take_if(|left| self.session.document().canvases().contains_key(left)) {
            self.notices.retract(OPEN_REMOVED, &mut self.notice);
            if stepped && !self.at_work() {
                self.turn_to_canvas(left);
            } else {
                let text = is_back(&self.canvas_name(left));
                self.notice = self.notices.with_target(NoticeKind::Info, text, "Open", Target::Canvas(left));
            }
        }
        if self.session.document().canvases().contains_key(&self.canvas) {
            self.sheet.present = Some(self.canvas);
        } else if self.sheet.present == Some(self.canvas) && self.leave_missing_canvas() {
            self.notify(NoticeKind::Info, OPEN_REMOVED);
        }
    }

    /// Goes to another canvas if the open one is gone: the plain one before it, else the project's
    /// first. Whether there was one.
    fn leave_missing_canvas(&mut self) -> bool {
        let canvases = self.session.document().canvases();
        if canvases.contains_key(&self.canvas) {
            return false;
        }
        let gone = self.canvas;
        let before = self.sheet.last_plain.filter(|id| canvases.contains_key(id));
        let Some(next) = before.or_else(|| home_canvas(self.session.document())) else { return false };
        self.turn_to_canvas(next);
        self.sheet.list.left = Some(gone);
        true
    }
}

#[cfg(test)]
pub(super) mod tests;
