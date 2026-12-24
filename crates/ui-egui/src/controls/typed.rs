//! Settings in one row whose value is typed where it stands: a number, which can be dragged too, and a
//! line of words. The row is the field.
use egui::epaint::{Shape, TextShape};
use egui::text::LayoutJob;
use egui::{Align, Color32, Id, Layout, Margin, Rect, Response, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2};

use super::field::INSET;
use super::{cut, ring};
use crate::theme::Tokens;
use crate::type_roles::Role;

/// The least a value keeps of its row; a name gives way before it.
const VALUE: f32 = 56.0;

/// A number, with its name at the left: click the row to type, or drag it. It stays the spin button egui
/// makes of it, with its keys, and applies when `number` says so.
pub(crate) fn number_row(ui: &mut Ui, t: &Tokens, label: &str, number: egui::DragValue<'_>) -> Response {
    let (rect, name) = ground(ui, t, label);
    let mut inner =
        ui.new_child(UiBuilder::new().id_salt(("number", label)).max_rect(rect).layout(Layout::top_down(Align::Max).with_main_align(Align::Center)));
    inner.style_mut().drag_value_text_style = egui::TextStyle::Button;
    let line = inner.text_style_height(&egui::TextStyle::Button);
    let spacing = inner.spacing_mut();
    spacing.interact_size = rect.size();
    spacing.button_padding = vec2(INSET, ((rect.height() - line) / 2.0).floor().max(0.0));
    let visuals = inner.visuals_mut();
    visuals.text_edit_bg_color = Some(t.prompt_fill);
    let widgets = &mut visuals.widgets;
    for (widget, fill) in [
        (&mut widgets.noninteractive, t.control_fill),
        (&mut widgets.inactive, t.control_fill),
        (&mut widgets.hovered, t.control_fill_hover),
        (&mut widgets.active, t.control_fill_pressed),
        (&mut widgets.open, t.control_fill),
    ] {
        widget.weak_bg_fill = fill;
        widget.bg_fill = fill;
        widget.bg_stroke = Stroke::NONE;
        widget.corner_radius = t.control_radius.into();
        widget.expansion = 0.0;
        widget.fg_stroke.color = t.text;
    }
    let from = inner.ctx().graphics_mut(|layers| layers.entry(inner.layer_id()).next_idx());
    let response = inner.add(number);
    in_the_weight_of_values(&inner, response.id, from.0);
    response.ctx.accesskit_node_builder(response.id, |node| node.set_label(label));
    ui.painter().galley(name_at(rect, &name), name, t.text_muted);
    ring(ui, &response, rect, f32::from(t.control_radius), t);
    response
}

/// A line of words, with its name at the left. `swatch` shows a colour at the right end, or an empty box
/// while there is none.
pub(crate) fn text_row(ui: &mut Ui, t: &Tokens, label: &str, text: &mut String, swatch: Option<Option<Color32>>) -> Response {
    let (rect, name) = ground(ui, t, label);
    let id: Id = ui.make_persistent_id(("text row", label));
    let sample = Rect::from_center_size(pos2(rect.right() - INSET - t.icon_size / 2.0, rect.center().y), Vec2::splat(t.icon_size));
    let right = if swatch.is_some() { rect.right() - sample.left() + t.space_s } else { INSET };
    let line = Role::Name.line_height();
    let margin = Margin {
        left: (INSET + name.size().x + t.space_s) as i8,
        right: right as i8,
        top: ((rect.height() - line) / 2.0) as i8,
        bottom: ((rect.height() - line) / 2.0) as i8,
    };
    let focused = ui.memory(|memory| memory.has_focus(id));
    let over = ui.ctx().read_response(id).is_some_and(|before| before.hovered());
    let mut inner = ui.new_child(UiBuilder::new().id_salt(("text", label)).max_rect(rect));
    let visuals = inner.visuals_mut();
    visuals.text_edit_bg_color = Some(if focused {
        t.prompt_fill
    } else if over {
        t.control_fill_hover
    } else {
        t.control_fill
    });
    for widget in [&mut visuals.widgets.inactive, &mut visuals.widgets.hovered, &mut visuals.widgets.active] {
        widget.bg_stroke = Stroke::NONE;
        widget.corner_radius = t.control_radius.into();
        widget.expansion = 0.0;
    }
    let ink = inner.visuals().override_text_color.unwrap_or(t.text);
    // In the weight of the values in the other rows, which a text style can't have.
    let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, _: f32| {
        let mut job = LayoutJob::simple_singleline(text.as_str().to_owned(), egui::FontId::default(), ink);
        for section in &mut job.sections {
            section.format = Role::Name.format(ink);
        }
        job.halign = Align::RIGHT;
        job.keep_trailing_whitespace = true;
        ui.painter().layout_job(job)
    };
    let edit = egui::TextEdit::singleline(text)
        .id(id)
        .font(egui::TextStyle::Button)
        .layouter(&mut layouter)
        .margin(margin)
        .min_size(rect.size())
        .desired_width(f32::INFINITY)
        .horizontal_align(Align::RIGHT);
    let shown = edit.show(&mut inner);
    let response = shown.response.response;
    // A press on the row outside the words goes on writing at their end.
    let before = |at: egui::Pos2| at.x < shown.galley_pos.x + shown.galley.rect.left();
    if response.gained_focus() && response.interact_pointer_pos().is_some_and(before) {
        let mut state = shown.state;
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(shown.galley.end())));
        state.store(ui.ctx(), id);
    }
    response.ctx.accesskit_node_builder(response.id, |node| node.set_label(label));
    ui.painter().galley(name_at(rect, &name), name, t.text_muted);
    if let Some(color) = swatch {
        ui.painter().rect(sample, t.key_radius, color.unwrap_or(Color32::TRANSPARENT), Stroke::new(t.stroke_hairline, t.control_stroke), StrokeKind::Inside);
    }
    response
}

/// Gives the words that the spin button `id` painted, from the shape at `from` on, the weight of the values in
/// the other rows, which egui's own has no say in. They keep their right ends.
fn in_the_weight_of_values(ui: &Ui, id: Id, from: usize) {
    let layer = ui.layer_id();
    let painted: Vec<(usize, TextShape)> = ui.ctx().graphics(|layers| {
        let Some(list) = layers.get(layer) else { return Vec::new() };
        let text = |(n, shape): (usize, &egui::epaint::ClippedShape)| if let Shape::Text(text) = &shape.shape { Some((n, text.clone())) } else { None };
        list.all_entries().enumerate().skip(from).filter_map(text).collect()
    });
    let selected = if ui.memory(|memory| memory.has_focus(id)) {
        egui::text_edit::TextEditState::load(ui.ctx(), id).and_then(|state| state.cursor.char_range())
    } else {
        None
    };
    let mut grown = 0.0;
    for (n, mut text) in painted.into_iter().rev() {
        let mut job = LayoutJob::clone(&text.galley.job);
        for section in &mut job.sections {
            section.format.coords = Role::Name.format(section.format.color).coords;
        }
        let mut galley = ui.painter().layout_job(job);
        let (old, new) = (text.galley.rect, galley.rect);
        if let Some(range) = &selected {
            egui::text_selection::visuals::paint_text_selection(&mut galley, ui.visuals(), range, None);
        }
        text.pos.x += old.right() - new.right() - grown;
        grown += new.width() - old.width();
        text.galley = galley;
        ui.ctx().graphics_mut(|layers| layers.entry(layer).mutate_shape(egui::layers::ShapeIdx(n), |shape| shape.shape = Shape::Text(text)));
    }
}

/// Several lines of words, under their name.
pub(crate) fn text_block(ui: &mut Ui, t: &Tokens, label: &str, text: &mut String, rows: usize) -> Response {
    use crate::stock::StockUi as _;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = t.space_xs;
        let name = ui.label(Role::Label.text(label, t.text_muted));
        ui.add_field(egui::TextEdit::multiline(text).desired_rows(rows).desired_width(f32::INFINITY)).labelled_by(name.id)
    })
    .inner
}

/// Where a row of `ui`'s width is, and its name.
fn ground(ui: &mut Ui, t: &Tokens, label: &str) -> (Rect, std::sync::Arc<egui::Galley>) {
    let width = ui.available_width().max(t.min_target);
    let (rect, _) = ui.allocate_exact_size(vec2(width, t.card_row_height), Sense::hover());
    let name = cut(ui, label, Role::Label.weight(500.0), (width - INSET * 2.0 - t.space_s - VALUE).clamp(0.0, 100.0));
    (rect, name)
}

fn name_at(rect: Rect, name: &egui::Galley) -> egui::Pos2 {
    pos2(rect.left() + INSET, rect.center().y - name.size().y / 2.0)
}

#[cfg(test)]
mod tests {
    use super::super::controls_tests::{key, small};
    use super::*;
    use egui::accesskit::Role as Kind;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};

    #[test]
    fn a_row_is_its_field() {
        let mut h = small((4.0, "Sky".to_owned()), |ui, t, (number, text): &mut (f64, String)| {
            number_row(ui, t, "Width", egui::DragValue::new(number));
            text_row(ui, t, "Name", text, Some(None));
        });
        let row = |kind, name| h.get_by_role_and_label(kind, name).rect();
        let (number, text) = (row(Kind::SpinButton, "Width"), row(Kind::TextInput, "Name"));
        assert_eq!((number.width(), number.height(), number.left()), (text.width(), text.height(), text.left()), "{number:?} {text:?}");
        assert_eq!(number.height(), 28.0);
        assert_eq!(h.get_by_label("Width").accesskit_node().numeric_value(), Some(4.0));
        h.get_by_label("Width").click();
        h.run();
        h.get_by_label("Width").type_text("12");
        h.run();
        key(&mut h, egui::Key::Enter);
        assert_eq!(h.state().0, 12.0, "what is typed replaces the number");
        h.get_by_label("Name").click();
        h.run();
        h.get_by_label("Name").type_text("line");
        h.run();
        assert_eq!(h.state().1, "Skyline");
    }

    /// What is typed has the weight of the values in the other rows, at rest and while it is typed.
    #[test]
    fn a_typed_value_has_the_weight_of_the_others() {
        let mut h = small((4.0, "Sky".to_owned()), |ui, t, (number, text): &mut (f64, String)| {
            number_row(ui, t, "Width", egui::DragValue::new(number));
            text_row(ui, t, "Name", text, None);
            super::super::setting_row(ui, t, "Font", super::super::Setting::Text("Lato"), None);
        });
        let weights = |h: &egui_kittest::Harness<'_, (f64, String)>, words: &str| -> Vec<_> {
            let shapes = &h.output().shapes;
            let texts = shapes.iter().filter_map(|shape| if let Shape::Text(text) = &shape.shape { Some(text) } else { None });
            texts.filter(|text| text.galley.text() == words).flat_map(|text| text.galley.job.sections.iter().map(|s| s.format.coords.clone())).collect()
        };
        let value = weights(&h, "Lato");
        assert_eq!(value.len(), 1);
        for name in ["Font", "Width", "Name"] {
            if name != "Font" {
                h.get_by_label(name).click();
                h.run();
            }
            assert_eq!((weights(&h, "4"), weights(&h, "Sky")), (value.clone(), value.clone()), "with {name} in use");
        }
    }
}
