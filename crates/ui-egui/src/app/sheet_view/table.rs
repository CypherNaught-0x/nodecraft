//! The sheet as a table: one row per Generate card. What picks a row, moves it and runs it stands at the
//! left and stays there however far the rest is scrolled, so it is always in reach.
use super::*;
use crate::controls::{Look, MenuRow, Tile};
use crate::type_roles::Role;
use egui::{Align2, UiBuilder};
use nodecraft_engine::run_jobs::names_a_charge;

/// The columns that scroll sideways and how wide each is, in parts of `sheet_column_width`. What is left
/// goes to the status, up to [`STATUS`], and then to the prompt.
const COLUMNS: [(&str, f32); 6] = [("Prompt", 1.5), ("Model", 1.1), ("Aspect", 0.75), ("References", 0.85), ("Result", 1.3), ("Status", 1.3)];
/// The most the status grows to: its longest line without a reason, what to do about a held row, fits on one.
const STATUS: f32 = 2.4;
/// How much of a prompt is shown while it isn't typed in.
const PROMPT_LINES: usize = 2;
/// The result without its picture, where the prompt needs the room more.
const SLIM_RESULT: f32 = 0.8;

/// Where everything in a row is, from its left edge.
struct Columns {
    /// The checkbox, the number and the row's own buttons.
    lead: f32,
    at: [egui::Rangef; 6],
    width: f32,
    /// The result shows its picture.
    pictures: bool,
}

impl Columns {
    fn of(room: f32, t: &Tokens) -> Self {
        let lead = t.sheet_index_width * 2.0 + t.min_target + t.card_row_height + t.space_xs * 2.0 + t.space_s;
        let sum = |pictures: bool| COLUMNS.iter().enumerate().map(|(n, column)| Self::share(n, column.1, pictures)).sum::<f32>() * t.sheet_column_width;
        let pictures = room - lead >= sum(true);
        let spare = (room - lead - sum(pictures)).max(0.0);
        let status = (spare / 3.0).min((STATUS - COLUMNS.last().map_or(0.0, |column| column.1)) * t.sheet_column_width);
        let mut left = lead;
        let mut at = [egui::Rangef::NOTHING; 6];
        for (n, ((_, share), at)) in COLUMNS.iter().zip(&mut at).enumerate() {
            let more = match n {
                0 => spare - status,
                5 => status,
                _ => 0.0,
            };
            let wide = Self::share(n, *share, pictures) * t.sheet_column_width + more;
            *at = egui::Rangef::new(left, left + wide);
            left += wide;
        }
        Self { lead, at, width: left, pictures }
    }

    fn share(n: usize, share: f32, pictures: bool) -> f32 {
        if n == 4 && !pictures { SLIM_RESULT } else { share }
    }
}

/// How a row's last run went, or how far the one under way is.
struct Says {
    icon: Icon,
    color: egui::Color32,
    words: String,
}

impl NodeCraftApp {
    pub(super) fn sheet_rows_table(&mut self, ui: &mut egui::Ui, t: &Tokens, rows: &Rows, shown: &[usize], actions: &mut Vec<Action>) {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let columns = Columns::of(ui.available_width(), t);
        let (head, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), t.control_height), Sense::hover());
        let ids: Vec<NodeId> = rows.rows.iter().map(|row| row.id).collect();
        let chosen = ids.iter().filter(|id| self.selection.contains(**id)).count();
        let every = chosen == ids.len();
        let mut corner = ui.new_child(UiBuilder::new().id_salt("sheet_all").max_rect(head));
        let place = Vec2::new(t.sheet_index_width, t.control_height);
        let some = if every { Some(true) } else { (chosen == 0).then_some(false) };
        if controls::tick_all(&mut corner, t, header::all_name(every), some, place).on_hover_text(header::all_name(every)).clicked() {
            actions.push(Action::Select(if every { Vec::new() } else { ids }));
        }

        let last = rows.rows.len().saturating_sub(1);
        if shown.is_empty() {
            controls::empty(ui, t, Icon::Search, "No rows match the filter.", "Try other words, or show all statuses.", None);
        }
        let out = egui::ScrollArea::both().id_salt("sheet_table").auto_shrink([false, false]).show_rows(ui, t.sheet_row_height, shown.len(), |ui, range| {
            ui.set_min_width(columns.width);
            for index in shown.iter().skip(range.start).take(range.len()) {
                if let Some(row) = rows.rows.get(*index) {
                    self.sheet_row(ui, t, &columns, head.left(), *index, last, row, actions);
                }
            }
        });

        // The words over the columns move sideways with them, and go under those that stay.
        let painter = ui.painter().with_clip_rect(head.intersect(ui.clip_rect()));
        let word = |painter: &egui::Painter, x: f32, align: Align2, word: &str| {
            painter.text(Pos2::new(x, head.center().y), align, word, Role::Label.format(t.text_muted).font_id, t.text_muted);
        };
        word(&painter, head.left() + t.sheet_index_width * 2.0, Align2::RIGHT_CENTER, "#");
        let scrolls = painter.with_clip_rect(painter.clip_rect().with_min_x(head.left() + columns.lead));
        for ((name, _), at) in COLUMNS.iter().zip(&columns.at) {
            word(&scrolls, head.left() - out.state.offset.x + at.min + t.space_s, Align2::LEFT_CENTER, name);
        }
        let line = egui::Stroke::new(t.stroke_hairline, t.hairline);
        ui.painter().hline(head.x_range(), head.bottom(), line);
        if out.state.offset.x > 0.0 {
            ui.painter().vline(head.left() + columns.lead, head.top()..=out.inner_rect.bottom(), line);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sheet_row(&mut self, ui: &mut egui::Ui, t: &Tokens, columns: &Columns, left: f32, index: usize, last: usize, row: &Row, actions: &mut Vec<Action>) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(columns.width, t.sheet_row_height), Sense::hover());
        let clip = ui.clip_rect();
        let band = Rect::from_x_y_ranges(egui::Rangef::new(left, clip.right()), rect.y_range());
        let chosen = self.selection.contains(row.id);
        if chosen {
            ui.painter().rect_filled(band, 0.0, t.control_fill_hover);
            ui.painter().rect_filled(band.with_max_x(band.left() + t.stroke_strong), 0.0, t.accent);
        } else if ui.rect_contains_pointer(band) {
            ui.painter().rect_filled(band, 0.0, t.card_head);
        }
        ui.painter().hline(band.x_range(), band.bottom(), egui::Stroke::new(t.stroke_hairline, t.hairline));

        let lead = Rect::from_min_size(Pos2::new(left, rect.top()), Vec2::new(columns.lead, rect.height()));
        let mut own = ui.new_child(UiBuilder::new().id_salt(("sheet_lead", row.id)).max_rect(lead));
        self.sheet_row_lead(&mut own, t, index, last, row, actions);

        let mut rest = ui.new_child(UiBuilder::new().id_salt(("sheet_cells", row.id)).max_rect(rect));
        rest.set_clip_rect(clip.with_min_x(clip.left().max(lead.right())));
        self.sheet_row_cells(&mut rest, t, columns, index, row, actions);
    }

    /// What stays at the left: the checkbox, the number, what moves the row and what runs it.
    fn sheet_row_lead(&mut self, ui: &mut egui::Ui, t: &Tokens, index: usize, last: usize, row: &Row, actions: &mut Vec<Action>) {
        let number = index.saturating_add(1);
        let height = ui.max_rect().height();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let mut chosen = self.selection.contains(row.id);
            // Named for screen readers: a bare checkbox is announced as nothing (#1118).
            let tick = controls::tick(ui, t, &format!("Select row {number}"), &mut chosen, Vec2::new(t.sheet_index_width, height));
            if tick.on_hover_text("Select this row").changed() {
                self.selection.toggle(row.id);
            }
            let (place, response) = ui.allocate_exact_size(Vec2::new(t.sheet_index_width, height), Sense::hover());
            words(ui, t, place, &response, &number.to_string(), Words { color: t.text_muted, right: true, ..Words::BODY });
            ui.add_space(t.space_xs);
            let (steps, _) = ui.allocate_exact_size(Vec2::new(t.min_target, height), Sense::hover());
            let steps = Rect::from_center_size(steps.center(), Vec2::new(t.min_target, t.min_target * 2.0));
            let mut steps = ui.new_child(UiBuilder::new().id_salt("steps").max_rect(steps).layout(egui::Layout::top_down(egui::Align::Center)));
            steps.spacing_mut().item_spacing.y = 0.0;
            for (icon, name, about, to, why_not) in [
                (Icon::Up, "Up", "Move this row up", index.saturating_sub(1), (index == 0).then_some("This row is already first")),
                (Icon::Down, "Down", "Move this row down", number, (index >= last).then_some("This row is already last")),
            ] {
                if controls::small_tool(&mut steps, t, icon, name, why_not).on_hover_text(about).clicked() {
                    actions.push(Action::Move(row.id, to));
                }
            }
            ui.add_space(t.space_xs);
            if controls::tool_button(ui, t, Icon::Play, "Run", None, "Quote this row, then run it", None).clicked() {
                actions.push(Action::Run(vec![row.id]));
            }
        });
    }

    fn sheet_row_cells(&mut self, ui: &mut egui::Ui, t: &Tokens, columns: &Columns, index: usize, row: &Row, actions: &mut Vec<Action>) {
        let rect = ui.max_rect();
        let number = index.saturating_add(1);
        let [prompt, model, aspect, references, result, status] =
            columns.at.map(|at| Rect::from_x_y_ranges(egui::Rangef::new(rect.left() + at.min, rect.left() + at.max), rect.y_range()));

        self.sheet_prompt(ui, t, columns.lead, prompt.shrink2(Vec2::new(0.0, t.space_xs)), row, actions);

        let named = if row.model.is_empty() { "No model".to_owned() } else { line(&row.model) };
        let button = choice(ui, t, columns.lead, model, ("model", row.id), &named, |ui, _| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), format!("Model of row {number}: {named}"))
        });
        if button.on_hover_text(format!("{named}\nChange this row's model")).clicked() {
            // A row in the selection changes with the rest of it; any other row alone.
            let rows = if self.selection.contains(row.id) { self.selection.nodes().iter().copied().collect() } else { vec![row.id] };
            actions.push(Action::Model(rows));
        }

        match &row.aspect {
            Some(ratio) => {
                let shown = ratio.options.iter().find(|(value, _)| *value == ratio.current).map_or("Default", |(_, label)| label.as_str());
                let button = choice(ui, t, columns.lead, aspect, ("aspect", row.id), shown, |ui, shown| {
                    let mut info = egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, ui.is_enabled(), format!("Aspect of row {number}"));
                    info.current_text_value = Some(shown.to_owned());
                    info
                });
                crate::stock::menu_popup(egui::Popup::menu(&button)).show(|ui| {
                    for (value, name) in &ratio.options {
                        let chosen = *value == ratio.current;
                        if (MenuRow { name, chosen: Some(chosen), ..Default::default() }).show(ui, t).clicked() && !chosen {
                            actions.push(Action::Param(row.id, ratio.name.clone(), Value::Text(value.clone())));
                        }
                    }
                });
            }
            None => {
                cell(ui, t, aspect, ("aspect", row.id), "Not offered", Words::muted(t)).on_hover_text("This row's model has no aspect-ratio setting");
            }
        }

        match &row.problem {
            Some(why) => {
                let said = format!("No mode fits: {}", row.references);
                let place = signed(ui, t, references, Icon::Error, t.danger);
                cell(ui, t, place, ("references", row.id), &said, Words::HINT).on_hover_text(format!("This row can't run as wired: {why}"));
            }
            None => {
                let look = if row.wired { Words::BODY } else { Words::muted(t) };
                cell(ui, t, references, ("references", row.id), &row.references, look).on_hover_text("Shared references are wired into every row");
            }
        }

        let place = if columns.pictures {
            let picture =
                Rect::from_center_size(Pos2::new(result.left() + t.space_s + t.object_picture / 2.0, result.center().y), Vec2::splat(t.object_picture));
            self.sheet_thumbnail(ui, t, picture, row);
            result.with_min_x(picture.right())
        } else {
            result
        };
        let (said, color) = match row.result.as_str() {
            "complete" if row.stale => ("Out of date", t.stale),
            "complete" => ("Done", t.text),
            "partial" => ("Partial", t.stale),
            _ => ("Not run", t.text_muted),
        };
        // A row run more than once keeps its older results: which one is active, of how many.
        let said = match row.position {
            Some(position) if row.results > 1 => format!("{said} {position}/{}", row.results),
            _ => said.to_owned(),
        };
        cell(ui, t, place, ("result", row.id), &said, Words { color, ..Words::BODY })
            .on_hover_text("Each run adds a result; older ones stay in the row's history");

        if let Some(says) = self.row_status(row.id, t) {
            let place = signed(ui, t, status, says.icon, says.color);
            cell(ui, t, place, ("status", row.id), &says.words, Words::HINT);
        }
    }

    /// The row's prompt: two lines of it, and once it is being typed in, all of it to scroll through.
    fn sheet_prompt(&mut self, ui: &mut egui::Ui, t: &Tokens, lead: f32, place: Rect, row: &Row, actions: &mut Vec<Action>) {
        let id = egui::Id::new(("sheet_prompt", row.id));
        let typing = ui.memory(|memory| memory.has_focus(id));
        let over = ui.is_enabled() && ui.rect_contains_pointer(place);
        ui.painter().rect_filled(place, t.control_radius, t.card_fill);
        // All of the ground takes the press, not only the lines on it.
        if ui.interact(place, id.with("ground"), Sense::click()).clicked() {
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        let mut text = self.sheet.drafts.get(&row.id).cloned().unwrap_or_else(|| row.prompt.clone());
        let tall = Role::Body.line_height() * PROMPT_LINES as f32;
        let lines = Rect::from_center_size(place.center(), Vec2::new(place.width() - t.space_s * 2.0, tall));
        let mut inner = ui.new_child(UiBuilder::new().id_salt("prompt").max_rect(lines));
        let mut area = egui::ScrollArea::vertical().id_salt("text").max_height(tall).auto_shrink([false, false]);
        if !typing {
            area = area.vertical_scroll_offset(0.0).scroll_source(egui::scroll_area::ScrollSource::NONE);
        }
        area = area.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        let cut = std::cell::Cell::new(false);
        let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| {
            let mut job = egui::text::LayoutJob::single_section(text.as_str().to_owned(), Role::Body.format(t.text));
            job.wrap.max_width = wrap;
            if !typing {
                job.wrap.max_rows = PROMPT_LINES;
            }
            let galley = ui.painter().layout_job(job);
            cut.set(galley.elided);
            galley
        };
        let out = area.show(&mut inner, |ui| {
            let edit = egui::TextEdit::multiline(&mut text).id(id).desired_rows(1).desired_width(f32::INFINITY).hint_text("Prompt");
            ui.add(
                edit.frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .min_size(Vec2::new(0.0, tall))
                    .vertical_align(egui::Align::Center)
                    .layouter(&mut layouter),
            )
        });
        let field = out.inner;
        // Its edge says that it is a field: in the light theme its ground alone hardly would.
        let stroke =
            if typing { ui.visuals().selection.stroke } else { egui::Stroke::new(t.stroke_hairline, if over { t.control_stroke } else { t.button_stroke }) };
        ui.painter().rect_stroke(place, t.control_radius, stroke, egui::StrokeKind::Inside);
        if field.gained_focus() {
            show_beside(ui, lead, place);
        }
        if field.has_focus() {
            self.sheet.drafts.insert(row.id, text);
        } else {
            // Committed as the field loses focus, before any button clicked to leave it. Escape
            // leaves the field too, so it commits rather than cancels.
            self.sheet.drafts.remove(&row.id);
            if field.lost_focus() && text != row.prompt {
                actions.push(Action::Prompt(self.canvas, row.id, text));
            } else if cut.get() {
                field.on_hover_text(&row.prompt);
            }
        }
    }

    /// What the row's active result looks like. The words beside it say how it went.
    fn sheet_thumbnail(&mut self, ui: &egui::Ui, t: &Tokens, place: Rect, row: &Row) {
        if !ui.is_rect_visible(place) {
            return;
        }
        let blank = |ui: &egui::Ui| ui.painter().rect_filled(place, t.control_radius, t.prompt_fill);
        match &row.preview {
            Preview::Image(asset) => {
                let edge = place.width() * ui.ctx().pixels_per_point();
                let assets = self.session.assets();
                match self.previews.request_asset(ui.ctx(), asset, edge, || assets.preview_read(asset)) {
                    crate::preview::Preview::Ready { texture, size, .. } => Tile::Picture(texture, size).paint(ui, place, false, t),
                    crate::preview::Preview::Pending => drop(blank(ui)),
                    crate::preview::Preview::Unavailable(_) => Tile::Kind(Icon::Image, t.text_muted).paint(ui, place, false, t),
                }
            }
            Preview::Text(_) => Tile::Kind(Icon::Text, t.wire(Modality::Text)).paint(ui, place, false, t),
            Preview::Nothing if row.generation.is_some() => Tile::Kind(Icon::File, t.text_muted).paint(ui, place, false, t),
            Preview::Nothing => {
                ui.painter().rect_stroke(place, t.control_radius, egui::Stroke::new(t.stroke_hairline, t.button_stroke), egui::StrokeKind::Inside);
            }
        }
    }

    /// The row's live run status, or the reason its last run failed.
    fn row_status(&self, id: NodeId, t: &Tokens) -> Option<Says> {
        let runs = self.runs.as_ref()?;
        let says = |icon, color, words: String| Some(Says { icon, color, words });
        if let Some(status) = runs.card_status(self.canvas, id) {
            return says(Icon::Clock, t.text_muted, status);
        }
        let card = runs.card(self.canvas, id);
        if card.held {
            return says(Icon::Wallet, t.stale, "Held: place or discard in Queue".to_owned());
        }
        if let Some(reason) = runs.failure(self.canvas, id) {
            let words = match (card.maybe_charged, card.open_charge) {
                // What "Retry failed" leaves out says why.
                (true, true) if !names_a_charge(&line(reason)) => format!("{} (may already have been charged)", line(reason)),
                (true, false) => format!("{} (it was charged)", line(reason)),
                _ => line(reason),
            };
            return says(Icon::Error, t.danger, words);
        }
        if card.cancelled {
            let words = match (card.maybe_charged, card.open_charge) {
                (true, true) => "Cancelled after it was sent (cost unresolved)",
                (true, false) => "Cancelled after it was sent (it was charged)",
                _ => "Cancelled",
            };
            return says(Icon::Stop, t.text_muted, words.to_owned());
        }
        None
    }
}

/// How the words of a cell are written.
#[derive(Clone, Copy)]
struct Words {
    role: Role,
    /// Clear stands for the colour of all words.
    color: egui::Color32,
    lines: usize,
    right: bool,
}

impl Words {
    const BODY: Self = Self { role: Role::Body, color: egui::Color32::TRANSPARENT, lines: 1, right: false };
    /// Two smaller lines, for a sentence.
    const HINT: Self = Self { role: Role::Hint, lines: 2, ..Self::BODY };

    fn muted(t: &Tokens) -> Self {
        Self { color: t.text_muted, ..Self::BODY }
    }
}

/// Writes `text` into `place` as a label, in the middle of its height, and says all of it on hover when
/// it is cut.
fn words(ui: &egui::Ui, t: &Tokens, place: Rect, response: &egui::Response, text: &str, look: Words) -> bool {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text));
    if !ui.is_rect_visible(place) {
        return false;
    }
    let color = if look.color == egui::Color32::TRANSPARENT { t.text } else { look.color };
    let mut job = egui::text::LayoutJob::single_section(text.to_owned(), look.role.format(color));
    job.wrap = egui::text::TextWrapping { max_width: place.width().max(0.0), max_rows: look.lines, ..Default::default() };
    let galley = ui.painter().layout_job(job);
    let left = if look.right { place.right() - galley.size().x } else { place.left() };
    let elided = galley.elided;
    ui.painter().galley(Pos2::new(left, place.center().y - galley.size().y / 2.0), galley, color);
    elided
}

/// A cell that only says something.
fn cell(ui: &mut egui::Ui, t: &Tokens, place: Rect, id: (&str, NodeId), text: &str, look: Words) -> egui::Response {
    let inner = place.shrink2(Vec2::new(t.space_s, 0.0));
    let response = ui.interact(inner, ui.id().with(id), Sense::hover());
    if words(ui, t, inner, &response, text, look) { response.on_hover_text(text) } else { response }
}

/// Paints the sign before a cell's words, and returns the rest of the cell.
fn signed(ui: &egui::Ui, t: &Tokens, place: Rect, icon: Icon, color: egui::Color32) -> Rect {
    let side = Vec2::splat(t.icon_size);
    let sign = Rect::from_center_size(Pos2::new(place.left() + t.space_s + side.x / 2.0, place.center().y), side);
    icon.paint(ui.ctx(), ui.painter(), sign, color, t);
    place.with_min_x(sign.right())
}

/// A cell that opens something to choose from: its words, and a small arrow. `info` names it for a
/// screen reader. The caller opens it.
fn choice(
    ui: &mut egui::Ui,
    t: &Tokens,
    lead: f32,
    place: Rect,
    id: (&str, NodeId),
    shown: &str,
    info: impl Fn(&egui::Ui, &str) -> egui::WidgetInfo,
) -> egui::Response {
    let place = Rect::from_center_size(place.center(), Vec2::new(place.width() - t.space_xs, t.control_height));
    let place = place.translate(Vec2::new(-t.space_xs / 2.0, 0.0));
    let response = ui.interact(place, ui.id().with(id), Sense::click());
    response.widget_info(|| info(ui, shown));
    if response.gained_focus() {
        show_beside(ui, lead, place);
    }
    if ui.is_rect_visible(place) {
        let quiet = controls::ground(ui, &response, place, Look::Quiet, false, t);
        let side = Vec2::splat(t.icon_small_size);
        let arrow = Rect::from_center_size(Pos2::new(place.right() - t.space_s - side.x / 2.0, place.center().y), side);
        Icon::Down.paint(ui.ctx(), ui.painter(), arrow, quiet, t);
        let words = controls::cut(ui, shown, Role::Body.weight(400.0), (arrow.left() - t.space_xs - place.left() - t.space_s).max(0.0));
        ui.painter().galley(Pos2::new(place.left() + t.space_s, place.center().y - words.size().y / 2.0), words, t.text);
        controls::ring_inside(ui, &response, place, f32::from(t.control_radius), t);
    }
    response
}

/// Scrolls the table until `place` is in view, clear of what stays at the left of it.
fn show_beside(ui: &egui::Ui, lead: f32, place: Rect) {
    ui.scroll_to_rect(place.with_min_x(place.left() - lead), None);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The prompt has the room nothing else needs; the pictures go before anything scrolls.
    #[test]
    fn the_columns_fill_the_table() {
        let t = &crate::theme::DARK;
        for room in [240.0, 560.0, 900.0, 916.0, 1000.0, 1356.0, 2400.0] {
            let columns = Columns::of(room, t);
            assert!(columns.width >= room - 0.01, "at {room}");
            assert!(columns.at.windows(2).all(|pair| pair[0].max == pair[1].min), "at {room}");
            assert!(columns.at[0].span() >= t.sheet_column_width * 1.5 - 0.01, "at {room}");
            assert!(columns.width <= room + 0.01 || !columns.pictures, "at {room}");
            let status = columns.at[5].span();
            assert!((t.sheet_column_width * 1.3 - 0.01..=t.sheet_column_width * STATUS + 0.01).contains(&status), "at {room}: {status}");
            assert!(room < 1356.0 || status >= t.sheet_column_width * 2.0, "at {room} a reason has room: {status}");
        }
    }
}
