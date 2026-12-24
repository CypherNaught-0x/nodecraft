//! One setting of a card in one row, whatever it holds: its name at the left, its value at the right.
//! Several lines of text get a block of their own under their name.
use super::settings::{Place, entry};
use super::*;
use crate::controls::{self, Setting};
use crate::type_roles::Role;
use nodecraft_types::{Modality, ParamSpec};

/// Between two rows.
pub(super) const GAP: f32 = 4.0;
/// A block of text among rows shows at least this many lines.
const LINES: f32 = 3.0;
/// Said on hover by a row that another setting decides about.
const DECIDED: &str = "Another setting switches this one off";

/// A parameter and what it holds.
pub(super) struct Row<'a> {
    pub spec: &'a ParamSpec,
    pub value: Option<&'a Value>,
    pub editable: bool,
    /// What the host fetched for it to choose from, and whether its value differs from the default.
    pub choices: Option<(nodecraft_types::OptionList<'a>, bool)>,
    /// What an empty value stands for.
    pub empty: &'a str,
}

/// Whether `control` takes several lines, which don't fit in a row.
pub(super) fn is_block(control: &ParamControl) -> bool {
    matches!(control, ParamControl::Text { multiline: true, .. })
}

/// How tall `spec` is with the gap under it.
pub(super) fn height(spec: &ParamSpec, t: &Tokens) -> f32 {
    let row = if is_block(&spec.control) { Role::Label.line_height() + GAP + block_least(t) + t.space_xs } else { t.card_row_height };
    row + GAP
}

/// The least height of a block of text, its own margins included.
pub(super) fn block_least(t: &Tokens) -> f32 {
    LINES * Role::Body.line_height() + t.space_s * 2.0
}

/// Shows the row, or the block, `block` tall. Returns the value when it was changed: `None` in it takes
/// the parameter back to nothing.
pub(super) fn show(ui: &mut egui::Ui, row: Row<'_>, block: f32, editor: &mut EditorState, t: &Tokens) -> Option<Option<Value>> {
    let Row { spec, value, editable, choices, empty } = row;
    let why_not = (!editable).then_some(DECIDED);
    let label = spec.label.as_str();
    let about = |response: egui::Response| match &spec.description {
        Some(description) if editable => response.on_hover_text(description),
        _ => response,
    };
    if let Some((choices, overridden)) = choices {
        return listed::row(ui, choices, value, overridden, label, spec.description.as_deref(), why_not, t);
    }
    match &spec.control {
        ParamControl::Toggle => {
            let mut on = matches!(value, Some(Value::Bool(true)));
            let response = about(controls::setting_row(ui, t, label, Setting::Switch(&mut on), why_not));
            response.changed().then_some(Some(Value::Bool(on)))
        }
        ParamControl::Choice { options } => {
            let current = match value {
                Some(Value::Text(text)) => text.as_str(),
                _ => "",
            };
            let shown = options.iter().find(|option| option.value == current).map_or("Choose…", |option| option.label.as_str());
            let response = about(controls::setting_row(ui, t, label, Setting::Choice { shown }, why_not));
            if editor.draft_limit.is_some() {
                editor.choices.insert(response.id);
            }
            pick(&response, options, current, t)
        }
        ParamControl::Slider { min: Some(min), max: Some(max), step } if !editor.text.contains_key(&spec.name) => {
            slider(ui, spec, value, [min.get(), max.get()], step.get(), why_not, editor, t)
        }
        ParamControl::Asset { modality } => asset(ui, label, *modality, value, editable, t),
        control => {
            let place = if is_block(control) { Place::Block { label, height: block, hint: "", off: !editable } } else { Place::Row { label, empty, why_not } };
            if !is_block(control) {
                let row = Rect::from_min_size(ui.next_widget_position(), Vec2::new(ui.available_width(), t.card_row_height));
                let changed = entry(ui, control, value, &spec.name, editor, place, t);
                if let (ParamControl::Color, Some(Value::Text(color)), false) = (control, value, editor.text.contains_key(&spec.name)) {
                    swatch(ui, row, color, t);
                }
                return changed;
            }
            // Its name starts where those in the rows do.
            let inset = egui::Frame::NONE.inner_margin(egui::Margin { left: (t.space_s + t.inset) as i8, ..Default::default() });
            let name = inset.show(ui, |ui| ui.label(Role::Label.text(label, t.text_muted))).inner;
            if let Some(description) = &spec.description {
                name.on_hover_text(description);
            }
            // What `height` counts under the block, and no gap besides.
            ui.spacing_mut().item_spacing.y = 0.0;
            let changed = framed(ui, block, t, |ui, height| {
                let place = Place::Block { label, height, hint: "", off: !editable };
                entry(ui, control, value, &spec.name, editor, place, t)
            });
            // It is set off from the rows after it as its name is from those before.
            ui.add_space(t.space_xs);
            changed
        }
    }
}

/// The row a form has for `spec`, as a card shows it. Returns what [`show`] does.
pub(crate) fn setting(ui: &mut egui::Ui, spec: &ParamSpec, value: Option<&Value>, editor: &mut EditorState, t: &Tokens) -> Option<Option<Value>> {
    show(ui, Row { spec, value, editable: true, choices: None, empty: "Not set" }, block_least(t), editor, t)
}

/// The row that sets `spec` for several cards at once, as each of them shows it: `value` is what they all
/// have. While they differ a choice says `Mixed`, and what is typed starts empty.
pub(crate) fn shared(ui: &mut egui::Ui, spec: &ParamSpec, value: Option<&Value>, mixed: bool, editor: &mut EditorState, t: &Tokens) -> Option<Option<Value>> {
    if let (ParamControl::Choice { options }, true) = (&spec.control, mixed) {
        let response = controls::setting_row(ui, t, &spec.label, Setting::Choice { shown: "Mixed" }, None);
        editor.choices.insert(response.id);
        let response = if let Some(description) = &spec.description { response.on_hover_text(description) } else { response };
        return pick(&response, options, "", t);
    }
    show(ui, Row { spec, value, editable: true, choices: None, empty: "Not set" }, block_least(t), editor, t)
}

/// A form's field for several lines of text, `label` to a screen reader and `name` to the editor. The
/// caller says above it what it is.
pub(crate) fn words(ui: &mut egui::Ui, label: &str, value: &Value, name: &str, editor: &mut EditorState, t: &Tokens) -> Option<Value> {
    const TEXT: ParamControl = ParamControl::Text { multiline: true, max_bytes: 1024 * 1024 };
    let height = block_least(t);
    let rect = Rect::from_min_size(ui.next_widget_position(), Vec2::new(ui.available_width(), height));
    let changed = framed(ui, height, t, |ui, height| entry(ui, &TEXT, Some(value), name, editor, Place::Block { label, height, hint: "", off: false }, t));
    let stroke = if editor.text.contains_key(name) { ui.visuals().selection.stroke } else { Stroke::new(t.stroke_hairline, t.control_stroke) };
    ui.painter().rect_stroke(rect, t.control_radius, stroke, StrokeKind::Inside);
    changed.flatten()
}

/// The colour a row holds, before its value.
fn swatch(ui: &egui::Ui, row: Rect, color: &str, t: &Tokens) {
    let Ok(fill) = egui::Color32::from_hex(color) else { return };
    let words = controls::width_of(ui, color, Role::Name.weight(500.0));
    let right = row.right() - (t.space_s + t.inset) - words - t.space_s;
    let place = Rect::from_center_size(Pos2::new(right - t.icon_small_size / 2.0, row.center().y), Vec2::splat(t.icon_small_size));
    ui.painter().rect(place, t.space_xs, fill, Stroke::new(t.stroke_hairline, t.control_stroke), StrokeKind::Inside);
}

/// Runs `add` in a field's ground `height` tall and as wide as there is room, with how tall its
/// content may be.
pub(super) fn framed<R>(ui: &mut egui::Ui, height: f32, t: &Tokens, add: impl FnOnce(&mut egui::Ui, f32) -> R) -> R {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    ground(ui.painter(), rect, t);
    let inner = rect.shrink(t.space_s);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
    add(&mut child, inner.height())
}

/// The ground of a field, of the prompt and of what a card shows.
pub(super) fn ground(painter: &egui::Painter, rect: Rect, t: &Tokens) {
    painter.rect_filled(rect, t.control_radius, t.prompt_fill);
    if t.prompt_fill == egui::Color32::TRANSPARENT {
        // On a bypassed card nothing has a ground.
        painter.rect_stroke(rect, t.control_radius, Stroke::new(t.stroke_hairline, t.hairline), StrokeKind::Inside);
    }
}

/// The menu of a row that offers `options`. Returns the one chosen, unless it is the one in use.
pub(super) fn pick(response: &egui::Response, options: &[nodecraft_types::Choice], current: &str, t: &Tokens) -> Option<Option<Value>> {
    let mut chosen = None;
    let width = response.rect.width().max(t.card_width / 2.0);
    let popup = crate::stock::menu_popup(egui::Popup::menu(response)).id(response.id.with("popup")).width(width);
    popup.show(|ui| {
        egui::ScrollArea::vertical().max_height(t.card_preview_height).show(ui, |ui| {
            ui.set_width((width - ui.spacing().menu_margin.sum().x).max(t.control_height));
            for option in options {
                let row = controls::MenuRow { name: &option.label, chosen: Some(option.value == current), ..Default::default() };
                if row.show(ui, t).clicked() {
                    chosen = (option.value != current).then(|| Some(Value::Text(option.value.clone())));
                    ui.close();
                }
            }
        });
    });
    chosen
}

#[allow(clippy::too_many_arguments)]
fn slider(
    ui: &mut egui::Ui,
    spec: &ParamSpec,
    value: Option<&Value>,
    [min, max]: [f64; 2],
    step: f64,
    why_not: Option<&str>,
    editor: &mut EditorState,
    t: &Tokens,
) -> Option<Option<Value>> {
    let name = spec.name.as_str();
    let original = match value {
        Some(Value::Number(n)) => n.get(),
        _ => min,
    };
    if editor.sliders.get(name).is_some_and(|draft| draft.original != original) {
        editor.sliders.remove(name);
    }
    let dragging = editor.sliders.contains_key(name);
    let mut number = editor.sliders.get(name).map_or(original, |draft| draft.value);
    let (r, typing) = controls::slider_row(ui, t, &spec.label, &mut number, min..=max, step, why_not);
    let r = match &spec.description {
        Some(description) if why_not.is_none() && !dragging => r.on_hover_text(description),
        _ => r,
    };
    if r.clicked() {
        // So that the arrow keys go on from where the pointer was.
        r.request_focus();
    }
    if typing {
        let text = original.to_string();
        editor.sliders.remove(name);
        editor.text.insert(name.to_owned(), Draft { original: text.clone(), text, focus: true, was_focused: false });
        ui.ctx().request_repaint();
        return None;
    }
    if r.dragged() {
        editor.sliders.insert(name.to_owned(), SliderDraft { original, value: number });
        return None;
    }
    if !(r.changed() || r.drag_stopped()) {
        return None;
    }
    editor.sliders.remove(name);
    // Escape ends a drag without setting anything.
    if dragging && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        return None;
    }
    // Only a finished drag or a change by key sets a value.
    let by_user = (r.drag_stopped() && dragging) || r.changed();
    let moved = (number - original).abs() > (max - min).abs() * 1e-9;
    if !(by_user && moved) {
        return None;
    }
    Number::new(number).ok().map(|n| Some(Value::Number(n)))
}

/// What a card holds: its kind and size, and a way to let it go.
fn asset(ui: &mut egui::Ui, label: &str, modality: Modality, value: Option<&Value>, editable: bool, t: &Tokens) -> Option<Option<Value>> {
    let summary = held(modality, value);
    let removable = value.is_some();
    let (rect, _) = fact(ui, label, if removable { Ok(&summary) } else { Err(&summary) }, if removable { t.icon_button_height + t.space_xs } else { 0.0 }, t);
    if !removable {
        return None;
    }
    let side = Vec2::splat(t.icon_button_height);
    let place = Rect::from_center_size(Pos2::new(rect.right() - t.inset - side.x / 2.0, rect.center().y), side);
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt("remove").max_rect(place));
    if !editable {
        child.disable();
    }
    let remove = controls::icon_button(&mut child, t, crate::icons::Icon::Trash, "Remove", None, controls::Size::Card, false);
    remove.clicked().then_some(None)
}

/// The file a source holds, on the free part of its port's row, whose middle is at `y`: what it is, and a way to
/// let it go.
pub(super) fn beside_port(
    ui: &mut egui::Ui,
    room: egui::Rangef,
    y: f32,
    spec: &ParamSpec,
    value: Option<&Value>,
    editable: bool,
    t: &Tokens,
) -> Option<Option<Value>> {
    let ParamControl::Asset { modality } = &spec.control else { return None };
    let said = held(*modality, value);
    let side = Vec2::splat(t.icon_button_height);
    let mut job = egui::text::LayoutJob::single_section(said.clone(), Role::Hint.format(t.text_muted));
    job.wrap = egui::text::TextWrapping::truncate_at_width((room.span() - side.x - t.space_xs).max(0.0));
    let words = ui.painter().layout_job(job);
    let place = Rect::from_min_size(Pos2::new(room.min, y - words.size().y / 2.0), words.size());
    let response = ui.interact(place, ui.id().with(("held", &spec.name)), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, said.as_str()));
    ui.painter().galley(place.min, words, t.text_muted);
    response.on_hover_text(said.as_str());
    let button = Rect::from_center_size(Pos2::new(place.right() + t.space_xs + side.x / 2.0, y), side);
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt("remove").max_rect(button));
    if !editable {
        child.disable();
    }
    controls::icon_button(&mut child, t, crate::icons::Icon::Trash, "Remove", None, controls::Size::Card, false).clicked().then_some(None)
}

/// What an asset is, in a few words.
pub(super) fn held(modality: Modality, value: Option<&Value>) -> String {
    let Some(Value::Media(asset)) = value else {
        let what = match modality {
            Modality::Text => "text",
            Modality::Image => "image",
            Modality::Video => "video",
            Modality::Audio => "audio",
            Modality::Mesh => "3D asset",
            Modality::Document => "document",
            Modality::Style => "style",
        };
        return format!("No {what} selected");
    };
    if modality == Modality::Document {
        match asset.meta.page_count {
            Some(1) => return "PDF, 1 page".to_owned(),
            Some(pages) => return format!("PDF, {pages} pages"),
            None => {}
        }
    }
    let kind = asset.mime.essence();
    let kind = kind.rsplit(['/', '+']).next().unwrap_or(kind);
    let kind = kind.strip_prefix("x-").unwrap_or(kind).to_uppercase();
    let mut said = match (asset.meta.width, asset.meta.height) {
        (Some(w), Some(h)) => format!("{w} × {h} · {kind}"),
        _ => kind,
    };
    // The colours its file was saved in, when they aren't sRGB (or may not be).
    match (asset.meta.color_profile, asset.meta.color_space) {
        (Some(nodecraft_types::ColorProfile::Srgb), _) => {}
        (Some(profile), _) => said.push_str(&format!(" · {}", profile.label())),
        (None, Some(nodecraft_types::ColorSpace::IccProfile)) => said.push_str(" · color profile not used"),
        (None, _) => {}
    }
    said
}

/// Something about the card that isn't changed here: no control, so no ground of one. An `Err` is what is said while there is nothing. `room` is kept
/// free at its right.
pub(crate) fn fact(ui: &mut egui::Ui, label: &str, value: Result<&str, &str>, room: f32, t: &Tokens) -> (Rect, egui::Response) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), t.card_row_height), Sense::hover());
    ground(ui.painter(), rect, t);
    let inner = Rect::from_min_max(rect.min + Vec2::new(t.space_s + t.inset, 0.0), rect.max - Vec2::new(t.space_s + t.inset + room, 0.0));
    let lay = |ui: &egui::Ui, text: &str, role: Role, color, width: f32| {
        let mut job = egui::text::LayoutJob::single_section(text.to_owned(), role.format(color));
        job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
        ui.painter().layout_job(job)
    };
    let name = lay(ui, label, Role::Label, t.text_muted, inner.width() / 2.0);
    let name_at = Pos2::new(inner.left(), inner.center().y - name.size().y / 2.0);
    let (value, role, ink) = match value {
        Ok(value) => (value, Role::Name, t.text),
        Err(missing) => (missing, Role::Hint, t.text_muted),
    };
    let shown = lay(ui, value, role, ink, inner.width() - name.size().x - t.space_s);
    let shown_at = Pos2::new(inner.right() - shown.size().x, inner.center().y - shown.size().y / 2.0);
    let said = ui.interact(Rect::from_min_size(name_at, name.size()), ui.id().with(("fact", label)), Sense::hover());
    said.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label));
    let response = ui.interact(Rect::from_min_size(shown_at, shown.size()), ui.id().with(("fact value", label)), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, value));
    ui.painter().galley(name_at, name, t.text_muted);
    ui.painter().galley(shown_at, shown, ink);
    (rect, response.on_hover_text(value))
}
