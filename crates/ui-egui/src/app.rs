//! The shell owns view state; the engine owns all document data and mutations.
use crate::stock::StockUi as _;
use crate::{
    canvas::{self, CanvasView},
    card::{self, EditTarget, EditorState, Intent},
    clipboard,
    history::HistoryIntent,
    ids,
    navigation::Navigation,
    noodle::{self, Side},
    palette::{self, Palette},
    selection::{self, Selection},
    theme::{self, ThemeKind, Tokens},
    turn_into::{self, TurnInto},
};
use egui::{Pos2, Rect, Sense, Vec2};
use nodecraft_engine::{
    Session,
    settings::{CanvasSettings, NodeCraftSettings, Theme},
};
use nodecraft_graph::{Canvas, Change, Endpoint, Node, Project};
use nodecraft_types::{CanvasId, EdgeId, Error, ErrorKind, FieldId, Modality, NodeId, PortType, ProjectId, Value};
use serde_json::json;
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::Arc,
};

#[cfg(test)]
thread_local! { static PASTE_CLONES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
pub(crate) const MAX_SCHEMA_CACHE_BYTES: usize = 16 * 1024 * 1024;
struct CachedSchema {
    descriptor: Arc<nodecraft_nodes::NodeDescriptor>,
    visible: BTreeSet<String>,
    enabled: Option<BTreeSet<String>>,
    roles: card::Roles,
    listed: BTreeMap<String, card::Listed>,
    /// How a model with several modes runs with what is wired in.
    mode: Option<card::generate::Mode>,
    catalog: Option<nodecraft_engine::generation_catalog::GenerationCatalogStamp>,
    descriptor_bytes: usize,
    borrowed_identity: Option<usize>,
    revision: u64,
    last_used: u64,
}

/// Resolved instance schemas of the cards on screen, with the byte total kept up to date on every
/// insert and remove (shared descriptors counted once). Tree updates are O(log n); byte charges
/// visit visibility names, schema resolution depends on descriptor size, and each eviction scans
/// entries for the oldest.
/// Edits invalidate entries by document revision.
#[derive(Default)]
struct SchemaCache {
    entries: BTreeMap<NodeId, CachedSchema>,
    /// Borrowed descriptors shared between entries: (descriptor, bytes, entries using it).
    shared: BTreeMap<usize, (Arc<nodecraft_nodes::NodeDescriptor>, usize, usize)>,
    bytes: usize,
}

impl SchemaCache {
    /// Bytes an entry adds on its own (overhead, visibility names, an owned descriptor).
    fn own_bytes(entry: &CachedSchema) -> usize {
        let names = entry.visible.iter().chain(entry.enabled.iter().flatten()).map(|name| name.len().saturating_add(96)).fold(0usize, usize::saturating_add);
        let owned = if entry.borrowed_identity.is_none() { entry.descriptor_bytes } else { 0 };
        let listed = entry.listed.iter().map(|(name, listed)| name.len().saturating_add(listed.bytes())).fold(0usize, usize::saturating_add);
        256usize.saturating_add(names).saturating_add(owned).saturating_add(entry.roles.bytes()).saturating_add(listed)
    }
    /// Drops the entries drawing a run-time option list, after a fetch changed the lists
    /// (#676); the document revision alone doesn't see that.
    fn forget_listed(&mut self) {
        let listed: Vec<_> = self.entries.iter().filter(|(_, entry)| !entry.listed.is_empty()).map(|(id, _)| *id).collect();
        for id in listed {
            self.remove(&id);
        }
    }
    // Before geometry reads, invalidate only generation entries whose runtime resource/
    // definition binding changed. No document hashing or per-node payload walk in paint.
    fn refresh_generation(&mut self, session: &Session) {
        let current = session.generation_catalog().ok().and_then(|catalog| {
            // Every generation kind is installed from one snapshot, so the image kind (always
            // present) stands for all of them.
            catalog.validate_definition_binding(session.kinds().get(nodecraft_nodes::generation::KIND).ok()?).ok()?;
            Some(catalog.stamp())
        });
        let gone: Vec<_> = self.entries.iter().filter(|(_, entry)| entry.catalog.is_some() && entry.catalog != current).map(|(id, _)| *id).collect();
        for id in gone {
            self.remove(&id);
        }
    }
    fn get(&self, id: &NodeId) -> Option<&CachedSchema> {
        self.entries.get(id)
    }
    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
    #[cfg(test)]
    fn values(&self) -> impl Iterator<Item = &CachedSchema> {
        self.entries.values()
    }
    #[cfg(test)]
    fn clear(&mut self) {
        *self = Self::default();
    }
    fn insert(&mut self, id: NodeId, entry: CachedSchema) {
        self.remove(&id);
        self.bytes = self.bytes.saturating_add(Self::own_bytes(&entry));
        if let Some(identity) = entry.borrowed_identity {
            let slot = self.shared.entry(identity).or_insert_with(|| (Arc::clone(&entry.descriptor), entry.descriptor_bytes, 0));
            if slot.2 == 0 {
                self.bytes = self.bytes.saturating_add(slot.1);
            }
            slot.2 = slot.2.saturating_add(1);
        }
        self.entries.insert(id, entry);
    }
    fn remove(&mut self, id: &NodeId) {
        let Some(entry) = self.entries.remove(id) else { return };
        self.bytes = self.bytes.saturating_sub(Self::own_bytes(&entry));
        if let Some(identity) = entry.borrowed_identity
            && let Some(slot) = self.shared.get_mut(&identity)
        {
            slot.2 = slot.2.saturating_sub(1);
            if slot.2 == 0 {
                self.bytes = self.bytes.saturating_sub(slot.1);
                self.shared.remove(&identity);
            }
        }
    }
    fn retain(&mut self, keep: impl Fn(&NodeId) -> bool) {
        let gone: Vec<NodeId> = self.entries.keys().filter(|id| !keep(id)).copied().collect();
        for id in gone {
            self.remove(&id);
        }
    }
}

/// The cache's byte total, recomputed from scratch (tests check the running total against it).
#[cfg(test)]
fn cache_bytes(cache: &SchemaCache) -> usize {
    let mut shared = BTreeSet::new();
    let total = cache.entries.values().fold(0usize, |total, entry| {
        let descriptor = match entry.borrowed_identity {
            Some(identity) if !shared.insert(identity) => 0,
            Some(_) => entry.descriptor_bytes,
            None => 0,
        };
        total.saturating_add(SchemaCache::own_bytes(entry)).saturating_add(descriptor)
    });
    assert_eq!(total, cache.bytes, "running schema-cache total drifted");
    total
}
pub(crate) fn descriptor_bytes(descriptor: &nodecraft_nodes::NodeDescriptor) -> Option<usize> {
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.saturating_add(bytes.len());
            if self.0 > MAX_SCHEMA_CACHE_BYTES {
                return Err(std::io::Error::other("view schema budget"));
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter(0);
    serde_json::to_writer(&mut counter, descriptor).ok()?;
    // Conservative heap accounting for Vec/String/enum/tree overhead beyond wire text.
    counter.0.checked_mul(4).filter(|bytes| *bytes <= MAX_SCHEMA_CACHE_BYTES)
}
fn cached_schema<'a>(cache: &'a mut SchemaCache, session: &Session, node: &nodecraft_graph::Node, clock: u64) -> Option<&'a CachedSchema> {
    let kind = session.kinds().get(&node.kind).ok()?;
    let catalog = if nodecraft_nodes::generation::is_generation(&node.kind) {
        let binding = session.generation_catalog().and_then(|catalog| {
            catalog.validate_definition_binding(kind)?;
            Ok(catalog.stamp())
        });
        match binding {
            Ok(stamp) => Some(stamp),
            Err(_) => {
                cache.remove(&node.id);
                return None;
            }
        }
    } else {
        None
    };
    if cache.get(&node.id).is_some_and(|entry| entry.revision == session.revision() && entry.catalog == catalog) {
        if let Some(entry) = cache.entries.get_mut(&node.id) {
            entry.last_used = clock;
        }
        return cache.get(&node.id);
    }
    let admission::Admitted { descriptor, visible, enabled, roles, listed, bytes } = admission::admit(session, node, Some(cache))?;
    let (descriptor, borrowed_identity, bytes) = match descriptor {
        Cow::Borrowed(descriptor) => {
            // Safe pointer identity only: no raw-pointer dereference. Distinct borrowed variants
            // of one dynamic kind remain distinct; the registry outlives this view cache.
            let identity = descriptor as *const nodecraft_nodes::NodeDescriptor as usize;
            if let Some((shared, bytes, _)) = cache.shared.get(&identity) {
                (Arc::clone(shared), Some(identity), *bytes)
            } else {
                (Arc::new(descriptor.clone()), Some(identity), bytes)
            }
        }
        Cow::Owned(descriptor) => (Arc::new(descriptor), None, bytes),
    };
    let scene = session.document().canvases().values().find(|canvas| canvas.nodes().contains_key(&node.id));
    let mode = scene.filter(|_| catalog.is_some()).and_then(|canvas| generate::mode_of(session, canvas, node));
    cache.insert(
        node.id,
        CachedSchema {
            mode,
            descriptor,
            visible,
            enabled,
            roles,
            listed,
            catalog,
            descriptor_bytes: bytes,
            borrowed_identity,
            revision: session.revision(),
            last_used: clock,
        },
    );
    while cache.bytes > MAX_SCHEMA_CACHE_BYTES {
        let oldest = cache.entries.iter().filter(|(id, _)| **id != node.id).min_by_key(|(_, entry)| entry.last_used).map(|(id, _)| *id);
        if let Some(id) = oldest {
            cache.remove(&id);
        } else {
            cache.remove(&node.id);
            return None;
        }
    }
    cache.get(&node.id)
}

struct Drag {
    id: NodeId,
    gesture: String,
    pos: nodecraft_graph::Position,
}

/// A Shift-drag box select in progress: its world-space start and the selection it adds to.
/// Escape cancels it; a cancelled box keeps suppressing primary-drag panning until release.
struct Marquee {
    start: Pos2,
    base: Selection,
    cancelled: bool,
}

/// A new wire from either port side, or an existing wire picked up to reroute its input end.
struct Wiring {
    anchor: Endpoint,
    side: Side,
    port_type: PortType,
    /// The existing edge being rerouted; dropping it on empty canvas disconnects it.
    moving: Option<EdgeId>,
}

/// The rect of `node`'s card on `canvas`, from its kind's resolved instance: the card may not be there yet.
fn payload_rect(session: &Session, canvas: CanvasId, node: &nodecraft_graph::Node, t: &theme::Tokens) -> Rect {
    let admitted = admission::admit_uncached(session, node);
    card::rect(node, &admission::basis(session.document().canvases().get(&canvas), None, node, admitted.as_ref()), t)
}

/// How many floating areas quick-add will inspect for the pointer before refusing the key. The
/// bound keeps the ownership scan O(areas); tests assert against this value so the cap and the
/// fixture can't drift apart (#267).
pub(crate) const MAX_QUICK_ADD_AREAS: usize = 256;

/// The noodles between the cards in `painted`, and to and from the headers in `folded` which stand for the
/// cards of collapsed fields.
fn curves(
    canvas: &Canvas,
    painted: &BTreeMap<NodeId, Rect>,
    folded: &BTreeMap<NodeId, Rect>,
    t: &Tokens,
    inputs: &input_ports::Cache,
) -> Vec<(EdgeId, [Pos2; 4], Modality)> {
    canvas
        .edges()
        .values()
        .filter_map(|edge| {
            let from = canvas.nodes().get(&edge.from.node)?;
            let to = canvas.nodes().get(&edge.to.node)?;
            let place = |node: &Node, side, index, count| match folded.get(&node.id) {
                Some(header) => fields::anchor(*header, side, index, count),
                None => noodle::anchor(port_geometry(painted, node, t), side, index, count),
            };
            let (index, port) = from.outputs.iter().enumerate().find(|(_, port)| port.name == edge.from.port)?;
            let a = place(from, Side::Output, index, from.outputs.len());
            let ports = inputs.get(to);
            let index = ports.iter().position(|port| port.name == edge.to.port)?;
            let b = place(to, Side::Input, index, ports.len());
            Some((edge.id, noodle::bezier(a, b), port.port_type.modality))
        })
        .collect()
}

/// Selection queries offered by a card's context menu.
enum SelectQuery {
    Upstream,
    Downstream,
    Kind(String),
}

/// A kind's `quick_add` binding: one ASCII letter or digit, optionally after `Shift+`.
/// Anything else (Escape, arrows, other modifiers, non-ASCII) is not bound.
fn quick_add_key(spec: &str) -> Option<(egui::Modifiers, egui::Key)> {
    let (modifiers, key) = match spec.strip_prefix("Shift+") {
        Some(key) => (egui::Modifiers::SHIFT, key),
        None => (egui::Modifiers::NONE, spec),
    };
    let mut chars = key.chars();
    let single = chars.next().filter(|c| c.is_ascii_alphanumeric() && chars.next().is_none())?;
    egui::Key::from_name(&single.to_ascii_uppercase().to_string()).map(|key| (modifiers, key))
}

/// What the places of `node`'s ports are counted from. Of a card that isn't painted it is the title row alone:
/// how tall the rest is moves no port, and working that out for every wire of a large canvas in every frame
/// is dear. It keeps crossing noodles and an active wiring source that a pan or zoom took out of sight;
/// selection never uses it.
fn port_geometry(painted: &BTreeMap<NodeId, Rect>, node: &nodecraft_graph::Node, t: &theme::Tokens) -> Rect {
    painted.get(&node.id).copied().unwrap_or_else(|| card::place(node.pos, Vec2::new(t.card_width, t.card_head_height), t))
}

/// Cards a dragged noodle can drop on, with their world rects: only cards drawn this frame. A
/// card that wasn't drawn has no place on screen to drop on, and its static size could put a
/// phantom input inside the viewport.
fn drop_targets<'a>(canvas: &'a Canvas, painted: &'a BTreeMap<NodeId, Rect>) -> impl Iterator<Item = (&'a Node, Rect)> + 'a {
    painted.iter().filter_map(|(id, rect)| canvas.nodes().get(id).map(|node| (node, *rect)))
}

/// A card's world rect for box selection: as painted this frame, or for a card that wasn't drawn,
/// its resolved instance rect when the card could reach the box at all (the largest card at its
/// position). Cards that can't reach it skip the resolution.
fn box_geometry(painted: &BTreeMap<NodeId, Rect>, session: &Session, cache: &mut admission::GeometryCache, node: &Node, world: Rect, t: &Tokens) -> Rect {
    if let Some(rect) = painted.get(&node.id) {
        return *rect;
    }
    let largest = card::place(node.pos, card::broadphase_size(node, t), t);
    if !largest.intersects(world) {
        return largest;
    }
    cache.rect(session, node, t)
}
pub(crate) mod admission;

mod agent_chat;
mod app_mode;
mod appearance;
mod arrivals;
pub mod automation;
#[cfg(not(target_arch = "wasm32"))]
mod backup;
mod batch_review;
mod browser_providers;
mod budget_caps;
pub(crate) mod bypass;
mod canvases;
#[cfg(test)]
mod card_controls1114_tests;
mod card_menu;
mod card_states;
mod chosen;
mod comfy_mapping;
#[cfg(not(target_arch = "wasm32"))]
mod comfy_nodes;
#[cfg(not(target_arch = "wasm32"))]
mod comfy_server;
mod comments;
mod copy_result;
mod current;
mod deck_editor;
mod deck_presenter;
mod deck_thumbnails;
mod diagnostics;
mod drop;
mod editor_frame;
mod element_library_view;
mod elements;
pub(crate) mod empty_canvas;
mod export;
mod fields;
#[cfg(not(target_arch = "wasm32"))]
mod file_dialogs;
mod first_start;
mod floating_bounds;
#[cfg(not(target_arch = "wasm32"))]
mod folder_import;
mod free_spot;
mod generate;
mod held_open;
mod host;
mod image_tools;
mod input_ports;
mod journal_upkeep;
#[cfg(not(target_arch = "wasm32"))]
mod keep_aside;
#[cfg(not(target_arch = "wasm32"))]
mod keep_copy;
#[cfg(test)]
mod key_account_tests;
#[cfg(any(test, target_arch = "wasm32"))]
mod key_changes;
mod key_endpoints;
mod key_wiring;
#[cfg(test)]
mod key_wiring_tests;
mod layer_editor;
mod layer_fonts;
mod layout;
mod library_browsers;
#[cfg(not(target_arch = "wasm32"))]
mod library_import;
mod library_saved;
mod library_view;
#[cfg(test)]
mod list_price_tests;
mod live;
mod mask_badges;
mod mask_editor;
#[cfg(not(target_arch = "wasm32"))]
mod media_convert;
mod media_fixes;
mod mentions;
#[cfg(test)]
mod menus959_tests;
mod mesh_capture;
mod mesh_saved;
mod metrics;
mod models;
#[cfg(not(target_arch = "wasm32"))]
mod named_key_menu;
mod navigation;
mod new_project;
mod notice_actions;
mod notices;
mod price_cache;
mod project_storage;
mod provider_guide;
mod publish_technique;
mod recipe;
mod versions;
mod viewer;
use notices::NoticeKind;
pub(crate) use recipe::{INCLUDE as INCLUDE_RECIPE, INCLUDE_HINT as INCLUDE_RECIPE_HINT, PREVIEW as PREVIEW_RECIPE};
mod card_toolbar;
#[cfg(not(target_arch = "wasm32"))]
mod model_lists;
mod option_fetch;
mod order;
#[cfg(not(target_arch = "wasm32"))]
mod ownership_panel;
#[cfg(not(target_arch = "wasm32"))]
mod paid_results;
mod palette_navigation;
#[cfg(test)]
mod panel_check;
#[cfg(not(target_arch = "wasm32"))]
mod paste_image;
mod paste_media;
mod paste_workflow;
#[cfg(not(target_arch = "wasm32"))]
pub mod perf_run;
mod plugin_cards;
#[cfg(test)]
mod ports638_tests;
mod queue_panel;
mod read_only;
#[cfg(test)]
mod read_only_tests;
mod reader;
#[cfg(not(target_arch = "wasm32"))]
mod recovery;
mod result_details;
#[cfg(not(target_arch = "wasm32"))]
mod reveal;
mod reverse_wiring;
#[cfg(not(target_arch = "wasm32"))]
mod run_attention;
mod run_pictures;
mod runs;
mod search;
mod server_token;
pub mod settings_panel;
mod shader_editor;
mod sharing;
mod sheet_view;
pub(crate) mod shell;
mod shortcuts;
#[cfg(test)]
mod small_windows1115_tests;
mod spending_view;
mod split;
mod stale;
mod stale_badges;
#[cfg(not(target_arch = "wasm32"))]
pub mod storage;
mod styles;
mod tag_definitions;
mod tags;
mod technique_menu;
mod template_fetch;
mod timeline_editor;
mod timeline_output;
#[cfg(test)]
mod topbar_tests;
mod ui_scale;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod updates;
#[cfg(any(test, target_arch = "wasm32"))]
mod web_clipboard;
#[cfg(any(test, target_arch = "wasm32"))]
mod web_files;
#[cfg(test)]
mod whole_canvas_tests;
mod wire_body;
mod wire_rules;
#[cfg(test)]
mod wiring951_tests;
mod wiring_paint;
pub(crate) use export::card_unavailable as folder_saving_unavailable;
pub(crate) use export::{zip_button_label, zip_places};
#[cfg(target_arch = "wasm32")]
pub(crate) use web_files::pick_package;
#[cfg(any(test, target_arch = "wasm32"))]
mod web_journal;
/// Local dates for questions that compare two versions of the person's work.
#[cfg(not(target_arch = "wasm32"))]
mod when;

pub struct NodeCraftApp {
    pub theme: ThemeKind,
    pub view: CanvasView,
    pub session: Session,
    pub canvas: CanvasId,
    pub selection: Selection,
    pub canvas_prefs: CanvasSettings,
    pub navigation: Navigation,
    pub search: crate::search::Search,
    pub tag_filter: crate::tags::TagFilter,
    tag_definition: Option<tag_definitions::Editor>,
    tag_focus_ids: Vec<egui::Id>,
    tag_focused: bool,
    tag_session_identity: Option<Arc<()>>,
    tag_focus_pending: bool,
    tag_mailbox: Rc<RefCell<Option<serde_json::Value>>>,
    search_focused: bool,
    search_focus_pending: bool,
    search_mailbox: Rc<RefCell<Option<serde_json::Value>>>,
    pub comments: crate::comments::Discussions,
    comments_mailbox: Rc<RefCell<Option<serde_json::Value>>>,
    navigation_mailbox: Rc<RefCell<Option<serde_json::Value>>>,
    /// What `history.copy` last put on the clipboard, until the frame hands it to egui (#831).
    copied: Rc<RefCell<Option<nodecraft_engine::copy_cmds::Clip>>>,
    /// The theme and motion, shared with the session's `view.theme.set` and `view.motion.set`.
    look: appearance::Look,
    /// The look the window last took over and saved.
    look_applied: Option<(Theme, nodecraft_engine::settings::Motion)>,
    /// The interface size (#1107), shared with the session's `view.ui_scale.*` commands.
    ui_scale: ui_scale::UiScale,
    /// The size last applied to the window; `None` until the first frame applies one.
    ui_scale_applied: Option<nodecraft_engine::settings::InterfaceSize>,
    /// The Settings panel, and the settings shared with the session's `settings.*` commands.
    settings: settings_panel::SettingsPanel,
    #[cfg(not(target_arch = "wasm32"))]
    store: Option<nodecraft_engine::settings::SettingsStore>,
    #[cfg(not(target_arch = "wasm32"))]
    files: file_dialogs::FileDialogs,
    /// Project files in the browser (#118).
    #[cfg(any(test, target_arch = "wasm32"))]
    web_files: web_files::WebFiles,
    /// Unsaved work kept in the browser for recovery (#717); none when nothing can be kept.
    #[cfg(any(test, target_arch = "wasm32"))]
    web_recovery: Option<web_journal::WebRecovery>,
    pub viewport: Rect,
    pub notice: Option<String>,
    /// What the canvas shows for `notice` and the typed notices beside it (#1110); view state.
    notices: notices::Notices,
    /// The project last said to be read-only.
    read_only: Option<read_only::Told>,
    /// The *Include recipe* choice, its preview, and offers to rebuild dropped images.
    recipes: recipe::Recipes,
    stale_snapshot: Option<stale::StaleSnapshot>,
    /// Which cards show a stale badge, as of a revision (#211).
    stale_badges: Option<stale_badges::StaleBadges>,
    prices: price_cache::PriceCache,
    mask_badges: Option<mask_badges::MaskBadges>,
    card_states: card_states::CardStates,
    arrivals: arrivals::Arrivals,
    #[cfg(not(target_arch = "wasm32"))]
    drop_acquisition: drop::Acquisition,
    /// A folder being picked or read, to become a Folder card.
    #[cfg(not(target_arch = "wasm32"))]
    folder_import: folder_import::FolderImport,
    /// A copied image being read off the UI thread (#319).
    #[cfg(not(target_arch = "wasm32"))]
    image_paste: paste_image::ImagePaste,
    #[cfg(any(test, target_arch = "wasm32"))]
    web_paste: web_clipboard::ClipboardPaste,
    /// A browser drop being read (#319); native tests drive its import too.
    #[cfg(any(test, target_arch = "wasm32"))]
    web_drop: Option<drop::web::Pending>,
    editors: BTreeMap<NodeId, EditorState>,
    bulk: crate::bulk::Panel,
    drag: Option<Drag>,
    marquee: Option<Marquee>,
    /// Field zones' view state (#66).
    fields: fields::Fields,
    /// World rectangles painted this frame: authoritative for selection, noodle anchors,
    /// port drop targets and scoped host geometry, independent of schema-cache eviction.
    painted: BTreeMap<NodeId, Rect>,
    /// The selected cards that have come to the front since they were selected: it happens once, and
    /// again when another card comes into view.
    raised: BTreeSet<NodeId>,
    input_ports: input_ports::Cache,
    wiring: Option<Wiring>,
    /// A connection started from the keyboard (#1109), separate from a pointer drag.
    key_wiring: Option<key_wiring::KeyWiring>,
    /// Port handles drawn this frame, and last frame's, which the keyboard reads first.
    port_widgets: key_wiring::PortWidgets,
    /// The input order badge being dragged: its list input and edge.
    reordering: Option<(crate::order::Input, EdgeId)>,
    palette: Option<Palette>,
    /// The startup question about an earlier session's unsaved work (#408).
    #[cfg(not(target_arch = "wasm32"))]
    recovery: Option<recovery::RecoveryOffer>,
    /// Live recompute of action nodes (#88).
    live: live::Live,
    text_previews: crate::text_preview::Cache,
    /// Recovered work's kept journal, removed once that work is saved (#408).
    #[cfg(not(target_arch = "wasm32"))]
    recovered: Option<recovery::RecoveredWork>,
    /// The startup keep-aside of an earlier session's journal, while it runs (#1053).
    #[cfg(not(target_arch = "wasm32"))]
    keep_aside: Option<Box<keep_aside::KeepAside>>,
    /// This session's recovery journal, beside which the open project file is recorded.
    #[cfg(not(target_arch = "wasm32"))]
    recovery_journal: Option<std::path::PathBuf>,
    /// The window of every kept copy of unsaved work.
    #[cfg(not(target_arch = "wasm32"))]
    recovery_window: recovery::window::RecoveryWindow,
    /// What was last recorded there about the open project file.
    #[cfg(not(target_arch = "wasm32"))]
    recorded_origin: recovery::origin::Recording,
    #[cfg(not(target_arch = "wasm32"))]
    /// The window title last sent, so it is only sent when it changes.
    title: String,
    /// Image previews on cards (#386).
    previews: crate::preview::Previews,
    run_pictures: run_pictures::RunPictures,
    /// Video posters and players on cards (#105).
    videos: crate::video::Videos,
    /// Waveforms and the one sound playing, on cards (#106).
    audios: crate::audio::Audios,
    /// 3D models on cards (#111): decoded models, each card's camera, and whether a renderer is
    /// installed to draw them.
    meshes: crate::mesh_view::Meshes,
    mesh_views: std::collections::HashMap<NodeId, crate::mesh_view::MeshView>,
    mesh_gpu: bool,
    /// eframe's renderer, to free 3D previews no card draws any more.
    mesh_render: Option<eframe::egui_wgpu::RenderState>,
    /// When the last timed frame started, for the frame interval (#151).
    last_frame: Option<u64>,
    /// Whether every frame asks for the next at once, to time presented frames (#526).
    frame_pump: bool,
    /// Whether the last frame asked for the next at once, so its interval was presented.
    pumped: bool,
    /// When the last timed first pass started: a discarded pass isn't a presented frame.
    last_presented: Option<u64>,
    frame_workload: Option<nodecraft_engine::perf::Workload>,
    /// The rows × columns last chosen for "Split into grid".
    split_size: (u32, u32),
    /// The split being picked: seen in this frame's open menu, shown on the card next frame.
    split_seen: Option<(NodeId, u32, u32)>,
    split_shown: Option<(NodeId, u32, u32)>,
    /// The split a worker is cutting tiles for.
    splitting: Option<split::Splitting>,
    /// The "Turn into" menu after a new noodle was dropped on empty canvas.
    turn_into: Option<TurnInto>,
    shell: shell::Shell,
    model_choice: Option<models::ModelChoice>,
    /// The price confirmation a card's Generate opened (#83).
    run_confirm: Option<generate::RunConfirm>,
    /// The run that waits until its provider is set up (#1261).
    guide: provider_guide::Guide,
    /// Whether a run may start without a question, and what did.
    start_at_once: generate::StartAtOnce,
    /// The model picker lists only models whose provider is set up, until this window closes.
    ready_models_only: bool,
    /// The card whose menu a button opened, and where.
    menu_at: Option<card_toolbar::MenuAt>,
    /// Where the toolbar over the selected card is, for what keeps clear of it.
    toolbar: Option<Rect>,
    /// The node whose image the toolbar's Expand shows.
    viewer: Option<NodeId>,
    viewing: viewer::Viewer,
    /// The results ticked to go on with.
    chosen: chosen::ChosenResults,
    /// The PDF reader, when open (#590).
    reader: Option<reader::Reader>,
    /// The mask editor (#102), while open.
    mask_editor: Option<mask_editor::MaskEditor>,
    layer_editor: Option<layer_editor::LayerEditor>,
    shader_editor: Option<shader_editor::ShaderEditor>,
    /// Shaders edited but not applied, while their editor is closed.
    shader_drafts: shader_editor::ShaderDrafts,
    /// The palette or the shortcuts list, when a command asked for it this frame.
    asked_views: nodecraft_engine::shell_view_cmds::Opened,
    shortcuts_open: bool,
    presenter: Option<deck_presenter::Presenter>,
    deck_editor: Option<deck_editor::DeckEditor>,
    deck_thumbnails: deck_thumbnails::Cache,
    timeline_editor: Option<timeline_editor::TimelineEditor>,
    /// App mode's form (#95), while it is open.
    app_mode: Option<app_mode::AppMode>,
    on_form: app_mode::OnForm,
    /// A result's save dialog (#557), while open.
    exports: export::Exports,
    #[cfg(not(target_arch = "wasm32"))]
    keep_copy: keep_copy::KeepCopy,
    #[cfg(not(target_arch = "wasm32"))]
    backups: backup::Backups,
    /// Includes the closing pass, so release/shortcut events cannot leak to canvas owners.
    model_frame_owned: bool,
    /// egui drops focus on a bare Escape before the frame runs, so remember last frame's.
    text_focused: bool,
    /// Exact previous text owner survives Escape and disabled-toolbar interaction.
    last_text_focus: Option<egui::Id>,
    schemas: SchemaCache,
    /// The cards prompts can `@mention`, and blocked mentions (#505).
    mention_cache: mentions::Cache,
    marquee_geometry: admission::GeometryCache,
    /// The two-finger scroll or wheel gesture in progress, and who it belongs to (#413).
    scroll_gesture: crate::scroll_chain::Gesture,
    cache_clock: u64,
    next_gesture: u64,
    centred: bool,
    /// Media cards draw their prompt overlays (#321). `H` hides them for a clean board. View
    /// state only: it is never a document edit, a changeset or a saved setting, so a hidden
    /// overlay leaves `session.revision()` and undo/redo exactly as they were.
    prompt_overlays: bool,
    /// The API keys panel, and the accounts it lists (from settings).
    pub keys: crate::keys::KeysPanel,
    /// The plugin packages panel (#172).
    pub plugin_panel: crate::plugins::PluginsPanel,
    pub key_accounts: nodecraft_engine::settings::KeySettings,
    /// First-run guidance on an empty canvas and beside a lone Text card (#1119): on in the
    /// desktop and browser apps, off in headless sessions.
    pub guidance: bool,
    /// What is typed on an empty canvas, and the files being chosen for it (#1231).
    first_start: first_start::FirstStart,
    /// The Budgets panel, and the caps runs are checked against (from settings, #201).
    pub budgets: crate::budgets::BudgetsPanel,
    spending: spending_view::Spending,
    project_storage: project_storage::ProjectStoragePanel,
    versions: versions::VersionsPanel,
    details: result_details::ResultDetails,
    upkeep: journal_upkeep::Upkeep,
    /// Settings › Automation: the desktop app's built-in MCP server, once it hands one over (#116).
    pub automation: automation::AutomationPanel,
    diagnostics: diagnostics::DiagnosticsPanel,
    /// The log this process writes (rec-6), once the host handed it over.
    #[cfg(not(target_arch = "wasm32"))]
    log: Option<nodecraft_engine::diagnostics::Diagnostics>,
    budget_caps: nodecraft_engine::settings::BudgetSettings,
    browser_providers: Option<browser_providers::BrowserProviders>,
    /// Answers from the keychain thread (the app's `keys.store` service).
    #[cfg(not(target_arch = "wasm32"))]
    key_results: Option<nodecraft_engine::secrets::KeyResults>,
    /// Successful synchronous browser key writes (including non-panel commands).
    #[cfg(any(test, target_arch = "wasm32"))]
    key_changes: Option<Arc<key_changes::KeyChanges>>,
    /// The runs `run.start` hands over, and the providers they use (#409).
    runs: Option<runs::Runs>,
    /// Asking for the person while the window isn't in front (#1233).
    #[cfg(not(target_arch = "wasm32"))]
    attention: run_attention::RunAttention,
    /// Fetches the option lists `options.refresh` asks for (#529).
    option_fetch: Option<option_fetch::OptionFetcher>,
    #[cfg(not(target_arch = "wasm32"))]
    model_lists: Option<model_lists::ListFetcher>,
    template_fetch: Option<template_fetch::TemplateFetcher>,
    /// Reads the ComfyUI server's nodes `comfy.nodes.refresh` asks for (#9).
    #[cfg(not(target_arch = "wasm32"))]
    comfy_nodes: Option<comfy_nodes::ComfyNodesFetcher>,
    /// View-only draft of an existing workflow card's field selection (#947).
    comfy_mapping: Option<comfy_mapping::Editor>,
    publishing: Option<publish_technique::Publishing>,
    /// What was being filled in for canvases that are gone now.
    publishing_aside: Vec<publish_technique::Publishing>,
    /// A project whose opening was held back by what is typed here.
    held_open: Option<held_open::HeldOpen>,
    /// The tool panel this frame's Escape closes, taken before the canvas reads keys (#1116).
    tool_escape: Option<ToolEscape>,
    /// The ComfyUI server's address and its check (#9).
    #[cfg(not(target_arch = "wasm32"))]
    comfy_server: comfy_server::ComfyServerPanel,
    /// Checks for a newer release (#123).
    #[cfg(not(target_arch = "wasm32"))]
    updates: Option<updates::UpdateChecker>,
    /// Shares the project live through a relay, or joins one (#698), in the browser too (#699).
    sharing: Option<sharing::Sharing>,
    /// The plugin worker, and the change of what may run the session last took from it (#173).
    #[cfg(not(target_arch = "wasm32"))]
    plugins: Option<(Arc<nodecraft_engine::plugin_cmds::PluginWorker>, Option<u64>)>,
    /// The queue panel is open (#82).
    queue_open: bool,
    /// The batch items review, when open (#92).
    batch_review: Option<batch_review::BatchReview>,
    /// The quarantined-charge review, when open (#362).
    #[cfg(not(target_arch = "wasm32"))]
    ownership: Option<ownership_panel::OwnershipReview>,
    /// The Canvases panel (#1226) and the open sheet's table (#163).
    sheet: sheet_view::SheetView,
    /// The Techniques panel (#96).
    library: library_view::LibraryView,
    element_library: element_library_view::ElementLibraryView,
}
/// The time now, for [`nodecraft_engine::settings::KeySettings::note_changed`].
fn now_ms() -> u64 {
    // The browser has no clock here, and no second window that shares its settings.
    #[cfg(target_arch = "wasm32")]
    return 0;
    #[cfg(not(target_arch = "wasm32"))]
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
}

impl NodeCraftApp {
    /// Cancel one owner at a time: noodle, input order, marquee, then selection.
    fn cancel_canvas_gesture(&mut self) {
        if self.fields.drag.take().is_some() {
            return;
        }
        if self.wiring.take().is_some() {
            return;
        }
        if self.reordering.take().is_some() {
            return;
        }
        match &mut self.marquee {
            Some(marquee) if !marquee.cancelled => {
                marquee.cancelled = true;
                self.marquee_geometry.clear();
                self.selection = marquee.base.clone();
            }
            _ => {
                self.selection.clear();
                self.fields.selected = None;
            }
        }
    }

    pub fn new(ctx: &egui::Context) -> Result<Self, Error> {
        #[cfg(not(target_arch = "wasm32"))]
        let mut app = Self::headless()?;
        #[cfg(target_arch = "wasm32")]
        let (mut app, accounts) = Self::browser()?;
        // Before the first frame: in the browser egui has no fonts of its own to lay out text with.
        crate::fonts::install(ctx);
        app.apply_settings(ctx, &NodeCraftSettings::default());
        // The browser keeps the look and the interface size for this origin (#1107).
        #[cfg(target_arch = "wasm32")]
        {
            let (theme, motion) = Self::browser_look();
            app.apply_look(theme, motion);
        }
        #[cfg(target_arch = "wasm32")]
        app.apply_interface_size(Self::browser_interface_size());
        #[cfg(target_arch = "wasm32")]
        app.apply_browser_settings();
        // No settings file remembers the accounts in the browser: list the ones with a stored key.
        #[cfg(target_arch = "wasm32")]
        for account in &accounts {
            let _ = app.key_accounts.remember(account);
        }
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        app.guidance = true;
        Ok(app)
    }
    /// The app with settings from `store`, which it saves while running and flushes on exit.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_settings(ctx: &egui::Context, store: nodecraft_engine::settings::SettingsStore) -> Result<Self, Error> {
        Self::with_settings_and_storage(ctx, store, None)
    }

    /// [`Self::with_settings`], with project files when `storage` is given (#406): save and open
    /// work, edits are journalled for recovery, and `storage.open` is opened at startup.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_settings_and_storage(
        ctx: &egui::Context,
        mut store: nodecraft_engine::settings::SettingsStore,
        storage: Option<storage::StorageSetup>,
    ) -> Result<Self, Error> {
        // Made once per install and saved at once, before any provider is built (#409).
        if let Err(error) = nodecraft_engine::settings::ensure_install_salt(&mut store) {
            log::warn!("{}", error.message);
        }
        let settings = store.get().clone();
        let mut services = nodecraft_engine::commands::Services::default();
        // Without them the app still opens; Generate says why it can't run.
        let mut runs = match runs::Runs::new(&mut services, std::sync::Arc::new(nodecraft_engine::secrets::KeyringStore)) {
            Ok(runs) => Some(runs),
            Err(e) => {
                log::warn!("runs unavailable: {}", e.message);
                None
            }
        };
        // Keychain calls run on their own thread, so an unlock prompt never freezes the window.
        // If the thread can't start, the app runs without the keychain (the panel says so).
        // `keys.test` sends its check on the runs' runtime and HTTP client (#237).
        let key_tests = runs.as_ref().and_then(|runs| runs.key_test_host(settings.providers.clone(), store.dir().map(std::path::Path::to_path_buf)));
        let results = match nodecraft_engine::secrets::KeyWorker::spawn_with_tests(std::sync::Arc::new(nodecraft_engine::secrets::KeyringStore), key_tests) {
            Ok((worker, results)) => {
                nodecraft_engine::secrets::register_key_worker(&mut services, worker)?;
                Some(results)
            }
            Err(e) => {
                log::warn!("API keys unavailable: {}", e.message);
                None
            }
        };
        let option_fetch = match option_fetch::OptionFetcher::new(&mut services) {
            Ok(fetcher) => Some(fetcher),
            Err(e) => {
                log::warn!("option lists can't be fetched: {}", e.message);
                None
            }
        };
        let model_lists = match model_lists::ListFetcher::new(&mut services) {
            Ok(fetcher) => Some(fetcher),
            Err(e) => {
                log::warn!("LiteLLM's models can't be read: {}", e.message);
                None
            }
        };
        let comfy_nodes = match comfy_nodes::ComfyNodesFetcher::new(&mut services) {
            Ok(fetcher) => Some(fetcher),
            Err(e) => {
                log::warn!("ComfyUI workflows can't be imported: {}", e.message);
                None
            }
        };
        // Updates are staged in, and their outcome recorded in, the settings folder (#540).
        let channel = nodecraft_engine::build_info::CHANNEL;
        let mut updates = match updates::UpdateChecker::for_channel(channel, &mut services, store.dir().map(|d| d.join("updates"))) {
            Ok(checker) => checker,
            Err(e) => {
                log::warn!("updates can't be checked: {}", e.message);
                None
            }
        };
        let sharing = Self::register_sharing(&mut services, Box::new(sharing::open_window), std::sync::Arc::new(nodecraft_engine::secrets::KeyringStore));
        // Preserve the existing plugin/trust location. All package I/O, including opening
        // its index, runs on the worker; requests expose retained results through commands.
        let mut plugin_problem = None;
        let mut plugins = None;
        if let Some(dir) = store.dir().map(|d| d.join("plugins")) {
            let store_dir = dir.join("store");
            match Self::register_plugins(&mut services, dir) {
                Ok(worker) => {
                    plugins = Some((worker, None));
                    // Brokers read the store's grants before each request, so a revoke in another
                    // window sharing it stops them at once (#174).
                    if let Some(runs) = &mut runs {
                        runs.set_plugin_grants(nodecraft_engine::plugin_providers::GrantCheck::folder(store_dir));
                    }
                }
                Err(error) => {
                    log::warn!("plugin packages unavailable: {}", error.message);
                    plugin_problem = Some(format!("Plugin packages are unavailable: {}", error.message));
                }
            }
        }
        // A failed journal leaves a memory-only window; a failed project open keeps storage.
        let journal = storage.as_ref().map(|setup| setup.recovery.clone());
        let runs_journal = journal.as_ref().and_then(|recovery| recovery.parent()).map(|dir| dir.join("runs.json"));
        let missing_reason = if store.dir().is_none() {
            "Project files are unavailable: no writable settings folder is available for recovery. Check access to the settings folder, then close this window and reopen NodeCraft. This window's edits cannot be saved."
        } else {
            "Project files are unavailable: this window was opened without local project storage. Use the original NodeCraft window's File menu to open or save a project."
        };
        let (mut app, kept, owns_storage) = Self::from_storage_setup(services, storage, missing_reason)?;
        // While an earlier session's journal is kept aside, runs wait for its storage (#1053):
        // only a window that owns it keeps runs, and none may start unjournalled meanwhile.
        if let Some(job) = &mut app.keep_aside {
            job.after.runs = runs.take();
            job.after.runs_journal = runs_journal.clone();
        }
        if app.notice.is_none()
            && let Some(problem) = plugin_problem
        {
            app.notice = app.notices.error(problem);
        }
        app.plugins = plugins;
        app.guidance = true;
        // Unsaved work from a session that didn't close cleanly: ask before anything else (#408).
        if let Some(journal) = journal {
            app.attach_recovery(journal, kept);
        }
        app.key_results = results;
        if let Some(runs) = &mut runs {
            // Only a window that owns project storage (and so its folder's lock) keeps runs.
            let journal = runs_journal.filter(|_| owns_storage);
            if let Some(path) = &journal {
                runs.open_journal(path.clone());
            }
            if let Some(settings) = store.dir() {
                runs.share_spending(settings, journal.as_deref());
            }
            runs.install(&mut app.session);
        }
        app.runs = runs;
        app.option_fetch = option_fetch;
        app.model_lists = model_lists;
        // Verified templates kept from earlier updates (#954): the template worker reads and
        // checks them off the UI thread and writes new ones; never the network. The bundled set
        // stays the floor whatever the cache holds.
        let template_disk = store.dir().map(nodecraft_engine::templates::disk::FileCache::new);
        app.template_fetch = template_fetch::TemplateFetcher::new(template_fetch::TemplateFetcher::configured_source(), template_disk.clone())
            .and_then(|mut fetcher| {
                fetcher.bind(&mut app.session)?;
                Ok(fetcher)
            })
            .inspect_err(|error| log::warn!("templates unavailable: {}", error.message))
            .ok();
        if app.template_fetch.is_none() || template_disk.is_none() {
            // No worker (or no settings folder): read the cache inline, or keep one in memory.
            let cache: Box<dyn nodecraft_engine::templates::disk::TemplateCacheStore> = match template_disk {
                Some(disk) if app.template_fetch.is_none() => Box::new(disk),
                _ => Box::new(nodecraft_engine::templates::disk::MemoryCache::default()),
            };
            let problems = nodecraft_engine::templates::disk::install(&mut app.session, cache);
            if let Some(first) = problems.first() {
                log::warn!("template cache: {}", problems.join("; "));
                let told = format!("Some downloaded templates were skipped: {first}. Clear them from Techniques → Starter templates.");
                app.notice = app.notices.add(notices::NoticeKind::Warning, app.notice.take(), told, false);
            }
        }
        app.comfy_nodes = comfy_nodes;
        // The technique library every project shares (#96), beside the plugins; in memory when
        // settings aren't kept on disk.
        let library: Box<dyn nodecraft_engine::library::LibraryStore> = match store.dir() {
            Some(dir) => Box::new(nodecraft_engine::library::FileLibrary::new(dir.join("library"))),
            None => Box::new(nodecraft_engine::library::MemoryLibrary::default()),
        };
        if let Err(error) = nodecraft_engine::library::install(&mut app.session, library) {
            log::warn!("technique library unavailable: {}", error.message);
        }
        // The Elements library (#552), beside it.
        let elements: std::rc::Rc<dyn nodecraft_engine::element_library::ElementStore> = match store.dir() {
            Some(dir) => std::rc::Rc::new(nodecraft_engine::element_library::FileElements::new(dir.join("elements"))),
            None => std::rc::Rc::new(nodecraft_engine::element_library::MemoryElements::default()),
        };
        nodecraft_engine::element_library::install(&mut app.session, elements);
        // My library (#96): files saved to use in any project, beside it.
        let saved: std::rc::Rc<dyn nodecraft_engine::asset_library::AssetLibraryStore> = match store.dir() {
            Some(dir) => std::rc::Rc::new(nodecraft_engine::asset_library::FileAssetLibrary::new(dir.join("assets"))),
            None => std::rc::Rc::new(nodecraft_engine::asset_library::MemoryAssetLibrary::default()),
        };
        nodecraft_engine::asset_library::install(&mut app.session, saved);
        // The shader library (#90), beside it.
        let shaders: Box<dyn nodecraft_engine::library::LibraryStore> = match store.dir() {
            Some(dir) => Box::new(nodecraft_engine::shader_library::file_store(dir.join("shaders"))),
            None => Box::new(nodecraft_engine::library::MemoryLibrary::default()),
        };
        if let Err(error) = nodecraft_engine::shader_library::install(&mut app.session, shaders) {
            log::warn!("shader library unavailable: {}", error.message);
        }
        // The person's agent skills (#168), beside the library.
        let skills: std::rc::Rc<dyn nodecraft_engine::skills::SkillStore> = match store.dir() {
            Some(dir) => std::rc::Rc::new(nodecraft_engine::skills::FileSkills::new(dir.join("skills"))),
            None => std::rc::Rc::new(nodecraft_engine::skills::MemorySkills::default()),
        };
        if let Err(error) = nodecraft_engine::skills::install(&mut app.session, skills) {
            log::warn!("your skills are unavailable: {}", error.message);
        }
        #[cfg(not(target_arch = "wasm32"))]
        app.set_libraries_folder(store.dir().map(std::path::Path::to_owned));
        if let Some(updates) = &mut updates
            && let Some((kind, told)) = updates.take_after_update()
        {
            app.notice = app.notices.add(kind, app.notice.take(), told, true);
        }
        app.updates = updates;
        app.sharing = sharing;
        #[cfg(not(target_arch = "wasm32"))]
        if let (Some(sharing), Some(dir)) = (app.sharing.as_mut(), store.dir()) {
            sharing.keep_rooms_in(dir.join("shared-rooms"));
        }
        app.check_updates_at_startup(&settings.updates);
        app.apply_settings(ctx, &NodeCraftSettings::default());
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        app.apply_settings(ctx, &settings);
        app.store = Some(store);
        app.settle_desk();
        Ok(app)
    }

    /// Takes the values the shell uses from `settings` and restyles `ctx` for the theme.
    pub fn apply_settings(&mut self, ctx: &egui::Context, settings: &NodeCraftSettings) {
        self.apply_look(settings.appearance.theme, settings.appearance.motion);
        self.canvas_prefs = settings.canvas.clone();
        self.navigation.visible = self.map_was_open();
        self.recipes.include = settings.export.include_recipe;
        self.start_at_once.settings = settings.runs.clone();
        self.apply_interface_size(settings.appearance.interface_size);
        self.key_accounts = settings.keys.clone();
        self.set_budget_caps(settings.budgets.clone());
        self.set_media_tools(settings.media.tools());
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.settings.media = settings.media.clone();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.files.projects = nodecraft_engine::settings::ProjectSettings { recent: settings.projects.recent() };
        }
        if let Some(sharing) = self.sharing.as_mut() {
            sharing.set_relay(settings.share.relay.clone());
            sharing.set_called(settings.share.name.clone());
        }
        theme::set_reduced_motion(ctx, self.reduced_motion());
        theme::apply(ctx, self.theme);
        self.settle_desk();
    }

    /// Configure playback and rendering together from trusted host settings or startup discovery.
    /// The native host resolves paths before the frame loop; this does not inspect the filesystem.
    pub fn set_media_tools(&mut self, tools: Option<(&std::path::Path, &std::path::Path)>) {
        self.videos.configure(tools);
        self.audios.configure(tools);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(log) = &self.log {
            log.set_ffmpeg(tools.map(|(ffmpeg, _)| ffmpeg));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(runs) = self.runs.as_mut() {
            runs.set_video_tools(tools);
        }
    }

    /// The app with no host services but a technique library kept in memory.
    pub fn headless() -> Result<Self, Error> {
        Self::headless_with_library(Box::new(nodecraft_engine::library::MemoryLibrary::default()))
    }

    /// [`Self::headless`] keeping its technique library (#96) in `store`, and the person's skills
    /// (#168) in memory.
    pub fn headless_with_library(store: Box<dyn nodecraft_engine::library::LibraryStore>) -> Result<Self, Error> {
        Self::in_memory(nodecraft_engine::commands::Services::default(), store)
    }

    /// The app on `services`, with its technique library in `store` and skills in memory.
    fn in_memory(services: nodecraft_engine::commands::Services, store: Box<dyn nodecraft_engine::library::LibraryStore>) -> Result<Self, Error> {
        let mut app = Self::with_services(services)?;
        nodecraft_engine::library::install(&mut app.session, store)?;
        nodecraft_engine::element_library::install(&mut app.session, std::rc::Rc::new(nodecraft_engine::element_library::MemoryElements::default()));
        nodecraft_engine::asset_library::install(&mut app.session, std::rc::Rc::new(nodecraft_engine::asset_library::MemoryAssetLibrary::default()));
        nodecraft_engine::shader_library::install(&mut app.session, Box::new(nodecraft_engine::library::MemoryLibrary::default()))?;
        nodecraft_engine::skills::install(&mut app.session, std::rc::Rc::new(nodecraft_engine::skills::MemorySkills::default()))?;
        Ok(app)
    }

    /// The browser build (#118): provider keys kept in this origin's browser storage, answered at
    /// once (no keychain prompt can block). Also returns the accounts that already have a key.
    #[cfg(target_arch = "wasm32")]
    fn browser() -> Result<(Self, Vec<nodecraft_engine::secrets::Account>), Error> {
        use nodecraft_engine::secrets::{OriginStore, SecretStore, register_key_service};
        let store = std::sync::Arc::new(OriginStore::new(crate::web_storage::LocalStorage));
        let mut services = nodecraft_engine::commands::Services::default();
        let (providers, provider_notice) = nodecraft_engine::browser_providers::OriginProviders::load(std::sync::Arc::new(crate::web_storage::LocalStorage));
        providers.register(&mut services)?;
        let changed = Arc::new(key_changes::KeyChanges::default());
        register_key_service(&mut services, Arc::new(key_changes::ObservedStore::new(Arc::clone(&store) as Arc<dyn SecretStore>, Arc::clone(&changed))))?;
        let accounts = store.accounts().unwrap_or_else(|e| {
            log::warn!("API keys unavailable: {e}");
            Vec::new()
        });
        // Runs call providers straight from the page (#118), with the keys kept here. Without
        // them the app still opens; Generate says why it can't run.
        let runs = runs::Runs::new(&mut services, std::sync::Arc::clone(&store) as std::sync::Arc<dyn SecretStore>)
            .inspect_err(|e| log::warn!("runs unavailable: {}", e.message))
            .ok();
        // Without it the panel says plugin packages aren't available here.
        let picked = Self::register_session_plugins(&mut services).inspect_err(|e| log::warn!("plugin packages unavailable: {}", e.message)).ok();
        let option_fetch = option_fetch::OptionFetcher::browser(&mut services, std::sync::Arc::clone(&store) as std::sync::Arc<dyn SecretStore>)
            .inspect_err(|error| log::warn!("option lists unavailable: {}", error.message))
            .ok();
        let recovery = web_journal::WebRecovery::new(Box::<web_journal::IndexedDb>::default(), web_journal::fresh_slot());
        // Live sharing through a relay over the page's WebSocket (#699).
        let sharing = Self::register_sharing(&mut services, Box::new(sharing::open_window), std::sync::Arc::clone(&store) as std::sync::Arc<dyn SecretStore>);
        let mut app = Self::with_web_files(services, web_files::WebFiles::browser(), Some(recovery))?;
        app.sharing = sharing;
        app.plugin_panel.picked_files = picked;
        if let Some(runs) = &runs {
            runs.install(&mut app.session);
        }
        app.runs = runs;
        app.key_changes = Some(changed);
        app.option_fetch = option_fetch;
        // The browser keeps downloaded templates for this page's session only.
        nodecraft_engine::templates::disk::install(&mut app.session, Box::new(nodecraft_engine::templates::disk::MemoryCache::default()));
        app.template_fetch = template_fetch::TemplateFetcher::browser()
            .and_then(|mut fetcher| {
                fetcher.bind(&mut app.session)?;
                Ok(fetcher)
            })
            .inspect_err(|error| log::warn!("templates unavailable: {}", error.message))
            .ok();
        app.notice = provider_notice.clone().and_then(|notice| app.notices.error(notice));
        app.browser_providers = Some(browser_providers::BrowserProviders::new(providers, provider_notice));
        // Recovery is a safety net, not a save: leaving with unsaved work still asks first.
        web_files::guard_unload(Rc::clone(&app.web_files.unsaved));
        Ok((app, accounts))
    }

    /// The in-canvas agent's settings (#114), or the defaults without a settings file.
    /// The provider settings the app runs with: the store's on the desktop (loaded at startup),
    /// the site's in the browser.
    pub fn loaded_provider_settings(&self) -> nodecraft_engine::settings::ProviderSettings {
        self.provider_settings()
    }

    pub fn agent_settings(&self) -> nodecraft_engine::settings::AgentSettings {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(store) = &self.store {
            return store.get().agent.clone();
        }
        nodecraft_engine::settings::AgentSettings::default()
    }

    /// Changes the agent's settings; they are saved with the others. Without a settings file the
    /// change is dropped.
    pub fn update_agent_settings(&mut self, change: impl FnOnce(&mut nodecraft_engine::settings::AgentSettings)) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(store) = &mut self.store {
            store.update(|settings| change(&mut settings.agent));
        }
        #[cfg(target_arch = "wasm32")]
        let _ = change;
    }

    /// Replaces the agent's settings and writes the settings file now (#1063): the agent's settings
    /// screen saves with one confirmed write. Why it couldn't be written, if it couldn't: the
    /// change still holds for this session.
    pub fn save_agent_settings(&mut self, agent: nodecraft_engine::settings::AgentSettings) -> Result<(), String> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(store) = &mut self.store {
            store.update(|settings| settings.agent = agent);
            if store.is_read_only() {
                return Err("the settings file can't be written, so this holds until NodeCraft closes".into());
            }
            let saved = store.flush();
            self.use_merged();
            return saved.map_err(|_| "the settings file couldn't be saved; this holds until NodeCraft closes".to_owned());
        }
        let _ = agent;
        Err("there is no settings file here, so this holds until NodeCraft closes".into())
    }

    /// The `plugins` service over the package store in `dir` (`store/`, `trust.json`). No
    /// package may take an ID the app registers; no host implementation is bindable yet.
    #[cfg(not(target_arch = "wasm32"))]
    fn register_plugins(
        services: &mut nodecraft_engine::commands::Services,
        dir: std::path::PathBuf,
    ) -> Result<Arc<nodecraft_engine::plugin_cmds::PluginWorker>, Error> {
        use nodecraft_engine::plugin_cmds::{PluginHost, PluginWorker, register_plugin_worker};
        let host = PluginHost { trust: Some(dir.join("trust.json")), taken: nodecraft_engine::plugin_cmds::host_ids()?, bindings: Default::default() };
        let worker = PluginWorker::spawn(move || nodecraft_plugin_store::Store::open(nodecraft_plugin_store::FolderBackend::new(dir.join("store"))?), host)?;
        register_plugin_worker(services, Arc::clone(&worker))?;
        Ok(worker)
    }

    /// The browser's `plugins` service (#823): a store in memory, for this session only, filled
    /// from files the person picks. Nothing in it runs; there is no trust file.
    #[cfg(target_arch = "wasm32")]
    fn register_session_plugins(services: &mut nodecraft_engine::commands::Services) -> Result<nodecraft_engine::plugin_cmds::PickedPackage, Error> {
        use nodecraft_engine::plugin_cmds::{PluginHost, register_session_plugins};
        let store = nodecraft_plugin_store::Store::open(nodecraft_plugin_store::MemoryBackend::default())?;
        register_session_plugins(services, store, PluginHost { trust: None, taken: nodecraft_engine::plugin_cmds::host_ids()?, bindings: Default::default() })
    }

    /// Hands the session what the plugin store may run whenever that changes (#173); the first
    /// frame asks the worker to read the store.
    #[cfg(not(target_arch = "wasm32"))]
    fn tick_plugins(&mut self, ctx: &egui::Context) {
        let Some((worker, seen)) = &mut self.plugins else { return };
        // Until the first refresh is queued, ask again each frame.
        if seen.is_none() && !worker.refresh() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
            return;
        }
        let changes = worker.changes();
        if *seen == Some(changes) {
            // The worker reads the store again for changes another window made (#174); look
            // again after its next read even while nothing else repaints.
            ctx.request_repaint_after(nodecraft_engine::plugin_cmds::worker::REREAD);
            return;
        }
        let (changes, loaded, plugins) = worker.published();
        *seen = Some(changes);
        let before = Arc::clone(self.session.plugins());
        let published = self.session.set_plugins(plugins);
        if let Err(error) = &published {
            log::warn!("plugin actions unavailable: {}", error.message);
        }
        if !Arc::ptr_eq(&before, self.session.plugins()) {
            self.plugins_changed();
        }
        // Even when nothing changed: an empty store, once read, tells restored jobs their plugin
        // is gone. Plugins read in part, or that couldn't be published, aren't known.
        if let Some(Err(error)) = self.runs.as_mut().map(|runs| runs.set_plugins(&mut self.session, loaded && published.is_ok())) {
            log::warn!("plugin providers unavailable: {}", error.message);
        }
        ctx.request_repaint();
    }

    /// The headless app with these host services on its session (the keychain, for one), and a sample
    /// Text card on its canvas.
    pub fn with_services(services: nodecraft_engine::commands::Services) -> Result<Self, Error> {
        let kinds = nodecraft_engine::generation_catalog::default_registry()?.0;
        let (mut document, canvas) = Self::starter_document()?;
        let mut values = BTreeMap::new();
        values.insert("text".into(), Value::Text("A quiet forest at dawn, soft light through the trees.".into()));
        let mut node = kinds.get("source.text")?.descriptor().instantiate(NodeId::from_bytes([3; 16]), &values)?;
        node.pos = nodecraft_graph::Position { x: -160.0, y: -110.0 };
        Change::AddNode { canvas, node }.apply(&mut document)?;
        let session = Session::new(document)?.with_services(services);
        Self::from_session(session, canvas)
    }

    /// The file command whose key was pressed: ⌘S, ⇧⌘S, ⌘O, and ⌘N outside the browser, which opens
    /// a window with it before the page hears of it.
    fn take_file_key(ui: &mut egui::Ui) -> Option<&'static str> {
        const KEYS: [(&str, &str); 4] =
            [("Command+Shift+S", "file.save_as"), ("Command+S", "file.save"), ("Command+O", "file.open"), ("Command+N", "file.new")];
        ui.input_mut(|input| {
            let mut pressed = None;
            for (key, id) in KEYS {
                if (id != "file.new" || cfg!(not(target_arch = "wasm32"))) && consume_shortcut(input, key) {
                    pressed = pressed.or(Some(id));
                }
            }
            pressed
        })
    }

    /// Runs the file command `id` from its key; what to say about it.
    fn file_shortcut(&mut self, ctx: &egui::Context, id: &'static str) -> Option<String> {
        #[cfg(not(target_arch = "wasm32"))]
        self.begin_file(id, ctx);
        #[cfg(target_arch = "wasm32")]
        {
            self.notice = None;
            self.web_file(id, ctx);
        }
        self.notice.take()
    }

    /// After a project replaced the document: its first canvas, nothing selected or edited.
    fn after_file_open(&mut self) {
        // It is the person's own, whatever a link let them do with the shared project before it.
        // While that is still shared, the sharing says what may be done until it has ended.
        if self.shared_from_here().is_none() {
            self.session.set_access(nodecraft_engine::access::Access::owner());
        }
        if let Some(canvas) = sheet_view::home_canvas(self.session.document()) {
            self.canvas = canvas;
        }
        self.selection.clear();
        self.editors.clear();
        self.mesh_views.clear();
        self.details.replaced();
        self.centred = false;
        self.sheet.project_replaced();
        self.close_editors();
        if let Some(runs) = &self.runs {
            runs.project_opened(&mut self.session);
        }
    }

    /// Lets go of what was open on a card or about to be done to one, when its project is gone. A
    /// shader's unapplied changes stay with that project ([`Self::shaders_applied`]).
    fn close_editors(&mut self) {
        self.palette = None;
        self.turn_into = None;
        self.menu_at = None;
        self.model_choice = None;
        self.run_confirm = None;
        self.viewer = None;
        self.reader = None;
        self.mask_editor = None;
        self.layer_editor = None;
        self.presenter = None;
        self.deck_editor = None;
        self.timeline_editor = None;
        self.app_mode = None;
        self.comfy_mapping = None;
        self.batch_review = None;
    }

    /// A kept state took the project's place, as a copy no file holds.
    fn kept_opened(&mut self) {
        self.versions.replaced();
        self.after_file_open();
    }

    /// The project a new window starts with: one empty canvas, which asks what to make.
    fn starter_document() -> Result<(Project, CanvasId), Error> {
        nodecraft_engine::starter::project(ProjectId::from_bytes(starter_id()))
    }
    pub fn from_session(mut session: Session, canvas: CanvasId) -> Result<Self, Error> {
        if !session.document().canvases().contains_key(&canvas) {
            return Err(Error::new(ErrorKind::NotFound, "canvas does not exist"));
        }
        metrics::install_clock(&mut session);
        session.swap_resource(Some(layout::template_card_sizes()));
        let ui_scale = ui_scale::UiScale::default();
        nodecraft_engine::ui_scale_cmds::install(&mut session, ui_scale.clone())?;
        let look = appearance::Look::default();
        nodecraft_engine::appearance_cmds::install(&mut session, look.clone())?;
        let desk = nodecraft_engine::settings_cmds::Desk::new(look.clone(), ui_scale.clone());
        nodecraft_engine::settings_cmds::install(&mut session, desk.clone())?;
        let navigation_mailbox = Rc::new(RefCell::new(None));
        let mailbox = Rc::clone(&navigation_mailbox);
        session.register_host_service(nodecraft_engine::navigation_cmds::SERVICE, move |request| {
            let mut slot = mailbox.try_borrow_mut().map_err(|_| Error::new(ErrorKind::Conflict, "navigation host is busy"))?;
            if slot.is_some() {
                return Err(Error::new(ErrorKind::Conflict, "navigation request is already pending"));
            }
            *slot = Some(request.clone());
            Ok(json!({"accepted":true}))
        })?;
        let asked_views = nodecraft_engine::shell_view_cmds::Opened::default();
        let search_mailbox = Rc::new(RefCell::new(None));
        let mailbox = Rc::clone(&search_mailbox);
        session.register_host_service(nodecraft_engine::search_cmds::SERVICE, move |request| {
            let mut slot = mailbox.try_borrow_mut().map_err(|_| Error::new(ErrorKind::Conflict, "search host is busy"))?;
            if slot.is_some() {
                return Err(Error::new(ErrorKind::Conflict, "search request is already pending"));
            }
            *slot = Some(request.clone());
            Ok(json!({"accepted":true}))
        })?;
        let comments_mailbox = Rc::new(RefCell::new(None));
        let mailbox = Rc::clone(&comments_mailbox);
        session.register_host_service(nodecraft_engine::comment_cmds::SERVICE, move |request| {
            let mut slot = mailbox.try_borrow_mut().map_err(|_| Error::new(ErrorKind::Conflict, "discussions host is busy"))?;
            if slot.is_some() {
                return Err(Error::new(ErrorKind::Conflict, "discussion request is already pending"));
            }
            *slot = Some(request.clone());
            Ok(json!({"accepted":true}))
        })?;
        let tag_mailbox = Rc::new(RefCell::new(None));
        let mailbox = Rc::clone(&tag_mailbox);
        session.register_host_service(nodecraft_engine::tag_filter_cmds::SERVICE, move |request| {
            let mut slot = mailbox.try_borrow_mut().map_err(|_| Error::new(ErrorKind::Conflict, "tag host is busy"))?;
            if slot.is_some() {
                return Err(Error::new(ErrorKind::Conflict, "tag request is already pending"));
            }
            *slot = Some(request.clone());
            Ok(serde_json::json!({"accepted":true}))
        })?;
        let copied = copy_result::register(&mut session)?;
        let mut app = Self {
            theme: ThemeKind::default(),
            view: CanvasView::default(),
            session,
            canvas,
            selection: Selection::default(),
            canvas_prefs: CanvasSettings::default(),
            navigation: Navigation::default(),
            search: crate::search::Search::default(),
            tag_filter: crate::tags::TagFilter::default(),
            tag_definition: None,
            tag_focus_ids: Vec::new(),
            tag_focused: false,
            tag_session_identity: None,
            tag_focus_pending: false,
            tag_mailbox,
            search_focused: false,
            search_focus_pending: false,
            search_mailbox,
            comments: crate::comments::Discussions::default(),
            comments_mailbox,
            navigation_mailbox,
            copied,
            look,
            look_applied: Some(Default::default()),
            ui_scale,
            ui_scale_applied: None,
            settings: settings_panel::SettingsPanel::new(desk),
            #[cfg(not(target_arch = "wasm32"))]
            store: None,
            #[cfg(not(target_arch = "wasm32"))]
            files: Default::default(),
            #[cfg(any(test, target_arch = "wasm32"))]
            web_files: web_files::WebFiles::detached(),
            #[cfg(any(test, target_arch = "wasm32"))]
            web_recovery: None,
            viewport: Rect::NOTHING,
            notice: None,
            notices: notices::Notices::default(),
            read_only: None,
            recipes: Default::default(),
            stale_snapshot: None,
            stale_badges: None,
            prices: Default::default(),
            mask_badges: None,
            card_states: Default::default(),
            arrivals: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            drop_acquisition: drop::Acquisition::new(),
            #[cfg(not(target_arch = "wasm32"))]
            folder_import: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            image_paste: paste_image::ImagePaste::new(),
            #[cfg(any(test, target_arch = "wasm32"))]
            web_paste: Default::default(),
            #[cfg(any(test, target_arch = "wasm32"))]
            web_drop: None,
            editors: BTreeMap::new(),
            bulk: Default::default(),
            drag: None,
            marquee: None,
            fields: fields::Fields::default(),
            painted: BTreeMap::new(),
            raised: BTreeSet::new(),
            input_ports: input_ports::Cache::default(),
            wiring: None,
            key_wiring: None,
            port_widgets: Default::default(),
            reordering: None,
            palette: None,
            #[cfg(not(target_arch = "wasm32"))]
            recovery: None,
            live: Default::default(),
            text_previews: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            recovered: None,
            #[cfg(not(target_arch = "wasm32"))]
            keep_aside: None,
            #[cfg(not(target_arch = "wasm32"))]
            recovery_journal: None,
            #[cfg(not(target_arch = "wasm32"))]
            recovery_window: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            recorded_origin: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            title: String::new(),
            previews: crate::preview::Previews::default(),
            run_pictures: Default::default(),
            videos: crate::video::Videos::default(),
            audios: crate::audio::Audios::default(),
            meshes: crate::mesh_view::Meshes::default(),
            mesh_views: std::collections::HashMap::new(),
            mesh_gpu: false,
            mesh_render: None,
            last_frame: None,
            frame_pump: false,
            pumped: false,
            last_presented: None,
            frame_workload: None,
            split_size: (2, 2),
            split_seen: None,
            split_shown: None,
            splitting: None,
            turn_into: None,
            shell: Default::default(),
            model_choice: None,
            run_confirm: None,
            guide: Default::default(),
            start_at_once: Default::default(),
            ready_models_only: false,
            menu_at: None,
            toolbar: None,
            viewer: None,
            viewing: Default::default(),
            chosen: Default::default(),
            reader: None,
            mask_editor: None,
            layer_editor: None,
            shader_editor: None,
            shader_drafts: Default::default(),
            asked_views,
            shortcuts_open: false,
            presenter: None,
            deck_editor: None,
            deck_thumbnails: Default::default(),
            timeline_editor: None,
            app_mode: None,
            on_form: Default::default(),
            exports: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            keep_copy: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            backups: Default::default(),
            model_frame_owned: false,
            text_focused: false,
            last_text_focus: None,
            schemas: SchemaCache::default(),
            mention_cache: mentions::Cache::default(),
            marquee_geometry: admission::GeometryCache::default(),
            scroll_gesture: crate::scroll_chain::Gesture::default(),
            cache_clock: 0,
            next_gesture: 0,
            centred: false,
            prompt_overlays: true,
            keys: crate::keys::KeysPanel::default(),
            plugin_panel: crate::plugins::PluginsPanel::default(),
            key_accounts: nodecraft_engine::settings::KeySettings::default(),
            guidance: false,
            first_start: Default::default(),
            budgets: crate::budgets::BudgetsPanel::default(),
            spending: Default::default(),
            project_storage: Default::default(),
            versions: Default::default(),
            details: Default::default(),
            upkeep: Default::default(),
            automation: automation::AutomationPanel::default(),
            diagnostics: diagnostics::DiagnosticsPanel::default(),
            #[cfg(not(target_arch = "wasm32"))]
            log: None,
            budget_caps: nodecraft_engine::settings::BudgetSettings::default(),
            browser_providers: None,
            #[cfg(not(target_arch = "wasm32"))]
            key_results: None,
            #[cfg(any(test, target_arch = "wasm32"))]
            key_changes: None,
            runs: None,
            #[cfg(not(target_arch = "wasm32"))]
            attention: Default::default(),
            option_fetch: None,
            #[cfg(not(target_arch = "wasm32"))]
            model_lists: None,
            template_fetch: None,
            #[cfg(not(target_arch = "wasm32"))]
            comfy_nodes: None,
            comfy_mapping: None,
            publishing: None,
            publishing_aside: Vec::new(),
            held_open: None,
            tool_escape: None,
            #[cfg(not(target_arch = "wasm32"))]
            comfy_server: comfy_server::ComfyServerPanel::default(),
            #[cfg(not(target_arch = "wasm32"))]
            updates: None,
            sharing: None,
            #[cfg(not(target_arch = "wasm32"))]
            plugins: None,
            queue_open: false,
            batch_review: None,
            #[cfg(not(target_arch = "wasm32"))]
            ownership: None,
            sheet: sheet_view::SheetView::default(),
            library: library_view::LibraryView::default(),
            element_library: element_library_view::ElementLibraryView::default(),
        };
        app.offer_views();
        Ok(app)
    }
    /// Replace a document session together with scoped view services and all view caches.
    /// Assigning the public session field directly is not a supported live-host replacement path.
    pub fn replace_session(&mut self, session: Session, canvas: CanvasId) -> Result<(), Error> {
        self.use_desk();
        let mut next = Self::from_session(session, canvas)?;
        next.apply_look(self.look.theme(), self.look.motion());
        next.theme = self.theme;
        next.look_applied = self.look_applied;
        next.canvas_prefs = self.canvas_prefs.clone();
        next.navigation.visible = self.navigation.visible;
        next.recipes.include = self.recipes.include;
        next.start_at_once.carry(&mut self.start_at_once);
        next.ready_models_only = self.ready_models_only;
        next.settings.carry(&mut self.settings);
        #[cfg(not(target_arch = "wasm32"))]
        next.attention.carry(&self.attention);
        next.shell.keep_host(&self.shell);
        // Retain bounded dirty/orphan discussion drafts with their original Session token.
        // New host services and view caches belong to the replacement Session.
        let mut discussions = std::mem::take(&mut self.comments);
        discussions.reset_session_view();
        next.comments = discussions;
        #[cfg(not(target_arch = "wasm32"))]
        {
            next.store = self.store.take();
            // An OS picker is not cancelled by dropping its future. Keep its occupied
            // slot and original Session stamp until completion, plus bounded recents.
            next.files = std::mem::take(&mut self.files);
        }
        next.settle_desk();
        *self = next;
        Ok(())
    }
    pub fn home(&mut self) -> Pos2 {
        self.navigation.geometry.refresh(&mut self.session, self.canvas, self.theme);
        self.navigation.geometry.rects.values().copied().reduce(|a, b| a.union(b)).map_or(Pos2::ZERO, |cards| self.home_clear_of_row(cards))
    }
    /// One frame of the canvas, timed for performance capture when it's running (#151).
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let started = self.frame_started(ui.ctx().current_pass_index() == 0);
        self.show_frame(ui);
        self.commit_mesh_views(ui.ctx(), false);
        self.deliver_copy(ui.ctx());
        #[cfg(not(target_arch = "wasm32"))]
        self.export_close_overlay(ui.ctx());
        self.frame_finished(started);
        self.pumped = self.frame_pump && self.session.perf().enabled();
        if self.pumped {
            ui.ctx().request_repaint();
        }
    }

    fn show_frame(&mut self, ui: &mut egui::Ui) {
        self.settings_frame(ui.ctx());
        self.look_frame(ui);
        self.keep_canvas();
        self.keep_publishing();
        self.offer_held_open();
        self.keep_chosen();
        // Before anything reads the keyboard: Ctrl+Alt+= must not also zoom the canvas.
        self.ui_scale_frame(ui.ctx());
        // Escape on a focused notice is the notice's alone (#1110).
        self.notices.take_escape(ui.ctx(), &mut self.notice);
        #[cfg(any(test, target_arch = "wasm32"))]
        self.browser_paste_frame(ui.ctx());
        // Dismissing or choosing from a palette must not replay another key from the same
        // input frame as a canvas shortcut. Keep ownership even after palette.show closes it.
        let palette_owned_input = self.palette.is_some();
        // The "Turn into" menu takes letters for kinds exactly as a text field does, and its entry
        // keys are those kinds' quick-add letters. Real backends deliver `Event::Key` and
        // `Event::Text` in one raw-input frame, so one keypress arrives in this same frame: a pick
        // closes the menu and clears `self.turn_into` before `quick_add` runs at the end of the
        // frame, and the inline `turn_into.is_some()` gate would be too late. Keep the ownership
        // frozen even after the menu closes, so one keypress creates one node (#267).
        let turn_into_owned_input = self.turn_into.is_some();
        #[cfg(not(target_arch = "wasm32"))]
        let recovery_owns_input = self.recovery.is_some() || self.keeping_aside();
        #[cfg(target_arch = "wasm32")]
        let recovery_owns_input = self.web_recovery_owns_input();
        #[cfg(not(target_arch = "wasm32"))]
        {
            // The startup keep-aside first (#1053): until it settles there is no storage.
            self.keep_aside_frame(ui.ctx());
            // For hosts that draw without calling `logic` first (tests); a no-op once started.
            self.begin_startup_open();
            self.poll_save(ui.ctx());
            if !self.recovery_deciding() {
                self.journal_upkeep(ui.ctx());
            }
            let t = *self.theme.tokens();
            self.recovery_dialog(ui.ctx(), &t);
            self.track_recovery(ui.ctx());
            // Not while the startup question is open: its answer may replace the document.
            if !self.recovery_deciding() {
                self.live_recompute(ui.ctx());
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.web_recovery_frame(ui.ctx());
            // Not while the load's recovery question is pending: its answer may replace the
            // document.
            if !self.web_recovery_owns_input() {
                self.journal_upkeep(ui.ctx());
                self.live_recompute(ui.ctx());
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let file_owns_input = self.file_dialog_frame(ui.ctx());
        #[cfg(target_arch = "wasm32")]
        let file_owns_input = self.web_files_frame(ui.ctx());
        // The grid picked in last frame's menu shows this frame; it goes when the menu closes.
        self.split_shown = self.split_seen.take();
        self.previews.poll(ui.ctx());
        self.poll_export(ui.ctx());
        #[cfg(not(target_arch = "wasm32"))]
        if self.export_close_owns_input() {
            // Continue the worker while the close prompt owns every UI input. The modal
            // is painted last by show(), above any document editor or canvas gesture.
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let file_owns_input = self.keep_copy_question(ui.ctx()) || file_owns_input;
        #[cfg(not(target_arch = "wasm32"))]
        let file_owns_input = self.backup_frame(ui.ctx()) || file_owns_input;
        let file_owns_input = self.results_overlay(ui.ctx()) || self.card_export_overlay(ui.ctx()) || self.export_overlay(ui.ctx()) || file_owns_input;
        // Drawn after the results window, which can open it: it goes on top.
        let file_owns_input = self.recipe_overlay(ui.ctx()) || file_owns_input;
        let file_owns_input = self.sheet_import_overlay(ui.ctx()) || file_owns_input;
        self.videos.poll(ui.ctx());
        self.audios.poll(ui.ctx());
        self.meshes.poll();
        if let Some(render) = &self.mesh_render {
            crate::mesh_view::prune(render, ui.ctx().cumulative_frame_nr());
        }
        let surrender_focus_on = ui.ctx().options(|o| o.input_options.surrender_focus_on);
        self.cache_clock = self.cache_clock.saturating_add(1);
        let changed_session = self.marquee_geometry.prepare(&mut self.session, self.canvas, self.theme);
        if changed_session {
            self.schemas = SchemaCache::default();
        }
        if self.marquee.as_ref().is_none_or(|m| m.cancelled) {
            self.marquee_geometry.clear();
        }
        self.schemas.refresh_generation(&self.session);
        self.text_previews.prepare(&mut self.session, self.canvas, &self.live.errors, self.theme.tokens());
        self.fields_sync();
        let t = self.theme.tokens();
        let viewport = ui.max_rect();
        self.viewport = viewport;
        self.hand_in_text(ui.ctx());
        self.arrange_dock(ui.ctx());
        self.keep_middle(ui.ctx());
        // Panels drawn before the row (viewers) use this frame's area; republished below.
        self.publish_floating_bounds(ui.ctx());
        self.cover_navigation(ui.ctx(), false);
        #[cfg(not(target_arch = "wasm32"))]
        let file_menu_owns_input = self.file_menu(ui, t);
        #[cfg(target_arch = "wasm32")]
        let file_menu_owns_input = self.web_file_menu(ui, t);
        if file_menu_owns_input {
            shell::project_menu::clear_menu_input(ui.ctx());
        }
        if !self.centred {
            let home = self.home();
            self.view.reset(viewport, home);
            // The first frame is laid out before the interface size counts: again once it does.
            self.centred = self.at_interface_size(ui.ctx());
        }
        let mut model_blocks = self.model_overlay(ui);
        // Questions own the keyboard before any canvas handler reads it (#1116).
        model_blocks |= self.rename_window(ui.ctx());
        model_blocks |= self.text_previews.overlay(ui.ctx(), t);
        // Before the price confirmation, which a run from the form opens on top of it.
        model_blocks |= self.app_overlay(ui, file_owns_input);
        model_blocks |= self.run_overlay(ui);
        model_blocks |= self.mask_overlay(ui);
        model_blocks |= self.layer_overlay(ui);
        model_blocks |= self.deck_editor_overlay(ui);
        model_blocks |= self.deck_overlay(ui);
        model_blocks |= self.timeline_overlay(ui);
        model_blocks |= self.tag_definition_overlay(ui);
        if self.on_sheet() {
            self.viewing.rest();
            self.sheet_frame(ui, viewport, model_blocks || file_owns_input || file_menu_owns_input);
            ui.ctx().options_mut(|o| o.input_options.surrender_focus_on = surrender_focus_on);
            return;
        }
        // Tool panels drawn later in the frame close on Escape; the key is taken here, before
        // any canvas handler reads it (#1116).
        self.tool_escape = self.take_tool_escape(ui.ctx(), model_blocks || file_owns_input || file_menu_owns_input);
        self.take_viewer_keys(ui.ctx(), model_blocks || file_owns_input || file_menu_owns_input);
        let bulk_enabled = !model_blocks
            && !file_owns_input
            && !file_menu_owns_input
            && self.session.file_status().operation.is_none()
            && !self.drop_pointer_owned()
            && self.drag.is_none()
            && self.marquee.is_none()
            && self.wiring.is_none()
            && self.reordering.is_none()
            && self.comments.drag.is_none()
            && !self.comments.gesture_cancelled
            && !self.navigation.pointer_owned
            && self.navigation.drag.is_none()
            && self.palette.is_none()
            && self.turn_into.is_none()
            && !self.keys.open
            && !self.browser_providers.as_ref().is_some_and(|providers| providers.open)
            && (!canvas::text_input_focused(ui.ctx()) || self.bulk.owns_text_focus(ui.ctx()))
            && (!egui::Popup::is_any_open(ui.ctx()) || self.bulk.owns_popup(ui.ctx()))
            && ui.input(|i| i.raw.hovered_files.is_empty() && i.raw.dropped_files.is_empty());
        let (bulk_blocks, bulk_request) = self.bulk.show(ui, &self.session, self.canvas, self.selection.nodes(), bulk_enabled, t);
        if bulk_enabled && let Some(request) = bulk_request {
            let result = match request {
                crate::bulk::Intent::Parameters(params) => self.session.dispatch("node.params_set_bulk", &params).map(|_| ()),
                crate::bulk::Intent::OpenModel { canvas, exact_ids, revision } => {
                    let result = self.open_model_picker(canvas, exact_ids, revision);
                    if result.is_ok() {
                        model_blocks = true;
                    }
                    result
                }
            };
            match result {
                Ok(()) => self.notice = None,
                Err(error) => {
                    self.bulk.failed(error.message.clone());
                    self.notice = self.notices.error(error.message);
                }
            }
        }
        let comments_blocks = if model_blocks { true } else { self.comments_overlay(ui) };
        // A context menu is not permission to commit a dirty editor draft.
        if self.text_focused
            && !egui::Popup::is_any_open(ui.ctx())
            && let Some(owner) = self.last_text_focus
            && ui.ctx().memory(|m| m.focused()).is_none_or(|id| id == owner)
            && ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Secondary) || i.pointer.button_released(egui::PointerButton::Secondary))
            && let Some(pointer) = ui.input(|i| i.pointer.interact_pos())
            && ui.ctx().layer_id_at(pointer) == Some(ui.layer_id())
            && self.painted.values().any(|r| self.view.rect_to_screen(viewport.min, *r).contains(pointer))
        {
            ui.ctx().memory_mut(|m| m.request_focus(owner));
            ui.ctx().options_mut(|o| o.input_options.surrender_focus_on = egui::SurrenderFocusOn::Never);
        }
        let tag_blocks = if model_blocks { true } else { self.tag_overlay(ui) };
        let drop_blocks = self.poll_drop(ui, t);
        self.poll_paste_media(ui.ctx());
        #[cfg(not(target_arch = "wasm32"))]
        self.poll_folder_import(ui.ctx(), t);
        self.poll_split(ui.ctx(), t);
        let search_blocks = if model_blocks { true } else { self.search_overlay(ui) };
        let selected_before = self.selection.clone();
        let mut minimap_press = None;
        // New, save and open (#406) work from a text field too (no field uses them); not while the palette
        // or "Turn into" is open. Without a file yet, saving needs a location: say how to give one.
        if !model_blocks && self.palette.is_none() && self.turn_into.is_none() {
            if let Some(id) = Self::take_file_key(ui) {
                self.notice = self.file_shortcut(ui.ctx(), id);
            }
            // Behind a question or a window over the canvas the settings would open unseen.
            if !file_owns_input {
                self.settings_key(ui);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.files.owns_input() {
            self.clear_file_input(ui.ctx());
        }
        // The keyboard connect flow (#1109) reads a focused port's keys before any other canvas
        // handler, so its Enter, Tab, arrows and Escape act once and reach nothing else.
        let key_wiring_live = !model_blocks
            && !file_owns_input
            && !file_menu_owns_input
            && !recovery_owns_input
            && !bulk_blocks
            && !comments_blocks
            && !search_blocks
            && !tag_blocks
            && !drop_blocks
            && !self.drop_pointer_owned()
            && !canvas::text_input_focused(ui.ctx())
            && !egui::Popup::is_any_open(ui.ctx())
            && self.palette.is_none()
            && self.turn_into.is_none()
            && self.drag.is_none()
            && self.marquee.is_none()
            && !self.keys.open
            && !self.browser_providers.as_ref().is_some_and(|providers| providers.open);
        self.key_wiring_keys(ui.ctx(), key_wiring_live);
        // Canvas keys yield to text fields and to the open palette (whose query may lose focus)
        // or "Turn into" menu (whose letters pick kinds).
        if !model_blocks
            && !file_owns_input
            && !self.drop_pointer_owned()
            && !canvas::text_input_focused(ui.ctx())
            && self.palette.is_none()
            && self.turn_into.is_none()
        {
            // Held minimap input owns mutation keys through release. Fresh presses still
            // use the post-undo/delete admission below, since those edits can change availability.
            let minimap_held = self.navigation.pointer_owned || self.navigation.drag.is_some();
            let command = if minimap_held {
                None
            } else {
                ui.input_mut(|input| {
                    self.session.registry().specs().filter(|spec| matches!(spec.id, "edit.undo" | "edit.redo")).find_map(|spec| {
                        spec.shortcut
                            .into_iter()
                            .chain(spec.alternate_shortcuts.iter().copied())
                            .any(|shortcut| consume_shortcut(input, shortcut))
                            .then_some(spec.id)
                    })
                })
            };
            if let Some(command) = command {
                if let Err(error) = self.step_history(command) {
                    self.notice = self.notices.error(error.message);
                } else {
                    self.notice = None;
                    // Invalid drafts remain view state across unrelated undo/redo.
                }
            }
            // Command+Enter quotes a run of everything that changed or hasn't run (#965), and asks
            // with the price unless the person's settings let a run that small start (#1261). A focused text field keeps its own
            // Command+Enter (a prompt quotes its card, a multiline value commits), and so do a
            // gesture in flight and an open menu or panel. Not while the recovery question is open
            // either: its answer may replace the document the run would be quoted on.
            #[cfg(not(target_arch = "wasm32"))]
            let recovering = recovery_owns_input || self.recovery.is_some();
            #[cfg(target_arch = "wasm32")]
            let recovering = recovery_owns_input || self.web_recovery_owns_input();
            let blocked = self.canvas_letter_keys_blocked(ui, minimap_held, model_blocks, bulk_blocks)
                || recovering
                || self.keys.open
                || self.browser_providers.as_ref().is_some_and(|providers| providers.open);
            if !blocked {
                // Keys are matched whatever else is held, so the one with Shift is asked for first.
                let pressed = [bypass::RUN, bypass::SET, "run.changed", "run.workflow"].into_iter().find(|id| {
                    let spec = self.session.registry().get(id);
                    let mut keys = spec.into_iter().flat_map(|spec| spec.shortcut.into_iter().chain(spec.alternate_shortcuts.iter().copied()));
                    ui.input_mut(|input| keys.any(|shortcut| consume_shortcut(input, shortcut)))
                });
                if let Some(id) = pressed
                    && self.selected_run_command(id).is_none()
                {
                    self.run_whole_command(id);
                }
                self.palette_key(ui);
            }
            // `H` hides prompt overlays on media cards (#321). It is a plan §2.1 canvas letter, so
            // it yields to exactly what the quick-add letters yield to — a focused text field, the
            // palette, the "Turn into" menu, an open popup, a panel that owns canvas input and a
            // gesture in flight — and it is never taken from any of them unconsumed.
            // An egui drag (a slider or DragValue, for example) owns the keyboard too, and the
            // navigation command refuses while one is active, so H must not be consumed into that.
            let overlays_offered = !self.canvas_letter_keys_blocked(ui, minimap_held, model_blocks, bulk_blocks) && ui.ctx().dragged_id().is_none();
            let (select_all, escape, delete, overlays) = ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::A),
                    i.key_pressed(egui::Key::Escape),
                    !minimap_held && (i.consume_key(egui::Modifiers::NONE, egui::Key::Delete) || i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)),
                    overlays_offered && consume_canvas_letter(i, egui::Key::H),
                )
            });
            if overlays && let Err(error) = self.dispatch_navigation(ui.ctx(), "canvas.prompt_overlays_toggle", &json!({})) {
                self.notice = self.notices.error(error.message);
            }
            if delete && let Some(canvas) = self.session.document().canvases().get(&self.canvas) {
                // Drop ids an undo or canvas switch removed, so they don't fail the delete.
                self.selection.retain_existing(canvas);
            }
            if delete && !self.text_focused {
                self.dispatch_delete();
            }
            // Undo/delete above may change pan availability. Freeze admission now:
            // later navigation shortcuts must not acquire a press after clipboard acted.
            // A refused press stays refused if Escape cancels its gesture later this frame;
            // only a fresh press may start minimap input after that cancellation.
            let minimap_owned = self.minimap_input_owned(ui.ctx());
            minimap_press = Some(minimap_owned);
            // Clipboard: the platform turns ⌘C/⌘X/⌘V into events; ⌘D duplicates in place.
            // Not mid-gesture or in a menu: a cut mid-drag would delete the card being dragged.
            // Nor while the API keys panel is open: text pasted for a key before its field has
            // focus must never become a node in the (autosaved) project.
            let busy = self.drag.is_some()
                || self.marquee.is_some()
                || self.wiring.is_some()
                || self.reordering.is_some()
                || minimap_owned
                || bulk_blocks
                || self.comments.drag.is_some()
                || self.comments.gesture_cancelled
                || egui::Popup::is_any_open(ui.ctx())
                || self.keys.open
                || self.browser_providers.as_ref().is_some_and(|providers| providers.open)
                || self.drop_pointer_owned();
            // egui reports no ⌘V press when the clipboard holds no text, only its release (#319).
            self.paste_media_keys(ui, t, !busy);
            let (copy, cut, pasted, duplicate) = ui.input_mut(|input| {
                // Yield before consuming shortcuts or cloning any pasted payload.
                if busy {
                    return (false, false, None, false);
                }
                let duplicate = input.consume_key(egui::Modifiers::COMMAND, egui::Key::D);
                let copy = input.events.iter().any(|e| matches!(e, egui::Event::Copy));
                let cut = input.events.iter().any(|e| matches!(e, egui::Event::Cut));
                let pasted = input.events.iter().rev().find_map(|event| match event {
                    egui::Event::Paste(text) if text.len() > clipboard::MAX_BYTES => Some(Err(())),
                    egui::Event::Paste(text) => {
                        #[cfg(test)]
                        PASTE_CLONES.with(|n| n.set(n.get() + 1));
                        Some(Ok(text.clone()))
                    }
                    _ => None,
                });
                (copy, cut, pasted, duplicate)
            });
            if duplicate {
                self.duplicate_selection(t);
            } else if copy || cut {
                match self.selection_payload() {
                    Err(error) => self.notice = self.notices.error(error.message),
                    Ok(None) => {}
                    Ok(Some(payload)) => {
                        if let Some(text) = clipboard::to_text(&payload) {
                            if cut {
                                self.cut_payload(ui.ctx(), payload, text);
                            } else {
                                ui.ctx().copy_text(text);
                                self.notice = None;
                            }
                        }
                    }
                }
            }
            match pasted {
                Some(Err(())) => self.notice = self.notices.warning("The clipboard holds more than 16 MiB; nothing was pasted."),
                Some(Ok(text)) => match self.paste_target(ui, t) {
                    Some(centre) => match clipboard::parse(&text) {
                        clipboard::Parsed::Nodes(payload) => self.paste(payload, centre),
                        clipboard::Parsed::Unreadable(why) => self.notice = self.notices.error(format!("Can't paste these cards: {why}.")),
                        clipboard::Parsed::Text => self.paste_plain_text(ui, t, text, centre),
                    },
                    None => self.notice = self.notices.warning("There is no unobscured canvas space for this paste."),
                },
                None => {}
            }
            if select_all {
                let membership = self.membership();
                if let Some(canvas) = self.session.document().canvases().get(&self.canvas) {
                    self.selection.replace(canvas.nodes().keys().filter(|id| !membership.hidden.contains(id)).copied().collect());
                }
            }
            // Quick-add moved to the end of the frame (`quick_add` below), after every floating
            // Window has laid out, so the canvas can tell whether it really owns the pointer.
            // Its admission gate keeps this frame's `minimap_owned` freeze; see #267 and #361.
            // Menus and editors own Escape before canvas gestures; comments consume it above.
            if escape && !self.text_focused && !egui::Popup::is_any_open(ui.ctx()) {
                self.cancel_canvas_gesture();
            }
        }
        // Undo/redo, deletion, paste and quick-add above can change this frame's revision.
        // Restamp before either cached placeholder admission or marquee geometry is read.
        if self.marquee_geometry.prepare(&mut self.session, self.canvas, self.theme) {
            self.schemas = SchemaCache::default();
        }
        let popup_owned = egui::Popup::is_any_open(ui.ctx());
        // Taken before navigation too: a fit or pan from the overlay also moves the view.
        let view_before = self.view;
        let layout_blocks = if model_blocks { true } else { self.layout_overlay(ui) };
        #[cfg(not(target_arch = "wasm32"))]
        let file_owns_input = file_owns_input || self.files.owns_input();
        let over_navigation = self.navigation_overlay(ui, minimap_press);
        let panel_blocks = model_blocks
            || bulk_blocks
            || search_blocks
            || layout_blocks
            || comments_blocks
            || tag_blocks
            || file_owns_input
            || file_menu_owns_input
            || drop_blocks;
        let overlay_blocks = over_navigation || panel_blocks;
        // Any popup owns canvas gestures, but its own card controls must still deliver edits.
        let canvas_blocks = overlay_blocks || popup_owned || file_owns_input || file_menu_owns_input || recovery_owns_input;
        let shift = ui.input(|i| i.modifiers.shift);
        let background = ui.interact(viewport, ui.id().with("canvas"), Sense::click_and_drag());
        if !canvas_blocks
            && background.drag_started_by(egui::PointerButton::Primary)
            && shift
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            self.marquee = Some(Marquee { start: self.view.to_world(viewport.min, origin), base: self.selection.clone(), cancelled: false });
        }
        let home = if ui.input(|i| i.modifiers.command && !i.modifiers.alt && i.key_pressed(egui::Key::Num0)) { self.home() } else { Pos2::ZERO };
        // Menus draw later in the frame. Leave their wheel input untouched and keep their world
        // insertion point fixed, including when the pointer is outside or a zoom modifier is held.
        let elsewhere = self.palette.is_some() || self.turn_into.is_some() || self.pointer_over_panel(ui);
        let scroll_navigation = if elsewhere { canvas::ScrollNavigation::Disabled } else { canvas::ScrollNavigation::Enabled };
        if !canvas_blocks {
            canvas::navigate(ui, &background, &mut self.view, home, &self.canvas_prefs, scroll_navigation, self.marquee.is_none());
        }
        // Scroll is chained (#413): what the cards drawn below can use, they take; the canvas pans
        // by the rest once they are drawn. Being over a card is no reason to drop the gesture.
        let scroll_live = !canvas_blocks && scroll_navigation == canvas::ScrollNavigation::Enabled;
        self.scroll_gesture.begin(ui.ctx(), scroll_live);
        // The palette and "Turn into" create at the world point they opened on; once the view
        // moves, close them.
        if self.view != view_before {
            self.palette = None;
            self.turn_into = None;
        }
        let painter = ui.painter_at(viewport);
        painter.rect_filled(viewport, 0.0, t.canvas_bg);
        canvas::paint_grid(&painter, viewport, &self.view, t);
        let mut intents = Vec::new();
        // Fields sit on the canvas layer, under the noodles and the card layers.
        let mut pan = self.fields_show(ui, viewport, canvas_blocks);
        let mut menu_action = None;
        // Element card menus offer saving to, or updating from, the library: know what it holds.
        self.element_library_listed();
        let mut wire_command = None;
        // The owning context menu may invoke layout; unrelated popups have no such route.
        let layout_context_ready = self.layout_base_available(ui.ctx());
        let tidy_ready = self.tidy_available(ui.ctx());
        #[cfg(not(target_arch = "wasm32"))]
        let comfy_choices = comfy_server::ServerChoices::of(&self.provider_settings());
        #[cfg(not(target_arch = "wasm32"))]
        let key_choices = named_key_menu::KeyChoices::of(&self.provider_settings());
        let mut act = None;
        self.refresh_stale_badges();
        self.refresh_mask_badges();
        self.refresh_prices(ui.input(|i| i.time));
        self.refresh_last_runs();
        self.card_states.refresh(self.runs.as_ref(), self.canvas, ui.ctx());
        self.arrivals.refresh(self.runs.as_ref().map(runs::Runs::jobs).unwrap_or_default(), self.canvas, ui.ctx());
        let mut current = current::Current::new(ui.ctx(), self.view.zoom);
        // The cards in sight with a run button, whose price is wanted.
        let mut priced = Vec::new();
        let tag_menu_allowed = !self.text_focused
            && !canvas::text_input_focused(ui.ctx())
            && self.drag.is_none()
            && self.marquee.is_none()
            && self.comments.drag.is_none()
            && !self.comments.gesture_cancelled
            && !self.navigation.pointer_owned
            && self.navigation.drag.is_none()
            && self.palette.is_none()
            && self.turn_into.is_none()
            && self.reordering.is_none()
            && self.wiring.is_none()
            && ui.input(|i| i.raw.hovered_files.is_empty() && i.raw.dropped_files.is_empty());
        // Cards the viewers' capture buttons asked for last frame.
        self.take_mesh_captures();
        // After `fields_show`, which may have collapsed or expanded a field this frame.
        let membership = self.membership();
        self.input_ports.prepare(&mut self.session);
        if let Some(canvas) = self.session.document().canvases().get(&self.canvas) {
            let kinds = self.session.kinds();
            let catalog = self.session.generation_catalog().ok().map(|catalog| catalog.run_catalog());
            let models = catalog.as_ref().map(|catalog| catalog.catalog());
            self.editors.retain(|id, _| canvas.nodes().contains_key(id));
            // The player of the open form belongs to no card.
            let form = self.on_form.open.then_some(app_mode::PLAYER);
            self.videos.retain(|id| canvas.nodes().contains_key(&id) || form == Some(id));
            self.audios.retain(|id| canvas.nodes().contains_key(&id) || form == Some(id));
            self.mesh_views.retain(|id, _| canvas.nodes().contains_key(id));
            self.schemas.retain(|id| canvas.nodes().contains_key(id));
            self.selection.retain_existing(canvas);
            // Selected cards draw last. What lies on top is the order of their layers: see `raised`.
            let selected = self.selection.clone();
            self.raised.retain(|id| selected.contains(*id));
            let painted_before = std::mem::take(&mut self.painted);
            // A card that comes into view for the first time arrives on top of all others.
            let mut arrived = false;
            let prompt_wired: BTreeSet<NodeId> =
                canvas.edges().values().filter(|edge| edge.to.port == nodecraft_nodes::generation::PROMPT).map(|edge| edge.to.node).collect();
            let wires = card::Wires::of(canvas);
            let element_names = elements::names(canvas);
            self.mention_cache.refresh(self.session.revision(), self.canvas, canvas, kinds);
            let mention_cards = &self.mention_cache.cards;
            let mention_blocked = &self.mention_cache.blocked;
            let hidden = &membership.hidden;
            let field_shift = self.field_shift();
            // Folders chosen for Export to folder cards (#746): view state, never document data.
            let mut export_folders: BTreeMap<NodeId, String> = BTreeMap::new();
            let exports = canvas.nodes().values().filter(|node| node.kind == nodecraft_nodes::export::ID);
            export_folders.extend(exports.filter_map(|node| Some((node.id, self.card_export_folder(node.id)?))));
            self.run_pictures.keep(|node| self.runs.as_ref().is_some_and(|runs| runs.picture(self.canvas, node).is_some()));
            for node in
                canvas.nodes().values().filter(|node| !selected.contains(node.id)).chain(canvas.nodes().values().filter(|node| selected.contains(node.id)))
            {
                if hidden.contains(&node.id) {
                    if let Some(editor) = self.editors.get_mut(&node.id) {
                        editor.mark_hidden();
                    }
                    continue;
                }
                let preview = self.drag.as_ref().filter(|drag| drag.id == node.id).map(|drag| drag.pos).or_else(|| Self::field_preview(field_shift, node));
                // Cull conservatively before resolving potentially large instance schemas.
                let bounds = card::place(preview.unwrap_or(node.pos), card::broadphase_size(node, t), t);
                if !self.view.rect_to_screen(viewport.min, bounds).expand(card::cull_margin(t, self.view.zoom)).intersects(viewport) {
                    if let Some(editor) = self.editors.get_mut(&node.id) {
                        editor.mark_hidden();
                    }
                    continue;
                }
                // Only cards on screen ask for their image (#386): all of a gallery at a readable
                // zoom, and below it the one small thumbnail the overview shows.
                let overview = self.view.zoom < card::BODY_MIN_ZOOM;
                let images = {
                    // A slider dragging shows its preview's images, from the preview's own store (#88).
                    let preview = self.live.preview(&self.session, self.canvas, node.id);
                    let (rows, count) = match (node.params.get("asset"), preview) {
                        (_, Some((result, _))) => nodecraft_engine::split::result_rows(result),
                        // A PDF source shows its first page (#113).
                        (Some(nodecraft_types::Value::Media(pdf)), None) if node.kind == nodecraft_nodes::document::SOURCE => (vec![vec![pdf]], 1),
                        _ => nodecraft_engine::split::image_rows(node),
                    };
                    // A tile's edge: the card's width shared by the widest row (#519).
                    let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1) as f32;
                    let mut rows = rows;
                    if overview {
                        rows.truncate(1);
                        if let Some(row) = rows.first_mut() {
                            row.truncate(1);
                        }
                    }
                    let columns = if overview { 1.0 } else { columns };
                    let edge = t.card_width / columns * self.view.zoom * ui.ctx().pixels_per_point();
                    let assets = preview.map_or(self.session.assets(), |(_, staged)| staged);
                    let previews = &mut self.previews;
                    let mut request = |asset: &&nodecraft_types::AssetRef| {
                        let picture = previews.request_asset(ui.ctx(), *asset, edge, || assets.preview_read(asset));
                        if preview.is_some() { picture } else { self.arrivals.picture(ui.ctx(), node.id, asset.hash, picture) }
                    };
                    let rows = rows.iter().map(|row| row.iter().map(&mut request).collect()).collect();
                    // Each step of a drag makes new images: the last ones stay until these decode.
                    let rows = if preview.is_some() { self.live.steady(node.id, rows) } else { rows };
                    (rows, count)
                };
                // Videos at a readable zoom only; the player is view state, kept per card (#105).
                let video =
                    (self.view.zoom >= card::BODY_MIN_ZOOM).then(|| crate::video::video_of(node)).flatten().filter(|_| images.0.is_empty()).map(|asset| {
                        let edge = t.card_width * self.view.zoom * ui.ctx().pixels_per_point();
                        let assets = self.session.assets();
                        let view = self.videos.view(ui.ctx(), node.id, asset, edge, || assets.preview_read(asset));
                        // Its sound track plays with the picture (#1065): only while it plays, so an
                        // idle canvas reads and plays nothing.
                        let (playing, at) = match &view {
                            crate::video::VideoView::Frame { playing, position_us, .. } => (*playing, *position_us),
                            _ => (false, 0),
                        };
                        self.audios.follow(ui.ctx(), node.id, asset, playing, at, || assets.preview_read(asset));
                        self.arrivals.clip(ui.ctx(), node.id, asset.hash, view)
                    });
                // And sounds; which card plays, and where, is view state too (#106). A sound
                // still arriving plays from its job's latest preview, then its result (#875).
                let shows_audio = self.view.zoom >= card::BODY_MIN_ZOOM && images.0.is_empty() && video.is_none();
                // A preview whose job ended, or tried again, is let go when the card has no sound
                // of its own to show instead; one it has replaces it.
                let sound_so_far = self.runs.as_ref().and_then(|runs| runs.audio_preview(self.canvas, node.id));
                let result = crate::audio::audio_of(node);
                let finished = result.and_then(|asset| self.runs.as_ref()?.finished_take(self.canvas, node.id, asset.hash));
                // A video card's sound is its video's, followed above.
                if video.is_none() && sound_so_far.is_none() && (result.is_none() || (!shows_audio && finished.is_none())) {
                    self.audios.let_go(node.id);
                }
                let audio = match (sound_so_far, result) {
                    (Some(so_far), _) if shows_audio => Some(self.audios.view_preview(ui.ctx(), node.id, so_far)),
                    (None, Some(asset)) if shows_audio => {
                        let assets = self.session.assets();
                        Some(self.audios.view_result(ui.ctx(), node.id, asset, finished, || assets.preview_read(asset)))
                    }
                    _ => None,
                };
                let mesh = match crate::mesh_view::mesh_of(node) {
                    Some(asset) if self.view.zoom >= card::BODY_MIN_ZOOM => {
                        let assets = self.session.assets();
                        let preview = self.meshes.request(ui.ctx(), asset, || assets.preview_read(asset));
                        let view = self.mesh_views.entry(node.id).or_default();
                        view.bind(self.session.document().id(), self.canvas, node);
                        Some(crate::mesh_view::CardMesh { preview, view, gpu: self.mesh_gpu, captures: true })
                    }
                    _ => None,
                };
                // The media wired into a text card, as thumbnails above its answer (#84). Only the
                // squares the row draws ask for a preview.
                let reads = node.kind == nodecraft_nodes::generation::TEXT_KIND;
                let connected = match overview {
                    false if reads => {
                        let wired = card::connected::assets(canvas, kinds, node, &wires);
                        let shown = card::connected::shown(card::connected::row_width(t), wired.len(), t);
                        let side = t.connected_thumb * self.view.zoom * ui.ctx().pixels_per_point();
                        let assets = self.session.assets();
                        let previews = &mut self.previews;
                        let thumbs = wired
                            .iter()
                            .take(shown)
                            .map(|asset| {
                                let kind = card::connected::MediaKind::of(asset);
                                let edge = card::connected::request_edge(asset, side);
                                let preview = kind.previews().then(|| previews.request_asset(ui.ctx(), asset, edge, || assets.preview_read(asset)));
                                card::connected::Thumb { kind, preview }
                            })
                            .collect();
                        (thumbs, wired.len())
                    }
                    _ => (Vec::new(), 0),
                };
                // The pictures wired into the other cards, on the rows of their ports.
                let mut wired = Vec::new();
                for port in node.inputs.iter().filter(|port| !overview && !reads && port.port_type.modality == Modality::Image) {
                    let assets = card::connected::port_assets(canvas, kinds, node.id, &port.name, &wires);
                    if assets.is_empty() {
                        continue;
                    }
                    let side = card::PICTURE * self.view.zoom * ui.ctx().pixels_per_point();
                    let (store, previews) = (self.session.assets(), &mut self.previews);
                    let shown = assets.iter().take(card::PICTURES).map(|asset| {
                        let edge = card::connected::request_edge(asset, side);
                        let preview = previews.request_asset(ui.ctx(), asset, edge, || store.preview_read(asset));
                        card::connected::Thumb { kind: card::connected::MediaKind::of(asset), preview: Some(preview) }
                    });
                    wired.push(card::Wired { port: port.name.clone(), pictures: shown.collect(), count: assets.len() });
                }
                let rejected = self.marquee.is_some() && self.marquee_geometry.placeholder(node.id);
                let schema = if rejected { None } else { cached_schema(&mut self.schemas, &self.session, node, self.cache_clock) };
                let descriptor = schema.map(|cached| cached.descriptor.as_ref());
                let outdated = plugin_cards::outdated(&self.session, node);
                let inputs = self.input_ports.resolve(node, kinds);
                let editor = self.editors.entry(node.id).or_default();
                editor.choosing = self.chosen.shown();
                // Cards use their parent's max_rect origin as the canvas origin. A layout
                // scope would advance that origin between cards; an independent disabled
                // child keeps the original viewport and leaves ordinary rendering untouched.
                // It isn't faded: a menu or a question over the canvas says enough by being there.
                let mut disabled_ui = (file_owns_input || file_menu_owns_input).then(|| {
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
                    crate::stock::inert(&mut child);
                    child
                });
                let card_ui = match &mut disabled_ui {
                    Some(child) => child,
                    None => &mut *ui,
                };
                let facts = card_states::Facts {
                    runs: self.runs.as_ref(),
                    states: &self.card_states,
                    stale: self.stale_badges.as_ref(),
                    masks: self.mask_badges.as_ref(),
                    session: &self.session,
                    live: &self.live,
                    videos: &self.videos,
                };
                let status = facts.of(self.canvas, node.id, t);
                let mut sketch = self.runs.as_ref().and_then(|runs| runs.picture(self.canvas, node.id)).map(|picture| {
                    let (tiles, previews, zoom) = (&mut self.run_pictures, &mut self.previews, self.view.zoom);
                    move |ui: &egui::Ui, area: Rect| card_states::sketch(ui, tiles, previews, node.id, picture, area, zoom, t)
                });
                let bypassed = nodecraft_nodes::bypass::is_on(canvas, kinds, node);
                let unpriced = self.prices.unknown(node, models);
                let result = card::show(
                    card_ui,
                    &self.view,
                    node,
                    card::CardView {
                        descriptor,
                        inputs,
                        visible: schema.map(|cached| &cached.visible),
                        enabled: schema.and_then(|cached| cached.enabled.as_ref()),
                        preview_pos: preview,
                        images,
                        grid: self.split_shown.filter(|(id, ..)| *id == node.id).map(|(_, rows, columns)| {
                            let full = nodecraft_engine::split::image_of(node).and_then(|asset| Some([asset.meta.width?, asset.meta.height?]));
                            (rows, columns, full)
                        }),
                        roles: schema.map(|cached| &cached.roles),
                        listed: schema.map(|cached| &cached.listed),
                        lists: self.session.option_lists(),
                        prompt_wired: prompt_wired.contains(&node.id).then(|| self.text_previews.wired(node.id)),
                        prompt_overlay: self.prompt_overlays,
                        elements: &element_names,
                        mentions: mention_cards,
                        mention_blocked: mention_blocked.get(&node.id).map(String::as_str),
                        partial: self.runs.as_ref().and_then(|runs| runs.partial(self.canvas, node.id)),
                        connected,
                        local_text: self.text_previews.rows(node.id),
                        video,
                        audio,
                        mesh,
                        outdated,
                        bypassed,
                        export_folder: export_folders.get(&node.id).cloned(),
                        include_recipe: self.recipes.include,
                        links: Some(card::PortLinks { canvas, kinds, wires: &wires }),
                        wired: &wired,
                        model: models.and_then(|models| match node.params.get(nodecraft_nodes::generation::MODEL)? {
                            nodecraft_types::Value::Text(id) => models.get(id).map(|model| model.label.as_str()),
                            _ => None,
                        }),
                        price: self.prices.shown(node.id),
                        listed_price: if unpriced { nodecraft_engine::model_catalogs::list_price(&self.session, node) } else { None },
                        last_cost: self.prices.last(node.id).filter(|_| unpriced),
                        status: &status,
                        sketch: sketch.as_mut().map(|sketch| sketch as card::Sketch<'_>),
                        mode: schema.and_then(|cached| cached.mode.as_ref()),
                        variations: card::generate::Variations {
                            cards: canvas.variation_cards(),
                            alike: nodecraft_exec::variations::requested(node) > 1
                                && self
                                    .session
                                    .generation_catalog()
                                    .is_ok_and(|catalog| !nodecraft_engine::variation_cmds::pinned_seeds(catalog, node).is_empty()),
                            cache: nodecraft_engine::cache::enabled(node, self.session.kinds()),
                        },
                    },
                    editor,
                    self.selection.contains(node.id),
                    t,
                );
                if let Some(result) = result {
                    let r = result.response;
                    let context = result.context;
                    self.painted.insert(node.id, r.rect);
                    current.note(node.id, &status);
                    if !selected.contains(node.id) {
                        arrived |= !painted_before.contains_key(&node.id);
                    } else if self.raised.insert(node.id) || arrived {
                        ui.ctx().move_to_top(r.layer_id);
                    }
                    let tag_painter = egui::Painter::new(ui.ctx().clone(), r.layer_id, tag_world_clip(&self.view, viewport, ui.clip_rect()));
                    if result.runs && !bypassed && self.view.rect_to_screen(viewport.min, r.rect).intersects(viewport) {
                        priced.push(node.id);
                    }
                    if node.kind == nodecraft_nodes::deck::ID
                        && let Some(area) = result.slot
                    {
                        self.deck_thumbnails.paint(
                            ui,
                            &tag_painter,
                            area,
                            t,
                            deck_thumbnails::Inputs {
                                session: &self.session,
                                canvas,
                                node,
                                live: &self.live,
                                previews: &mut self.previews,
                                clock: self.cache_clock,
                                view: &self.view,
                                origin: viewport.min,
                            },
                        );
                    }
                    if let Some(tag) = node.tag.and_then(|id| canvas.tags().get(&id)) {
                        let marker = card::tag_marker(r.rect, self.view.zoom, t);
                        tag_painter.rect_filled(marker, t.tag_marker_width, t.tag_color(tag.color.as_deref()));
                        let name = format!("Tag: {}", crate::tags::label(&tag.title));
                        let response = ui.interact(self.view.rect_to_screen(viewport.min, marker), ui.id().with(("tag_marker", node.id)), Sense::hover());
                        // Colour alone doesn't say which tag it is (#1118): name it for screen readers.
                        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &name));
                        response.on_hover_text(name);
                    }
                    if self.tag_filter.active() {
                        let matches = self.tag_filter.matches(node.id);
                        if matches {
                            tag_definitions::match_cue(ui, &tag_painter, &self.view, viewport, card::under_head(r.rect, self.view.zoom, t), node.id, t);
                        }
                        tag_painter.rect_stroke(
                            r.rect.expand(t.tag_marker_width),
                            t.card_radius,
                            egui::Stroke::new(if matches { t.handle_stroke * 2.0 } else { t.handle_stroke }, if matches { t.accent } else { t.panel_stroke }),
                            egui::StrokeKind::Outside,
                        );
                    }
                    if !canvas_blocks && r.clicked() {
                        if shift {
                            self.selection.toggle(node.id);
                        } else {
                            self.selection.only(node.id);
                        }
                    } else if !canvas_blocks
                        && (r.drag_started_by(egui::PointerButton::Primary) || context.secondary_clicked() || context.long_touched())
                        && !self.selection.contains(node.id)
                    {
                        // Grabbing or right-clicking a selected card keeps the rest of the selection.
                        if shift {
                            self.selection.add(node.id);
                        } else {
                            self.selection.only(node.id);
                        }
                    }
                    if !model_blocks
                        && (!overlay_blocks || egui::Popup::is_any_open(ui.ctx()))
                        && (!self.text_focused && !canvas::text_input_focused(ui.ctx()) || egui::Popup::is_any_open(ui.ctx()))
                    {
                        if let Some(at) = result.menu.filter(|_| !canvas_blocks) {
                            if !self.selection.contains(node.id) {
                                self.selection.only(node.id);
                            }
                            self.menu_at = Some(card_toolbar::MenuAt { node: node.id, at: self.view.to_screen(viewport.min, at), asked: true });
                        }
                        // A secondary click opens it where the pointer is.
                        if context.secondary_clicked() || context.long_touched() {
                            self.menu_at = None;
                        }
                        let from = self.menu_at.filter(|from| from.node == node.id);
                        let shown = crate::stock::context_menu(&context, from.map(|from| (from.at, from.asked)), |ui| {
                            let owner = egui::Popup::context_menu(&context).get_id();
                            let owned = egui::Popup::is_id_open(ui.ctx(), owner);
                            let targets = crate::result_save::pinned(
                                ui.ctx(),
                                &context,
                                node,
                                from.is_some_and(|from| from.asked),
                                result.save_hit,
                                self.live.preview(&self.session, self.canvas, node.id).is_some()
                                    || (matches!(result.save_hit, Some(crate::result_save::Hit::Audio)) && sound_so_far.is_some()),
                                &self.session.view_identity(),
                            );
                            let menu = card_menu::CardMenu {
                                session: &self.session,
                                canvas,
                                node,
                                label: descriptor.map_or(node.kind.as_str(), |d| d.label.as_str()),
                                selection: &self.selection,
                                targets: &targets,
                                include_recipe: self.recipes.include,
                                tags: &self.tag_filter.presentation,
                                library: &self.element_library,
                                #[cfg(not(target_arch = "wasm32"))]
                                servers: &comfy_choices,
                                #[cfg(not(target_arch = "wasm32"))]
                                keys: &key_choices,
                                split: card_menu::Split { size: &mut self.split_size, seen: &mut self.split_seen, shown: self.split_shown },
                                owner,
                                allowed: card_menu::Allowed {
                                    save: owned && !file_owns_input && !file_menu_owns_input,
                                    layout: layout_context_ready && owned,
                                    tidy: tidy_ready && owned,
                                    comment: owned && !self.text_focused && !canvas::text_input_focused(ui.ctx()),
                                    tag: tag_menu_allowed,
                                },
                            };
                            match menu.show(ui, t) {
                                Some(card_menu::Action::Save(id, intent)) => intents.push((id, Intent::History(intent))),
                                Some(action) => menu_action = Some(action),
                                None => {}
                            }
                        });
                        if let (Some(from), Some(menu)) = (from, &mut self.menu_at) {
                            // It has no place of its own once it is closed.
                            if shown.is_some() {
                                menu.asked = false
                            } else if !from.asked {
                                self.menu_at = None
                            }
                        }
                    }
                    if !canvas_blocks && r.drag_started_by(egui::PointerButton::Primary) {
                        if let Some(serial) = self.next_gesture.checked_add(1) {
                            self.next_gesture = serial;
                            self.drag = Some(Drag { id: node.id, gesture: format!("canvas-drag-{serial}"), pos: node.pos });
                        } else {
                            self.notice = self.notices.warning("Too many drag gestures; reopen the project to continue.");
                            self.drag = None;
                        }
                    }
                    if !canvas_blocks && (r.dragged_by(egui::PointerButton::Middle) || r.dragged_by(egui::PointerButton::Secondary)) {
                        pan += r.drag_delta() * self.view.zoom;
                    }
                    for (side, port, r) in &result.ports {
                        self.port_widgets.push(r.id, *side, Endpoint { node: node.id, port: port.clone() });
                        if overlay_blocks {
                            continue;
                        }
                        if r.dragged_by(egui::PointerButton::Middle) || r.dragged_by(egui::PointerButton::Secondary) {
                            pan += r.drag_delta() * self.view.zoom;
                        }
                        if !r.drag_started_by(egui::PointerButton::Primary) {
                            continue;
                        }
                        match wire_rules::begin(canvas, self.session.kinds(), &self.input_ports, node, *side, port) {
                            Ok(proposed) => self.wiring = proposed,
                            Err(message) => {
                                self.notice = self.notices.error(message);
                                self.wiring = None;
                            }
                        }
                    }
                    if !canvas_blocks {
                        act = act.or(result.intents.iter().find_map(|intent| match intent {
                            Intent::State(act) => Some((node.id, *act)),
                            _ => None,
                        }));
                    }
                    // A Choice popup can close while producing its parameter intent over the
                    // overlay. Preserve its ownership from frame start, without admitting moves.
                    intents.extend(
                        result
                            .intents
                            .into_iter()
                            .filter(|intent| {
                                !model_blocks
                                    && !file_owns_input
                                    && !file_menu_owns_input
                                    && (!overlay_blocks
                                        || self.text_focused
                                        || (popup_owned && matches!(intent, Intent::Parameter { .. }))
                                        // What a card opens can lie over the zoom bar, which isn't what was clicked then.
                                        || (!panel_blocks && intent.is_from_popup()))
                                    && (!canvas_blocks || !matches!(intent, Intent::Move(_)))
                            })
                            .map(|intent| (node.id, intent)),
                    );
                }
            }
            // Noodles follow this frame's painted cards (drag previews, resolved heights). They are
            // painted on the canvas layer, which stays under the card layers.
            let curves = if hidden.is_empty() {
                curves(canvas, &self.painted, &BTreeMap::new(), t, &self.input_ports)
            } else {
                let folded = fields::stand_ins(canvas, hidden, t, self.view.zoom, field_shift).collect();
                let mut curves = curves(canvas, &self.painted, &folded, t, &self.input_ports);
                curves.retain(|(id, _, _)| canvas.edges().get(id).is_none_or(|edge| !fields::inside_collapsed(canvas, hidden, edge.from.node, edge.to.node)));
                curves
            };
            if !overlay_blocks && !file_owns_input && !file_menu_owns_input && background.clicked() {
                let hit = ui.input(|i| i.pointer.interact_pos()).and_then(|p| {
                    let world = self.view.to_world(viewport.min, p);
                    let reach = t.noodle_hit / self.view.zoom;
                    curves.iter().map(|(id, curve, _)| (*id, noodle::distance(curve, world))).filter(|(_, d)| *d <= reach).min_by(|a, b| a.1.total_cmp(&b.1))
                });
                match (hit, shift) {
                    (Some((id, _)), true) => self.selection.toggle_edge(id),
                    (Some((id, _)), false) => self.selection.only_edge(id),
                    (None, false) => {
                        self.selection.clear();
                        self.fields.selected = None;
                    }
                    (None, true) => {}
                }
            }
            // Double-click empty canvas (not a noodle) for the quick-add palette.
            if !canvas_blocks
                && background.double_clicked()
                && let Some(p) = ui.input(|i| i.pointer.interact_pos())
            {
                let world = self.view.to_world(viewport.min, p);
                let reach = t.noodle_hit / self.view.zoom;
                if !curves.iter().any(|(_, curve, _)| noodle::distance(curve, world) <= reach) {
                    self.palette = Some(Palette::new(world, p));
                    self.turn_into = None;
                }
            }
            // A noodle whose source node or picked-up edge vanished mid-drag (Delete, undo) is dropped.
            if self
                .wiring
                .as_ref()
                .is_some_and(|w| !canvas.nodes().contains_key(&w.anchor.node) || w.moving.is_some_and(|id| !canvas.edges().contains_key(&id)))
            {
                self.wiring = None;
            }
            let moving = self.wiring.as_ref().and_then(|w| w.moving).or_else(|| self.key_wiring_moving());
            self.edge_accessibility(ui.ctx(), canvas, &curves, viewport.min);
            // Widened by the halo so noodles just outside the edge still paint their stroke.
            let visible = self.view.visible_world(viewport).expand((t.wire_width_selected + t.wire_halo) / self.view.zoom);
            // Diagnostic-only: do not read options or flatten again while capture is off.
            let visibility = self.session.perf().enabled().then(|| {
                // Context accessors must not be nested inside its options read lock.
                let pixels_per_point = ui.ctx().pixels_per_point();
                let clip = painter.clip_rect();
                ui.ctx().tessellation_options(|options| metrics::visibility::Visibility::new(clip, pixels_per_point, options))
            });
            let mut visible_edges = if matches!(visibility, Some(None)) { None } else { Some(0usize) };
            // The noodle under the pointer, within its hit band, is drawn wider and brighter with
            // a pointing cursor (#1112), so it reads as something to click.
            let hovered_edge = (!overlay_blocks
                && !file_owns_input
                && !file_menu_owns_input
                && background.hovered()
                && !background.dragged()
                && self.wiring.is_none())
            .then(|| ui.input(|i| i.pointer.hover_pos()))
            .flatten()
            .and_then(|p| {
                let world = self.view.to_world(viewport.min, p);
                let reach = t.noodle_hit / self.view.zoom;
                curves.iter().map(|(id, curve, _)| (*id, noodle::distance(curve, world))).filter(|(_, d)| *d <= reach).min_by(|a, b| a.1.total_cmp(&b.1))
            })
            .map(|(id, _)| id);
            if hovered_edge.is_some() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            for (id, curve, modality) in &curves {
                // The curve lies inside its control points' hull; skip ones entirely off screen.
                if Some(*id) == moving || !Rect::from_points(curve).intersects(visible) {
                    continue;
                }
                let points = curve.map(|p| self.view.to_screen(viewport.min, p));
                if let Some(Some(visibility)) = &visibility {
                    let widest = if self.selection.contains_edge(*id) { t.wire_width_selected + t.wire_halo } else { t.wire_width };
                    visible_edges = visible_edges.and_then(|count| visibility.intersects(points, widest).map(|hit| count.saturating_add(usize::from(hit))));
                }
                if self.selection.contains_edge(*id) {
                    painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                        points,
                        false,
                        egui::Color32::TRANSPARENT,
                        egui::Stroke::new(t.wire_width_selected + t.wire_halo, t.card_stroke_selected),
                    ));
                }
                let hovered = hovered_edge == Some(*id);
                let fed = current.feeds(canvas.edges().get(id));
                // Where no light moves along it, the wire says by itself that its card runs.
                let bright = fed && !current.moves();
                let width = if self.selection.contains_edge(*id) {
                    t.wire_width_selected
                } else if hovered || bright {
                    t.wire_width_hover
                } else {
                    t.wire_width
                };
                let color = t.wire(*modality);
                // Beside a selection the wires it has nothing to do with stand back.
                let touched = bright
                    || self.selection.is_empty()
                    || self.selection.contains_edge(*id)
                    || canvas.edges().get(id).is_some_and(|edge| [&edge.from, &edge.to].iter().any(|end| self.selection.contains(end.node)));
                let color = match (hovered, touched) {
                    (true, _) => theme::State::Hovered.tint(color, t.card_stroke_selected),
                    (false, true) => color,
                    (false, false) => t.canvas_bg.lerp_to_gamma(color, t.wire_rest),
                };
                painter.add(egui::epaint::CubicBezierShape::from_points_stroke(points, false, egui::Color32::TRANSPARENT, egui::Stroke::new(width, color)));
                if fed {
                    current.paint(&painter, &points, viewport, t);
                }
            }
            current.go_on(ui.ctx());
            if visibility.is_some() {
                self.frame_workload = Some(nodecraft_engine::perf::Workload {
                    visible_nodes: self.painted.len(),
                    total_nodes: canvas.nodes().len(),
                    visible_edges,
                    total_edges: canvas.edges().len(),
                    visibility_unavailable: visible_edges.is_none().then_some("invalid_curve_geometry_or_options"),
                });
            }
            // Badges show where their numbers can be read; dragging one reorders the input.
            if !overlay_blocks && self.view.zoom >= card::BODY_MIN_ZOOM {
                let badges = order::Badges { canvas_id: self.canvas, view: &self.view, reordering: &mut self.reordering };
                let (command, badge_pan) = badges.show(ui, canvas, kinds, &curves, viewport, t);
                wire_command = command;
                pan += badge_pan;
            } else {
                self.reordering = None;
            }
            self.key_wiring_paint(ui, canvas, t);
            if let Some(wiring) = &self.wiring
                && let Some(pointer) = ui.input(|i| i.pointer.interact_pos())
            {
                let (command, notice, turn_into) = self.wire(ui, canvas, wiring, pointer, t);
                wire_command = command;
                if turn_into.is_some() {
                    self.palette = None;
                    self.turn_into = turn_into;
                }
                if let Some(notice) = notice {
                    // A dropped wire the rules refused: the person can choose another port.
                    self.notice = self.notices.warning(notice);
                }
            }
            if let Some(marquee) = &mut self.marquee
                && !marquee.cancelled
                && let Some(pointer) = ui.input(|i| i.pointer.interact_pos())
            {
                // Ids removed mid-drag (e.g. by undo) must not come back from the base.
                marquee.base.retain_existing(canvas);
                let world = Rect::from_two_pos(marquee.start, self.view.to_world(viewport.min, pointer));
                self.selection = marquee.base.clone();
                self.selection.extend(
                    selection::in_box(canvas, world, |node| box_geometry(&self.painted, &self.session, &mut self.marquee_geometry, node, world, t)),
                    curves.iter().filter(|(_, curve, _)| noodle::touches(curve, world)).map(|(id, _, _)| *id),
                );
                self.selection.remove_nodes(hidden);
                // Above the card layers, which are drawn over the background painter.
                ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, ui.id().with("marquee"))).with_clip_rect(viewport).rect(
                    self.view.rect_to_screen(viewport.min, world),
                    0.0,
                    t.marquee_fill,
                    t.marquee_stroke(),
                    egui::StrokeKind::Inside,
                );
            }
            self.draw_people(ui, viewport, t);
        } else {
            self.selection.clear();
        }
        // Applied after the cards, like their own drag pan below; `view_before` closes the
        // palette for it there.
        let scroll = self.scroll_gesture.finish(ui.ctx());
        canvas::scroll(ui, viewport, &mut self.view, &self.canvas_prefs, scroll);
        // Drawn while a popup is open too, so its own aspect menu stays alive; it acts only
        // when nothing else owns the frame.
        let toolbar_live = !overlay_blocks && !file_owns_input && !file_menu_owns_input && !recovery_owns_input;
        intents.extend(self.card_toolbar(ui, viewport, toolbar_live));
        if !self.over_form(app_mode::Over::Viewer) {
            self.image_viewer(ui.ctx());
        }
        if !self.over_form(app_mode::Over::Reader) {
            self.pdf_reader(ui.ctx());
        }
        if let Some(action) = menu_action {
            self.card_menu_action(ui.ctx(), action);
        }
        // Cards were painted before this frame's selection changes; show them without waiting for input.
        if self.selection != selected_before {
            ui.ctx().request_repaint();
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.wiring = None;
        }
        if let Some((command, params)) = wire_command {
            match self.session.dispatch(command, &params) {
                Ok(_) => self.notice = None,
                Err(error) => self.notice = self.notices.error(error.message),
            }
        }
        if let Some(id) = intents.iter().find_map(|(id, intent)| matches!(intent, Intent::Model).then_some(*id))
            && let Err(error) = self.open_model_picker(self.canvas, vec![id], self.session.revision())
        {
            self.notice = self.notices.error(error.message);
        }
        if let Some((id, model)) = intents.iter().find_map(|(id, intent)| match intent {
            Intent::ReplaceModel(model) => Some((*id, model.clone())),
            _ => None,
        }) && let Err(error) = self.review_model(id, &model)
        {
            self.notice = self.notices.error(error.message);
        }
        for (id, intent) in intents {
            // A model-opening click can make a text draft lose focus in this same pass.
            // Preserve its draft; never auto-commit it before constructing the preview.
            if self.model_frame_owned {
                continue;
            }
            let (command, params, editing) = match intent {
                Intent::Move(pos) => {
                    if let Some(drag) = &mut self.drag
                        && drag.id == id
                    {
                        drag.pos = pos;
                    }
                    continue;
                }
                Intent::Title(title) => ("node.title", json!({"canvas":self.canvas,"id":id,"title":title}), Some(EditTarget::Title)),
                Intent::InspectLocalText(row) => {
                    self.text_previews.open(&self.session, id, row);
                    continue;
                }
                Intent::Parameter { name, value } => {
                    ("node.param_set", json!({"canvas":self.canvas,"id":id,"name":name,"value":value}), Some(EditTarget::Parameter(name)))
                }
                Intent::History(intent) => match self.history_command(id, intent, t) {
                    Some((command, params)) => (command, params, None),
                    None => continue,
                },
                Intent::Variations(count) => ("node.variations_set", json!({"canvas":self.canvas,"id":id,"count":count}), None),
                Intent::VariationCards(cards) => ("canvas.set_variation_cards", json!({"canvas":self.canvas,"cards":cards}), None),
                Intent::Cache(enabled) => ("node.cache_set", json!({"canvas":self.canvas,"id":id,"enabled":enabled}), None),
                Intent::Model | Intent::ReplaceModel(_) => continue,
                Intent::Migrate => {
                    self.migrate_card(id);
                    continue;
                }
                Intent::ImportFolder => {
                    #[cfg(not(target_arch = "wasm32"))]
                    self.pick_folder(folder_import::Target::Existing(id));
                    #[cfg(target_arch = "wasm32")]
                    {
                        self.notice = Some("Importing a folder needs the desktop app for now.".into());
                    }
                    continue;
                }
                Intent::ChooseExportFolder => {
                    self.choose_card_folder(id);
                    continue;
                }
                Intent::Export => {
                    self.export_card(id);
                    continue;
                }
                Intent::ExportZip => {
                    self.export_card_zip(id, ui.ctx());
                    continue;
                }
                Intent::IncludeRecipe(include) => {
                    self.set_include_recipe(include);
                    continue;
                }
                Intent::PreviewRecipe => {
                    self.preview_card_recipes(id);
                    continue;
                }
                Intent::Video(intent) => {
                    self.videos.act(ui.ctx(), id, intent);
                    continue;
                }
                Intent::Audio(intent) => {
                    self.audios.act(ui.ctx(), id, intent);
                    continue;
                }
                // Taken up in the card loop.
                Intent::State(_) => continue,
                Intent::KeepPartial | Intent::DiscardPartial => {
                    self.partial_intent(id, matches!(intent, Intent::KeepPartial));
                    continue;
                }
                Intent::FromHere => {
                    if let Err(error) = self.request_run(id, generate::RunKind::FromHere) {
                        self.notice = self.notices.error(error.message);
                    }
                    continue;
                }
                // After this pass's edits above it, so a prompt submitted with Cmd+Enter is quoted.
                Intent::Generate => {
                    if let Err(error) = self.request_generate(id) {
                        self.notice = self.notices.error(error.message);
                    }
                    continue;
                }
            };
            match self.session.dispatch(command, &params) {
                Ok(_) => {
                    self.notice = None;
                    if let Some(target) = editing
                        && let Some(editor) = self.editors.get_mut(&id)
                    {
                        editor.accepted(&target);
                    }
                }
                Err(error) => {
                    self.notice = self.notices.error(error.message.clone());
                    if let Some(target) = editing
                        && let Some(editor) = self.editors.get_mut(&id)
                    {
                        editor.failed(target, error.message);
                    }
                }
            }
        }
        // After this pass's edits, like Generate, so the quote sees them.
        if let Some((id, act)) = act {
            self.act_on_state(ui.ctx(), id, act);
        }
        if !ui.input(|i| i.pointer.primary_down())
            && let Some(drag) = self.drag.take()
            && let Err(error) = self.session.dispatch("node.move", &json!({"canvas":self.canvas,"id":drag.id,"pos":drag.pos,"gesture":drag.gesture}))
        {
            self.notice = self.notices.error(error.message);
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.marquee = None;
            self.marquee_geometry.clear();
        }
        self.view.pan_by(pan);
        // All canvas gestures (including late card/port pan) have now been admitted.
        // Close before the palette can consume the first Escape meant for that gesture.
        // The `self.view != view_before` arm is not covered by the earlier close: cards and order
        // badges only collect their pan, which `view.pan_by` applies just above, after that check
        // ran. A reorder drag holds neither `drag` nor `marquee` nor `wiring`, so it needs its own
        // arm too (#267).
        if self.drag.is_some() || self.marquee.is_some() || self.wiring.is_some() || self.reordering.is_some() || self.view != view_before {
            self.palette = None;
        }
        self.quote_one(ui.ctx(), &priced);
        // First-run guidance on an empty canvas or beside a lone Text card (#1119).
        self.empty_canvas(ui, viewport, canvas_blocks, t);
        if !self.model_frame_owned {
            self.drop_files(ui, viewport, t);
        }
        if let Some(mut open) = self.palette.take() {
            let entries = self.live_palette_entries(ui.ctx());
            match open.show(ui.ctx(), &entries, t) {
                palette::Outcome::Open => self.palette = Some(open),
                palette::Outcome::Closed => {}
                // Recent remembers a choice only once it has run (#1121).
                palette::Outcome::Chosen(palette::Target::Kind(kind)) => {
                    let revision = self.session.revision();
                    self.create_node(&kind, open.world, open.anywhere);
                    if self.session.revision() != revision {
                        palette::remember(ui.ctx(), &palette::Target::Kind(kind));
                    }
                }
                palette::Outcome::Chosen(palette::Target::Command("perf.report")) => match self.session.dispatch("perf.report", &json!({})) {
                    // The report is for reading elsewhere: put it on the clipboard.
                    Ok(report) => {
                        ui.ctx().copy_text(serde_json::to_string_pretty(&report).unwrap_or_default());
                        self.notify(notices::NoticeKind::Success, "Performance report copied to the clipboard.");
                        palette::remember(ui.ctx(), &palette::Target::Command("perf.report"));
                    }
                    Err(error) => self.notice = self.notices.error(error.message),
                },
                // A panel shows the numbers; the command itself is for other callers.
                palette::Outcome::Chosen(palette::Target::Command("project.storage")) => {
                    self.project_storage.open();
                    palette::remember(ui.ctx(), &palette::Target::Command("project.storage"));
                }
                palette::Outcome::Chosen(palette::Target::Command("recovery.list")) => {
                    #[cfg(not(target_arch = "wasm32"))]
                    self.open_recovery_window(ui.ctx());
                    #[cfg(target_arch = "wasm32")]
                    self.notify(NoticeKind::Info, "In the browser, NodeCraft asks about unsaved work when the page opens.");
                    palette::remember(ui.ctx(), &palette::Target::Command("recovery.list"));
                }
                #[cfg(not(target_arch = "wasm32"))]
                palette::Outcome::Chosen(palette::Target::Command(id @ ("backup.create" | "backup.restore"))) => {
                    if id == "backup.create" {
                        self.open_back_up()
                    } else {
                        self.open_restore_backup()
                    }
                    palette::remember(ui.ctx(), &palette::Target::Command(id));
                }
                // Its window shows what would be saved, and asks for a folder or a ZIP (#1224).
                palette::Outcome::Chosen(palette::Target::Command("export.results_zip")) => {
                    self.start_results_save(None);
                    palette::remember(ui.ctx(), &palette::Target::Command("export.results_zip"));
                }
                palette::Outcome::Chosen(palette::Target::Command(id)) => {
                    // These ask first, for a file or about unsaved changes, as their menu entries do.
                    let ran = if matches!(id, "file.new" | "file.open" | "file.save" | "file.save_as") {
                        #[cfg(not(target_arch = "wasm32"))]
                        let started = self.begin_file(id, ui.ctx());
                        #[cfg(target_arch = "wasm32")]
                        let started = self.web_file(id, ui.ctx());
                        started
                    } else {
                        self.dispatch_live_palette_command(ui.ctx(), id)
                    };
                    if ran {
                        palette::remember(ui.ctx(), &palette::Target::Command(id));
                    }
                }
            }
        }
        if let Some(mut open) = self.turn_into.take() {
            match open.show(ui.ctx(), t) {
                turn_into::Outcome::Open => self.turn_into = Some(open),
                turn_into::Outcome::Closed => {}
                turn_into::Outcome::Chosen(kind) => self.create_connected(&kind, &open),
            }
        }
        // All document-changing frame effects precede the last-check stamp test and paint.
        self.show_notices(ui, t);
        #[cfg(not(target_arch = "wasm32"))]
        self.show_update_banner(ui, t);
        self.navigation.finish_frame(ui.ctx());
        self.tag_focused = self.tag_filter.open && ui.ctx().memory(|m| m.focused()).is_some_and(|id| self.tag_focus_ids.contains(&id));
        self.search_focused = ui.ctx().memory(|m| m.focused()) == Some(self.search_input_id());
        self.bulk.finish_frame(ui.ctx());
        self.text_focused = canvas::text_input_focused(ui.ctx());
        self.last_text_focus = self.text_focused.then(|| ui.ctx().memory(|m| m.focused())).flatten();
        self.arrange_dock(ui.ctx());
        self.publish_floating_bounds(ui.ctx());
        self.shared_panels(ui.ctx(), t);
        self.dock_drawn(ui.ctx());
        self.comfy_mapping_window(ui.ctx(), t);
        self.publishing_window(ui.ctx(), t);
        self.batch_review_window(ui.ctx(), t);
        self.shader_editor_window(ui.ctx(), t);
        self.cover_navigation(ui.ctx(), true);
        // Floating UI must lay out before final quick-add admission, including a Window's first
        // sizing pass. Keep Keys rendering/polling exactly once, in its existing place.
        // `minimap_press` is this frame's frozen minimap admission (#361): held minimap input owns
        // mutation keys, and a quick-add creates a node, so it carries into the gate below.
        // `model_blocks` and `bulk_blocks` are this frame's model-swap (#472) and bulk-panel (#473)
        // admissions. Main's inline quick-add ran inside that canvas-keys guard, so the relocated
        // version carries both terms forward (same precedent as #460's drop guard).
        // A menu that was open when the frame began keeps owning its own key even after it has
        // closed: its pick and quick-add's press arrive in the same raw-input frame (#267).
        if !palette_owned_input && !turn_into_owned_input {
            self.quick_add(ui, viewport, minimap_press.unwrap_or_default(), model_blocks, bulk_blocks);
        }
        ui.ctx().options_mut(|o| o.input_options.surrender_focus_on = surrender_focus_on);
    }

    /// Every panel the bars and the project menu open, on a canvas and on a sheet alike. Only the windows that
    /// edit a card of the open canvas are drawn elsewhere.
    fn shared_panels(&mut self, ctx: &egui::Context, t: &Tokens) {
        self.keys_panel(ctx, t);
        self.plugin_panel.show(ctx, &mut self.session, t);
        self.browser_providers_panel(ctx, t);
        #[cfg(not(target_arch = "wasm32"))]
        self.comfy_server_panel(ctx, t);
        self.budgets_panel(ctx, t);
        self.spending_panel(ctx, t);
        self.project_storage_panel(ctx, t);
        self.versions_panel(ctx, t);
        if !self.over_form(app_mode::Over::Details) {
            self.details_panel(ctx, t);
        }
        if !self.over_form(app_mode::Over::Settings) {
            self.settings_panel(ctx, t);
        }
        self.automation_panel(ctx, t);
        self.diagnostics_panel(ctx, t);
        self.queue_panel(ctx, t);
        self.share_panel(ctx, t);
        #[cfg(not(target_arch = "wasm32"))]
        self.ownership_panel(ctx, t);
        self.canvases_panel(ctx, t);
        self.techniques_panel(ctx, t);
        self.elements_panel(ctx, t);
        self.shortcuts_panel(ctx, t);
    }

    /// Whether something that lies over the canvas is under the pointer: a panel, docked or
    /// floating, a bar, a list or a notice. The wheel, a swipe and a pinch are then its alone, also
    /// when it has nothing left to scroll. What is drawn on the canvas (cards, the first steps) and
    /// a card's own toolbar, which moves with it, leave them to the canvas.
    fn pointer_over_panel(&self, ui: &egui::Ui) -> bool {
        let Some(layer) = ui.input(|i| i.pointer.hover_pos()).and_then(|pointer| ui.ctx().layer_id_at(pointer)) else { return false };
        layer.order > ui.layer_id().order && !self.selection.nodes().iter().any(|id| layer.id == card_toolbar::area_id(*id))
    }

    /// Hosts embedding floating Windows must lay them out before this app's final admission.
    /// The framework top-layer query alone misses a new Window's noninteractable sizing pass;
    /// current AreaState rectangles cover that pass too, including transformed title/chrome.
    fn canvas_owns_quick_add_pointer(&self, ui: &egui::Ui) -> bool {
        // No viewport test here on purpose: main has always created at the viewport centre when
        // the pointer sits outside the canvas (`minimap_drag_owns_quick_add_keys_until_pointer
        // _release`), and a point outside the canvas is not over a floating window either. The
        // area scan below still refuses a window that reaches past the canvas edge.
        let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) else { return true };
        let canvas = ui.layer_id();
        let canvas_family = |layer: egui::LayerId| {
            layer == canvas
                // Canvas-owned navigation is not a floating Window, so quick-add over a visible
                // minimap stays available; a *held* minimap gesture is refused by the busy gate.
                || shell::zoom_pill::ids(ui.id()).iter().any(|id| layer == egui::LayerId::new(egui::Order::Foreground, *id))
                || (layer.order == canvas.order && self.painted.keys().any(|id| layer == card::layer(canvas, *id)))
        };
        if ui.ctx().layer_id_at(pointer).is_some_and(|layer| layer.order >= canvas.order && !canvas_family(layer)) {
            return false;
        }
        // UI-owned area metadata, inspected only for a fresh candidate. Fail closed without
        // consuming the key if an embedding host exceeds this bounded inspection allowance.
        let layers = ui.ctx().memory(|m| m.areas().visible_layer_ids());
        if layers.len() > MAX_QUICK_ADD_AREAS {
            return false;
        }
        !layers.into_iter().any(|layer| {
            if layer.order < canvas.order || canvas_family(layer) {
                return false;
            }
            egui::AreaState::load(ui.ctx(), layer.id).is_some_and(|area| {
                let rect = area.rect();
                let rect = ui.ctx().layer_transform_to_global(layer).map_or(rect, |transform| transform * rect);
                !rect.is_finite() || rect.contains(pointer)
            })
        })
    }

    /// Which open tool panel this frame's Escape closes: the frontmost in sight of Workflow fields,
    /// Publish as Technique, Batch items, Keyboard shortcuts and the image viewer, when nothing else owns the key. One that a docked
    /// panel lies over stays, as Escape doesn't close that. Every other Escape owner comes first: a
    /// question, a popup, the quick-add palette or Turn into, a text field (Escape leaves it
    /// first), the keyboard connect flow, Search (unless something blocks it), Discussions, the
    /// Tag filter while it has the focus, any drag or gesture (card, box, wire, reorder, field,
    /// comment pin, minimap, a slider) and a browser file read. The key is consumed, so the
    /// canvas doesn't also act on it.
    ///
    /// On a sheet only the shared panels are drawn, so there Escape closes Keyboard shortcuts
    /// alone, once a field, a menu and a drag have had it ([`Self::take_sheet_escape`]).
    fn take_tool_escape(&mut self, ctx: &egui::Context, blocked: bool) -> Option<ToolEscape> {
        #[cfg(any(test, target_arch = "wasm32"))]
        let reading = self.web_drop.is_some();
        #[cfg(not(any(test, target_arch = "wasm32")))]
        let reading = false;
        // Search and the Tag filter take Escape only when they can: open Search not blocked by
        // something else, a Tag filter holding the keyboard focus.
        let search = self.search.open && !self.search_context(ctx).blocked;
        let owned = blocked
            || self.text_focused
            || canvas::text_input_focused(ctx)
            || egui::Popup::is_any_open(ctx)
            || ctx.dragged_id().is_some()
            || self.palette.is_some()
            || self.turn_into.is_some()
            || self.key_wiring.is_some()
            || search
            || self.comments.open
            || self.comments.drag.is_some()
            || self.comments.gesture_cancelled
            || self.tag_owns_focus(ctx)
            || self.drag.is_some()
            || self.marquee.is_some()
            || self.wiring.is_some()
            || self.reordering.is_some()
            || self.fields.drag.is_some()
            || self.navigation.pointer_owned
            || self.navigation.drag.is_some()
            || self.drop_pointer_owned()
            || reading;
        if owned {
            return None;
        }
        let open = [
            self.comfy_mapping.as_ref().map(|editor| (ToolEscape::Mapping, editor.panel_id())),
            self.publishing.as_ref().map(|publishing| (ToolEscape::Publishing, publishing.panel_id())),
            self.batch_review.as_ref().map(|_| (ToolEscape::Batch, egui::Id::new(batch_review::BATCH_REVIEW_ID))),
            self.shortcuts_open.then(|| (ToolEscape::Shortcuts, egui::Id::new(shortcuts::PANEL_ID))),
            self.viewer.map(|_| (ToolEscape::Viewer, egui::Id::new(viewer::PANEL))),
        ];
        let order: Vec<egui::LayerId> = ctx.memory(|m| m.layer_ids().collect());
        // One that can't be seen isn't what the person means to close, and may hold what they typed.
        // `covered` asks egui too, so never from inside `memory`: that holds egui's lock, and a worker
        // asking for a frame in between would leave both waiting for ever.
        let open = open.into_iter().flatten().filter(|(_, id)| !crate::floating::covered(ctx, *id));
        let (tool, _) = open.max_by_key(|(_, id)| order.iter().position(|layer| *layer == crate::floating::layer(*id)))?;
        ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)).then_some(tool)
    }

    /// [`Self::take_tool_escape`] on a sheet: the canvas's search, comments and gestures aren't
    /// there to own the key, and its other tool panels aren't drawn.
    fn take_sheet_escape(&mut self, ctx: &egui::Context, blocked: bool) -> Option<ToolEscape> {
        let owned = blocked || self.text_focused || canvas::text_input_focused(ctx) || egui::Popup::is_any_open(ctx) || ctx.dragged_id().is_some();
        if owned || !self.shortcuts_open || crate::floating::covered(ctx, egui::Id::new(shortcuts::PANEL_ID)) {
            return None;
        }
        ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)).then_some(ToolEscape::Shortcuts)
    }

    /// What every plan §2.1 canvas letter yields to, so that quick-add (#267) and the prompt
    /// overlays' `H` (#321) cannot drift apart. Each term is a reader of state only: nothing here
    /// consumes an event, so a refused letter stays unconsumed for whoever does own it.
    ///
    /// - A gesture in flight (a card drag, a marquee, a wire, an input reorder, a comment drag, a
    ///   field drag, or a comment gesture just cancelled) owns the canvas for the rest of the
    ///   gesture. The field drag belongs here (#703): a field moves its members, and a kind key
    ///   landing mid-drag would drop a card into the zone still in motion.
    /// - `minimap_held`: held minimap input owns canvas keys through release (#361). Quick-add
    ///   passes this frame's frozen admission; `H` runs earlier in the frame, where only a *held*
    ///   minimap gesture exists yet and a fresh press has not been admitted or refused.
    /// - #472: a model swap in flight owns every canvas key. Main's inline quick-add ran inside the
    ///   canvas-keys guard that starts with `!model_blocks`, so this carries it forward (as #460's
    ///   drop guard was).
    /// - #473: the bulk parameter panel owns the pointer and canvas keys while it holds input.
    /// - #460: the pending native-drop control owns the pointer and every canvas key while it is
    ///   held. Main's inline quick-add sat behind that guard (#335).
    /// - An open popup owns canvas keys, as Escape here already assumes: the letter belongs to
    ///   whatever is open, not to the board behind it.
    /// - The "Turn into" menu takes letters for kinds, exactly as a text field does.
    fn canvas_letter_keys_blocked(&self, ui: &egui::Ui, minimap_held: bool, model_blocks: bool, bulk_blocks: bool) -> bool {
        self.drag.is_some()
            || self.marquee.is_some()
            || self.wiring.is_some()
            || self.reordering.is_some()
            || self.comments.drag.is_some()
            || self.comments.gesture_cancelled
            || self.fields.drag.is_some()
            || minimap_held
            || model_blocks
            || bulk_blocks
            || self.navigation.pointer_owned
            || self.navigation.drag.is_some()
            || self.drop_pointer_owned()
            || egui::Popup::is_any_open(ui.ctx())
            || self.text_focused
            || canvas::text_input_focused(ui.ctx())
            || self.palette.is_some()
            || self.turn_into.is_some()
    }

    /// A kind's `quick_add` key creates it under the pointer: a fresh press (not a repeat) with
    /// exactly the bound modifiers, nothing else holding input, and the canvas holding the
    /// pointer. Runs last in the frame so floating Windows have laid out (#267); it keeps every
    /// gate main's inline version had, including the frozen minimap admission from #361 and the
    /// model-swap (#472) and bulk-panel (#473) admissions.
    fn quick_add(&mut self, ui: &egui::Ui, viewport: Rect, minimap_owned: bool, model_blocks: bool, bulk_blocks: bool) {
        // One admission for every canvas letter; pointer ownership is checked after admission.
        if self.canvas_letter_keys_blocked(ui, minimap_owned, model_blocks, bulk_blocks) {
            return;
        }
        // Borrow binding metadata; no owned list or kind string until admission succeeds.
        let candidate = ui.input(|i| {
            i.events.iter().find_map(|event| {
                let egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } = event else { return None };
                self.session.kinds().descriptors().find_map(|d| {
                    let (m, k) = quick_add_key(d.quick_add.as_deref()?)?;
                    (k == *key && m == *modifiers).then_some((m, k, d.id.as_str()))
                })
            })
        });
        let Some((modifiers, key, kind)) = candidate else {
            // `F` makes a field (#66), under the same gates as a kind's key.
            let field = ui.input(|i| {
                i.events.iter().any(|e| matches!(e, egui::Event::Key { key: egui::Key::F, pressed: true, repeat: false, modifiers, .. } if modifiers.is_none()))
            });
            if field && self.fields.drag.is_none() && self.fields.rename.is_none() && self.canvas_owns_quick_add_pointer(ui) {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F));
                self.quick_field(ui.input(|i| i.pointer.hover_pos()));
                ui.ctx().request_repaint();
            }
            return;
        };
        if !self.canvas_owns_quick_add_pointer(ui) {
            return;
        }
        let kind = kind.to_owned();
        ui.input_mut(|i| i.events.retain(|event| !matches!(event, egui::Event::Key { key: k, modifiers: m, .. } if *k == key && *m == modifiers)));
        let at = ui.input(|i| i.pointer.hover_pos()).filter(|p| viewport.contains(*p)).unwrap_or(viewport.center());
        self.create_node(&kind, self.view.to_world(viewport.min, at), false);
        ui.ctx().request_repaint();
    }

    /// Stops new quotes and runs using an adapter that captured the previous key, and gives runs that
    /// go on one with the new key. `accounts` are those whose key changed. A run that was pressed for and
    /// still waits for its provider asks now, whoever changed the key.
    fn forget_key_adapters(&mut self, accounts: &[String]) {
        #[cfg(any(test, target_arch = "wasm32"))]
        if let Some(changed) = &self.key_changes {
            changed.done(accounts);
        }
        self.start_at_once.forget_press();
        // Another key may use other models.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(lists) = self.model_lists.as_ref().filter(|_| accounts.iter().any(|account| crate::keys::is_litellm(account))) {
            lists.refresh();
        }
        if let Some(confirm) = &mut self.run_confirm {
            confirm.keys_changed();
        }
        let settings = self.provider_settings();
        let Some(runs) = &mut self.runs else { return };
        let forgotten = runs.forget_adapters(&mut self.session);
        runs.keys_changed(accounts, &settings);
        if let Err(error) = forgotten {
            self.notice = self.notices.error(error.message);
        }
    }

    /// Processes host-service completions from every caller, including commands dispatched
    /// outside the keys panel. The keychain answers asynchronously; browser storage answers at once.
    fn tick_keys(&mut self, ctx: &egui::Context) {
        #[cfg(target_arch = "wasm32")]
        let _ = ctx;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(results) = &self.key_results {
            self.keys.tick(ctx.input(|i| i.time));
            let (changes, others) = self.keys.receive(results.drain());
            // A named key that is gone takes its entry with it, whoever removed it. Before
            // the panel's own answers: a key saved since brings its entry back.
            for outcome in others.iter().filter(|o| o.result.is_ok() && matches!(o.operation, nodecraft_engine::secrets::KeyOperation::Remove)) {
                if let Some((provider, name)) = nodecraft_engine::named_keys::split_account(&outcome.account)
                    && let (Some(_), Err(error)) = self.drop_named(provider, name)
                {
                    self.notice = Some(error.message);
                }
            }
            self.take_litellm_change();
            self.take_named_change();
            let changed_elsewhere: Vec<String> = others
                .iter()
                .filter(|outcome| {
                    use nodecraft_engine::secrets::KeyOperation;
                    outcome.result.is_ok() && matches!(outcome.operation, KeyOperation::Set | KeyOperation::Remove)
                })
                .map(|outcome| outcome.account.clone())
                .collect();
            // The panel owns its rows, but a command from another caller also changes the
            // keychain. Never inspect or log a key, only the success and operation kind.
            self.save_accounts(changes);
            if !changed_elsewhere.is_empty() {
                self.forget_key_adapters(&changed_elsewhere);
                let (now, note) = (now_ms(), |keys: &mut nodecraft_engine::settings::KeySettings, now| {
                    changed_elsewhere.iter().for_each(|account| keys.note_changed(account, now));
                });
                note(&mut self.key_accounts, now);
                if let Some(store) = &mut self.store {
                    store.update(|settings| note(&mut settings.keys, now));
                }
            }
            if self.keys.is_waiting() {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            } else if self.keys.is_following() {
                // A request past its timeout may still be answered (an unlock prompt accepted
                // late); keep looking for that answer, without drawing at full rate.
                ctx.request_repaint_after(std::time::Duration::from_secs(1));
            }
        }
        #[cfg(any(test, target_arch = "wasm32"))]
        self.take_key_changes();
    }

    /// Deals with keys that a browser command stored or removed, which the keys panel said nothing of.
    #[cfg(any(test, target_arch = "wasm32"))]
    fn take_key_changes(&mut self) {
        let accounts = self.key_changes.as_ref().map(|changed| changed.take()).unwrap_or_default();
        if !accounts.is_empty() {
            self.forget_key_adapters(&accounts);
        }
    }

    /// Keeps the remembered account names in settings in step with the keychain.
    /// Records keys saved or deleted, from the keychain's answers or the browser's at once (from
    /// any view's panel); adapters read their keys again.
    /// A key found by a check changes no key, so adapters keep theirs. The panel reserves room
    /// before writing a new account's key, so the list is full here only if settings changed
    /// underneath it; the notice then says the account won't be listed after a restart.
    fn save_accounts(&mut self, changes: Vec<crate::keys::AccountChange>) {
        use crate::keys::AccountChange;
        if changes.is_empty() {
            return;
        }
        // Without its key a named one's entry (#1272) has nothing to say.
        #[cfg(not(target_arch = "wasm32"))]
        for change in &changes {
            if let AccountChange::Forget(account) = change
                && let Some((provider, name)) = nodecraft_engine::named_keys::split_account(account.as_str())
                && let Err(error) = self.drop_named(provider, name).1
            {
                self.notice = self.notices.error(error.message);
            }
        }
        let replaced: Vec<String> = changes
            .iter()
            .filter_map(|change| match change {
                AccountChange::Remember(account) | AccountChange::Forget(account) => Some(account.as_str().to_owned()),
                AccountChange::Found(_) => None,
            })
            .collect();
        if !replaced.is_empty() {
            self.forget_key_adapters(&replaced);
        }
        // A key found by a check may not take a place held for a new account still being saved.
        let reserved = self.keys.reserved();
        let now = now_ms();
        let apply = |keys: &mut nodecraft_engine::settings::KeySettings| {
            let mut refused: Vec<String> = Vec::new();
            for change in &changes {
                match change {
                    AccountChange::Remember(account) => {
                        if !keys.remember(account) {
                            refused.push(account.as_str().to_owned());
                        }
                    }
                    AccountChange::Found(account) => {
                        if !(keys.admits(account, &reserved) && keys.remember(account)) {
                            refused.push(account.as_str().to_owned());
                        }
                    }
                    AccountChange::Forget(account) => keys.forget(account),
                }
            }
            // The other windows read these keys again.
            replaced.iter().for_each(|account| keys.note_changed(account, now));
            refused
        };
        let before = self.key_accounts.clone();
        let refused = apply(&mut self.key_accounts);
        #[cfg(not(target_arch = "wasm32"))]
        if self.key_accounts != before
            && let Some(store) = &mut self.store
        {
            store.update(|settings| {
                apply(&mut settings.keys);
            });
        }
        #[cfg(target_arch = "wasm32")]
        let _ = before;
        let saved: Vec<String> = changes
            .iter()
            .filter_map(|change| match change {
                AccountChange::Remember(account) => Some(account.as_str().to_owned()),
                AccountChange::Found(_) | AccountChange::Forget(_) => None,
            })
            .collect();
        if !saved.is_empty() {
            self.keys_saved(&saved);
        }
        if !refused.is_empty() {
            let (keys, them) = if refused.len() == 1 { ("key", "it") } else { ("keys", "they") };
            self.keys.notice = Some(format!(
                "The {keys} for {} {} stored, but NodeCraft can list at most {} accounts, so {them} won't be listed after a restart. Remove an account you no longer use.",
                refused.join(", "),
                if refused.len() == 1 { "is" } else { "are" },
                nodecraft_engine::settings::KeySettings::MAX_ACCOUNTS
            ));
        }
    }
    /// Delete the selection (nodes, noodles and the selected field) in one undo step, skipping
    /// ids an undo already removed. A deleted field's cards stay.
    fn dispatch_delete(&mut self) {
        let Some(canvas) = self.session.document().canvases().get(&self.canvas) else { return };
        let nodes: Vec<NodeId> = self.selection.nodes().iter().copied().filter(|id| canvas.nodes().contains_key(id)).collect();
        let edges: Vec<EdgeId> = self.selection.edges().iter().copied().filter(|id| canvas.edges().contains_key(id)).collect();
        let fields: Vec<FieldId> = self.fields.selected.into_iter().filter(|id| canvas.fields().contains_key(id)).collect();
        if nodes.is_empty() && edges.is_empty() && fields.is_empty() {
            return;
        }
        match self.session.dispatch("canvas.delete", &json!({"canvas": self.canvas, "nodes": nodes, "edges": edges, "fields": fields})) {
            Ok(_) => {
                self.notice = None;
                self.selection.clear();
                self.fields.selected = None;
            }
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }

    /// The selection as a bounded, history-free clipboard payload.
    fn selection_payload(&self) -> Result<Option<clipboard::Payload>, Error> {
        clipboard::checked_payload(&self.session, self.canvas, &self.selection)
    }
    fn paste_target(&self, ui: &egui::Ui, t: &Tokens) -> Option<Pos2> {
        let usable = self.usable_canvas(t);
        if !canvas::valid_rect(usable) {
            return None;
        }
        let overlay = crate::navigation::layout(self.beside_dock(), self.navigation.visible, t).overlay;
        let screen = ui.input(|i| i.pointer.hover_pos()).filter(|p| self.viewport.contains(*p) && !overlay.contains(*p)).unwrap_or_else(|| usable.center());
        let world = self.view.to_world(self.viewport.min, screen);
        world.is_finite().then_some(world)
    }
    fn duplicate_payload(&mut self, payload: clipboard::Payload, t: &Tokens) {
        if let Some(centre) = clipboard::group_centre(&payload.nodes, |n| payload_rect(&self.session, self.canvas, n, t)) {
            self.paste(payload, centre + Vec2::splat(t.duplicate_offset));
        }
    }
    fn cut_payload(&mut self, ctx: &egui::Context, payload: clipboard::Payload, text: String) {
        let nodes: Vec<_> = payload.nodes.iter().map(|node| node.id).collect();
        let Some(centre) = clipboard::group_centre(&payload.nodes, |n| payload_rect(&self.session, self.canvas, n, self.theme.tokens())) else {
            return;
        };
        let Some((pasted, edges)) = clipboard::place(
            self.session.document(),
            self.canvas,
            payload,
            centre,
            |n| payload_rect(&self.session, self.canvas, n, self.theme.tokens()),
            self.session.revision(),
        ) else {
            self.notice = self.notices.error("Couldn't prepare the cut roundtrip; copy fewer cards or check their stored data.");
            return;
        };
        match self.session.dispatch_clipboard_cut(&json!({"canvas":self.canvas,"nodes":nodes}), &json!({"canvas":self.canvas,"nodes":pasted,"edges":edges})) {
            Ok(_) => {
                ctx.copy_text(text);
                self.selection.clear();
                self.notice = None;
            }
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }
    /// Paste copied nodes centred on `centre` (one undo step) and select them.
    fn paste(&mut self, payload: clipboard::Payload, centre: Pos2) {
        let t = self.theme.tokens();
        let placed = clipboard::place(
            self.session.document(),
            self.canvas,
            payload,
            centre,
            |n| payload_rect(&self.session, self.canvas, n, t),
            self.session.revision(),
        );
        let Some((nodes, edges)) = placed else {
            self.notice = self.notices.error("Couldn't prepare the pasted cards; copy fewer cards or check their stored data.");
            return;
        };
        let pasted: std::collections::BTreeSet<NodeId> = nodes.iter().map(|n| n.id).collect();
        match self.session.dispatch("canvas.paste", &json!({"canvas": self.canvas, "nodes": nodes, "edges": edges})) {
            Ok(_) => {
                self.notice = None;
                self.selection.replace(pasted);
            }
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }

    /// The `history.*` command for a strip intent on node `id`. Extracted results land to the
    /// right of their node, under fresh ids.
    fn history_command(&mut self, id: NodeId, intent: HistoryIntent, t: &Tokens) -> Option<(&'static str, serde_json::Value)> {
        let at = json!({"canvas": self.canvas, "id": id});
        Some(match intent {
            HistoryIntent::Previous => ("history.previous", at),
            HistoryIntent::Next => ("history.next", at),
            HistoryIntent::Clear => ("history.clear", at),
            HistoryIntent::Choose(card) => {
                self.choose_results(card);
                return None;
            }
            HistoryIntent::Tick(generation) => {
                self.tick_result(id, generation);
                return None;
            }
            HistoryIntent::Continue(only) => {
                self.continue_chosen(only.map(|generation| (id, generation)), t);
                return None;
            }
            HistoryIntent::Select(generation) => ("history.select", json!({"canvas": self.canvas, "id": id, "generation": generation})),
            HistoryIntent::Delete(generation) => ("history.delete", json!({"canvas": self.canvas, "id": id, "generation": generation})),
            HistoryIntent::Extract { generation, port, item } => {
                let document = self.session.document();
                let canvas = document.canvases().get(&self.canvas)?;
                let source = canvas.nodes().get(&id)?;
                let Some(node) = ids::node_id(document, ("extract", id, generation, self.session.revision())) else {
                    self.notice = self.notices.error("Couldn't find a free id for the extracted result");
                    return None;
                };
                let mut params = json!({"canvas": self.canvas, "id": id, "generation": generation, "node": node, "pos": source.pos});
                if let Some(port) = port {
                    params["port"] = json!(port);
                }
                if let Some(item) = item {
                    params["item"] = json!(item);
                }
                let extracted = match self.session.preview_created_node("history.extract", &params, node) {
                    Ok(extracted) => extracted,
                    Err(error) => {
                        self.notice = self.notices.error(error.message);
                        return None;
                    }
                };
                let size = payload_rect(&self.session, self.canvas, &extracted, t).size();
                let source_rect = payload_rect(&self.session, self.canvas, source, t);
                let x = source_rect.right() + t.card_padding * 4.0;
                let step = size.y + t.card_padding * 2.0;
                // Resolve neighboring columns once, not every schema for every candidate row.
                let occupied: Vec<_> = canvas
                    .nodes()
                    .values()
                    .filter(|existing| existing.pos.x < x + size.x + t.card_padding && existing.pos.x + t.card_width > x - t.card_padding)
                    .map(|existing| payload_rect(&self.session, self.canvas, existing, t))
                    .collect();
                let taken = |y: f32| {
                    let candidate = card::place(nodecraft_graph::Position { x, y }, size, t).expand(t.card_padding);
                    occupied.iter().any(|rect| candidate.intersects(*rect))
                };
                let y = (0..64u8).map(|row| source.pos.y + f32::from(row) * step).find(|y| !taken(*y)).unwrap_or(source.pos.y);
                params["pos"] = json!({"x": x, "y": y});
                ("history.extract", params)
            }
            HistoryIntent::Export { generation, port, item, name } => {
                self.start_export(self.canvas, id, generation, port, item, &name);
                return None;
            }
            HistoryIntent::IncludeRecipe(include) => {
                self.include_recipe_chosen(include);
                return None;
            }
            HistoryIntent::PreviewRecipe { generation, port, item, name } => {
                self.preview_recipes(vec![(name, export::export_params(self.canvas, id, generation, port, item))]);
                return None;
            }
            HistoryIntent::SaveToFolder { generation, port, item } => {
                self.start_results_save(Some(vec![nodecraft_engine::results_export::ResultSelector { node: id, generation, port, item }]));
                return None;
            }
            HistoryIntent::Details { generation, port, item } => {
                self.open_details_of(id, generation, port.as_deref(), item);
                return None;
            }
            HistoryIntent::View(generation) => {
                let spot = self.spot_of(id, generation);
                self.view_picture(id, spot, None);
                return None;
            }
            HistoryIntent::Compare(generation) => {
                let second = self.spot_of(id, generation);
                self.view_picture(id, None, second);
                return None;
            }
            HistoryIntent::Copy { generation, port, item } => {
                let mut params = json!({"canvas": self.canvas, "id": id, "generation": generation});
                if let Some(port) = port {
                    params["port"] = json!(port);
                }
                if let Some(item) = item {
                    params["item"] = json!(item);
                }
                ("history.copy", params)
            }
        })
    }

    /// Paste a recognized workflow as its card, otherwise plain text as a Text node.
    fn paste_text(&mut self, text: &str, centre: Pos2) {
        if text.trim().is_empty() || self.paste_workflow_text(text, centre) {
            return;
        }
        let t = self.theme.tokens();
        let mut values = BTreeMap::new();
        values.insert("text".to_owned(), Value::Text(text.to_owned()));
        let node = ids::node_id(self.session.document(), ("paste-text", self.session.revision(), text.len()))
            .ok_or_else(|| "Couldn't make an ID for the new card; try again.".to_owned())
            .and_then(|id| {
                self.session.kinds().get("source.text").and_then(|kind| kind.instantiate_instance(id, BTreeMap::new(), &values)).map_err(|error| error.message)
            });
        match node {
            Ok(mut node) => {
                let rect = payload_rect(&self.session, self.canvas, &node, t);
                let shift = centre - rect.center();
                node.pos = nodecraft_graph::Position { x: node.pos.x + shift.x, y: node.pos.y + shift.y };
                let id = node.id;
                match self.session.dispatch("canvas.paste", &json!({"canvas": self.canvas, "nodes": [node]})) {
                    Ok(_) => {
                        self.notice = None;
                        self.selection.only(id);
                    }
                    Err(error) => self.notice = self.notices.error(error.message),
                }
            }
            Err(message) => self.notice = self.notices.error(message),
        }
    }

    /// Resolve the same default instance that creation commands use, without publishing it.
    fn creation_size(&self, kind: &str, id: NodeId, pos: nodecraft_graph::Position, connection: Option<(Side, PortType)>, t: &Tokens) -> Result<Vec2, Error> {
        self.creation_geometry(kind, id, pos, connection, t).map(|(size, _)| size)
    }

    fn creation_geometry(
        &self,
        kind: &str,
        id: NodeId,
        pos: nodecraft_graph::Position,
        connection: Option<(Side, PortType)>,
        t: &Tokens,
    ) -> Result<(Vec2, Option<Vec2>), Error> {
        let (mut node, port) = match connection {
            Some((Side::Output, output)) => {
                let (node, name) = nodecraft_engine::turn_into_cmds::instance_for(self.session.kinds(), kind, id, output)?;
                (node, Some((Side::Input, name)))
            }
            Some((Side::Input, input)) => {
                let (node, name) = nodecraft_engine::turn_into_cmds::instance_feeding(self.session.kinds(), kind, id, input)?;
                (node, Some((Side::Output, name)))
            }
            None => (nodecraft_engine::create_cmds::instance(self.session.kinds(), kind, id)?, None),
        };
        node.pos = pos;
        let admitted = admission::admit_uncached(&self.session, &node);
        let canvas = self.session.document().canvases().get(&self.canvas);
        let size = card::size(&node, &admission::basis(canvas, None, &node, admitted.as_ref()), t);
        let anchor = match port {
            Some((side, name)) => {
                let ports = match side {
                    Side::Input => &node.inputs,
                    Side::Output => &node.outputs,
                };
                let index = ports
                    .iter()
                    .position(|port| port.name == name)
                    .ok_or_else(|| Error::new(ErrorKind::Conflict, "That card's compatible port is unavailable."))?;
                Some(noodle::anchor(card::place(Default::default(), size, t), side, index, ports.len()).to_vec2())
            }
            None => None,
        };
        Ok((size, anchor))
    }

    /// Create a node of `kind` centred on `world`, or with `anywhere` at the free spot nearest to
    /// it, select it, and report failures as a notice.
    fn create_node(&mut self, kind: &str, world: Pos2, anywhere: bool) {
        let t = self.theme.tokens();
        let pos = nodecraft_graph::Position { x: world.x - t.card_width * 0.5, y: world.y - t.card_min_height * 0.5 };
        let seed = (kind, self.session.revision(), pos.x.to_bits(), pos.y.to_bits());
        let Some(id) = ids::node_id(self.session.document(), seed) else {
            self.notice = self.notices.error("Couldn't make an ID for the new card; try again.");
            return;
        };
        // Keep id allocation stable, but center the actual default card, not the old baseline.
        let size = match self.creation_size(kind, id, pos, None, t) {
            Ok(size) => size,
            Err(error) => {
                self.notice = self.notices.error(error.message);
                return;
            }
        };
        let world = if anywhere { self.free_spot(world, size) } else { world };
        let pos = card::position(world - size * 0.5, t);
        match self.session.dispatch("node.create", &json!({"canvas": self.canvas, "id": id, "kind": kind, "pos": pos})) {
            Ok(_) => {
                self.notice = None;
                self.selection.only(id);
                if anywhere {
                    self.bring_into_view(&[id]);
                }
            }
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }

    /// Creates `kind` where the "Turn into" menu opened, fed by its noodle, as one undo step.
    fn create_connected(&mut self, kind: &str, menu: &TurnInto) {
        let t = self.theme.tokens();
        // The chooser can outlive an MCP edit. Size the same current input the command reads,
        // including its pending legacy-input migration, rather than its cached opening type.
        let port_type = if menu.side == Side::Input {
            let current = self.session.document().canvases().get(&self.canvas).and_then(|canvas| canvas.nodes().get(&menu.anchor.node)).and_then(|node| {
                node.inputs
                    .iter()
                    .find(|port| port.name == menu.anchor.port)
                    .map(|port| port.port_type)
                    .or_else(|| self.input_ports.get(node).iter().find(|port| port.name == menu.anchor.port).map(|port| port.port_type))
            });
            let Some(current) = current else {
                self.notice = self.notices.warning("That input changed or was removed. Drag a new connection to continue.");
                return;
            };
            current
        } else {
            let current = self
                .session
                .document()
                .canvases()
                .get(&self.canvas)
                .ok_or_else(|| Error::new(ErrorKind::NotFound, "the canvas is unavailable"))
                .and_then(|canvas| nodecraft_engine::turn_into_cmds::output_type(canvas, self.session.kinds(), &menu.anchor));
            match current {
                Ok(port_type) => port_type,
                Err(error) => {
                    self.notice = self.notices.error(error.message);
                    return;
                }
            }
        };
        let left = if menu.side == Side::Input { menu.world.x - t.card_width } else { menu.world.x };
        let pos = nodecraft_graph::Position { x: left, y: menu.world.y - t.card_min_height * 0.5 };
        let document = self.session.document();
        let seed = ("turn-into", kind, self.session.revision(), pos.x.to_bits(), pos.y.to_bits());
        let (Some(id), Some(edge)) = (ids::node_id(document, seed), ids::edge_id(document, seed)) else {
            self.notice = self.notices.error("Couldn't make an ID for the new card; try again.");
            return;
        };
        let (size, anchor) = match self.creation_geometry(kind, id, pos, Some((menu.side, port_type)), t) {
            Ok(geometry) => geometry,
            Err(error) => {
                self.notice = self.notices.error(error.message);
                return;
            }
        };
        let pos = if menu.side == Side::Input {
            let Some(anchor) = anchor else {
                self.notice = self.notices.warning("That card's compatible port is unavailable.");
                return;
            };
            nodecraft_graph::Position { x: menu.world.x - anchor.x, y: menu.world.y - anchor.y }
        } else {
            // Preserve the existing downstream-placement convention.
            card::position(menu.world - Vec2::new(0.0, size.y * 0.5), t)
        };
        let mut params = json!({"canvas": self.canvas, "id": id, "kind": kind, "pos": pos, "edge": edge});
        params[if menu.side == Side::Input { "to" } else { "from" }] = json!(menu.anchor);
        match self.session.dispatch("node.create_connected", &params) {
            Ok(_) => {
                self.notice = None;
                self.selection.only(id);
            }
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }

    /// What the palette offers, in listing order (#1121): every node kind, every command that
    /// runs without parameters (or with the active canvas), and those that can't run now with
    /// the reason their `enabled` gives.
    fn palette_entries(&self) -> Vec<palette::Entry> {
        let mut entries: Vec<palette::Entry> = self.session.kinds().descriptors().map(palette::Entry::kind).collect();
        for spec in self.session.registry().specs() {
            // It is what the window of `export.results_zip` shows first.
            if spec.id == "export.results_zip_plan" {
                continue;
            }
            // The panel shows them.
            if spec.id == nodecraft_engine::settings_cmds::GET {
                continue;
            }
            // Named like its row in the project menu, which opens the same window.
            if spec.id == "export.results_zip" {
                entries.push(palette::Entry { label: shell::project_menu::RESULTS.trim_end_matches('…').to_owned(), ..palette::Entry::command(spec, None) });
                continue;
            }
            // Live view commands are admitted separately with fresh shell context.
            if Self::is_navigation_command(spec.id) || spec.id == nodecraft_engine::shell_view_cmds::PALETTE {
                continue;
            }
            // They ask for the rest when chosen.
            if matches!(spec.id, "file.new" | "file.open" | "file.save" | "file.save_as") {
                if self.session.file_status().available {
                    let entry = palette::Entry::command(spec, None);
                    entries.push(palette::Entry { shortcut: shown_shortcut(spec).map(str::to_owned), ..entry });
                }
                continue;
            }
            // They ask for the rest in a window of their own.
            #[cfg(not(target_arch = "wasm32"))]
            if matches!(spec.id, "backup.create" | "backup.restore") {
                entries.push(palette::Entry::command(spec, None));
                continue;
            }
            let params = self.palette_command_params(spec.id);
            if !palette::takes(spec, &params) {
                continue;
            }
            if spec.id == nodecraft_engine::shell_view_cmds::View::App.id() && self.selected_technique().is_none() {
                entries.push(palette::Entry::command(spec, Some(&Error::new(ErrorKind::Conflict, shell::entries::SELECT_TECHNIQUE))));
                continue;
            }
            if spec.id == nodecraft_engine::shell_view_cmds::View::Viewer.id()
                && let Err(why) = self.viewable()
            {
                entries.push(palette::Entry::command(spec, Some(&Error::new(ErrorKind::Conflict, why))));
                continue;
            }
            match self.session.enabled(spec.id, &params) {
                Ok(()) => entries.push(palette::Entry::command(spec, None)),
                Err(error) if palette::explains(&error) => entries.push(palette::Entry::command(spec, Some(&error))),
                Err(_) => {}
            }
        }
        palette::sort(&mut entries);
        entries
    }

    /// Paint the noodle being dragged and, once the pointer is released, choose the command it
    /// becomes (and a notice when the drop target can't accept it).
    /// One frame of a noodle being dragged: the command its drop runs, a notice explaining a
    /// refused drop, or the "Turn into" menu for a new noodle dropped on empty canvas.
    fn wire(
        &self,
        ui: &egui::Ui,
        canvas: &Canvas,
        wiring: &Wiring,
        pointer: Pos2,
        t: &Tokens,
    ) -> (Option<(&'static str, serde_json::Value)>, Option<String>, Option<TurnInto>) {
        if wiring.side == Side::Input {
            return self.wire_from_input(ui, canvas, wiring, pointer, t);
        }
        let origin = self.viewport.min;
        let Some(start) = canvas
            .nodes()
            .get(&wiring.anchor.node)
            .and_then(|source| noodle::port_anchor(source, port_geometry(&self.painted, source, t), Side::Output, &wiring.anchor.port))
        else {
            return (None, None, None);
        };
        let rules = wire_rules::IntoInputs::new(canvas, wiring);
        let accepts = |node: &Node, input: &nodecraft_graph::Port| rules.accepts(node, input);
        let world = self.view.to_world(origin, pointer);
        let reach = card::PORT_HIT / self.view.zoom + t.port_radius;
        let on_canvas = self.viewport.contains(pointer) && ui.ctx().layer_id_at(pointer).is_none_or(|layer| layer == ui.layer_id());
        let painter = wiring_paint::painter(ui, self.viewport);
        // The nearest accepting input within reach wins; failing that, the nearest input explains why.
        let mut best: Option<(bool, f32, &Node, &nodecraft_graph::Port, Pos2)> = None;
        for (node, rect) in drop_targets(canvas, &self.painted) {
            let inputs = self.input_ports.get(node);
            for (index, input) in inputs.iter().enumerate() {
                let at = noodle::anchor(rect, Side::Input, index, inputs.len());
                let ok = accepts(node, input).is_ok();
                if ok {
                    let ring = t.port_radius * self.view.zoom + t.drop_ring_gap;
                    painter.circle_stroke(self.view.to_screen(origin, at), ring, egui::Stroke::new(t.drop_ring_width, t.wire(input.port_type.modality)));
                }
                let distance = at.distance(world);
                if distance <= reach && best.is_none_or(|(best_ok, d, ..)| (ok && !best_ok) || (ok == best_ok && distance < d)) {
                    best = Some((ok, distance, node, input, at));
                }
            }
        }
        let target = on_canvas
            .then(|| {
                best.map(|(_, _, node, input, at)| (node, input, at)).or_else(|| {
                    let front = |node| {
                        let layer = card::layer(ui.layer_id(), node);
                        ui.ctx().memory(|memory| memory.layer_ids().position(|other| other == layer))
                    };
                    wire_body::target(canvas, &self.painted, &self.input_ports, front, wiring, world, |node, input| accepts(node, input).is_ok())
                })
            })
            .flatten();
        let taken = target.filter(|(node, input, _)| accepts(node, input).is_ok());
        if let Some((node, input, _)) = taken
            && let Some(rect) = self.painted.get(&node.id).filter(|rect| rect.contains(world))
        {
            let card = self.view.rect_to_screen(origin, *rect);
            wiring_paint::target(&painter, card, self.view.zoom, t);
            if self.view.zoom >= card::BODY_MIN_ZOOM {
                card::dots_again(&painter, card, (node, self.input_ports.get(node)), canvas, &input.name, self.view.zoom, t);
            }
        }
        let end = taken.map_or(world, |(_, _, at)| at);
        let points = noodle::bezier(start, end).map(|p| self.view.to_screen(origin, p));
        let stroke = egui::Stroke::new(t.wire_width, t.wire(wiring.port_type.modality));
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(points, false, egui::Color32::TRANSPARENT, stroke));
        if ui.input(|i| i.pointer.primary_down()) {
            return (None, None, None);
        }
        let Some((node, input, _)) = target else {
            let on_card = drop_targets(canvas, &self.painted).any(|(_, rect)| rect.contains(world));
            if on_card || !on_canvas {
                return (None, None, None);
            }
            // Dropping a picked-up noodle on empty canvas disconnects it; a new one asks what
            // to turn into.
            if let Some(id) = wiring.moving {
                return (Some(("edge.disconnect", json!({"canvas": self.canvas, "id": id}))), None, None);
            }
            return (None, None, Some(TurnInto::new(self.session.kinds(), wiring.anchor.clone(), wiring.port_type, world, pointer)));
        };
        if let Err(message) = accepts(node, input) {
            return (None, Some(message), None);
        }
        match self.connect_into(canvas, wiring, node, input) {
            Ok(command) => (command, None, None),
            Err(message) => (None, Some(message), None),
        }
    }
}
/// A transformed card painter needs its clip in the same world coordinates as its shapes.
fn tag_world_clip(view: &CanvasView, viewport: Rect, parent_clip: Rect) -> Rect {
    let screen = viewport.intersect(parent_clip);
    Rect::from_min_max(view.to_world(viewport.min, screen.min), view.to_world(viewport.min, screen.max))
}
/// The key to show for a command: none for one the browser keeps to itself, as it does Ctrl+N.
fn shown_shortcut(spec: &nodecraft_engine::commands::CommandSpec) -> Option<&'static str> {
    spec.shortcut.filter(|_| cfg!(not(target_arch = "wasm32")) || spec.id != "file.new")
}

fn consume_shortcut(input: &mut egui::InputState, shortcut: &str) -> bool {
    consume_shortcut_with_policy(input, shortcut, false)
}
/// Was a bare canvas letter (#321's `H`) pressed this frame, fresh rather than repeating?
///
/// A plan §2.1 letter is a letter, and Shift is how a person types a capital, so Shift is allowed
/// and any other modifier is not; unlike `InputState::consume_key`, which matches extra Shift and
/// Alt and includes auto-repeat, this refuses a repeat, because `H` toggles and strobing the board
/// while a key sits under a finger is not a clean board. Consumes every press it accepts, and
/// consumes nothing when the letter never arrived, so a refused owner keeps the event.
fn consume_canvas_letter(input: &mut egui::InputState, letter: egui::Key) -> bool {
    let mut pressed = false;
    input.events.retain(|event| {
        let matched = matches!(event, egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. }
            if *key == letter && !modifiers.command && !modifiers.ctrl && !modifiers.alt);
        pressed |= matched;
        !matched
    });
    pressed
}
fn consume_navigation_shortcut(input: &mut egui::InputState, shortcut: &str) -> bool {
    consume_shortcut_with_policy(input, shortcut, true)
}
fn consume_shortcut_with_policy(input: &mut egui::InputState, shortcut: &str, navigation: bool) -> bool {
    let mut modifiers = egui::Modifiers::NONE;
    let mut key = None;
    for part in shortcut.split('+') {
        match part {
            "Command" => modifiers |= egui::Modifiers::COMMAND,
            "Ctrl" => modifiers |= egui::Modifiers::CTRL,
            "Shift" => modifiers |= egui::Modifiers::SHIFT,
            "Alt" => modifiers |= egui::Modifiers::ALT,
            "Z" => key = Some(egui::Key::Z),
            "Y" => key = Some(egui::Key::Y),
            "1" => key = Some(egui::Key::Num1),
            "2" => key = Some(egui::Key::Num2),
            "M" => key = Some(egui::Key::M),
            "F" => key = Some(egui::Key::F),
            "S" => key = Some(egui::Key::S),
            "O" => key = Some(egui::Key::O),
            "C" => key = Some(egui::Key::C),
            "B" => key = Some(egui::Key::B),
            "K" => key = Some(egui::Key::K),
            "," => key = Some(egui::Key::Comma),
            "N" => key = Some(egui::Key::N),
            "Enter" => key = Some(egui::Key::Enter),
            "Escape" => key = Some(egui::Key::Escape),
            _ => return false,
        }
    }
    key.is_some_and(|key| {
        if !navigation {
            return input.consume_key(modifiers, key);
        }
        let digit = matches!(key, egui::Key::Num1 | egui::Key::Num2);
        let mut consumed = false;
        input.events.retain(|event| {
            let matched = matches!(event, egui::Event::Key { key: logical, physical_key, pressed: true, modifiers: actual, .. }
                if actual.matches_exact(modifiers) && if digit { physical_key.unwrap_or(*logical) == key } else { *logical == key });
            consumed |= matched;
            !matched
        });
        consumed
    })
}

#[cfg(not(target_arch = "wasm32"))]
impl NodeCraftApp {
    /// Persist before entering a potentially stuck driver. The injected drain also keeps
    /// lifecycle tests independent from captures owned by other concurrent app fixtures.
    fn finish_native_exit_with(&mut self, drain: impl FnOnce(std::time::Duration) -> nodecraft_engine::action_exec::CaptureShutdown) {
        self.close_storage();
        // After a save still writing at quit, which the shared room is then kept with.
        self.close_sharing();
        // A read-only store (newer schema, unwritable folder) was reported at startup.
        if let Some(store) = &mut self.store
            && !store.is_read_only()
            && let Err(e) = store.flush()
        {
            log::warn!("settings not saved on exit: {e}");
        }
        let deadline = std::time::Instant::now() + nodecraft_engine::action_exec::CAPTURE_CLOSE_WAIT;
        self.live.cancel();
        if let Some(runs) = &mut self.runs {
            runs.shut_down();
        }
        let captures = drain(deadline.saturating_duration_since(std::time::Instant::now()));
        if captures.remaining > 0 {
            log::warn!("3D capture close deadline expired with {} captures still running", captures.remaining);
        }
        if captures.panicked > 0 {
            log::warn!("{} 3D capture workers panicked", captures.panicked);
        }
        self.live.stop(deadline);
    }
}

/// A tool panel Escape can close (#1116).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolEscape {
    Mapping,
    Publishing,
    Batch,
    Shortcuts,
    Viewer,
}

impl eframe::App for NodeCraftApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Before anything else can reach the session (#367); a no-op once started.
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.begin_startup_open();
            // Before the runs record what waited for a save.
            self.take_in_files(ctx);
        }
        self.tick_keys(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let title = self.window_title();
            if title != self.title {
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
                self.title = title;
            }
        }
        self.sync_mcp_setting();
        // What a command changed is saved also while the window is hidden and draws no frame.
        self.use_desk();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(store) = &mut self.store {
            let tick = store.tick(std::time::Instant::now());
            if let nodecraft_engine::settings::SaveStatus::Failed(e) = &tick.status {
                log::warn!("settings not saved, will retry: {e}");
            }
            for moved in store.take_moved_aside() {
                log::warn!("settings file was damaged and moved to {}", moved.display());
            }
            if let Some(deadline) = tick.next_deadline {
                ctx.request_repaint_after(deadline.saturating_duration_since(std::time::Instant::now()));
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.use_merged() {
            ctx.request_repaint();
        }
        self.tick_browser_providers();
        self.tick_runs(ctx);
        self.tick_option_fetch(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        self.tick_model_lists(ctx);
        self.tick_template_fetch(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        self.tick_comfy_nodes(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        self.tick_updates(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        self.tick_plugins(ctx);
        self.tick_sharing(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        self.export_close_request(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        self.keep_copy_close_request(ctx);
        // Last, so the native quit respects the export's CancelClose decision.
        #[cfg(not(target_arch = "wasm32"))]
        let paid_results_waiting = self.paid_result_close_request(ctx);
        #[cfg(target_arch = "wasm32")]
        let paid_results_waiting = false;
        if !paid_results_waiting {
            craft_quit::on_close_request(ctx);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
    fn on_exit(&mut self) {
        self.audios.stop();
        #[cfg(not(target_arch = "wasm32"))]
        self.finish_native_exit_with(nodecraft_engine::action_exec::shutdown_captures);
        // Last: storage is closed and captures drained before the updated copy opens (#540).
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(updates) = &self.updates {
            let project = match self.session.file_status().location {
                Some(nodecraft_format::StorageLocation::Path(path)) => Some(path),
                _ => None,
            };
            updates.relaunch(project.as_deref());
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.close_log();
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        self.theme.tokens().canvas_bg.to_normalized_gamma_f32()
    }
}

#[cfg(test)]
mod action_tests;
#[cfg(test)]
mod app_mode_results_tests;
#[cfg(test)]
mod app_mode_tests;
#[cfg(test)]
mod audio672_tests;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod audio875_tests;
#[cfg(test)]
mod audio_tests;
#[cfg(test)]
mod batch_review_tests;
#[cfg(test)]
mod card_export746_tests;
#[cfg(test)]
mod card_toolbar_tests;
#[cfg(test)]
mod comfy_workflow9_tests;
#[cfg(test)]
mod copy_result_tests;
#[cfg(test)]
mod deck_editor_tests;
#[cfg(test)]
mod deck_fonts_tests;
#[cfg(test)]
mod deck_presenter_tests;
#[cfg(test)]
mod deck_thumbnails_tests;
#[cfg(test)]
mod element_library_view_tests;
#[cfg(test)]
mod elements_tests;
#[cfg(test)]
mod export_tests;
#[cfg(test)]
mod fields_tests;
#[cfg(test)]
mod gallery_tests;
#[cfg(test)]
mod generate_tests;
#[cfg(test)]
mod generation_tests;
#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod image_tools_tests;
#[cfg(test)]
mod layer_editor_tests;
#[cfg(test)]
mod library_browsers_tests;
#[cfg(test)]
mod library_view_tests;
#[cfg(test)]
mod listed_picker_tests;
#[cfg(test)]
mod mask_editor_tests;
#[cfg(test)]
mod mentions_tests;
#[cfg(test)]
mod mesh_tests;
#[cfg(test)]
mod minimax27_tests;
#[cfg(test)]
mod order_tests;
#[cfg(test)]
mod overview_tests;
#[cfg(test)]
mod perf;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod plugin_tests;
#[cfg(test)]
mod preview_tests;
#[cfg(test)]
mod prompt_overlay_tests;
#[cfg(test)]
mod reader_tests;
#[cfg(test)]
mod recraft35_tests;
#[cfg(test)]
mod retired_model_tests;
#[cfg(test)]
mod retired_value_tests;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod run_pictures_tests;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod runs_tests;
#[cfg(test)]
mod save967_tests;
#[cfg(test)]
mod shader_editor_tests;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod sheet_tests;
#[cfg(test)]
mod split_tests;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod stream_tests;
#[cfg(test)]
mod styles_tests;
#[cfg(test)]
mod technique_menu_tests;

/// A new project's id. Each is its own, so its spending cap (#847) counts only its own runs; with
/// no random source it falls back to one fixed id, which only merges unsaved projects' caps.
#[cfg(not(test))]
fn starter_id() -> [u8; 16] {
    let mut id = [2; 16];
    let _ = getrandom::fill(&mut id);
    id
}

/// Tests keep a stable nonlegacy id, so two fresh windows hold the same project without
/// accidentally testing the old starter's identity migration (#879).
#[cfg(test)]
fn starter_id() -> [u8; 16] {
    [22; 16]
}
#[cfg(test)]
mod centering_tests;
#[cfg(test)]
mod editors_tests;
#[cfg(test)]
mod empty_canvas1119_tests;
#[cfg(test)]
mod focus1108_tests;
#[cfg(test)]
mod motion_tests;
#[cfg(test)]
mod names1118_tests;
#[cfg(test)]
mod notices1110_tests;
#[cfg(test)]
mod shortcuts_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_card_tests;
#[cfg(test)]
mod text_preview969_tests;
#[cfg(test)]
mod timeline_editor_tests;
#[cfg(test)]
mod video559_tests;
#[cfg(test)]
mod video_tests;

#[cfg(test)]
mod marquee_tests;
#[cfg(test)]
mod palette1121_tests;
#[cfg(test)]
mod palette_scroll_tests;
#[cfg(test)]
mod panel_scroll_tests;
#[cfg(test)]
mod reverse_wiring_tests;
#[cfg(test)]
mod scroll413_tests;
#[cfg(test)]
mod short_wires_tests;
#[cfg(test)]
mod turn_into_tests;

#[cfg(test)]
mod held_minimap_tests;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod held_restart_tests;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod shared_spending_tests;
#[cfg(test)]
mod stale_tests;

#[cfg(test)]
mod card_heights_tests;
#[cfg(test)]
mod card_states_tests;
#[cfg(test)]
mod card_surface_tests;
#[cfg(test)]
mod floating957_tests;
#[cfg(test)]
mod media_fixes_tests;
#[cfg(test)]
mod ports_tests;
#[cfg(test)]
mod router949_tests;
#[cfg(test)]
mod template_layout_tests;
#[cfg(test)]
mod templates952_tests;
#[cfg(test)]
mod tool_escape_tests;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod video_convert_tests;
