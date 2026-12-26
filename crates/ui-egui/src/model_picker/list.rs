//! The picker's list. Every row has a height that is known before it is drawn, so only those in view
//! are laid out (a server can list thousands) and any of them can be scrolled to at once.
use super::{ModelPicker, Outcome, Row, ServerSection, details, hidden_note, price, unready_note};
use crate::controls::{self, Look, MenuRow, ObjectRow, Size, Tile};
use crate::icons::Icon;
use crate::stock::StockUi as _;
use crate::theme::Tokens;
use crate::type_roles::Role;
use nodecraft_catalog::{Catalog, ModelDescriptor};
use nodecraft_engine::provider_names::provider_name;

/// Shown whatever is listed: no price here is what a run will cost.
const RATES: &str = "Model rates only. Run quotes and budgets are checked separately.";

/// How tall the details are, with the room for it.
const DETAILS: f32 = 200.0;

/// What the pointer or the keyboard did to a row.
#[derive(Default)]
pub(super) struct Touched {
    chosen: bool,
    /// The pointer moved onto it, or the keyboard did.
    came: bool,
    refresh: bool,
}

impl Touched {
    fn by(ui: &egui::Ui, response: &egui::Response) -> Self {
        // Not a list that scrolls under a pointer at rest: that would take the row Enter chooses
        // away from under the arrow keys.
        let moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        Self { chosen: response.clicked(), came: (moved && response.contains_pointer()) || response.gained_focus(), refresh: false }
    }
}

impl ModelPicker {
    /// The list, and below it the details when they are asked for. Without a footer below it, its
    /// notes end the list.
    pub(super) fn list(&mut self, ui: &mut egui::Ui, catalog: &Catalog, footer_below: bool, t: &Tokens) -> Option<Outcome> {
        ui.add_space(crate::floating::margin(ui.ctx(), t).min(t.space_m));
        crate::floating::rule(ui, t);
        let mut room = ui.available_size();
        let details = if self.details { (room.y / 2.0).min(DETAILS) } else { 0.0 };
        room.y = (room.y - details).max(0.0);
        let mut done = None;
        let (place, _) = ui.allocate_exact_size(room, egui::Sense::hover());
        // To the panel's edges: a row is wider than the words above it by its own inset, and the bar
        // has the margin beside the rows for itself.
        let margin = crate::floating::margin(ui.ctx(), t);
        let mut wide = ui.new_child(egui::UiBuilder::new().max_rect(place.expand2(egui::vec2(margin, 0.0))));
        wide.spacing_mut().scroll.floating_allocated_width = 0.0;
        if place.height() < 1.0 {
            // No room for any row: asking to scroll to one would never end.
            self.reveal = None;
        } else {
            let list = egui::ScrollArea::vertical().id_salt("models").auto_shrink([false, false]).max_height(place.height()).min_scrolled_height(0.0);
            list.show(&mut wide, |ui| done = self.rows(ui, catalog, footer_below, margin, t));
        }
        if details > 0.0 {
            crate::floating::rule(ui, t);
            let at = self.pointed.or_else(|| self.highlighted_row()).and_then(|at| self.rows.get(at).copied());
            let room = ui.available_height();
            crate::floating::scrolled(ui, room, t, |ui| {
                ui.spacing_mut().item_spacing.y = t.space_xs;
                ui.add_space(t.space_s);
                match (at, &self.server) {
                    (Some(Row::Model(index)), _) => {
                        if let Some(choice) = self.choices.get(index)
                            && let Some(model) = catalog.get(&choice.id)
                        {
                            details::of_model(ui, model, choice.unavailable.as_deref(), self.listed.get(&model.id), t);
                        }
                    }
                    (Some(row), Some(server)) => details::of_server(ui, server, row, t),
                    _ => {
                        ui.label(Role::Hint.text("Nothing here can be chosen.", t.text_muted));
                    }
                }
                ui.add_space(t.space_m);
            });
        }
        done
    }

    /// The rows in view, in the scrolled area. Returns what was asked for.
    fn rows(&mut self, ui: &mut egui::Ui, catalog: &Catalog, footer_below: bool, margin: f32, t: &Tokens) -> Option<Outcome> {
        ui.spacing_mut().item_spacing.y = 0.0;
        // Where even one row has no room, lower ones that say only a name and a price.
        let low = ui.clip_rect().height() < t.object_row_low;
        let height = |row: Row| match row {
            Row::Model(_) | Row::ServerModel(..) | Row::Workflow(_) if low => t.control_height,
            Row::Model(_) | Row::ServerModel(..) | Row::Workflow(_) => t.object_row_low,
            Row::Provider(_) | Row::ServerGroup(_) => controls::section_height(t),
            Row::Server | Row::Workflows => controls::section_height(t) + NOTE + t.space_xs,
            Row::Missing(_) => MISSING,
        };
        let total: f32 = self.rows.iter().map(|row| height(*row)).sum();
        let (all, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), total), egui::Sense::hover());
        let view = ui.clip_rect();
        let mut done = None;
        let mut came = None;
        let mut top = all.top();
        let on = self.highlighted_row();
        for (at, row) in self.rows.iter().copied().enumerate() {
            let choice = row.is_choice();
            let inset = if choice { t.space_s } else { margin };
            let rect = egui::Rect::from_min_size(egui::pos2(all.left() + inset, top), egui::vec2((all.width() - inset * 2.0).max(0.0), height(row)));
            top = rect.bottom();
            if self.reveal == Some(at) {
                // Near either end the head before it, or the notes after it, are worth seeing too.
                ui.scroll_to_rect(rect, Some(egui::Align::Center));
            }
            if rect.top() > view.bottom() || rect.bottom() < view.top() {
                continue;
            }
            let mut place = ui.new_child(egui::UiBuilder::new().id_salt(("row", at)).max_rect(rect));
            let lit = on == Some(at);
            let touched = match row {
                Row::Provider(index) | Row::Model(index) => {
                    let Some(chosen) = self.choices.get(index) else { continue };
                    let Some(model) = catalog.get(&chosen.id) else {
                        done = Some(Outcome::CatalogChanged);
                        continue;
                    };
                    if choice {
                        self.model_row(&mut place, model, chosen.unavailable.as_deref(), lit, low, t)
                    } else {
                        controls::section_head(&mut place, t, provider_name(&model.provider), self.setups.mark(&model.provider));
                        Touched::default()
                    }
                }
                _ => self.server.as_ref().map_or_else(Touched::default, |server| server_row(&mut place, server, row, lit, low, t)),
            };
            if touched.refresh {
                done = Some(Outcome::RefreshServer);
            } else if touched.chosen {
                done = self.outcome(catalog, at);
            }
            if touched.came {
                came = Some(at);
            }
        }
        self.reveal = None;
        if let Some(at) = came {
            if self.outcome(catalog, at).is_some() {
                self.highlight(at);
            } else {
                self.pointed = Some(at);
            }
        }
        // Clear of the line below the list, which the outline of the one in use would touch.
        ui.add_space(t.space_xs);
        if !self.rows.iter().any(|row| row.is_choice()) {
            let (title, hint) = match self.unready {
                0 => ("No matching models", "Try another word."),
                _ => ("No model is ready", "Add an API key or a ComfyUI server, or choose Fits for every model this card can take."),
            };
            controls::empty(ui, t, Icon::Search, title, hint, None);
        }
        if !footer_below {
            let place = ui.available_rect_before_wrap().shrink2(egui::vec2(margin, 0.0));
            let mut place = ui.new_child(egui::UiBuilder::new().max_rect(place));
            place.add_space(t.space_s);
            if notes(&mut place, (self.hidden, self.unready), self.cards, t) {
                self.show_more(catalog);
            }
            place.add_space(t.space_s);
            ui.allocate_rect(place.min_rect(), egui::Sense::hover());
        }
        done
    }

    pub(super) fn model_row(&self, ui: &mut egui::Ui, model: &ModelDescriptor, unavailable: Option<&str>, lit: bool, low: bool, t: &Tokens) -> Touched {
        let [amount, unit] = self.listed.get(&model.id).and_then(price::listed_parts).unwrap_or_else(|| price::price_parts(model));
        let time = price::usual_time(model.latency_s);
        let below = if unit.is_empty() { time } else { format!("{unit}, {time}") };
        // The day it ends decides more than what it is good at.
        let hint = model.retires.as_ref().map_or_else(|| model.description.clone(), |retires| format!("Ends {}. {}", retires.on, model.description));
        let why_not = unavailable.map(crate::palette::sentence);
        // Its provider stands above the rows, and its name before the hint.
        let provider = provider_name(&model.provider);
        let name = own_name(&model.label, &model.provider);
        let brief = without_name(&hint, name);
        let row = ObjectRow {
            picture: Tile::Letter(provider),
            name: &model.label,
            hint: &hint,
            short: Some([name, &brief]),
            right: [&amount, &below],
            chosen: self.current.contains(&model.id).then_some("In use"),
            lit,
            why_not: why_not.as_deref(),
            low: true,
        };
        let rate = [amount.as_str(), unit.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
        let response = shown(ui, row, &rate, low, t);
        Touched::by(ui, &response)
    }
}

/// A model's label without the provider in brackets after it: "FLUX.2 max (BFL)" under Black Forest Labs.
/// Brackets that say something else, such as who runs it, stay.
pub(super) fn own_name<'a>(label: &'a str, provider: &str) -> &'a str {
    let Some((name, inside)) = label.strip_suffix(')').and_then(|label| label.rsplit_once(" (")) else { return label };
    let inside = inside.to_lowercase();
    let known = provider == inside || provider_name(provider).to_lowercase().contains(&inside);
    if known && !name.is_empty() && !inside.is_empty() { name } else { label }
}

/// A description without the model's name at its start.
pub(super) fn without_name(text: &str, name: &str) -> String {
    let rest = text.get(..name.len()).filter(|start| start.eq_ignore_ascii_case(name)).and_then(|_| text.get(name.len()..));
    // Only a whole word, followed by more words: "FLUX.2 pro image generation", "FLUX.2 max, the best".
    match rest.and_then(|rest| rest.strip_prefix(", ").or_else(|| rest.strip_prefix(' '))) {
        Some(rest) if !rest.is_empty() => crate::palette::sentence(rest),
        _ => text.to_owned(),
    }
}

/// A row, or a lower one with its name, whether it is the one in use, and `price`: the whole rate,
/// with what it is for.
fn shown(ui: &mut egui::Ui, row: ObjectRow<'_>, price: &str, low: bool, t: &Tokens) -> egui::Response {
    if !low {
        return row.show(ui, t);
    }
    let facts: Vec<&str> = row.chosen.into_iter().chain([price]).filter(|fact| !fact.is_empty()).collect();
    let facts = facts.join(", ");
    MenuRow {
        icon: row.chosen.map(|_| Icon::Check),
        name: row.name,
        detail: Some(facts.as_str()).filter(|facts| !facts.is_empty()),
        open: row.lit,
        why_not: row.why_not,
        ..Default::default()
    }
    .show(ui, t)
}

/// The line under a head that says where its rows come from.
const NOTE: f32 = 20.0;
/// A checkpoint that is gone: its name, and what to do.
const MISSING: f32 = 44.0;

/// Draws one row of the ComfyUI server section.
fn server_row(ui: &mut egui::Ui, server: &ServerSection, row: Row, lit: bool, low: bool, t: &Tokens) -> Touched {
    let quiet = |ui: &mut egui::Ui, text: &str| {
        ui.add(egui::Label::new(Role::Hint.text(text, t.text_muted)).truncate());
    };
    let nothing = Touched::default();
    match row {
        Row::Server => {
            let place = ui.max_rect();
            let mut refresh = false;
            let mut right = place.right();
            if server.can_refresh {
                let button = controls::button("Refresh").name("Refresh server models").look(Look::Quiet).size(Size::Card);
                let size = egui::vec2(button.width(ui, t), t.card_row_height);
                // Its words end where the prices below it do.
                let corner = egui::pos2(place.right() + t.space_xs - size.x, place.top() + t.space_xs);
                right = corner.x;
                refresh =
                    button.show(&mut ui.new_child(egui::UiBuilder::new().id_salt("refresh").max_rect(egui::Rect::from_min_size(corner, size))), t).clicked();
            }
            let mut words = ui.new_child(egui::UiBuilder::new().max_rect(place.with_max_x(right)));
            controls::section_head(&mut words, t, &server.heading(), "");
            if let Some(error) = &server.error {
                let error = format!("Couldn't list the server's models: {error}");
                problem(ui, Icon::Error, &error, t.danger, t);
            } else if server.read {
                quiet(ui, "From the server's last read, not the catalog. Free: runs on your own server.");
            } else {
                quiet(ui, "Read the server to list its own checkpoints, LoRAs and other models here.");
            }
            Touched { refresh, ..nothing }
        }
        Row::Missing(index) => {
            if let Some(name) = server.missing.get(index) {
                ui.add_space(t.space_xs);
                problem(ui, Icon::Warning, &format!("Missing on the server: {name}"), t.stale, t);
                quiet(ui, "The card keeps it, but won't run until the server has it. Or choose another.");
            }
            nothing
        }
        Row::ServerGroup(g) => {
            if let Some(group) = server.groups.get(g) {
                let more = if group.more > 0 { format!("{} more not listed", group.more) } else { String::new() };
                controls::section_head(ui, t, &group.label, &more);
            }
            nothing
        }
        Row::ServerModel(g, e) => {
            let Some(entry) = server.groups.get(g).and_then(|group| group.entries.get(e)) else { return nothing };
            let free = if entry.unavailable.is_none() { controls::FREE } else { "" };
            let row = ObjectRow {
                picture: Tile::Letter(&entry.name),
                name: &entry.name,
                hint: &entry.detail,
                right: [free, ""],
                chosen: entry.current.then_some("In use"),
                lit,
                why_not: entry.unavailable.as_deref(),
                low: true,
                ..Default::default()
            };
            let response = shown(ui, row, free, low, t);
            Touched::by(ui, &response)
        }
        Row::Workflows => {
            controls::section_head(ui, t, "Imported ComfyUI workflows", "");
            quiet(ui, "Choosing one places a copy of its card, with its saved fields, beside this one.");
            nothing
        }
        Row::Workflow(index) => {
            let Some(workflow) = server.workflows.get(index) else { return nothing };
            let row = ObjectRow {
                picture: Tile::Letter(&workflow.title),
                name: &workflow.title,
                hint: "Imported workflow with its saved mapping",
                lit,
                why_not: workflow.unavailable.as_deref(),
                low: true,
                ..Default::default()
            };
            let response = shown(ui, row, "", low, t);
            Touched::by(ui, &response)
        }
        Row::Provider(_) | Row::Model(_) => nothing,
    }
}

/// One line that says what is wrong; the icon keeps colour from being the only cue.
fn problem(ui: &mut egui::Ui, icon: Icon, text: &str, color: egui::Color32, t: &Tokens) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = t.space_xs;
        controls::mark(ui, t, icon, color, Role::Hint.line_height());
        ui.add(egui::Label::new(Role::Hint.text(text, t.text)).truncate()).on_hover_text(text);
    });
}

/// What stays below the list: how much it leaves out because it doesn't fit or isn't set up, and what
/// its prices are. Returns whether to list that too.
pub(super) fn notes(ui: &mut egui::Ui, (hidden, unready): (usize, usize), cards: usize, t: &Tokens) -> bool {
    let mut all = false;
    let note = unready_note(unready).map(|note| (note, "Show them")).or_else(|| hidden_note(hidden, cards).map(|note| (note, "Show why")));
    let line = Role::Hint.line_height() + t.space_xs;
    let size = egui::vec2(ui.available_width(), if note.is_some() { line * 2.0 } else { line });
    ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_width(size.x);
        ui.spacing_mut().item_spacing = egui::vec2(t.space_xs, 0.0);
        ui.spacing_mut().interact_size.y = line;
        // The link is one of the words.
        ui.style_mut().text_styles.insert(egui::TextStyle::Body, Role::Hint.format(t.text).font_id);
        if let Some((note, link)) = note {
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(Role::Hint.text(note, t.text_muted)).truncate());
                all = ui.text_link(link).clicked();
            });
        }
        ui.add(egui::Label::new(Role::Hint.text(RATES, t.text_muted)).wrap());
    });
    all
}
