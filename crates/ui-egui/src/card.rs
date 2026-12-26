//! Graph-backed cards. Widgets keep only drafts; all accepted edits become engine commands.
use crate::stock::StockUi as _;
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

mod bypass;
#[cfg(test)]
mod bypass_tests;
mod chips;
pub(crate) mod composer;
pub(crate) mod connected;
mod frame;
pub(crate) mod generate;
mod layout;
#[cfg(test)]
mod layout_tests;
pub(crate) mod listed;
pub(crate) mod mention;
mod popover;
mod ports;
pub(crate) mod poster;
mod results;
mod rows;
mod settings;
mod slot;
pub(crate) mod states;
mod title;
pub use frame::{cull_margin, outer_insets};
pub(crate) use frame::{tag_marker, under_head};
pub use generate::Roles;
pub use layout::Basis;
pub(crate) use layout::{SLIDES, slide_width, slides_foot};
pub use listed::Listed;
pub(crate) use ports::dots_again;
pub use ports::{PICTURE, PICTURES, PORT_HIT, PortLinks, Wired, Wires};
pub(crate) use rows::{fact, setting, shared, words};
pub use settings::folder_summary;
pub(crate) use settings::model_row;
pub use slot::grid_lines;
pub(crate) use slot::{mat, nothing, show_audio, show_image, show_tile_image, show_video, video_controls};
pub use title::title;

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
    /// The results ticked on the canvas, for the strip of this card's.
    pub(crate) choosing: std::sync::Arc<crate::history::Choosing>,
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
    /// The person pressed for a run of this card (#83): it is quoted, and asked about unless their settings
    /// let one that small start at once.
    Generate,
    /// Quote a run of this card and what follows it (#1258).
    FromHere,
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
    /// Save what an Export to folder card describes as one ZIP (#1224).
    ExportZip,
    /// Write what an Export to folder card describes into its chosen folder (#746).
    Export,
    /// Whether exported images hold their recipe from now on, everywhere.
    IncludeRecipe(bool),
    /// Show the recipes an Export to folder card's images would hold.
    PreviewRecipe,
    /// What a card's state offers to do about it.
    State(states::Act),
}

impl Intent {
    /// Whether it may come from what a card opens over itself, which reaches past the card.
    pub(crate) fn is_from_popup(&self) -> bool {
        matches!(self, Self::History(_) | Self::Variations(_) | Self::VariationCards(_) | Self::Cache(_))
    }
}

/// What a card's button for its menu is called.
pub(crate) const MENU: &str = "Card menu";

pub struct CardResponse {
    pub response: egui::Response,
    /// The button for its menu was pressed: where the menu goes, in the card's coordinates.
    pub(crate) menu: Option<Pos2>,
    /// Includes interactive media bodies so their secondary click opens the card menu too.
    pub(crate) context: egui::Response,
    pub(crate) save_hit: Option<crate::result_save::Hit>,
    pub intents: Vec<Intent>,
    /// Where the card shows what it made or holds, in its own coordinates.
    pub(crate) slot: Option<Rect>,
    /// It has a run button, which shows a price.
    pub(crate) runs: bool,
    /// Port handles by side and port name, for starting and rerouting noodles.
    pub ports: Vec<(Side, String, egui::Response)>,
}

pub fn text_px(size: f32, zoom: f32) -> Option<f32> {
    let px = (size * zoom).round();
    (px.is_finite() && px >= MIN_TEXT_PX).then_some(px)
}

/// Whether this card's own result is media (#321), read from the ports its kind declares rather
/// than from a list of kind ids: an image, video, audio or 3D output makes a media card, so the
/// media kinds the catalogue doesn't offer yet are covered when they arrive. A text or document
/// card is not a media card, and `H` leaves its prompt composer alone.
pub(crate) fn media_card(descriptor: Option<&NodeDescriptor>) -> bool {
    descriptor
        .is_some_and(|d| d.outputs.iter().any(|port| matches!(port.port_type.modality, Modality::Image | Modality::Video | Modality::Audio | Modality::Mesh)))
}

/// The place of a card of `size` saved at `pos`: it begins a little above that, where its title stood while
/// that was outside the card. Saved positions so mean what they always did.
pub fn place(pos: Position, size: Vec2, t: &Tokens) -> Rect {
    Rect::from_min_size(Pos2::new(pos.x, pos.y - t.card_lift), size)
}

/// Where a card is saved whose upper left corner is at `corner`: undoes [`place`].
pub fn position(corner: Pos2, t: &Tokens) -> Position {
    Position { x: corner.x, y: corner.y + t.card_lift }
}

/// How large `node`'s card is. Never recover this by subtracting large coordinates.
pub fn size(node: &Node, basis: &Basis<'_>, t: &Tokens) -> Vec2 {
    let shown;
    let basis = match basis.visible {
        Some(_) => *basis,
        None => {
            shown = visible(node, basis.descriptor);
            Basis { visible: Some(&shown), ..*basis }
        }
    };
    Vec2::new(t.card_width, layout::Plan::of(node, &basis, &settings::Settings::of(node, &basis), t).height(t))
}
pub fn rect(node: &Node, basis: &Basis<'_>, t: &Tokens) -> Rect {
    place(node.pos, size(node, basis, t), t)
}

/// The parameters `node` shows, by its schema alone.
fn visible(node: &Node, descriptor: Option<&NodeDescriptor>) -> BTreeSet<String> {
    let Some(schema) = descriptor.map(|d| &d.params) else { return BTreeSet::new() };
    if let Ok(proof) = schema.validated()
        && let Ok(resolved) = proof.resolve_borrowed(&node.params, false)
    {
        return resolved.visible;
    }
    schema.params.iter().map(|spec| spec.name.clone()).collect()
}

/// How tall `node`'s card was before its height followed from what it shows.
#[cfg(test)]
pub(crate) fn height_before(node: &Node, basis: &Basis<'_>, t: &Tokens) -> f32 {
    layout::Legacy::of(node, basis.descriptor, basis.roles, t).height(t)
}

/// The same for a card on a compact canvas that nothing is wired to.
pub fn world_size(node: &Node, descriptor: Option<&NodeDescriptor>, t: &Tokens) -> Vec2 {
    size(node, &Basis { descriptor, ..Basis::default() }, t)
}
pub fn world_rect(node: &Node, descriptor: Option<&NodeDescriptor>, t: &Tokens) -> Rect {
    place(node.pos, world_size(node, descriptor, t), t)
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
    /// What a wire brings the card's prompt port, where one does (#84).
    pub(crate) prompt_wired: Option<&'a crate::text_preview::Wired>,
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
    /// Why the card needs an update, when it does: a plugin card with another version's ports, lock
    /// or settings (#173), or a choice its model's provider switched off (#1221).
    pub outdated: Option<String>,
    /// The card is switched off and passes on what it is given: the one state that is drawn
    /// see-through.
    pub bypassed: bool,
    /// Where the canvas puts extra variations, and whether this card pins a seed (#808).
    pub variations: generate::Variations,
    /// The name of the folder a person chose for an Export to folder card (#746), when one is
    /// chosen in this window. View state: the project never holds it.
    pub export_folder: Option<String>,
    /// Whether exported images hold their recipe: the person's setting, not the card's.
    pub include_recipe: bool,
    /// The canvas and node kinds, so each port can name what it is connected to for screen
    /// readers (#1109), and how tall the canvas lets its cards be. Without them a port names only
    /// itself and its card, which is as tall as on a compact canvas.
    pub links: Option<PortLinks<'a>>,
    /// The pictures wired into its inputs, for their rows.
    pub wired: &'a [Wired],
    /// The name of the card's model, where the catalogue knows it.
    pub model: Option<&'a str>,
    /// What a run of the card costs, as far as it is known (`app/price_cache.rs`).
    pub price: crate::controls::Price<'a>,
    /// What the server it runs on lists its model at, and what its last run cost: something to go by, given
    /// only where the price isn't known or, while it is worked out, isn't expected to be.
    pub listed_price: Option<&'a nodecraft_engine::model_catalogs::ListPrice>,
    pub last_cost: Option<nodecraft_engine::run_cmds::LastCost>,
    /// What the card says about its run and its result (`app/card_states.rs`).
    pub(crate) status: &'a states::Status,
    /// Draws the picture a running job sent of what it is making, where the result will be. Returns
    /// where it is, if there was one to draw.
    pub(crate) sketch: Option<Sketch<'a>>,
    /// How its model runs, for one with several modes.
    pub mode: Option<&'a generate::Mode>,
}

pub(crate) type Sketch<'a> = &'a mut dyn FnMut(&egui::Ui, Rect) -> Option<Rect>;

/// The layer a card is drawn on, above `canvas`. It doesn't depend on which `Ui` draws the card, so a
/// card keeps its place among the others while a menu holds the canvas.
pub(crate) fn layer(canvas: egui::LayerId, node: NodeId) -> egui::LayerId {
    egui::LayerId::new(canvas.order, egui::Id::new(("nodecraft.card", node)))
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
        bypassed,
        variations,
        export_folder,
        include_recipe,
        links,
        wired,
        model,
        price,
        listed_price,
        last_cost,
        status,
        sketch,
        mode,
    } = card;
    let solid = t;
    let ghost = bypassed.then(|| bypass::tokens(t));
    let t = ghost.as_ref().unwrap_or(t);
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
    let basis = Basis::on(links.map(|links| links.canvas), links.map(|links| links.wires), node, descriptor, roles, visible);
    let mut settings = settings::Settings::of(node, &basis);
    let plan = layout::Plan::of(node, &basis, &settings, t);
    let mut place = place(node.pos, Vec2::new(t.card_width, plan.height(t)), t);
    if let Some(pos) = preview_pos {
        place = place.translate(Vec2::new(pos.x - node.pos.x, pos.y - node.pos.y));
    }
    let ports = ports::Ports { node, descriptor, inputs, links, wired };
    // Whether it is in sight is judged by the most it could be.
    let most = place.with_max_y(place.top() + plan.most(ports.rows(), t));
    if !parent.clip_rect().intersects(view.rect_to_screen(origin, most).expand(cull_margin(t, view.zoom))) {
        editor.mark_hidden();
        return None;
    }
    let layer = layer(parent.layer_id(), node.id);
    parent.ctx().set_sublayer(parent.layer_id(), layer);
    let transform = egui::emath::TSTransform::new(origin.to_vec2() + view.pan, view.zoom);
    parent.ctx().set_transform_layer(layer, transform);
    let framed = view.zoom >= BODY_MIN_ZOOM;
    let mut ui = parent.new_child(egui::UiBuilder::new().id_salt(("node", node.id)).layer_id(layer).max_rect(place));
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
    if bypassed {
        bypass::style(&mut ui, t);
    }
    // The run button is where a run stops too, while it is there and takes clicks.
    let run_button = draw_composer.is_some() && view.zoom >= edit_min_zoom(t);
    settings.enabled = enabled;
    settings.listed = listed_params;
    settings.lists = lists;
    settings.model = model;
    settings.outdated = outdated.as_deref();
    settings.export_folder = export_folder.as_deref();
    settings.include_recipe = include_recipe;
    let block = draw_composer.filter(|_| framed).map(|d| {
        let composer = composer::Composer {
            node,
            wired: prompt_wired,
            descriptor: d,
            roles,
            visible,
            enabled,
            elements,
            mentions,
            blocked: mention_blocked,
            mode,
            variations,
            price,
            listed_price,
            last_cost,
            selected,
            going: status.going.as_ref(),
            bypassed,
            live: run_button,
        };
        composer::Block::new(&ui, composer, t)
    });
    let width = layout::width(t);
    let message = status.message.as_ref().map(|message| (message, states::height(&ui, message, width, t)));
    let made = !node.history.is_empty();
    // An earlier result stays in sight, and with it the way to the others.
    let holds = !images.0.is_empty()
        || video.is_some()
        || audio.is_some()
        || mesh.is_some()
        || partial.is_some()
        || generate::answer_of(node).is_some()
        || local_text.is_some_and(|rows| rows.iter().any(crate::text_preview::Row::holds_value))
        || plan.slot.is_some_and(|slot| slot.chips == layout::Chips::Over) && made;
    // What it holds right now, of which some passes: the card grows for it, downwards, as far as it may.
    let now = {
        let mut now = plan;
        // The inputs a migration would add have their rows too.
        now.rows = plan.rows.max(ports.rows());
        now.settings = settings.height(width, editor.error(), &ui, t);
        now.prompt = block.as_ref().map(|block| block.height(editor, t));
        now.slot = match (plan.slot, &message, &status.going) {
            (Some(slot), Some((_, tall)), _) if holds && slot.chips == layout::Chips::Over => {
                Some(layout::Slot { height: slot.height + layout::MARGIN + tall, ..slot })
            }
            (Some(slot), Some((_, tall)), _) if holds => {
                Some(layout::Slot { height: slot.height + layout::MARGIN + tall, least: slot.height + layout::MARGIN + tall, ..slot })
            }
            (Some(slot), Some((_, tall)), _) if slot.chips == layout::Chips::Over => {
                Some(layout::Slot { height: slot.height.max(*tall), least: *tall, ..slot })
            }
            (Some(slot), Some((_, tall)), _) => Some(layout::Slot::said(slot.height.max(*tall))),
            (None, Some((_, tall)), _) => Some(layout::Slot::said(*tall)),
            (None, None, Some(_)) => Some(layout::Slot::making()),
            (slot, None, _) => slot,
        };
        // What is said about a result lies on its picture; without one it has a line, while there is something to say.
        now.strip = made && !now.slot.is_some_and(|slot| slot.chips == layout::Chips::Over) && (plan.strip || status.note.is_some());
        now
    };
    // What is the matter with a card is said in sight, on one that is too low for it as well.
    let least = if settings.outdated.is_some() { layout::least_height(ports.rows(), t) } else { 0.0 };
    // Too far out for what it holds, it is as tall as its place: the poster of a card doesn't come and go.
    let tall = if framed { plan.drawn(&now, t).max(least) } else { plan.height(t).max(noodle::rows_height(ports.rows())) };
    let rect = place.with_max_y(place.top() + tall);
    let screen = view.rect_to_screen(origin, rect);
    if !parent.clip_rect().intersects(screen.expand(cull_margin(t, view.zoom))) {
        editor.mark_hidden();
        return None;
    }
    // The chip for the results lies on what they are, where that is a picture or words. A sound has room beside
    // it, and any other card on a row of its ports.
    let parts = layout::share(rect, &now, t);
    let chips = now.slot.filter(|_| parts.slot.is_some()).map_or(layout::Chips::Elsewhere, |slot| slot.chips);
    let on_slot = chips == layout::Chips::Over;
    // The icons in the corner of a card too small for words.
    let signs = status.marks.len().saturating_add(usize::from(bypassed));
    let title_row = if framed { frame::head(rect, t) } else { poster::name_row(rect, signs, view.zoom, t) };
    let mut response = ui.interact(rect, ui.id().with("card"), Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), format!("Node {}", title(node, descriptor))));
    if response.clicked() {
        response.request_focus();
    }
    let mut intents = Vec::new();
    let mut context = response.clone();
    let mut save_hit = None;
    let mut slot_area = None;
    let mut runs = false;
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
    if bypassed {
        // Over a picture that covers the card it comes after it.
        if framed {
            bypass::outline(ui.painter(), rect, view.zoom, solid);
        }
    } else {
        frame::ground(&ui, rect, &response, view.zoom, t);
    }
    frame::rings(&ui, rect, &response, selected, view.zoom, solid);
    let mut port_row = None;
    let mut chip_row = None;
    if framed {
        let chip = if made && chips == layout::Chips::Elsewhere { results::width(&ui, node) } else { 0.0 };
        let (free, at) = ports.names(&ui, rect, chip, t);
        chip_row = at;
        port_row = free.get(&0).copied();
        if bypassed {
            // Without a canvas nothing says what is wired.
            let wired = |port: &str| links.is_none_or(|links| !links.wires.at(node.id, Side::Input, port).is_empty());
            bypass::through(ui.painter(), rect, node, inputs, wired, &free, solid);
        }
    } else {
        let picture = images.0.first().and_then(|row| row.first());
        poster::show(&mut ui, rect, node, descriptor, picture, bypassed, signs, view.zoom, t);
        if bypassed {
            bypass::outline(ui.painter(), rect, view.zoom, solid);
        }
    }
    // Where a button can be hit, one opens the menu a secondary click opens.
    let mut title_row = title_row;
    let mut menu = None;
    if view.zoom >= edit_min_zoom(t) && framed {
        let side = t.icon_button_height;
        let place = Rect::from_center_size(Pos2::new(title_row.right() - t.space_xs - side / 2.0, title_row.center().y), Vec2::splat(side));
        let mut corner = ui.new_child(egui::UiBuilder::new().id_salt("menu").max_rect(place));
        if crate::controls::icon_button(&mut corner, solid, crate::icons::Icon::More, MENU, None, crate::controls::Size::Card, false).clicked() {
            menu = Some(place.left_bottom());
        }
        title_row.max.x = place.left() + t.space_s;
    } else {
        // So that what is being dragged or typed in below stays the same control at another zoom.
        ui.skip_ahead_auto_ids(1);
    }
    let head = title::Head {
        node,
        descriptor,
        composes: composer.is_some(),
        bypassed,
        status,
        stop: !run_button,
        on_picture: !framed && poster::on_picture(images.0.first().and_then(|row| row.first())),
        zoom: view.zoom,
        solid,
    };
    let title = title::show(&mut ui, title_row, framed, head, &response, editor, &mut intents, t);
    // A click on the title is a click on its card. One from the keyboard is the title's own.
    if let Some(title) = title.filter(|title| title.clicked_by(egui::PointerButton::Primary) || title.secondary_clicked() || title.long_touched()) {
        if title.clicked_by(egui::PointerButton::Primary) {
            response.request_focus();
        }
        context = context.union(title.clone());
        response = response.union(title);
    }
    editor.hide_fields(visible);
    if view.zoom >= BODY_MIN_ZOOM {
        // Below the editing zoom the body's controls are too small to aim at (#1114): they keep
        // their look but take no clicks, which fall to the card; the wheel pans the canvas and
        // hovering the controls says to zoom in. A drag already under way (a slider, a scrubber)
        // keeps its control until released, so zooming out mid-drag still commits it.
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("card-body").max_rect(rect));
        let other_drag = ui.ctx().dragged_id().or_else(|| ui.ctx().drag_stopped_id()).is_some_and(|id| id != response.id);
        if view.zoom < edit_min_zoom(t) && !other_drag {
            crate::stock::inert(&mut ui);
        }
        if settings.held.is_some() && port_row.is_none() {
            // The button there counts as one, or what follows would become another control.
            ui.skip_ahead_auto_ids(1);
        }
        if let Some((spec, room)) = settings.held.zip(port_row) {
            let y = noodle::anchor(rect, Side::Input, 0, 1).y;
            let editable = enabled.is_none_or(|names| names.contains(&spec.name));
            if let Some(value) = rows::beside_port(&mut ui, room, y, spec, settings.value(spec), editable, t) {
                intents.push(Intent::Parameter { name: spec.name.clone(), value });
            }
        }
        let mut line = parts.strip;
        // Without a row of ports it has the line about the result.
        let chip = chip_row.or_else(|| {
            let row = line.filter(|_| chips == layout::Chips::Elsewhere && ports.rows() == 0)?;
            line = Some(row.with_max_x(row.right() - results::width(&ui, node) - t.space_s));
            Some(row.right_center())
        });
        if let Some(row) = line {
            states::line(&ui, row.with_min_x(row.left() + t.space_s), status, t);
        }
        if let Some(at) = chip {
            let below = Rect::from_x_y_ranges(rect.shrink(layout::MARGIN).x_range(), egui::Rangef::point(at.y).expand(states::CHIP / 2.0));
            let corner = Pos2::new(at.x, below.bottom());
            intents.extend(results::chip(&mut ui, (corner, below, rect), false, node, response.has_focus(), &editor.choosing, t).map(Intent::History));
        }
        // The rows of what opens from here on are menu rows, not lines of text.
        ui.spacing_mut().interact_size.y = t.icon_button_height;
        if let Some(area) = parts.slot {
            let slot = slot::Slot {
                node,
                descriptor,
                images: &images,
                grid,
                partial,
                connected: &connected_media,
                local_text,
                video: video.as_ref(),
                audio: audio.as_ref(),
                mesh,
                missing: settings.missing,
                making: status.going.is_some(),
                note: status.note.as_deref(),
                chip: if made && chips == layout::Chips::Beside { results::width(&ui, node) } else { 0.0 },
            };
            // A bypassed card keeps its picture, faintly; words stay as readable as any.
            let faint = bypassed && !crate::text_preview::eligible(descriptor) && node.kind != nodecraft_nodes::generation::TEXT_KIND;
            let opacity = ui.opacity();
            if faint {
                ui.multiply_opacity(t.bypass_picture);
            }
            let (content, said) = message.map_or((Some(area), None), |(message, tall)| {
                let (content, said) = states::split(area, tall, holds, t);
                (content, said.map(|(place, form)| (place, form, message)))
            });
            if let Some(area) = content {
                let words = slot.is_words();
                // Words keep a line free for what would lie on a picture.
                let foot = if on_slot && (made || status.note.is_some() || status.going.is_some()) { states::CHIP + t.space_s } else { 0.0 };
                let (floor, on_picture) = slot.floor(area, t);
                let drawn = sketch.and_then(|sketch| sketch(&ui, area));
                let (floor, on_picture) = drawn.map_or((floor, on_picture), |picture| (slot::on(area, picture), true));
                if drawn.is_none() {
                    let nothing = plan.slot.is_none_or(|slot| slot.empty) && status.going.is_none();
                    slot::show(&mut ui, area, foot, slot, nothing, view.zoom, save_pointer, &mut save_hit, &mut context, &mut intents, t);
                }
                ui.set_opacity(opacity);
                let chip = if on_slot { results::width(&ui, node) } else { 0.0 };
                if words && drawn.is_none() {
                    let line = Rect::from_min_max(Pos2::new(area.left(), area.bottom() - foot), area.max).shrink2(Vec2::new(t.space_s, 0.0));
                    states::line(&ui, line.with_max_y(area.bottom() - t.space_s).with_max_x(line.right() - chip - t.space_s), status, t);
                } else if on_slot {
                    states::over(&ui, floor, on_picture, status, chip, t);
                }
                if on_slot {
                    // Words have no bar at their foot.
                    let bar = if words && drawn.is_none() { 0.0 } else { states::bar_room(status, t) };
                    let corner = floor.right_bottom() - Vec2::new(t.space_s, t.space_s + bar);
                    intents
                        .extend(results::chip(&mut ui, (corner, area, rect), on_picture, node, response.has_focus(), &editor.choosing, t).map(Intent::History));
                } else if chips == layout::Chips::Beside {
                    let corner = slot::chip_corner(area, t);
                    intents.extend(results::chip(&mut ui, (corner, area, rect), false, node, response.has_focus(), &editor.choosing, t).map(Intent::History));
                }
            }
            ui.set_opacity(opacity);
            if let Some((place, form, message)) = said {
                states::say(&mut ui, place, form, message, &mut intents, t);
            }
            slot_area = content;
        }
        if let Some(area) = parts.settings {
            settings::show(&mut ui, area, &settings, editor, &mut intents, t);
        }
        if let Some((block, area)) = block.zip(parts.prompt) {
            runs = true;
            block.show(&mut ui, (area, rect), editor, &mut intents, t);
        }
        // Where hovering at overview zoom gives the hint.
        let controls = [parts.settings, parts.prompt];
        let over_controls = save_pointer.is_some_and(|point| controls.iter().flatten().any(|part| part.contains(point)));
        if !ui.is_enabled() && view.zoom < edit_min_zoom(t) && response.hovered() && over_controls {
            // The disabled controls pass the pointer to the card, so the hint is the card's.
            response.clone().on_hover_text(ZOOM_TO_EDIT);
        }
    }
    if !framed {
        poster::state(&ui, rect, (poster::on_picture(images.0.first().and_then(|row| row.first())), bypassed), status, view.zoom, &mut intents, t);
        editor.mark_hidden();
    }
    let ports = ports.sockets(&ui, rect, selected, bypassed, view.zoom, solid);
    Some(CardResponse { response, menu, context, save_hit, intents, slot: slot_area, runs, ports })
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
    /// Whether something is being typed for `name`, or was and couldn't be set.
    pub(crate) fn is_typed(&self, name: &str) -> bool {
        self.text.contains_key(name)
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
    /// What is wrong with what was typed for `name`.
    pub(crate) fn error_of(&self, name: &str) -> Option<&str> {
        self.error.as_ref().filter(|(target, _)| matches!(target, EditTarget::Parameter(field) if field == name)).map(|(_, message)| message.as_str())
    }
    /// A title being typed that isn't saved yet.
    #[cfg(test)]
    pub(crate) fn draft_title(&mut self, text: &str) {
        self.title = Some(Draft { original: String::new(), text: text.to_owned(), focus: false, was_focused: true });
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
    fn the_outer_metrics_cover_ports_at_the_smallest_zoom() {
        let t = &crate::theme::DARK;
        let zoom = crate::canvas::MIN_ZOOM;
        let (left, top, right, bottom) = outer_insets(t, zoom, true, true);
        let handle = t.handle_radius.max(t.handle_min_screen_radius / zoom);
        assert_eq!((left, top, right), (t.port_radius.max(t.port_min_radius / zoom), 0.0, handle));
        // The last row of ports is 16 points above a card's lower edge at the least.
        assert_eq!(bottom, handle - 16.0);
        assert_eq!(outer_insets(t, 1.0, false, true), (0.0, 0.0, t.handle_radius, 0.0));
        assert!(cull_margin(t, zoom) >= handle * zoom);
    }
}

/// Conservative schema-free bounds shared by renderer culling and marquee admission.
pub(crate) fn broadphase_size(node: &Node, t: &Tokens) -> Vec2 {
    layout::broadphase_size(node, t)
}
