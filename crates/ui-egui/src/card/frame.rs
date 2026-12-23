//! The card as an object: how far it reaches, its surface and the ports on its edges.
use super::*;

/// Pointer slop around a port, in screen points, so small dots stay easy to grab when zoomed out.
pub const PORT_HIT: f32 = 10.0;

/// The titles wired to each port, keyed by node, side and port name, in input order.
pub type PeerTitles = BTreeMap<(NodeId, Side, String), Vec<String>>;

/// What a card's ports read to name their connections (#1109).
#[derive(Clone, Copy)]
pub struct PortLinks<'a> {
    pub canvas: &'a nodecraft_graph::Canvas,
    pub kinds: &'a nodecraft_nodes::Registry,
    /// Built from the edges once per frame, the first time a port is named: only while
    /// AccessKit asks for names, so nothing is spent on it otherwise.
    pub peers: &'a std::cell::OnceCell<PeerTitles>,
}

impl PortLinks<'_> {
    /// A card's title as its own heading shows it.
    pub fn title(&self, node: &Node) -> String {
        title(node, self.kinds.get(&node.kind).ok().map(|kind| kind.descriptor()))
    }

    /// The titles of the cards wired to `port` of `node` on `side`, in input order for an input.
    pub fn peers(&self, node: NodeId, side: Side, port: &str) -> Vec<String> {
        let map = self.peers.get_or_init(|| {
            let mut edges: Vec<_> = self.canvas.edges().values().collect();
            edges.sort_by_key(|edge| edge.order);
            let mut map = PeerTitles::new();
            for edge in edges {
                let (Some(from), Some(to)) = (self.canvas.nodes().get(&edge.from.node), self.canvas.nodes().get(&edge.to.node)) else { continue };
                map.entry((to.id, Side::Input, edge.to.port.clone())).or_default().push(self.title(from));
                map.entry((from.id, Side::Output, edge.from.port.clone())).or_default().push(self.title(to));
            }
            map
        });
        map.get(&(node, side, port.to_owned())).cloned().unwrap_or_default()
    }
}

/// Positive distances outside the body, including the title and what is said beside it and
/// minimum screen-sized output handle. Called only with a validated canvas zoom.
pub fn outer_insets(t: &Tokens, zoom: f32, output: bool) -> (f32, f32, f32, f32) {
    let top = t.caps_size.max(t.title_min_screen_px / zoom) + t.label_gap + t.control_gap;
    let handle = if output { t.handle_radius.max(t.handle_min_screen_radius / zoom) + t.handle_stroke / (2.0 * zoom) } else { 0.0 };
    // The handle is centered on the right edge. Conservatively include its vertical extent.
    (0.0, top.max(handle), handle, handle)
}
pub fn cull_margin(t: &Tokens, zoom: f32) -> f32 {
    let (_, top, right, bottom) = outer_insets(t, zoom, true);
    top.max(right).max(bottom) * zoom
}

/// The whole card at its place `body`: the title row above it belongs to it where its body is drawn.
/// What is drawn round a card goes round this.
pub(crate) fn object(body: Rect, zoom: f32, t: &Tokens) -> Rect {
    if zoom >= BODY_MIN_ZOOM { Rect::from_min_max(body.min - Vec2::new(0.0, outer_insets(t, zoom, false).1), body.max) } else { body }
}

/// The title row of `object`. It reaches a little into the body, whose own margin is free there.
pub(super) fn head(object: Rect, body: Rect, t: &Tokens) -> Rect {
    Rect::from_min_max(object.min, Pos2::new(object.right(), body.top() + t.space_s))
}

/// What of `body` lies under the title row: where a mark on the card's side may begin.
pub(crate) fn under_head(body: Rect, zoom: f32, t: &Tokens) -> Rect {
    if zoom >= BODY_MIN_ZOOM { Rect::from_min_max(Pos2::new(body.left(), body.top() + t.space_s), body.max) } else { body }
}

/// Where a card's tag is marked: beside the tile in its title row, or in the corner of a card without one.
pub(crate) fn tag_marker(body: Rect, zoom: f32, t: &Tokens) -> Rect {
    if zoom >= BODY_MIN_ZOOM {
        let row = head(object(body, zoom, t), body, t);
        let size = Vec2::new(t.tag_marker_width, t.icon_small_size);
        return Rect::from_center_size(Pos2::new(row.left() + t.space_s / 2.0, row.center().y), size);
    }
    Rect::from_min_size(body.min + Vec2::splat(t.navigation_gap), Vec2::new(t.tag_marker_width, t.tag_row_height.min(body.height())))
}

/// The card as a solid object: its shadows, its ground, its title row and its edge.
pub(super) fn ground(ui: &egui::Ui, body: Rect, response: &egui::Response, zoom: f32, t: &Tokens) {
    let painter = ui.painter();
    let hairline = t.stroke_hairline / zoom;
    // Its outline shows as the pointer arrives, and stays while it is over what the card holds.
    let over = ui.is_enabled() && response.contains_pointer();
    let near = ui.ctx().animate_bool_with_time(response.id.with("near"), over, ui.style().animation_time);
    if zoom < BODY_MIN_ZOOM {
        let edge = Stroke::new(hairline, t.card_stroke.lerp_to_gamma(t.card_stroke_hover, near));
        painter.rect(body, t.card_radius, t.card_fill, edge, StrokeKind::Inside);
        return;
    }
    let object = object(body, zoom, t);
    let corners = egui::CornerRadius::same(t.card_radius);
    for shadow in t.shadow_card {
        painter.add(shadow.as_shape(object, corners));
    }
    painter.rect_filled(object, corners, t.card_fill);
    let mut head = head(object, body, t);
    let top = egui::CornerRadius { sw: 0, se: 0, ..corners };
    if !t.card_edge_round {
        // Light on the top edge: a line of it, which fades round the corners.
        painter.rect_filled(head, top, t.card_head.blend(t.card_edge));
        head.min.y += hairline;
    }
    painter.rect_filled(head, top, t.card_head);
    painter.hline(object.x_range(), head.bottom(), Stroke::new(hairline, t.hairline));
    let rest = if t.card_edge_round { t.card_edge } else { egui::Color32::TRANSPARENT };
    if t.card_edge_round || near > 0.0 {
        painter.rect_stroke(object, corners, Stroke::new(hairline, rest.lerp_to_gamma(t.card_stroke_hover, near)), StrokeKind::Inside);
    }
}

/// The rings round the card: the accent one of a selected card, which touches it, and the one that says
/// which card Enter acts on when focus came from the keyboard (#1108), which stands off.
pub(super) fn rings(ui: &egui::Ui, body: Rect, response: &egui::Response, selected: bool, zoom: f32, t: &Tokens) {
    let mut object = object(body, zoom, t);
    let mut radius = f32::from(t.card_radius);
    if selected {
        let width = t.selection_ring / zoom;
        ui.painter().rect_stroke(object, radius, Stroke::new(width, t.card_stroke_selected), StrokeKind::Outside);
        object = object.expand(width);
        radius += width;
    }
    crate::focus::ring_if_focused(ui, ui.painter(), response, object, radius, 1.0 / zoom, t);
}

/// The ports on the card's edges, always painted last. Too far out for a title row they are painted only
/// under the pointer or with the focus, though they take wires as ever.
#[allow(clippy::too_many_arguments)]
pub(super) fn ports(
    ui: &egui::Ui,
    rect: Rect,
    node: &Node,
    descriptor: Option<&NodeDescriptor>,
    inputs: &[nodecraft_graph::Port],
    links: Option<PortLinks<'_>>,
    zoom: f32,
    t: &Tokens,
) -> Vec<(Side, String, egui::Response)> {
    let mut ports = Vec::new();
    let hit = PORT_HIT / zoom;
    let shown = |r: &egui::Response| zoom >= BODY_MIN_ZOOM || r.contains_pointer() || r.has_focus() || r.dragged();
    for (index, port) in inputs.iter().enumerate() {
        let c = noodle::anchor(rect, Side::Input, index, inputs.len());
        let radius = t.port_radius.max(t.port_min_radius / zoom);
        let r = ui.interact(port_hit_rect(rect, c, radius + hit, index, inputs.len()), ui.id().with(("in", &port.name)), Sense::drag());
        if shown(&r) {
            ui.painter().circle(c, radius, t.card_fill, Stroke::new(t.port_stroke / zoom, t.wire(port.port_type.modality)));
        }
        r.widget_info(|| port_info(links, node, Side::Input, port, descriptor));
        if r.has_focus() {
            focus_ring(ui, c, radius, zoom, t);
        }
        let hint = if node.inputs.iter().any(|saved| saved == port) {
            port.name.clone()
        } else {
            format!("{}: connect to add the new inputs to this older card. Undo restores its saved inputs.", port.name)
        };
        ports.push((Side::Input, port.name.clone(), r.on_hover_text(hint)));
    }
    let radius = t.handle_radius.max(t.handle_min_screen_radius / zoom);
    for (index, port) in node.outputs.iter().enumerate() {
        let c = noodle::anchor(rect, Side::Output, index, node.outputs.len());
        let r = ui.interact(port_hit_rect(rect, c, radius + hit, index, node.outputs.len()), ui.id().with(("out", &port.name)), Sense::drag());
        if shown(&r) {
            ui.painter().circle(c, radius, t.handle_fill, Stroke::new(t.handle_stroke / zoom, t.wire(port.port_type.modality)));
            for axis in [Vec2::X, Vec2::Y] {
                let arm = axis * radius * 0.5;
                ui.painter().line_segment([c - arm, c + arm], Stroke::new(t.handle_stroke / zoom, t.handle_glyph));
            }
        }
        r.widget_info(|| port_info(links, node, Side::Output, port, descriptor));
        if r.has_focus() {
            focus_ring(ui, c, radius, zoom, t);
        }
        ports.push((Side::Output, port.name.clone(), r.on_hover_text(format!("Drag to connect {}", port.name))));
    }
    ports
}

/// The keyboard focus ring around a port (#1109), outside the drop ring's gap.
fn focus_ring(ui: &egui::Ui, center: Pos2, radius: f32, zoom: f32, t: &Tokens) {
    ui.painter().circle_stroke(center, radius + t.drop_ring_gap / zoom, Stroke::new(t.port_focus_width / zoom, t.accent));
}

/// A port's accessible name (#1109): "Image output of Generate 1", or "Prompt input of Text 2,
/// connected to Text 1". Ports are buttons: Enter or Space starts a keyboard connection.
fn port_info(links: Option<PortLinks<'_>>, node: &Node, side: Side, port: &nodecraft_graph::Port, descriptor: Option<&NodeDescriptor>) -> egui::WidgetInfo {
    let owner = title(node, descriptor);
    let peers = links.map(|links| links.peers(node.id, side, &port.name)).unwrap_or_default();
    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, noodle::port_label(side, port, &owner, &peers))
}

// At overview zoom, and for additive migration input previews, screen-sized hit targets can
// overlap several anchors. Keep the original x envelope and outer tails, but split neighboring
// y targets halfway between centers so a later registered port cannot steal an earlier one.
fn port_hit_rect(body: Rect, center: Pos2, reach: f32, index: usize, count: usize) -> Rect {
    let mut hit = Rect::from_center_size(center, Vec2::splat(reach) * 2.0);
    if count > 1 {
        let pitch = body.height() / count.saturating_add(1) as f32;
        if pitch.is_finite() && pitch > 0.0 {
            if index > 0 {
                hit.min.y = hit.min.y.max(center.y - pitch * 0.5);
            }
            if index.saturating_add(1) < count {
                hit.max.y = hit.max.y.min(center.y + pitch * 0.5);
            }
        }
    }
    hit
}
