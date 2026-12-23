//! The picture a running job sends of what it is making (a ComfyUI sampler's preview), shown
//! under its card. The card itself doesn't change: it keeps its size, its ports and the result
//! it has until the run records a new one. View state only.
use super::*;
use crate::preview::Preview;
use nodecraft_engine::run_jobs::PicturePreview;
use nodecraft_types::Blake3;

/// What a screen reader calls the picture, and its hover text.
pub(super) const LABEL: &str = "Preview of the running job";

#[derive(Default)]
pub(super) struct RunPictures {
    /// The last picture each card showed decoded, kept while the next one decodes.
    shown: BTreeMap<NodeId, Blake3>,
}

/// A picture to paint this frame, over the cards.
pub(super) struct Tile {
    node: NodeId,
    /// In world points.
    area: Rect,
    image: Preview,
}

impl RunPictures {
    /// Forgets every card `running` says has no picture any more.
    pub(super) fn keep(&mut self, running: impl Fn(NodeId) -> bool) {
        self.shown.retain(|node, _| running(*node));
    }

    /// The tile for `node`, whose card's status line ends at `below` in world points. Nothing
    /// until its first picture is decoded, and nothing for one that can't be.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn tile(
        &mut self,
        ctx: &egui::Context,
        previews: &mut crate::preview::Previews,
        node: NodeId,
        picture: &PicturePreview,
        below: Pos2,
        zoom: f32,
        t: &Tokens,
    ) -> Option<Tile> {
        let edge = t.card_width * zoom * ctx.pixels_per_point();
        let mut image = previews.request(ctx, picture.hash, edge, || Some(picture.bytes.to_vec()));
        if matches!(image, Preview::Ready { .. }) {
            self.shown.insert(node, picture.hash);
        } else {
            // Asked for again, so its texture isn't let go while it is the one on screen.
            image = previews.request(ctx, *self.shown.get(&node)?, edge, || None);
        }
        let Preview::Ready { source_size: [width, height], .. } = image else { return None };
        // In its own shape, as large as fits in its card's width and a card preview's height.
        let (width, height) = (width.max(1) as f32, height.max(1) as f32);
        let scale = (t.card_width / width).min(t.card_preview_height / height);
        let area = Rect::from_min_size(below, Vec2::new(width * scale, height * scale));
        Some(Tile { node, area, image })
    }
}

impl Tile {
    pub(super) fn paint(&self, ui: &egui::Ui, painter: &egui::Painter, view: &CanvasView, origin: Pos2, t: &Tokens) {
        let Preview::Ready { texture, .. } = self.image else { return };
        painter.rect_filled(self.area, t.card_radius, t.canvas_bg);
        let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        painter.add(egui::epaint::RectShape::filled(self.area, t.card_radius, egui::Color32::WHITE).with_texture(texture, whole));
        painter.rect_stroke(self.area, t.card_radius, egui::Stroke::new(t.handle_stroke, t.panel_stroke), egui::StrokeKind::Inside);
        let hover = ui.interact(view.rect_to_screen(origin, self.area), ui.id().with(("run_picture", self.node)), Sense::hover());
        hover.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, LABEL));
        hover.on_hover_text(LABEL);
    }
}
