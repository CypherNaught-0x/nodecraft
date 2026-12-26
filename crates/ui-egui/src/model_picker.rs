//! Catalog model-choice presentation shared by a card and a bulk selection.
//!
//! This module never edits a node or authorizes a run. The controller retains the immutable
//! catalog snapshot, supplies role-specific compatibility, and previews/commits a choice through
//! the engine's shared model-swap transaction. Catalog rates are metadata, not launch consent.
use crate::controls;
use crate::icons::Icon;
use crate::theme::Tokens;
use nodecraft_catalog::{Catalog, ModelDescriptor, Wiring, model::MAX_TEXT};
use nodecraft_engine::model_catalogs::ListPrice;
use nodecraft_engine::provider_names::provider_name;
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId};
use std::collections::BTreeMap;

mod details;
mod list;
mod price;
mod setup;

pub use setup::Setups;

const QUERY_CHARS: usize = 128;

struct Choice {
    id: String,
    unavailable: Option<String>,
}
#[derive(Clone, Copy)]
enum Row {
    Provider(usize),
    Model(usize),
    /// The ComfyUI server section's heading, with its Refresh button (#970).
    Server,
    /// A target checkpoint the server doesn't list.
    Missing(usize),
    ServerGroup(usize),
    ServerModel(usize, usize),
    Workflows,
    Workflow(usize),
}

impl Row {
    /// Whether this row is something to choose, available or not, rather than a heading or note.
    fn is_choice(self) -> bool {
        matches!(self, Row::Model(_) | Row::ServerModel(..) | Row::Workflow(_))
    }
}

/// One model a ComfyUI server lists (#970), as the controller read it from `comfy.models.list`,
/// with the compatibility it evaluated once when opening. The picker hardcodes none of it.
pub struct ServerEntry {
    pub group: String,
    pub name: String,
    /// What choosing it does, e.g. which built-in workflow runs it.
    pub detail: String,
    /// Why it can't be chosen for these cards, shown with it.
    pub unavailable: Option<String>,
    /// Whether one of these cards runs it now.
    pub current: bool,
}

/// One type of model the server lists.
pub struct ServerGroup {
    pub label: String,
    pub entries: Vec<ServerEntry>,
    /// Entries the server listed past the listing's limits.
    pub more: usize,
}

/// One imported workflow card in the document.
pub struct ServerWorkflow {
    pub canvas: CanvasId,
    pub id: NodeId,
    pub title: String,
    pub unavailable: Option<String>,
}

/// What the default ComfyUI server's last read lists, beside the catalog's choices.
pub struct ServerSection {
    /// The server's name, when it was read through a named server (#864).
    pub server: Option<String>,
    /// Whether the server's models were read at all.
    pub read: bool,
    /// Whether this host can read the server again.
    pub can_refresh: bool,
    /// Why the server's list couldn't be read, shown in the heading row.
    pub error: Option<String>,
    /// The targets' checkpoints the server doesn't list.
    pub missing: Vec<String>,
    pub groups: Vec<ServerGroup>,
    pub workflows: Vec<ServerWorkflow>,
}

impl ServerSection {
    fn text_bytes(&self) -> usize {
        let groups = self.groups.iter().flat_map(|g| g.entries.iter()).map(|e| e.name.len() + e.detail.len() + e.unavailable.as_ref().map_or(0, String::len));
        let workflows = self.workflows.iter().map(|w| w.title.len() + w.unavailable.as_ref().map_or(0, String::len));
        groups.chain(workflows).chain(self.missing.iter().map(String::len)).fold(0usize, usize::saturating_add)
    }
    /// Whether the section shows its heading row (and so its entries).
    fn shown(&self) -> bool {
        self.read || self.can_refresh || self.error.is_some()
    }
    fn heading(&self) -> String {
        match &self.server {
            Some(name) => format!("From ComfyUI server \"{name}\""),
            None => "From your ComfyUI server".into(),
        }
    }
}

/// An open picker retains IDs/reasons and indices, not another model/schema inventory.
/// Its caller must use the same immutable catalog until closing or explicitly rebuilding it.
pub struct ModelPicker {
    choices: Vec<Choice>,
    filtered: Vec<usize>,
    rows: Vec<Row>,
    query: String,
    filtered_query: String,
    highlighted: Option<usize>,
    focus: bool,
    text_bytes: usize,
    /// Hide what cannot be chosen for this target, in the catalog and on the server. On by default.
    selectable_only: bool,
    /// What the search found but the last refilter left out because it cannot be chosen.
    hidden: usize,
    /// Which providers are set up, where the host says so, and whether to list only their models.
    setups: Setups,
    ready_only: bool,
    /// What fits but the last refilter left out because its provider isn't set up.
    unready: usize,
    /// The row to scroll to, by its index in `rows`.
    reveal: Option<usize>,
    /// The models these cards use now, and how many cards there are.
    current: Vec<String>,
    cards: usize,
    /// Whether the details of the highlighted choice are shown below the list.
    details: bool,
    /// A choice that is off, by its index in `rows`, which the pointer is on: it can't be
    /// highlighted, but its details can be read.
    pointed: Option<usize>,
    server: Option<ServerSection>,
    /// What the models' own servers list them at, by model id.
    listed: BTreeMap<String, ListPrice>,
    /// The server entries' and workflows' names in lowercase, computed once for search.
    server_search: Vec<Vec<String>>,
    workflow_search: Vec<String>,
    /// The highlighted server row, by its index in `rows`; never set with `highlighted`.
    server_highlight: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Open,
    Closed,
    /// The caller must obtain a migration preview; this is not permission to change a node.
    Chosen(String),
    /// The controller supplied a different catalog; preserve drafts and explicitly refresh.
    CatalogChanged,
    /// A choice could not be retained; the caller shows this without changing the document.
    Unavailable(&'static str),
    /// A model the ComfyUI server lists (#970): the caller previews it through the engine.
    ServerModel {
        group: String,
        name: String,
    },
    /// An imported workflow card: the caller places a copy beside the targets.
    Workflow {
        canvas: CanvasId,
        id: NodeId,
    },
    /// Read the default ComfyUI server again.
    RefreshServer,
}

fn invalid(message: &'static str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}
fn allocation() -> Error {
    Error::new(ErrorKind::Internal, "model picker storage could not be reserved")
}
fn copy(text: &str) -> Result<String, Error> {
    let mut result = String::new();
    result.try_reserve_exact(text.len()).map_err(|_| allocation())?;
    result.push_str(text);
    Ok(result)
}

/// What a rebuilt picker takes over from the one it replaces.
pub struct Carried {
    pub query: String,
    pub selectable_only: bool,
    pub ready_only: bool,
    pub details: bool,
    /// The choice Enter would have made.
    pub highlighted: Option<Outcome>,
}

impl ModelPicker {
    /// Evaluate compatibility once, when opening. `additional` supplies the engine's actual
    /// role/mode/port checks after the catalog's coarse modality-count filter succeeds.
    /// A failure stays visible; its public-safe reason must meet the catalog text bound.
    pub fn new(catalog: &Catalog, wiring: &Wiring, mut additional: impl FnMut(&ModelDescriptor) -> Result<(), String>) -> Result<Self, Error> {
        Self::for_targets(catalog, |model| wiring.fit(model).map(|_| ()).map_err(|reason| reason.message()).and_then(|()| additional(model)))
    }

    /// Production target controllers supply the actual role/collection predicate. They must
    /// not count several ordered text wires as several provider prompts when the kind composes
    /// those wires into one prompt. Compatibility is evaluated once, never during idle paint.
    pub fn for_targets(catalog: &Catalog, mut compatibility: impl FnMut(&ModelDescriptor) -> Result<(), String>) -> Result<Self, Error> {
        let mut choices = Vec::new();
        choices.try_reserve_exact(catalog.len()).map_err(|_| allocation())?;
        let mut text_bytes = 0usize;
        for model in catalog.card_models() {
            let unavailable = compatibility(model).err();
            if unavailable.as_ref().is_some_and(|reason| reason.len() > MAX_TEXT) {
                return Err(invalid("model compatibility reason exceeds catalog text limit"));
            }
            text_bytes = text_bytes
                .checked_add(model.id.len())
                .and_then(|n| n.checked_add(unavailable.as_ref().map_or(0, String::len)))
                .ok_or_else(|| invalid("model picker text size overflow"))?;
            choices.push(Choice { id: copy(&model.id)?, unavailable });
        }
        choices.sort_by(|a, b| match (catalog.get(&a.id), catalog.get(&b.id)) {
            (Some(a_model), Some(b_model)) => {
                (a_model.provider.as_str(), a.unavailable.is_some(), std::cmp::Reverse(a_model.quality), a_model.label.as_str(), a.id.as_str()).cmp(&(
                    b_model.provider.as_str(),
                    b.unavailable.is_some(),
                    std::cmp::Reverse(b_model.quality),
                    b_model.label.as_str(),
                    b.id.as_str(),
                ))
            }
            _ => a.id.cmp(&b.id),
        });
        let mut filtered = Vec::new();
        filtered.try_reserve_exact(choices.len()).map_err(|_| allocation())?;
        let mut rows = Vec::new();
        rows.try_reserve_exact(choices.len().checked_mul(2).ok_or_else(|| invalid("model picker row size overflow"))?).map_err(|_| allocation())?;
        let mut picker = Self {
            choices,
            filtered,
            rows,
            query: String::new(),
            filtered_query: String::new(),
            highlighted: None,
            focus: true,
            text_bytes,
            selectable_only: true,
            hidden: 0,
            setups: Setups::default(),
            ready_only: false,
            unready: 0,
            reveal: None,
            current: Vec::new(),
            cards: 1,
            listed: BTreeMap::new(),
            details: false,
            pointed: None,
            server: None,
            server_search: Vec::new(),
            workflow_search: Vec::new(),
            server_highlight: None,
        };
        picker.refilter(catalog);
        Ok(picker)
    }

    /// Adds the ComfyUI server's own models and the document's imported workflows (#970).
    pub fn with_server(mut self, server: ServerSection, catalog: &Catalog) -> Self {
        self.text_bytes = self.text_bytes.saturating_add(server.text_bytes());
        self.server_search = server.groups.iter().map(|g| g.entries.iter().map(|e| e.name.to_lowercase()).collect()).collect();
        self.workflow_search = server.workflows.iter().map(|w| w.title.to_lowercase()).collect();
        self.server = Some(server);
        self.refilter(catalog);
        self
    }

    /// Marks the models that `cards` cards use now.
    pub fn with_current(mut self, models: Vec<String>, cards: usize) -> Self {
        self.current = models;
        self.cards = cards;
        self
    }

    /// Says what the models' own servers list them at, by model id.
    pub fn with_list_prices(mut self, listed: BTreeMap<String, ListPrice>) -> Self {
        self.listed = listed;
        self
    }

    /// The current search text, kept when the controller rebuilds the picker.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Whether only what can be chosen is listed, kept when the controller rebuilds the picker.
    pub fn selectable_only(&self) -> bool {
        self.selectable_only
    }

    pub fn details(&self) -> bool {
        self.details
    }

    pub fn set_selectable_only(&mut self, selectable_only: bool, catalog: &Catalog) {
        if self.selectable_only != selectable_only {
            self.selectable_only = selectable_only;
            self.ready_only &= selectable_only;
            self.refilter(catalog);
        }
    }

    /// What to hand to [`Self::restore`] on the picker that replaces this one.
    pub fn carried(&self) -> Carried {
        let highlighted = self.highlighted_row().and_then(|at| self.rows.get(at).copied()).and_then(|row| match row {
            Row::Model(index) => self.choices.get(index).map(|choice| Outcome::Chosen(choice.id.clone())),
            _ => self.server_outcome(row),
        });
        Carried { query: self.query.clone(), selectable_only: self.selectable_only, ready_only: self.ready_only, details: self.details, highlighted }
    }

    /// Takes over another picker's search, toggle and highlight; a choice that is gone or can no
    /// longer be made leaves the first one highlighted.
    pub fn restore(&mut self, carried: Carried, catalog: &Catalog) {
        self.query = carried.query;
        self.selectable_only = carried.selectable_only;
        self.ready_only = carried.ready_only && !self.setups.is_empty();
        self.details = carried.details;
        self.refilter(catalog);
        let Some(choice) = carried.highlighted else { return };
        let same = |row: &Row| match (*row, &choice) {
            (Row::Model(index), Outcome::Chosen(id)) => self.choices.get(index).is_some_and(|model| model.unavailable.is_none() && model.id == *id),
            (Row::ServerModel(..) | Row::Workflow(_), choice) => self.server_outcome(*row).as_ref() == Some(choice),
            _ => false,
        };
        if let Some(at) = self.rows.iter().position(same) {
            self.highlight(at);
            self.reveal = Some(at);
        }
    }

    /// Retained ID/reason payload lengths only; excludes vector shells/capacity, the borrowed
    /// catalog, bounded query/filter scratch, egui storage and allocator/process overhead.
    pub fn retained_text_bytes(&self) -> usize {
        self.text_bytes
    }

    pub fn set_query(&mut self, query: &str) -> Result<(), Error> {
        if query.chars().take(QUERY_CHARS.saturating_add(1)).count() > QUERY_CHARS {
            return Err(invalid("model search exceeds 128 characters"));
        }
        self.query = copy(query)?;
        Ok(())
    }

    fn refilter(&mut self, catalog: &Catalog) {
        self.rebuild_rows(catalog);
        self.pointed = None;
        // Enter takes the highlighted row, so a new list opens on it: the window keeps the scroll
        // position it was left at.
        self.reveal = self.highlighted_row();
    }

    fn rebuild_rows(&mut self, catalog: &Catalog) {
        self.hidden = 0;
        self.unready = 0;
        self.filtered.clear();
        self.rows.clear();
        let query = self.query.trim().to_lowercase();
        let mut provider = None;
        for (index, choice) in self.choices.iter().enumerate() {
            let Some(model) = catalog.get(&choice.id) else { continue };
            let service = provider_name(&model.provider);
            let found = |text: &str| text.contains(&query);
            if !(query.is_empty() || found(&model.id) || found(&model.provider) || found(&model.label.to_lowercase()) || found(&service.to_lowercase())) {
                continue;
            }
            if self.selectable_only && choice.unavailable.is_some() {
                self.hidden = self.hidden.saturating_add(1);
                continue;
            }
            if self.ready_only && !self.setups.ready(&model.provider) {
                self.unready = self.unready.saturating_add(1);
                continue;
            }
            // Several adapters can reach one service, which has one head.
            if provider != Some(service) {
                self.rows.push(Row::Provider(index));
                provider = Some(service);
            }
            self.filtered.push(index);
            self.rows.push(Row::Model(index));
        }
        self.highlighted = self.filtered.iter().copied().find(|index| self.choices.get(*index).is_some_and(|choice| choice.unavailable.is_none()));
        self.filtered_query.clone_from(&self.query);
        self.server_highlight = None;
        let Some(server) = &self.server else { return };
        let matches = |lower: &str| query.is_empty() || lower.contains(&query);
        let mut hidden = 0usize;
        let mut keep = |unavailable: bool| {
            let hide = self.selectable_only && unavailable;
            hidden = hidden.saturating_add(usize::from(hide));
            !hide
        };
        // A missing checkpoint is a warning about the card, so no filter hides it.
        let mut rows: Vec<Row> = (0..server.missing.len()).map(Row::Missing).collect();
        for (g, group) in server.groups.iter().enumerate().filter(|_| server.shown()) {
            let names = self.server_search.get(g).map(Vec::as_slice).unwrap_or_default();
            let label = matches(&group.label.to_lowercase());
            let found = group.entries.iter().enumerate().filter(|(e, _)| label || names.get(*e).is_some_and(|name| matches(name)));
            let entries: Vec<usize> = found.filter(|(_, entry)| keep(entry.unavailable.is_some())).map(|(e, _)| e).collect();
            if entries.is_empty() {
                continue;
            }
            rows.push(Row::ServerGroup(g));
            rows.extend(entries.into_iter().map(|e| Row::ServerModel(g, e)));
        }
        let found =
            server.workflows.iter().enumerate().filter(|(w, _)| matches("workflow") || self.workflow_search.get(*w).is_some_and(|title| matches(title)));
        let workflows: Vec<usize> = found.filter(|(_, workflow)| keep(workflow.unavailable.is_some())).map(|(w, _)| w).collect();
        self.hidden = self.hidden.saturating_add(hidden);
        let mut section = Vec::new();
        if server.shown() {
            section.push(Row::Server);
            section.extend(rows);
        }
        if !workflows.is_empty() {
            section.push(Row::Workflows);
            section.extend(workflows.into_iter().map(Row::Workflow));
        }
        // The server's own models sit right after the catalog's ComfyUI cards, or where those would
        // be: providers are in order, so that is before the first one past ComfyUI.
        let later = |row: &Row| match row {
            Row::Provider(index) => self
                .choices
                .get(*index)
                .and_then(|choice| catalog.get(&choice.id))
                .is_some_and(|model| model.provider.as_str() > nodecraft_nodes::comfy_workflow::PROVIDER),
            _ => false,
        };
        let at = self.rows.iter().position(later).unwrap_or(self.rows.len());
        let tail = self.rows.split_off(at.min(self.rows.len()));
        self.rows.extend(section);
        self.rows.extend(tail);
        if self.highlighted.is_none() {
            self.server_highlight = self.rows.iter().position(|row| self.server_enabled(*row));
        }
    }

    /// Whether `row` is a server entry or workflow that can be chosen.
    fn server_enabled(&self, row: Row) -> bool {
        let Some(server) = &self.server else { return false };
        match row {
            Row::ServerModel(g, e) => server.groups.get(g).and_then(|group| group.entries.get(e)).is_some_and(|entry| entry.unavailable.is_none()),
            Row::Workflow(index) => server.workflows.get(index).is_some_and(|workflow| workflow.unavailable.is_none()),
            _ => false,
        }
    }

    /// What choosing the row at `at` asks for; nothing for one that is off.
    fn outcome(&self, catalog: &Catalog, at: usize) -> Option<Outcome> {
        let row = self.rows.get(at).copied()?;
        let Row::Model(index) = row else { return self.server_outcome(row) };
        let choice = self.choices.get(index).filter(|choice| choice.unavailable.is_none())?;
        if catalog.get(&choice.id).is_none() {
            return Some(Outcome::CatalogChanged);
        }
        Some(copy(&choice.id).map_or(Outcome::Unavailable("The model choice could not be retained. Try again."), Outcome::Chosen))
    }

    /// What choosing the server row `row` asks for.
    fn server_outcome(&self, row: Row) -> Option<Outcome> {
        let server = self.server.as_ref().filter(|_| self.server_enabled(row))?;
        match row {
            Row::ServerModel(g, e) => {
                let entry = server.groups.get(g)?.entries.get(e)?;
                Some(Outcome::ServerModel { group: entry.group.clone(), name: entry.name.clone() })
            }
            Row::Workflow(index) => server.workflows.get(index).map(|workflow| Outcome::Workflow { canvas: workflow.canvas, id: workflow.id }),
            _ => None,
        }
    }

    /// The highlighted row's index in `rows`, catalog or server.
    fn highlighted_row(&self) -> Option<usize> {
        self.server_highlight.or_else(|| self.highlighted.and_then(|h| self.rows.iter().position(|row| matches!(row, Row::Model(index) if *index == h))))
    }

    /// Moves through every row that can be chosen, catalog and server alike.
    fn move_highlight(&mut self, down: bool) {
        let current = self.highlighted_row();
        let enabled = |index: &usize| match self.rows.get(*index) {
            Some(Row::Model(choice)) => self.choices.get(*choice).is_some_and(|choice| choice.unavailable.is_none()),
            Some(row) => self.server_enabled(*row),
            None => false,
        };
        let next = if down {
            (current.map_or(0, |n| n.saturating_add(1))..self.rows.len()).find(enabled)
        } else {
            (0..current.unwrap_or(self.rows.len())).rev().find(enabled)
        };
        if let Some(index) = next {
            self.highlight(index);
        }
    }

    /// Highlights the choice at `at` in `rows`.
    fn highlight(&mut self, at: usize) {
        self.pointed = None;
        match self.rows.get(at) {
            Some(Row::Model(choice)) => {
                self.highlighted = Some(*choice);
                self.server_highlight = None;
            }
            Some(_) => {
                self.highlighted = None;
                self.server_highlight = Some(at);
            }
            None => {}
        }
    }

    /// Search changes rebuild bounded indices; an idle frame does not re-evaluate compatibility or
    /// clone/flatten the catalog's model schemas.
    pub fn show(&mut self, ctx: &egui::Context, catalog: &Catalog, t: &Tokens) -> Outcome {
        self.show_with(ctx, catalog, None, t)
    }

    /// [`Self::show`] with a failure from the last choice shown at the top of the panel.
    pub fn show_with(&mut self, ctx: &egui::Context, catalog: &Catalog, error: Option<&str>, t: &Tokens) -> Outcome {
        let (up, down, enter, escape) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
            )
        });
        if escape {
            return Outcome::Closed;
        }
        let mut open = true;
        let mut done = None;
        let mut details = self.details;
        let mut show_more = false;
        // The footer is drawn after the list, which a search may have changed.
        let left_out = std::cell::Cell::new((0, 0));
        let footer_below = crate::floating::roomy(ctx, t);
        // A tool the person works in, so a floating panel (#1116); its keys are read above.
        let id = egui::Id::new("model_picker157");
        let cards = self.cards;
        let body = |ui: &mut egui::Ui| {
            // The choice's own error: inline, with the error icon (#1110).
            // It stays above the list, scrolling by itself where the window has little room.
            if let Some(error) = error {
                let room = ui.available_height() / 3.0;
                egui::ScrollArea::vertical().id_salt("choice_error").max_height(room).min_scrolled_height(0.0).show(ui, |ui| {
                    crate::feedback::inline_error(ui, t, error);
                });
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            let (search, toggled) = self.search_row(ui, t);
            if self.focus {
                search.request_focus();
                self.focus = false;
            }
            if toggled {
                // Typing goes on in the search after a click on the filter.
                search.request_focus();
            }
            if toggled || self.filtered_query != self.query {
                self.refilter(catalog);
            }
            if up {
                self.move_highlight(false);
            }
            if down {
                self.move_highlight(true);
            }
            if up || down {
                self.reveal = self.highlighted_row();
            }
            left_out.set((self.hidden, self.unready));
            done = self.list(ui, catalog, footer_below, t);
        };
        let footer = |ui: &mut egui::Ui| show_more = list::notes(ui, left_out.get(), cards, t);
        crate::floating::panel(ctx, "Choose a model", id, crate::floating::Home::CenterTop, t)
            .open(&mut open)
            .toggle(Icon::Info, "Model details", &mut details)
            .default_width(t.model_picker_width)
            .default_height(t.model_picker_height)
            .vscroll(false)
            .show_with_footer(ctx, body, footer);
        self.details = details;
        if show_more {
            self.show_more(catalog);
        }
        // The canvas waits while a model is chosen, so nothing in the panel layer (another
        // panel, the card's toolbar) covers the picker.
        ctx.move_to_top(crate::floating::layer(id));
        if !open && done != Some(Outcome::CatalogChanged) {
            return Outcome::Closed;
        }
        done.or_else(|| enter.then(|| self.highlighted_row().and_then(|at| self.outcome(catalog, at))).flatten()).unwrap_or(Outcome::Open)
    }

    /// The search, and whether to list only what fits or what could also run now, in one line, so a
    /// small window keeps room for the list. Returns the search and whether the other has changed.
    fn search_row(&mut self, ui: &mut egui::Ui, t: &Tokens) -> (egui::Response, bool) {
        // Whether to leave out what doesn't fit, and what isn't set up: from the shortest list on.
        const SHOWN: [((bool, bool), &str); 3] = [((true, true), "Ready"), ((true, false), "Fits"), ((false, false), "All")];
        let shown = if self.setups.is_empty() { SHOWN.get(1..).unwrap_or_default() } else { SHOWN.as_slice() };
        let row = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = t.space_s;
            let width = (ui.available_width() - t.space_s - controls::segmented_width(ui, t, shown)).max(t.control_height);
            let search = controls::search_field(ui, t, &mut self.query, "Search models or providers…", QUERY_CHARS, width);
            let mut now = (self.selectable_only, self.ready_only);
            let changed = controls::segmented(ui, t, "Models to list", &mut now, shown).changed();
            (self.selectable_only, self.ready_only) = now;
            (search, changed)
        });
        row.inner
    }
}

/// What the "Ready" list leaves out of the matches that fit.
fn unready_note(unready: usize) -> Option<String> {
    match unready {
        0 => None,
        1 => Some("1 more model isn't set up yet.".into()),
        n => Some(format!("{n} more models aren't set up yet.")),
    }
}

/// What the "Fits" list leaves out of the matches.
fn hidden_note(hidden: usize, cards: usize) -> Option<String> {
    let here = if cards == 1 { "this card" } else { "these cards" };
    match hidden {
        0 => None,
        1 => Some(format!("1 model doesn't fit {here}.")),
        n => Some(format!("{n} models don't fit {here}.")),
    }
}

#[cfg(test)]
use {
    details::model_details,
    nodecraft_catalog::pricing::Unit,
    nodecraft_types::{Modality, Money},
    price::price_label,
};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod bfl33_tests;
#[cfg(test)]
mod catalog963_tests;
#[cfg(test)]
mod ideogram34_tests;
#[cfg(test)]
mod ltx30_tests;

#[cfg(test)]
mod huggingface48_tests;

#[cfg(test)]
mod gemini44_tests;

#[cfg(test)]
mod deepgram40_tests;

#[cfg(test)]
mod grok31_tests;

#[cfg(test)]
mod hunyuan42_tests;
#[cfg(test)]
mod stability36_tests;

#[cfg(test)]
mod alibaba32_tests;

#[cfg(test)]
mod recraft35_tests;
#[cfg(test)]
mod rodin41_tests;

#[cfg(test)]
mod magnific38_tests;

#[cfg(test)]
mod heygen43_tests;

#[cfg(test)]
mod topaz37_tests;

#[cfg(test)]
mod pika29_tests;

#[cfg(test)]
mod comfy970_tests;

#[cfg(test)]
mod list_tests;
