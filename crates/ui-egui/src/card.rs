//! Graph-backed cards. Widgets keep only drafts; all accepted edits become engine commands.
use crate::stock::{StockChoice as _, StockUi as _};
use crate::{
    canvas::CanvasView,
    history::{self, HistoryIntent},
    noodle::{self, Side},
    theme::Tokens,
};
use egui::{FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use nodecraft_graph::{Node, Position};
use nodecraft_nodes::NodeDescriptor;
use nodecraft_types::{Integer, Modality, NodeId, Number, ParamControl, Unsigned, Value};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashSet},
};

mod chips;
pub(crate) mod connected;
pub(crate) mod generate;
mod layout;
#[cfg(test)]
mod layout_tests;
pub(crate) mod listed;
pub(crate) mod mention;
pub(crate) mod overview;
pub use generate::Roles;
pub use listed::Listed;

pub const BODY_MIN_ZOOM: f32 = 0.55;
/// What hovering a card's controls says while they are too small to take clicks (#1114).
pub const ZOOM_TO_EDIT: &str = "Zoom in to edit, or use the inspector";

/// The canvas zoom below which a card's controls take no clicks (#1114): where a control row,
/// `body_size + control_gap` world points tall, would be under `control_min_screen` on screen.
pub fn edit_min_zoom(t: &Tokens) -> f32 {
    let row = t.body_size + t.control_gap;
    let zoom = t.control_min_screen / row;
    if zoom.is_finite() && zoom > 0.0 { zoom } else { BODY_MIN_ZOOM }
}
/// What a speech card with no sound yet shows where its sound will play (#875).
pub const NO_SOUND: &str = "No sound yet";
/// What a generation card with no model says where its model goes.
pub const NO_MODEL: &str = "No model chosen";
pub const MIN_TEXT_PX: f32 = 5.0;

#[derive(Default)]
pub struct EditorState {
    title: Option<Draft>,
    text: BTreeMap<String, Draft>,
    sliders: BTreeMap<String, SliderDraft>,
    error: Option<(EditTarget, String)>,
    pub hidden_dirty: bool,
    choices: HashSet<egui::Id>,
    draft_limit: Option<usize>,
    focus_request: Option<egui::Id>,
    text_ids: BTreeMap<String, egui::Id>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum EditTarget {
    Title,
    Parameter(String),
}
struct SliderDraft {
    original: f64,
    value: f64,
}
struct Draft {
    original: String,
    text: String,
    focus: bool,
    was_focused: bool,
}

pub enum Intent {
    InspectLocalText(usize),
    Move(Position),
    Title(String),
    Parameter {
        name: String,
        value: Option<Value>,
    },
    Model,
    /// Review changing to this model, the one that replaces a model its provider switches off.
    ReplaceModel(String),
    History(HistoryIntent),
    /// Quote a run of this card and ask before starting it (#83).
    Generate,
    /// Record the answer a cancelled or failed run left on this text card (#504).
    KeepPartial,
    /// Let that answer go.
    DiscardPartial,
    /// Play, pause or scrub the card's video (#105); view state, not an edit.
    Video(crate::video::VideoIntent),
    /// Play, pause or seek the card's sound (#106); view state, not an edit.
    Audio(crate::audio::AudioIntent),
    /// Bring a plugin card to its plugin's current version (#173).
    Migrate,
    /// Make this many variations a run (#81).
    Variations(u64),
    /// Put this canvas's extra variations on cards beside their source, or in its history (#808).
    VariationCards(bool),
    /// Reuse an identical earlier result instead of running again, or run fresh each time (#1059).
    Cache(bool),
    /// Choose a folder whose files replace the ones this Folder card holds.
    ImportFolder,
    /// Choose the folder an Export to folder card writes into (#746): a person's grant.
    ChooseExportFolder,
    /// Write what an Export to folder card describes into its chosen folder (#746).
    Export,
    /// Whether exported images hold their recipe from now on, everywhere.
    IncludeRecipe(bool),
    /// Show the recipes an Export to folder card's images would hold.
    PreviewRecipe,
}

/// What a Folder card holds and gives: "12 of 40 images from Shoot".
pub fn folder_summary(node: &Node) -> String {
    use nodecraft_nodes::folder;
    let (stored, selected) = match (folder::stored(node), folder::selected(node)) {
        (Ok(stored), Ok(selected)) => (stored.len(), selected.len()),
        (Err(error), _) | (_, Err(error)) => return error.message,
    };
    if stored == 0 {
        return "Drop a folder here, or import one.".into();
    }
    let kind = match folder::modality(node) {
        Ok(nodecraft_types::Modality::Image) => "images",
        Ok(nodecraft_types::Modality::Video) => "videos",
        Ok(nodecraft_types::Modality::Audio) => "sounds",
        Ok(nodecraft_types::Modality::Mesh) => "3D models",
        Ok(nodecraft_types::Modality::Document) => "PDFs",
        _ => "files",
    };
    let name: String = folder::folder_name(node).chars().take(48).collect();
    let from = if name.is_empty() { String::new() } else { format!(" from {name}") };
    if selected == stored { format!("{stored} {kind}{from}") } else { format!("{selected} of {stored} {kind}{from}") }
}
pub struct CardResponse {
    pub response: egui::Response,
    /// Includes interactive media bodies so their secondary click opens the card menu too.
    pub(crate) context: egui::Response,
    pub(crate) save_hit: Option<crate::result_save::Hit>,
    pub intents: Vec<Intent>,
    /// Port handles by side and port name, for starting and rerouting noodles.
    pub ports: Vec<(Side, String, egui::Response)>,
}

pub fn text_px(size: f32, zoom: f32) -> Option<f32> {
    let px = (size * zoom).round();
    (px.is_finite() && px >= MIN_TEXT_PX).then_some(px)
}
/// Pointer slop around a port, in screen points, so small dots stay easy to grab when zoomed out.
pub const PORT_HIT: f32 = 10.0;

/// Automatic titles are derived view data, never written back during rendering.
pub fn title(node: &Node, descriptor: Option<&NodeDescriptor>) -> String {
    // A plugin card whose plugin is missing still knows what it was.
    let lock = descriptor.is_none().then(|| nodecraft_engine::plugin_runtime::PluginLock::of(node)).flatten();
    let fallback = || descriptor.map_or_else(|| lock.as_ref().map_or("Unknown node", |l| l.label.as_str()), |d| d.label.as_str());
    let text = if node.title.trim().is_empty() {
        ["prompt", "text"]
            .into_iter()
            .find_map(|name| match node.params.get(name) {
                Some(Value::Text(text)) => Some(text.as_str()),
                _ => None,
            })
            .unwrap_or_else(fallback)
    } else {
        &node.title
    };
    let prefix = nodecraft_nodes::mention::display_start(text, 256);
    let line = prefix.lines().find(|line| !line.trim().is_empty()).unwrap_or_else(fallback).trim();
    let mut chars = line.chars();
    let mut clipped: String = chars.by_ref().take(64).collect();
    if chars.next().is_some() {
        clipped.push('…');
    }
    clipped
}

/// Whether this card's own result is media (#321), read from the ports its kind declares rather
/// than from a list of kind ids: an image, video, audio or 3D output makes a media card, so the
/// media kinds the catalogue doesn't offer yet are covered when they arrive. A text or document
/// card is not a media card, and `H` leaves its prompt composer alone.
pub(crate) fn media_card(descriptor: Option<&NodeDescriptor>) -> bool {
    descriptor
        .is_some_and(|d| d.outputs.iter().any(|port| matches!(port.port_type.modality, Modality::Image | Modality::Video | Modality::Audio | Modality::Mesh)))
}

/// Position-independent logical metrics, including the node's history strip.
/// Never recover these by subtracting large coordinates.
pub fn world_size(node: &Node, descriptor: Option<&NodeDescriptor>, t: &Tokens) -> Vec2 {
    layout::Metrics::of(node, descriptor, t).size(t)
}
pub fn world_rect(node: &Node, descriptor: Option<&NodeDescriptor>, t: &Tokens) -> Rect {
    Rect::from_min_size(Pos2::new(node.pos.x, node.pos.y), world_size(node, descriptor, t))
}

/// Logical metrics for a descriptor and roles already admitted from the same node contract.
/// This performs no contract lookup. Without roles the descriptor-only conservative budget
/// is retained, including a possible count parameter row.
pub fn world_size_with_roles(node: &Node, descriptor: Option<&NodeDescriptor>, roles: Option<&Roles>, t: &Tokens) -> Vec2 {
    layout::Metrics::with_roles(node, descriptor, roles, t).size(t)
}

pub fn world_rect_with_roles(node: &Node, descriptor: Option<&NodeDescriptor>, roles: Option<&Roles>, t: &Tokens) -> Rect {
    Rect::from_min_size(Pos2::new(node.pos.x, node.pos.y), world_size_with_roles(node, descriptor, roles, t))
}

pub struct CardView<'a> {
    pub descriptor: Option<&'a NodeDescriptor>,
    /// Saved inputs or a checked, warning-free additive migration preview.
    pub inputs: &'a [nodecraft_graph::Port],
    pub visible: Option<&'a BTreeSet<String>>,
    /// Resolved editability; disabling retains field drafts.
    pub enabled: Option<&'a BTreeSet<String>>,
    pub preview_pos: Option<Position>,
    /// The node's images, when it has any (#386): one row per batch item of a fanned result
    /// (#519), else one row; and how many images the result holds, shown or not.
    pub images: (Vec<Vec<crate::preview::Preview>>, usize),
    /// Rows and columns to draw over the image while a split is being picked (#337), with the
    /// image's full size when known (so lines fall where the split will cut).
    pub grid: Option<(u32, u32, Option<[u32; 2]>)>,
    /// The parameters a generation card's composer draws itself (#83).
    pub roles: Option<&'a Roles>,
    /// The enabled parameters drawn from a run-time option list (#676), and the lists the
    /// host has fetched.
    pub listed: Option<&'a BTreeMap<String, Listed>>,
    pub lists: Option<&'a nodecraft_types::OptionLists>,
    /// A wire feeds the card's prompt port (#84).
    pub prompt_wired: bool,
    /// Whether the card may draw its prompt overlay at all (#321). `H` clears this to hide the
    /// overlays on media cards for a clean board; it is view state, and only a media card obeys
    /// it: a text card's composer is its editor, not an overlay, so it is never hidden.
    pub prompt_overlay: bool,
    /// How many Elements go by each lowercased name, for the prompt's mention hint (#104).
    pub elements: &'a std::collections::BTreeMap<String, usize>,
    /// The cards on the canvas, for the prompt's `@` mentions (#505).
    pub mentions: &'a [mention::Candidate],
    /// Why the card's mentions block its run, when they do (#505).
    pub mention_blocked: Option<&'a str>,
    /// A text card's answer still arriving, or cut short (#504).
    pub partial: Option<generate::Partial<'a>>,
    /// The media wired into a text card, shown above its answer (#84): the tiles the host
    /// prepared, and how many assets are connected in all.
    pub connected: (Vec<connected::Thumb>, usize),
    pub(crate) local_text: Option<&'a [crate::text_preview::Row]>,
    /// The node's video and its player, when it has one (#105).
    pub video: Option<crate::video::VideoView>,
    /// The node's sound and its player, when it has one (#106).
    pub audio: Option<crate::audio::AudioView>,
    /// The node's 3D model, when it has one (#111).
    pub mesh: Option<crate::mesh_view::CardMesh<'a>>,
    /// A plugin card its plugin's current version would change (#173): another version's
    /// ports, lock or settings.
    pub outdated: bool,
    /// Where the canvas puts extra variations, and whether this card pins a seed (#808).
    pub variations: generate::Variations,
    /// The name of the folder a person chose for an Export to folder card (#746), when one is
    /// chosen in this window. View state: the project never holds it.
    pub export_folder: Option<String>,
    /// Whether exported images hold their recipe: the person's setting, not the card's.
    pub include_recipe: bool,
    /// The canvas and node kinds, so each port can name what it is connected to for screen
    /// readers (#1109). Without them a port names only itself and its card.
    pub links: Option<PortLinks<'a>>,
}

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

/// Positive distances outside the body, including the clipped title/UNSAVED notice and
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

pub fn show(
    parent: &mut egui::Ui,
    view: &CanvasView,
    node: &Node,
    card: CardView<'_>,
    editor: &mut EditorState,
    selected: bool,
    t: &Tokens,
) -> Option<CardResponse> {
    let CardView {
        descriptor,
        inputs,
        visible,
        enabled,
        preview_pos,
        images,
        grid,
        roles,
        listed: listed_params,
        lists,
        prompt_wired,
        prompt_overlay,
        elements,
        mentions,
        mention_blocked,
        partial,
        connected: connected_media,
        local_text,
        video,
        audio,
        mesh,
        outdated,
        variations,
        export_folder,
        include_recipe,
        links,
    } = card;
    let (images, video, audio, mesh) =
        if crate::text_preview::eligible(descriptor) { ((Vec::new(), 0), None, None, None) } else { (images, video, audio, mesh) };
    let composer = descriptor.filter(|d| generate::has_composer(node, d));
    // `H` hides the prompt overlay on media cards only (#321). The overlay is the composer frame
    // (#83): its prompt, its variation counter and its submit arrow. Hiding it is painting only —
    // the card keeps its size, every shortcut keeps working, and the composer's own parameters
    // stay out of the parameter list rather than moving down the card, which is what makes the
    // card clean. A text card's composer is its editor rather than an overlay over a result, so
    // it is never hidden.
    let draw_composer = composer.filter(|_| prompt_overlay || !media_card(descriptor));
    let origin = parent.max_rect().min;
    let mut rect = world_rect_with_roles(node, descriptor, roles, t);
    if let Some(pos) = preview_pos {
        rect = rect.translate(Vec2::new(pos.x - node.pos.x, pos.y - node.pos.y));
    }
    let screen = view.rect_to_screen(origin, rect);
    let extent = screen.expand(cull_margin(t, view.zoom));
    if !parent.clip_rect().intersects(extent) {
        editor.mark_hidden();
        return None;
    }
    let layer = egui::LayerId::new(parent.layer_id().order, parent.id().with(("node_layer", node.id)));
    parent.ctx().set_sublayer(parent.layer_id(), layer);
    let transform = egui::emath::TSTransform::new(origin.to_vec2() + view.pan, view.zoom);
    parent.ctx().set_transform_layer(layer, transform);
    let label_rect = Rect::from_min_size(
        rect.left_top() - Vec2::new(0.0, outer_insets(t, view.zoom, false).1),
        Vec2::new(rect.width(), t.caps_size.max(t.title_min_screen_px / view.zoom) + t.control_gap),
    );
    let mut ui = parent.new_child(egui::UiBuilder::new().id_salt(("node", node.id)).layer_id(layer).max_rect(rect.union(label_rect)));
    // Egui layer transforms affect painting and pointer input, but AccessKit bounds remain
    // in world coordinates. Transform the card's accessibility subtree as well.
    ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
        node.set_transform(egui::accesskit::Affine::new([
            view.zoom as f64,
            0.0,
            0.0,
            view.zoom as f64,
            transform.translation.x as f64,
            transform.translation.y as f64,
        ]));
    });
    ui.set_clip_rect(transform.inverse() * parent.clip_rect());
    ui.style_mut().override_font_id = Some(FontId::proportional(t.body_size));
    ui.style_mut().spacing.item_spacing = Vec2::splat(t.control_gap);
    // Match the pure row metrics rather than inheriting host-dependent widget heights.
    ui.style_mut().spacing.interact_size.y = t.body_size + t.control_gap;
    // A row is exactly that tall whatever the font's own line is: the card's height counts on it.
    let around = ((ui.spacing().interact_size.y - ui.text_style_height(&egui::TextStyle::Button)) / 2.0).clamp(0.0, t.control_vertical_padding);
    ui.style_mut().spacing.button_padding = Vec2::new(t.space_xs, around);
    ui.style_mut().spacing.icon_width = t.icon_size;
    ui.style_mut().spacing.icon_spacing = t.space_xs;
    let response = ui.interact(rect, ui.id().with("card"), Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), format!("Node {}", title(node, descriptor))));
    if response.clicked() {
        response.request_focus();
    }
    let mut intents = Vec::new();
    let mut context = response.clone();
    let mut save_hit = None;
    // This is geometry for an already-owned context click, not a hover affordance. A popup's
    // sizing pass can already cover the card, making rect_contains_pointer return false.
    let save_pointer = ui.ctx().pointer_interact_pos().map(|point| transform.inverse() * point);
    if response.dragged_by(egui::PointerButton::Primary) {
        let delta = response.drag_delta();
        let pos = Position { x: preview_pos.unwrap_or(node.pos).x + delta.x, y: preview_pos.unwrap_or(node.pos).y + delta.y };
        if delta != Vec2::ZERO && pos.x.is_finite() && pos.y.is_finite() {
            intents.push(Intent::Move(pos));
        }
    }
    let stroke = if selected {
        t.card_stroke_selected
    } else if response.hovered() {
        t.card_stroke_hover
    } else {
        t.card_stroke
    };
    ui.painter().rect(rect, t.card_radius, t.card_fill, Stroke::new(t.stroke_hairline / view.zoom, stroke), StrokeKind::Inside);
    // Which card Enter acts on, when focus came from the keyboard (#1108).
    crate::focus::ring_if_focused(&ui, ui.painter(), &response, rect, f32::from(t.card_radius), 1.0 / view.zoom, t);

    {
        let px = (t.caps_size * view.zoom).round().max(t.title_min_screen_px);
        if editor.title.as_ref().is_some_and(|draft| draft.original != node.title && draft.text == draft.original) {
            editor.title = None;
        }
        if let Some(draft) = &mut editor.title {
            let edit = egui::TextEdit::singleline(&mut draft.text)
                .id(ui.id().with("title_edit"))
                .font(FontId::monospace(px / view.zoom))
                .char_limit(4096)
                .hint_text("Automatic title");
            let r = ui.field(|ui| ui.put(label_rect, edit));
            if draft.focus {
                r.request_focus();
                draft.focus = false;
            }
            let owned_focus = r.has_focus() || r.lost_focus() || draft.was_focused;
            let cancel = owned_focus && ui.input(|i| i.key_pressed(egui::Key::Escape));
            let submit = owned_focus && ui.input(|i| i.key_pressed(egui::Key::Enter));
            draft.was_focused = r.has_focus();
            if cancel {
                editor.title = None;
                r.surrender_focus();
            } else if (r.lost_focus() || submit) && draft.text != draft.original {
                intents.push(Intent::Title(draft.text.clone()));
                r.surrender_focus();
            } else if r.lost_focus() {
                editor.title = None;
            }
        } else {
            let label = title(node, descriptor).to_uppercase();
            let label = if editor.hidden_dirty { format!("{label} • UNSAVED") } else { label };
            let r = ui.interact(label_rect, ui.id().with("title"), Sense::click());
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), format!("Rename {label}")));
            crate::focus::ring_if_focused(&ui, ui.painter(), &r, label_rect, 0.0, 1.0 / view.zoom, t);
            let mut job = egui::text::LayoutJob::simple_singleline(label, FontId::monospace(px / view.zoom), t.text_muted);
            job.wrap = egui::text::TextWrapping { max_width: label_rect.width(), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
            let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
            ui.painter().with_clip_rect(label_rect.intersect(ui.clip_rect())).galley(label_rect.left_top(), galley, t.text_muted);
            // Enter on a focused generation card generates; elsewhere it renames, as F2 does.
            let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
            let focused = r.has_focus() || response.has_focus();
            if composer.is_some() && focused && enter {
                intents.push(Intent::Generate);
            } else if r.double_clicked() || focused && (enter || ui.input(|i| i.key_pressed(egui::Key::F2))) {
                editor.title = Some(Draft { original: node.title.clone(), text: node.title.clone(), focus: true, was_focused: false });
            }
            r.on_hover_text("Double-click or press F2 to rename. Clear the title to use the prompt.");
        }
    }
    editor.hide_fields(visible);
    if view.zoom >= BODY_MIN_ZOOM {
        // Below the editing zoom the body's controls are too small to aim at (#1114): they keep
        // their look but take no clicks, which fall to the card; the wheel pans the canvas and
        // hovering the controls says to zoom in. A drag already under way (a slider, a scrubber)
        // keeps its control until released, so zooming out mid-drag still commits it.
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("card-body").max_rect(ui.max_rect()));
        let other_drag = ui.ctx().dragged_id().or_else(|| ui.ctx().drag_stopped_id()).is_some_and(|id| id != response.id);
        if view.zoom < edit_min_zoom(t) && !other_drag {
            crate::stock::inert(&mut ui);
        }
        let mut inner = rect.shrink(t.card_padding);
        let metrics = layout::Metrics::with_roles(node, descriptor, roles, t);
        let strip = metrics.history;
        if strip > 0.0 {
            // The card reserves `strip`; the strip itself sits on the card's bottom edge.
            let (params, reserved) = inner.split_top_bottom_at_y(inner.bottom() - strip);
            inner = params;
            let height = history::height(t).min(reserved.height());
            let results = Rect::from_min_max(Pos2::new(reserved.left(), reserved.bottom() - height), reserved.max);
            let mut strip_ui = ui.new_child(egui::UiBuilder::new().id_salt("history").max_rect(results));
            strip_ui.set_clip_rect(results.intersect(ui.clip_rect()));
            if let Some(intent) = history::strip(&mut strip_ui, node, response.has_focus(), t) {
                intents.push(Intent::History(intent));
            }
        }
        if node.kind == nodecraft_nodes::deck::ID && metrics.preview > 0.0 {
            // The shell paints cached live slide thumbnails in this reserved preview area.
            let (_, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.preview);
            inner = rest;
        } else if !images.0.is_empty() && metrics.preview > 0.0 {
            let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.preview);
            inner = rest;
            let area = area.shrink2(Vec2::new(0.0, t.control_gap));
            if save_pointer.is_some_and(|point| area.contains(point)) {
                save_hit = Some(crate::result_save::Hit::Image(0, 0));
            }
            match images.0.as_slice() {
                [row] if row.len() == 1 && images.1 == 1 => {
                    if let Some(image) = row.first() {
                        show_image(&mut ui, area, image, grid, t);
                    }
                }
                // Picking a split shows the image it cuts, with its grid.
                rows if grid.is_some() => {
                    if let Some(image) = rows.first().and_then(|row| row.first()) {
                        show_image(&mut ui, area, image, grid, t);
                    }
                }
                rows => save_hit = gallery(&mut ui, area, rows, images.1, save_pointer, t),
            }
        } else if let Some(video) = &video {
            let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.preview);
            inner = rest;
            show_video(&mut ui, area.shrink2(Vec2::new(0.0, t.control_gap)), video, &mut intents, t);
            if save_pointer.is_some_and(|point| area.contains(point)) {
                save_hit = Some(crate::result_save::Hit::Video);
            }
        } else if let Some(audio) = &audio {
            let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.preview);
            inner = rest;
            context = context.union(show_audio(&mut ui, area.shrink2(Vec2::new(0.0, t.control_gap)), audio, &mut intents, t));
            if save_pointer.is_some_and(|point| area.contains(point)) {
                save_hit = Some(crate::result_save::Hit::Audio);
            }
        } else if let Some(mesh) = mesh {
            let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.preview);
            inner = rest;
            context = context.union(crate::mesh_view::show(&mut ui, area.shrink2(Vec2::new(0.0, t.control_gap)), view.zoom, mesh, t));
            if save_pointer.is_some_and(|point| area.contains(point)) {
                save_hit = Some(crate::result_save::Hit::Mesh);
            }
        } else if node.kind == nodecraft_nodes::generation::AUDIO_KIND {
            // The room `world_size` keeps for the sound to come.
            let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.preview);
            inner = rest;
            show_audio(&mut ui, area.shrink2(Vec2::new(0.0, t.control_gap)), &crate::audio::AudioView::Unavailable(NO_SOUND), &mut intents, t);
        } else if metrics.preview > 0.0 {
            let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.preview);
            inner = rest;
            show_image(&mut ui, area.shrink2(Vec2::new(0.0, t.control_gap)), &crate::preview::Preview::Unavailable("No preview yet"), None, t);
        }
        if crate::text_preview::eligible(descriptor) {
            let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.answer);
            inner = rest;
            if let Some(row) = crate::text_preview::show(&mut ui, area.shrink2(Vec2::new(0.0, t.control_gap)), local_text, t) {
                intents.push(Intent::InspectLocalText(row));
            }
        } else if node.kind == nodecraft_nodes::generation::TEXT_KIND {
            let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.answer);
            inner = rest;
            let area = connected::show(&mut ui, area.shrink2(Vec2::new(0.0, t.control_gap)), &connected_media.0, connected_media.1, view.zoom, t);
            generate::answer(&mut ui, area, generate::answer_of(node), partial, &mut intents, t);
        }
        // The controls, below any preview: where hovering at overview zoom gives the hint.
        let controls = inner;
        if let Some(d) = draw_composer {
            inner = generate::show(
                &mut ui,
                inner,
                generate::Composer {
                    node,
                    wired: prompt_wired,
                    descriptor: d,
                    roles,
                    visible,
                    enabled,
                    elements,
                    mentions,
                    blocked: mention_blocked,
                    variations,
                },
                editor,
                &mut intents,
                t,
            );
        }
        // Owned either way: with the overlay hidden these parameters are simply not shown, which
        // is the point of a clean board (#321).
        let own = |name: &str| generate::owns_parameter(composer.is_some(), roles, name);
        let mut body = ui.new_child(egui::UiBuilder::new().id_salt("body").max_rect(inner));
        body.set_clip_rect(inner.intersect(ui.clip_rect()));
        // Under the controls, so the card layer's hit test says when the pointer is over the body.
        let viewport_height = inner.height().min(metrics.parameters);
        let wheel = body.interact(Rect::from_min_size(inner.min, Vec2::new(inner.width(), viewport_height)), body.id().with("wheel"), Sense::hover());
        let parameters = egui::ScrollArea::vertical().id_salt("parameters").max_height(viewport_height).auto_shrink([false, false]).show(&mut body, |ui| {
            ui.set_width(inner.width());
            // Another version's ports or settings may not fit this one's schema at all.
            if outdated {
                ui.label(egui::RichText::new("This card was made with another version of its plugin.").color(t.text_muted));
                if ui.button("Update card").clicked() {
                    intents.push(Intent::Migrate);
                }
            }
            match descriptor {
                None if outdated => {}
                None if let Some(lock) = nodecraft_engine::plugin_runtime::PluginLock::of(node) => {
                    ui.label(missing_plugin(&lock));
                }
                None => {
                    ui.label("This node kind or its controls are unavailable. Check its schema and view cache budget.");
                    if nodecraft_engine::generation_catalog::GenerationCatalog::is_model_selector(&node.kind, nodecraft_nodes::generation::MODEL)
                        && ui.button("Choose supported model…").clicked()
                    {
                        intents.push(Intent::Model);
                    }
                }
                Some(d) => {
                    if node.kind == nodecraft_nodes::folder::ID {
                        ui.label(folder_summary(node));
                        let label =
                            if nodecraft_nodes::folder::stored(node).is_ok_and(|files| files.is_empty()) { "Import folder…" } else { "Import again…" };
                        if ui.button(label).on_hover_text("Choose a folder; its files replace the ones this card holds").clicked() {
                            intents.push(Intent::ImportFolder);
                        }
                    }
                    if node.kind == nodecraft_nodes::export::ID {
                        export_controls(ui, export_folder.as_deref(), include_recipe, &mut intents, t);
                    }
                    for spec in &d.params.params {
                        if !visible.is_some_and(|visible| visible.contains(&spec.name)) || own(&spec.name) {
                            continue;
                        }
                        // A workflow card's model is fixed: it runs the workflow it holds.
                        if node.kind == nodecraft_nodes::comfy_workflow::ID && spec.name == nodecraft_nodes::comfy_workflow::MODEL {
                            continue;
                        }
                        ui.push_id(&spec.name, |ui| {
                            let label = ui.add_sized(
                                [ui.available_width(), t.body_size + t.control_gap],
                                egui::Label::new(egui::RichText::new(&spec.label).color(t.text_muted)).truncate().halign(egui::Align::LEFT),
                            );
                            let label = if let Some(description) = &spec.description { label.on_hover_text(description) } else { label };
                            let value = node.params.get(&spec.name).or(spec.default.as_ref());
                            let editable = enabled.is_none_or(|names| names.contains(&spec.name));
                            if nodecraft_engine::generation_catalog::GenerationCatalog::is_model_selector(&node.kind, &spec.name) {
                                // A card whose saved model is known gets that model's schema, whose
                                // model parameter names it as the default; the plain one doesn't.
                                let current = match value {
                                    None => NO_MODEL.to_owned(),
                                    Some(Value::Text(id)) if spec.default.is_some() => id.clone(),
                                    Some(Value::Text(id)) => format!("Unavailable: {id}"),
                                    Some(_) => "Unavailable saved model".to_owned(),
                                };
                                let preview: String = current.chars().take(t.preview_chars).collect();
                                ui.add_sized([ui.available_width(), t.body_size + t.control_gap], egui::Label::new(&preview).truncate());
                                if ui
                                    .add_enabled(editable, egui::Button::new(if value.is_none() { "Choose model…" } else { "Change model…" }))
                                    .labelled_by(label.id)
                                    .on_hover_text(&preview)
                                    .on_disabled_hover_text(format!("{preview}\n\nThe model can't be changed here right now"))
                                    .clicked()
                                {
                                    intents.push(Intent::Model);
                                }
                            } else {
                                let list = listed_params.and_then(|listed| listed.get(&spec.name));
                                // A stored value of another type (a hand-edited project) keeps the
                                // ordinary control, which shows it as it is.
                                let text = value.is_none_or(|value| matches!(value, Value::Text(_)));
                                let choices = list.filter(|_| text).and_then(|list| list.choices(lists));
                                // A stored copy of the default (a new card stores its defaults) is not an override.
                                let overridden = node.params.get(&spec.name).is_some_and(|stored| spec.default.as_ref() != Some(stored));
                                let changed = match choices {
                                    Some(choices) => ui.add_enabled_ui(editable, |ui| listed::picker(ui, choices, value, overridden, label.id, t)).inner,
                                    None if editable => control(ui, &spec.control, value, &spec.name, editor, label.id, t),
                                    None => ui.add_enabled_ui(false, |ui| control(ui, &spec.control, value, &spec.name, editor, label.id, t)).inner,
                                };
                                if let Some(hint) = list.filter(|_| text && choices.is_none()).and_then(Listed::hint) {
                                    ui.label(egui::RichText::new(hint).color(t.text_muted).small());
                                }
                                if editable && let Some(value) = changed {
                                    intents.push(Intent::Parameter { name: spec.name.clone(), value });
                                }
                            }
                        });
                    }
                }
            }

            if let Some((_, error)) = &editor.error {
                crate::feedback::inline_error(ui, t, error);
            }
        });
        // Inner regions (a long text field) have taken their share already; this body takes what
        // it can of the rest and the canvas pans by whatever remains (#413).
        crate::scroll_chain::take(&body, wheel.contains_pointer(), &parameters, [false, true]);
        let over_controls = save_pointer.is_some_and(|point| controls.contains(point));
        if !ui.is_enabled() && view.zoom < edit_min_zoom(t) && response.hovered() && over_controls {
            // The disabled controls pass the pointer to the card, so the hint is the card's.
            response.clone().on_hover_text(ZOOM_TO_EDIT);
        }
    }
    if view.zoom < BODY_MIN_ZOOM {
        overview::show(&ui, rect, node, descriptor, images.0.first().and_then(|row| row.first()), view.zoom, t);
        editor.mark_hidden();
    }
    let mut ports = Vec::new();
    let hit = PORT_HIT / view.zoom;
    for (index, port) in inputs.iter().enumerate() {
        let c = noodle::anchor(rect, Side::Input, index, inputs.len());
        let radius = t.port_radius.max(t.port_min_radius / view.zoom);
        ui.painter().circle(c, radius, t.card_fill, Stroke::new(t.port_stroke / view.zoom, t.wire(port.port_type.modality)));
        let r = ui.interact(port_hit_rect(rect, c, radius + hit, index, inputs.len()), ui.id().with(("in", &port.name)), Sense::drag());
        r.widget_info(|| port_info(links, node, Side::Input, port, descriptor));
        if r.has_focus() {
            focus_ring(&ui, c, radius, view.zoom, t);
        }
        let hint = if node.inputs.iter().any(|saved| saved == port) {
            port.name.clone()
        } else {
            format!("{}: connect to add the new inputs to this older card. Undo restores its saved inputs.", port.name)
        };
        ports.push((Side::Input, port.name.clone(), r.on_hover_text(hint)));
    }
    let radius = t.handle_radius.max(t.handle_min_screen_radius / view.zoom);
    for (index, port) in node.outputs.iter().enumerate() {
        let c = noodle::anchor(rect, Side::Output, index, node.outputs.len());
        ui.painter().circle(c, radius, t.handle_fill, Stroke::new(t.handle_stroke / view.zoom, t.wire(port.port_type.modality)));
        for axis in [Vec2::X, Vec2::Y] {
            let arm = axis * radius * 0.5;
            ui.painter().line_segment([c - arm, c + arm], Stroke::new(t.handle_stroke / view.zoom, t.handle_glyph));
        }
        let r = ui.interact(port_hit_rect(rect, c, radius + hit, index, node.outputs.len()), ui.id().with(("out", &port.name)), Sense::drag());
        r.widget_info(|| port_info(links, node, Side::Output, port, descriptor));
        if r.has_focus() {
            focus_ring(&ui, c, radius, view.zoom, t);
        }
        ports.push((Side::Output, port.name.clone(), r.on_hover_text(format!("Drag to connect {}", port.name))));
    }
    Some(CardResponse { response, context, save_hit, intents, ports })
}

/// An Export to folder card's folder and Export button (#746). The folder is the person's choice
/// in this window; the card's parameters below describe the names and policy.
fn export_controls(ui: &mut egui::Ui, folder: Option<&str>, mut include_recipe: bool, intents: &mut Vec<Intent>, t: &Tokens) {
    if let Some(why) = crate::app::folder_saving_unavailable() {
        ui.label(egui::RichText::new(why).color(t.text_muted));
        return;
    }
    match folder {
        Some(folder) => ui.label(format!("Folder: {folder}")),
        None => ui.label(egui::RichText::new("No folder chosen yet").color(t.text_muted)),
    };
    ui.horizontal(|ui| {
        let choose = if folder.is_some() { "Change folder…" } else { "Choose folder…" };
        if ui.button(choose).on_hover_text("Pick the folder this card writes into; it stays on this computer, never in the project").clicked() {
            intents.push(Intent::ChooseExportFolder);
        }
        if ui
            .add_enabled(folder.is_some(), egui::Button::new("Export"))
            .on_hover_text("Write the wired results into the chosen folder")
            .on_disabled_hover_text("Choose a folder first")
            .clicked()
        {
            intents.push(Intent::Export);
        }
    });
    ui.horizontal(|ui| {
        if ui.check(&mut include_recipe, crate::app::INCLUDE_RECIPE).on_hover_text(crate::app::INCLUDE_RECIPE_HINT).changed() {
            intents.push(Intent::IncludeRecipe(include_recipe));
        }
        if ui
            .add_enabled(folder.is_some(), egui::Button::new(crate::app::PREVIEW_RECIPE))
            .on_hover_text("Show what the exported images would hold")
            .on_disabled_hover_text("Choose a folder first")
            .clicked()
        {
            intents.push(Intent::PreviewRecipe);
        }
    });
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

/// Several images in `area`, a row each (one per batch item, #519), every tile the same size;
/// a note says how many more the result holds than fit.
fn gallery(
    ui: &mut egui::Ui,
    area: Rect,
    rows: &[Vec<crate::preview::Preview>],
    count: usize,
    pointer: Option<Pos2>,
    t: &Tokens,
) -> Option<crate::result_save::Hit> {
    let mut hit = None;
    let shown: usize = rows.iter().map(Vec::len).sum();
    let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let gap = t.control_gap;
    // Bounded by the gallery's row and column caps, so the casts are exact.
    let tile = Vec2::new(
        ((area.width() - gap * (columns - 1) as f32) / columns as f32).max(1.0),
        ((area.height() - gap * (rows.len().max(1) - 1) as f32) / rows.len().max(1) as f32).max(1.0),
    );
    for (r, row) in rows.iter().enumerate() {
        for (c, image) in row.iter().enumerate() {
            let min = area.min + Vec2::new(c as f32 * (tile.x + gap), r as f32 * (tile.y + gap));
            let rect = Rect::from_min_size(min, tile);
            show_image_with(ui, rect, image, None, (r, c), t);
            if pointer.is_some_and(|point| rect.contains(point)) {
                hit = Some(crate::result_save::Hit::Image(r, c));
            }
        }
    }
    if count > shown {
        let more = format!("+{} more", count - shown);
        let at = area.right_bottom() - Vec2::splat(gap);
        let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
        let text = painter.layout_no_wrap(more.clone(), FontId::proportional(t.caps_size), t.text);
        let backdrop = egui::Align2::RIGHT_BOTTOM.anchor_size(at, text.size()).expand(gap / 2.0);
        painter.rect_filled(backdrop, t.card_radius, t.card_fill);
        painter.galley(backdrop.min + Vec2::splat(gap / 2.0), text, t.text);
        let response = ui.interact(backdrop, ui.id().with("gallery_more"), Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{} more images", count - shown)));
    }
    hit
}

/// An image preview fitted in `area`, keeping its aspect; or a placeholder saying why not.
pub(crate) fn show_image(ui: &mut egui::Ui, area: Rect, image: &crate::preview::Preview, grid: Option<(u32, u32, Option<[u32; 2]>)>, t: &Tokens) {
    show_image_with(ui, area, image, grid, (0, 0), t);
}

/// [`show_image`] for one of several images on a card, told apart by `tile` (row, column).
fn show_image_with(
    ui: &mut egui::Ui,
    area: Rect,
    image: &crate::preview::Preview,
    grid: Option<(u32, u32, Option<[u32; 2]>)>,
    tile: (usize, usize),
    t: &Tokens,
) {
    use crate::preview::Preview;
    let response = ui.interact(area, ui.id().with("image").with(tile), Sense::hover());
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    match image {
        Preview::Ready { texture, size, source_size } => {
            let (w, h) = (size[0].max(1) as f32, size[1].max(1) as f32);
            let scale = (area.width() / w).min(area.height() / h);
            let fitted = Rect::from_center_size(area.center(), Vec2::new(w * scale, h * scale));
            painter.image(*texture, fitted, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
            if let Some((rows, columns, full)) = grid {
                draw_grid(&painter, fitted, rows, columns, full.unwrap_or(*source_size), t);
                let label = format!("Image {}×{}, split preview {rows} rows by {columns} columns", source_size[0], source_size[1]);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, label.clone()));
            } else {
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, format!("Image {}×{}", source_size[0], source_size[1])));
            }
        }
        Preview::Pending | Preview::Unavailable(_) => {
            painter.rect_filled(area, t.card_radius, t.canvas_bg);
            let text = match image {
                Preview::Unavailable(why) => *why,
                _ => "Loading preview…",
            };
            painter.text(area.center(), egui::Align2::CENTER_CENTER, text, FontId::proportional(t.body_size), t.text_muted);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, text));
        }
    }
}

/// A card's video (#105): the frame fitted to `area` above a row with play/pause, a scrubber and
/// the time. Without a frame, why not.
fn show_video(ui: &mut egui::Ui, area: Rect, video: &crate::video::VideoView, intents: &mut Vec<Intent>, t: &Tokens) {
    use crate::video::{VideoIntent, VideoView, clock};
    let button = ui.spacing().interact_size.y;
    let (picture, controls) = area.split_top_bottom_at_y(area.bottom() - button - t.control_gap);
    let response = ui.interact(picture, ui.id().with("video"), Sense::hover());
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    painter.rect_filled(picture, t.card_radius, t.canvas_bg);
    let VideoView::Frame { texture, size, position_us, duration_us, playing } = video else {
        let text = match video {
            VideoView::Unavailable(why) => *why,
            _ => "Loading video…",
        };
        let galley = painter.layout(text.to_owned(), FontId::proportional(t.body_size), t.text_muted, picture.width() - 2.0 * t.card_padding);
        painter.galley(picture.center() - galley.size() / 2.0, galley, t.text_muted);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, text));
        return;
    };
    let (w, h) = (size[0].max(1) as f32, size[1].max(1) as f32);
    let scale = (picture.width() / w).min(picture.height() / h);
    let fitted = Rect::from_center_size(picture.center(), Vec2::new(w * scale, h * scale));
    painter.image(*texture, fitted, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, format!("Video, {}", clock(*duration_us))));
    let mut row = ui.new_child(egui::UiBuilder::new().id_salt("video_controls").max_rect(controls).layout(egui::Layout::left_to_right(egui::Align::Center)));
    row.set_clip_rect(controls.intersect(ui.clip_rect()));
    let name = if *playing { "Pause video" } else { "Play video" };
    if play_button(&mut row, *playing, name, button).clicked() {
        intents.push(Intent::Video(VideoIntent::Toggle));
    }
    let time = format!("{} / {}", clock(*position_us), clock(*duration_us));
    let time_width = row.fonts_mut(|f| f.layout_no_wrap(time.clone(), FontId::proportional(t.body_size), t.text_muted).size().x);
    row.spacing_mut().slider_width = (row.available_width() - time_width - 2.0 * row.spacing().item_spacing.x).max(t.control_row_height);
    let mut seconds = *position_us as f64 / 1_000_000.0;
    let end = *duration_us as f64 / 1_000_000.0;
    let slider = row.add(egui::Slider::new(&mut seconds, 0.0..=end).show_value(false));
    slider.widget_info(|| egui::WidgetInfo::slider(true, seconds, "Video position"));
    if slider.changed() && seconds.is_finite() {
        intents.push(Intent::Video(VideoIntent::Seek((seconds.max(0.0) * 1_000_000.0).min(u64::MAX as f64) as u64)));
    }
    row.label(egui::RichText::new(time).color(t.text_muted));
}

/// A square play or pause button `size` across, named `name`.
fn play_button(row: &mut egui::Ui, playing: bool, name: &str, size: f32) -> egui::Response {
    let (square, toggle) = row.allocate_exact_size(Vec2::splat(size), Sense::click());
    toggle.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    // Drawn, not a glyph: the default fonts have no pause sign.
    let style = row.style().interact(&toggle);
    row.painter().rect(square, style.corner_radius, style.weak_bg_fill, style.bg_stroke, StrokeKind::Inside);
    let icon = Rect::from_center_size(square.center(), Vec2::splat(size * 0.4));
    if playing {
        let bar = Vec2::new(icon.width() / 3.0, icon.height());
        row.painter().rect_filled(Rect::from_min_size(icon.left_top(), bar), 0.0, style.fg_stroke.color);
        row.painter().rect_filled(Rect::from_min_size(icon.right_top() - Vec2::new(bar.x, 0.0), bar), 0.0, style.fg_stroke.color);
    } else {
        let points = vec![icon.left_top(), Pos2::new(icon.right(), icon.center().y), icon.left_bottom()];
        row.painter().add(egui::Shape::convex_polygon(points, style.fg_stroke.color, Stroke::NONE));
    }
    toggle.on_hover_text(name.to_owned())
}

/// A card's sound (#106): its waveform over `area`, which a click or a drag seeks, above a row
/// with play/pause and the time. Without the sound, why not.
fn show_audio(ui: &mut egui::Ui, area: Rect, audio: &crate::audio::AudioView, intents: &mut Vec<Intent>, t: &Tokens) -> egui::Response {
    use crate::audio::{AudioIntent, AudioView, time_at};
    use crate::video::clock;
    let button = ui.spacing().interact_size.y;
    let (wave, controls) = area.split_top_bottom_at_y(area.bottom() - button - t.control_gap);
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    painter.rect_filled(wave, t.card_radius, t.canvas_bg);
    let AudioView::Sound { peaks, position_us, duration_us, playing, notice } = audio else {
        let text = match audio {
            AudioView::Unavailable(why) => *why,
            _ => "Loading sound…",
        };
        let response = ui.interact(wave, ui.id().with("audio"), Sense::hover());
        let galley = painter.layout(text.to_owned(), FontId::proportional(t.body_size), t.text_muted, wave.width() - 2.0 * t.card_padding);
        painter.galley(wave.center() - galley.size() / 2.0, galley, t.text_muted);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text));
        return response;
    };
    let (position, duration) = (*position_us, *duration_us);
    let bars = wave.shrink2(Vec2::new(t.card_padding, t.control_gap));
    let response = ui.interact(wave, ui.id().with("audio"), Sense::click_and_drag());
    let seconds = position as f64 / 1_000_000.0;
    response.widget_info(|| egui::WidgetInfo::slider(true, seconds, format!("Sound, {}", clock(duration))));
    let moved = response.clicked() || response.drag_started() || (response.dragged() && response.drag_delta().x != 0.0);
    if let Some(at) = response.interact_pointer_pos().filter(|_| moved) {
        let target = time_at(at.x, bars.left(), bars.width(), duration);
        let intent = if response.clicked() { AudioIntent::Seek(target) } else { AudioIntent::PreviewSeek(target) };
        intents.push(Intent::Audio(intent));
    }
    if response.drag_stopped() {
        intents.push(Intent::Audio(AudioIntent::FinishSeek));
    }
    let along = if duration == 0 { 0.0 } else { (position as f64 / duration as f64).clamp(0.0, 1.0) as f32 };
    let playhead = bars.left() + bars.width() * along;
    match peaks {
        Some(peaks) if !peaks.is_empty() => {
            // A bar and a gap every three points, each the loudest of the slices under it.
            let count = ((bars.width() / 3.0).floor() as usize).max(1);
            let width = bars.width() / count as f32;
            for i in 0..count {
                let from = i * peaks.len() / count;
                let to = ((i + 1) * peaks.len() / count).max(from + 1);
                let peak = peaks.get(from..to.min(peaks.len())).and_then(|s| s.iter().max()).copied().unwrap_or(0);
                let height = (f32::from(peak) / 255.0 * bars.height()).max(1.0);
                let x = bars.left() + width * i as f32;
                let bar = Rect::from_center_size(Pos2::new(x + width / 2.0, bars.center().y), Vec2::new((width - 1.0).max(1.0), height));
                painter.rect_filled(bar, 0.0, if bar.center().x <= playhead { t.wire_audio } else { t.waveform });
            }
        }
        _ => {
            painter.hline(bars.x_range(), bars.center().y, Stroke::new(t.stroke_hairline, t.waveform));
        }
    }
    painter.vline(playhead, bars.y_range(), Stroke::new(t.stroke_medium, t.text));
    let mut row = ui.new_child(egui::UiBuilder::new().id_salt("audio_controls").max_rect(controls).layout(egui::Layout::left_to_right(egui::Align::Center)));
    row.set_clip_rect(controls.intersect(ui.clip_rect()));
    let name = if *playing { "Pause sound" } else { "Play sound" };
    if play_button(&mut row, *playing, name, button).clicked() {
        intents.push(Intent::Audio(AudioIntent::Toggle));
    }
    let time = format!("{} / {}", clock(position), clock(duration));
    match notice {
        Some(why) => {
            row.add(egui::Label::new(egui::RichText::new(*why).color(t.danger)).truncate()).on_hover_text(time);
        }
        None => {
            row.label(egui::RichText::new(time).color(t.text_muted));
        }
    }
    response
}

/// What a plugin card whose plugin isn't here says it needs.
fn missing_plugin(lock: &nodecraft_engine::plugin_runtime::PluginLock) -> String {
    if cfg!(target_arch = "wasm32") {
        format!("This card runs {} {}, and plugins can't run in the browser yet. Its settings and connections are kept.", lock.package, lock.version)
    } else {
        format!("This card needs {} {}. Install, grant and enable it to run the card; its settings and connections are kept.", lock.package, lock.version)
    }
}

/// Where the split's cuts fall on `fitted`, the image drawn on screen: the same edges
/// `split_grid` cuts at, scaled from the image's `full` size.
pub fn grid_lines(fitted: Rect, rows: u32, columns: u32, full: [u32; 2]) -> (Vec<f32>, Vec<f32>) {
    let at = |length: u32, count: u32, index: u32, start: f32, span: f32| {
        start + span * nodecraft_engine::split::edge(length, count, index) as f32 / length.max(1) as f32
    };
    let xs = (1..columns).map(|i| at(full[0], columns, i, fitted.left(), fitted.width())).collect();
    let ys = (1..rows).map(|i| at(full[1], rows, i, fitted.top(), fitted.height())).collect();
    (xs, ys)
}

fn draw_grid(painter: &egui::Painter, fitted: Rect, rows: u32, columns: u32, full: [u32; 2], t: &Tokens) {
    let (xs, ys) = grid_lines(fitted, rows, columns, full);
    let stroke = Stroke::new(t.port_stroke, t.accent);
    for x in xs {
        painter.line_segment([Pos2::new(x, fitted.top()), Pos2::new(x, fitted.bottom())], stroke);
    }
    for y in ys {
        painter.line_segment([Pos2::new(fitted.left(), y), Pos2::new(fitted.right(), y)], stroke);
    }
    painter.rect_stroke(fitted, 0.0, stroke, StrokeKind::Inside);
}

fn control(
    ui: &mut egui::Ui,
    control: &ParamControl,
    value: Option<&Value>,
    name: &str,
    editor: &mut EditorState,
    label: egui::Id,
    t: &Tokens,
) -> Option<Option<Value>> {
    control_with_mode(ui, control, value, name, editor, label, t, false)
}

/// Bulk Mixed numeric values have no meaningful slider position: enter an exact value instead.
#[allow(clippy::too_many_arguments)]
pub(crate) fn control_with_mode(
    ui: &mut egui::Ui,
    control: &ParamControl,
    value: Option<&Value>,
    name: &str,
    editor: &mut EditorState,
    label: egui::Id,
    t: &Tokens,
    numeric_text: bool,
) -> Option<Option<Value>> {
    match control {
        ParamControl::Toggle => {
            let mut checked = matches!(value, Some(Value::Bool(true)));
            let response = ui.tick(checked, |ui| ui.add(egui::Checkbox::without_text(&mut checked))).labelled_by(label);
            // An empty intrinsic checkbox label shadows its labelled-by relation.
            ui.ctx().accesskit_node_builder(response.id, |node| node.clear_label());
            if response.changed() {
                return Some(Some(Value::Bool(checked)));
            }
        }
        ParamControl::Choice { options } => {
            let current = match value {
                Some(Value::Text(s)) => s.as_str(),
                _ => "",
            };
            let mut selected = current.to_owned();
            let width = ui.available_width();
            let response = egui::ComboBox::from_id_salt("choice")
                .width(width)
                .height(t.card_preview_height)
                .wrap_mode(egui::TextWrapMode::Truncate)
                .selected_text(options.iter().find(|o| o.value == current).map_or("Choose…", |o| o.label.as_str()))
                .show_choice(ui, |ui| {
                    let row = ui.spacing().interact_size.y;
                    ui.set_width((width - ui.spacing().menu_margin.sum().x).max(row));
                    // ComboBox owns the popup's only vertical scroll area.
                    for option in options {
                        if ui.add_sized([ui.available_width(), row], egui::Button::selectable(option.value == current, &option.label).truncate()).clicked() {
                            selected = option.value.clone();
                            ui.close();
                        }
                    }
                })
                .response
                .labelled_by(label);
            if editor.draft_limit.is_some() {
                editor.choices.insert(response.id);
            }
            if selected != current {
                return Some(Some(Value::Text(selected)));
            }
        }
        ParamControl::Slider { min: Some(min), max: Some(max), step } if !numeric_text => {
            let original = match value {
                Some(Value::Number(n)) => n.get(),
                _ => min.get(),
            };
            if editor.sliders.get(name).is_some_and(|draft| draft.original != original) {
                editor.sliders.remove(name);
            }
            let dragging = editor.sliders.contains_key(name);
            let mut number = editor.sliders.get(name).map_or(original, |draft| draft.value);
            // Separate the track from exact entry: both use the complete usable width, rather
            // than egui's intrinsic slider width plus a variably-sized trailing DragValue.
            ui.spacing_mut().slider_width = ui.available_width();
            let r = ui.add(egui::Slider::new(&mut number, min.get()..=max.get()).step_by(step.get()).show_value(false)).labelled_by(label);
            let mut committed = None;
            if r.dragged() {
                editor.sliders.insert(name.to_owned(), SliderDraft { original, value: number });
            } else if r.changed() || r.drag_stopped() {
                editor.sliders.remove(name);
                // Only a finished drag or focused keyboard change sets a value: snapping a
                // stored value to the step by a rounding error must not edit the document.
                let by_user = (r.drag_stopped() && dragging) || (r.changed() && (r.has_focus() || r.lost_focus()));
                let moved = (number - original).abs() > (max.get() - min.get()).abs() * 1e-9;
                if by_user
                    && moved
                    && let Ok(n) = Number::new(number)
                {
                    committed = Some(Some(Value::Number(n)));
                }
            }
            // Show the live pointer value without replacing a dirty exact-entry draft. Always
            // draw this row, including the release frame, so controls below it never jump.
            let preview = r.dragged().then(|| Number::new(number).ok().map(Value::Number)).flatten();
            let entry_value = if editor.text.contains_key(name) { value } else { preview.as_ref().or(value) };
            let typed = control_with_mode(ui, control, entry_value, name, editor, label, t, true);
            if let Some(value) = committed.or(typed) {
                return Some(value);
            }
        }
        ParamControl::Asset { modality } => {
            let summary = match value {
                Some(Value::Media(asset)) => match asset.meta.page_count {
                    Some(1) if *modality == nodecraft_types::Modality::Document => "PDF, 1 page".to_owned(),
                    Some(pages) if *modality == nodecraft_types::Modality::Document => format!("PDF, {pages} pages"),
                    _ => format!("{} asset", asset.mime.essence()),
                },
                _ => format!(
                    "No {} selected",
                    match modality {
                        nodecraft_types::Modality::Text => "text",
                        nodecraft_types::Modality::Image => "image",
                        nodecraft_types::Modality::Video => "video",
                        nodecraft_types::Modality::Audio => "audio",
                        nodecraft_types::Modality::Mesh => "3D asset",
                        nodecraft_types::Modality::Document => "document",
                        nodecraft_types::Modality::Style => "style",
                    }
                ),
            };
            ui.add_sized([ui.available_width(), t.body_size + t.control_gap], egui::Label::new(summary).truncate());
            if value.is_some() && ui.low_button("Remove").clicked() {
                return Some(None);
            }
        }
        _ => {
            let original: Cow<'_, str> = match value {
                Some(Value::Text(s)) => Cow::Borrowed(s),
                Some(Value::Integer(n)) => Cow::Owned(n.0.to_string()),
                Some(Value::Unsigned(n)) => Cow::Owned(n.0.to_string()),
                Some(Value::Number(n)) => Cow::Owned(n.get().to_string()),
                _ => Cow::Borrowed(""),
            };
            if !editor.text.contains_key(name) {
                // A prompt's `@` mentions read as `@Title` until it is edited (#505).
                let mut preview: String = if name == nodecraft_nodes::generation::PROMPT {
                    nodecraft_nodes::mention::display_start(&original, t.preview_chars.saturating_add(1))
                } else {
                    original.chars().take(t.preview_chars.saturating_add(1)).collect()
                };
                if preview.chars().count() > t.preview_chars {
                    preview = preview.chars().take(t.preview_chars).collect();
                    preview.push('…');
                }
                let response = if matches!(control, ParamControl::Text { multiline: true, .. }) {
                    // A wrapping Button treats add_sized as a minimum and can grow beyond the
                    // card. Keep native button focus/input but paint the wrapped preview ourselves.
                    let response = ui.add_sized([ui.available_width(), t.body_size * t.text_rows as f32], egui::Button::new("").frame(false));
                    let area = response.rect;
                    let mut job = egui::text::LayoutJob::simple(preview, FontId::proportional(t.body_size), t.text, area.width());
                    job.wrap.max_rows = t.text_rows;
                    job.wrap.overflow_character = Some('…');
                    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
                    ui.painter().with_clip_rect(area.intersect(ui.clip_rect())).galley(area.min, galley, t.text);
                    response
                } else {
                    ui.add_sized(Vec2::new(ui.available_width(), t.control_row_height / 2.0), egui::Button::new(preview).frame(false).truncate())
                }
                .labelled_by(label);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, ui.is_enabled(), ""));
                ui.ctx().accesskit_node_builder(response.id, |node| node.clear_label());
                if response.clicked() || response.has_focus() {
                    editor.text.insert(name.to_owned(), Draft { original: original.to_string(), text: original.to_string(), focus: true, was_focused: false });
                    ui.ctx().request_repaint();
                }
                return None;
            }
            let remaining_draft_chars = editor.draft_limit.map(|limit| {
                let others =
                    editor.text.iter().filter(|(field, _)| field.as_str() != name).map(|(_, draft)| draft.text.len()).fold(0usize, usize::saturating_add);
                limit.saturating_sub(others) / 4
            });
            let draft = editor.text.get_mut(name)?;
            if draft.original != original && draft.text == draft.original {
                *draft = Draft { original: original.to_string(), text: original.to_string(), focus: false, was_focused: false };
                if editor.error.as_ref().is_some_and(|(field, _)| *field == EditTarget::Parameter(name.to_owned())) {
                    editor.error = None;
                }
            }
            let multiline = matches!(control, ParamControl::Text { multiline: true, .. });
            let max = match control {
                ParamControl::Text { max_bytes, .. } => *max_bytes,
                ParamControl::Integer { .. } | ParamControl::Unsigned { .. } | ParamControl::Seed { .. } => 20,
                ParamControl::Slider { .. } => 32,
                ParamControl::Color => 9,
                _ => 512,
            };
            let char_limit = remaining_draft_chars.map_or(max, |limit| max.min(limit));
            // A prompt's `@` mentions are chips while it is edited (#579).
            let chips = multiline && name == nodecraft_nodes::generation::PROMPT;
            let old = (chips && draft.text.contains("@[")).then(|| draft.text.clone());
            let before = old.as_ref().and_then(|_| {
                egui::TextEdit::load_state(ui.ctx(), ui.make_persistent_id(egui::IdSalt::new("value"))).and_then(|state| state.cursor.char_range())
            });
            let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| chips::layout(ui, text.as_str(), wrap, t);
            let widget = if multiline {
                egui::TextEdit::multiline(&mut draft.text).desired_rows(crate::stock::lines_in(ui, t.body_size * t.text_rows as f32))
            } else {
                egui::TextEdit::singleline(&mut draft.text)
            };
            let widget = if chips { widget.layouter(&mut layouter) } else { widget };
            // TextEdit's desired_rows is a minimum, not a limit. Keep long drafts inside
            // their own bounded viewport, without changing the field's persistent identity
            // (prompt mentions and exact cursor restoration use that identity).
            let id = ui.make_persistent_id(egui::IdSalt::new("value"));
            let widget = widget.id(id).desired_width(f32::INFINITY).char_limit(char_limit);
            let r = if multiline {
                let out = egui::ScrollArea::vertical()
                    .id_salt("text_scroll")
                    .max_height(t.body_size * t.text_rows as f32)
                    .auto_shrink([false, false])
                    .show(ui, |ui| ui.add_field(widget));
                crate::scroll_chain::take(ui, out.inner.contains_pointer(), &out, [false, true]);
                out.inner
            } else {
                ui.field(|ui| ui.add_sized(Vec2::new(ui.available_width(), t.control_row_height / 2.0), widget))
            }
            .labelled_by(label);
            if let Some(old) = old {
                chips::settle(ui, r.id, &old, &mut draft.text, before);
            }
            if editor.draft_limit.is_some() {
                editor.text_ids.insert(name.to_owned(), r.id);
            }
            if draft.focus {
                r.request_focus();
                if editor.draft_limit.is_some() {
                    editor.focus_request = Some(r.id);
                }
                draft.focus = false;
            }
            let owned_focus = r.has_focus() || r.lost_focus() || draft.was_focused;
            let cancel = owned_focus && ui.input(|i| i.key_pressed(egui::Key::Escape));
            let submit = owned_focus && ui.input(|i| i.key_pressed(egui::Key::Enter) && (!multiline || i.modifiers.command));
            draft.was_focused = r.has_focus();
            if cancel {
                draft.text = draft.original.clone();
                r.surrender_focus();
                if editor.error.as_ref().is_some_and(|(field, _)| *field == EditTarget::Parameter(name.to_owned())) {
                    editor.error = None;
                }
                editor.text.remove(name);
                editor.hidden_dirty = false;
            } else if (r.lost_focus() || submit) && draft.text != draft.original {
                let parsed = match control {
                    ParamControl::Integer { .. } => draft.text.parse::<i64>().ok().map(|n| Value::Integer(Integer(n))),
                    ParamControl::Unsigned { .. } | ParamControl::Seed { .. } => draft.text.parse::<u64>().ok().map(|n| Value::Unsigned(Unsigned(n))),
                    ParamControl::Slider { .. } => draft.text.parse::<f64>().ok().and_then(|n| Number::new(n).ok()).map(Value::Number),
                    _ => Some(Value::Text(draft.text.clone())),
                };
                if let Some(value) = parsed.filter(|v| control.validate_value(v).is_ok()) {
                    r.surrender_focus();
                    return Some(Some(value));
                }
                let message = if draft.text.len() > max {
                    format!("This value exceeds the {max}-byte limit.")
                } else {
                    "Enter a value within this parameter's allowed range and step.".into()
                };
                editor.failed(EditTarget::Parameter(name.to_owned()), message);
            } else if r.lost_focus() {
                editor.text.remove(name);
            }
        }
    }
    None
}

impl EditorState {
    pub(crate) fn field_owns_focus(&self, name: &str, id: egui::Id) -> bool {
        self.text_ids.get(name) == Some(&id)
    }
    pub(crate) fn owns_text_focus(&self, ctx: &egui::Context) -> bool {
        ctx.memory(|memory| memory.focused()).is_some_and(|id| self.text_ids.values().any(|field| *field == id))
    }
    pub(crate) fn take_focus_request(&mut self) -> Option<egui::Id> {
        self.focus_request.take()
    }
    pub(crate) fn set_draft_limit(&mut self, limit: usize) {
        self.draft_limit = Some(limit);
    }
    pub(crate) fn owns_popup(&self, ctx: &egui::Context) -> bool {
        self.choices.iter().any(|id| egui::ComboBox::is_open(ctx, *id))
    }
    pub(crate) fn begin_empty(&mut self, name: &str) {
        self.text.insert(name.to_owned(), Draft { original: String::new(), text: String::new(), focus: true, was_focused: false });
    }
    /// The slider being dragged on this card, and the value it is at (#88): shown as a preview
    /// until it is released and recorded.
    pub(crate) fn dragging(&self) -> Option<(&str, f64)> {
        self.sliders.iter().next().map(|(name, draft)| (name.as_str(), draft.value))
    }
    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_ref().map(|(_, message)| message.as_str())
    }
    /// Drafts remain recoverable view state while a model preview is open. Applying a model
    /// cannot silently discard them or copy them into a semantically different parameter.
    pub(crate) fn has_uncommitted(&self) -> bool {
        self.title.as_ref().is_some_and(|draft| draft.text != draft.original)
            || self.text.values().any(|draft| draft.text != draft.original)
            || !self.sliders.is_empty()
    }

    fn hide_fields(&mut self, visible: Option<&BTreeSet<String>>) {
        if self.text.iter().any(|(name, draft)| !visible.is_some_and(|fields| fields.contains(name)) && draft.text != draft.original) {
            self.hidden_dirty = true;
        }
        if self.error.as_ref().is_some_and(|(target, _)| matches!(target, EditTarget::Parameter(name) if !visible.is_some_and(|fields| fields.contains(name))))
        {
            self.error = None;
        }
    }

    pub(crate) fn mark_hidden(&mut self) {
        self.hidden_dirty = self.title.as_ref().is_some_and(|draft| draft.text != draft.original)
            || self.text.values().any(|draft| draft.text != draft.original)
            || !self.sliders.is_empty();
        for draft in self.text.values_mut().chain(self.title.iter_mut()) {
            draft.was_focused = false;
        }
    }
    #[cfg(test)]
    pub fn draft_count(&self) -> usize {
        self.text.len() + usize::from(self.title.is_some())
    }

    pub fn accepted(&mut self, target: &EditTarget) {
        match target {
            EditTarget::Title => self.title = None,
            EditTarget::Parameter(name) => {
                self.text.remove(name);
                self.sliders.remove(name);
            }
        }
        self.hidden_dirty = false;
        if self.error.as_ref().is_some_and(|(field, _)| field == target) {
            self.error = None;
        }
    }
    pub fn failed(&mut self, target: EditTarget, message: String) {
        self.error = Some((target, message));
    }
}

#[cfg(test)]
mod audio_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_media_result_makes_a_media_card() {
        let card = |modality| NodeDescriptor {
            id: "generation.test".into(),
            label: "Test".into(),
            category: nodecraft_nodes::Category::Generation,
            inputs: Vec::new(),
            outputs: vec![nodecraft_graph::Port { name: "out".into(), port_type: nodecraft_types::PortType { modality, many: false } }],
            params: Default::default(),
            quick_add: None,
        };
        // Video, audio and 3D aren't in the catalogue yet; the port check already covers them.
        for media in [Modality::Image, Modality::Video, Modality::Audio, Modality::Mesh] {
            assert!(media_card(Some(&card(media))), "{media:?} is a media card, so `H` hides its overlay");
        }
        for other in [Modality::Text, Modality::Document] {
            assert!(!media_card(Some(&card(other))), "{other:?} is not, so its prompt stays");
        }
        assert!(!media_card(None), "a card whose kind is unavailable keeps its prompt");
    }

    #[test]
    fn grid_lines_fall_where_the_split_cuts() {
        let fitted = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(100.0, 70.0));
        // A 10×7 image split 2 rows × 3 columns cuts at x = 3, 6 and y = 3 (as split_grid does).
        let (xs, ys) = grid_lines(fitted, 2, 3, [10, 7]);
        assert_eq!(xs, [40.0, 70.0]);
        assert_eq!(ys, [50.0]);
        let (none_x, none_y) = grid_lines(fitted, 1, 1, [10, 7]);
        assert!(none_x.is_empty() && none_y.is_empty(), "1×1 has no cuts");
        let (zero_x, _) = grid_lines(fitted, 1, 2, [0, 0]);
        assert!(zero_x.iter().all(|x| x.is_finite()), "a zero-size image never divides by zero");
    }
    #[test]
    fn text_sizes_are_whole_points_and_vanish_when_tiny() {
        assert_eq!(text_px(13.0, 1.07), Some(14.0));
        assert_eq!(text_px(13.0, 0.3), None);
        assert_eq!(text_px(13.0, f32::NAN), None);
    }
    #[test]
    fn titles_are_unicode_safe_and_explicit_titles_win() {
        let mut node = Node::new(nodecraft_types::NodeId::from_bytes([1; 16]), "source.text");
        node.params.insert("text".into(), Value::Text(format!("\n{}", "é".repeat(80))));
        assert_eq!(title(&node, None), format!("{}…", "é".repeat(64)));
        node.title = "My title".into();
        assert_eq!(title(&node, None), "My title");
    }
}

#[cfg(test)]
mod layout_metrics_tests {
    use super::*;
    #[test]
    fn minimum_zoom_outer_metrics_cover_painted_handle_stroke_and_clipped_notice() {
        let t = &crate::theme::DARK;
        let zoom = crate::canvas::MIN_ZOOM;
        let (_, top, right, bottom) = outer_insets(t, zoom, true);
        let painted = t.handle_radius.max(t.handle_min_screen_radius / zoom) + t.handle_stroke / (2.0 * zoom);
        assert_eq!(right, painted);
        assert_eq!(bottom, painted);
        assert!(top >= t.caps_size.max(t.title_min_screen_px / zoom) + t.label_gap + t.control_gap);
        assert!(cull_margin(t, zoom) >= painted * zoom);
    }
}

/// Conservative schema-free bounds shared by renderer culling and marquee admission.
pub(crate) fn broadphase_size(node: &Node, t: &Tokens) -> Vec2 {
    layout::broadphase_size(node, t)
}
