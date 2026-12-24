//! The card as an object: how far it reaches, its surface and its title row.
use super::*;

/// How far what a card shows reaches past it (left, top, right, bottom), in world points: the dots and
/// handles of its ports, which keep a least size on screen. Called only with a validated canvas zoom.
pub fn outer_insets(t: &Tokens, zoom: f32, inputs: bool, outputs: bool) -> (f32, f32, f32, f32) {
    let dot = if inputs { t.port_radius.max(t.port_min_radius / zoom) } else { 0.0 };
    let handle = if outputs { t.handle_radius.max(t.handle_min_screen_radius / zoom) } else { 0.0 };
    // The last row of ports is this far from the card's lower edge, at the least.
    let below = noodle::rows_height(1) - noodle::FIRST_ROW;
    (dot, 0.0, handle, (dot.max(handle) - below).max(0.0))
}

/// The same all round, with a card's ring and shadows, in screen points.
pub fn cull_margin(t: &Tokens, zoom: f32) -> f32 {
    let (left, top, right, bottom) = outer_insets(t, zoom, true, true);
    let shadow = t.shadow_card.iter().map(|shadow| f32::from(shadow.offset[1]) + f32::from(shadow.blur)).fold(0.0, f32::max);
    (left.max(top).max(right).max(bottom).max(shadow) * zoom).max(t.selection_ring + t.stroke_hairline)
}

/// The title row of `card`.
pub(super) fn head(card: Rect, t: &Tokens) -> Rect {
    card.with_max_y(card.top() + t.card_head_height)
}

/// What of `card` lies under its title row: where a mark on the card's side may begin.
pub(crate) fn under_head(card: Rect, zoom: f32, t: &Tokens) -> Rect {
    if zoom >= BODY_MIN_ZOOM { card.with_min_y(card.top() + t.card_head_height) } else { card }
}

/// Where a card's tag is marked: beside the tile in its title row, or in the corner of a card without one.
pub(crate) fn tag_marker(card: Rect, zoom: f32, t: &Tokens) -> Rect {
    if zoom >= BODY_MIN_ZOOM {
        let row = head(card, t);
        let size = Vec2::new(t.tag_marker_width, t.icon_small_size);
        return Rect::from_center_size(Pos2::new(row.left() + t.space_s / 2.0, row.center().y), size);
    }
    Rect::from_min_size(card.min + Vec2::splat(t.navigation_gap), Vec2::new(t.tag_marker_width, t.tag_row_height.min(card.height())))
}

/// The card as a solid object: its shadows, its ground, its title row and its edge.
pub(super) fn ground(ui: &egui::Ui, card: Rect, response: &egui::Response, zoom: f32, t: &Tokens) {
    let painter = ui.painter();
    let hairline = t.stroke_hairline / zoom;
    // Its outline shows as the pointer arrives, and stays while it is over what the card holds.
    let over = ui.is_enabled() && response.contains_pointer();
    let near = ui.ctx().animate_bool_with_time(response.id.with("near"), over, crate::theme::press_time(ui.ctx()));
    if zoom < BODY_MIN_ZOOM {
        let edge = Stroke::new(hairline, t.card_stroke.lerp_to_gamma(t.card_stroke_hover, near));
        painter.rect(card, t.card_radius, t.card_fill, edge, StrokeKind::Inside);
        return;
    }
    let corners = egui::CornerRadius::same(t.card_radius);
    for shadow in t.shadow_card {
        painter.add(shadow.as_shape(card, corners));
    }
    painter.rect_filled(card, corners, t.card_fill);
    let mut head = head(card, t);
    let top = egui::CornerRadius { sw: 0, se: 0, ..corners };
    if !t.card_edge_round {
        // Light on the top edge: a line of it, which fades round the corners.
        painter.rect_filled(head, top, t.card_head.blend(t.card_edge));
        head.min.y += hairline;
    }
    painter.rect_filled(head, top, t.card_head);
    painter.hline(card.x_range(), head.bottom(), Stroke::new(hairline, t.hairline));
    let rest = if t.card_edge_round { t.card_edge } else { egui::Color32::TRANSPARENT };
    if t.card_edge_round || near > 0.0 {
        painter.rect_stroke(card, corners, Stroke::new(hairline, rest.lerp_to_gamma(t.card_stroke_hover, near)), StrokeKind::Inside);
    }
}

/// The rings round the card: the accent one of a selected card, which touches it, and the one that says
/// which card Enter acts on when focus came from the keyboard (#1108), which stands off.
pub(super) fn rings(ui: &egui::Ui, mut card: Rect, response: &egui::Response, selected: bool, zoom: f32, t: &Tokens) {
    let mut radius = f32::from(t.card_radius);
    if selected {
        let width = t.selection_ring / zoom;
        ui.painter().rect_stroke(card, radius, Stroke::new(width, t.card_stroke_selected), StrokeKind::Outside);
        card = card.expand(width);
        radius += width;
    }
    crate::focus::ring_if_focused(ui, ui.painter(), response, card, radius, 1.0 / zoom, t);
}
