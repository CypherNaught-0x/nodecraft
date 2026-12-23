//! Lightweight actual-instance geometry and the view-only navigation overlay.
use crate::{
    canvas::{CanvasView, valid_rect},
    card,
    selection::Selection,
    theme::{ThemeKind, Tokens},
};
use egui::{Pos2, Rect, Vec2};
use nodecraft_engine::Session;
use nodecraft_graph::{Canvas, CardLayout};
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId, ProjectId};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

// A private host resource, never serialized. Retaining its Arc in the cache keeps
// the previous allocation alive, so a replacement Session cannot reuse its identity.
pub(crate) struct SessionIdentity;
#[derive(Default)]
pub struct Geometry {
    key: Option<(ProjectId, CanvasId, u64, ThemeKind, CardLayout)>,
    session_identity: Option<Arc<SessionIdentity>>,
    generation_definition: Option<[u8; 32]>,
    pub rects: BTreeMap<NodeId, Rect>,
    /// Checked instance sizes for layout (two scalars), excluding navigation placeholders.
    pub sizes: BTreeMap<NodeId, Vec2>,
    /// Checked instance labels: at most256bytes per actual node; no descriptor bodies retained.
    pub labels: BTreeMap<NodeId, String>,
    pub error: bool,
    /// Measured for these card heights rather than the canvas's own.
    pub heights: Option<CardLayout>,
    #[cfg(test)]
    validations: usize,
}
impl Geometry {
    pub(crate) fn identity(session: &mut Session) -> Arc<SessionIdentity> {
        let identity = session.swap_resource::<Arc<SessionIdentity>>(None).unwrap_or_else(|| Arc::new(SessionIdentity));
        session.swap_resource(Some(Arc::clone(&identity)));
        identity
    }
    pub fn refresh(&mut self, session: &mut Session, canvas: CanvasId, theme: ThemeKind) {
        let identity = Self::identity(session);
        let generation_definition = crate::app::admission::definition_snapshot(session);
        let document = session.document();
        let Some(scene) = document.canvases().get(&canvas) else {
            self.rects.clear();
            self.sizes.clear();
            self.labels.clear();
            self.key = None;
            self.error = true;
            return;
        };
        let heights = self.heights.unwrap_or(scene.card_layout());
        let key = (document.id(), canvas, session.revision(), theme, heights);
        if self.key == Some(key)
            && self.generation_definition == generation_definition
            && self.session_identity.as_ref().is_some_and(|previous| Arc::ptr_eq(previous, &identity))
        {
            return;
        }
        self.key = Some(key);
        self.generation_definition = generation_definition;
        self.session_identity = Some(identity);
        self.rects.clear();
        self.sizes.clear();
        self.labels.clear();
        self.error = false;
        let mut validated = ValidatedDescriptors::default();
        let wires = card::Wires::of(scene);
        for node in scene.nodes().values() {
            match instance_info(session, (scene, &wires, heights), node, theme.tokens(), &mut validated) {
                Ok((rect, size, label)) => {
                    if let Some(size) = size {
                        self.sizes.insert(node.id, size);
                    }
                    self.rects.insert(node.id, rect);
                    self.labels.insert(node.id, label);
                }
                Err(_) => {
                    self.error = true;
                    self.labels.insert(node.id, if crate::search::fallback_label(node) { "Unknown node".to_owned() } else { String::new() });
                }
            }
        }
        #[cfg(test)]
        {
            self.validations = validated.validations;
        }
    }
    pub fn bounds(&self, selection: Option<&Selection>, t: &Tokens) -> Option<Rect> {
        if self.error && selection.is_none() {
            return None;
        }
        if let Some(selection) = selection
            && (selection.is_empty() || selection.nodes().iter().any(|id| !self.rects.contains_key(id)))
        {
            return None;
        }
        self.rects.iter().filter(|(id, _)| selection.is_none_or(|s| s.contains(**id))).map(|(_, rect)| decorated(*rect, t)).reduce(|a, b| a.union(b))
    }
}
// References returned as Borrowed live in the immutably borrowed registry for this refresh.
// Owned descriptors may reuse allocations and therefore never enter this identity set.
#[derive(Default)]
struct ValidatedDescriptors<'a> {
    borrowed: BTreeMap<*const nodecraft_nodes::NodeDescriptor, (usize, nodecraft_types::ValidatedParamSchema<'a>)>,
    #[cfg(test)]
    validations: usize,
}
fn instance_info<'a>(
    session: &'a Session,
    (canvas, wires, heights): (&Canvas, &card::Wires<'_>, CardLayout),
    node: &nodecraft_graph::Node,
    t: &Tokens,
    validated: &mut ValidatedDescriptors<'a>,
) -> Result<(Rect, Option<Vec2>, String), Error> {
    node.validate_payload()?;
    let size_of = |descriptor: Option<&nodecraft_nodes::NodeDescriptor>, roles: Option<&card::Roles>, visible: Option<&BTreeSet<String>>| {
        card::size(node, &card::Basis::on(Some(canvas), Some(wires), node, descriptor, roles, visible).laid_out(heights), t)
    };
    // Match painting's bounded placeholder on every schema-resolution/admission failure.
    let placeholder = || {
        let rect = card::place(node.pos, size_of(None, None, None), t);
        if valid_rect(rect) {
            Ok((rect, None, if crate::search::fallback_label(node) { "Unknown node".to_owned() } else { String::new() }))
        } else {
            Err(Error::new(ErrorKind::InvalidInput, "node placeholder geometry is unavailable"))
        }
    };
    let Ok(kind) = session.kinds().get(&node.kind) else {
        return placeholder();
    };
    if nodecraft_nodes::generation::is_generation(&node.kind) {
        // The model-owned conditions and current definition binding are the same
        // authority used by painting and marquee admission, including placeholders.
        let Some(admitted) = crate::app::admission::admit_uncached(session, node) else { return placeholder() };
        let descriptor = admitted.descriptor;
        let size = size_of(Some(&descriptor), Some(&admitted.roles), Some(&admitted.visible));
        let rect = card::place(node.pos, size, t);
        if !valid_rect(rect) {
            return Err(Error::new(ErrorKind::InvalidInput, "node geometry is unavailable"));
        }
        return Ok((rect, Some(size), if crate::search::fallback_label(node) { descriptor.label.clone() } else { String::new() }));
    }
    let Ok(descriptor) = kind.instance(node) else {
        return placeholder();
    };
    if node.kind != descriptor.id || descriptor.id != kind.descriptor().id || node.inputs != descriptor.inputs || node.outputs != descriptor.outputs {
        return placeholder();
    }
    let admit = |bytes: usize, schema: &nodecraft_types::ValidatedParamSchema<'_>| {
        let Ok(resolved) = schema.resolve_borrowed(&node.params, false) else {
            return None;
        };
        let overhead = resolved.visible.iter().fold(256usize, |total, name| total.saturating_add(name.len().saturating_add(96)));
        (bytes.saturating_add(overhead) <= crate::app::MAX_SCHEMA_CACHE_BYTES).then_some(resolved.visible)
    };
    let shown = match &descriptor {
        Cow::Borrowed(value) => {
            let identity = std::ptr::from_ref(*value);
            if let std::collections::btree_map::Entry::Vacant(entry) = validated.borrowed.entry(identity) {
                if value.validate().is_err() {
                    return placeholder();
                }
                let (Some(bytes), Ok(schema)) = (crate::app::descriptor_bytes(value), value.params.validated()) else {
                    return placeholder();
                };
                entry.insert((bytes, schema));
                #[cfg(test)]
                {
                    validated.validations += 1;
                }
            }
            let Some((bytes, schema)) = validated.borrowed.get(&identity) else {
                return placeholder();
            };
            admit(*bytes, schema)
        }
        Cow::Owned(value) => {
            if value.validate().is_err() {
                return placeholder();
            }
            let (Some(bytes), Ok(schema)) = (crate::app::descriptor_bytes(value), value.params.validated()) else {
                return placeholder();
            };
            #[cfg(test)]
            {
                validated.validations += 1;
            }
            admit(bytes, &schema)
        }
    };
    let Some(shown) = shown else {
        return placeholder();
    };
    let size = size_of(Some(&descriptor), None, Some(&shown));
    let rect = card::place(node.pos, size, t);
    if !valid_rect(rect) {
        return Err(Error::new(ErrorKind::InvalidInput, "node geometry is unavailable"));
    }
    Ok((rect, Some(size), if crate::search::fallback_label(node) { descriptor.label.clone() } else { String::new() }))
}
#[cfg(test)]
fn instance_rect<'a>(session: &'a Session, node: &nodecraft_graph::Node, t: &Tokens, validated: &mut ValidatedDescriptors<'a>) -> Result<Rect, Error> {
    let canvas = Canvas::new(CanvasId::from_bytes([1; 16]), "Canvas");
    instance_info(session, (&canvas, &card::Wires::of(&canvas), CardLayout::Compact), node, t, validated).map(|(rect, _, _)| rect)
}
/// The card with its handles at ordinary zoom. Additional screen padding in fit accounts for their
/// least size on screen at low zoom.
pub fn decorated(rect: Rect, t: &Tokens) -> Rect {
    rect.expand(t.handle_radius)
}
#[derive(Clone, Copy, Debug)]
pub struct Mapping {
    pub domain: Rect,
    pub screen: Rect,
}
impl Mapping {
    pub fn new(domain: Rect, screen: Rect) -> Option<Self> {
        if !valid_rect(domain) || !valid_rect(screen) || screen.width() <= 0.0 || screen.height() <= 0.0 {
            return None;
        }
        let domain = if domain.width() < 1.0 || domain.height() < 1.0 { domain.expand(1.0) } else { domain };
        Some(Self { domain, screen })
    }
    fn scale(&self) -> f64 {
        (f64::from(self.screen.width()) / (f64::from(self.domain.max.x) - f64::from(self.domain.min.x)).max(1.0))
            .min(f64::from(self.screen.height()) / (f64::from(self.domain.max.y) - f64::from(self.domain.min.y)).max(1.0))
    }
    pub fn point(&self, world: Pos2) -> Pos2 {
        let scale = self.scale();
        let c = ((f64::from(self.domain.min.x) + f64::from(self.domain.max.x)) * 0.5, (f64::from(self.domain.min.y) + f64::from(self.domain.max.y)) * 0.5);
        let mid = self.screen.center();
        Pos2::new((f64::from(mid.x) + (f64::from(world.x) - c.0) * scale) as f32, (f64::from(mid.y) + (f64::from(world.y) - c.1) * scale) as f32)
    }
    pub fn world(&self, pointer: Pos2) -> (f64, f64) {
        let pointer = pointer.clamp(self.screen.min, self.screen.max);
        let c = ((f64::from(self.domain.min.x) + f64::from(self.domain.max.x)) * 0.5, (f64::from(self.domain.min.y) + f64::from(self.domain.max.y)) * 0.5);
        let mid = self.screen.center();
        let scale = self.scale();
        (c.0 + (f64::from(pointer.x) - f64::from(mid.x)) / scale, c.1 + (f64::from(pointer.y) - f64::from(mid.y)) / scale)
    }
    pub fn rect(&self, world: Rect) -> Rect {
        Rect::from_min_max(self.point(world.min), self.point(world.max))
    }
}
#[derive(Clone, Copy)]
pub struct Layout {
    pub overlay: Rect,
    /// Empty when the map is hidden, by the person or because the canvas is too small for it.
    pub map: Rect,
    pub toolbar: Rect,
    /// The map is drawn: the person shows it and the canvas is big enough (#1115).
    pub map_shown: bool,
}
/// The navigation panel at the canvas's bottom right (#1115): `navigation_fraction` of the canvas
/// width between `navigation_min_width` and `navigation_width`, never wider than the canvas. The
/// map keeps the default panel's shape and hides below `minimap_hide_width` × `minimap_hide_height`.
pub fn layout(viewport: Rect, visible: bool, t: &Tokens) -> Layout {
    let room = (viewport.width() - 2.0 * t.navigation_margin).max(1.0);
    let scaled = (viewport.width() * t.navigation_fraction).clamp(t.navigation_min_width.min(t.navigation_width), t.navigation_width);
    let width = if scaled.is_finite() { scaled.min(room) } else { room.min(t.navigation_width) };
    let fits = viewport.width() >= t.minimap_hide_width && viewport.height() >= t.minimap_hide_height;
    let map_shown = visible && fits;
    let map_height = if map_shown {
        let shaped = if t.navigation_width > 0.0 { t.minimap_height * width / t.navigation_width } else { t.minimap_height };
        shaped.min(t.minimap_height).min((viewport.height() - t.navigation_toolbar_height - 2.0 * t.navigation_margin - t.navigation_gap).max(1.0))
    } else {
        0.0
    };
    let height = t.navigation_toolbar_height + if map_shown { map_height + t.navigation_gap } else { 0.0 };
    let overlay = Rect::from_min_size(viewport.max - Vec2::new(width + t.navigation_margin, height + t.navigation_margin), Vec2::new(width, height));
    let toolbar = Rect::from_min_size(Pos2::new(overlay.min.x, overlay.max.y - t.navigation_toolbar_height), Vec2::new(width, t.navigation_toolbar_height));
    Layout { overlay, map: Rect::from_min_size(overlay.min, Vec2::new(width, map_height)), toolbar, map_shown }
}
/// Splits the toolbar between buttons whose labels measure `labels` wide: each gets its label
/// and an equal share of what is left, so a narrow panel still shows every label whole (#1115).
pub fn toolbar_cells(toolbar: Rect, labels: &[f32]) -> Vec<Rect> {
    let count = labels.len().max(1) as f32;
    let total: f32 = labels.iter().map(|w| w.max(0.0)).sum();
    let spare = ((toolbar.width() - total) / count).max(0.0);
    let squeeze = if total > toolbar.width() && total > 0.0 { toolbar.width() / total } else { 1.0 };
    let mut left = toolbar.left();
    labels
        .iter()
        .map(|label| {
            let width = label.max(0.0) * squeeze + spare;
            let cell = Rect::from_min_size(Pos2::new(left, toolbar.top()), Vec2::new(width, toolbar.height()));
            left += width;
            cell
        })
        .collect()
}
pub struct Navigation {
    pub visible: bool,
    /// An open panel has the room of the map and its row this frame, so neither is drawn.
    pub covered: bool,
    pub geometry: Geometry,
    /// The same for the other card heights, while tidying up would change them.
    pub tidied: Geometry,
    pub drag: Option<Mapping>,
    pub pointer_owned: bool,
}
impl Default for Navigation {
    fn default() -> Self {
        Self { visible: true, covered: false, geometry: Geometry::default(), tidied: Geometry::default(), drag: None, pointer_owned: false }
    }
}
pub struct OverlayInput<'a> {
    pub view: CanvasView,
    pub viewport: Rect,
    pub selection: &'a Selection,
    pub all_enabled: bool,
    pub selection_enabled: bool,
    pub toggle_enabled: bool,
    pub pan_enabled: bool,
    /// A live app freezes fresh-press admission before clipboard/quick-add; isolated overlays use None.
    pub press_admitted: Option<bool>,
    pub preview: Option<(NodeId, Vec2)>,
    /// Cards in collapsed fields, which the canvas doesn't draw, and those fields' header rects.
    pub hidden: &'a BTreeSet<NodeId>,
    pub collapsed: &'a [Rect],
    pub canvas_gesture: bool,
    pub tokens: &'a Tokens,
}
impl Navigation {
    pub fn usable(&self, viewport: Rect, t: &Tokens) -> Rect {
        let top = layout(viewport, self.visible, t).overlay.top();
        Rect::from_min_max(viewport.min, Pos2::new(viewport.max.x, top - t.navigation_gap))
    }
    /// Shared with early canvas-key admission: a fresh map press owns the whole frame,
    /// even when a key event precedes that press in the platform's event list.
    pub(crate) fn press_pending(&self, ctx: &egui::Context, viewport: Rect, pan_enabled: bool, t: &Tokens) -> bool {
        self.visible
            && !self.covered
            && pan_enabled
            && self.drag.is_none()
            // A question or a full-window editor lies over the map and takes the press itself.
            && ctx.memory(|m| m.top_modal_layer()).is_none()
            && ctx.input(|i| {
                // A batch may include movement after the press. The first primary
                // press owns this frame; later presses cannot transfer that ownership.
                i.events
                    .iter()
                    .find_map(|event| match event {
                        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, .. } => Some(*pos),
                        _ => None,
                    })
                    .is_some_and(|pos| {
                        let layout = layout(viewport, self.visible, t);
                        layout.map_shown && layout.map.contains(pos)
                    })
            })
    }
    /// What the minimap draws, in world space: each card the canvas draws (moved by a card drag's
    /// `preview`) and each collapsed field's header (`None`), matching the canvas.
    pub fn shapes(&self, preview: Option<(NodeId, Vec2)>, hidden: &BTreeSet<NodeId>, collapsed: &[Rect]) -> Vec<(Option<NodeId>, Rect)> {
        let cards = self.geometry.rects.iter().filter(|(id, _)| !hidden.contains(id)).map(|(id, body)| {
            let body = match preview {
                Some((moving, delta)) if moving == *id => body.translate(delta),
                _ => *body,
            };
            (Some(*id), body)
        });
        collapsed.iter().map(|header| (None, *header)).chain(cards).collect()
    }
    pub fn show(&mut self, ui: &mut egui::Ui, input: OverlayInput<'_>) -> (bool, Vec<(&'static str, Value)>) {
        let OverlayInput {
            view,
            viewport,
            selection,
            all_enabled,
            selection_enabled,
            toggle_enabled,
            pan_enabled,
            press_admitted,
            preview,
            hidden,
            collapsed,
            canvas_gesture,
            tokens: t,
        } = input;
        let layout = layout(viewport, self.visible, t);
        let mut actions = Vec::new();
        let visible = view.visible_world(viewport);
        let shapes = self.shapes(preview, hidden, collapsed);
        let node_bounds = if self.geometry.error { None } else { shapes.iter().map(|(_, rect)| decorated(*rect, t)).reduce(|a, b| a.union(b)) };
        let domain = node_bounds.map_or(visible, |nodes| if valid_rect(visible) { nodes.union(visible) } else { nodes });
        let mapping = self.drag.or_else(|| if layout.map_shown { Mapping::new(domain, layout.map.shrink(t.navigation_gap)) } else { None });
        let pointer = ui.input(|i| i.pointer.interact_pos());
        if self.drag.is_none() && press_admitted.unwrap_or_else(|| self.press_pending(ui.ctx(), viewport, pan_enabled, t)) {
            self.drag = mapping;
            self.pointer_owned = self.drag.is_some();
        }
        if self.pointer_owned
            && let (Some(mapping), Some(pointer)) = (self.drag, pointer)
        {
            let (x, y) = mapping.world(pointer);
            actions.push(("canvas.pan_to", json!({"x":x,"y":y})));
        }
        if self.covered {
            return (self.pointer_owned, actions);
        }
        let blocked = self.pointer_owned || (!canvas_gesture && pointer.is_some_and(|p| layout.overlay.contains(p)));
        crate::theme::lift(&ui.painter().with_clip_rect(viewport), layout.overlay, t);
        egui::Area::new(ui.id().with("navigation_overlay")).order(egui::Order::Foreground).movable(false).fixed_pos(layout.overlay.min).constrain(false).show(
            ui.ctx(),
            |ui| {
                ui.set_min_size(layout.overlay.size());
                let painter = ui.painter_at(layout.overlay.intersect(viewport));
                crate::theme::paint_bar(&ui.painter().with_clip_rect(viewport), layout.overlay, t);
                if layout.map_shown {
                    let response =
                        ui.interact(layout.map, ui.id().with("minimap"), if pan_enabled { egui::Sense::click_and_drag() } else { egui::Sense::hover() });
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, pan_enabled, "Minimap: click or drag to pan canvas"));
                    // Inside the map: its painter clips at the overlay's edge.
                    if crate::focus::keyboard_focused(ui, &response) {
                        crate::focus::paint_ring_inside(&painter, layout.map, f32::from(t.panel_radius), t);
                    }
                    if let Some(mapping) = mapping {
                        for (id, body) in &shapes {
                            let mut rect = mapping.rect(*body);
                            if rect.width() < t.minimap_node_min {
                                rect = rect.expand2(Vec2::new(t.minimap_node_min * 0.5, 0.0));
                            }
                            if rect.height() < t.minimap_node_min {
                                rect = rect.expand2(Vec2::new(0.0, t.minimap_node_min * 0.5));
                            }
                            let fill = match id {
                                Some(id) if selection.contains(*id) => t.accent,
                                Some(_) => t.text_muted,
                                None => t.panel_stroke,
                            };
                            painter.rect_filled(rect.intersect(layout.map), t.panel_radius, fill);
                        }
                        if valid_rect(visible) {
                            painter.rect(
                                mapping.rect(visible).intersect(layout.map),
                                0.0,
                                t.marquee_fill,
                                egui::Stroke::new(t.handle_stroke, t.accent),
                                egui::StrokeKind::Inside,
                            );
                        }
                    }
                    if self.geometry.error {
                        painter.text(
                            layout.map.center(),
                            egui::Align2::CENTER_CENTER,
                            "Some node geometry is unavailable",
                            egui::FontId::proportional(t.body_size),
                            t.text,
                        );
                    }
                }
                // A map hidden for space has nothing to toggle; the zoom badge and Fit stay.
                let room_for_map = crate::navigation::layout(viewport, true, t).map_shown;
                let buttons: Vec<_> = [
                    (if self.visible { "Hide map" } else { "Show map" }, "canvas.minimap_toggle", toggle_enabled),
                    ("Fit all", "canvas.fit_all", all_enabled),
                    ("Fit selected", "canvas.fit_selection", selection_enabled),
                    ("100%", "reset", toggle_enabled),
                ]
                .into_iter()
                .filter(|(_, id, _)| *id != "canvas.minimap_toggle" || room_for_map)
                .map(|(label, id, enabled)| (if id == "reset" { format!("{:.0}%", view.zoom * 100.0) } else { label.to_owned() }, id, enabled))
                .collect();
                let font = egui::TextStyle::Button.resolve(ui.style());
                crate::stock::compact(ui, t);
                let padding = ui.spacing().button_padding.x * 2.0;
                let labels: Vec<f32> =
                    buttons.iter().map(|(label, _, _)| ui.painter().layout_no_wrap(label.clone(), font.clone(), t.text).size().x + padding).collect();
                for ((label, id, enabled), rect) in buttons.into_iter().zip(toolbar_cells(layout.toolbar, &labels)) {
                    // Without a gesture, a menu or typing in the way, would it do anything?
                    let useful = match id {
                        "canvas.fit_all" => node_bounds.is_some(),
                        "canvas.fit_selection" => !selection.is_empty(),
                        _ => true,
                    };
                    let response = crate::stock::waiting(ui, useful && !toggle_enabled, |ui| {
                        ui.add_enabled_ui(enabled, |ui| ui.put(rect, egui::Button::new(label).frame(false))).inner
                    });
                    if response.clicked() {
                        actions.push((id, json!({})));
                    }
                }
            },
        );
        (blocked, actions)
    }
    pub fn finish_frame(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.pointer.primary_down()) {
            self.drag = None;
            self.pointer_owned = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_graph::{Canvas, Change, Node, Project};
    use nodecraft_nodes::{Category, JobSpec, ModeId, NodeDescriptor, NodeKind, PlanCtx};
    use nodecraft_types::{ParamControl, ParamSchema, ParamSpec, PortType, Value};
    use std::{
        borrow::Cow,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    struct Dynamic(NodeDescriptor, NodeDescriptor, Arc<AtomicUsize>);
    impl NodeKind for Dynamic {
        fn descriptor(&self) -> &NodeDescriptor {
            &self.0
        }
        fn instance<'a>(&'a self, node: &Node) -> Result<Cow<'a, NodeDescriptor>, Error> {
            self.2.fetch_add(1, Ordering::Relaxed);
            if node.config.get("test.unavailable") == Some(&Value::Bool(true)) {
                return Err(Error::new(ErrorKind::Unsupported, "instance unavailable"));
            }
            if node.config.get("test.owned") == Some(&Value::Bool(true)) { Ok(Cow::Owned(self.1.clone())) } else { Ok(Cow::Borrowed(&self.1)) }
        }
        fn mode(&self, _: &[PortType]) -> Option<ModeId> {
            None
        }
        fn plan(&self, _: &PlanCtx<'_>) -> Result<Vec<JobSpec>, Error> {
            Ok(vec![])
        }
    }
    #[test]
    fn offscreen_geometry_resolves_instances_once_per_revision_without_static_fallback() {
        let short = NodeDescriptor {
            id: "test.dynamic".into(),
            label: "Dynamic".into(),
            category: Category::Source,
            inputs: vec![],
            outputs: vec![],
            params: ParamSchema { params: vec![] },
            quick_add: None,
        };
        let mut tall = NodeDescriptor {
            params: ParamSchema {
                params: (0..8)
                    .map(|n| ParamSpec {
                        name: format!("p{n}"),
                        label: format!("P{n}"),
                        description: None,
                        control: ParamControl::Toggle,
                        required: false,
                        default: Some(Value::Bool(false)),
                        visible_if: None,
                    })
                    .collect(),
            },
            ..short.clone()
        };
        tall.params.params.push(ParamSpec {
            name: "large".into(),
            label: "Large".into(),
            description: None,
            control: ParamControl::Text { multiline: true, max_bytes: 1_048_576 },
            required: false,
            default: Some(Value::Text("x".repeat(600_000))),
            visible_if: None,
        });
        tall.params.params.push(ParamSpec {
            name: "choice".into(),
            label: "Choice".into(),
            description: None,
            control: ParamControl::Choice { options: (0..16_384).map(|n| nodecraft_types::Choice { value: n.to_string(), label: n.to_string() }).collect() },
            required: false,
            default: Some(Value::Text("0".into())),
            visible_if: None,
        });
        let calls = Arc::new(AtomicUsize::new(0));
        let mut kinds = nodecraft_nodes::Registry::default();
        kinds.register(Box::new(Dynamic(short.clone(), tall, calls.clone()))).unwrap();
        let canvas = CanvasId::from_bytes([1; 16]);
        let mut document = Project::new(ProjectId::from_bytes([2; 16]), "Geometry").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut document).unwrap();
        let mut node = Node::new(NodeId::from_bytes([3; 16]), "test.dynamic");
        node.pos.x = 100_000.0;
        node.params.insert("p0".into(), Value::Bool(true));
        Change::AddNode { canvas, node: node.clone() }.apply(&mut document).unwrap();
        for n in 10..1009_u16 {
            let mut other = node.clone();
            let mut bytes = [0; 16];
            bytes[..2].copy_from_slice(&n.to_le_bytes());
            other.id = NodeId::from_bytes(bytes);
            Change::AddNode { canvas, node: other }.apply(&mut document).unwrap();
        }
        let mut session = Session::with_registries(document, nodecraft_engine::commands::Registry::builtins().unwrap(), kinds).unwrap();
        let mut navigation = Navigation { visible: false, ..Navigation::default() };
        let geometry = &mut navigation.geometry;
        let before = calls.load(Ordering::Relaxed);
        geometry.refresh(&mut session, canvas, ThemeKind::Dark);
        assert_eq!(geometry.validations, 1, "one validated descriptor proof shared by all nonempty instances");
        assert_eq!(calls.load(Ordering::Relaxed) - before, 1000, "each nonempty instance hook still runs");
        let actual = geometry.rects[&node.id];
        assert!(actual.height() > card::world_rect(&node, Some(&short), ThemeKind::Dark.tokens()).height());
        let count = calls.load(Ordering::Relaxed);
        geometry.refresh(&mut session, canvas, ThemeKind::Dark);
        assert_eq!(calls.load(Ordering::Relaxed), count);
        session.dispatch("node.move", &json!({"canvas":canvas,"id":node.id,"pos":{"x":200_000.0,"y":20.0}})).unwrap();
        geometry.refresh(&mut session, canvas, ThemeKind::Dark);
        assert_eq!(calls.load(Ordering::Relaxed) - count, 1000);
        assert_eq!(geometry.validations, 1);
        assert_eq!(geometry.rects[&node.id].min.x, 200_000.0);
        assert_eq!(geometry.rects[&node.id].height(), actual.height());
        let mut owned = node.clone();
        owned.config.insert("test.owned".into(), Value::Bool(true));
        let mut validated = ValidatedDescriptors::default();
        let scene = session.document().canvases().get(&canvas).unwrap();
        for _ in 0..2 {
            instance_info(&session, (scene, &card::Wires::of(scene), CardLayout::Compact), &owned, ThemeKind::Dark.tokens(), &mut validated).unwrap();
        }
        assert_eq!(validated.validations, 2, "owned descriptor allocations never share validation");
        geometry.refresh(&mut session, CanvasId::from_bytes([9; 16]), ThemeKind::Dark);
        assert!(geometry.bounds(None, ThemeKind::Dark.tokens()).is_none());
    }
    #[test]
    fn invalid_unavailable_and_cache_rejected_schemas_match_painted_placeholder() {
        let short = NodeDescriptor {
            id: "test.dynamic".into(),
            label: "Dynamic".into(),
            category: Category::Source,
            inputs: vec![],
            outputs: vec![],
            params: ParamSchema::default(),
            quick_add: None,
        };
        for failure in ["invalid", "params", "budget", "ports", "unavailable"] {
            let mut instance = short.clone();
            if failure == "invalid" {
                instance.label.clear();
            }
            if failure == "budget" {
                instance.params.params.push(ParamSpec {
                    name: "escaped".into(),
                    label: "Escaped".into(),
                    description: None,
                    control: ParamControl::Text { multiline: true, max_bytes: 1_048_576 },
                    required: false,
                    default: Some(Value::Text("\0".repeat(900_000))),
                    visible_if: None,
                });
                instance.validate().unwrap();
                assert!(crate::app::descriptor_bytes(&instance).is_none(), "valid escaped text exceeds view cache admission budget");
            }
            let mut node = Node::new(NodeId::from_bytes([31; 16]), "test.dynamic");
            if failure == "params" {
                node.params.insert("unknown".into(), Value::Bool(true));
            }
            if failure == "ports" {
                node.outputs
                    .push(nodecraft_graph::Port { name: "unexpected".into(), port_type: PortType { modality: nodecraft_types::Modality::Text, many: false } });
            }
            if failure == "unavailable" {
                node.config.insert("test.unavailable".into(), Value::Bool(true));
            }
            let mut kinds = nodecraft_nodes::Registry::default();
            kinds.register(Box::new(Dynamic(short.clone(), instance, Arc::new(AtomicUsize::new(0))))).unwrap();
            let document = Project::new(ProjectId::from_bytes([32; 16]), "Fallback").unwrap();
            let session = Session::with_registries(document, nodecraft_engine::commands::Registry::builtins().unwrap(), kinds).unwrap();
            assert_eq!(
                instance_rect(&session, &node, ThemeKind::Dark.tokens(), &mut ValidatedDescriptors::default()).unwrap(),
                card::world_rect(&node, None, ThemeKind::Dark.tokens()),
                "{failure}"
            );
        }
    }
    #[test]
    fn replacement_session_retains_identity_and_invalidates_equal_document_keys() {
        let canvas = CanvasId::from_bytes([11; 16]);
        let id = NodeId::from_bytes([12; 16]);
        let mut document = Project::new(ProjectId::from_bytes([13; 16]), "Replacement").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut document).unwrap();
        let node = Node::new(id, "unknown.kind");
        Change::AddNode { canvas, node: node.clone() }.apply(&mut document).unwrap();
        let mut session = Session::new(document.clone()).unwrap();
        let mut geometry = Geometry::default();
        geometry.refresh(&mut session, canvas, ThemeKind::Dark);
        let old = Arc::downgrade(geometry.session_identity.as_ref().unwrap());
        let before = geometry.rects[&id];
        let mut moved = node;
        moved.pos.x = 4000.0;
        Change::SetNode { canvas, node: moved }.apply(&mut document).unwrap();
        session = Session::new(document).unwrap();
        assert!(old.upgrade().is_some(), "cache retains old allocation after Session replacement");
        geometry.refresh(&mut session, canvas, ThemeKind::Dark);
        assert_eq!(geometry.rects[&id].min.x - before.min.x, 4000.0);
        assert!(old.upgrade().is_none());
    }
    #[test]
    fn unavailable_instances_use_complete_placeholder_and_nonfinite_bounds_fail() {
        let canvas = CanvasId::from_bytes([21; 16]);
        let id = NodeId::from_bytes([22; 16]);
        let mut document = Project::new(ProjectId::from_bytes([23; 16]), "Placeholder").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut document).unwrap();
        let node = Node::new(id, "unknown.kind");
        Change::AddNode { canvas, node: node.clone() }.apply(&mut document).unwrap();
        let session = Session::new(document).unwrap();
        let t = ThemeKind::Dark.tokens();
        let mut validated = ValidatedDescriptors::default();
        let rect = instance_rect(&session, &node, t, &mut validated).unwrap();
        assert_eq!(rect, card::world_rect(&node, None, t));
        assert!(decorated(rect, t).contains_rect(rect));
        let mut bad = node;
        bad.pos.x = f32::NAN;
        assert!(instance_rect(&session, &bad, t, &mut validated).is_err());
        let geometry = Geometry { rects: [(id, rect)].into(), error: true, ..Geometry::default() };
        assert!(geometry.bounds(None, t).is_none(), "never fit a partial graph");
        let mut missing = Selection::default();
        missing.only(NodeId::from_bytes([24; 16]));
        assert!(geometry.bounds(Some(&missing), t).is_none());
    }
    #[test]
    fn mapping_roundtrips_extreme_domains_and_clamps_drag() {
        let domain = Rect::from_min_max(Pos2::new(-f32::MAX, -f32::MAX), Pos2::new(f32::MAX, f32::MAX));
        let screen = Rect::from_min_size(Pos2::new(20.0, 30.0), Vec2::new(300.0, 150.0));
        let mapping = Mapping::new(domain, screen).unwrap();
        assert_eq!(mapping.point(Pos2::ZERO), screen.center());
        let (x, y) = mapping.world(screen.center());
        assert_eq!((x, y), (0.0, 0.0));
        assert_eq!(mapping.world(screen.max + Vec2::splat(100.0)), mapping.world(screen.max));
        assert!(Mapping::new(Rect::NOTHING, screen).is_none());
        assert!(Mapping::new(domain, Rect::ZERO).is_none());
    }
}
