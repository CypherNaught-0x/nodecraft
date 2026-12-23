//! Publishing a Technique (#93): a panel over the canvas that is filled in from the start.
//! `technique.draft` suggests the names, inputs, outputs and settings of the cards it was opened
//! for, or of the last version; `technique.check` judges it again whenever it or the document
//! changes, and what it finds stands beside the field it is about; `technique.publish` does it.
//! Afterwards the panel says where the version went and offers to use it.
use super::NodeCraftApp;
use crate::controls::{self, Field, Look, Size, Tile};
use crate::feedback::{Tone, remark};
use crate::icons::Icon;
use crate::ids;
use crate::preview::Previews;
use crate::stock::StockUi as _;
use crate::theme::Tokens;
use crate::type_roles::Role;
use egui::{Layout, Stroke, StrokeKind, Ui, vec2};
use nodecraft_engine::Session;
use nodecraft_engine::session::DocumentLineage;
use nodecraft_engine::technique_cmds::{
    TechniqueChange, TechniqueChangeKind, TechniqueDraft, TechniqueDraftParam, TechniqueDraftPort, TechniqueIssue, TechniqueParamChoice, TechniquePart,
    TechniquePortChoice, TechniqueSuggestion, TechniqueUse,
};
use nodecraft_graph::{Canvas, MAX_TECHNIQUE_NAME_BYTES, Node, Project};
use nodecraft_types::{CanvasId, Error, ErrorKind, Modality, NodeId, PortType, TechniqueId, Value};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::collections::BTreeSet;

/// What the command is called wherever it can be chosen.
pub(super) const LABEL: &str = "Publish as Technique…";
/// The command behind it, which the palette lists under [`LABEL`].
pub(super) const COMMAND: &str = "technique.draft";
/// Most techniques the menus of one canvas offer a new version of.
const MAX_OFFERED: usize = 5;
/// Longest description, in characters: it is a line or two, not a manual.
const MAX_DESCRIPTION: usize = 1000;

/// The panel, while it is open.
pub(super) struct Publishing {
    canvas: CanvasId,
    lineage: DocumentLineage,
    /// The cards it was opened for; all of the canvas when there are none.
    nodes: Vec<NodeId>,
    stage: Stage,
}

enum Stage {
    Fill(Box<Form>),
    Done(Published),
}

impl Publishing {
    /// What was published is told in a panel of its own: it opens at its top, at its own size.
    pub(super) fn panel_id(&self) -> egui::Id {
        egui::Id::new(if matches!(self.stage, Stage::Fill(_)) { "nodecraft.publish_technique" } else { "nodecraft.published_technique" })
    }
}

/// What is being filled in.
struct Form {
    /// What can be published from this canvas again: the technique, its name and last version.
    before: Vec<(TechniqueId, String, u32)>,
    /// The draft as it is edited, and what else could be chosen.
    of: TechniqueSuggestion,
    tags: String,
    /// What was taken out, to be put back as it was.
    out: Removed,
    checked: Option<Checked>,
    /// Why the last try to publish failed.
    error: Option<String>,
}

#[derive(Default)]
struct Removed {
    inputs: Vec<TechniqueDraftPort>,
    outputs: Vec<TechniqueDraftPort>,
    params: Vec<TechniqueDraftParam>,
}

/// The last check, and what it was a check of.
struct Checked {
    revision: u64,
    draft: TechniqueDraft,
    tags: String,
    sent: Sent,
    found: Result<Check, String>,
}

/// The draft as the commands take it, and which of its rows are in it: an input or a setting none
/// of the outputs is made from is left out.
struct Sent {
    draft: TechniqueDraft,
    inputs: Vec<usize>,
    params: Vec<usize>,
}

/// What `technique.check` answers.
#[derive(Deserialize)]
struct Check {
    issues: Vec<TechniqueIssue>,
    nodes: Vec<NodeId>,
    jobs: Option<usize>,
    price: Option<Price>,
    version: u32,
    since: Option<u32>,
    changes: Vec<TechniqueChange>,
    uses: Vec<TechniqueUse>,
}

#[derive(Deserialize)]
struct Price {
    totals: std::collections::BTreeMap<String, Amount>,
    complete: bool,
    up_to: bool,
}

#[derive(Deserialize)]
struct Amount {
    text: String,
}

/// A version that was just published.
struct Published {
    name: String,
    technique: TechniqueId,
    version: u32,
    canvas: CanvasId,
    kept: bool,
    /// How many cards were upgraded to it.
    upgraded: Option<usize>,
    error: Option<String>,
}

/// What was asked for, done once the panel is drawn.
enum Ask {
    /// Fill it in again, for a new technique or the next version of this one.
    Start(Option<TechniqueId>),
    Publish,
    Select(Vec<NodeId>),
    Show(NodeId),
    Use,
    OpenAsApp,
    Upgrade,
    Keep,
    Close,
}

/// The techniques last published from `canvas`, by name.
pub(super) fn published_from(document: &Project, canvas: CanvasId) -> Vec<(TechniqueId, String, u32)> {
    let mut found: Vec<(TechniqueId, String, u32)> = Vec::new();
    for info in document.canvases().values().filter_map(Canvas::technique_info).filter(|info| !info.retired && info.source == Some(canvas)) {
        match found.iter_mut().find(|(id, ..)| *id == info.id) {
            Some(known) if known.2 < info.version => (known.1, known.2) = (info.name.clone(), info.version),
            Some(_) => {}
            None => found.push((info.id, info.name.clone(), info.version)),
        }
    }
    found.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    found.truncate(MAX_OFFERED);
    found
}

/// The rows of a card's menu: publishing the selection, or the next version of what this canvas
/// was published as. `Some(None)` is a new technique.
pub(super) fn menu(ui: &mut Ui, document: &Project, canvas: CanvasId) -> Option<Option<TechniqueId>> {
    let mut chosen = None;
    if ui.menu_row(Icon::Publish, LABEL, None).on_hover_text("Pack the selected cards into one card, to use again or to open as an app").clicked() {
        chosen = Some(None);
    }
    let before = published_from(document, canvas);
    for (technique, name, version) in &before {
        let name = super::sheet_view::line(name);
        // Its name is only needed to tell it from others.
        let label = if before.len() == 1 { "Publish new version…".to_owned() } else { format!("New version of “{name}”…") };
        if ui.menu_row(Icon::Publish, &label, None).on_hover_text(format!("Publish “{name}” again, filled in from version {version}")).clicked() {
            chosen = Some(Some(*technique));
        }
    }
    chosen
}

fn unreadable() -> Error {
    Error::new(ErrorKind::Internal, "The Technique couldn't be read. Try again.")
}

fn draft(session: &mut Session, canvas: CanvasId, nodes: &[NodeId], technique: Option<TechniqueId>) -> Result<TechniqueSuggestion, Error> {
    let mut params = json!({"canvas": canvas, "nodes": nodes});
    if let (Some(fields), Some(technique)) = (params.as_object_mut(), technique) {
        fields.insert("technique".into(), json!(technique));
    }
    serde_json::from_value(session.dispatch(COMMAND, &params)?).map_err(|_| unreadable())
}

impl Form {
    fn new(session: &mut Session, canvas: CanvasId, nodes: &[NodeId], technique: Option<TechniqueId>) -> Result<Self, Error> {
        let of = draft(session, canvas, nodes, technique)?;
        let before = published_from(session.document(), canvas);
        Ok(Self { before, tags: of.draft.tags.join(", "), of, out: Removed::default(), checked: None, error: None })
    }

    /// The draft without what none of its outputs is made from.
    fn sent(&self, canvas: &Canvas) -> Sent {
        let edited = &self.of.draft;
        let made_from = nodecraft_graph::upstream_of(canvas, edited.outputs.iter().map(|output| output.node));
        let used = |node: NodeId| made_from.contains(&node);
        let port = |port: &TechniqueDraftPort| TechniqueDraftPort {
            name: port.name.trim().to_owned(),
            description: port.description.trim().to_owned(),
            ..port.clone()
        };
        let inputs: Vec<usize> = edited.inputs.iter().enumerate().filter(|(_, input)| used(input.node)).map(|(at, _)| at).collect();
        let params: Vec<usize> = edited.params.iter().enumerate().filter(|(_, param)| used(param.node)).map(|(at, _)| at).collect();
        let mut tags = Vec::new();
        for tag in self.tags.split(',').map(str::trim).filter(|tag| !tag.is_empty()) {
            if !tags.iter().any(|known| known == tag) {
                tags.push(tag.to_owned());
            }
        }
        let draft = TechniqueDraft {
            name: edited.name.trim().to_owned(),
            description: edited.description.trim().to_owned(),
            category: edited.category.trim().to_owned(),
            tags,
            inputs: inputs.iter().filter_map(|at| edited.inputs.get(*at)).map(port).collect(),
            outputs: edited.outputs.iter().map(port).collect(),
            params: params
                .iter()
                .filter_map(|at| edited.params.get(*at))
                .map(|param| TechniqueDraftParam { name: param.name.trim().to_owned(), description: param.description.trim().to_owned(), ..param.clone() })
                .collect(),
            ..edited.clone()
        };
        Sent { draft, inputs, params }
    }

    /// Checks it again when it, or the document, isn't what was last checked. Only local work:
    /// nothing is asked of a provider.
    fn check(&mut self, session: &mut Session, canvas: CanvasId, nodes: &[NodeId]) {
        let revision = session.revision();
        let before = self.checked.as_ref().map(|checked| checked.revision);
        if before == Some(revision) && self.checked.as_ref().is_some_and(|checked| checked.draft == self.of.draft && checked.tags == self.tags) {
            return;
        }
        let Some(source) = session.document().canvases().get(&canvas) else { return };
        if before.is_some_and(|before| before != revision) {
            // Cards that went take what was said about them along.
            let there = |node: NodeId| source.nodes().contains_key(&node);
            self.of.draft.inputs.retain(|input| there(input.node));
            self.of.draft.outputs.retain(|output| there(output.node));
            self.of.draft.params.retain(|param| there(param.node));
            let nodes: Vec<NodeId> = nodes.iter().copied().filter(|node| there(*node)).collect();
            if let Ok(now) = draft(session, canvas, &nodes, self.of.draft.technique) {
                (self.of.inputs, self.of.outputs, self.of.params) = (now.inputs, now.outputs, now.params);
            }
        }
        let Some(source) = session.document().canvases().get(&canvas) else { return };
        let sent = self.sent(source);
        let found = serde_json::to_value(&sent.draft)
            .map_err(|_| unreadable())
            .and_then(|draft| session.dispatch("technique.check", &draft))
            .and_then(|found| serde_json::from_value(found).map_err(|_| unreadable()))
            .map_err(|error| crate::palette::sentence(&error.message));
        self.checked = Some(Checked { revision, draft: self.of.draft.clone(), tags: self.tags.clone(), sent, found });
    }

    fn found(&self) -> Option<&Check> {
        self.checked.as_ref()?.found.as_ref().ok()
    }

    /// What keeps it from being published.
    fn why_not(&self) -> Option<&str> {
        match self.checked.as_ref().map(|checked| &checked.found) {
            Some(Ok(found)) => found.issues.first().map(|issue| issue.message.as_str()),
            Some(Err(error)) => Some(error),
            None => Some("It is still being checked"),
        }
    }

    /// The first thing wrong with row `at` of `part`.
    fn issue(&self, part: TechniquePart, at: usize) -> Option<&str> {
        let checked = self.checked.as_ref()?;
        let sent = match part {
            TechniquePart::Inputs => checked.sent.inputs.iter().position(|row| *row == at)?,
            TechniquePart::Params => checked.sent.params.iter().position(|row| *row == at)?,
            _ => at,
        };
        let found = checked.found.as_ref().ok()?;
        found.issues.iter().find(|issue| issue.part == part && issue.index == Some(sent)).map(|issue| issue.message.as_str())
    }

    /// Whether row `at` counts: some output is made from its card.
    fn used(&self, part: TechniquePart, at: usize) -> bool {
        self.checked.as_ref().is_none_or(|checked| match part {
            TechniquePart::Inputs => checked.sent.inputs.contains(&at),
            TechniquePart::Params => checked.sent.params.contains(&at),
            _ => true,
        })
    }
}

/// What kind of thing a port takes or gives, in a word or two.
fn kind_words(port_type: PortType) -> &'static str {
    match (port_type.modality, port_type.many) {
        (Modality::Text, false) => "Text",
        (Modality::Text, true) => "Several texts",
        (Modality::Image, false) => "Image",
        (Modality::Image, true) => "Several images",
        (Modality::Video, false) => "Video",
        (Modality::Video, true) => "Several videos",
        (Modality::Audio, false) => "Sound",
        (Modality::Audio, true) => "Several sounds",
        (Modality::Mesh, false) => "3D model",
        (Modality::Mesh, true) => "Several 3D models",
        (Modality::Style, false) => "Style",
        (Modality::Style, true) => "Several styles",
        (Modality::Document, false) => "Document",
        (Modality::Document, true) => "Several documents",
    }
}

/// What stands under the name of an input or output: what it is, its card, and what is on it now.
fn port_words(choice: Option<&TechniquePortChoice>, name: &str, input: bool) -> String {
    let Some(choice) = choice else { return String::new() };
    let mut words = kind_words(choice.port_type).to_owned();
    if choice.card != name.trim() {
        words.push_str(&format!(" · {}", choice.card));
    }
    if input && !choice.fillable {
        words.push_str(" · can only be wired, not filled in as an app");
    } else if let Some(example) = choice.example.as_deref().filter(|_| input) {
        words.push_str(&format!(" · for example “{example}”"));
    }
    words
}

fn param_words(choice: Option<&TechniqueParamChoice>, name: &str) -> String {
    let Some(choice) = choice else { return String::new() };
    let mut words = if choice.label == name.trim() { choice.card.clone() } else { format!("{} of {}", choice.label, choice.card) };
    if let Some(now) = &choice.example {
        words.push_str(&format!(" · now “{now}”"));
    }
    words
}

fn counted(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// What one use does and costs, as far as this computer knows without asking anyone.
fn each_use(check: &Check) -> String {
    let jobs = match check.jobs {
        None => return String::new(),
        Some(0) => return "Each use runs nothing".into(),
        Some(n) => counted(n, "job", "jobs"),
    };
    let price = check.price.as_ref().map(|price| {
        let totals: Vec<String> = price.totals.values().map(|amount| amount.text.clone()).collect();
        super::generate::price_words(&totals, price.complete, price.up_to)
    });
    match price {
        Some(price) => format!("Each use: {jobs} · {price}"),
        None => format!("Each use: {jobs}"),
    }
}

/// The picture of what `node` gives at `port` now, or the sign of its kind.
fn picture(
    ui: &Ui,
    t: &Tokens,
    previews: &mut Previews,
    session: &Session,
    node: Option<&Node>,
    port: &str,
    port_type: Option<PortType>,
) -> (Tile<'static>, String) {
    let shown = node.and_then(|node| {
        let at = node.outputs.iter().position(|output| output.name == port)?;
        let made = node.active.and_then(|id| node.history.iter().find(|generation| generation.id == id)).and_then(|generation| generation.outputs.get(at));
        let value = made.or_else(|| node.params.get("asset"))?;
        match value {
            Value::Media(asset) => Some(asset),
            Value::List(items) => items.iter().find_map(|item| if let Value::Media(asset) = item { Some(asset) } else { None }),
            _ => None,
        }
    });
    if let Some(asset) = shown {
        return super::library_browsers::thumbnail(ui.ctx(), t, previews, session, asset, "this card");
    }
    let kind = port_type.map(|port_type| port_type.modality);
    (super::library_browsers::kind_tile(t, kind), port_type.map_or("File", kind_words).to_owned())
}

/// One input, output or setting: its picture, its name to edit, and what it is.
struct Row<'a> {
    salt: egui::Id,
    /// "Input", "Output" or "Setting", for a screen reader.
    what: &'a str,
    picture: (Tile<'static>, String),
    words: String,
    error: Option<&'a str>,
    /// None of the outputs is made from its card.
    used: bool,
}

impl Row<'_> {
    /// Returns whether it was taken out.
    fn show(self, ui: &mut Ui, t: &Tokens, name: &mut String, description: &mut String) -> bool {
        let noted = self.salt.with("note");
        let mut open = !description.is_empty() || ui.data(|data| data.get_temp::<bool>(noted)).unwrap_or(false);
        let mut taken_out = false;
        let called = if name.trim().is_empty() { "this one".to_owned() } else { super::sheet_view::line(name) };
        ui.push_id(self.salt, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = t.space_m;
                let (tile, says) = self.picture;
                controls::tile(ui, t, tile, t.object_picture).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, &says));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = vec2(t.space_xs, t.space_xs);
                    ui.spacing_mut().interact_size.y = t.control_height;
                    let line = vec2(ui.available_width(), t.control_height);
                    ui.allocate_ui_with_layout(line, Layout::right_to_left(egui::Align::Center), |ui| {
                        let off = controls::icon_button(ui, t, Icon::Close, &format!("Take out {called}"), None, Size::Panel, false);
                        taken_out = off.clicked();
                        let note = controls::icon_button(ui, t, Icon::Info, &format!("Say what {called} is for"), None, Size::Panel, open);
                        if note.clicked() && description.is_empty() {
                            open = !open;
                            ui.data_mut(|data| data.insert_temp(noted, open));
                        }
                        let field = field(ui, t, name, &format!("{} name", self.what), "Name", MAX_TECHNIQUE_NAME_BYTES);
                        if self.error.is_some() && !field.has_focus() {
                            ui.painter().rect_stroke(field.rect, t.control_radius, Stroke::new(t.stroke_medium, t.danger), StrokeKind::Inside);
                        }
                        if let Some(error) = self.error {
                            ui.ctx().accesskit_node_builder(field.id, |node| {
                                node.set_invalid(egui::accesskit::Invalid::True);
                                node.set_description(error);
                            });
                        }
                    });
                    if let Some(error) = self.error {
                        controls::standing(ui, t, Icon::Error, t.danger, error);
                    } else if !self.used {
                        controls::note(ui, t, "None of the outputs is made from it, so it is left out.");
                    } else {
                        super::library_browsers::facts(ui, t, self.words);
                    }
                    if open {
                        field(ui, t, description, &format!("What {called} is for"), "What it is for, in a few words", MAX_DESCRIPTION);
                    }
                });
            });
        });
        taken_out
    }
}

/// A line of text that says what it is in its place, not above it.
fn field(ui: &mut Ui, t: &Tokens, value: &mut String, name: &str, empty: &str, limit: usize) -> egui::Response {
    ui.spacing_mut().interact_size.y = t.control_height;
    let edit = egui::TextEdit::singleline(value).hint_text(empty).char_limit(limit).desired_width(ui.available_width());
    let response = ui.add_field(edit);
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(name));
    response
}

/// A quiet button that opens a menu of what else could be listed.
fn add_menu(ui: &mut Ui, t: &Tokens, name: &str, why_not: Option<&str>, rows: impl FnOnce(&mut Ui)) {
    let button = controls::button(name).look(Look::Quiet).size(Size::Card).icon(Icon::Plus).enabled(why_not).show(ui, t);
    crate::stock::menu_popup(egui::Popup::menu(&button)).show(|ui| {
        ui.set_min_width(t.file_menu_width);
        ui.set_max_width(t.file_menu_width);
        let tall = (ui.ctx().content_rect().height() - t.navigation_margin * 2.0).max(t.control_height);
        egui::ScrollArea::vertical().max_height(tall).show(ui, rows);
    });
}

fn same_port(port: &TechniqueDraftPort, choice: &TechniquePortChoice) -> bool {
    port.node == choice.node && port.port == choice.port
}

/// Takes back what was `out`, else makes a row of `choice`, under a name that isn't `taken`.
fn put_in(rows: &mut Vec<TechniqueDraftPort>, out: &mut Vec<TechniqueDraftPort>, choice: &TechniquePortChoice, taken: &BTreeSet<String>) {
    let back = out.iter().position(|port| same_port(port, choice)).map(|at| out.remove(at));
    rows.push(back.unwrap_or_else(|| TechniqueDraftPort {
        node: choice.node,
        port: choice.port.clone(),
        name: free_name(&choice.name, taken),
        description: String::new(),
        key: None,
    }));
}

fn free_name(name: &str, taken: &BTreeSet<String>) -> String {
    let mut own = name.to_owned();
    let mut n = 1u32;
    while taken.contains(&own) {
        n = n.saturating_add(1);
        own = format!("{name} {n}");
    }
    own
}

/// What cards that use the last version would lose by a change to `part`, said where it was made.
fn losses(ui: &mut Ui, t: &Tokens, form: &Form, part: TechniquePart) {
    for change in form.found().into_iter().flat_map(|found| &found.changes).filter(|change| change.part == part && change.affected > 0) {
        remark(ui, t, Tone::Warning, &change.message);
    }
}

/// The two sections of ports.
fn ports(ui: &mut Ui, t: &Tokens, form: &mut Form, part: TechniquePart, source: &Canvas, session: &Session, previews: &mut Previews) {
    let input = part == TechniquePart::Inputs;
    let (what, title, about, none) = if input {
        (
            "Input",
            "Inputs",
            "What someone gives it at each use, such as a photo or a text. What is on the card now is their example.",
            "It asks for nothing: each use makes what these cards make now.",
        )
    } else {
        ("Output", "Outputs", "What someone gets back, to save it or to wire it on.", "")
    };
    let count = if input { form.of.draft.inputs.len() } else { form.of.draft.outputs.len() };
    controls::section_head(ui, t, title, &if count > 0 { count.to_string() } else { String::new() });
    controls::note(ui, t, if count == 0 && !none.is_empty() { none } else { about });
    ui.add_space(t.space_xs);
    let mut taken_out = None;
    for at in 0..count {
        let rows = if input { &form.of.draft.inputs } else { &form.of.draft.outputs };
        let Some(mut port) = rows.get(at).cloned() else { continue };
        let choices = if input { &form.of.inputs } else { &form.of.outputs };
        let choice = choices.iter().find(|choice| same_port(&port, choice));
        let row = Row {
            salt: egui::Id::new((what, port.node, &port.port)),
            what,
            picture: picture(ui, t, previews, session, source.nodes().get(&port.node), &port.port, choice.map(|choice| choice.port_type)),
            words: port_words(choice, &port.name, input),
            error: form.issue(part, at),
            used: form.used(part, at),
        };
        if row.show(ui, t, &mut port.name, &mut port.description) {
            taken_out = Some(at);
        }
        let rows = if input { &mut form.of.draft.inputs } else { &mut form.of.draft.outputs };
        if let Some(row) = rows.get_mut(at) {
            *row = port;
        }
    }
    if let Some(issue) = form.found().and_then(|found| found.issues.iter().find(|issue| issue.part == part && issue.index.is_none())) {
        remark(ui, t, Tone::Error, &issue.message);
    }
    losses(ui, t, form, part);
    let TechniqueSuggestion { draft, inputs, outputs, .. } = &mut form.of;
    let taken: BTreeSet<String> = draft.inputs.iter().chain(&draft.outputs).map(|port| port.name.clone()).collect();
    let made_from = nodecraft_graph::upstream_of(source, draft.outputs.iter().map(|output| output.node));
    let gives: BTreeSet<NodeId> = draft.outputs.iter().map(|output| output.node).collect();
    let asks: BTreeSet<NodeId> = draft.inputs.iter().map(|port| port.node).collect();
    let (rows, out, choices) = if input { (&mut draft.inputs, &mut form.out.inputs, &*inputs) } else { (&mut draft.outputs, &mut form.out.outputs, &*outputs) };
    if let Some(at) = taken_out.filter(|at| *at < rows.len()) {
        out.push(rows.remove(at));
    }
    let others: Vec<&TechniquePortChoice> = choices.iter().filter(|choice| !rows.iter().any(|port| same_port(port, choice))).collect();
    let (name, why_not) = match (input, others.is_empty()) {
        (true, true) => ("Add an input", Some("Every card that could be one is listed. An input is a card nothing is wired into.")),
        (true, false) => ("Add an input", None),
        (false, true) => ("Add an output", Some("Every result is listed")),
        (false, false) => ("Add an output", None),
    };
    add_menu(ui, t, name, why_not, |ui| {
        for choice in others {
            let why_not = match input {
                true if gives.contains(&choice.node) => Some("It is an output already"),
                true if !made_from.contains(&choice.node) => Some("None of the outputs is made from it"),
                false if asks.contains(&choice.node) => Some("It is an input already"),
                _ => None,
            };
            let several = choices.iter().filter(|other| other.node == choice.node).count() > 1;
            let name = if several { format!("{}: {}", choice.card, choice.name) } else { choice.card.clone() };
            let row = ui.menu_row(Icon::of(choice.port_type.modality), &super::sheet_view::line(&name), why_not);
            if row.on_hover_text(port_words(Some(choice), &choice.card, input)).clicked() {
                put_in(rows, out, choice, &taken);
            }
        }
    });
}

fn settings(ui: &mut Ui, t: &Tokens, form: &mut Form) {
    let count = form.of.draft.params.len();
    controls::section_head(ui, t, "Settings", &if count > 0 { count.to_string() } else { String::new() });
    controls::note(
        ui,
        t,
        if count == 0 {
            "Nothing else can be changed: the cards inside keep the settings they have now."
        } else {
            "What someone may change at each use. Every other setting stays as it is now."
        },
    );
    ui.add_space(t.space_xs);
    let mut taken_out = None;
    for at in 0..count {
        let Some(mut param) = form.of.draft.params.get(at).cloned() else { continue };
        let choice = form.of.params.iter().find(|choice| choice.node == param.node && choice.param == param.param);
        let row = Row {
            salt: egui::Id::new(("Setting", param.node, &param.param)),
            what: "Setting",
            picture: (Tile::Kind(Icon::Sliders, t.text_muted), "Setting".into()),
            words: param_words(choice, &param.name),
            error: form.issue(TechniquePart::Params, at),
            used: form.used(TechniquePart::Params, at),
        };
        if row.show(ui, t, &mut param.name, &mut param.description) {
            taken_out = Some(at);
        }
        if let Some(row) = form.of.draft.params.get_mut(at) {
            *row = param;
        }
    }
    losses(ui, t, form, TechniquePart::Params);
    let inside: BTreeSet<NodeId> = form.found().map(|found| found.nodes.iter().copied().collect()).unwrap_or_default();
    let (rows, out) = (&mut form.of.draft.params, &mut form.out.params);
    if let Some(at) = taken_out.filter(|at| *at < rows.len()) {
        out.push(rows.remove(at));
    }
    let taken: BTreeSet<String> = rows.iter().map(|param| param.name.clone()).collect();
    let mut cards: Vec<(NodeId, Vec<&TechniqueParamChoice>)> = Vec::new();
    for choice in form.of.params.iter().filter(|choice| inside.contains(&choice.node)) {
        if rows.iter().any(|param| param.node == choice.node && param.param == choice.param) {
            continue;
        }
        match cards.iter_mut().find(|(node, _)| *node == choice.node) {
            Some((_, choices)) => choices.push(choice),
            None => cards.push((choice.node, vec![choice])),
        }
    }
    let why_not = cards.is_empty().then_some("These cards have no other setting");
    add_menu(ui, t, "Add a setting", why_not, |ui| {
        let mut chosen = None;
        for (node, choices) in &cards {
            let card = choices.first().map_or("", |choice| choice.card.as_str());
            ui.push_id(node, |ui| {
                ui.submenu(Icon::Sliders, &super::sheet_view::line(card), t.file_menu_width, |ui| {
                    for choice in choices {
                        let row = ui.menu_row(Icon::Plus, &super::sheet_view::line(&choice.label), None);
                        let row = match &choice.example {
                            Some(now) => row.on_hover_text(format!("Now “{now}”")),
                            None => row,
                        };
                        if row.clicked() {
                            chosen = Some(*choice);
                        }
                    }
                });
            });
        }
        if let Some(choice) = chosen {
            let back = out.iter().position(|param| param.node == choice.node && param.param == choice.param).map(|at| out.remove(at));
            rows.push(back.unwrap_or_else(|| TechniqueDraftParam {
                node: choice.node,
                param: choice.param.clone(),
                name: free_name(&choice.name, &taken),
                description: String::new(),
                key: None,
            }));
            ui.close();
        }
    });
}

/// What is different from the last version, and what that means for the cards that use it.
fn since(ui: &mut Ui, t: &Tokens, found: &Check, missing: &[String]) {
    let Some(last) = found.since else { return };
    controls::section_head(ui, t, &format!("Since version {last}"), "");
    if !missing.is_empty() {
        remark(ui, t, Tone::Warning, format!("The cards of {} are gone, so version {} would be without.", missing.join(", "), found.version));
    }
    if found.changes.is_empty() {
        controls::note(ui, t, "Nothing has changed.");
    }
    for change in &found.changes {
        let icon = match change.change {
            TechniqueChangeKind::Added => Icon::Plus,
            TechniqueChangeKind::Removed => Icon::Minus,
            TechniqueChangeKind::Renamed => Icon::Text,
            TechniqueChangeKind::Retyped | TechniqueChangeKind::Edited => Icon::Sliders,
        };
        controls::standing(ui, t, icon, t.text_muted, &change.message);
    }
    if !found.uses.is_empty() {
        let cards = counted(found.uses.len(), "card uses this Technique. It stays", "cards use this Technique. They stay");
        controls::note(ui, t, &format!("{cards} as before until upgraded."));
    }
}

/// How many cards it is made of, and which weren't picked.
fn inside(ui: &mut Ui, t: &Tokens, found: &Check, picked: &[NodeId]) -> Option<Ask> {
    controls::section_head(ui, t, "Cards inside", &found.nodes.len().to_string());
    let more = found.nodes.iter().filter(|node| !picked.is_empty() && !picked.contains(node)).count();
    let words = match more {
        0 => "The outputs and every card they are made from. They are copied, so you can go on changing these.".to_owned(),
        n => format!(
            "{} you didn't select: the outputs are made from {} too.",
            counted(n, "of them is one", "of them are ones"),
            if n == 1 { "it" } else { "them" }
        ),
    };
    controls::note(ui, t, &words);
    let mut ask = None;
    controls::entry_buttons(ui, t, |ui| {
        let select = controls::button("Select them").look(Look::Quiet).size(Size::Card).show(ui, t);
        if select.on_hover_text("Select these cards on the canvas").clicked() {
            ask = Some(Ask::Select(found.nodes.clone()));
        }
    });
    ask
}

impl Form {
    /// Everything between the panel's header and its footer.
    fn show(&mut self, ui: &mut Ui, t: &Tokens, picked: &[NodeId], source: &Canvas, session: &Session, previews: &mut Previews) -> Option<Ask> {
        let mut ask = None;
        ui.spacing_mut().item_spacing.y = t.space_s;
        if self.of.draft.technique.is_none() {
            controls::note(ui, t, "A Technique is a few cards packed into one. Use it on any canvas, or open it as an app with a form to fill in.");
            ui.add_space(t.space_xs);
        }
        if !self.before.is_empty() {
            let version = self.before.iter().find(|(id, ..)| Some(*id) == self.of.draft.technique);
            let again = |name: &str, version: u32| format!("Version {} of “{}”", version.saturating_add(1), super::sheet_view::line(name));
            let shown = version.map_or_else(|| "A new Technique".to_owned(), |(_, name, version)| again(name, *version));
            Field { label: "Publish as", ..Default::default() }.choice(ui, t, &shown, |ui| {
                for (id, name, version) in &self.before {
                    let row = controls::MenuRow { name: &again(name, *version), chosen: Some(self.of.draft.technique == Some(*id)), ..Default::default() };
                    if row.show(ui, t).clicked() {
                        ask = Some(Ask::Start(Some(*id)));
                    }
                }
                let row = controls::MenuRow { name: "A new Technique", chosen: Some(self.of.draft.technique.is_none()), ..Default::default() };
                if row.show(ui, t).clicked() {
                    ask = Some(Ask::Start(None));
                }
            });
        }
        let first = |part: TechniquePart| {
            let found = self.checked.as_ref().and_then(|checked| checked.found.as_ref().ok());
            found.and_then(|found| found.issues.iter().find(|issue| issue.part == part)).map(|issue| issue.message.clone())
        };
        let named = first(TechniquePart::Name);
        let limit = Some(MAX_TECHNIQUE_NAME_BYTES);
        Field { label: "Name", error: named.as_deref(), limit, ..Default::default() }.text(ui, t, &mut self.of.draft.name);
        Field { label: "What it does", empty: Some("Optional"), limit: Some(MAX_DESCRIPTION), ..Default::default() }.text(
            ui,
            t,
            &mut self.of.draft.description,
        );
        // What is wrong with a card is said before the rows, where it is seen.
        if let Some(found) = self.found() {
            for issue in found
                .issues
                .iter()
                .filter(|issue| matches!(issue.part, TechniquePart::Cards | TechniquePart::Description | TechniquePart::Category | TechniquePart::Tags))
            {
                remark(ui, t, Tone::Error, crate::palette::sentence(&issue.message));
                if let Some(node) = issue.node.filter(|node| source.nodes().contains_key(node)) {
                    ui.push_id(node, |ui| {
                        if controls::button("Show the card").size(Size::Card).show(ui, t).clicked() {
                            ask = Some(Ask::Show(node));
                        }
                    });
                }
            }
        }
        ports(ui, t, self, TechniquePart::Inputs, source, session, previews);
        ports(ui, t, self, TechniquePart::Outputs, source, session, previews);
        settings(ui, t, self);
        if let Some(Checked { found: Ok(found), .. }) = &self.checked {
            since(ui, t, found, &self.of.missing);
            if !found.nodes.is_empty() {
                ask = inside(ui, t, found, picked).or(ask);
            }
        }
        controls::fold(ui, t, "publish.filing", "Category and tags", |ui| {
            Field { label: "Category", empty: Some("None"), limit: Some(MAX_TECHNIQUE_NAME_BYTES), ..Default::default() }.text(
                ui,
                t,
                &mut self.of.draft.category,
            );
            Field { label: "Tags", hint: Some("With commas between them"), limit: Some(MAX_DESCRIPTION), ..Default::default() }.text(ui, t, &mut self.tags);
        });
        if let Some(error) = &self.error {
            remark(ui, t, Tone::Error, error);
        }
        ask
    }

    fn footer(&self, ui: &mut Ui, t: &Tokens) -> Option<Ask> {
        let mut ask = None;
        let publish = match self.found().map(|found| found.version) {
            Some(version) if version > 1 => format!("Publish version {version}"),
            _ => "Publish".to_owned(),
        };
        if controls::button(publish).look(Look::Primary).enabled(self.why_not()).show(ui, t).clicked() {
            ask = Some(Ask::Publish);
        }
        if controls::button("Cancel").look(Look::Quiet).show(ui, t).clicked() {
            ask = Some(Ask::Close);
        }
        ui.with_layout(Layout::left_to_right(egui::Align::Center), |ui| {
            let Some(checked) = &self.checked else { return };
            match &checked.found {
                Ok(found) if found.issues.is_empty() => super::library_browsers::facts(ui, t, each_use(found)),
                Ok(found) => {
                    controls::mark(ui, t, Icon::Error, t.danger, Role::Hint.line_height());
                    super::library_browsers::facts(ui, t, counted(found.issues.len(), "thing to fix", "things to fix"));
                }
                Err(error) => super::library_browsers::facts(ui, t, error.as_str()),
            }
        });
        ask
    }
}

impl Published {
    /// How many cards still run an older version of it.
    fn older(&self, document: &Project) -> usize {
        let older =
            |node: &&Node| nodecraft_nodes::technique::interface(node).is_ok_and(|pinned| pinned.technique == self.technique && pinned.version < self.version);
        let plain = document.canvases().values().filter(|canvas| canvas.kind() == nodecraft_graph::CanvasKind::Canvas);
        plain.flat_map(|canvas| canvas.nodes().values()).filter(|node| node.kind == nodecraft_nodes::technique::ID).filter(older).count()
    }

    fn show(&self, ui: &mut Ui, t: &Tokens, document: &Project, library: bool) -> Option<Ask> {
        let mut ask = None;
        ui.spacing_mut().item_spacing.y = t.space_s;
        let hint = "It is in this project now, listed under Techniques. You can go on changing its cards here: what is published stays as it is.";
        let name = format!("“{}” is published as version {}", super::sheet_view::line(&self.name), self.version);
        controls::Entry { picture: Some(Tile::Kind(Icon::Success, t.done)), name: &name, hint, whole: true, say: None }.show(ui, t, |_| {});
        let older = self.older(document);
        if older > 0 {
            let name = counted(older, "card runs an older version", "cards run an older version");
            let hint = "Upgrading keeps the wires and values that still fit. One undo takes it back.";
            let picture = Some(Tile::Kind(Icon::Technique, t.text_muted));
            controls::Entry { picture, name: &name, hint, whole: true, say: None }.show(ui, t, |ui| {
                if controls::button("Upgrade").size(Size::Card).name(&format!("Upgrade {}", counted(older, "card", "cards"))).show(ui, t).clicked() {
                    ask = Some(Ask::Upgrade);
                }
            });
        } else if let Some(n) = self.upgraded {
            let words = format!("{} version {} now.", counted(n, "card runs", "cards run"), self.version);
            controls::standing(ui, t, Icon::Success, t.done, &words);
        }
        if library {
            let picture = Some(Tile::Kind(Icon::Save, t.text_muted));
            let (name, hint) = if self.kept {
                ("Kept in your library", "Every project can place it from the Techniques panel.")
            } else {
                ("Use it in other projects", "Your library keeps a copy, without its example results.")
            };
            controls::Entry { picture, name, hint, whole: true, say: None }.show(ui, t, |ui| {
                if !self.kept && controls::button("Add to library").size(Size::Card).show(ui, t).clicked() {
                    ask = Some(Ask::Keep);
                }
            });
        }
        if let Some(error) = &self.error {
            remark(ui, t, Tone::Error, error);
        }
        ask
    }

    fn footer(ui: &mut Ui, t: &Tokens, why_not: Option<&str>) -> Option<Ask> {
        let mut ask = None;
        let place = controls::button("Use it here").look(Look::Primary).enabled(why_not).show(ui, t);
        if place.on_hover_text("A card running this version, in the middle of the view").clicked() {
            ask = Some(Ask::Use);
        }
        let app = controls::button("Open as app").enabled(why_not).show(ui, t);
        if app.on_hover_text("Place it and open its form").clicked() {
            ask = Some(Ask::OpenAsApp);
        }
        if controls::button("Done").look(Look::Quiet).show(ui, t).clicked() {
            ask = Some(Ask::Close);
        }
        ask
    }
}

impl NodeCraftApp {
    /// Whether this canvas has something to publish, else why not.
    pub(super) fn can_publish(&self) -> Result<(), String> {
        self.session.enabled(COMMAND, &json!({"canvas": self.canvas})).map_err(|error| error.message)
    }

    /// Opens the panel for the selection, or for the whole canvas when no more than one card is
    /// selected: from the palette or a panel, that one may be there by chance.
    pub(super) fn publish_canvas(&mut self, technique: Option<TechniqueId>) -> bool {
        let nodes = if self.selection.nodes().len() > 1 { self.selected_ids() } else { Vec::new() };
        self.open_publishing(self.canvas, nodes, technique)
    }

    /// Opens the panel for the cards a menu was opened on.
    pub(super) fn publish_selection(&mut self, technique: Option<TechniqueId>) {
        let nodes = self.selected_ids();
        self.open_publishing(self.canvas, nodes, technique);
    }

    fn selected_ids(&self) -> Vec<NodeId> {
        self.selection.nodes().iter().copied().collect()
    }

    /// Opens the panel to publish `nodes` of `canvas`; whether it could.
    pub(super) fn open_publishing(&mut self, canvas: CanvasId, nodes: Vec<NodeId>, technique: Option<TechniqueId>) -> bool {
        match Form::new(&mut self.session, canvas, &nodes, technique) {
            Ok(form) => {
                self.publishing = Some(Publishing { canvas, lineage: self.session.document_lineage(), nodes, stage: Stage::Fill(Box::new(form)) });
                true
            }
            Err(error) => {
                self.notice = self.notices.error(crate::palette::sentence(&error.message));
                false
            }
        }
    }

    /// The panel, while it is open.
    pub(super) fn publishing_window(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(mut publishing) = self.publishing.take() else { return };
        // A tool the person works in beside the canvas (#1116).
        if self.tool_escape.take_if(|tool| *tool == super::ToolEscape::Publishing).is_some()
            || !self.session.is_current_document(&publishing.lineage)
            || !self.session.document().canvases().contains_key(&publishing.canvas)
        {
            return;
        }
        let panel_id = publishing.panel_id();
        let Publishing { canvas, nodes, stage, .. } = &mut publishing;
        let (session, previews) = (&mut self.session, &mut self.previews);
        if let Stage::Fill(form) = stage {
            form.check(session, *canvas, nodes);
        }
        let session = &*session;
        let Some(source) = session.document().canvases().get(canvas) else { return };
        let library = session.enabled("library.list", &json!({})).is_ok();
        let here = session.document().canvases().get(&self.canvas).is_some_and(|canvas| canvas.kind() == nodecraft_graph::CanvasKind::Canvas);
        let mut open = true;
        let (mut ask, mut foot) = (None, None);
        let width = t.dialog_width.min(crate::floating::body_width(ctx, t));
        let title = match stage {
            Stage::Fill(form) if form.of.draft.technique.is_some() => "Publish new version",
            Stage::Fill(_) => "Publish as Technique",
            Stage::Done(_) => "Published",
        };
        let panel = crate::floating::panel(ctx, title, panel_id, crate::floating::Home::CenterTop, t).open(&mut open).default_width(width);
        // Two borrows of the same stage: the body edits it, the footer reads what the body left.
        let stage = std::cell::RefCell::new(stage);
        panel.show_with_footer(
            ctx,
            |ui| {
                ask = match &mut **stage.borrow_mut() {
                    Stage::Fill(form) => form.show(ui, t, nodes, source, session, previews),
                    Stage::Done(done) => done.show(ui, t, session.document(), library),
                };
            },
            |ui| {
                foot = match &**stage.borrow() {
                    Stage::Fill(form) => form.footer(ui, t),
                    Stage::Done(_) => Published::footer(ui, t, (!here).then_some("Open a canvas with cards first")),
                };
            },
        );
        if let Some(ask) = ask.or(foot) {
            ctx.request_repaint();
            open &= self.publishing_ask(&mut publishing, ask, t);
            if publishing.panel_id() != panel_id {
                crate::floating::gives_way(ctx, panel_id);
            }
        }
        if open && self.publishing.is_none() {
            self.publishing = Some(publishing);
        }
    }

    /// Does what the panel asked for; whether it stays open.
    fn publishing_ask(&mut self, publishing: &mut Publishing, ask: Ask, t: &Tokens) -> bool {
        match ask {
            Ask::Close => return false,
            Ask::Select(nodes) => {
                self.open_canvas(publishing.canvas);
                self.selection.replace(nodes.into_iter().collect());
            }
            Ask::Show(node) => self.show_card(publishing.canvas, node),
            Ask::Start(technique) => match Form::new(&mut self.session, publishing.canvas, &publishing.nodes, technique) {
                Ok(form) => publishing.stage = Stage::Fill(Box::new(form)),
                Err(error) => {
                    if let Stage::Fill(form) = &mut publishing.stage {
                        form.error = Some(crate::palette::sentence(&error.message));
                    }
                }
            },
            Ask::Publish => {
                if let Stage::Fill(form) = &mut publishing.stage {
                    match self.publish_form(form) {
                        Ok(done) => {
                            publishing.stage = Stage::Done(done);
                            // The library's list and the panel's rows are read again.
                            self.library.reset();
                        }
                        Err(error) => form.error = Some(crate::palette::sentence(&error.message)),
                    }
                }
            }
            Ask::Use | Ask::OpenAsApp | Ask::Upgrade | Ask::Keep => {
                let Stage::Done(done) = &mut publishing.stage else { return true };
                let result = match ask {
                    Ask::Upgrade => self.session.dispatch("technique.upgrade_all", &json!({"version": done.canvas})).map(|made| {
                        done.upgraded = made.get("nodes").and_then(Json::as_array).map(Vec::len);
                    }),
                    Ask::Keep => self.session.dispatch("library.add", &json!({"canvas": done.canvas})).map(|_| {
                        done.kept = true;
                        self.library.reset();
                    }),
                    _ => self.place_technique(t, "technique.place", json!({"version": done.canvas})),
                };
                match result {
                    Err(error) => done.error = Some(crate::palette::sentence(&error.message)),
                    Ok(()) => {
                        done.error = None;
                        let placed = self.selected_technique();
                        if let (Ask::OpenAsApp, Some(node)) = (&ask, placed) {
                            self.open_app_mode(node);
                        }
                        return matches!(ask, Ask::Upgrade | Ask::Keep);
                    }
                }
            }
        }
        true
    }

    fn publish_form(&mut self, form: &Form) -> Result<Published, Error> {
        let checked = form.checked.as_ref().ok_or_else(unreadable)?;
        let draft = &checked.sent.draft;
        let document = self.session.document();
        let canvas = ids::random_id(|bytes| document.canvases().contains_key(&CanvasId::from_bytes(*bytes))).map(CanvasId::from_bytes)?;
        let seed = ids::random_id(|_| false).map(NodeId::from_bytes)?;
        let technique = match draft.technique {
            Some(technique) => technique,
            None => ids::random_id(|_| false).map(TechniqueId::from_bytes)?,
        };
        let mut params = serde_json::to_value(draft).map_err(|_| unreadable())?;
        let fields = params.as_object_mut().ok_or_else(unreadable)?;
        fields.insert("published".into(), json!(canvas));
        fields.insert("seed".into(), json!(seed));
        fields.insert("technique".into(), json!(technique));
        let made = self.session.dispatch("technique.publish", &params)?;
        let version = made.get("version").and_then(Json::as_u64).and_then(|version| u32::try_from(version).ok()).unwrap_or(1);
        Ok(Published { name: draft.name.clone(), technique, version, canvas, kept: false, upgraded: None, error: None })
    }
}

#[cfg(test)]
#[path = "publish_technique_tests.rs"]
mod tests;
