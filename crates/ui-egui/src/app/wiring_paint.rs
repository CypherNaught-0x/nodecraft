//! What a wire being made paints over the cards: rings on the ports that take it, the outline of the card
//! it would go to, and the wire itself.
use super::*;

/// Above the cards, which are layers of the canvas too, and below every bar, menu and panel.
pub(super) fn painter(ui: &egui::Ui, viewport: Rect) -> egui::Painter {
    let layer = egui::LayerId::new(ui.layer_id().order, ui.id().with("wiring"));
    ui.ctx().set_sublayer(ui.layer_id(), layer);
    ui.ctx().move_to_top(layer);
    ui.ctx().layer_painter(layer).with_clip_rect(viewport)
}

/// The outline of `card`, on screen, that takes the wire: that of a selected one, which touches it.
pub(super) fn target(painter: &egui::Painter, card: Rect, zoom: f32, t: &Tokens) {
    painter.rect_stroke(card, f32::from(t.card_radius) * zoom, egui::Stroke::new(t.selection_ring, t.accent), egui::StrokeKind::Outside);
}

/// The port at `at`, on screen, that takes it, over that outline: filled, as it is once wired.
pub(super) fn port(painter: &egui::Painter, at: Pos2, zoom: f32, color: egui::Color32, t: &Tokens) {
    painter.circle_filled(at, (t.port_radius * zoom).max(t.port_min_radius), color);
}
