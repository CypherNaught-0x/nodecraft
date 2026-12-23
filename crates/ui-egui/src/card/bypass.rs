//! What a bypassed card looks like: the only thing on the canvas that is see-through. It has an
//! outline and no ground, its words are muted, its picture is faint, and dots carry the wire past what
//! the card would have done.
use super::*;
use egui::epaint::{CornerRadiusF32, tessellator::path::rounded_rectangle};

/// The word for it, in the card's title row.
pub const BYPASSED: &str = "Bypassed";

/// The tokens a bypassed card is drawn with: nothing is filled, rows are outlines and words are muted.
pub(super) fn tokens(t: &Tokens) -> Tokens {
    let clear = egui::Color32::TRANSPARENT;
    Tokens {
        canvas_bg: clear,
        card_fill: clear,
        card_head: clear,
        prompt_fill: clear,
        control_fill: clear,
        hairline: t.bypass_row,
        button_stroke: t.bypass_row,
        control_stroke: t.bypass_row,
        text: t.text_muted,
        // The run button stays a button, without its light.
        accent: t.control_stroke,
        accent_ink: t.card_fill,
        ..*t
    }
}

/// The same for what egui draws itself. Under the pointer a control still answers.
pub(super) fn style(ui: &mut egui::Ui, t: &Tokens) {
    let visuals = ui.visuals_mut();
    let clear = egui::Color32::TRANSPARENT;
    visuals.override_text_color = Some(t.text_muted);
    visuals.extreme_bg_color = clear;
    visuals.text_edit_bg_color = Some(clear);
    visuals.faint_bg_color = clear;
    for widget in [&mut visuals.widgets.noninteractive, &mut visuals.widgets.inactive] {
        widget.bg_fill = clear;
        widget.weak_bg_fill = clear;
        widget.bg_stroke = Stroke::new(t.stroke_hairline, t.bypass_row);
        widget.fg_stroke.color = t.text_muted;
    }
    // What a slider runs along, which has no outline of its own.
    visuals.widgets.inactive.bg_fill = t.bypass_row;
}

/// The dashed outline that takes the place of the card's ground, edge and shadow. Its dashes keep their
/// size on the card at any zoom, and never get thinner on screen than a hairline.
pub(super) fn outline(painter: &egui::Painter, object: Rect, zoom: f32, t: &Tokens) {
    let [width, dash, gap] = t.bypass_dash;
    let least = t.stroke_hairline / zoom;
    // Zoomed far out the dashes grow with the line, so that there are never more than can be told apart.
    let grow = (least / width).max(1.0);
    let mut path = Vec::new();
    rounded_rectangle(&mut path, object.shrink(width * grow / 2.0), CornerRadiusF32::same(f32::from(t.card_radius)));
    if let Some(first) = path.first().copied() {
        path.push(first);
    }
    painter.extend(egui::Shape::dashed_line(&path, Stroke::new(width * grow, t.control_stroke), dash * grow, gap * grow));
}

/// The wire that goes on through the card: from the first input to the first output of its type, along
/// their rows, in what each leaves `free` between the names of its ports.
pub(super) fn through(
    painter: &egui::Painter,
    card: Rect,
    inputs: &[nodecraft_graph::Port],
    outputs: &[nodecraft_graph::Port],
    free: &BTreeMap<usize, egui::Rangef>,
    t: &Tokens,
) {
    let Some((output, input, modality)) = outputs.iter().enumerate().find_map(|(n, out)| {
        let modality = out.port_type.modality;
        inputs.iter().position(|port| port.port_type.modality == modality).map(|input| (n, input, modality))
    }) else {
        return;
    };
    let (Some(from), Some(to)) = (free.get(&input), free.get(&output)) else { return };
    let enter = noodle::anchor(card, Side::Input, input, inputs.len()).y;
    let leave = noodle::anchor(card, Side::Output, output, outputs.len()).y;
    // Between two rows it goes before the names of the outputs there.
    let turn = free.range(input.min(output)..=input.max(output)).map(|(_, row)| row.max).fold(f32::INFINITY, f32::min);
    let mut path = vec![Pos2::new(from.min, enter), Pos2::new(turn, enter)];
    if input != output {
        path.extend([Pos2::new(turn, leave), Pos2::new(to.max, leave)]);
    }
    if from.min < turn {
        let [size, apart] = t.bypass_dots;
        painter.extend(egui::Shape::dotted_line(&path, t.wire(modality), apart, size / 2.0));
    }
}
