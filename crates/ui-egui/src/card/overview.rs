//! What a card's body shows below [`BODY_MIN_ZOOM`](super::BODY_MIN_ZOOM), where its controls
//! can't be read: a thumbnail of its image, or else what kind of card it is, and whether it has a
//! result yet. Nothing here takes input: clicks and drags stay the card's.
use crate::{preview::Preview, theme::Tokens};
use egui::{Align, FontId, Pos2, Rect, Vec2};
use nodecraft_graph::Node;
use nodecraft_nodes::{Category, NodeDescriptor};

/// What a card that makes a result says while it has none, and once it has one. It may have run
/// all the same, and failed or been stopped: the status under the card says so.
pub const NO_RESULT: &str = "No result yet";
pub const HAS_RESULT: &str = "Has a result";

/// The font size, in world points, of text that is `size` at 100% and never smaller than the
/// card titles' least size on screen.
pub fn text_size(size: f32, zoom: f32, t: &Tokens) -> f32 {
    let least = t.title_min_screen_px / zoom;
    if least.is_finite() { size.max(least) } else { size }
}

/// A one-line galley no wider than `width`, ending in an ellipsis when cut.
pub fn one_line(painter: &egui::Painter, text: &str, size: f32, width: f32, color: egui::Color32) -> std::sync::Arc<egui::Galley> {
    wrapped(painter, text, size, width, 1, color)
}

fn wrapped(painter: &egui::Painter, text: &str, size: f32, width: f32, rows: usize, color: egui::Color32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), FontId::proportional(size), color, width);
    job.wrap = egui::text::TextWrapping { max_width: width.max(0.0), max_rows: rows, break_anywhere: rows == 1, overflow_character: Some('…') };
    job.halign = if rows == 1 { Align::Min } else { Align::Center };
    painter.layout_job(job)
}

/// Whether a card that makes something has made it; `None` for a source, a note and the like.
pub(super) fn state(node: &Node, descriptor: Option<&NodeDescriptor>) -> Option<&'static str> {
    let makes = node.kind == nodecraft_nodes::technique::ID || descriptor.is_some_and(|d| matches!(d.category, Category::Generation | Category::Action));
    makes.then_some(if node.active.is_some() { HAS_RESULT } else { NO_RESULT })
}

pub(super) fn show(ui: &egui::Ui, card: Rect, node: &Node, descriptor: Option<&NodeDescriptor>, image: Option<&Preview>, zoom: f32, t: &Tokens) {
    let inner = card.shrink(t.card_padding);
    if !inner.is_positive() {
        return;
    }
    let painter = ui.painter().with_clip_rect(card.intersect(ui.clip_rect()));
    // One still decoding, or that can't be shown, leaves the kind; its message needs reading size.
    if let Some(Preview::Ready { texture, size, .. }) = image {
        let (w, h) = (size[0].max(1) as f32, size[1].max(1) as f32);
        let scale = (inner.width() / w).min(inner.height() / h);
        let fitted = Rect::from_center_size(inner.center(), Vec2::new(w * scale, h * scale));
        painter.image(*texture, fitted, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
        return;
    }
    // The bar in the colour of what the card makes still reads where no text fits.
    let bar = Vec2::new((inner.width() * 0.3).max(t.control_gap / zoom), (t.tag_marker_width / zoom).min(inner.height() * 0.25));
    let color = descriptor.and_then(|d| d.outputs.first()).map_or(t.text_muted, |port| t.wire(port.port_type.modality));
    let size = text_size(t.body_size, zoom, t);
    // Narrower than a few letters, text would be all ellipsis.
    let readable = inner.width() >= size * 4.0;
    let mut lines = Vec::new();
    let gap = t.control_gap.max(t.control_gap * 0.5 / zoom);
    if readable {
        let kind = descriptor.map_or("Unknown node", |d| d.label.as_str());
        lines.push(wrapped(&painter, kind, size, inner.width(), 2, t.text));
        if let Some(state) = state(node, descriptor) {
            lines.push(wrapped(&painter, state, size, inner.width(), 1, t.text_muted));
        }
    }
    let height = |lines: &[std::sync::Arc<egui::Galley>]| lines.iter().fold(bar.y, |sum, line| sum + gap + line.size().y);
    // The state goes first where a short card has no room for both.
    while height(&lines) > inner.height() && lines.pop().is_some() {}
    let mut y = inner.center().y - height(&lines) * 0.5;
    painter.rect_filled(Rect::from_min_size(Pos2::new(inner.center().x - bar.x * 0.5, y), bar), bar.y * 0.5, color);
    y += bar.y;
    for line in lines {
        y += gap;
        // A centred galley's origin is its middle; a single line's is its left end.
        let x = if line.job.halign == Align::Center { inner.center().x } else { inner.center().x - line.size().x * 0.5 };
        let height = line.size().y;
        painter.galley(Pos2::new(x, y), line, t.text);
        y += height;
    }
}
