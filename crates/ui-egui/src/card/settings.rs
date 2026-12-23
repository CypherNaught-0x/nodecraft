//! A card's settings: one control for each parameter its kind declares, and the rows of the kinds that
//! have some of their own.
use super::*;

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

pub(super) struct Settings<'a> {
    pub node: &'a Node,
    pub descriptor: Option<&'a NodeDescriptor>,
    pub roles: Option<&'a Roles>,
    pub visible: Option<&'a BTreeSet<String>>,
    pub enabled: Option<&'a BTreeSet<String>>,
    pub listed: Option<&'a BTreeMap<String, Listed>>,
    pub lists: Option<&'a nodecraft_types::OptionLists>,
    /// The card has a composer, which owns some of the parameters.
    pub composer: bool,
    pub outdated: bool,
    pub export_folder: Option<&'a str>,
    pub include_recipe: bool,
}

/// Draws them in `inner`, at most `height` tall; the rest scrolls.
pub(super) fn show(ui: &mut egui::Ui, inner: Rect, height: f32, settings: Settings<'_>, editor: &mut EditorState, intents: &mut Vec<Intent>, t: &Tokens) {
    let Settings { node, descriptor, roles, visible, enabled, listed: listed_params, lists, composer, outdated, export_folder, include_recipe } = settings;
    // Owned either way: with the overlay hidden these parameters are simply not shown, which
    // is the point of a clean board (#321).
    let own = |name: &str| generate::owns_parameter(composer, roles, name);
    let mut body = ui.new_child(egui::UiBuilder::new().id_salt("body").max_rect(inner));
    body.set_clip_rect(inner.intersect(ui.clip_rect()));
    // Under the controls, so the card layer's hit test says when the pointer is over the body.
    let viewport_height = inner.height().min(height);
    let wheel = body.interact(Rect::from_min_size(inner.min, Vec2::new(inner.width(), viewport_height)), body.id().with("wheel"), Sense::hover());
    let parameters = egui::ScrollArea::vertical().id_salt("parameters").max_height(viewport_height).auto_shrink([false, false]).show(&mut body, |ui| {
        ui.set_width(inner.width());
        // Another version's ports or settings may not fit this one's schema at all.
        if outdated {
            ui.label(egui::RichText::new("This card was made with another version of its plugin.").color(t.text_muted));
            if ui.button("Update card").clicked() {
                intents.push(Intent::Migrate);
            }
        }
        match descriptor {
            None if outdated => {}
            None if let Some(lock) = nodecraft_engine::plugin_runtime::PluginLock::of(node) => {
                ui.label(missing_plugin(&lock));
            }
            None => {
                ui.label("This node kind or its controls are unavailable. Check its schema and view cache budget.");
                if nodecraft_engine::generation_catalog::GenerationCatalog::is_model_selector(&node.kind, nodecraft_nodes::generation::MODEL)
                    && ui.button("Choose supported model…").clicked()
                {
                    intents.push(Intent::Model);
                }
            }
            Some(d) => {
                if node.kind == nodecraft_nodes::folder::ID {
                    ui.label(folder_summary(node));
                    let label = if nodecraft_nodes::folder::stored(node).is_ok_and(|files| files.is_empty()) { "Import folder…" } else { "Import again…" };
                    if ui.button(label).on_hover_text("Choose a folder; its files replace the ones this card holds").clicked() {
                        intents.push(Intent::ImportFolder);
                    }
                }
                if node.kind == nodecraft_nodes::export::ID {
                    export_controls(ui, export_folder, include_recipe, intents, t);
                }
                for spec in &d.params.params {
                    if !visible.is_some_and(|visible| visible.contains(&spec.name)) || own(&spec.name) {
                        continue;
                    }
                    // A workflow card's model is fixed: it runs the workflow it holds.
                    if node.kind == nodecraft_nodes::comfy_workflow::ID && spec.name == nodecraft_nodes::comfy_workflow::MODEL {
                        continue;
                    }
                    ui.push_id(&spec.name, |ui| {
                        let label = ui.add_sized(
                            [ui.available_width(), t.body_size + t.control_gap],
                            egui::Label::new(egui::RichText::new(&spec.label).color(t.text_muted)).truncate().halign(egui::Align::LEFT),
                        );
                        let label = if let Some(description) = &spec.description { label.on_hover_text(description) } else { label };
                        let value = node.params.get(&spec.name).or(spec.default.as_ref());
                        let editable = enabled.is_none_or(|names| names.contains(&spec.name));
                        if nodecraft_engine::generation_catalog::GenerationCatalog::is_model_selector(&node.kind, &spec.name) {
                            // A card whose saved model is known gets that model's schema, whose
                            // model parameter names it as the default; the plain one doesn't.
                            let current = match value {
                                None => NO_MODEL.to_owned(),
                                Some(Value::Text(id)) if spec.default.is_some() => id.clone(),
                                Some(Value::Text(id)) => format!("Unavailable: {id}"),
                                Some(_) => "Unavailable saved model".to_owned(),
                            };
                            let preview: String = current.chars().take(t.preview_chars).collect();
                            ui.add_sized([ui.available_width(), t.body_size + t.control_gap], egui::Label::new(&preview).truncate());
                            if ui
                                .add_enabled(editable, egui::Button::new(if value.is_none() { "Choose model…" } else { "Change model…" }))
                                .labelled_by(label.id)
                                .on_hover_text(&preview)
                                .on_disabled_hover_text(format!("{preview}\n\nThe model can't be changed here right now"))
                                .clicked()
                            {
                                intents.push(Intent::Model);
                            }
                        } else {
                            let list = listed_params.and_then(|listed| listed.get(&spec.name));
                            // A stored value of another type (a hand-edited project) keeps the
                            // ordinary control, which shows it as it is.
                            let text = value.is_none_or(|value| matches!(value, Value::Text(_)));
                            let choices = list.filter(|_| text).and_then(|list| list.choices(lists));
                            // A stored copy of the default (a new card stores its defaults) is not an override.
                            let overridden = node.params.get(&spec.name).is_some_and(|stored| spec.default.as_ref() != Some(stored));
                            let changed = match choices {
                                Some(choices) => ui.add_enabled_ui(editable, |ui| listed::picker(ui, choices, value, overridden, label.id, t)).inner,
                                None if editable => control(ui, &spec.control, value, &spec.name, editor, label.id, t),
                                None => ui.add_enabled_ui(false, |ui| control(ui, &spec.control, value, &spec.name, editor, label.id, t)).inner,
                            };
                            if let Some(hint) = list.filter(|_| text && choices.is_none()).and_then(Listed::hint) {
                                ui.label(egui::RichText::new(hint).color(t.text_muted).small());
                            }
                            if editable && let Some(value) = changed {
                                intents.push(Intent::Parameter { name: spec.name.clone(), value });
                            }
                        }
                    });
                }
            }
        }

        if let Some((_, error)) = &editor.error {
            crate::feedback::inline_error(ui, t, error);
        }
    });
    // Inner regions (a long text field) have taken their share already; this body takes what
    // it can of the rest and the canvas pans by whatever remains (#413).
    crate::scroll_chain::take(&body, wheel.contains_pointer(), &parameters, [false, true]);
}

/// An Export to folder card's folder and Export button (#746). The folder is the person's choice
/// in this window; the card's parameters below describe the names and policy.
fn export_controls(ui: &mut egui::Ui, folder: Option<&str>, mut include_recipe: bool, intents: &mut Vec<Intent>, t: &Tokens) {
    if let Some(why) = crate::app::folder_saving_unavailable() {
        ui.label(egui::RichText::new(why).color(t.text_muted));
        return;
    }
    match folder {
        Some(folder) => ui.label(format!("Folder: {folder}")),
        None => ui.label(egui::RichText::new("No folder chosen yet").color(t.text_muted)),
    };
    ui.horizontal(|ui| {
        let choose = if folder.is_some() { "Change folder…" } else { "Choose folder…" };
        if ui.button(choose).on_hover_text("Pick the folder this card writes into; it stays on this computer, never in the project").clicked() {
            intents.push(Intent::ChooseExportFolder);
        }
        if ui
            .add_enabled(folder.is_some(), egui::Button::new("Export"))
            .on_hover_text("Write the wired results into the chosen folder")
            .on_disabled_hover_text("Choose a folder first")
            .clicked()
        {
            intents.push(Intent::Export);
        }
    });
    ui.horizontal(|ui| {
        if ui.check(&mut include_recipe, crate::app::INCLUDE_RECIPE).on_hover_text(crate::app::INCLUDE_RECIPE_HINT).changed() {
            intents.push(Intent::IncludeRecipe(include_recipe));
        }
        if ui
            .add_enabled(folder.is_some(), egui::Button::new(crate::app::PREVIEW_RECIPE))
            .on_hover_text("Show what the exported images would hold")
            .on_disabled_hover_text("Choose a folder first")
            .clicked()
        {
            intents.push(Intent::PreviewRecipe);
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

pub(super) fn control(
    ui: &mut egui::Ui,
    control: &ParamControl,
    value: Option<&Value>,
    name: &str,
    editor: &mut EditorState,
    label: egui::Id,
    t: &Tokens,
) -> Option<Option<Value>> {
    control_with_mode(ui, control, value, name, editor, label, t, false)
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
                    let row = ui.spacing().interact_size.y;
                    ui.set_width((width - ui.spacing().menu_margin.sum().x).max(row));
                    // ComboBox owns the popup's only vertical scroll area.
                    for option in options {
                        if ui.add_sized([ui.available_width(), row], egui::Button::selectable(option.value == current, &option.label).truncate()).clicked() {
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
                let by_user = (r.drag_stopped() && dragging) || (r.changed() && (r.has_focus() || r.lost_focus()));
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
            if value.is_some() && ui.low_button("Remove").clicked() {
                return Some(None);
            }
        }
        _ => {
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
                let response = if matches!(control, ParamControl::Text { multiline: true, .. }) {
                    // A wrapping Button treats add_sized as a minimum and can grow beyond the
                    // card. Keep native button focus/input but paint the wrapped preview ourselves.
                    let response = ui.add_sized([ui.available_width(), t.body_size * t.text_rows as f32], egui::Button::new("").frame(false));
                    let area = response.rect;
                    let mut job = egui::text::LayoutJob::simple(preview, FontId::proportional(t.body_size), t.text, area.width());
                    job.wrap.max_rows = t.text_rows;
                    job.wrap.overflow_character = Some('…');
                    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
                    ui.painter().with_clip_rect(area.intersect(ui.clip_rect())).galley(area.min, galley, t.text);
                    response
                } else {
                    ui.add_sized(Vec2::new(ui.available_width(), t.control_row_height / 2.0), egui::Button::new(preview).frame(false).truncate())
                }
                .labelled_by(label);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, ui.is_enabled(), ""));
                ui.ctx().accesskit_node_builder(response.id, |node| node.clear_label());
                if response.clicked() || response.has_focus() {
                    editor.text.insert(name.to_owned(), Draft { original: original.to_string(), text: original.to_string(), focus: true, was_focused: false });
                    ui.ctx().request_repaint();
                }
                return None;
            }
            let remaining_draft_chars = editor.draft_limit.map(|limit| {
                let others =
                    editor.text.iter().filter(|(field, _)| field.as_str() != name).map(|(_, draft)| draft.text.len()).fold(0usize, usize::saturating_add);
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
            let before = old.as_ref().and_then(|_| {
                egui::TextEdit::load_state(ui.ctx(), ui.make_persistent_id(egui::IdSalt::new("value"))).and_then(|state| state.cursor.char_range())
            });
            let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| chips::layout(ui, text.as_str(), wrap, t);
            let widget = if multiline {
                egui::TextEdit::multiline(&mut draft.text).desired_rows(crate::stock::lines_in(ui, t.body_size * t.text_rows as f32))
            } else {
                egui::TextEdit::singleline(&mut draft.text)
            };
            let widget = if chips { widget.layouter(&mut layouter) } else { widget };
            // TextEdit's desired_rows is a minimum, not a limit. Keep long drafts inside
            // their own bounded viewport, without changing the field's persistent identity
            // (prompt mentions and exact cursor restoration use that identity).
            let id = ui.make_persistent_id(egui::IdSalt::new("value"));
            let widget = widget.id(id).desired_width(f32::INFINITY).char_limit(char_limit);
            let r = if multiline {
                let out = egui::ScrollArea::vertical()
                    .id_salt("text_scroll")
                    .max_height(t.body_size * t.text_rows as f32)
                    .auto_shrink([false, false])
                    .show(ui, |ui| ui.add_field(widget));
                crate::scroll_chain::take(ui, out.inner.contains_pointer(), &out, [false, true]);
                out.inner
            } else {
                ui.field(|ui| ui.add_sized(Vec2::new(ui.available_width(), t.control_row_height / 2.0), widget))
            }
            .labelled_by(label);
            if let Some(old) = old {
                chips::settle(ui, r.id, &old, &mut draft.text, before);
            }
            if editor.draft_limit.is_some() {
                editor.text_ids.insert(name.to_owned(), r.id);
            }
            if draft.focus {
                r.request_focus();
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
        }
    }
    None
}
