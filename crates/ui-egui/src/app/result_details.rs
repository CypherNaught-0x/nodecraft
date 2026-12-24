//! Result details: what a card's result was made with (`history.settings`), and putting that back on
//! its card or on a new one (`history.restore_settings`). The one view of it, in the dock, opened from
//! a card's results, its menu, the image viewer, the Library's History tab and the palette.
//!
//! It stays with the result it was opened for, moves on when that card makes another or another card
//! with results is selected, and never runs anything.
use super::*;
use crate::controls::{self, Look, Size};
use crate::feedback::{Tone, inline_error, remark};
use crate::icons::Icon;
use crate::type_roles::Role;
use nodecraft_engine::generation_catalog::GenerationCatalogStamp;
use nodecraft_engine::result_settings::{Chosen, Details, Input, ModelState, Prompt, Recorded, Restored, Setting, call_of};
use nodecraft_types::{AssetRef, GenerationId, MediaMeta, ParamValues};

pub(super) const PANEL: &str = "nodecraft.result_details";
/// Lines of a prompt shown before the rest is asked for.
const PROMPT_LINES: usize = 10;

/// What the details were read for: the result, and everything that can change what is said about it.
#[derive(Clone, PartialEq)]
struct Key {
    at: Recorded,
    project: ProjectId,
    revision: u64,
    catalog: Option<GenerationCatalogStamp>,
    /// The log of charges, another one once something was charged or settled.
    usage: usize,
}

/// Why each thing can't be done now.
#[derive(Clone, Default)]
struct Offers {
    settings: Option<String>,
    seed: Option<String>,
    card: Option<String>,
}

struct Shown {
    key: Key,
    details: Result<Details, String>,
    /// The result's own file, as a picture of it.
    picture: Option<AssetRef>,
    /// Checked again when the card can be edited, or no longer.
    offers: Option<(Option<String>, Offers)>,
}

/// What was put back last, said until another result is shown or it is undone.
struct Done {
    told: Restored,
    /// The card's settings before, to see whether that was undone. `None` for a new card.
    before: Option<ParamValues>,
}

/// What the panel remembers between frames.
#[derive(Default)]
pub(super) struct ResultDetails {
    pub(super) open: bool,
    at: Option<Recorded>,
    /// It shows the result its card uses, and goes on to the next one.
    in_use: bool,
    /// The selected card when last looked at.
    card: Option<NodeId>,
    /// The whole of a long prompt is shown.
    whole: bool,
    shown: Option<Shown>,
    done: Option<Done>,
    error: Option<String>,
    /// What was just said is to be scrolled into view.
    reveal: bool,
}

impl ResultDetails {
    /// Another project is in the window.
    pub(super) fn replaced(&mut self) {
        *self = Self { open: self.open, ..Default::default() };
    }

    fn show(&mut self, at: Option<Recorded>) {
        if self.at != at {
            (self.at, self.whole, self.done, self.error, self.reveal) = (at, false, None, None, false);
        }
    }
}

/// What the person asked for in this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Asked {
    Show(Recorded),
    Whole(bool),
    Settings,
    Seed,
    NewCard,
}

/// "0.8 s", "12.4 s", "2 min 5 s".
fn took(ms: u64) -> String {
    let seconds = ms / 1000;
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, seconds) => format!("{seconds}.{} s", ms % 1000 / 100),
        (0, minutes, seconds) => format!("{minutes} min {seconds} s"),
        (hours, minutes, _) => format!("{hours} h {minutes} min"),
    }
}

/// "Model, Prompt and Steps".
fn list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [only] => only.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

impl NodeCraftApp {
    /// The result `id` uses now, on the open canvas.
    pub(super) fn result_in_use(&self, id: NodeId) -> Option<Recorded> {
        let node = self.session.document().canvases().get(&self.canvas)?.nodes().get(&id)?;
        let generation = node.active.filter(|active| node.history.iter().any(|result| result.id == *active))?;
        Some(Recorded { canvas: self.canvas, id, generation, call: 0 })
    }

    /// The result `id` uses now, or the one a card made to go on with it holds a copy of.
    fn result_of(&self, id: NodeId) -> Option<Recorded> {
        self.result_in_use(id).or_else(|| self.result_held(id))
    }

    /// Whether `at` is what its card uses.
    fn uses(&self, at: Recorded) -> bool {
        self.result_in_use(at.id).is_some_and(|used| used.generation == at.generation)
    }

    /// Opens Details on `at`, or on what the selected card uses.
    pub(super) fn open_details(&mut self, at: Option<Recorded>) {
        let card = self.browse_selected_card();
        let at = at.or_else(|| card.and_then(|card| self.result_of(card))).or(self.details.at);
        self.details.show(at);
        self.details.in_use = at.is_some_and(|at| self.uses(at));
        self.details.card = card;
        self.details.open = true;
    }

    /// Opens Details on one value of a result: on the model call that made it.
    pub(super) fn open_details_of(&mut self, id: NodeId, generation: GenerationId, port: Option<&str>, item: Option<usize>) {
        let node = self.session.document().canvases().get(&self.canvas).and_then(|canvas| canvas.nodes().get(&id));
        let call = node.zip(port).map_or(0, |(node, port)| call_of(node, generation, port, item));
        self.open_details(Some(Recorded { canvas: self.canvas, id, generation, call }));
    }

    /// Moves on to the card selected since, or to what the card made since, and away from what is gone.
    fn follow_results(&mut self) {
        let card = self.browse_selected_card();
        if self.details.card != card {
            self.details.card = card;
            if let Some(used) = card.filter(|card| self.details.at.is_none_or(|at| at.id != *card)).and_then(|card| self.result_of(card)) {
                self.details.show(Some(used));
                self.details.in_use = self.uses(used);
            }
        }
        let Some(at) = self.details.at else {
            let used = card.and_then(|card| self.result_of(card));
            self.details.show(used);
            self.details.in_use = used.is_some_and(|used| self.uses(used));
            return;
        };
        let node = self.session.document().canvases().get(&at.canvas).filter(|_| at.canvas == self.canvas).and_then(|canvas| canvas.nodes().get(&at.id));
        let there = node.is_some_and(|node| node.history.iter().any(|result| result.id == at.generation));
        let used = self.result_in_use(at.id);
        if !there || (self.details.in_use && used.is_some_and(|used| used.generation != at.generation)) {
            let next = used.or_else(|| card.and_then(|card| self.result_of(card)));
            self.details.show(next);
            self.details.in_use = next.is_some_and(|next| self.uses(next));
        }
        // Undone, or the new card was deleted: what was said of it holds no longer.
        let undone = self.details.done.as_ref().is_some_and(|done| {
            let now = self.session.document().canvases().get(&self.canvas).and_then(|canvas| canvas.nodes().get(&done.told.id));
            match (&done.before, now) {
                (_, None) => true,
                (Some(before), Some(now)) => !done.told.changed.is_empty() && now.params == *before,
                (None, Some(_)) => false,
            }
        });
        if undone {
            self.details.done = None;
        }
    }

    /// Reads what is known about the result shown, once for each state of what that depends on.
    fn read_details(&mut self) {
        let Some(at) = self.details.at else {
            self.details.shown = None;
            return;
        };
        let key = Key {
            at,
            project: self.session.document().id(),
            revision: self.session.revision(),
            catalog: self.session.generation_catalog_stamp().ok(),
            usage: self.session.usage_log().map_or(0, |log| std::sync::Arc::as_ptr(log) as usize),
        };
        let editable = self.session.enabled("node.title", &json!({"canvas": at.canvas, "id": at.id, "title": "x"})).err().map(|error| error.message);
        if self.details.shown.as_ref().is_none_or(|shown| shown.key != key) {
            let details = self.session.result_settings(at).map_err(|error| crate::palette::sentence(&error.message));
            self.details.shown = Some(Shown { key, details, picture: self.picture_of(at), offers: None });
        }
        let offers = self.details.shown.as_ref().and_then(|shown| shown.offers.as_ref());
        if offers.is_none_or(|(then, _)| *then != editable) {
            let why = |what: &str, card: bool| {
                let params = self.restore_params(at, what, card.then(|| (NodeId::from_bytes([0xff; 16]), nodecraft_graph::Position::default())));
                self.session.enabled("history.restore_settings", &params).err().map(|error| crate::palette::sentence(&error.message))
            };
            let offers = Offers { settings: why("settings", false), seed: why("seed", false), card: why("settings", true) };
            if let Some(shown) = &mut self.details.shown {
                shown.offers = Some((editable, offers));
            }
        }
    }

    fn restore_params(&self, at: Recorded, what: &str, card: Option<(NodeId, nodecraft_graph::Position)>) -> serde_json::Value {
        let mut params = json!({"canvas": at.canvas, "id": at.id, "generation": at.generation, "call": at.call, "what": what});
        if let Some((node, pos)) = card {
            params["node"] = json!(node);
            params["pos"] = json!(pos);
        }
        params
    }

    /// The first file that call made, when it is known which one did.
    fn picture_of(&self, at: Recorded) -> Option<AssetRef> {
        let node = self.session.document().canvases().get(&at.canvas)?.nodes().get(&at.id)?;
        let result = node.history.iter().find(|result| result.id == at.generation)?;
        let mut budget = nodecraft_engine::export_leaves::Budget::default();
        for (port, value) in node.outputs.iter().zip(&result.outputs) {
            for leaf in nodecraft_engine::export_leaves::iter(value, !result.items.is_empty(), &mut budget) {
                let leaf = leaf.ok()?;
                if let Value::Media(asset) = leaf.value
                    && call_of(node, at.generation, &port.name, leaf.item) == at.call
                {
                    return Some(asset.clone());
                }
            }
        }
        None
    }

    /// Draws the panel while it is open.
    pub(super) fn details_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        if !self.details.open {
            return;
        }
        self.follow_results();
        self.read_details();
        let (mut open, mut asked, mut foot) = (true, None, None);
        let panel = crate::floating::panel(ctx, "Result details", egui::Id::new(PANEL), crate::floating::Home::RightTop, t)
            .default_width(t.side_panel_width.min(crate::floating::body_width(ctx, t)))
            .open(&mut open);
        let shown = self.details.at.map(|at| (at.id, at.generation));
        let copied = self.details.card.and_then(|card| self.result_held(card)).is_some_and(|held| Some((held.id, held.generation)) == shown);
        let (state, session, previews) = (&self.details, &self.session, &mut self.previews);
        let results = state.at.and_then(|at| Some(&session.document().canvases().get(&at.canvas)?.nodes().get(&at.id)?.history));
        let offers = state.shown.as_ref().and_then(|shown| shown.offers.as_ref()).map(|(_, offers)| offers.clone()).unwrap_or_default();
        // Without settings there is nothing to put back.
        let recorded = matches!(&state.shown, Some(Shown { details: Ok(details), .. }) if details.recorded);
        let footer = recorded.then_some(|ui: &mut egui::Ui| foot = answers(ui, &offers, t));
        panel.show_with(
            ctx,
            |ui| {
                let (Some(at), Some(shown), Some(results)) = (state.at, &state.shown, results) else {
                    controls::empty(ui, t, Icon::History, "No result to show", "Select a card that has a result.", None);
                    return;
                };
                match &shown.details {
                    Ok(details) => {
                        let mut view = View { t, session, previews, state, at, details, offers: &offers, copied };
                        asked = view.show(ui, shown.picture.as_ref(), results);
                    }
                    Err(why) => {
                        inline_error(ui, t, why);
                    }
                }
            },
            footer,
        );
        self.details.open = open;
        self.details.reveal = false;
        if let Some(asked) = asked.or(foot) {
            self.details_asked(asked, t);
            ctx.request_repaint();
        }
    }

    fn details_asked(&mut self, asked: Asked, t: &Tokens) {
        let Some(at) = self.details.at else { return };
        match asked {
            Asked::Show(at) => {
                self.details.show(Some(at));
                self.details.in_use = self.uses(at);
                return;
            }
            Asked::Whole(whole) => {
                self.details.whole = whole;
                return;
            }
            Asked::Settings | Asked::Seed | Asked::NewCard => {}
        }
        // What is being typed on the card would be overwritten, or would overwrite this.
        if asked != Asked::NewCard && self.editors.get(&at.id).is_some_and(EditorState::has_uncommitted) {
            self.details.error = Some("Finish or discard the edits on the card first.".into());
            self.details.reveal = true;
            return;
        }
        let result = match asked {
            Asked::NewCard => self.card_with_settings(at, t),
            _ => {
                let what = if asked == Asked::Seed { "seed" } else { "settings" };
                let node = self.session.document().canvases().get(&at.canvas).and_then(|canvas| canvas.nodes().get(&at.id));
                let before = node.map(|node| node.params.clone());
                self.session.dispatch("history.restore_settings", &self.restore_params(at, what, None)).map(|told| (told, before))
            }
        };
        let result = result.and_then(|(told, before)| {
            let told = serde_json::from_value(told).map_err(|_| Error::new(ErrorKind::Internal, "what was put back couldn\u{2019}t be read"))?;
            Ok(Done { told, before })
        });
        (self.details.done, self.details.error) = match result {
            Ok(done) => (Some(done), None),
            Err(error) => (None, Some(crate::palette::sentence(&error.message))),
        };
        self.details.reveal = true;
    }

    /// A card with the result's settings, in a free place beside the one it is from. That one stays
    /// selected, and so stays what is shown here.
    fn card_with_settings(&mut self, at: Recorded, t: &Tokens) -> Result<(serde_json::Value, Option<ParamValues>), Error> {
        let document = self.session.document();
        let id = ids::node_id(document, ("result-settings", at.generation, self.session.revision()))
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "Couldn\u{2019}t make an ID for the new card; try again."))?;
        let missing = || Error::new(ErrorKind::NotFound, "The card is gone.");
        let canvas = document.canvases().get(&at.canvas).ok_or_else(missing)?;
        let card = canvas.nodes().get(&at.id).ok_or_else(missing)?;
        let beside = payload_rect(&self.session, at.canvas, card, t);
        // It may bring cards that hold its inputs, to its left: all of them need room.
        let zero = nodecraft_graph::Position::default();
        let cards = self.session.preview_created_nodes("history.restore_settings", &self.restore_params(at, "settings", Some((id, zero))))?;
        let size = cards.iter().map(|card| payload_rect(&self.session, at.canvas, card, t)).reduce(|a, b| a.union(b)).ok_or_else(missing)?;
        let taken: Vec<Rect> = canvas.nodes().values().map(|node| payload_rect(&self.session, at.canvas, node, t)).collect();
        let start = beside.right_top() + Vec2::new(4.0 * t.card_padding, 0.0);
        let corner = recipe::free(start, size.size(), &taken, t.card_padding);
        let pos = nodecraft_graph::Position { x: corner.x - size.left(), y: corner.y - size.top() };
        let told = self.session.dispatch("history.restore_settings", &self.restore_params(at, "settings", Some((id, pos))))?;
        self.show_rebuilt(at.canvas, &[id]);
        Ok((told, None))
    }
}

/// What can be done with all of the settings, the main one first.
fn answers(ui: &mut egui::Ui, offers: &Offers, t: &Tokens) -> Option<Asked> {
    let mut asked = None;
    let button = controls::button("Use these settings").look(Look::Primary).enabled(offers.settings.as_deref()).show(ui, t);
    if button.on_hover_text("Put the model, prompt and settings back on the card. One undo step; nothing runs.").clicked() {
        asked = Some(Asked::Settings);
    }
    let button = controls::button("New card").name("New card with these settings").enabled(offers.card.as_deref()).show(ui, t);
    if button.on_hover_text("Put them on a new card with the same inputs, and leave this one as it is. Nothing runs.").clicked() {
        asked = Some(Asked::NewCard);
    }
    asked
}

struct View<'a> {
    t: &'a Tokens,
    session: &'a Session,
    previews: &'a mut crate::preview::Previews,
    state: &'a ResultDetails,
    at: Recorded,
    details: &'a Details,
    offers: &'a Offers,
    /// The selected card holds a copy of it.
    copied: bool,
}

impl View<'_> {
    fn show(&mut self, ui: &mut egui::Ui, picture: Option<&AssetRef>, results: &[nodecraft_graph::Generation]) -> Option<Asked> {
        let (t, details) = (self.t, self.details);
        ui.spacing_mut().item_spacing.y = t.space_xs;
        let mut asked = self.head(ui, picture, results);
        self.outcome(ui);
        if self.copied {
            controls::note(ui, t, "The selected card holds a copy of this result.");
        }
        for said in &details.says {
            controls::note(ui, t, said);
        }
        if let Some(prompt) = &details.prompt {
            asked = self.prompt(ui, prompt).or(asked);
        }
        if let Some(model) = &details.model {
            controls::section_head(ui, t, "Settings", "");
            pair(ui, t, "Model", &model.name);
            match model.state {
                ModelState::Here => {}
                // A workflow is the card's own, not one of a catalog's.
                ModelState::Changed if model.id.is_none() => _ = controls::note(ui, t, "The workflow on the card has changed since."),
                ModelState::Changed => _ = controls::note(ui, t, "What NodeCraft knows of this model has changed since."),
                ModelState::Retired => _ = remark(ui, t, Tone::Warning, "Its provider has switched this model off."),
                ModelState::Gone => _ = remark(ui, t, Tone::Warning, "NodeCraft no longer has this model."),
            }
            if let Some(provider) = &details.provider {
                pair(ui, t, "Provider", provider);
            }
        }
        let mut offered = false;
        for setting in &details.settings {
            asked = self.setting(ui, setting, &mut offered).or(asked);
        }
        if !details.inputs.is_empty() {
            controls::section_head(ui, t, "Inputs", "");
            for input in &details.inputs {
                self.input(ui, input);
            }
        }
        // What a local card made cost nothing, and is said to above.
        if details.cost.sent > 0 || !details.cost.traced {
            controls::section_head(ui, t, "Time and cost", "");
            if let Some(ms) = details.execution_ms {
                pair(ui, t, "Provider run time", &took(ms));
            }
            if let Some(units) = &details.billed_units {
                pair(ui, t, "Units billed", units);
            }
            pair(ui, t, "Cost", &details.cost.says);
        }
        asked
    }

    /// Which result it is, with the way to the ones before and after it, and to its other calls.
    fn head(&mut self, ui: &mut egui::Ui, picture: Option<&AssetRef>, results: &[nodecraft_graph::Generation]) -> Option<Asked> {
        let (t, details, at) = (self.t, self.details, self.at);
        let mut asked = None;
        let name = sheet_view::line(&details.label);
        let (tile, shows) = match picture {
            Some(asset) => library_browsers::thumbnail(ui.ctx(), t, self.previews, self.session, asset, &name),
            None => (library_browsers::kind_tile(t, None), name.clone()),
        };
        let index = details.index.saturating_sub(1);
        let of = |index: Option<usize>| index.and_then(|index| results.get(index)).map(|result| Recorded { generation: result.id, call: 0, ..at });
        let (older, newer) = (of(index.checked_sub(1)), of(index.checked_add(1)));
        let arrows = 2.0 * t.min_target + t.space_s;
        controls::entry_row(
            ui,
            t,
            (tile, &shows),
            if details.count > 1 { arrows } else { 0.0 },
            |ui| {
                ui.add(egui::Label::new(Role::Name.text(&name, t.text)).truncate());
                let used = if details.active { " · in use" } else { "" };
                controls::note(ui, t, &format!("Result {} of {}{used}", details.index, details.count));
            },
            |ui| {
                if details.count > 1 {
                    asked = steps(ui, t, "result", older, newer);
                }
            },
        );
        if details.calls > 1 {
            let of = |call: Option<usize>| call.filter(|call| *call < details.calls).map(|call| Recorded { call, ..at });
            let (before, after) = (of(at.call.checked_sub(1)), of(at.call.checked_add(1)));
            let (name, hint) = match details.item {
                Some(item) => (format!("Item {} of {}", item.saturating_add(1), details.items.max(details.calls)), "Each item has settings of its own"),
                None => (format!("Model call {} of {}", at.call.saturating_add(1), details.calls), "Each call has settings of its own"),
            };
            let what = if details.item.is_some() { "item" } else { "model call" };
            let row = controls::Entry { name: &name, hint, ..Default::default() };
            row.show(ui, t, |ui| asked = steps(ui, t, what, before, after).or(asked));
        }
        asked
    }

    /// What the last button did, or why it didn't.
    fn outcome(&self, ui: &mut egui::Ui) {
        let t = self.t;
        let shown = ui.scope(|ui| {
            if let Some(error) = &self.state.error {
                inline_error(ui, t, error);
            }
            let Some(done) = &self.state.done else { return };
            let told = &done.told;
            crate::floating::facts(ui, t, |ui| {
                let said = match (&done.before, told.changed.as_slice()) {
                    (None, _) => "Added a card with these settings.".to_owned(),
                    (_, []) => "The card has these settings already.".to_owned(),
                    (_, names) => format!("Put back: {}.", list(names)),
                };
                crate::feedback::sign(ui, t, Icon::Success, t.done, said);
                for left in &told.left_out {
                    remark(ui, t, Tone::Warning, format!("{} was left out: {}.", left.label, left.why));
                }
                for note in &told.notes {
                    controls::note(ui, t, note);
                }
                if done.before.is_none() || !told.changed.is_empty() {
                    controls::note(ui, t, "Nothing has run. Undo takes this back.");
                }
            });
        });
        if self.state.reveal {
            shown.response.scroll_to_me(None);
        }
    }

    fn prompt(&self, ui: &mut egui::Ui, prompt: &Prompt) -> Option<Asked> {
        let (t, mut asked) = (self.t, None);
        controls::section_head(ui, t, "Prompt", "");
        if prompt.text.trim().is_empty() {
            controls::note(ui, t, "Empty.");
            return None;
        }
        let whole = self.state.whole;
        let more = crate::floating::facts(ui, t, |ui| {
            let mut job = egui::text::LayoutJob::single_section(prompt.text.clone(), Role::Body.format(t.text));
            job.wrap.max_width = ui.available_width();
            if !whole {
                job.wrap.max_rows = PROMPT_LINES;
            }
            let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
            let more = galley.elided;
            ui.add(egui::Label::new(galley).selectable(true));
            more
        });
        if prompt.removed {
            controls::note(ui, t, "What looked like a key, an address or a file path isn\u{2019}t shown or copied.");
        }
        if prompt.cut {
            controls::note(ui, t, "The end is missing: this prompt is too long to show.");
        }
        controls::entry_buttons(ui, t, |ui| {
            if controls::button("Copy prompt").icon(Icon::Copy).size(Size::Card).show(ui, t).clicked() {
                ui.ctx().copy_text(prompt.text.clone());
            }
            if (more || whole) && controls::button(if whole { "Show less" } else { "Show all of it" }).look(Look::Quiet).size(Size::Card).show(ui, t).clicked()
            {
                asked = Some(Asked::Whole(!whole));
            }
        });
        asked
    }

    /// `offered` is whether a seed before it had the button, which is for all of them.
    fn setting(&self, ui: &mut egui::Ui, setting: &Setting, offered: &mut bool) -> Option<Asked> {
        let (t, mut asked) = (self.t, None);
        let Some(chosen) = setting.seed else {
            pair(ui, t, &setting.label, &setting.value);
            if !setting.known {
                remark(ui, t, Tone::Warning, format!("{} is no longer a setting of this model.", setting.label));
            }
            return None;
        };
        let who = match chosen {
            Chosen::Run => " · drawn for this result",
            Chosen::Card => " · set on the card",
            Chosen::Unknown => "",
        };
        let hint = format!("{}{who}", setting.value);
        controls::Entry { name: &setting.label, hint: &hint, ..Default::default() }.show(ui, t, |ui| {
            if std::mem::replace(offered, true) {
                return;
            }
            let reuse = controls::button("Reuse this seed").size(Size::Card).enabled(self.offers.seed.as_deref()).show(ui, t);
            if reuse.on_hover_text("Fix this seed on the card and change nothing else. One undo step; nothing runs.").clicked() {
                asked = Some(Asked::Seed);
            }
        });
        asked
    }

    fn input(&mut self, ui: &mut egui::Ui, input: &Input) {
        let t = self.t;
        if let Some(text) = &input.text {
            return pair(ui, t, &input.label, text);
        }
        let (tile, hint) = match (&input.asset, &input.from) {
            (Some(hash), from) => {
                let tile = input.mime.clone().map(|mime| {
                    let asset = AssetRef { hash: *hash, mime, meta: MediaMeta::default() };
                    library_browsers::thumbnail(ui.ctx(), t, self.previews, self.session, &asset, &input.label).0
                });
                let hint = from.as_ref().map_or_else(|| "In this project".to_owned(), |from| format!("From \u{201c}{}\u{201d}", sheet_view::line(from)));
                (tile, hint)
            }
            (None, _) => (None, "No longer in this project".to_owned()),
        };
        let tile = tile.unwrap_or_else(|| library_browsers::kind_tile(t, input.kind));
        controls::Entry { picture: Some(tile), name: &input.label, hint: &hint, ..Default::default() }.show(ui, t, |_| {});
    }
}

/// The way to the one before and the one after.
fn steps(ui: &mut egui::Ui, t: &Tokens, what: &str, before: Option<Recorded>, after: Option<Recorded>) -> Option<Asked> {
    let mut asked = None;
    // Laid out from the right.
    for (icon, name, to) in [(Icon::Right, "Next", after), (Icon::Left, "Previous", before)] {
        let step = ui.add_enabled_ui(to.is_some(), |ui| controls::icon_button(ui, t, icon, &format!("{name} {what} in details"), None, Size::Card, false));
        if step.inner.clicked() {
            asked = to.map(Asked::Show);
        }
    }
    asked
}

/// A name and what it was, in one line, or with the value below in as many as it takes. It can be
/// selected and copied.
fn pair(ui: &mut egui::Ui, t: &Tokens, name: &str, value: &str) {
    let job = |text: &str, role: Role, color, width: f32| {
        let mut job = egui::text::LayoutJob::single_section(text.to_owned(), role.format(color));
        job.wrap.max_width = width;
        job
    };
    let width = ui.available_width();
    let (name, value) = ui.fonts_mut(|fonts| {
        let name = fonts.layout_job(job(name, Role::Label, t.text_muted, width));
        (name, fonts.layout_job(job(value, Role::Name, t.text, width)))
    });
    let label = |galley| egui::Label::new(galley).selectable(true);
    if value.rows.len() < 2 && name.size().x + t.space_m + value.size().x <= width {
        ui.spacing_mut().interact_size.y = t.min_target;
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(name));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.add(label(value)));
        });
    } else {
        ui.add_space(t.space_xs);
        ui.add(egui::Label::new(name));
        ui.add(label(value));
        ui.add_space(t.space_xs);
    }
}

#[cfg(test)]
#[path = "result_details_tests.rs"]
mod tests;
