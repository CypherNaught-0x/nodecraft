//! The current: while a card's job runs, light runs along the wires into it. It moves by a timer, no
//! faster than the window follows a running job anyway, and only where somebody can see it.
use super::*;
use crate::card::states::{Kind, Status};

/// Between two of its frames, in seconds.
const TICK: f64 = 0.05;
/// The lines it is made of, which end together: how long each is, and how strong.
const TRAIL: [(f32, f32); 3] = [(46.0, 0.3), (30.0, 0.55), (14.0, 1.0)];
/// The least way it goes before it starts again, so that it doesn't flicker along a short wire.
const LEAST: f32 = 240.0;

/// This frame's.
pub(super) struct Current {
    /// Close enough that a card shows more than its poster, which says by itself how far it is.
    near: bool,
    /// The cards in sight whose job runs.
    cards: BTreeSet<NodeId>,
    /// The time, if it moves at all.
    now: Option<f64>,
    moved: bool,
}

impl Current {
    pub(super) fn new(ctx: &egui::Context, zoom: f32) -> Self {
        // Unknown counts as in sight: few systems say it when other windows cover this one.
        let hidden = ctx.input(|i| i.viewport().visible()) == Some(false);
        // What is asked in front of the canvas, or edited over all of it, has the eye for itself.
        let behind = ctx.memory(|memory| memory.top_modal_layer()).is_some();
        let moves = !hidden && !behind && !theme::reduced_motion(ctx);
        let now = moves.then(|| ctx.input(|i| i.time)).filter(|now| now.is_finite());
        Self { near: zoom >= card::BODY_MIN_ZOOM, cards: BTreeSet::new(), now, moved: false }
    }

    /// Notes that `node`'s card is in sight and says `status`.
    pub(super) fn note(&mut self, node: NodeId, status: &Status) {
        if self.near && status.marks.iter().any(|mark| matches!(mark.kind, Kind::Running(_))) {
            self.cards.insert(node);
        }
    }

    /// Whether `edge` leads to a card that runs.
    pub(super) fn feeds(&self, edge: Option<&nodecraft_graph::Edge>) -> bool {
        edge.is_some_and(|edge| self.cards.contains(&edge.to.node))
    }

    /// Whether light moves along the wires, or they are only brighter.
    pub(super) fn moves(&self) -> bool {
        self.now.is_some()
    }

    /// Draws the light on a wire that feeds one, whose `points` are on screen, if any of it is in `view`:
    /// a short trail that runs, or a thin line all along it where nothing moves.
    pub(super) fn paint(&mut self, painter: &egui::Painter, points: &[Pos2; 4], view: Rect, t: &Tokens) {
        if !noodle::touches(points, view) {
            return;
        }
        let Some(now) = self.now else {
            let core = egui::Stroke::new(t.stroke_hairline, t.current);
            painter.add(egui::epaint::CubicBezierShape::from_points_stroke(*points, false, egui::Color32::TRANSPARENT, core));
            return;
        };
        self.moved = true;
        let wire = noodle::Measured::of(points);
        let longest = TRAIL.iter().map(|(length, _)| *length).fold(0.0, f32::max);
        // It runs out into the card before the next one sets off.
        let round = (wire.length() + longest).max(LEAST);
        if !round.is_finite() {
            return;
        }
        let head = (now * f64::from(t.current_speed)).rem_euclid(f64::from(round)) as f32;
        for (length, strength) in TRAIL {
            let line = wire.between(head - length, head);
            if line.len() > 1 {
                painter.add(egui::Shape::line(line, egui::Stroke::new(t.wire_width_hover, t.current.gamma_multiply(strength))));
            }
        }
    }

    /// Asks for its next frame, while there is anything to move.
    pub(super) fn go_on(self, ctx: &egui::Context) {
        if self.moved {
            // egui wakes a frame early: ask for one later, so that this stays a timer.
            let frame = f64::from(ctx.input(|i| i.predicted_dt));
            let frame = if frame.is_finite() { frame.clamp(0.0, 1.0) } else { 0.0 };
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(TICK + frame));
        }
    }
}
