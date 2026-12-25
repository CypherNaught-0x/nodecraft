//! Rows from a template: a prompt with variables, the values of each, and how many rows that makes.
use super::*;
use crate::controls::{Field, Look, Size};
use crate::feedback;
use crate::type_roles::Role;

/// The most variables a template takes.
const VARIABLES: usize = 8;

/// How much of `room` the table keeps while a template is written: a few rows in sight, or in a small
/// window nothing, until the template is closed.
pub(super) fn table_room(room: f32, t: &Tokens) -> Option<f32> {
    let table = t.control_height + t.sheet_row_height * 2.0 + t.space_s;
    (room - table >= t.card_preview_height).then_some(table)
}

impl NodeCraftApp {
    /// The template, its variables and copies, and a live count of the rows it would make.
    pub(super) fn template_panel(&mut self, ui: &mut egui::Ui, t: &Tokens, existing: usize, actions: &mut Vec<Action>) {
        let canvas = self.canvas;
        let revision = self.session.revision();
        let sources = self.image_sources(revision);
        let tall = ui.available_height() - table_room(ui.available_height(), t).unwrap_or(0.0) - t.space_m * 2.0;
        let Some(draft) = self.sheet.template.as_mut() else { return };
        crate::theme::group_frame(t).fill(t.card_head).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(t.space_s, t.space_s);
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().id_salt("sheet_template").max_height(tall).auto_shrink([false, true]).show(ui, |ui| {
                // Clear of the scroll bar.
                ui.set_width((ui.available_width() - t.space_s).max(t.control_height));
                ui.horizontal(|ui| {
                    ui.title("Rows from a template");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if controls::icon_button(ui, t, Icon::Close, "Close the template", None, Size::Panel, false).clicked() {
                            actions.push(Action::Template);
                        }
                    });
                });
                ui.horizontal_top(|ui| {
                    let copies = t.sheet_column_width / 2.0;
                    let wide = (ui.available_width() - copies - t.space_s).max(t.control_height);
                    ui.allocate_ui(Vec2::new(wide, 0.0), |ui| {
                        let empty = Some("a {{colour}} mug on {{surface}}");
                        let field = Field { label: "Template", empty, id: Some(egui::Id::new("sheet_template")), ..Default::default() };
                        field.text(ui, t, &mut draft.text).on_hover_text("{{name}} is a variable's value; {{{{ and }}}} are literal braces");
                    });
                    labelled(ui, t, "Copies", copies, |ui| {
                        ui.spacing_mut().interact_size.x = ui.available_width();
                        ui.add_field(egui::DragValue::new(&mut draft.copies).range(1..=100)).on_hover_text("Rows made of each combination")
                    });
                });
                let mut remove = None;
                for (n, variable) in draft.variables.iter_mut().enumerate() {
                    ui.push_id(("variable", n), |ui| {
                        if variable_row(ui, t, n, variable, &sources) {
                            remove = Some(n);
                        }
                    });
                }
                if let Some(n) = remove
                    && n < draft.variables.len()
                {
                    draft.variables.remove(n);
                }
                let params = draft.params(canvas);
                let key = params.to_string();
                let fresh = draft.preview.as_ref().is_some_and(|(seen, params, _)| *seen == revision && *params == key);
                if !fresh {
                    let mut dry = params.clone();
                    dry["dry_run"] = json!(true);
                    let result = self.session.dispatch("sheet.expand", &dry).map_err(|error| error.message);
                    draft.preview = Some((revision, key, result));
                }
                let preview = draft.preview.as_ref().map(|(_, _, result)| result);
                let fits = matches!(preview, Some(Ok(result)) if result["fits"] == true);
                let count = preview.and_then(|result| result.as_ref().ok()).and_then(|result| result["count"].as_u64()).unwrap_or(0);
                let mut more = false;
                ui.horizontal_wrapped(|ui| {
                    let full = (draft.variables.len() >= VARIABLES).then_some("A template takes at most eight variables");
                    more = controls::button("Add variable").look(Look::Quiet).icon(Icon::Plus).enabled(full).show(ui, t).clicked();
                    let label = if fits { format!("Expand into {count} rows") } else { "Expand".to_owned() };
                    let why_not = (!fits).then_some("Nothing to expand into yet, or the rows wouldn't fit; the line below says which");
                    let expand = controls::button(label).enabled(why_not).show(ui, t);
                    if expand.on_hover_text("Add the rows after the last, copying its model and settings; nothing runs").clicked() {
                        actions.push(Action::Expand(params));
                    }
                });
                match preview {
                    Some(Ok(result)) if fits => {
                        let factors = result["factors"].as_str().unwrap_or_default();
                        let total = existing.saturating_add(usize::try_from(count).unwrap_or(0));
                        controls::note(ui, t, &format!("{count} new rows ({factors}); the sheet will have {total}"));
                    }
                    Some(Ok(result)) => {
                        feedback::remark(ui, t, feedback::Tone::Error, line(result["problem"].as_str().unwrap_or_default()));
                    }
                    Some(Err(message)) => {
                        feedback::remark(ui, t, feedback::Tone::Error, line(message));
                    }
                    None => {}
                }
                if let Some(Ok(result)) = preview {
                    for prompt in result["prompts"].as_array().into_iter().flatten().filter_map(Json::as_str) {
                        ui.add(egui::Label::new(Role::Hint.text(line(prompt), t.text_muted)).truncate());
                    }
                }
                if more {
                    draft.variables.push(VariableDraft::default());
                }
            });
        });
    }
}

/// One variable: its name, what kind it is, and its values. Returns whether to take it out.
fn variable_row(ui: &mut egui::Ui, t: &Tokens, n: usize, variable: &mut VariableDraft, sources: &[(NodeId, String)]) -> bool {
    let kinds = [(false, "Text"), (true, "Images")];
    let side = Size::Panel.side(t);
    let first = t.sheet_column_width + controls::segmented_width(ui, t, &kinds) + side + t.space_s * 3.0;
    // The values stand beside the name where they have room, else below it.
    let beside = ui.available_width() - first >= t.sheet_title_width + t.sheet_column_width * 1.5;
    let mut remove = false;
    ui.horizontal_top(|ui| {
        let spare = ui.available_width() - (first - t.sheet_column_width);
        let name = if beside { t.sheet_column_width } else { spare.min(t.sheet_title_width) };
        labelled(ui, t, "Variable", name, |ui| {
            let id = egui::Id::new(("sheet_variable", n));
            ui.add_field(egui::TextEdit::singleline(&mut variable.name).hint_text("colour").desired_width(f32::INFINITY).id(id))
        });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = t.space_xs;
            ui.label(Role::Label.text("Values are", t.text_muted));
            let mut images = variable.images.is_some();
            let kind = controls::segmented(ui, t, "What its values are", &mut images, &kinds);
            if kind.on_hover_text("Text is written into the prompt where {{name}} is; an image is wired into the row").changed() {
                variable.images = images.then(Vec::new);
            }
        });
        if beside {
            variable_values(ui, t, n, variable, sources, t.sheet_title_width);
        }
        ui.vertical(|ui| {
            ui.add_space(Role::Label.line_height() + t.space_xs + t.inset);
            remove = controls::icon_button(ui, t, Icon::Trash, "Remove variable", None, Size::Panel, false).clicked();
        });
    });
    if !beside {
        let wide = ui.available_width();
        variable_values(ui, t, n, variable, sources, wide);
    }
    remove
}

/// What a variable stands for: words, one to a line, or sources of the sheet.
fn variable_values(ui: &mut egui::Ui, t: &Tokens, n: usize, variable: &mut VariableDraft, sources: &[(NodeId, String)], width: f32) {
    let Some(chosen) = variable.images.as_mut() else {
        labelled(ui, t, "Values", width, |ui| {
            let id = egui::Id::new(("sheet_values", n));
            let edit = egui::TextEdit::multiline(&mut variable.values).hint_text("One value per line");
            ui.add_field(edit.desired_rows(2).desired_width(f32::INFINITY).id(id))
        });
        ui.vertical(|ui| {
            // Beside the values it is level with their first line.
            if ui.available_width() > width {
                ui.add_space(Role::Label.line_height() + t.space_s);
            }
            controls::checkbox(ui, t, "Empty value", &mut variable.empty).on_hover_text("Also make rows where this variable inserts nothing");
        });
        return;
    };
    ui.vertical(|ui| {
        ui.set_width(width.min(ui.available_width()));
        ui.spacing_mut().item_spacing.y = t.space_xs;
        ui.label(Role::Label.text("Sources", t.text_muted));
        if sources.is_empty() {
            controls::note(ui, t, "The sheet has no image sources to choose");
        }
        for (id, title) in sources {
            let mut on = chosen.contains(id);
            if controls::pick(ui, t, title, &mut on, None).changed() {
                if on {
                    chosen.push(*id);
                    // In the sheet's order, whatever order they were ticked in.
                    chosen.sort_by_key(|id| sources.iter().position(|(source, _)| source == id));
                } else {
                    chosen.retain(|other| other != id);
                }
            }
        }
    });
}

/// A control `width` wide under its label, as [`Field`] is, for what that has no kind of.
fn labelled(ui: &mut egui::Ui, t: &Tokens, name: &str, width: f32, add: impl FnOnce(&mut egui::Ui) -> egui::Response) {
    ui.vertical(|ui| {
        ui.set_width(width.min(ui.available_width()));
        ui.spacing_mut().item_spacing.y = t.space_xs;
        ui.spacing_mut().interact_size.y = t.control_height;
        let label = ui.label(Role::Label.text(name, t.text_muted));
        add(ui).labelled_by(label.id);
    });
}
