//! Choosing the visible fields of an existing ComfyUI workflow card (#947).
use super::NodeCraftApp;
use crate::controls::{self, Look, Size};
use crate::icons::Icon;
use crate::stock::StockUi as _;
use crate::theme::Tokens;
use crate::type_roles::Role;
use egui::{Context, Layout, Ui, Vec2};
use nodecraft_engine::{Session, session::DocumentLineage};
use nodecraft_nodes::comfy_workflow::{self, OutputName};
use nodecraft_types::{CanvasId, Error, ErrorKind, Modality, NodeId};
use serde::Deserialize;
use serde_json::{Value, json};
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Media,
    Parameters,
    Results,
}
#[derive(Deserialize)]
struct Input {
    node: String,
    input: String,
    name: String,
    label: String,
    kind: String,
    media: Option<Modality>,
    selected: bool,
}
#[derive(Deserialize)]
struct Output {
    node: String,
    label: String,
    media: Modality,
    selected: bool,
}
#[derive(Deserialize)]
struct Fields {
    binding: String,
    inputs: Vec<Input>,
    outputs: Vec<Output>,
    input_order: Vec<[String; 2]>,
    output_order: Vec<String>,
    output_names: Vec<OutputName>,
    ports: Vec<nodecraft_graph::Port>,
    history: usize,
}
pub(super) struct Editor {
    canvas: CanvasId,
    node: NodeId,
    lineage: DocumentLineage,
    fields: Option<Fields>,
    error: Option<String>,
    tab: Tab,
    filter: String,
    disconnect: bool,
    clear_history: bool,
}
fn invalid() -> Error {
    Error::new(ErrorKind::Internal, "workflow fields could not be read")
}
impl Editor {
    /// Its Workflow fields panel's id.
    pub(super) fn panel_id(&self) -> egui::Id {
        mapping_panel_id(self.canvas, self.node)
    }
    fn load(&mut self, session: &mut Session) {
        let loaded = session
            .dispatch("comfy.workflow.mapping", &json!({"canvas":self.canvas,"id":self.node}))
            .and_then(|value| serde_json::from_value::<Fields>(value).map_err(|_| invalid()));
        match loaded {
            Err(error) => self.error = Some(error.message),
            Ok(mut fields) => {
                fields
                    .inputs
                    .sort_by_key(|i| fields.input_order.iter().position(|k| k.first() == Some(&i.node) && k.get(1) == Some(&i.input)).unwrap_or(usize::MAX));
                fields.outputs.sort_by_key(|o| fields.output_order.iter().position(|id| id == &o.node).unwrap_or(usize::MAX));
                for output in &fields.outputs {
                    if !fields.output_names.iter().any(|p| p.modality == output.media) {
                        let name = fields
                            .ports
                            .iter()
                            .find(|p| p.port_type.modality == output.media)
                            .map(|p| p.name.clone())
                            .unwrap_or_else(|| default_port(output.media).into());
                        fields.output_names.push(OutputName { modality: output.media, name });
                    }
                }
                self.fields = Some(fields);
                self.error = None;
            }
        }
    }
    fn request(&self) -> Result<Value, Error> {
        let f = self.fields.as_ref().ok_or_else(invalid)?;
        Ok(json!({"canvas":self.canvas,"id":self.node,"binding":f.binding,
            "inputs":f.inputs.iter().filter(|i|i.selected).map(|i|json!({"node":i.node,"input":i.input,"name":i.name})).collect::<Vec<_>>(),
            "outputs":f.outputs.iter().filter(|o|o.selected).map(|o|json!({"node":o.node,"label":o.label})).collect::<Vec<_>>(),
            "output_names":f.output_names.iter().filter(|p|p.name!=default_port(p.modality)).collect::<Vec<_>>(),
            "disconnect":self.disconnect,"clear_history":self.clear_history}))
    }
}
fn default_port(media: Modality) -> &'static str {
    match media {
        Modality::Video => "video",
        Modality::Audio => "audio",
        Modality::Mesh => "mesh",
        _ => "image",
    }
}
fn media_label(media: Modality) -> &'static str {
    match media {
        Modality::Video => "Video",
        Modality::Audio => "Audio",
        Modality::Mesh => "3D",
        _ => "Image",
    }
}
fn matches_filter(filter: &str, texts: &[&str]) -> bool {
    filter.is_empty() || texts.iter().any(|s| s.to_lowercase().contains(filter))
}
fn move_row<T>(rows: &mut [T], from: usize, to: usize) {
    if from < to {
        if let Some(slice) = rows.get_mut(from..=to) {
            slice.rotate_left(1);
        }
    } else if let Some(slice) = rows.get_mut(to..=from) {
        slice.rotate_right(1);
    }
}
/// How tall a field's row is: its checkbox, what it is, and its name to edit.
fn row_height(t: &Tokens) -> f32 {
    t.icon_button_height + Role::Hint.line_height() + t.control_height + t.space_xs * 2.0
}
/// One row: whether `name` is shown and where it stands, `detail`, and `text` to edit. Says whether it
/// was moved up or down.
fn field_row(ui: &mut Ui, t: &Tokens, [name, key]: [&str; 2], on: &mut bool, detail: &str, text: (&mut String, usize), ends: [bool; 2]) -> Option<bool> {
    let mut moved = None;
    ui.spacing_mut().item_spacing = Vec2::splat(t.space_xs);
    let line = Vec2::new(ui.available_width(), t.icon_button_height);
    ui.allocate_ui_with_layout(line, Layout::right_to_left(egui::Align::Center), |ui| {
        for (icon, can, up) in [(Icon::Down, ends[1], false), (Icon::Up, ends[0], true)] {
            let said = format!("Move {key} {}", if up { "up" } else { "down" });
            let arrow = ui.add_enabled_ui(can, |ui| controls::icon_button(ui, t, icon, &said, None, Size::Panel, false)).inner;
            if arrow.clicked() {
                moved = Some(up);
            }
        }
        ui.with_layout(Layout::left_to_right(egui::Align::Center), |ui| controls::checkbox(ui, t, name, on));
    });
    let label = ui.add(egui::Label::new(Role::Hint.text(detail, t.text_muted)).truncate()).on_hover_text(detail);
    let (text, limit) = text;
    ui.add_field(egui::TextEdit::singleline(text).char_limit(limit).desired_width(f32::INFINITY)).labelled_by(label.id);
    moved
}
/// Where the row at `place` of `indices` goes when it is moved `up` or down.
fn beside(indices: &[usize], place: usize, up: bool) -> Option<usize> {
    if up { place.checked_sub(1) } else { place.checked_add(1) }.and_then(|i| indices.get(i)).copied()
}
fn inputs(ui: &mut Ui, f: &mut Fields, tab: Tab, filter: &str, t: &Tokens) {
    let indices = f
        .inputs
        .iter()
        .enumerate()
        .filter(|(_, i)| (i.media.is_some()) == (tab == Tab::Media) && matches_filter(filter, &[&i.node, &i.input, &i.label, &i.name]))
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    let mut moved = None;
    ui.spacing_mut().item_spacing.y = t.space_m;
    let key = |place: usize| indices.get(place).and_then(|at| f.inputs.get(*at)).map(|row| (row.node.clone(), row.input.clone()));
    let keys: Vec<_> = (0..indices.len()).map(key).collect();
    controls::rows_in_view(
        ui,
        row_height(t),
        indices.len(),
        |place| keys.get(place),
        |ui, place| {
            let Some(index) = indices.get(place).copied() else { return };
            let Some(row) = f.inputs.get_mut(index) else { return };
            let key = format!("{}.{}", row.node, row.input);
            let ends = [place > 0, place.saturating_add(1) < indices.len()];
            let (name, detail) = (format!("Show {key}"), format!("{} · {}", row.label, row.kind));
            if let Some(up) = field_row(ui, t, [&name, &key], &mut row.selected, &detail, (&mut row.name, 256), ends) {
                moved = beside(&indices, place, up).map(|to| (index, to));
            }
        },
    );
    if let Some((from, to)) = moved {
        move_row(&mut f.inputs, from, to);
    }
}
fn outputs(ui: &mut Ui, f: &mut Fields, filter: &str, t: &Tokens) {
    controls::note(ui, t, "Results of each media type share a list output. Their order follows this list.");
    for port in &mut f.output_names {
        if !f.outputs.iter().any(|o| o.selected && o.media == port.modality) {
            continue;
        }
        let label = format!("{} list port", media_label(port.modality));
        controls::Field { label: &label, limit: Some(128), ..Default::default() }.text(ui, t, &mut port.name);
    }
    let indices = f.outputs.iter().enumerate().filter(|(_, o)| matches_filter(filter, &[&o.node, &o.label])).map(|(i, _)| i).collect::<Vec<_>>();
    let mut moved = None;
    ui.spacing_mut().item_spacing.y = t.space_m;
    let keys: Vec<_> = indices.iter().map(|at| f.outputs.get(*at).map(|row| row.node.clone())).collect();
    controls::rows_in_view(
        ui,
        row_height(t),
        indices.len(),
        |place| keys.get(place),
        |ui, place| {
            let Some(index) = indices.get(place).copied() else { return };
            let Some(row) = f.outputs.get_mut(index) else { return };
            let ends = [place > 0, place.saturating_add(1) < indices.len()];
            let (name, key, detail) = (format!("Show result {}", row.node), format!("result {}", row.node), format!("{} result", media_label(row.media)));
            if let Some(up) = field_row(ui, t, [&name, &key], &mut row.selected, &detail, (&mut row.label, 256), ends) {
                moved = beside(&indices, place, up).map(|to| (index, to));
            }
        },
    );
    if let Some((from, to)) = moved {
        move_row(&mut f.outputs, from, to);
    }
}
impl NodeCraftApp {
    pub(super) fn open_comfy_mapping(&mut self, node: NodeId) {
        let mut editor = Editor {
            canvas: self.canvas,
            node,
            lineage: self.session.document_lineage(),
            fields: None,
            error: None,
            tab: Tab::Parameters,
            filter: String::new(),
            disconnect: false,
            clear_history: false,
        };
        editor.load(&mut self.session);
        self.comfy_mapping = Some(editor);
    }
    pub(super) fn comfy_mapping_window(&mut self, ctx: &Context, t: &Tokens) {
        let Some(mut editor) = self.comfy_mapping.take() else { return };
        if !self.session.is_current_document(&editor.lineage)
            || !self.session.document().canvases().get(&editor.canvas).and_then(|c| c.nodes().get(&editor.node)).is_some_and(|n| n.kind == comfy_workflow::ID)
        {
            return;
        }
        if let Some(fields) = &mut editor.fields {
            fields.history = self.session.document().canvases().get(&editor.canvas).and_then(|c| c.nodes().get(&editor.node)).map_or(0, |n| n.history.len());
        }
        let mut open = true;
        let (mut apply, mut reload, mut read, mut cancel) = (false, false, false, false);
        // A tool the person works in beside the canvas: a floating panel (#1116). Escape closes
        // it; the shell takes that key before the canvas reads it (`tool_escape`).
        if self.tool_escape.take_if(|tool| *tool == super::ToolEscape::Mapping).is_some() {
            return;
        }
        let broken = editor.fields.is_none() || editor.error.is_some();
        let ready = editor.fields.is_some();
        // Only the list scrolls, where there is the room.
        let pinned = crate::floating::has_footer(ctx, t);
        let body = |ui: &mut Ui| {
            controls::note(ui, t, "Choose what appears on this card.");
            controls::segmented(ui, t, "Fields", &mut editor.tab, &[(Tab::Media, "Media inputs"), (Tab::Parameters, "Parameters"), (Tab::Results, "Results")]);
            let width = ui.available_width();
            controls::search_field(ui, t, &mut editor.filter, "Filter fields", 256, width);
            ui.add_space(t.space_xs);
            // Above the list, which can be long: it says what to do before anything else works.
            if let Some(error) = &editor.error {
                let error = format!("{}.", crate::palette::sentence(error.trim_end_matches('.')));
                crate::feedback::inline_error(ui, t, &error);
                read = broken && controls::button("Read server nodes").size(Size::Card).show(ui, t).clicked();
                ui.add_space(t.space_xs);
            }
            let filter = editor.filter.trim().to_lowercase();
            let mut rest = |ui: &mut Ui| {
                let Some(fields) = &mut editor.fields else { return };
                let gap = ui.spacing().item_spacing.y;
                match editor.tab {
                    Tab::Results => outputs(ui, fields, &filter, t),
                    tab => inputs(ui, fields, tab, &filter, t),
                }
                ui.spacing_mut().item_spacing.y = gap;
                ui.add_space(t.space_xs);
                controls::checkbox(ui, t, "Disconnect wires on hidden fields", &mut editor.disconnect);
                if fields.history > 0 {
                    controls::checkbox(ui, t, "Clear history if result media types change (Undo restores it)", &mut editor.clear_history);
                }
            };
            if pinned { crate::floating::scrolled(ui, f32::INFINITY, t, rest) } else { rest(ui) }
        };
        let width = t.dialog_width.min(crate::floating::body_width(ctx, t));
        let panel = crate::floating::panel(ctx, "Workflow fields", mapping_panel_id(editor.canvas, editor.node), crate::floating::Home::CenterTop, t);
        panel.open(&mut open).default_width(width).vscroll(!pinned).show_with_footer(ctx, body, |ui| {
            let why_not = (!ready).then_some("The workflow's fields haven't been read yet");
            apply = controls::button("Apply fields").look(Look::Primary).enabled(why_not).show(ui, t).clicked();
            cancel = controls::button("Cancel").look(Look::Quiet).show(ui, t).clicked();
            reload = controls::button("Reload fields").show(ui, t).clicked();
        });
        if cancel {
            open = false;
        }
        if read {
            let server = self
                .session
                .document()
                .canvases()
                .get(&editor.canvas)
                .and_then(|c| c.nodes().get(&editor.node))
                .and_then(|n| n.config.get(nodecraft_engine::provider_setup::COMFY_SERVER_CONFIG));
            let request = match server {
                Some(nodecraft_types::Value::Text(name)) => json!({"server":name}),
                _ => json!({}),
            };
            match self.session.dispatch("comfy.nodes.refresh", &request) {
                Ok(_) => editor.error = Some("Reading server nodes. Reload these fields when the check finishes.".into()),
                Err(error) => editor.error = Some(error.message),
            }
        }
        if reload {
            editor.load(&mut self.session);
        }
        if apply {
            match editor.request().and_then(|request| self.session.dispatch("comfy.workflow.mapping_set", &request)) {
                Ok(_) => {
                    open = false;
                    self.notice = self.notices.success("Workflow fields saved. Undo restores the previous mapping.");
                }
                Err(error) => editor.error = Some(error.message),
            }
        }
        if open {
            self.comfy_mapping = Some(editor);
        }
    }
}
#[cfg(test)]
mod tests;

/// The Workflow fields panel's id for one card.
pub(super) fn mapping_panel_id(canvas: CanvasId, node: NodeId) -> egui::Id {
    egui::Id::new(("comfy_mapping", canvas, node))
}
