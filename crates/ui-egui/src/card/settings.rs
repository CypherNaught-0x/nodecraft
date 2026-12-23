//! A card's settings: one control for each parameter its kind declares, and the rows of the kinds that
//! have some of their own.
use super::*;
use crate::controls::{self, Setting};
use crate::type_roles::Role;
use nodecraft_types::ParamSpec;

/// What a Folder card holds and gives: "12 of 40 images from Shoot".
pub fn folder_summary(node: &Node) -> String {
    use nodecraft_nodes::folder;
    let (stored, selected) = match (folder::stored(node), folder::selected(node)) {
        (Ok(stored), Ok(selected)) => (stored.len(), selected.len()),
        (Err(error), _) | (_, Err(error)) => return error.message,
    };
    if stored == 0 {
        return "Drop a folder here, or import one.".into();
    }
    let kind = match folder::modality(node) {
        Ok(nodecraft_types::Modality::Image) => "images",
        Ok(nodecraft_types::Modality::Video) => "videos",
        Ok(nodecraft_types::Modality::Audio) => "sounds",
        Ok(nodecraft_types::Modality::Mesh) => "3D models",
        Ok(nodecraft_types::Modality::Document) => "PDFs",
        _ => "files",
    };
    let name: String = folder::folder_name(node).chars().take(48).collect();
    let from = if name.is_empty() { String::new() } else { format!(" from {name}") };
    if selected == stored { format!("{stored} {kind}{from}") } else { format!("{selected} of {stored} {kind}{from}") }
}

/// The least and the most lines a card that holds nothing but a text has room for.
const SOLE_LINES: [usize; 2] = [4, 10];
/// Said on hover by a model's row while its model is fixed.
const MODEL_FIXED: &str = "The model can't be changed here right now";
/// Between a card's name for a folder and what it says about it.
const FOLDER: &str = "Folder";
/// Said on hover by what imports a folder into its card.
pub(super) const IMPORT_ABOUT: &str = "Choose a folder; its files replace the ones this card holds";

/// Whether `node`, a folder's card, holds no files.
pub(super) fn empty_folder(node: &Node) -> bool {
    nodecraft_nodes::folder::stored(node).is_ok_and(|files| files.is_empty())
}

pub(super) fn import_button(words: &'static str) -> controls::Button<'static> {
    controls::button(words).size(controls::Size::Card)
}

pub(super) struct Settings<'a> {
    pub node: &'a Node,
    pub descriptor: Option<&'a NodeDescriptor>,
    pub roles: Option<&'a Roles>,
    pub visible: Option<&'a BTreeSet<String>>,
    pub enabled: Option<&'a BTreeSet<String>>,
    pub listed: Option<&'a BTreeMap<String, Listed>>,
    pub lists: Option<&'a nodecraft_types::OptionLists>,
    /// The name of the model in use, where the catalogue knows it.
    pub model: Option<&'a str>,
    /// The card has a composer, which owns some of the parameters.
    pub composer: bool,
    /// The parameter that is the composer's footer's.
    pub in_footer: Option<&'a str>,
    /// The file the card has no value for yet, which its empty slot says.
    pub missing: Option<&'a ParamSpec>,
    /// The file it holds, which the row of its port says.
    pub held: Option<&'a ParamSpec>,
    /// Why the card needs an update, when it does.
    pub outdated: Option<&'a str>,
    pub export_folder: Option<&'a str>,
    pub include_recipe: bool,
    /// The parameters that have a row, in order: worked out once, for a card asks for them many times a frame.
    rows: Vec<&'a ParamSpec>,
}

impl<'a> Settings<'a> {
    /// Those `node` has on that `basis`, which knows the parameters it shows; nothing is known about its lists,
    /// its plugin and its folder.
    pub fn of(node: &'a Node, basis: &Basis<'a>) -> Self {
        let Basis { descriptor, roles, visible, layout, .. } = *basis;
        let composer = descriptor.filter(|d| generate::has_composer(node, d));
        let mut settings = Self {
            node,
            descriptor,
            roles,
            visible,
            enabled: None,
            listed: None,
            lists: None,
            model: None,
            composer: composer.is_some(),
            in_footer: composer.and_then(|d| composer::aspect(d, roles, visible)).map(|spec| spec.name.as_str()),
            missing: None,
            held: None,
            outdated: None,
            export_folder: None,
            include_recipe: false,
            rows: Vec::new(),
        };
        settings.rows = settings.shown();
        let file = |empty: bool| settings.rows().find(|spec| matches!(spec.control, ParamControl::Asset { .. }) && settings.value(spec).is_none() == empty);
        // A source has the left half of its first row of ports to spare.
        let row = node.inputs.is_empty() && descriptor.is_some_and(|d| d.inputs.is_empty() && !d.outputs.is_empty());
        let held = file(false).filter(|_| row);
        let missing = file(true).filter(|_| layout == nodecraft_graph::CardLayout::Roomy);
        (settings.held, settings.missing) = (held, missing);
        // What the slot or the row of its port says has none here.
        settings.rows.retain(|spec| [missing, held].iter().flatten().all(|file| file.name != spec.name));
        settings
    }

    fn rows(&self) -> impl Iterator<Item = &'a ParamSpec> + use<'a, '_> {
        self.rows.iter().copied()
    }

    /// The parameters there is something to set of, the model first: everything else depends on it.
    fn shown(&self) -> Vec<&'a ParamSpec> {
        let specs = self.descriptor.map_or(&[][..], |d| d.params.params.as_slice());
        let shown = |spec: &&'a ParamSpec| {
            self.visible.is_some_and(|visible| visible.contains(&spec.name))
                // Owned either way: with the overlay hidden these parameters are simply not shown, which
                // is the point of a clean board (#321).
                && !generate::owns_parameter(self.composer, self.roles, &spec.name)
                && self.in_footer != Some(spec.name.as_str())
                // A workflow card's model is fixed: it runs the workflow it holds.
                && !(self.node.kind == nodecraft_nodes::comfy_workflow::ID && spec.name == nodecraft_nodes::comfy_workflow::MODEL)
        };
        let (mut rows, rest): (Vec<_>, Vec<_>) = specs.iter().filter(shown).partition(|spec| self.is_model(spec));
        rows.extend(rest);
        rows
    }

    fn is_model(&self, spec: &ParamSpec) -> bool {
        nodecraft_engine::generation_catalog::GenerationCatalog::is_model_selector(&self.node.kind, &spec.name)
    }

    /// The text that is all the card holds, which then fills it without a heading of its own.
    fn sole_text(&self) -> Option<&'a ParamSpec> {
        let mut rows = self.rows();
        let only = rows.next().filter(|spec| rows::is_block(&spec.control))?;
        (rows.next().is_none() && !self.has_notes()).then_some(only)
    }

    /// Whether something stands above the rows.
    fn has_notes(&self) -> bool {
        self.outdated.is_some() || self.descriptor.is_none() || self.node.kind == nodecraft_nodes::export::ID || self.holds_folder()
    }

    /// Why the card needs an update is said in full, under the button that does it: what is short of room
    /// then is the sentence, not the button.
    fn says_why_below(&self) -> bool {
        self.descriptor.is_some() && !self.rows.is_empty()
    }

    /// It is a folder's card, and not empty: an empty one has all it says and offers in its slot.
    fn holds_folder(&self) -> bool {
        self.node.kind == nodecraft_nodes::folder::ID && !empty_folder(self.node)
    }

    /// The hint under a row whose list hasn't been fetched.
    fn hint(&self, spec: &ParamSpec) -> Option<&'static str> {
        let list = self.listed.and_then(|listed| listed.get(&spec.name))?;
        let text = self.value(spec).is_none_or(|value| matches!(value, Value::Text(_)));
        if text && list.choices(self.lists).is_none() { list.hint() } else { None }
    }

    pub fn value(&self, spec: &'a ParamSpec) -> Option<&'a Value> {
        self.node.params.get(&spec.name).or(spec.default.as_ref())
    }

    /// How tall its rows are, all of them; 0 when there is nothing to set.
    pub fn rows_height(&self, t: &Tokens) -> f32 {
        if let Some(text) = self.sole_text() {
            // What is written, in as many lines as a card with nothing else has room for.
            let words = if let Some(Value::Text(text)) = self.value(text) { text.as_str() } else { "" };
            return layout::lines(words, SOLE_LINES[1]).max(SOLE_LINES[0]) as f32 * Role::Body.line_height() + t.space_s * 2.0;
        }
        let line = Role::Hint.line_height() + rows::GAP;
        let row = t.card_row_height + rows::GAP;
        let mut height: f32 = self.rows().map(|spec| rows::height(spec, t) + self.hint(spec).map_or(0.0, |_| line)).sum();
        if self.has_notes() {
            height += match (self.descriptor, self.node.kind.as_str()) {
                // A sentence or two.
                (None, _) => line * 3.0 + row,
                (Some(_), nodecraft_nodes::folder::ID) if self.holds_folder() => row,
                (Some(_), nodecraft_nodes::export::ID) => row * export_rows(),
                _ => 0.0,
            };
            if self.outdated.is_some() {
                height += row;
            }
        }
        if height > 0.0 {
            height -= rows::GAP;
        }
        height
    }

    /// The same with what is wrong with a value.
    pub fn height(&self, width: f32, error: Option<&str>, ui: &egui::Ui, t: &Tokens) -> f32 {
        let why = self.outdated.filter(|_| self.says_why_below()).map_or(0.0, |why| why_height(ui, why, width, t) + rows::GAP);
        self.rows_height(t) + why + error.map_or(0.0, |error| error_height(ui, error, width, t))
    }
}

/// How much room `why` takes, above the rows.
fn why_height(ui: &egui::Ui, why: &str, width: f32, t: &Tokens) -> f32 {
    let mut job = egui::text::LayoutJob::single_section(why.to_owned(), Role::Body.format(t.text_muted));
    job.wrap.max_width = width.max(1.0);
    ui.painter().layout_job(job).size().y
}

/// How much room `error` takes under the rows.
fn error_height(ui: &egui::Ui, error: &str, width: f32, t: &Tokens) -> f32 {
    let words = (width - t.icon_size - ui.spacing().item_spacing.x).max(1.0);
    ui.painter().layout(error.to_owned(), FontId::proportional(t.body_size), t.text, words).size().y.max(t.icon_size) + t.space_xs * 2.0
}

/// Draws them in `area`; what doesn't fit scrolls. What is wrong with a value is always in sight.
pub(super) fn show(ui: &mut egui::Ui, area: Rect, settings: &Settings<'_>, editor: &mut EditorState, intents: &mut Vec<Intent>, t: &Tokens) {
    let below = editor.error().map_or(0.0, |error| error_height(ui, error, area.width(), t)).min(area.height());
    let (area, problem) = area.split_top_bottom_at_y(area.bottom() - below);
    // The bar of rows that scroll stands in the card's margin: the rows are as wide with it as without.
    let sole = settings.sole_text();
    let wide = if sole.is_some() { area } else { area.with_max_x(area.right() + layout::MARGIN) };
    let mut body = ui.new_child(egui::UiBuilder::new().id_salt("body").max_rect(wide));
    body.set_clip_rect(wide.intersect(ui.clip_rect()));
    body.spacing_mut().item_spacing.y = rows::GAP;
    if let Some(spec) = sole {
        body.push_id(&spec.name, |ui| {
            let editable = settings.enabled.is_none_or(|names| names.contains(&spec.name));
            let changed = rows::framed(ui, area.height(), t, |ui, height| {
                let place = Place::Block { label: &spec.label, height, hint: "Write here", off: !editable };
                let value = settings.value(spec);
                crate::stock::waiting(ui, !editable, |ui| ui.add_enabled_ui(editable, |ui| entry(ui, &spec.control, value, &spec.name, editor, place, t)).inner)
            });
            if editable && let Some(value) = changed {
                intents.push(Intent::Parameter { name: spec.name.clone(), value });
            }
        });
    } else {
        // Under the controls, so the card layer's hit test says when the pointer is over the body.
        let wheel = body.interact(area, body.id().with("wheel"), Sense::hover());
        let parameters = egui::ScrollArea::vertical().id_salt("parameters").max_height(area.height()).auto_shrink([false, false]).show(&mut body, |ui| {
            ui.set_width(area.width());
            above(ui, settings, intents, t);
            // What the rows leave goes to the blocks of text among them.
            let blocks = settings.rows().filter(|spec| rows::is_block(&spec.control)).count();
            let spare = (area.height() - settings.rows_height(t)).max(0.0) / blocks.max(1) as f32;
            for spec in settings.rows() {
                ui.push_id(&spec.name, |ui| param(ui, spec, settings, rows::block_least(t) + spare, editor, intents, t));
            }
        });
        // Inner regions (a long text field) have taken their share already; this body takes what
        // it can of the rest and the canvas pans by whatever remains (#413).
        crate::scroll_chain::take(&body, wheel.contains_pointer(), &parameters, [false, true]);
    }
    if let Some(error) = editor.error() {
        let mut place = ui.new_child(egui::UiBuilder::new().id_salt("problem").max_rect(problem.shrink2(Vec2::new(0.0, t.space_xs))));
        place.set_clip_rect(problem.intersect(ui.clip_rect()));
        crate::feedback::inline_error(&mut place, t, error);
    }
}

/// One parameter.
fn param<'a>(ui: &mut egui::Ui, spec: &'a ParamSpec, settings: &Settings<'a>, block: f32, editor: &mut EditorState, intents: &mut Vec<Intent>, t: &Tokens) {
    let value = settings.value(spec);
    let editable = settings.enabled.is_none_or(|names| names.contains(&spec.name));
    if settings.is_model(spec) {
        return model(ui, spec, settings, value, editable, intents, t);
    }
    // A stored value of another type (a hand-edited project) keeps the ordinary control, which
    // shows it as it is.
    let text = value.is_none_or(|value| matches!(value, Value::Text(_)));
    let choices = settings.listed.and_then(|listed| listed.get(&spec.name)).filter(|_| text).and_then(|list| list.choices(settings.lists));
    // A stored copy of the default (a new card stores its defaults) is not an override.
    let overridden = settings.node.params.get(&spec.name).is_some_and(|stored| spec.default.as_ref() != Some(stored));
    // Without a seed each run draws one.
    let empty = if settings.composer && matches!(spec.control, ParamControl::Seed { .. }) { "Random" } else { "Not set" };
    let row = rows::Row { spec, value, editable, choices: choices.map(|choices| (choices, overridden)), empty };
    let changed = rows::show(ui, row, block, editor, t);
    if let Some(hint) = settings.hint(spec) {
        ui.add(egui::Label::new(Role::Hint.text(hint, t.text_muted)).truncate()).on_hover_text(hint);
    }
    if editable && let Some(value) = changed {
        intents.push(Intent::Parameter { name: spec.name.clone(), value });
    }
}

/// The model's row, which opens the model picker.
fn model(ui: &mut egui::Ui, spec: &ParamSpec, settings: &Settings<'_>, value: Option<&Value>, editable: bool, intents: &mut Vec<Intent>, t: &Tokens) {
    // A card whose saved model is known gets that model's schema, whose model parameter names it as
    // the default; the plain one doesn't.
    let (shown, id) = match value {
        None => (NO_MODEL.to_owned(), None),
        Some(Value::Text(id)) if spec.default.is_some() => (settings.model.unwrap_or(id).to_owned(), Some(id.as_str())),
        Some(Value::Text(id)) => (format!("Unavailable: {id}"), Some(id.as_str())),
        Some(_) => ("Unavailable saved model".to_owned(), None),
    };
    let shown: String = shown.chars().take(t.preview_chars).collect();
    let about = match id {
        Some(id) if id != shown => format!("{shown}\n{}", id.chars().take(t.preview_chars).collect::<String>()),
        _ => shown.clone(),
    };
    let fixed = format!("{about}\n\n{MODEL_FIXED}");
    let response = controls::setting_row(ui, t, &spec.label, Setting::Choice { shown: &shown }, (!editable).then_some(fixed.as_str()));
    // It opens the picker rather than a menu, and says so.
    let name = if value.is_none() { "Choose model…" } else { "Change model…" };
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(egui::accesskit::Role::Button);
        node.set_label(name);
        node.set_value(shown.as_str());
    });
    if response.on_hover_text(about).clicked() {
        intents.push(Intent::Model);
    }
}

/// What stands above the rows: what is the matter with the card, and what a folder or an export does.
fn above(ui: &mut egui::Ui, settings: &Settings<'_>, intents: &mut Vec<Intent>, t: &Tokens) {
    let node = settings.node;
    let button = |text| controls::button(text).size(controls::Size::Card);
    let say = |ui: &mut egui::Ui, text: String| {
        ui.add(egui::Label::new(Role::Body.text(text, t.text_muted)).wrap());
    };
    // Another version's ports or settings may not fit this one's schema at all.
    if let Some(why) = settings.outdated {
        let mut update = |ui: &mut egui::Ui| {
            if button("Update card").show(ui, t).clicked() {
                intents.push(Intent::Migrate);
            }
        };
        if settings.says_why_below() {
            update(ui);
            say(ui, why.into());
        } else {
            // On one line: a card without settings has room for no more.
            ui.horizontal(|ui| {
                update(ui);
                ui.add(egui::Label::new(Role::Hint.text(why, t.text_muted)).truncate()).on_hover_text(why);
            });
        }
    }
    match settings.descriptor {
        None if settings.outdated.is_some() => {}
        None if let Some(lock) = nodecraft_engine::plugin_runtime::PluginLock::of(node) => say(ui, missing_plugin(&lock)),
        None => {
            // What helps comes first: a card with little room shows no more than that.
            if nodecraft_engine::generation_catalog::GenerationCatalog::is_model_selector(&node.kind, nodecraft_nodes::generation::MODEL)
                && button("Choose supported model…").show(ui, t).clicked()
            {
                intents.push(Intent::Model);
            }
            say(ui, "This node kind or its controls are unavailable. Check its schema and view cache budget.".into());
        }
        Some(_) if settings.holds_folder() => {
            // With no picture to show, the slot says what it holds.
            let shows = nodecraft_engine::split::image_rows(node).1 > 0;
            let name = nodecraft_nodes::folder::folder_name(node);
            let said: String = if shows { folder_summary(node) } else { name.chars().take(48).collect() };
            let again = import_button("Import again…").look(controls::Look::Quiet);
            let width = again.width(ui, t);
            let (row, about) = rows::fact(ui, FOLDER, if said.is_empty() { Err("No name") } else { Ok(&said) }, width, t);
            about.on_hover_text(folder_summary(node));
            let place = Rect::from_min_max(Pos2::new(row.right() - width - t.inset, row.top()), row.max);
            let layout = egui::Layout::left_to_right(egui::Align::Center);
            let pressed = ui.scope_builder(egui::UiBuilder::new().max_rect(place).layout(layout), |ui| again.show(ui, t)).inner;
            if pressed.on_hover_text(IMPORT_ABOUT).clicked() {
                intents.push(Intent::ImportFolder);
            }
        }
        Some(_) if node.kind == nodecraft_nodes::export::ID => export_controls(ui, settings.export_folder, settings.include_recipe, intents, t),
        Some(_) => {}
    }
}

/// How many rows [`export_controls`] takes: the ZIP's and the recipe's, and two for the folder where one
/// can be written.
fn export_rows() -> f32 {
    if crate::app::folder_saving_unavailable().is_none() { 4.0 } else { 2.0 }
}

/// An Export to folder card's folder and Export button (#746), and the same files as one ZIP
/// (#1224): all there is where folders can't be written. The folder is the person's choice in this
/// window; the card's parameters below describe the names and policy.
fn export_controls(ui: &mut egui::Ui, folder: Option<&str>, mut include_recipe: bool, intents: &mut Vec<Intent>, t: &Tokens) {
    let button = |text| controls::button(text).size(controls::Size::Card);
    if crate::app::folder_saving_unavailable().is_none() {
        folder_controls(ui, folder, intents, t);
    }
    let half = half_row(ui, t);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = t.space_xs;
        let zip = button(crate::app::zip_button_label()).at_least(half).show(ui, t);
        if zip.on_hover_text("Save the wired results as one ZIP, named as they would be in a folder").clicked() {
            intents.push(Intent::ExportZip);
        }
        let preview = button(crate::app::PREVIEW_RECIPE).look(controls::Look::Quiet).at_least(half).show(ui, t);
        if preview.on_hover_text("Show what the exported images would hold").clicked() {
            intents.push(Intent::PreviewRecipe);
        }
    });
    let recipe = controls::setting_row(ui, t, crate::app::INCLUDE_RECIPE, Setting::Switch(&mut include_recipe), None);
    if recipe.on_hover_text(crate::app::INCLUDE_RECIPE_HINT).changed() {
        intents.push(Intent::IncludeRecipe(include_recipe));
    }
}

/// Each of two buttons in a row is this wide, so that rows of them line up in two columns.
fn half_row(ui: &egui::Ui, t: &Tokens) -> f32 {
    ((ui.available_width() - t.space_xs) / 2.0).max(0.0)
}

/// The folder a card writes into, and writing it.
fn folder_controls(ui: &mut egui::Ui, folder: Option<&str>, intents: &mut Vec<Intent>, t: &Tokens) {
    let button = |text| controls::button(text).size(controls::Size::Card);
    let why_not = folder.is_none().then_some("Choose a folder first");
    let (_, chosen) = rows::fact(ui, FOLDER, folder.ok_or("No folder chosen yet"), 0.0, t);
    if let Some(folder) = folder {
        chosen.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{FOLDER}: {folder}")));
    }
    let half = half_row(ui, t);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = t.space_xs;
        if button("Export").enabled(why_not).at_least(half).show(ui, t).on_hover_text("Write the wired results into the chosen folder").clicked() {
            intents.push(Intent::Export);
        }
        let choose = if folder.is_some() { "Change folder…" } else { "Choose folder…" };
        let choose =
            button(choose).at_least(half).show(ui, t).on_hover_text("Pick the folder this card writes into; it stays on this computer, never in the project");
        if choose.clicked() {
            intents.push(Intent::ChooseExportFolder);
        }
    });
}

/// What a plugin card whose plugin isn't here says it needs.
fn missing_plugin(lock: &nodecraft_engine::plugin_runtime::PluginLock) -> String {
    if cfg!(target_arch = "wasm32") {
        format!("This card runs {} {}, and plugins can't run in the browser yet. Its settings and connections are kept.", lock.package, lock.version)
    } else {
        format!("This card needs {} {}. Install, grant and enable it to run the card; its settings and connections are kept.", lock.package, lock.version)
    }
}

/// Bulk Mixed numeric values have no meaningful slider position: enter an exact value instead.
#[allow(clippy::too_many_arguments)]
pub(crate) fn control_with_mode(
    ui: &mut egui::Ui,
    control: &ParamControl,
    value: Option<&Value>,
    name: &str,
    editor: &mut EditorState,
    label: egui::Id,
    t: &Tokens,
    numeric_text: bool,
) -> Option<Option<Value>> {
    match control {
        ParamControl::Toggle => {
            let mut checked = matches!(value, Some(Value::Bool(true)));
            let response = ui.tick(checked, |ui| ui.add(egui::Checkbox::without_text(&mut checked))).labelled_by(label);
            // An empty intrinsic checkbox label shadows its labelled-by relation.
            ui.ctx().accesskit_node_builder(response.id, |node| node.clear_label());
            if response.changed() {
                return Some(Some(Value::Bool(checked)));
            }
        }
        ParamControl::Choice { options } => {
            let current = match value {
                Some(Value::Text(s)) => s.as_str(),
                _ => "",
            };
            let mut selected = current.to_owned();
            let width = ui.available_width();
            let response = egui::ComboBox::from_id_salt("choice")
                .width(width)
                .height(t.card_preview_height)
                .wrap_mode(egui::TextWrapMode::Truncate)
                .selected_text(options.iter().find(|o| o.value == current).map_or("Choose…", |o| o.label.as_str()))
                .show_choice(ui, |ui| {
                    ui.set_width((width - ui.spacing().menu_margin.sum().x).max(t.control_height));
                    // ComboBox owns the popup's only vertical scroll area.
                    for option in options {
                        let row = controls::MenuRow { name: &option.label, chosen: Some(option.value == current), ..Default::default() };
                        if row.show(ui, t).clicked() {
                            selected = option.value.clone();
                            ui.close();
                        }
                    }
                })
                .response
                .labelled_by(label);
            if editor.draft_limit.is_some() {
                editor.choices.insert(response.id);
            }
            if selected != current {
                return Some(Some(Value::Text(selected)));
            }
        }
        ParamControl::Slider { min: Some(min), max: Some(max), step } if !numeric_text => {
            let original = match value {
                Some(Value::Number(n)) => n.get(),
                _ => min.get(),
            };
            if editor.sliders.get(name).is_some_and(|draft| draft.original != original) {
                editor.sliders.remove(name);
            }
            let dragging = editor.sliders.contains_key(name);
            let mut number = editor.sliders.get(name).map_or(original, |draft| draft.value);
            // Separate the track from exact entry: both use the complete usable width, rather
            // than egui's intrinsic slider width plus a variably-sized trailing DragValue.
            ui.spacing_mut().slider_width = ui.available_width();
            let r = ui.add(egui::Slider::new(&mut number, min.get()..=max.get()).step_by(step.get()).show_value(false)).labelled_by(label);
            let mut committed = None;
            if r.dragged() {
                editor.sliders.insert(name.to_owned(), SliderDraft { original, value: number });
            } else if r.changed() || r.drag_stopped() {
                editor.sliders.remove(name);
                // Only a finished drag or focused keyboard change sets a value: snapping a
                // stored value to the step by a rounding error must not edit the document.
                let by_user =
                    !ui.input(|i| i.key_pressed(egui::Key::Escape)) && (r.drag_stopped() && dragging || r.changed() && (r.has_focus() || r.lost_focus()));
                let moved = (number - original).abs() > (max.get() - min.get()).abs() * 1e-9;
                if by_user
                    && moved
                    && let Ok(n) = Number::new(number)
                {
                    committed = Some(Some(Value::Number(n)));
                }
            }
            // Show the live pointer value without replacing a dirty exact-entry draft. Always
            // draw this row, including the release frame, so controls below it never jump.
            let preview = r.dragged().then(|| Number::new(number).ok().map(Value::Number)).flatten();
            let entry_value = if editor.text.contains_key(name) { value } else { preview.as_ref().or(value) };
            let typed = control_with_mode(ui, control, entry_value, name, editor, label, t, true);
            if let Some(value) = committed.or(typed) {
                return Some(value);
            }
        }
        ParamControl::Asset { modality } => {
            let summary = match value {
                Some(Value::Media(asset)) => match asset.meta.page_count {
                    Some(1) if *modality == nodecraft_types::Modality::Document => "PDF, 1 page".to_owned(),
                    Some(pages) if *modality == nodecraft_types::Modality::Document => format!("PDF, {pages} pages"),
                    _ => format!("{} asset", asset.mime.essence()),
                },
                _ => format!(
                    "No {} selected",
                    match modality {
                        nodecraft_types::Modality::Text => "text",
                        nodecraft_types::Modality::Image => "image",
                        nodecraft_types::Modality::Video => "video",
                        nodecraft_types::Modality::Audio => "audio",
                        nodecraft_types::Modality::Mesh => "3D asset",
                        nodecraft_types::Modality::Document => "document",
                        nodecraft_types::Modality::Style => "style",
                    }
                ),
            };
            ui.add_sized([ui.available_width(), t.body_size + t.control_gap], egui::Label::new(summary).truncate());
            if value.is_some() && controls::button("Remove").size(controls::Size::Card).show(ui, t).clicked() {
                return Some(None);
            }
        }
        _ => return entry(ui, control, value, name, editor, Place::Below(label), t),
    }
    None
}

/// Where a value is shown and typed.
#[derive(Clone, Copy)]
pub(super) enum Place<'a> {
    /// Under a label of its own, in a panel or a form.
    Below(egui::Id),
    /// In the card's row for it. An empty value is said as `empty`.
    Row { label: &'a str, empty: &'a str, why_not: Option<&'a str> },
    /// In a block on the card that already has its ground, `height` tall. `hint` stands in an empty one.
    Block { label: &'a str, height: f32, hint: &'a str, off: bool },
}

impl Place<'_> {
    /// The value while it isn't being typed.
    pub(super) fn show(self, ui: &mut egui::Ui, preview: String, multiline: bool, t: &Tokens) -> egui::Response {
        let response = match self {
            Self::Below(label) => {
                let (rows, height) = if multiline { (t.text_rows, t.body_size * t.text_rows as f32) } else { (1, t.control_row_height / 2.0) };
                let (area, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
                let mut job = egui::text::LayoutJob::simple(preview, FontId::proportional(t.body_size), t.text, area.width());
                job.wrap.max_rows = rows;
                job.wrap.overflow_character = Some('…');
                let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
                let at = if multiline { area.min } else { area.center() - galley.size() / 2.0 };
                ui.painter().with_clip_rect(area.intersect(ui.clip_rect())).galley(at, galley, t.text);
                crate::focus::ring_if_focused(ui, ui.painter(), &response, area, f32::from(t.control_radius), 1.0, t);
                let response = response.labelled_by(label);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, ui.is_enabled(), ""));
                ui.ctx().accesskit_node_builder(response.id, |node| node.clear_label());
                return response;
            }
            Self::Row { label, empty, why_not } => {
                let line = preview.lines().next().filter(|line| !line.is_empty());
                controls::setting_row(ui, t, label, line.map_or(Setting::Unset(empty), Setting::Text), why_not)
            }
            Self::Block { height, hint, off, .. } => {
                let (area, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
                let shown = if preview.is_empty() { hint.to_owned() } else { preview.clone() };
                let ink = if preview.is_empty() || off { t.text_muted } else { t.text };
                let mut job = egui::text::LayoutJob::single_section(shown, Role::Body.format(ink));
                job.wrap.max_width = area.width();
                job.wrap.max_rows = ((area.height() / Role::Body.line_height()).floor() as usize).max(1);
                job.wrap.overflow_character = Some('…');
                let galley = ui.painter().layout_job(job);
                ui.painter().with_clip_rect(area.intersect(ui.clip_rect())).galley(area.min, galley, ink);
                response.on_hover_cursor(egui::CursorIcon::Text)
            }
        };
        if let Self::Row { label, .. } | Self::Block { label, .. } = self {
            // To a screen reader it is the field it becomes.
            response.widget_info(|| {
                let mut info = egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, ui.is_enabled(), label);
                info.current_text_value = Some(preview.clone());
                info
            });
        }
        response
    }

    /// The field it is typed in, `id`. `words`: it takes words rather than a number.
    #[allow(clippy::too_many_arguments)]
    fn edit(
        self,
        ui: &mut egui::Ui,
        id: egui::Id,
        text: &mut String,
        limit: usize,
        (multiline, chips): (bool, bool),
        words: bool,
        t: &Tokens,
    ) -> egui::Response {
        let on_card = matches!(self, Self::Block { .. });
        let height = if let Self::Block { height, .. } = self { height } else { t.body_size * t.text_rows as f32 };
        let mut layouter =
            |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| chips::layout(ui, text.as_str(), wrap, on_card.then(|| Role::Body.format(t.text)), t);
        let edit = if multiline {
            egui::TextEdit::multiline(text).desired_rows(if on_card { 1 } else { crate::stock::lines_in(ui, height) })
        } else {
            egui::TextEdit::singleline(text)
        };
        let edit = if chips || on_card { edit.layouter(&mut layouter) } else { edit };
        // TextEdit's desired_rows is a minimum, not a limit. Keep long drafts inside
        // their own bounded viewport, without changing the field's persistent identity
        // (prompt mentions and exact cursor restoration use that identity).
        let edit = edit.id(id).desired_width(f32::INFINITY).char_limit(limit);
        if multiline {
            let out = egui::ScrollArea::vertical().id_salt("text_scroll").max_height(height).auto_shrink([false, false]).show(ui, |ui| {
                if on_card { ui.add(edit.frame(egui::Frame::NONE).margin(egui::Margin::ZERO).min_size(Vec2::new(0.0, height))) } else { ui.add_field(edit) }
            });
            crate::scroll_chain::take(ui, out.inner.contains_pointer(), &out, [false, true]);
            return self.named(ui, out.inner);
        }
        let response = match self {
            Self::Row { label, .. } => crate::controls::typed_row(ui, t, label, words, edit),
            Self::Below(_) | Self::Block { .. } => ui.field(|ui| ui.add_sized(Vec2::new(ui.available_width(), t.control_row_height / 2.0), edit)),
        };
        self.named(ui, response)
    }

    /// `response` with its name for a screen reader.
    fn named(self, ui: &egui::Ui, response: egui::Response) -> egui::Response {
        match self {
            Self::Below(label) => response.labelled_by(label),
            Self::Row { label, .. } | Self::Block { label, .. } => {
                ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(label));
                response
            }
        }
    }
}

/// A value that is typed: shown as it is until it takes the keyboard, then as a field. What was typed
/// is a draft until it is one the parameter takes.
pub(super) fn entry(
    ui: &mut egui::Ui,
    control: &ParamControl,
    value: Option<&Value>,
    name: &str,
    editor: &mut EditorState,
    place: Place<'_>,
    t: &Tokens,
) -> Option<Option<Value>> {
    let original: Cow<'_, str> = match value {
        Some(Value::Text(s)) => Cow::Borrowed(s),
        Some(Value::Integer(n)) => Cow::Owned(n.0.to_string()),
        Some(Value::Unsigned(n)) => Cow::Owned(n.0.to_string()),
        Some(Value::Number(n)) => Cow::Owned(n.get().to_string()),
        _ => Cow::Borrowed(""),
    };
    if !editor.text.contains_key(name) {
        // A prompt's `@` mentions read as `@Title` until it is edited (#505).
        let mut preview: String = if name == nodecraft_nodes::generation::PROMPT {
            nodecraft_nodes::mention::display_start(&original, t.preview_chars.saturating_add(1))
        } else {
            original.chars().take(t.preview_chars.saturating_add(1)).collect()
        };
        if preview.chars().count() > t.preview_chars {
            preview = preview.chars().take(t.preview_chars).collect();
            preview.push('…');
        }
        let response = place.show(ui, preview, matches!(control, ParamControl::Text { multiline: true, .. }), t);
        if response.clicked() || response.has_focus() {
            editor.text.insert(name.to_owned(), Draft { original: original.to_string(), text: original.to_string(), focus: true, was_focused: false });
            ui.ctx().request_repaint();
        }
        return None;
    }
    let remaining_draft_chars = editor.draft_limit.map(|limit| {
        let others = editor.text.iter().filter(|(field, _)| field.as_str() != name).map(|(_, draft)| draft.text.len()).fold(0usize, usize::saturating_add);
        limit.saturating_sub(others) / 4
    });
    let draft = editor.text.get_mut(name)?;
    if draft.original != original && draft.text == draft.original {
        *draft = Draft { original: original.to_string(), text: original.to_string(), focus: false, was_focused: false };
        if editor.error.as_ref().is_some_and(|(field, _)| *field == EditTarget::Parameter(name.to_owned())) {
            editor.error = None;
        }
    }
    let multiline = matches!(control, ParamControl::Text { multiline: true, .. });
    let max = match control {
        ParamControl::Text { max_bytes, .. } => *max_bytes,
        ParamControl::Integer { .. } | ParamControl::Unsigned { .. } | ParamControl::Seed { .. } => 20,
        ParamControl::Slider { .. } => 32,
        ParamControl::Color => 9,
        _ => 512,
    };
    let char_limit = remaining_draft_chars.map_or(max, |limit| max.min(limit));
    // A prompt's `@` mentions are chips while it is edited (#579).
    let chips = multiline && name == nodecraft_nodes::generation::PROMPT;
    let old = (chips && draft.text.contains("@[")).then(|| draft.text.clone());
    let before = old
        .as_ref()
        .and_then(|_| egui::TextEdit::load_state(ui.ctx(), ui.make_persistent_id(egui::IdSalt::new("value"))).and_then(|state| state.cursor.char_range()));
    let id = ui.make_persistent_id(egui::IdSalt::new("value"));
    let r = place.edit(ui, id, &mut draft.text, char_limit, (multiline, chips), matches!(control, ParamControl::Text { .. }), t);
    if let Some(old) = old {
        chips::settle(ui, r.id, &old, &mut draft.text, before);
    }
    if editor.draft_limit.is_some() {
        editor.text_ids.insert(name.to_owned(), r.id);
    }
    if draft.focus {
        r.request_focus();
        if !matches!(place, Place::Below(_)) && !matches!(control, ParamControl::Text { .. }) {
            // Typing replaces a number.
            crate::controls::select_all(ui, r.id, &draft.text);
        }
        if editor.draft_limit.is_some() {
            editor.focus_request = Some(r.id);
        }
        draft.focus = false;
    }
    let owned_focus = r.has_focus() || r.lost_focus() || draft.was_focused;
    let cancel = owned_focus && ui.input(|i| i.key_pressed(egui::Key::Escape));
    let submit = owned_focus && ui.input(|i| i.key_pressed(egui::Key::Enter) && (!multiline || i.modifiers.command));
    draft.was_focused = r.has_focus();
    if cancel {
        draft.text = draft.original.clone();
        r.surrender_focus();
        if editor.error.as_ref().is_some_and(|(field, _)| *field == EditTarget::Parameter(name.to_owned())) {
            editor.error = None;
        }
        editor.text.remove(name);
        editor.hidden_dirty = false;
    } else if (r.lost_focus() || submit) && draft.text != draft.original {
        let parsed = match control {
            ParamControl::Integer { .. } => draft.text.parse::<i64>().ok().map(|n| Value::Integer(Integer(n))),
            ParamControl::Unsigned { .. } | ParamControl::Seed { .. } => draft.text.parse::<u64>().ok().map(|n| Value::Unsigned(Unsigned(n))),
            ParamControl::Slider { .. } => draft.text.parse::<f64>().ok().and_then(|n| Number::new(n).ok()).map(Value::Number),
            _ => Some(Value::Text(draft.text.clone())),
        };
        if let Some(value) = parsed.filter(|v| control.validate_value(v).is_ok()) {
            r.surrender_focus();
            return Some(Some(value));
        }
        let message = if draft.text.len() > max {
            format!("This value exceeds the {max}-byte limit.")
        } else {
            "Enter a value within this parameter's allowed range and step.".into()
        };
        editor.failed(EditTarget::Parameter(name.to_owned()), message);
    } else if r.lost_focus() {
        editor.text.remove(name);
    }
    None
}
