//! Drawing and dragging the input order badges (#64); the pure parts are in `crate::order`.
use crate::{canvas::CanvasView, noodle, order, theme::Tokens};
use egui::{FontId, Pos2, Rect, Sense, Stroke, Vec2};
use nodecraft_graph::Canvas;
use nodecraft_types::{CanvasId, EdgeId, Modality};
use serde_json::json;
use std::collections::BTreeMap;

/// What the badges need from the app: borrowed apart from the session, which the canvas borrows.
pub(super) struct Badges<'a> {
    pub canvas_id: CanvasId,
    pub view: &'a CanvasView,
    /// The badge being dragged: its list input and edge.
    pub reordering: &'a mut Option<(order::Input, EdgeId)>,
}

impl Badges<'_> {
    /// Numbered badges on the noodles into each list input fed by more than one. Dragging a badge
    /// onto another's place returns the `edge.reorder` that moves it there; middle- or right-
    /// dragging one pans the canvas, by the returned screen delta, as dragging a card does. Between cards
    /// too close for one it is only there under the pointer and while one of its input's is dragged.
    pub(super) fn show(
        self,
        ui: &egui::Ui,
        canvas: &Canvas,
        kinds: &nodecraft_nodes::Registry,
        curves: &[(EdgeId, [Pos2; 4], Modality)],
        viewport: Rect,
        t: &Tokens,
    ) -> (Option<(&'static str, serde_json::Value)>, Vec2) {
        let Badges { canvas_id, view, reordering } = self;
        let groups = order::ordered_inputs(canvas);
        if groups.is_empty() {
            *reordering = None;
            return (None, Vec2::ZERO);
        }
        if reordering.as_ref().is_some_and(|(input, edge)| !groups.get(input).is_some_and(|edges| edges.contains(edge))) {
            *reordering = None;
        }
        let mut pan = Vec2::ZERO;
        let by_edge: BTreeMap<EdgeId, (&[Pos2; 4], Modality)> = curves.iter().map(|(id, curve, modality)| (*id, (curve, *modality))).collect();
        let radius = t.body_size * 0.75;
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let painter = ui.painter_at(viewport);
        let mut command = None;
        for (input, edges) in &groups {
            let spots: Vec<(EdgeId, Pos2, Modality, f32)> = edges
                .iter()
                .filter_map(|id| {
                    let (curve, modality) = by_edge.get(id)?;
                    let (at, room) = spot(curve, view, viewport.min, radius, t);
                    Some((*id, at, *modality, room))
                })
                .collect();
            let moving = reordering.as_ref().is_some_and(|(moved, _)| moved == input);
            for (index, (id, at, modality, room)) in spots.iter().enumerate() {
                let rect = Rect::from_center_size(*at, Vec2::splat(room.clamp(LEAST, radius) * 2.0));
                if !viewport.intersects(rect) {
                    continue;
                }
                let response = ui.interact(rect, ui.id().with(("input_order", *id)), Sense::drag());
                let total = spots.len();
                let into = canvas.nodes().get(&input.0).map_or_else(String::new, |node| {
                    let descriptor = kinds.get(&node.kind).ok().map(|kind| kind.descriptor());
                    format!(" into {} of {}", input.1, crate::card::title(node, descriptor))
                });
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Input {} of {total}{into}, drag to reorder", index + 1))
                });
                if response.dragged_by(egui::PointerButton::Middle) || response.dragged_by(egui::PointerButton::Secondary) {
                    pan += response.drag_delta();
                }
                if response.drag_started_by(egui::PointerButton::Primary) {
                    *reordering = Some((input.clone(), *id));
                }
                let dragging = reordering.as_ref().is_some_and(|(i, e)| i == input && e == id);
                let centre = if dragging { pointer.unwrap_or(*at) } else { *at };
                if *room < radius && !moving && !dragging && !response.hovered() {
                    continue;
                }
                painter.circle(centre, radius, t.panel_fill, Stroke::new(t.port_stroke, t.wire(*modality)));
                painter.text(centre, egui::Align2::CENTER_CENTER, format!("{}", index + 1), FontId::proportional(radius * t.badge_text_ratio), t.text);
                if dragging && response.drag_stopped() {
                    *reordering = None;
                    // The badge whose place it was dropped nearest to.
                    let target = pointer.and_then(|p| spots.iter().enumerate().min_by(|a, b| a.1.1.distance(p).total_cmp(&b.1.1.distance(p))).map(|(i, _)| i));
                    if let Some(edges) = target.and_then(|target| order::moved(edges, *id, target)) {
                        command = Some(("edge.reorder", json!({"canvas": canvas_id, "to": {"node": input.0, "port": input.1}, "edges": edges})));
                    }
                }
            }
        }
        // A release the loop didn't see (the badge's own spot was off screen, after a wheel pan
        // or zoom mid-drag) still ends the drag.
        if !ui.input(|i| i.pointer.primary_down()) {
            *reordering = None;
        }
        (command, pan)
    }
}

/// The least a badge without room takes the pointer in, from its middle.
const LEAST: f32 = 2.0;

/// Where on `curve` a badge of this `radius` stands, on screen, and how much room there is round it before
/// it covers a dot at either end: near the input, or in the middle of a shorter wire.
fn spot(curve: &[Pos2; 4], view: &CanvasView, origin: Pos2, radius: f32, t: &Tokens) -> (Pos2, f32) {
    let [start, .., end] = curve.map(|point| view.to_screen(origin, point));
    let dot = (t.port_radius * view.zoom).max(t.port_min_radius);
    let at = |along: f32| {
        let at = view.to_screen(origin, noodle::point(curve, along));
        (at, at.distance(start).min(at.distance(end)) - dot)
    };
    let near = at(order::BADGE_AT);
    if near.1 >= radius { near } else { at(0.5) }
}
