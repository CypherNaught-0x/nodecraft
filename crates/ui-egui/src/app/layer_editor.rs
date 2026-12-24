//! The Layer Editor (#101): a full-screen view of a Layer Editor card's frame, where its layers
//! are moved, resized, rotated, aligned and restyled. It changes the document only through
//! commands: each finished drag is one `node.layers_set`, each field one `layers.update`, so
//! every gesture is one undo step. Image layers draw from the card previews; each text and shape
//! layer is rendered by the same code a run uses, with the fonts the node holds, into its own
//! texture, and placed on screen with the layer's transform.
//!
//! The same stage, layer list and fields edit one slide of a deck (#694); then every change is a
//! `deck.*` command on that slide instead, and the slide's layers this version can't read are
//! kept where they are.
use super::NodeCraftApp;
use super::editor_frame::{self, Asked, Does, Head, Kept, Tool, choice, either, pair, switch};
use super::layer_fonts::{self, FontFiles, HeldFont};
use crate::controls::{self, MenuRow, PartRow, PartTool, Size, note, part_head, section_head};
use crate::icons::Icon;
use crate::stock::StockUi as _;
use crate::theme::Tokens;
use crate::type_roles::Role;
use egui::{Color32, Pos2, Rect, Sense, Vec2};
use nodecraft_actions::deck::{self, Item};
use nodecraft_actions::image::ImageLimits;
use nodecraft_actions::layers::{self, Align, Content, Edge, Fonts, Layer, ShapeKind, same_name};
use nodecraft_types::{AssetRef, CanvasId, NodeId, Value};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::collections::HashMap;

/// Rotation snaps to this many degrees while Shift is held.
const ROTATE_STEP: f64 = 15.0;
/// Arrow keys move the selection this many frame pixels, ten times as far with Shift.
const NUDGE: f64 = 1.0;
const ALIGN: [(Edge, &str); 6] =
    [(Edge::Left, "Left"), (Edge::Center, "Centre"), (Edge::Right, "Right"), (Edge::Top, "Top"), (Edge::Middle, "Middle"), (Edge::Bottom, "Bottom")];

/// Something to put on the stack.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum New {
    Text,
    Shape(ShapeKind),
    /// What the card at this place of [`Listing::choices`] shows.
    Source(usize),
}

/// What the editor's layers belong to.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Target {
    /// A Layer Editor card, changed with `layers.*` and `node.layers_set`.
    Card,
    /// The slide of this id on a Deck card, changed with `deck.slide_update` and
    /// `deck.layer_update`; the host fills in each one's `expected_revision`.
    Slide(String),
}

pub(super) struct LayerEditor {
    canvas: CanvasId,
    pub(super) node: NodeId,
    pub(super) target: Target,
    /// The selected layers' ids.
    pub(super) selected: Vec<String>,
    drag: Option<Drag>,
    /// `layers.list` as of a document revision.
    listing: Option<(u64, Listing)>,
    /// Each text and shape layer's rendering, by layer id.
    pub(super) textures: HashMap<String, Rendered>,
    /// A field being typed or dragged, applied when it lets go: (field key, text).
    draft: Option<(String, String)>,
    /// A field had focus last frame: egui drops it on Escape before the frame runs, so this is
    /// how Escape knows to discard the draft rather than apply it.
    typing: bool,
    /// A menu was open last frame, so an Escape now is the menu's.
    menu: bool,
    /// Frame pixels to screen points, and where the frame's corner is, as last drawn; text
    /// renders at this scale.
    pub(super) scale: f64,
    pub(super) origin: Pos2,
    /// The bytes of each font the node holds.
    pub(super) font_files: FontFiles,
    /// "Add font file…" was pressed, for this text layer if one was shown.
    add_font: Option<Option<String>>,
    /// A font file being chosen or read.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) picking: Option<layer_fonts::Picking>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) picking_lineage: Option<nodecraft_engine::session::DocumentLineage>,
}

impl LayerEditor {
    pub(super) fn new(canvas: CanvasId, node: NodeId) -> Self {
        Self {
            canvas,
            node,
            target: Target::Card,
            selected: Vec::new(),
            drag: None,
            listing: None,
            textures: HashMap::new(),
            draft: None,
            typing: false,
            menu: false,
            scale: 1.0,
            origin: Pos2::ZERO,
            font_files: FontFiles::default(),
            add_font: None,
            #[cfg(not(target_arch = "wasm32"))]
            picking: None,
            #[cfg(not(target_arch = "wasm32"))]
            picking_lineage: None,
        }
    }

    /// An editor for one slide of the Deck card `node`.
    pub(super) fn slide(canvas: CanvasId, node: NodeId, slide: String) -> Self {
        Self { target: Target::Slide(slide), ..Self::new(canvas, node) }
    }

    /// Ids of the layers being dragged.
    pub(super) fn dragged(&self) -> Vec<String> {
        self.drag.iter().flat_map(|d| d.now.iter().map(|l| l.id.clone())).collect()
    }

    /// Before drawing: Escape in a field abandons what was typed, and does nothing else. True
    /// when it did, so a caller with fields of its own drops their drafts too.
    pub(super) fn begin(&mut self, ctx: &egui::Context) -> bool {
        let abandon = self.typing && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if abandon {
            self.draft = None;
        }
        abandon
    }

    /// After drawing: whether a field has focus, for the next frame's Escape.
    pub(super) fn end(&mut self, ctx: &egui::Context) {
        self.typing = crate::canvas::text_input_focused(ctx);
        self.menu = egui::Popup::is_any_open(ctx);
    }

    /// Whether a field holds what is typed or dragged and hasn't applied it yet.
    pub(super) fn holds(&self) -> bool {
        self.draft.is_some()
    }

    /// Keeps the selection and renderings to layers that still exist.
    pub(super) fn keep(&mut self, listing: &Listing) {
        self.textures.retain(|id, _| listing.layers.iter().any(|l| &l.id == id));
        self.selected.retain(|id| listing.layers.iter().any(|l| &l.id == id));
    }
}

/// A text or shape layer's art from `textures`, rendered again when it changed. Mid-drag, the
/// old rendering stretches; it renders again on release.
pub(super) fn vector_art(
    textures: &mut HashMap<String, Rendered>,
    ctx: &egui::Context,
    layer: &Layer,
    scale: f64,
    fonts: &Fonts<'_>,
    fonts_key: u64,
    dragged: &[String],
) -> Art {
    let key = render_key(layer, scale, fonts_key);
    let stale = textures.get(&layer.id).is_none_or(|r| r.key != key);
    if stale && !(dragged.contains(&layer.id) && textures.contains_key(&layer.id)) {
        textures.insert(layer.id.clone(), render(ctx, layer, scale, fonts, fonts_key));
    }
    let rendered = textures.get(&layer.id);
    Art::Vector { texture: rendered.and_then(|r| r.texture.as_ref().map(|t| t.id())), pad: rendered.map_or(0.0, |r| r.pad) }
}

#[derive(Deserialize)]
pub(super) struct Listing {
    width: u32,
    height: u32,
    pub(super) layers: Vec<Layer>,
    #[serde(default)]
    inputs: Vec<Input>,
    #[serde(default)]
    fonts: Vec<HeldFont>,
    /// A slide's layers as stored, bottom first, those this version can't read included.
    #[serde(skip)]
    raw: Vec<Json>,
    /// The cards a slide's new source layer can show: (node id, title).
    #[serde(skip)]
    choices: Vec<(String, String)>,
}

impl Listing {
    /// A slide of a `width` × `height` deck, its layers as `deck.list` gives them.
    pub(super) fn slide(width: u32, height: u32, raw: Vec<Json>, choices: Vec<(String, String)>, fonts: Vec<HeldFont>) -> Self {
        let layers = raw.iter().filter_map(|r| serde_json::from_value::<Item>(r.clone()).ok()).filter_map(|item| item.layer().cloned()).collect();
        Self { width, height, layers, inputs: Vec::new(), fonts, raw, choices }
    }

    /// Every layer id in use, those of layers this version can't read included.
    fn taken(&self) -> impl Iterator<Item = &str> {
        self.layers.iter().map(|l| l.id.as_str()).chain(self.raw.iter().filter_map(|r| r.get("id").and_then(Json::as_str)))
    }
}

#[derive(Deserialize)]
struct Input {
    origin: String,
    image: Option<AssetRef>,
}

pub(super) struct Rendered {
    pub(super) key: u64,
    /// None when the layer can't be drawn at this size.
    pub(super) texture: Option<egui::TextureHandle>,
    /// Layer pixels of room around the box, as `render_layer` returns it.
    pub(super) pad: f64,
    /// What a text layer needed beyond its own font and Lato.
    pub(super) report: layers::TextReport,
}

/// What a layer shows on screen this frame.
pub(super) enum Art {
    /// An image layer's preview and the source's size, once decoded.
    Image {
        texture: Option<(egui::TextureId, [u32; 2])>,
        fit: bool,
    },
    Vector {
        texture: Option<egui::TextureId>,
        pad: f64,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum Grip {
    Move,
    /// A corner, by the side of the centre it is on: -1 or 1 across and down.
    Corner(f64, f64),
    Rotate,
}

struct Drag {
    grip: Grip,
    /// Where the pointer went down, in frame pixels.
    start: (f64, f64),
    /// The dragged layers as they were, and as they are now.
    before: Vec<Layer>,
    now: Vec<Layer>,
    guides: Vec<Guide>,
}

#[derive(Clone, Copy)]
enum Guide {
    X(f64),
    Y(f64),
}

/// Frame pixels on screen.
#[derive(Clone, Copy)]
pub(super) struct Stage {
    pub(super) origin: Pos2,
    pub(super) scale: f64,
}

impl Stage {
    fn screen(self, (x, y): (f64, f64)) -> Pos2 {
        Pos2::new(self.origin.x + (x * self.scale) as f32, self.origin.y + (y * self.scale) as f32)
    }
    fn frame(self, p: Pos2) -> (f64, f64) {
        (f64::from(p.x - self.origin.x) / self.scale, f64::from(p.y - self.origin.y) / self.scale)
    }
}

fn rotate((x, y): (f64, f64), degrees: f64) -> (f64, f64) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    (x * cos - y * sin, x * sin + y * cos)
}

fn flips(layer: &Layer) -> (f64, f64) {
    (if layer.flip_x { -1.0 } else { 1.0 }, if layer.flip_y { -1.0 } else { 1.0 })
}

/// A point of the layer's own box (`0..width`, `0..height`) in frame pixels, as
/// [`Layer::transform`] maps it.
fn to_frame(layer: &Layer, (u, v): (f64, f64)) -> (f64, f64) {
    let (fx, fy) = flips(layer);
    let (dx, dy) = rotate(((u - layer.width / 2.0) * fx, (v - layer.height / 2.0) * fy), layer.rotation);
    (layer.x + dx, layer.y + dy)
}

fn to_box(layer: &Layer, (x, y): (f64, f64)) -> (f64, f64) {
    let (fx, fy) = flips(layer);
    let (dx, dy) = rotate((x - layer.x, y - layer.y), -layer.rotation);
    (dx * fx + layer.width / 2.0, dy * fy + layer.height / 2.0)
}

fn contains(layer: &Layer, p: (f64, f64)) -> bool {
    let (u, v) = to_box(layer, p);
    (0.0..=layer.width).contains(&u) && (0.0..=layer.height).contains(&v)
}

/// A corner on screen as it is drawn: `side` is -1 or 1 across and down from the centre,
/// rotation included and flips ignored (they mirror the box onto itself).
fn corner(layer: &Layer, (sx, sy): (f64, f64)) -> (f64, f64) {
    let (dx, dy) = rotate((sx * layer.width / 2.0, sy * layer.height / 2.0), layer.rotation);
    (layer.x + dx, layer.y + dy)
}

const CORNERS: [(f64, f64); 4] = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];

/// The rotate handle, `offset` frame pixels above the top edge.
fn rotate_handle(layer: &Layer, offset: f64) -> (f64, f64) {
    let (dx, dy) = rotate((0.0, -layer.height / 2.0 - offset), layer.rotation);
    (layer.x + dx, layer.y + dy)
}

/// The joint bounds of `layers`: (left, top, right, bottom).
fn joint(layers: &[Layer]) -> Option<(f64, f64, f64, f64)> {
    layers.iter().map(Layer::bounds).reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
}

/// How far to move `moving` (already offset) so an edge or centre meets the nearest guide within
/// `within`: the frame's edges and centre, and every other shown layer's.
fn snap(moving: &[Layer], others: &[&Layer], frame: (f64, f64), within: f64) -> ((f64, f64), Vec<Guide>) {
    let Some((l, t, r, b)) = joint(moving) else {
        return ((0.0, 0.0), Vec::new());
    };
    let mut xs = vec![0.0, frame.0 / 2.0, frame.0];
    let mut ys = vec![0.0, frame.1 / 2.0, frame.1];
    for (ol, ot, or, ob) in others.iter().map(|o| o.bounds()) {
        xs.extend([ol, (ol + or) / 2.0, or]);
        ys.extend([ot, (ot + ob) / 2.0, ob]);
    }
    let best = |edges: [f64; 3], lines: &[f64]| {
        let mut best: Option<(f64, f64)> = None;
        for edge in edges {
            for line in lines {
                let d = line - edge;
                if d.abs() <= within && best.is_none_or(|(b, _)| d.abs() < b.abs()) {
                    best = Some((d, *line));
                }
            }
        }
        best
    };
    let mut guides = Vec::new();
    let dx = best([l, (l + r) / 2.0, r], &xs).map_or(0.0, |(d, line)| {
        guides.push(Guide::X(line));
        d
    });
    let dy = best([t, (t + b) / 2.0, b], &ys).map_or(0.0, |(d, line)| {
        guides.push(Guide::Y(line));
        d
    });
    ((dx, dy), guides)
}

/// The degrees from straight up to `p`, clockwise, around `centre`.
fn bearing(centre: (f64, f64), p: (f64, f64)) -> f64 {
    (p.0 - centre.0).atan2(centre.1 - p.1).to_degrees()
}

/// Into -180..=180.
fn normal_angle(degrees: f64) -> f64 {
    let a = degrees.rem_euclid(360.0);
    if a > 180.0 { a - 360.0 } else { a }
}

impl Drag {
    /// Moves the dragged layers for the pointer at `p` (frame pixels).
    fn update(&mut self, p: (f64, f64), others: &[&Layer], frame: (f64, f64), within: f64, shift: bool, free: bool) {
        self.guides.clear();
        match self.grip {
            Grip::Move => {
                let (mut dx, mut dy) = (p.0 - self.start.0, p.1 - self.start.1);
                if shift {
                    // Along one axis only.
                    if dx.abs() > dy.abs() { dy = 0.0 } else { dx = 0.0 }
                }
                let offset = |layers: &[Layer], dx: f64, dy: f64| layers.iter().map(|l| Layer { x: l.x + dx, y: l.y + dy, ..l.clone() }).collect::<Vec<_>>();
                self.now = offset(&self.before, dx, dy);
                if !free {
                    // Snapping offsets the moved layers, so a snapped edge lands exactly on its target.
                    let ((sx, sy), guides) = snap(&self.now, others, frame, within);
                    self.now = offset(&self.now, sx, sy);
                    self.guides = guides;
                }
            }
            Grip::Corner(sx, sy) => {
                let (Some(before), Some(now)) = (self.before.first(), self.now.first_mut()) else {
                    return;
                };
                let fixed = corner(before, (-sx, -sy));
                let (dx, dy) = rotate((p.0 - fixed.0, p.1 - fixed.1), -before.rotation);
                let (mut w, mut h) = ((dx * sx).max(1.0), (dy * sy).max(1.0));
                if shift && before.width > 0.0 && before.height > 0.0 {
                    let k = (w / before.width).max(h / before.height);
                    (w, h) = ((before.width * k).max(1.0), (before.height * k).max(1.0));
                }
                let (cx, cy) = rotate((sx * w / 2.0, sy * h / 2.0), before.rotation);
                *now = Layer { width: w, height: h, x: fixed.0 + cx, y: fixed.1 + cy, ..before.clone() };
            }
            Grip::Rotate => {
                let (Some(before), Some(now)) = (self.before.first(), self.now.first_mut()) else {
                    return;
                };
                let centre = (before.x, before.y);
                let mut angle = before.rotation + bearing(centre, p) - bearing(centre, self.start);
                if shift {
                    angle = (angle / ROTATE_STEP).round() * ROTATE_STEP;
                }
                now.rotation = normal_angle(angle);
            }
        }
    }
}

/// Render scales step by quarter octaves, so a small zoom change reuses the texture.
pub(super) fn render_scale(scale: f64) -> f64 {
    if !scale.is_finite() || scale <= 0.0 {
        return 1.0;
    }
    ((scale.log2() * 4.0).round() / 4.0).exp2().clamp(1.0 / 64.0, 8.0)
}

pub(super) fn render_key(layer: &Layer, scale: f64, fonts: u64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(&layer.content).unwrap_or_default().hash(&mut hasher);
    fonts.hash(&mut hasher);
    for v in [layer.width, layer.height, scale] {
        v.to_bits().hash(&mut hasher);
    }
    hasher.finish()
}

pub(super) fn render(ctx: &egui::Context, layer: &Layer, scale: f64, fonts: &Fonts<'_>, fonts_key: u64) -> Rendered {
    let key = render_key(layer, scale, fonts_key);
    // A texture past the GPU's largest side would panic in egui: render again smaller, to fit.
    let largest = ctx.input(|i| i.max_texture_side).max(1) as f64;
    let rendered = layers::render_layer(layer, fonts, scale, ImageLimits::default()).and_then(|(raster, pad)| {
        let side = f64::from(raster.width().max(raster.height()));
        if side <= largest {
            return Ok((raster, pad));
        }
        let (raster, pad) = layers::render_layer(layer, fonts, scale * (largest - 2.0).max(1.0) / side, ImageLimits::default())?;
        if f64::from(raster.width().max(raster.height())) <= largest { Ok((raster, pad)) } else { Err(nodecraft_actions::image::ImageError::Dimensions) }
    });
    let report = layers::text_report(layer, fonts).unwrap_or_default();
    match rendered {
        Ok((raster, pad)) => {
            let size = [raster.width() as usize, raster.height() as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, raster.pixels());
            Rendered { key, texture: Some(ctx.load_texture(format!("layer-{}", layer.id), image, egui::TextureOptions::LINEAR)), pad, report }
        }
        Err(_) => Rendered { key, texture: None, pad: 0.0, report },
    }
}

/// A free id `stem-n`.
fn fresh_id(listing: &Listing, stem: &str) -> String {
    let taken: Vec<&str> = listing.taken().collect();
    (1..=taken.len().saturating_add(1)).map(|n| format!("{stem}-{n}")).find(|id| !taken.contains(&id.as_str())).unwrap_or_else(|| stem.into())
}

fn new_layer(listing: &Listing, content: Content, stem: &str, name: &str) -> Layer {
    let (w, h) = (f64::from(listing.width), f64::from(listing.height));
    let (width, height) = match content {
        Content::Text { .. } => (w * 0.6, (h * 0.15).max(1.0)),
        _ => (w.min(h) * 0.3, w.min(h) * 0.3),
    };
    Layer {
        id: fresh_id(listing, stem),
        name: name.into(),
        visible: true,
        locked: false,
        opacity: 1.0,
        x: w / 2.0,
        y: h / 2.0,
        width,
        height,
        rotation: 0.0,
        flip_x: false,
        flip_y: false,
        content,
    }
}

fn text_content(height: f64) -> Content {
    Content::Text {
        text: "Text".into(),
        font: "Lato".into(),
        size: (height * 0.6).clamp(layers::MIN_TEXT_SIZE, layers::MAX_TEXT_SIZE).round(),
        line_spacing: 1.0,
        tracking: 0.0,
        align: Align::Center,
        color: "#000000".into(),
    }
}

fn shape_content(shape: ShapeKind) -> Content {
    Content::Shape { shape, fill: Some("#808080".into()), stroke: None, stroke_width: 0.0 }
}

fn shape_label(shape: ShapeKind) -> &'static str {
    match shape {
        ShapeKind::Rectangle => "Rectangle",
        ShapeKind::Ellipse => "Ellipse",
        ShapeKind::Triangle => "Triangle",
    }
}

pub(super) fn param_json(value: Value) -> Json {
    serde_json::to_value(value).unwrap_or_default()
}

/// A number field that applies when it lets go (drag released, focus lost), so a gesture is
/// one change.
#[allow(clippy::too_many_arguments)]
pub(super) fn number(
    ui: &mut egui::Ui,
    t: &Tokens,
    draft: &mut Option<(String, String)>,
    key: &str,
    label: &str,
    value: f64,
    range: std::ops::RangeInclusive<f64>,
    speed: f64,
    decimals: usize,
) -> Option<f64> {
    measure(ui, t, draft, key, label, value, range, speed, decimals, "")
}

/// [`number`] with its `unit` after it.
#[allow(clippy::too_many_arguments)]
fn measure(
    ui: &mut egui::Ui,
    t: &Tokens,
    draft: &mut Option<(String, String)>,
    key: &str,
    label: &str,
    value: f64,
    range: std::ops::RangeInclusive<f64>,
    speed: f64,
    decimals: usize,
    unit: &str,
) -> Option<f64> {
    let mut v = match draft {
        Some((k, text)) if k == key => text.parse().unwrap_or(value),
        _ => value,
    };
    // Only what the person changes is clamped: a stored value outside the range is left alone.
    let field = egui::DragValue::new(&mut v).range(range).clamp_existing_to_range(false).speed(speed).max_decimals(decimals).suffix(unit);
    let r = controls::number_row(ui, t, label, field);
    if !ui.is_enabled() {
        return None;
    }
    let apply = r.drag_stopped() || r.lost_focus() || (r.changed() && !r.dragged() && !r.has_focus());
    if (r.dragged() || r.has_focus()) && !apply {
        *draft = Some((key.into(), v.to_string()));
    } else if draft.as_ref().is_some_and(|(k, _)| k == key) {
        *draft = None;
    }
    (apply && (v - value).abs() > 1e-9).then_some(v)
}

/// A text field that applies when it loses focus.
pub(super) fn text_field(
    ui: &mut egui::Ui,
    t: &Tokens,
    draft: &mut Option<(String, String)>,
    key: &str,
    label: &str,
    value: &str,
    multiline: bool,
) -> Option<String> {
    typed(draft, key, value, |text| if multiline { controls::text_block(ui, t, label, text, 3) } else { controls::text_row(ui, t, label, text, None) })
}

/// Shows a field of the text that `key` holds, and returns the text once it applies.
fn typed(draft: &mut Option<(String, String)>, key: &str, value: &str, show: impl FnOnce(&mut String) -> egui::Response) -> Option<String> {
    let mut text = match draft {
        Some((k, text)) if k == key => text.clone(),
        _ => value.to_owned(),
    };
    let r = show(&mut text);
    if r.has_focus() {
        *draft = Some((key.into(), text));
        None
    } else if draft.as_ref().is_some_and(|(k, _)| k == key) {
        *draft = None;
        (r.lost_focus() && text != value).then_some(text)
    } else {
        None
    }
}

/// A `#rrggbb` field with a swatch; empty means none where `optional`.
pub(super) fn colour_field(
    ui: &mut egui::Ui,
    draft: &mut Option<(String, String)>,
    key: &str,
    label: &str,
    value: Option<&str>,
    t: &Tokens,
) -> Option<Option<String>> {
    let swatch = value.and_then(|v| layers::parse_color(v).ok()).map(|[r, g, b, _]| Color32::from_rgb(r, g, b));
    typed(draft, key, value.unwrap_or(""), |text| controls::text_row(ui, t, label, text, Some(swatch))).map(|text| {
        let text = text.trim().to_owned();
        (!text.is_empty()).then_some(text)
    })
}

pub(super) type Commands = Vec<(&'static str, Json)>;

impl NodeCraftApp {
    pub(super) fn open_layer_editor(&mut self, node: NodeId) {
        self.selection.only(node);
        self.layer_editor = Some(LayerEditor::new(self.canvas, node));
    }

    pub(super) fn layer_dispatch(&mut self, command: &str, params: &Json) -> bool {
        if let Some(why) = self.step_needs_asking(command) {
            self.notice = self.notices.warning(why);
            return false;
        }
        match self.session.dispatch(command, params) {
            Ok(_) => {
                self.notice = None;
                true
            }
            Err(error) => {
                self.notice = self.notices.error(error.message);
                false
            }
        }
    }

    /// The editor, while one is open. True when it owns the frame.
    pub(super) fn layer_overlay(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(mut editor) = self.layer_editor.take() else {
            return false;
        };
        let node = (editor.canvas == self.canvas)
            .then(|| self.session.document().canvases().get(&self.canvas).and_then(|c| c.nodes().get(&editor.node)))
            .flatten()
            .filter(|n| n.kind == nodecraft_nodes::layers::ID)
            .cloned();
        let Some(node) = node else {
            // The node went (undo, another canvas): nothing left to edit.
            return false;
        };
        let revision = self.session.revision();
        if editor.listing.as_ref().is_none_or(|(r, _)| *r != revision) {
            let listed = self.session.dispatch("layers.list", &json!({"canvas": editor.canvas, "id": editor.node})).map_err(|e| e.message);
            match listed.and_then(|v| serde_json::from_value::<Listing>(v).map_err(|_| "The layers can't be read.".to_owned())) {
                Ok(listing) => editor.listing = Some((revision, listing)),
                Err(message) => {
                    self.notice = self.notices.error(message);
                    return false;
                }
            }
        }
        let Some((_, listing)) = editor.listing.take() else {
            return false;
        };
        let t = *self.theme.tokens();
        let ctx = ui.ctx().clone();
        let _ = editor.begin(&ctx);
        let edge = (ctx.content_rect().size().max_elem() * ctx.pixels_per_point()).min(2048.0);

        // What each layer shows: previews for images, a rendering for text and shapes.
        let dragged = editor.dragged();
        let scale = render_scale(editor.scale * f64::from(ctx.pixels_per_point()));
        editor.font_files.load(&ctx, self.session.assets(), &listing.fonts);
        let fonts = editor.font_files.fonts(&listing.fonts);
        let fonts_key = editor.font_files.render_key(&listing.fonts);
        let mut art = HashMap::new();
        for layer in &listing.layers {
            let shown = match &layer.content {
                Content::Source { origin, nth, fit } => {
                    let image = listing.inputs.iter().filter(|i| &i.origin == origin).nth(*nth as usize).and_then(|i| i.image.as_ref());
                    let texture = image.and_then(|asset| {
                        let assets = self.session.assets();
                        match self.previews.request_asset(&ctx, asset, edge, || assets.preview_read(asset)) {
                            crate::preview::Preview::Ready { texture, source_size, .. } => Some((texture, source_size)),
                            _ => None,
                        }
                    });
                    Art::Image { texture, fit: *fit }
                }
                Content::Image { fit, .. } => Art::Image { texture: None, fit: *fit },
                Content::Text { .. } | Content::Shape { .. } => vector_art(&mut editor.textures, &ctx, layer, scale, &fonts, fonts_key, &dragged),
            };
            art.insert(layer.id.clone(), shown);
        }
        drop(fonts);
        editor.keep(&listing);

        let transparent = matches!(node.params.get("transparent"), Some(Value::Bool(true)));
        let background = match node.params.get("background") {
            Some(Value::Text(text)) => layers::parse_color(text).ok(),
            _ => None,
        }
        .unwrap_or([255, 255, 255, 255]);
        let frame_params = FrameParams {
            width: listing.width,
            height: listing.height,
            background,
            transparent: Some(transparent),
            colour: node.params.get("background").cloned(),
        };

        let mut commands: Commands = Vec::new();
        let mut close = false;
        editor_frame::window(&ctx, &t, "layer_editor", |ui| {
            let shapes = shapes(|new| new);
            let head = Head {
                title: "Layers",
                name: &node.title,
                note: "",
                make: vec![new_tools(New::Text, &shapes, None)],
                give: Vec::new(),
                close: editor_frame::DONE,
            };
            match editor_frame::head(ui, &t, &head) {
                Some(Asked::Undo) => commands.push(("edit.undo", json!({}))),
                Some(Asked::Redo) => commands.push(("edit.redo", json!({}))),
                Some(Asked::Done) => close = true,
                Some(Asked::Tool(new)) => add_new(&mut editor, &listing, new, &mut commands),
                None => {}
            }
            let panes = editor_frame::panes(ui, &t, ["Layers"], "Edit", editor.holds().then_some(1));
            let [list] = panes.lists;
            editor_frame::column(ui, &t, "layers", list, |ui| layers_panel(ui, &mut editor, &listing, &t, &mut commands));
            editor_frame::settings(ui, &t, "layer_properties", panes.settings, |ui| properties(ui, &mut editor, &listing, &frame_params, &t, &mut commands));
            stage_in(ui, panes.stage, &mut editor, &listing, &art, &frame_params, &t, &mut commands);
        });
        close |= keys(ui, &mut editor, &listing, &mut commands);
        editor.end(&ctx);
        self.layer_font_pick(&mut editor, &ctx, &mut commands, &listing);
        editor.listing = Some((revision, listing));
        for (command, params) in commands {
            if !self.layer_dispatch(command, &params) {
                break;
            }
        }
        if !close {
            self.layer_editor = Some(editor);
        }
        true
    }
}

impl NodeCraftApp {
    /// Starts a font pick that was asked for and moves one along; a font read is added to the
    /// node, then set on the text layer it was picked for.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn layer_font_pick(&mut self, editor: &mut LayerEditor, ctx: &egui::Context, commands: &mut Commands, listing: &Listing) -> bool {
        use layer_fonts::{Picking, Polled};
        if let Some(layer) = editor.add_font.take()
            && editor.picking.is_none()
        {
            editor.picking = Some(Picking::start(layer));
            editor.picking_lineage = Some(self.session.document_lineage());
        }
        let Some(picking) = editor.picking.take() else {
            return false;
        };
        let lineage = editor.picking_lineage.take();
        if !lineage.as_ref().is_some_and(|lineage| self.session.is_current_document(lineage)) {
            self.notice = self.notices.warning("Another project opened; choose the font file again.");
            return false;
        }
        match picking.poll(ctx) {
            Polled::Waiting(picking) => {
                editor.picking = Some(picking);
                editor.picking_lineage = lineage;
            }
            Polled::Cancelled => {}
            Polled::Failed(message) => self.notice = self.notices.error(message),
            Polled::Read(layer, bytes) => {
                if layer.as_ref().is_some_and(|id| !listing.layers.iter().any(|layer| &layer.id == id && matches!(&layer.content, Content::Text { .. }))) {
                    self.notice = self.notices.warning("The text layer changed while the font was loading; choose the font file again.");
                    return false;
                }
                match match &editor.target {
                    Target::Card => nodecraft_engine::layer_cmds::fonts::import(&mut self.session, editor.canvas, editor.node, &bytes),
                    // Merge into the current deck. A global revision also changes for unrelated
                    // edits and completed runs; it is not the lifetime of this font pick.
                    Target::Slide(_) => nodecraft_engine::deck_cmds::fonts::import(&mut self.session, editor.canvas, editor.node, &bytes, None),
                } {
                    Ok(name) => {
                        editor.font_files.forget_missing();
                        self.deck_thumbnails.forget_missing_fonts();
                        self.notice = None;
                        if let Some(layer) = layer {
                            commands.push(update(editor, &layer, json!({"content": {"font": name}})));
                        }
                        return true;
                    }
                    Err(error) => self.notice = self.notices.error(error.message),
                }
            }
        }
        false
    }

    /// The browser has no font picker yet; fonts are added through `layers.font_add`.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn layer_font_pick(&mut self, editor: &mut LayerEditor, _: &egui::Context, _: &mut Commands, _: &Listing) -> bool {
        editor.add_font = None;
        false
    }
}

const ADD_FONT: &str = "Add font file…";
/// Whether the font picker is offered here.
pub(super) const PICKS_FONTS: bool = cfg!(not(target_arch = "wasm32"));

/// Why `font` draws as Lato, when it does: the node doesn't hold it, its file can't be read, or it
/// can't be read just now.
pub(super) fn font_fallback(files: &FontFiles, held: &[HeldFont], font: &str) -> Option<String> {
    if files.readable(held, font) {
        None
    } else if files.waits(held, font) {
        Some(format!("The project's storage is busy, so {font} draws as Lato here until it is free."))
    } else if held.iter().any(|f| same_name(&f.name, font)) {
        Some(format!("{font}'s file can't be read, so it draws as Lato. Add the font file again to use it."))
    } else {
        Some(format!("{font} isn't held by this card, so it draws as Lato. Add the font file to use it."))
    }
}

/// What was chosen for a text.
pub(super) enum Font {
    Named(String),
    /// One from a file, which the card is to hold from now on.
    File,
}

/// A choice of Lato, the card's fonts and a file for a text; what was chosen, when it changed.
pub(super) fn font_choice(ui: &mut egui::Ui, t: &Tokens, font: &str, held: &[HeldFont]) -> Option<Font> {
    let mut chosen = None;
    let names = || std::iter::once("Lato").chain(held.iter().map(|f| f.name.as_str()));
    choice(ui, t, "Font", names().find(|name| same_name(name, font)).unwrap_or(font), |ui| {
        for name in names() {
            let now = same_name(name, font);
            if (MenuRow { name, chosen: Some(now), ..Default::default() }).show(ui, t).clicked() && !now {
                chosen = Some(Font::Named(name.to_owned()));
            }
        }
        if PICKS_FONTS {
            ui.menu_line();
            if (MenuRow { icon: Some(Icon::Plus), name: ADD_FONT, ..Default::default() }).show(ui, t).clicked() {
                chosen = Some(Font::File);
            }
        }
    });
    chosen
}

/// Something to know about the setting above, that may need to be put right.
pub(super) fn caution(ui: &mut egui::Ui, t: &Tokens, text: &str) {
    controls::standing(ui, t, Icon::Warning, t.stale, text);
}

/// What the text's own font and Lato lack: characters left out, and those another font draws.
pub(super) fn text_notes(ui: &mut egui::Ui, report: &layers::TextReport, t: &Tokens) {
    for note in [layer_fonts::gap_note(report), layer_fonts::borrowed_note(report)].into_iter().flatten() {
        caution(ui, t, &note);
    }
}

fn fonts_panel(ui: &mut egui::Ui, editor: &mut LayerEditor, listing: &Listing, t: &Tokens, commands: &mut Commands) {
    let (removed, add) = held_fonts(ui, &listing.fonts, &editor.font_files, t);
    if let Some(name) = removed {
        let command = if editor.target == Target::Card { "layers.font_remove" } else { "deck.font_remove" };
        commands.push((command, json!({"canvas": editor.canvas, "id": editor.node, "name": name})));
    }
    if add {
        editor.add_font = Some(None);
    }
}

/// The fonts a card holds, each with a way to remove it, and the way to add one: the name of
/// one to remove, and whether one is to be added.
pub(super) fn held_fonts(ui: &mut egui::Ui, held: &[HeldFont], files: &FontFiles, t: &Tokens) -> (Option<String>, bool) {
    let mut removed = None;
    section_head(ui, t, "Fonts", "");
    Kept { name: "Lato", about: "built in", ..Default::default() }.show(ui, t);
    for font in held {
        let waits = files.waits(held, &font.name);
        let alert = !waits && !files.readable(held, &font.name);
        let remove = format!("Remove {}", font.name);
        let row = Kept {
            name: &font.name,
            about: match (waits, alert) {
                (true, _) => "shows when the storage is free",
                (_, true) => "can't be read; draws as Lato",
                _ => "",
            },
            alert,
            remove: Some((&remove, "Text in this font draws as Lato until it is added again", None)),
            ..Default::default()
        };
        if ui.push_id(&font.name, |ui| row.show(ui, t)).inner {
            removed = Some(font.name.clone());
        }
    }
    let add = PICKS_FONTS && controls::button(ADD_FONT).size(Size::Card).show(ui, t).clicked();
    note(ui, t, "A .ttf or .otf file, up to 16 MiB; at most 16 per card, and one of a name the card holds replaces it. It is saved with the project.");
    (removed, add)
}

pub(super) struct FrameParams {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) background: [u8; 4],
    /// Whether the background is see-through; `None` where there's no such choice (a slide).
    pub(super) transparent: Option<bool>,
    pub(super) colour: Option<Value>,
}

fn on(editor: &LayerEditor, layer: &str) -> Json {
    json!({"canvas": editor.canvas, "id": editor.node, "layer": layer})
}

/// A slide's stored layers rewritten as one `deck.slide_update`.
fn slide_layers(editor: &LayerEditor, slide: &str, layers: Vec<Json>) -> (&'static str, Json) {
    ("deck.slide_update", json!({"canvas": editor.canvas, "id": editor.node, "slide": slide, "layers": layers}))
}

fn layer_json(layer: &Layer) -> Json {
    serde_json::to_value(layer).unwrap_or(Json::Null)
}

fn raw_id(raw: &Json) -> Option<&str> {
    raw.get("id").and_then(Json::as_str)
}

fn update(editor: &LayerEditor, layer: &str, set: Json) -> (&'static str, Json) {
    let mut params = on(editor, layer);
    params["set"] = set;
    match &editor.target {
        Target::Card => ("layers.update", params),
        Target::Slide(slide) => {
            params["slide"] = json!(slide);
            ("deck.layer_update", params)
        }
    }
}

/// The whole stack with `changed` in place of the layers it names, as one command.
fn set_all(editor: &LayerEditor, listing: &Listing, changed: &[Layer]) -> (&'static str, Json) {
    match &editor.target {
        Target::Card => {
            let layers: Vec<&Layer> = listing.layers.iter().map(|l| changed.iter().find(|c| c.id == l.id).unwrap_or(l)).collect();
            ("node.layers_set", json!({"canvas": editor.canvas, "id": editor.node, "layers": layers}))
        }
        Target::Slide(slide) => {
            let layers = listing.raw.iter().map(|r| changed.iter().find(|c| raw_id(r) == Some(c.id.as_str())).map_or_else(|| r.clone(), layer_json)).collect();
            slide_layers(editor, slide, layers)
        }
    }
}

/// `layer` added on top.
fn add_layer(editor: &LayerEditor, listing: &Listing, layer: &Layer) -> (&'static str, Json) {
    match &editor.target {
        Target::Card => ("layers.add", json!({"canvas": editor.canvas, "id": editor.node, "layer": layer})),
        Target::Slide(slide) => {
            let mut layers = listing.raw.clone();
            layers.push(layer_json(layer));
            slide_layers(editor, slide, layers)
        }
    }
}

/// The layers `ids` taken away: one undo step on a slide, one each on a card.
fn remove_layers(editor: &LayerEditor, listing: &Listing, ids: &[String], commands: &mut Commands) {
    match &editor.target {
        Target::Card => commands.extend(ids.iter().map(|id| ("layers.remove", on(editor, id)))),
        Target::Slide(slide) if !ids.is_empty() => {
            let layers = listing.raw.iter().filter(|r| raw_id(r).is_none_or(|id| !ids.iter().any(|i| i == id))).cloned().collect();
            commands.push(slide_layers(editor, slide, layers));
        }
        Target::Slide(_) => {}
    }
}

/// Layer `id`, at `index` in the readable stack, moved one place up (`raise`) or down.
fn reorder(editor: &LayerEditor, listing: &Listing, id: &str, index: usize, raise: bool) -> Option<(&'static str, Json)> {
    match &editor.target {
        Target::Card => {
            let mut params = on(editor, id);
            params["index"] = json!(if raise { index.saturating_add(1) } else { index.saturating_sub(1) });
            Some(("layers.reorder", params))
        }
        Target::Slide(slide) => {
            // Past the readable layer next to it; layers this version can't read stay put.
            let neighbour = if raise { listing.layers.get(index.saturating_add(1)) } else { index.checked_sub(1).and_then(|i| listing.layers.get(i)) }?;
            let mut layers = listing.raw.clone();
            let from = layers.iter().position(|r| raw_id(r) == Some(id))?;
            let moved = layers.remove(from);
            let at = layers.iter().position(|r| raw_id(r) == Some(neighbour.id.as_str()))?;
            layers.insert(if raise { at.saturating_add(1) } else { at }, moved);
            Some(slide_layers(editor, slide, layers))
        }
    }
}

/// The layers `ids` lined up along `to`.
fn align_cmd(editor: &LayerEditor, listing: &Listing, ids: &[&str], to: Edge) -> Option<(&'static str, Json)> {
    match &editor.target {
        Target::Card => Some(("layers.align", json!({"canvas": editor.canvas, "id": editor.node, "layers": ids, "to": to}))),
        Target::Slide(_) => {
            let mut layers = listing.layers.clone();
            let picked: Vec<usize> = ids.iter().filter_map(|id| layers.iter().position(|l| l.id == *id)).collect();
            layers::align(&mut layers, &picked, to, (f64::from(listing.width), f64::from(listing.height)));
            let moved: Vec<Layer> = layers.into_iter().filter(|l| listing.layers.iter().any(|o| o.id == l.id && o != l)).collect();
            (!moved.is_empty()).then(|| set_all(editor, listing, &moved))
        }
    }
}

/// Keys the editor answers while no field has focus: arrows nudge, Delete removes, Escape
/// closes a menu or cancels a drag, then clears the selection, then closes; undo and redo work as on the canvas.
/// True to close.
pub(super) fn keys(ui: &egui::Ui, editor: &mut LayerEditor, listing: &Listing, commands: &mut Commands) -> bool {
    use egui::{Key, Modifiers};
    if crate::canvas::text_input_focused(ui.ctx()) {
        return false;
    }
    let mut close = false;
    ui.input_mut(|i| {
        if editor.menu {
            i.consume_key(Modifiers::NONE, Key::Escape);
        }
        for (id, shortcut) in [("edit.redo", "Command+Shift+Z"), ("edit.redo", "Command+Y"), ("edit.undo", "Command+Z")] {
            if super::consume_shortcut(i, shortcut) {
                commands.push((id, json!({})));
            }
        }
        if i.consume_key(Modifiers::NONE, Key::Escape) && editor.drag.take().is_none() {
            close = editor.selected.is_empty();
            editor.selected.clear();
        }
        if editor.drag.is_some() {
            return;
        }
        if i.consume_key(Modifiers::NONE, Key::Delete) || i.consume_key(Modifiers::NONE, Key::Backspace) {
            let ids = std::mem::take(&mut editor.selected);
            remove_layers(editor, listing, &ids, commands);
            return;
        }
        let step = if i.modifiers.shift { NUDGE * 10.0 } else { NUDGE };
        let mut d = (0.0, 0.0);
        for (key, by) in [(Key::ArrowLeft, (-step, 0.0)), (Key::ArrowRight, (step, 0.0)), (Key::ArrowUp, (0.0, -step)), (Key::ArrowDown, (0.0, step))] {
            if i.consume_key(Modifiers::NONE, key) || i.consume_key(Modifiers::SHIFT, key) {
                d = (d.0 + by.0, d.1 + by.1);
            }
        }
        if d != (0.0, 0.0) {
            let moved: Vec<Layer> = selected(editor, listing).filter(|l| !l.locked).map(|l| Layer { x: l.x + d.0, y: l.y + d.1, ..l.clone() }).collect();
            if !moved.is_empty() {
                commands.push(set_all(editor, listing, &moved));
            }
        }
    });
    close
}

fn selected<'a>(editor: &'a LayerEditor, listing: &'a Listing) -> impl Iterator<Item = &'a Layer> {
    listing.layers.iter().filter(|l| editor.selected.contains(&l.id))
}

/// Select `id`: alone, or toggled into the selection with Shift or Command.
fn pick(editor: &mut LayerEditor, id: &str, add: bool) {
    if add {
        if let Some(at) = editor.selected.iter().position(|s| s == id) {
            editor.selected.remove(at);
        } else {
            editor.selected.push(id.into());
        }
    } else {
        editor.selected = vec![id.into()];
    }
}

/// The kinds of shape to add, for a menu, `made` into what the caller's tools do.
pub(super) fn shapes<K>(made: impl Fn(New) -> K) -> Vec<(String, K)> {
    [ShapeKind::Rectangle, ShapeKind::Ellipse, ShapeKind::Triangle].map(|shape| (shape_label(shape).to_owned(), made(New::Shape(shape)))).into()
}

/// The cards that a new layer of a slide can show, as [`shapes`].
pub(super) fn sources<K>(listing: &Listing, made: impl Fn(New) -> K) -> Vec<(String, K)> {
    listing.choices.iter().enumerate().map(|(n, (_, title))| (title.clone(), made(New::Source(n)))).collect()
}

/// The tools that put something on the stack.
pub(super) fn new_tools<'a, K>(text: K, shapes: &'a [(String, K)], sources: Option<&'a [(String, K)]>) -> Vec<Tool<'a, K>> {
    let mut tools = vec![
        Tool { icon: Some(Icon::Text), name: "Add text", about: "Put a line of text on top", why_not: None, does: Does::Act(text) },
        Tool {
            icon: Some(Icon::Elements),
            name: "Add shape",
            about: "Put a rectangle, an ellipse or a triangle on top",
            why_not: None,
            does: Does::Offer(shapes, ""),
        },
    ];
    if let Some(sources) = sources {
        let does = Does::Offer(sources, "No other cards on this canvas.");
        tools.push(Tool { icon: Some(Icon::Image), name: "Add source", about: "Put what another card makes on top", why_not: None, does });
    }
    tools
}

/// Puts a new layer on the stack and selects it.
pub(super) fn add_new(editor: &mut LayerEditor, listing: &Listing, new: New, commands: &mut Commands) {
    let layer = match new {
        New::Text => {
            let mut layer = new_layer(listing, text_content(1.0), "text", "Text");
            layer.content = text_content(layer.height);
            layer
        }
        New::Shape(shape) => new_layer(listing, shape_content(shape), "shape", shape_label(shape)),
        New::Source(n) => {
            let Some((origin, title)) = listing.choices.get(n) else { return };
            let (w, h) = (f64::from(listing.width), f64::from(listing.height));
            let mut layer = deck::source_layer(origin, title, (w / 2.0, h / 2.0), (w / 2.0, h / 2.0));
            layer.id = fresh_id(listing, "source");
            layer
        }
    };
    editor.selected = vec![layer.id.clone()];
    commands.push(add_layer(editor, listing, &layer));
}

/// What a layer is, for the sign on its row.
fn kind_of(content: &Content, t: &Tokens) -> (Icon, Color32) {
    match content {
        Content::Text { .. } => (Icon::Text, t.wire_text),
        Content::Shape { .. } => (Icon::Elements, t.wire_style),
        Content::Source { .. } | Content::Image { .. } => (Icon::Image, t.wire_image),
    }
}

/// The stack, top first, with what raises, lowers and deletes the picked layer at its head.
pub(super) fn layers_panel(ui: &mut egui::Ui, editor: &mut LayerEditor, listing: &Listing, t: &Tokens, commands: &mut Commands) {
    let one = (editor.selected.len() == 1).then(|| editor.selected.first().cloned()).flatten();
    let index = one.as_ref().and_then(|id| listing.layers.iter().position(|l| &l.id == id));
    let top = listing.layers.len().saturating_sub(1);
    let pick_one = "Select one layer first";
    let tools = [
        PartTool {
            icon: Icon::Up,
            name: "Raise",
            about: "In front of the layer above",
            why_not: index.map_or(Some(pick_one), |i| (i >= top).then_some("This layer is on top")),
        },
        PartTool {
            icon: Icon::Down,
            name: "Lower",
            about: "Behind the layer below",
            why_not: index.map_or(Some(pick_one), |i| (i == 0).then_some("This layer is at the bottom")),
        },
        PartTool { icon: Icon::Trash, name: "Delete", about: "Undo brings it back", why_not: editor.selected.is_empty().then_some("Select a layer first") },
    ];
    match (part_head(ui, t, "Layers", &tools), &one, index) {
        (Some(n @ 0..=1), Some(id), Some(i)) => commands.extend(reorder(editor, listing, id, i, n == 0)),
        (Some(2), ..) => {
            let ids = std::mem::take(&mut editor.selected);
            remove_layers(editor, listing, &ids, commands);
        }
        _ => {}
    }
    editor_frame::scrolled(ui, t, "layer_list", |ui| {
        ui.spacing_mut().item_spacing.y = t.space_xs / 2.0;
        if listing.layers.is_empty() {
            note(
                ui,
                t,
                match editor.target {
                    Target::Card => "Wire images into the card, or add text or a shape.",
                    Target::Slide(_) => "Add text, a shape or a source.",
                },
            );
        }
        for layer in listing.layers.iter().rev() {
            let row = PartRow {
                tick: (&format!("Show {}", layer.name), "Show in the output", layer.visible),
                kind: kind_of(&layer.content, t),
                name: &layer.name,
                hint: "",
                locked: layer.locked,
                faint: !layer.visible,
                picked: editor.selected.contains(&layer.id),
            };
            let press = ui.push_id(&layer.id, |ui| row.show(ui, t)).inner;
            if let Some(visible) = press.ticked {
                commands.push(update(editor, &layer.id, json!({"visible": visible})));
            }
            if press.words.clicked() {
                let add = ui.input(|i| i.modifiers.shift || i.modifiers.command);
                pick(editor, &layer.id, add);
            }
        }
    });
}

/// The edges to line `ids` up along, as two rows of buttons.
fn alignment(ui: &mut egui::Ui, editor: &LayerEditor, listing: &Listing, ids: &[&str], t: &Tokens, commands: &mut Commands) {
    section_head(ui, t, "Align", "");
    let hint = if ids.len() == 1 { "Against the frame" } else { "Against the selection" };
    let wide = ((ui.available_width() - t.space_xs * 2.0) / 3.0).floor();
    for row in ALIGN.chunks(3) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = t.space_xs;
            for (to, label) in row {
                if controls::button(*label).size(Size::Card).at_least(wide).show(ui, t).on_hover_text(hint).clicked() {
                    commands.extend(align_cmd(editor, listing, ids, *to));
                }
            }
        });
    }
}

/// The selected layer's fields, alignment, or (with nothing selected) the frame's.
pub(super) fn properties(ui: &mut egui::Ui, editor: &mut LayerEditor, listing: &Listing, frame: &FrameParams, t: &Tokens, commands: &mut Commands) {
    // A field still holding an edit stays on screen until it applies, even when the press that
    // took its focus also changed the selection.
    let held = editor.draft.as_ref().map(|(key, _)| key.as_str());
    let holder = held
        .and_then(|key| listing.layers.iter().filter(|l| key.strip_prefix(l.id.as_str()).is_some_and(|rest| rest.starts_with('.'))).max_by_key(|l| l.id.len()));
    let chosen: Vec<Layer> = match (held, holder) {
        (Some(key), _) if key.starts_with("frame.") => Vec::new(),
        (_, Some(layer)) => vec![layer.clone()],
        _ => selected(editor, listing).cloned().collect(),
    };
    // The layers the panel shows, which is the selection unless a held edit says otherwise.
    let ids: Vec<&str> = chosen.iter().map(|l| l.id.as_str()).collect();
    let [layer] = chosen.as_slice() else {
        if chosen.is_empty() {
            frame_properties(ui, editor, frame, t, commands);
            fonts_panel(ui, editor, listing, t, commands);
        } else {
            part_head(ui, t, &format!("{} layers selected", chosen.len()), &[]);
            alignment(ui, editor, listing, &ids, t, commands);
        }
        return;
    };
    let id = layer.id.clone();
    let key = |field: &str| format!("{id}.{field}");
    let mut set: Vec<Json> = Vec::new();
    part_head(ui, t, "Layer", &[]);
    if let Some(name) = text_field(ui, t, &mut editor.draft, &key("name"), "Name", &layer.name, false) {
        set.push(json!({"name": name}));
    }
    for (field, label, on) in [("visible", "Visible", layer.visible), ("locked", "Locked", layer.locked)] {
        let mut v = on;
        if switch(ui, t, label, &mut v) {
            set.push(json!({field: v}));
        }
    }
    content_fields(ui, editor, listing, layer, t, &mut set);
    section_head(ui, t, "Position", "");
    let draft = &mut editor.draft;
    ui.add_enabled_ui(!layer.locked, |ui| {
        let limit = layers::MAX_COORD;
        for row in [[("x", "X", layer.x, -limit), ("y", "Y", layer.y, -limit)], [("width", "W", layer.width, 1.0), ("height", "H", layer.height, 1.0)]] {
            pair(ui, t, row, |ui, (field, label, value, min)| {
                if let Some(v) = number(ui, t, draft, &key(field), label, value, min..=limit, 1.0, 1) {
                    set.push(json!({field: v}));
                }
            });
        }
        if let Some(v) = number(ui, t, draft, &key("rotation"), "Rotation", layer.rotation, -180.0..=180.0, 1.0, 1) {
            set.push(json!({"rotation": v}));
        }
        for (field, label, on) in [("flip_x", "Flip across", layer.flip_x), ("flip_y", "Flip down", layer.flip_y)] {
            let mut v = on;
            if switch(ui, t, label, &mut v) {
                set.push(json!({field: v}));
            }
        }
    });
    if let Some(v) = measure(ui, t, draft, &key("opacity"), "Opacity", (layer.opacity * 100.0).round(), 0.0..=100.0, 1.0, 0, "%") {
        set.push(json!({"opacity": v / 100.0}));
    }
    for change in set {
        commands.push(update(editor, &id, change));
    }
    alignment(ui, editor, listing, &ids, t, commands);
}

/// What a layer shows, and how.
fn content_fields(ui: &mut egui::Ui, editor: &mut LayerEditor, listing: &Listing, layer: &Layer, t: &Tokens, set: &mut Vec<Json>) {
    let id = layer.id.as_str();
    let key = |field: &str| format!("{id}.{field}");
    match &layer.content {
        Content::Text { text, font, size, line_spacing, tracking, align, color } => {
            section_head(ui, t, "Text", "");
            if let Some(v) = text_field(ui, t, &mut editor.draft, &key("text"), "Text", text, true) {
                set.push(json!({"content": {"text": v}}));
            }
            match font_choice(ui, t, font, &listing.fonts) {
                Some(Font::Named(v)) => set.push(json!({"content": {"font": v}})),
                Some(Font::File) => editor.add_font = Some(Some(id.to_owned())),
                None => {}
            }
            if let Some(why) = font_fallback(&editor.font_files, &listing.fonts, font) {
                caution(ui, t, &why);
            }
            // What the font lacks isn't known before it is read.
            if let Some(rendered) = editor.textures.get(id)
                && !editor.font_files.waits(&listing.fonts, font)
            {
                text_notes(ui, &rendered.report, t);
            }
            for (field, label, value, range, speed) in [
                ("size", "Size", *size, layers::MIN_TEXT_SIZE..=layers::MAX_TEXT_SIZE, 0.5),
                ("line_spacing", "Line spacing", *line_spacing, 0.5..=5.0, 0.01),
                ("tracking", "Tracking (em)", *tracking, -1.0..=2.0, 0.005),
            ] {
                if let Some(v) = number(ui, t, &mut editor.draft, &key(field), label, value, range, speed, 3) {
                    set.push(json!({"content": {field: v}}));
                }
            }
            let mut to = *align;
            if either(ui, t, "Lines", &mut to, &[(Align::Left, "Left"), (Align::Center, "Centre"), (Align::Right, "Right")]) {
                let word = match to {
                    Align::Left => "left",
                    Align::Center => "center",
                    Align::Right => "right",
                };
                set.push(json!({"content": {"align": word}}));
            }
            if let Some(Some(v)) = colour_field(ui, &mut editor.draft, &key("color"), "Colour", Some(color), t) {
                set.push(json!({"content": {"color": v}}));
            }
        }
        Content::Shape { shape, fill, stroke, stroke_width } => {
            section_head(ui, t, "Shape", "");
            let mut to = *shape;
            if either(ui, t, "Kind", &mut to, &[ShapeKind::Rectangle, ShapeKind::Ellipse, ShapeKind::Triangle].map(|kind| (kind, shape_label(kind)))) {
                set.push(json!({"content": {"shape": to}}));
            }
            if let Some(v) = colour_field(ui, &mut editor.draft, &key("fill"), "Fill", fill.as_deref(), t) {
                set.push(json!({"content": {"fill": v}}));
            }
            if let Some(v) = colour_field(ui, &mut editor.draft, &key("stroke"), "Outline", stroke.as_deref(), t) {
                set.push(json!({"content": {"stroke": v}}));
            }
            if let Some(v) = number(ui, t, &mut editor.draft, &key("stroke_width"), "Outline width", *stroke_width, 0.0..=layers::MAX_STROKE, 0.5, 1) {
                set.push(json!({"content": {"stroke_width": v}}));
            }
        }
        Content::Source { fit, .. } | Content::Image { fit, .. } => {
            section_head(ui, t, "Picture", "");
            let mut v = *fit;
            let row = controls::setting_row(ui, t, "Keep proportions", controls::Setting::Switch(&mut v), None);
            if row.on_hover_text("Fit the whole image in the box rather than stretching it").changed() {
                set.push(json!({"content": {"fit": v}}));
            }
        }
    }
}

fn frame_properties(ui: &mut egui::Ui, editor: &mut LayerEditor, frame: &FrameParams, t: &Tokens, commands: &mut Commands) {
    let (canvas, id) = (editor.canvas, editor.node);
    let param = |name: &str, value: Value| ("node.param_set", json!({"canvas": canvas, "id": id, "name": name, "value": param_json(value)}));
    part_head(ui, t, "Frame", &[]);
    if matches!(editor.target, Target::Slide(_)) {
        // Every slide shares the deck's frame, and slide edits are all `deck.*` commands.
        ui.label(Role::Label.text(format!("{} × {} pixels", frame.width, frame.height), t.text));
        note(ui, t, "Every slide shares this size; change it on the Deck card.");
        return;
    }
    let (min, max) = (f64::from(layers::MIN_FRAME), f64::from(layers::MAX_FRAME));
    for (name, label, value) in [("width", "Width", frame.width), ("height", "Height", frame.height)] {
        if let Some(v) = number(ui, t, &mut editor.draft, &format!("frame.{name}"), label, f64::from(value), min..=max, 4.0, 0) {
            commands.push(param(name, Value::Unsigned(nodecraft_types::Unsigned(v.round() as u64))));
        }
    }
    let colour = match &frame.colour {
        Some(Value::Text(text)) => text.clone(),
        _ => "#ffffff".into(),
    };
    if let Some(Some(v)) = colour_field(ui, &mut editor.draft, "frame.background", "Background", Some(&colour), t) {
        commands.push(param("background", Value::Text(v)));
    }
    if let Some(mut clear) = frame.transparent
        && switch(ui, t, "Transparent background", &mut clear)
    {
        commands.push(param("transparent", Value::Bool(clear)));
    }
    note(ui, t, "Pixels, 100 to 4096. Layers keep their place when the frame changes size.");
}

/// Two triangles covering `quad` (screen corners, clockwise from the box's top left) with the
/// whole of `texture`.
fn textured(texture: egui::TextureId, quad: [Pos2; 4], tint: Color32) -> egui::Shape {
    let mut mesh = egui::Mesh::with_texture(texture);
    let uv = [Pos2::new(0.0, 0.0), Pos2::new(1.0, 0.0), Pos2::new(1.0, 1.0), Pos2::new(0.0, 1.0)];
    for (pos, uv) in quad.into_iter().zip(uv) {
        mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: tint });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    egui::Shape::mesh(mesh)
}

/// The corners of the box `(u0, v0)..(u1, v1)` of `layer` on screen.
fn quad(stage: Stage, layer: &Layer, (u0, v0): (f64, f64), (u1, v1): (f64, f64)) -> [Pos2; 4] {
    [(u0, v0), (u1, v0), (u1, v1), (u0, v1)].map(|p| stage.screen(to_frame(layer, p)))
}

pub(super) fn draw_layer(painter: &egui::Painter, stage: Stage, layer: &Layer, art: Option<&Art>, t: &Tokens) {
    let tint = Color32::WHITE.gamma_multiply(layer.opacity.clamp(0.0, 1.0) as f32);
    let (w, h) = (layer.width, layer.height);
    match art {
        Some(Art::Image { texture: Some((texture, [iw, ih])), fit }) => {
            let (iw, ih) = (f64::from(*iw), f64::from(*ih));
            let (from, to) = if *fit && iw > 0.0 && ih > 0.0 {
                let s = (w / iw).min(h / ih);
                let (fw, fh) = (iw * s, ih * s);
                (((w - fw) / 2.0, (h - fh) / 2.0), ((w + fw) / 2.0, (h + fh) / 2.0))
            } else {
                ((0.0, 0.0), (w, h))
            };
            painter.add(textured(*texture, quad(stage, layer, from, to), tint));
        }
        Some(Art::Vector { texture: Some(texture), pad }) => {
            painter.add(textured(*texture, quad(stage, layer, (-pad, -pad), (w + pad, h + pad)), tint));
        }
        _ => {
            // Not drawable yet (an image still to run, or too large to preview): its box.
            let corners = quad(stage, layer, (0.0, 0.0), (w, h)).to_vec();
            painter.add(egui::Shape::convex_polygon(corners, t.card_fill.gamma_multiply(t.dim), egui::Stroke::new(t.stroke_hairline, t.panel_stroke)));
        }
    }
}

fn checker(painter: &egui::Painter, rect: Rect, t: &Tokens) {
    painter.rect_filled(rect, 0.0, t.card_fill);
    let cell = (t.body_size).max(4.0);
    let (cols, rows) = ((rect.width() / cell).ceil() as usize, (rect.height() / cell).ceil() as usize);
    for row in 0..rows.min(512) {
        for col in (row % 2..cols.min(512)).step_by(2) {
            let min = rect.min + Vec2::new(col as f32 * cell, row as f32 * cell);
            painter.rect_filled(Rect::from_min_size(min, Vec2::splat(cell)).intersect(rect), 0.0, t.panel_stroke);
        }
    }
}

/// What the pointer would take hold of at `p` (screen): a handle of the one selected layer, else
/// the topmost shown layer under it.
fn grip_at(editor: &LayerEditor, listing: &Listing, stage: Stage, p: Pos2, t: &Tokens) -> Option<(String, Grip)> {
    let reach = t.handle_radius;
    if let [id] = editor.selected.as_slice()
        && let Some(layer) = listing.layers.iter().find(|l| &l.id == id).filter(|l| !l.locked)
    {
        let offset = f64::from(t.layer_rotate_offset) / stage.scale;
        if stage.screen(rotate_handle(layer, offset)).distance(p) <= reach {
            return Some((id.clone(), Grip::Rotate));
        }
        if let Some(side) = CORNERS.iter().find(|side| stage.screen(corner(layer, **side)).distance(p) <= reach) {
            return Some((id.clone(), Grip::Corner(side.0, side.1)));
        }
    }
    let at = stage.frame(p);
    listing.layers.iter().rev().find(|l| l.visible && contains(l, at)).map(|l| (l.id.clone(), Grip::Move))
}

/// The [`stage`] in its place, if it has one now.
#[allow(clippy::too_many_arguments)]
pub(super) fn stage_in(
    ui: &mut egui::Ui,
    place: Option<Rect>,
    editor: &mut LayerEditor,
    listing: &Listing,
    art: &HashMap<String, Art>,
    frame: &FrameParams,
    t: &Tokens,
    commands: &mut Commands,
) {
    if let Some(place) = place {
        let id = ui.id().with("stage");
        let mut inner = ui.new_child(egui::UiBuilder::new().id(id).max_rect(place));
        stage(&mut inner, editor, listing, art, frame, t, commands);
    } else {
        // A window that got narrow under a gesture ends it, as Escape does.
        editor.drag = None;
    }
}

/// The frame and its layers, the selection with its handles, and pointer gestures.
#[allow(clippy::too_many_arguments)]
pub(super) fn stage(
    ui: &mut egui::Ui,
    editor: &mut LayerEditor,
    listing: &Listing,
    art: &HashMap<String, Art>,
    frame: &FrameParams,
    t: &Tokens,
    commands: &mut Commands,
) {
    let area = ui.available_rect_before_wrap();
    let (fw, fh) = (f64::from(listing.width.max(1)), f64::from(listing.height.max(1)));
    let room = area.shrink(t.space_l.min(area.size().min_elem() / 8.0));
    let scale = (f64::from(room.width()) / fw).min(f64::from(room.height()) / fh);
    if !scale.is_finite() || scale <= 0.0 {
        return;
    }
    editor.scale = scale;
    let size = Vec2::new((fw * scale) as f32, (fh * scale) as f32);
    let frame_rect = Rect::from_center_size(room.center(), size);
    let stage = Stage { origin: frame_rect.min, scale };
    editor.origin = frame_rect.min;
    let response = ui.interact(area, ui.id().with("layer_stage"), Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Layer stage"));

    // Gestures: press takes hold (and selects), drags move the copy, release stores it.
    let (pressed, down, pointer, shift, free, add) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.interact_pos(),
            i.modifiers.shift,
            i.modifiers.alt,
            i.modifiers.shift || i.modifiers.command,
        )
    });
    if pressed
        && response.hovered()
        && let Some(p) = pointer
    {
        match grip_at(editor, listing, stage, p, t) {
            Some((id, grip)) => {
                if grip == Grip::Move && !(editor.selected.contains(&id) && !add) {
                    pick(editor, &id, add);
                }
                let held: Vec<Layer> = if grip == Grip::Move {
                    selected(editor, listing).filter(|l| !l.locked).cloned().collect()
                } else {
                    listing.layers.iter().filter(|l| l.id == id).cloned().collect()
                };
                if !held.is_empty() {
                    editor.drag = Some(Drag { grip, start: stage.frame(p), now: held.clone(), before: held, guides: Vec::new() });
                }
            }
            None if !add => editor.selected.clear(),
            None => {}
        }
    }
    if down {
        if let (Some(drag), Some(p)) = (&mut editor.drag, pointer) {
            let others: Vec<&Layer> = listing.layers.iter().filter(|l| l.visible && drag.before.iter().all(|b| b.id != l.id)).collect();
            drag.update(stage.frame(p), &others, (fw, fh), f64::from(t.layer_snap_distance) / scale, shift, free);
        }
    } else if let Some(drag) = editor.drag.take()
        && drag.now != drag.before
    {
        commands.push(set_all(editor, listing, &drag.now));
    }

    // The frame, then each shown layer bottom first, as dragged.
    let painter = ui.painter().with_clip_rect(area);
    painter.rect_filled(area, 0.0, t.canvas_bg);
    if frame.transparent == Some(true) {
        checker(&painter, frame_rect, t);
    } else {
        let [r, g, b, _] = frame.background;
        painter.rect_filled(frame_rect, 0.0, Color32::from_rgb(r, g, b));
    }
    let moving = editor.drag.as_ref().map(|d| d.now.as_slice()).unwrap_or_default();
    let current = |l: &'_ Layer| moving.iter().find(|m| m.id == l.id).cloned().unwrap_or_else(|| l.clone());
    let inside = painter.with_clip_rect(frame_rect.intersect(area));
    for layer in listing.layers.iter().filter(|l| l.visible).map(current) {
        draw_layer(&inside, stage, &layer, art.get(&layer.id), t);
    }
    painter.rect_stroke(frame_rect, 0.0, egui::Stroke::new(t.stroke_hairline, t.panel_stroke), egui::StrokeKind::Outside);

    // Guides, the selection, and the handles of a single unlocked layer.
    if let Some(drag) = &editor.drag {
        for g in &drag.guides {
            let ends = match *g {
                Guide::X(x) => [area.top(), area.bottom()].map(|y| Pos2::new(stage.screen((x, 0.0)).x, y)),
                Guide::Y(y) => [area.left(), area.right()].map(|x| Pos2::new(x, stage.screen((0.0, y)).y)),
            };
            editor_frame::traced(&painter, ends.to_vec(), false, t.stroke_hairline, t);
        }
    }
    let outline = egui::Stroke::new(t.handle_stroke, t.accent);
    let chosen: Vec<Layer> = selected(editor, listing).map(current).collect();
    for layer in &chosen {
        let corners = quad(stage, layer, (0.0, 0.0), (layer.width, layer.height)).to_vec();
        editor_frame::traced(&painter, corners, true, outline.width, t);
    }
    if let [layer] = chosen.as_slice()
        && !layer.locked
    {
        let radius = t.port_radius;
        let top = stage.screen(corner(layer, (0.0, -1.0)));
        let knob = stage.screen(rotate_handle(layer, f64::from(t.layer_rotate_offset) / scale));
        // Round each handle, too, what stands out where its own edge doesn't.
        let around = outline.width / 2.0 + t.stroke_hairline;
        editor_frame::traced(&painter, vec![top, knob], false, outline.width, t);
        painter.circle_filled(knob, radius + around, t.accent_ink);
        painter.circle(knob, radius, t.handle_fill, outline);
        for side in CORNERS {
            let at = stage.screen(corner(layer, side));
            let handle = Rect::from_center_size(at, Vec2::splat(radius * 2.0));
            painter.rect_filled(handle.expand(around), 1.0, t.accent_ink);
            painter.rect(handle, 1.0, t.handle_fill, outline, egui::StrokeKind::Middle);
        }
    }

    if let Some(p) = response.hover_pos() {
        let icon = match editor.drag.as_ref().map(|d| d.grip).or_else(|| grip_at(editor, listing, stage, p, t).map(|(_, g)| g)) {
            Some(Grip::Move) => egui::CursorIcon::Move,
            Some(Grip::Corner(sx, sy)) if sx * sy > 0.0 => egui::CursorIcon::ResizeNwSe,
            Some(Grip::Corner(..)) => egui::CursorIcon::ResizeNeSw,
            Some(Grip::Rotate) => egui::CursorIcon::Alias,
            None => egui::CursorIcon::Default,
        };
        ui.ctx().set_cursor_icon(icon);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(rotation: f64, flip_x: bool) -> Layer {
        Layer {
            id: "a".into(),
            name: "A".into(),
            visible: true,
            locked: false,
            opacity: 1.0,
            x: 100.0,
            y: 50.0,
            width: 40.0,
            height: 20.0,
            rotation,
            flip_x,
            flip_y: false,
            content: shape_content(ShapeKind::Rectangle),
        }
    }

    #[test]
    fn a_layer_wider_than_the_largest_texture_renders_smaller_instead_of_panicking() {
        let ctx = egui::Context::default();
        let largest = ctx.input(|i| i.max_texture_side);
        let mut wide = layer(0.0, false);
        wide.width = largest as f64 * 1.5;
        wide.height = 400.0;
        wide.content = Content::Shape { shape: ShapeKind::Rectangle, fill: Some("#ff0000".into()), stroke: None, stroke_width: 0.0 };
        let rendered = render(&ctx, &wide, 1.0, &Fonts::default(), 0);
        let size = rendered.texture.map(|t| t.size()).unwrap();
        assert!(size[0] <= largest && size[1] <= largest, "{size:?}");
    }

    #[test]
    fn screen_geometry_matches_the_layer_transform() {
        for (rotation, flip) in [(0.0, false), (30.0, false), (-75.0, true)] {
            let l = layer(rotation, flip);
            let [a, b, c, d, e, f] = l.transform().as_coeffs();
            for p in [(0.0, 0.0), (40.0, 0.0), (13.0, 7.0)] {
                let ours = to_frame(&l, p);
                let theirs = (a * p.0 + c * p.1 + e, b * p.0 + d * p.1 + f);
                assert!((ours.0 - theirs.0).abs() < 1e-9 && (ours.1 - theirs.1).abs() < 1e-9, "{rotation} {p:?}");
                let back = to_box(&l, ours);
                assert!((back.0 - p.0).abs() < 1e-9 && (back.1 - p.1).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn a_corner_drag_keeps_the_opposite_corner_and_rotation_turns_about_the_centre() {
        let l = layer(30.0, false);
        let fixed = corner(&l, (-1.0, -1.0));
        let mut drag = Drag { grip: Grip::Corner(1.0, 1.0), start: corner(&l, (1.0, 1.0)), before: vec![l.clone()], now: vec![l.clone()], guides: Vec::new() };
        // Grown about the top-left corner: the far corner, rotated, lands where the pointer is.
        let grown = Layer { x: fixed.0 + rotate((40.0, 30.0), 30.0).0, y: fixed.1 + rotate((40.0, 30.0), 30.0).1, width: 80.0, height: 60.0, ..l.clone() };
        let target = corner(&grown, (1.0, 1.0));
        drag.update(target, &[], (400.0, 200.0), 0.0, false, true);
        let now = &drag.now[0];
        assert!((now.width - 80.0).abs() < 1e-9 && (now.height - 60.0).abs() < 1e-9, "{now:?}");
        let kept = corner(now, (-1.0, -1.0));
        assert!((kept.0 - fixed.0).abs() < 1e-9 && (kept.1 - fixed.1).abs() < 1e-9);

        let mut spin = Drag { grip: Grip::Rotate, start: (100.0, 0.0), before: vec![l.clone()], now: vec![l.clone()], guides: Vec::new() };
        spin.update((150.0, 50.0), &[], (400.0, 200.0), 0.0, false, true);
        assert!((spin.now[0].rotation - 120.0).abs() < 1e-9, "{}", spin.now[0].rotation);
        spin.update((150.0, 49.0), &[], (400.0, 200.0), 0.0, true, true);
        assert_eq!(spin.now[0].rotation, 120.0, "Shift snaps to 15°");
    }

    #[test]
    fn moving_snaps_edges_and_centres_to_the_frame_and_other_layers() {
        let l = layer(0.0, false);
        let other = Layer { id: "b".into(), x: 300.0, ..layer(0.0, false) };
        let mut drag = Drag { grip: Grip::Move, start: (100.0, 50.0), before: vec![l.clone()], now: vec![l], guides: Vec::new() };
        // The centre (197) meets the frame's (200), and the top edge (42) the other layer's (40).
        drag.update((197.0, 52.0), &[&other], (400.0, 200.0), 4.0, false, false);
        assert_eq!((drag.now[0].x, drag.now[0].y), (200.0, 50.0));
        assert_eq!(drag.guides.len(), 2);
        // The right edge (278) meets the other layer's left edge (280); nothing is near in y.
        drag.update((258.0, 80.0), &[&other], (400.0, 200.0), 4.0, false, false);
        assert_eq!((drag.now[0].x, drag.now[0].y, drag.guides.len()), (260.0, 80.0, 1));
        // Alt moves freely.
        drag.update((258.0, 80.0), &[&other], (400.0, 200.0), 4.0, false, true);
        assert_eq!((drag.now[0].x, drag.guides.len()), (258.0, 0));
    }
}
