//! What a card shows below [`BODY_MIN_ZOOM`](super::BODY_MIN_ZOOM), where its controls can't be read:
//! its picture, or else what kind of card it is and whether it has a result yet, with its name and an
//! icon for its state. Only the name and the icon take input: all else is the card's.
use crate::{preview::Preview, theme::Tokens};
use egui::{FontId, Pos2, Rect, Vec2};
use nodecraft_graph::Node;
use nodecraft_nodes::NodeDescriptor;

/// `text` on one line no wider than `width`, ending in an ellipsis when cut.
fn one_line(painter: &egui::Painter, text: &str, size: f32, width: f32, color: egui::Color32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    painter.layout_job(job)
}

/// How large a card's name is on screen where it has no title row.
pub(super) const NAME: f32 = 11.0;
/// Farther out than this there are no words, only pictures and colours.
pub(super) const NAME_MIN_ZOOM: f32 = 0.22;
/// The height of the name's row, on screen.
const NAME_ROW: f32 = 22.0;
/// How much of the type's colour is in the ground of a card that has no picture and no words.
const TINT: f32 = 0.4;

/// Where the name of `card` goes: along its bottom edge, and on a low card up to its `marks`.
pub(super) fn name_row(card: Rect, marks: usize, zoom: f32, t: &Tokens) -> Rect {
    let height = (NAME_ROW / zoom).min(card.height());
    let side = (t.space_s / zoom).min(card.width() * 0.1);
    let mut row = Rect::from_min_max(Pos2::new(card.left() + side, card.bottom() - height), Pos2::new(card.right() - side, card.bottom()));
    let signs = super::states::corner_size(marks, t) / zoom;
    if marks > 0 && signs.y > card.height() - height {
        row.max.x = (card.right() - signs.x).max(row.left());
    }
    row
}

/// Whether there is a picture for the name to lie on.
pub(super) fn on_picture(image: Option<&Preview>) -> bool {
    matches!(image, Some(Preview::Ready { .. }))
}

/// The part of a picture of `size` that fills `card`, as texture coordinates.
fn crop(card: Vec2, size: [u32; 2]) -> Rect {
    let (w, h) = (size[0].max(1) as f32, size[1].max(1) as f32);
    let scale = (card.x / w).max(card.y / h);
    let part = Vec2::new((card.x / (w * scale)).min(1.0), (card.y / (h * scale)).min(1.0));
    if part.is_finite() { Rect::from_center_size(Pos2::new(0.5, 0.5), part) } else { Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)) }
}

/// Darkens the foot of `card`, `tall` high, down to `ground`, within its round corners.
fn fade(painter: &egui::Painter, card: Rect, tall: f32, radius: f32, ground: egui::Color32) {
    let radius = radius.min(card.width() / 2.0).min(card.height() / 2.0);
    let top = (card.bottom() - tall).max(card.top());
    let solid = (card.bottom() - tall * 0.45).max(top);
    let mut mesh = egui::Mesh::default();
    let round = card.bottom() - radius;
    let mut rows = vec![top, solid];
    if round > solid {
        rows.push(round);
    }
    rows.extend((1..=6).map(|n| round + radius * (std::f32::consts::FRAC_PI_2 * n as f32 / 6.0).sin()).filter(|y| *y > solid));
    for (n, y) in rows.into_iter().enumerate() {
        let down = ((y - round) / radius.max(f32::MIN_POSITIVE)).clamp(0.0, 1.0);
        let inset = radius * (1.0 - (1.0 - down * down).max(0.0).sqrt());
        let color = if y <= top { egui::Color32::TRANSPARENT } else { ground };
        mesh.colored_vertex(Pos2::new(card.left() + inset, y), color);
        mesh.colored_vertex(Pos2::new(card.right() - inset, y), color);
        if let Some(first) = u32::try_from(n).ok().and_then(|n| n.checked_sub(1)).map(|n| n * 2) {
            mesh.add_triangle(first, first + 1, first + 2);
            mesh.add_triangle(first + 1, first + 2, first + 3);
        }
    }
    painter.add(mesh);
}

/// The card's picture, all over it, or else what kind of card it is and whether it has a result yet.
/// The caller writes the name in [`name_row`].
#[allow(clippy::too_many_arguments)]
pub(super) fn show(
    ui: &mut egui::Ui,
    card: Rect,
    node: &Node,
    descriptor: Option<&NodeDescriptor>,
    image: Option<&Preview>,
    bypassed: bool,
    marks: usize,
    zoom: f32,
    t: &Tokens,
) {
    let named = zoom >= NAME_MIN_ZOOM;
    let painter = ui.painter().with_clip_rect(card.intersect(ui.clip_rect()));
    // One still decoding, or that can't be shown, leaves the kind; its message needs reading size.
    if let Some(Preview::Ready { texture, size, mean, developed, .. }) = image {
        if *developed < 1.0 && !bypassed {
            painter.rect_filled(card, t.card_radius, *mean);
        }
        let faint = if bypassed { t.bypass_picture } else { 1.0 };
        let shape = egui::epaint::RectShape::filled(card, t.card_radius, egui::Color32::WHITE.gamma_multiply(faint * developed));
        painter.add(shape.with_texture(*texture, crop(card.size(), *size)));
        if !bypassed {
            // A picture of the canvas's colour still ends somewhere.
            painter.rect_stroke(card, t.card_radius, egui::Stroke::new(t.stroke_hairline / zoom, t.card_edge), egui::StrokeKind::Inside);
        }
        if named {
            fade(&painter, card, (NAME_ROW * 2.0 / zoom).min(card.height()), f32::from(t.card_radius), t.chip_fill);
        }
        return;
    }
    let made = descriptor.and_then(|d| d.outputs.first()).map(|port| port.port_type.modality);
    let color = made.map_or(t.text_muted, |made| t.wire(made));
    if !named {
        if !bypassed {
            painter.rect_filled(card, t.card_radius, t.card_fill.lerp_to_gamma(color, TINT));
        }
        return;
    }
    let inner = Rect::from_min_max(card.min, Pos2::new(card.right(), name_row(card, 0, zoom, t).top())).shrink(t.space_xs / zoom);
    if !inner.is_positive() {
        return;
    }
    let size = NAME / zoom;
    let gap = t.space_xs / zoom;
    let mut lines = Vec::new();
    // Narrower than a few letters, text would be all ellipsis.
    if inner.width() >= size * 4.0 {
        let kind = descriptor.map_or("Unknown node", |d| d.label.as_str());
        // Its name says it already where nobody has given it another.
        if super::title::title(node, descriptor) != kind {
            lines.push(one_line(&painter, kind, size, inner.width(), t.text_muted));
        }
        if let Some(state) = super::states::state(node, descriptor) {
            lines.push(one_line(&painter, state, size, inner.width(), t.text_muted));
        }
    }
    let side = t.icon_large_size.max(t.icon_size / zoom).min(inner.height());
    // Never so small that it is only a speck.
    let mut sign = side >= t.icon_small_size / zoom;
    let height = |lines: &[std::sync::Arc<egui::Galley>], sign: bool| lines.iter().fold(if sign { side } else { -gap }, |sum, line| sum + gap + line.size().y);
    // On a low card the sign goes first, then whether there is a result.
    while height(&lines, sign) > inner.height() {
        if sign && !lines.is_empty() {
            sign = false;
        } else if lines.pop().is_none() {
            break;
        }
    }
    let mut y = inner.center().y - height(&lines, sign) * 0.5;
    // Nothing is written under the icons of its state, which stand in the corner.
    let signs = if marks > 0 { super::states::corner_size(marks, t) / zoom } else { Vec2::ZERO };
    let corner = Rect::from_min_max(Pos2::new(card.right() - signs.x, card.top()), Pos2::new(card.right(), card.top() + signs.y));
    if sign {
        let place = Rect::from_center_size(Pos2::new(inner.center().x, y + side / 2.0), Vec2::splat(side));
        if !place.intersects(corner) {
            super::title::sign(node, descriptor).paint(ui.ctx(), &painter, place, color, t);
        }
        y += side + gap;
    }
    for line in lines {
        let height = line.size().y;
        let place = Rect::from_min_size(Pos2::new(inner.center().x - line.size().x * 0.5, y), line.size());
        if !place.intersects(corner) {
            painter.galley(place.min, line, t.text_muted);
        }
        y += height + gap;
    }
}

/// What the card's state is, over all the rest: how far a run is along the top edge, and an icon in the
/// corner. Farther out, an outline says that something is wrong. `picture`: the card shows one. A bypassed card says that in the
/// corner too.
pub(super) fn state(
    ui: &egui::Ui,
    card: Rect,
    (picture, bypassed): (bool, bool),
    status: &super::states::Status,
    zoom: f32,
    intents: &mut Vec<super::Intent>,
    t: &Tokens,
) {
    if let Some(share) = status.going.as_ref().and_then(|going| going.share).filter(|share| share.is_finite()) {
        let track = Rect::from_min_size(card.min, Vec2::new(card.width(), 3.0 / zoom));
        let (ground, ink) = if picture { (t.chip_fill, t.chip_text) } else { (t.control_stroke, t.accent) };
        let done = track.with_max_x(track.left() + track.width() * share.clamp(0.0, 1.0));
        // A strip of the card itself, so that it keeps to its round corners.
        for (part, color) in [(track, ground), (done, ink)] {
            ui.painter().with_clip_rect(part.intersect(ui.clip_rect())).rect_filled(card, t.card_radius, color);
        }
    }
    if zoom >= NAME_MIN_ZOOM {
        let beside = super::states::corner(ui, card, picture, status, zoom, intents, t);
        if let Some(place) = beside.filter(|_| bypassed) {
            // The card's name says it to a screen reader.
            ui.painter().circle_filled(place.center(), place.width() / 2.0, if picture { t.chip_fill } else { t.control_fill });
            let color = if picture { t.chip_text } else { t.text };
            crate::icons::Icon::Bypass.paint(ui.ctx(), ui.painter(), Rect::from_center_size(place.center(), place.size() * 0.6), color, t);
        }
        return;
    }
    if let Some(color) = status.marks.iter().find_map(|mark| mark.kind.outline(t)) {
        ui.painter().rect_stroke(card, t.card_radius, egui::Stroke::new(t.selection_ring / zoom, color), egui::StrokeKind::Inside);
    }
    // A screen reader hears them all the same.
    for mark in &status.marks {
        let response =
            ui.interact(Rect::from_min_size(card.min, Vec2::ZERO), ui.id().with(("state", std::mem::discriminant(&mark.kind))), egui::Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, mark.said.as_ref()));
    }
}
