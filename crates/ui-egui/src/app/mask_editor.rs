//! The mask editor (#102): paint where an image should change, widen its canvas for
//! outpainting, and wire the edit card. It edits the Mask and Expand cards `mask.create` adds,
//! only through commands: each finished stroke is one `node.mask_set`, so one undo step.
use super::NodeCraftApp;
use super::editor_frame::{self, Asked, Does, Head, Tool, choice, pair, switch};
use crate::controls::{self, Look, MenuRow, Setting, Size, note, number_row, part_head, section_head, setting_row};
use crate::icons::Icon;
use crate::stock::StockUi as _;
use crate::type_roles::Role;
use crate::{card, ids, theme::Tokens};
use egui::{Color32, Pos2, Rect, Sense, Vec2};
use nodecraft_actions::image::{ImageLimits, Raster};
use nodecraft_actions::mask::{self, MaskOptions, Stroke, Strokes};
use nodecraft_engine::mask_cmds::{
    self,
    binding::{self, Binding},
};
use nodecraft_graph::{Canvas, Endpoint, Node};
use nodecraft_types::{AssetRef, CanvasId, Modality, NodeId, Value};
use serde_json::json;

const SIDES: [&str; 4] = ["left", "top", "right", "bottom"];
/// The sides as they stand in rows: each with its place among [`SIDES`].
const SIDE_ROWS: [[(usize, &str); 2]; 2] = [[(0, "Left"), (2, "Right")], [(1, "Top"), (3, "Bottom")]];
/// Longest side of the overlay raster, in pixels: enough to see, cheap to redraw per stroke.
const OVERLAY_EDGE: u32 = 384;
/// Brush sizes offered, as a fraction of the longer side.
const BRUSH: std::ops::RangeInclusive<f64> = 0.005..=0.5;
pub(super) struct MaskEditor {
    canvas: CanvasId,
    pub(super) mask: NodeId,
    erase: bool,
    size: f64,
    hardness: f64,
    /// The stroke being drawn; stored when the pointer is released.
    stroke: Option<Stroke>,
    /// Margins being typed or dragged, applied when the control lets go.
    margins: Option<[u32; 4]>,
    pub(super) prompt: String,
    model: Option<String>,
    pub(super) overlay: Option<(OverlayKey, egui::TextureHandle)>,
    /// Why the last stroke wasn't kept.
    warning: Option<String>,
    /// A field had focus or a menu was open last frame, so an Escape now only leaves that (see the Layer
    /// Editor's `typing`).
    typing: bool,
}

/// What the row at the top is asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Erase(bool),
    UndoStroke,
    Clear,
}

type Commands = Vec<(&'static str, serde_json::Value)>;

impl MaskEditor {
    pub(super) fn new(canvas: CanvasId, mask: NodeId) -> Self {
        Self {
            canvas,
            mask,
            erase: false,
            size: 0.08,
            hardness: 0.7,
            stroke: None,
            margins: None,
            prompt: String::new(),
            model: None,
            overlay: None,
            warning: None,
            typing: false,
        }
    }
}

#[derive(PartialEq)]
pub(super) struct OverlayKey {
    /// A hash of the stored strokes.
    strokes: u64,
    options: MaskOptions,
    size: [u32; 2],
    image: [u32; 4],
    tint: Color32,
}

/// What the editor works on, read from the document each frame.
struct Target {
    strokes: Strokes,
    /// A hash of the stored strokes, to notice when they change.
    stamp: u64,
    options: MaskOptions,
    /// The Expand card feeding the mask, if any, and its margins (left, top, right, bottom).
    expand: Option<NodeId>,
    margins: [u32; 4],
    /// The image under the mask (before expansion), once it exists.
    image: Option<AssetRef>,
    /// Whether the strokes were painted over that image (#546).
    binding: Binding,
    pos: nodecraft_graph::Position,
}

fn flag(node: &Node, name: &str) -> bool {
    matches!(node.params.get(name), Some(Value::Bool(true)))
}

fn target(canvas: &Canvas, id: NodeId) -> Option<Target> {
    let node = canvas.nodes().get(&id).filter(|n| n.kind == nodecraft_nodes::mask::ID)?;
    let strokes = mask_cmds::strokes(node).ok()?;
    let stamp = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        nodecraft_nodes::mask::stored(node).ok()?.hash(&mut hasher);
        hasher.finish()
    };
    let options = MaskOptions { transparent: flag(node, "transparent"), invert: flag(node, "invert") };
    let source = binding::source(canvas, id);
    let margins = source.expand.map_or([0; 4], |n| {
        SIDES.map(|side| match n.params.get(side) {
            Some(Value::Unsigned(v)) => u32::try_from(v.0).unwrap_or(mask::MAX_MARGIN).min(mask::MAX_MARGIN),
            _ => 0,
        })
    });
    let binding = binding::binding(canvas, node);
    Some(Target { strokes, stamp, options, expand: source.expand.map(|n| n.id), margins, image: source.image.cloned(), binding, pos: node.pos })
}

/// The first output of `node` that carries one image, to paint a mask over.
pub(super) fn image_output(node: &Node) -> Option<&str> {
    node.outputs.iter().find(|p| p.port_type.modality == Modality::Image && !p.port_type.many).map(|p| p.name.as_str())
}

/// The mask over a downscaled frame, tinted for drawing over the image. Margins (outside
/// `image`) are transparent, as the expanded canvas will be.
fn overlay_image(key: &OverlayKey, strokes: &Strokes) -> Option<egui::ColorImage> {
    let [w, h] = key.size;
    let [x0, y0, x1, y1] = key.image;
    let mut pixels = Vec::new();
    pixels.try_reserve_exact((w as usize).checked_mul(h as usize)?.checked_mul(4)?).ok()?;
    for y in 0..h {
        for x in 0..w {
            let inside = (x0..x1).contains(&x) && (y0..y1).contains(&y);
            pixels.extend_from_slice(&[0, 0, 0, if inside { 255 } else { 0 }]);
        }
    }
    let limits = ImageLimits::default();
    let frame = Raster::new(w, h, pixels, limits).ok()?;
    let rendered = mask::render(strokes, key.options, &frame, limits).ok()?;
    let [r, g, b, a] = key.tint.to_srgba_unmultiplied();
    let mut tinted = Vec::new();
    tinted.try_reserve_exact(rendered.pixels().len()).ok()?;
    for p in rendered.pixels().as_chunks::<4>().0 {
        let alpha = (u16::from(a) * u16::from(p[0]) / 255) as u8;
        tinted.extend_from_slice(&[r, g, b, alpha]);
    }
    Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &tinted))
}

fn param_json(value: Value) -> serde_json::Value {
    serde_json::to_value(value).unwrap_or_default()
}

impl NodeCraftApp {
    /// Adds an Expand and a Mask card behind `node`'s image and opens the editor on the mask.
    pub(super) fn open_mask_editor_for(&mut self, node: NodeId) {
        let document = self.session.document();
        let Some(source) = document.canvases().get(&self.canvas).and_then(|c| c.nodes().get(&node)) else {
            return;
        };
        let Some(port) = image_output(source) else {
            self.notice = self.notices.warning("This card has no single image to paint over.");
            return;
        };
        let revision = self.session.revision();
        let (Some(expand), Some(mask), Some(first), Some(second)) = (
            ids::node_id(document, ("mask-expand", node, revision)),
            ids::node_id(document, ("mask", node, revision)),
            ids::edge_id(document, ("mask-edge", node, revision, 0)),
            ids::edge_id(document, ("mask-edge", node, revision, 1)),
        ) else {
            self.notice = self.notices.error("Couldn't make IDs for the new cards; try again.");
            return;
        };
        let pos = mask_cmds::beside(source.pos, 1.0);
        let params =
            json!({"canvas": self.canvas, "from": Endpoint { node, port: port.into() }, "expand": expand, "mask": mask, "edges": [first, second], "pos": pos});
        match self.session.dispatch("mask.create", &params) {
            Ok(_) => {
                self.notice = None;
                self.selection.only(mask);
                self.mask_editor = Some(MaskEditor::new(self.canvas, mask));
            }
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }

    fn mask_dispatch(&mut self, command: &str, params: &serde_json::Value) -> bool {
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
    pub(super) fn mask_overlay(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(mut editor) = self.mask_editor.take() else {
            return false;
        };
        let target =
            (editor.canvas == self.canvas).then(|| self.session.document().canvases().get(&self.canvas).and_then(|c| target(c, editor.mask))).flatten();
        let Some(target) = target else {
            // The mask went (undo, another canvas): nothing left to edit.
            return false;
        };
        let t = *self.theme.tokens();
        let ctx = ui.ctx().clone();
        let image_size = target.image.as_ref().and_then(|a| Some([a.meta.width?, a.meta.height?])).filter(|[w, h]| *w > 0 && *h > 0);
        let preview = target.image.as_ref().map(|asset| {
            let assets = self.session.assets();
            let edge = (ctx.content_rect().size().max_elem() * ctx.pixels_per_point()).min(2048.0);
            self.previews.request_asset(&ctx, asset, edge, || assets.preview_read(asset))
        });
        // Each by its id, with what it is called.
        let models: Vec<(String, String)> = self
            .session
            .generation_catalog()
            .map(|catalog| {
                let called = |id: &str| catalog.run_catalog().catalog().get(id).map_or_else(|| id.to_owned(), |model| model.label.clone());
                mask_cmds::inpaint_models(catalog).into_iter().map(|id| (id.clone(), called(&id))).collect()
            })
            .unwrap_or_default();
        let name = self.session.document().canvases().get(&self.canvas).and_then(|c| c.nodes().get(&editor.mask)).map(|n| n.title.clone()).unwrap_or_default();
        let mut commands = Commands::new();
        let mut close = false;
        let mut create = false;
        let (canvas, id) = (self.canvas, editor.mask);
        editor_frame::window(&ctx, &t, "mask_editor", |ui| {
            match editor_frame::head(ui, &t, &head(&editor, &target, &name)) {
                Some(Asked::Undo) => commands.push(("edit.undo", json!({}))),
                Some(Asked::Redo) => commands.push(("edit.redo", json!({}))),
                Some(Asked::Done) => close = true,
                Some(Asked::Tool(Ask::Erase(erase))) => editor.erase = erase,
                Some(Asked::Tool(Ask::UndoStroke)) => {
                    let mut fewer = target.strokes.strokes.clone();
                    fewer.pop();
                    commands.push(("node.mask_set", json!({"canvas": canvas, "id": id, "strokes": fewer})));
                }
                Some(Asked::Tool(Ask::Clear)) => commands.push(("node.mask_set", json!({"canvas": canvas, "id": id, "strokes": []}))),
                None => {}
            }
            drift_banner(ui, &target, canvas, id, &t, &mut commands);
            if let Some(warning) = &editor.warning {
                editor_frame::say(ui, &t, |ui| {
                    controls::standing(ui, &t, Icon::Error, t.danger, warning);
                });
            }
            let panes = editor_frame::panes(ui, &t, [], "Paint", editor.margins.map(|_| 0));
            editor_frame::settings(ui, &t, "mask_settings", panes.settings, |ui| {
                create = settings(ui, &mut editor, &target, &models, &t, &mut commands);
            });
            let Some(place) = panes.stage else {
                // A window that got narrow under a stroke drops it.
                editor.stroke = None;
                return;
            };
            ui.painter().rect_filled(place, 0.0, t.canvas_bg);
            let mut ui = ui.new_child(egui::UiBuilder::new().id(ui.id().with("stage")).max_rect(place));
            let shown = editor.margins.unwrap_or(target.margins);
            match image_size {
                Some(size) => paint_area(&mut ui, &mut editor, &target, size, shown, preview.as_ref(), &t, &mut commands),
                None => {
                    editor.stroke = None;
                    let high = (t.object_picture * 4.0).min(place.height());
                    ui.add_space((place.height() - high) / 2.0);
                    controls::empty(&mut ui, &t, Icon::Image, "No image yet", "Run the image card first: the mask is painted over its result.", None);
                }
            }
        });
        close |= keys(ui, editor.typing, &mut commands);
        editor.typing = crate::canvas::text_input_focused(&ctx) || egui::Popup::is_any_open(&ctx);
        for (command, params) in commands {
            if !self.mask_dispatch(command, &params) {
                break;
            }
        }
        if create && self.create_mask_edit(&editor, &models, target.pos) {
            close = true;
        }
        if !close {
            self.mask_editor = Some(editor);
        }
        true
    }

    fn create_mask_edit(&mut self, editor: &MaskEditor, models: &[(String, String)], at: nodecraft_graph::Position) -> bool {
        let document = self.session.document();
        let revision = self.session.revision();
        let (Some(id), Some(first), Some(second)) = (
            ids::node_id(document, ("mask-edit", editor.mask, revision)),
            ids::edge_id(document, ("mask-edit-edge", editor.mask, revision, 0)),
            ids::edge_id(document, ("mask-edit-edge", editor.mask, revision, 1)),
        ) else {
            self.notice = self.notices.error("Couldn't make IDs for the new cards; try again.");
            return false;
        };
        let model = chosen_model(editor, models).map(|(id, _)| id);
        let params = json!({"canvas": editor.canvas, "mask": editor.mask, "id": id, "edges": [first, second], "pos": mask_cmds::beside(at, 1.0), "prompt": editor.prompt.trim(), "model": model});
        let created = self.mask_dispatch("mask.edit", &params);
        if created {
            self.selection.only(id);
        }
        created
    }
}

/// The row of tools: what the pointer does, and taking strokes back.
fn head<'a>(editor: &MaskEditor, target: &Target, name: &'a str) -> Head<'a, Ask> {
    let none = target.strokes.strokes.is_empty().then_some("Nothing is painted yet");
    let tool = |icon, name, about, why_not, does| Tool { icon, name, about, why_not, does };
    Head {
        title: "Mask",
        name,
        note: "",
        make: vec![
            vec![
                tool(None, "Brush", "Paint where the image should change", None, Does::Be(Ask::Erase(false), !editor.erase)),
                tool(None, "Eraser", "Take paint away again", None, Does::Be(Ask::Erase(true), editor.erase)),
            ],
            vec![
                tool(None, "Undo stroke", "Take the last stroke away", none, Does::Act(Ask::UndoStroke)),
                tool(Some(Icon::Trash), "Clear", "Take every stroke away", none, Does::Act(Ask::Clear)),
            ],
        ],
        give: Vec::new(),
        close: editor_frame::CLOSE,
    }
}

/// Undo and redo as on the canvas, and Escape to close; not while a field has focus. `typing`: one had it last
/// frame, or a menu was open, so an Escape now only leaves that.
fn keys(ui: &egui::Ui, typing: bool, commands: &mut Commands) -> bool {
    use egui::{Key, Modifiers};
    if typing && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        return false;
    }
    if crate::canvas::text_input_focused(ui.ctx()) {
        return false;
    }
    ui.input_mut(|i| {
        for (id, shortcut) in [("edit.redo", "Command+Shift+Z"), ("edit.redo", "Command+Y"), ("edit.undo", "Command+Z")] {
            if super::consume_shortcut(i, shortcut) {
                commands.push((id, json!({})));
            }
        }
        i.consume_key(Modifiers::NONE, Key::Escape)
    })
}

/// The model for the edit, by its id and name: the one that was picked, or the first.
fn chosen_model<'a>(editor: &MaskEditor, models: &'a [(String, String)]) -> Option<&'a (String, String)> {
    models.iter().find(|(id, _)| editor.model.as_ref() == Some(id)).or_else(|| models.first())
}

/// The brush, the mask and its canvas, and the edit it is for. Whether that is to be made.
fn settings(ui: &mut egui::Ui, editor: &mut MaskEditor, target: &Target, models: &[(String, String)], t: &Tokens, commands: &mut Commands) -> bool {
    let (canvas, id) = (editor.canvas, editor.mask);
    part_head(ui, t, "Stroke", &[]);
    setting_row(ui, t, "Size", Setting::Slider { value: &mut editor.size, range: BRUSH, step: 0.005 }, None);
    setting_row(ui, t, "Hardness", Setting::Slider { value: &mut editor.hardness, range: 0.0..=1.0, step: 0.01 }, None);
    section_head(ui, t, "Painted area", "");
    for (name, label, on) in [("transparent", "Include transparent areas", target.options.transparent), ("invert", "Invert", target.options.invert)] {
        let mut value = on;
        if switch(ui, t, label, &mut value) {
            commands.push(("node.param_set", json!({"canvas": canvas, "id": id, "name": name, "value": param_json(Value::Bool(value))})));
        }
    }
    if let Some(expand) = target.expand {
        section_head(ui, t, "Expand canvas", "");
        margins(ui, editor, target, expand, t, commands);
    }
    section_head(ui, t, "Change", "");
    ui.add_field(egui::TextEdit::multiline(&mut editor.prompt).hint_text("Describe the change").desired_rows(3).desired_width(f32::INFINITY));
    let chosen = chosen_model(editor, models).cloned();
    let row = choice(ui, t, "Model", chosen.as_ref().map_or("No model takes a mask", |(_, name)| name), |ui| {
        if models.is_empty() {
            ui.menu_note("None of the models can redraw a masked area");
        }
        for model in models {
            let (id, name) = model;
            if (MenuRow { name, chosen: Some(chosen.as_ref() == Some(model)), ..Default::default() }).show(ui, t).on_hover_text(id).clicked() {
                editor.model = Some(id.clone());
            }
        }
    });
    if let Some((id, _)) = &chosen {
        row.on_hover_text(id);
    }
    let why_not = (editor.prompt.trim().is_empty() || chosen.is_none()).then_some("Describe the edit and choose a model first");
    let wide = ui.available_width();
    ui.add_space(t.space_xs);
    let create = controls::button("Create edit").look(Look::Primary).size(Size::Panel).at_least(wide).enabled(why_not).show(ui, t);
    note(ui, t, "Adds a card that redraws the painted area. Nothing runs yet.");
    create.on_hover_text("Add a generation card that redraws the masked area").clicked()
}

/// How far the canvas reaches past the image. A margin applies when its control lets go.
fn margins(ui: &mut egui::Ui, editor: &mut MaskEditor, target: &Target, expand: NodeId, t: &Tokens, commands: &mut Commands) {
    // Held while a control is in use; the document's margins otherwise.
    let mut margins = editor.margins.unwrap_or(target.margins);
    let (mut apply, mut held) = (false, false);
    for row in SIDE_ROWS {
        pair(ui, t, row, |ui, (side, label)| {
            let Some(value) = margins.get_mut(side) else { return };
            let r = number_row(ui, t, label, egui::DragValue::new(value).range(0..=mask::MAX_MARGIN).speed(4.0).suffix(" px"));
            apply |= r.drag_stopped() || r.lost_focus() || (r.changed() && !r.dragged() && !r.has_focus());
            held |= r.dragged() || r.has_focus();
        });
    }
    if apply && margins != target.margins {
        let [left, top, right, bottom] = margins;
        let margins = json!({"left": left, "top": top, "right": right, "bottom": bottom});
        commands.push(("mask.margins_set", json!({"canvas": editor.canvas, "id": expand, "margins": margins})));
    }
    editor.margins = (held && !apply).then_some(margins);
}

/// Says when the image under the mask changed since the strokes were painted, and offers to keep
/// the strokes as they are or (when its shape changed) fit them onto the new image: one
/// `mask.refit` either way.
fn drift_banner(ui: &mut egui::Ui, target: &Target, canvas: CanvasId, id: NodeId, t: &Tokens, commands: &mut Commands) {
    let (text, short, icon, colour, fit) = match target.binding {
        Binding::Unbound | Binding::Current => return,
        Binding::Changed => {
            let text = "The image changed since this mask was painted. Check the strokes still cover the right area.";
            (text, "The image has changed.", Icon::Warning, t.stale, false)
        }
        Binding::Reshaped => (
            "The image changed shape since this mask was painted, so the strokes would stretch. Runs that use this mask wait until you keep or fit them; choose before painting more, since fitting moves every stroke.",
            "The image has a new shape.",
            Icon::Error,
            t.danger,
            true,
        ),
    };
    // In a low window it is one row with short words, said in full on hover: the picture needs the room.
    let low = ui.ctx().content_rect().height() < t.app_form_width / 2.0;
    let mut offer = |ui: &mut egui::Ui, name: &str, brief: &str, about: &str, fit: bool| {
        let button = if low { controls::button(brief).name(name) } else { controls::button(name) };
        if button.size(Size::Card).show(ui, t).on_hover_text(about).clicked() {
            commands.push(("mask.refit", json!({"canvas": canvas, "id": id, "fit": fit})));
        }
    };
    let mut offers = |ui: &mut egui::Ui| {
        offer(ui, "Keep strokes", "Keep", "Use the strokes as they are on the new image", false);
        if fit {
            offer(ui, "Fit to new image", "Fit", "Scale the strokes so the old image fits inside the new one, centred", true);
        }
    };
    if low {
        editor_frame::say_briefly(ui, t, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = t.space_xs;
                controls::mark(ui, t, icon, colour, t.card_row_height);
                let said = ui.add(egui::Label::new(Role::Hint.text(short, t.text)).truncate()).on_hover_text(text);
                ui.ctx().accesskit_node_builder(said.id, |node| node.set_description(text));
                ui.add_space(t.space_xs);
                offers(ui);
            });
        });
        return;
    }
    editor_frame::say(ui, t, |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = t.space_xs;
            controls::standing(ui, t, icon, colour, text);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = t.space_s;
                offers(ui);
            });
        });
    });
}

/// The image in its expanded frame, the mask over it, and the brush. A finished stroke queues
/// one `node.mask_set` with every stroke.
#[allow(clippy::too_many_arguments)]
fn paint_area(
    ui: &mut egui::Ui,
    editor: &mut MaskEditor,
    target: &Target,
    [w, h]: [u32; 2],
    [left, top, right, bottom]: [u32; 4],
    preview: Option<&crate::preview::Preview>,
    t: &Tokens,
    commands: &mut Commands,
) {
    let frame_w = f64::from(w) + f64::from(left) + f64::from(right);
    let frame_h = f64::from(h) + f64::from(top) + f64::from(bottom);
    let area = ui.available_rect_before_wrap();
    let room = area.shrink(t.space_l.min(area.size().min_elem() / 8.0));
    let scale = (f64::from(room.width()) / frame_w).min(f64::from(room.height()) / frame_h);
    if !scale.is_finite() || scale <= 0.0 {
        return;
    }
    let size = Vec2::new((frame_w * scale) as f32, (frame_h * scale) as f32);
    let frame = Rect::from_center_size(room.center(), size);
    let at = |px: f64, py: f64| Pos2::new(frame.min.x + (px * scale) as f32, frame.min.y + (py * scale) as f32);
    let image_rect = Rect::from_min_max(at(f64::from(left), f64::from(top)), at(f64::from(left) + f64::from(w), f64::from(top) + f64::from(h)));
    ui.painter().rect_stroke(frame, 0.0, egui::Stroke::new(t.handle_stroke, t.panel_stroke), egui::StrokeKind::Outside);
    if let Some(preview) = preview {
        card::show_image(ui, image_rect, preview, None, t);
    }

    // The stored strokes, rasterized as the action renders them.
    let shrink = (f64::from(OVERLAY_EDGE) / frame_w.max(frame_h)).min(1.0);
    let px = |v: f64| ((v * shrink).round() as u32).max(1);
    let key = OverlayKey {
        strokes: target.stamp,
        options: target.options,
        size: [px(frame_w), px(frame_h)],
        image: [f64::from(left), f64::from(top), f64::from(left) + f64::from(w), f64::from(top) + f64::from(h)].map(|v| (v * shrink).round() as u32),
        tint: t.mask_overlay,
    };
    if editor.overlay.as_ref().is_none_or(|(k, _)| *k != key) {
        editor.overlay = overlay_image(&key, &target.strokes).map(|image| (key, ui.ctx().load_texture("mask_overlay", image, egui::TextureOptions::LINEAR)));
    }
    if let Some((_, texture)) = &editor.overlay {
        ui.painter().image(texture.id(), frame, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    }

    let response = ui.interact(frame, ui.id().with("mask_paint"), Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Mask painting area"));
    let radius = (editor.size * frame_w.max(frame_h) / 2.0 * scale) as f32;
    let normal =
        |p: Pos2| [(f64::from(p.x - frame.min.x) / (frame_w * scale)).clamp(-0.5, 1.5), (f64::from(p.y - frame.min.y) / (frame_h * scale)).clamp(-0.5, 1.5)];
    if response.is_pointer_button_down_on()
        && let Some(pointer) = response.interact_pointer_pos()
    {
        let point = normal(pointer);
        let used: usize = target.strokes.strokes.iter().map(|s| s.points.len()).sum();
        let stroke = editor.stroke.get_or_insert_with(|| Stroke { size: editor.size, hardness: editor.hardness, erase: editor.erase, points: Vec::new() });
        let spacing = f64::from((radius / 4.0).max(1.0));
        let far = stroke.points.last().is_none_or(|last| {
            let (dx, dy) = ((point[0] - last[0]) * frame_w * scale, (point[1] - last[1]) * frame_h * scale);
            dx.hypot(dy) >= spacing
        });
        if far && used.saturating_add(stroke.points.len()) < mask::MAX_POINTS {
            stroke.points.push(point);
        }
    } else if let Some(stroke) = editor.stroke.take()
        && !stroke.points.is_empty()
        && target.strokes.strokes.len() < mask::MAX_STROKES
    {
        let mut strokes = target.strokes.clone();
        strokes.strokes.push(stroke);
        // Refused here rather than when the mask runs: the action has the same budget.
        let full = |v: f64| v.min(f64::from(u32::MAX)) as u32;
        if mask::work(&strokes, full(frame_w), full(frame_h)) > nodecraft_actions::image::ImageLimits::default().work {
            editor.warning = Some("That stroke would make the mask too slow to render. Use a smaller brush, or clear some strokes.".into());
        } else {
            editor.warning = None;
            commands.push(("node.mask_set", json!({"canvas": editor.canvas, "id": editor.mask, "strokes": strokes.strokes})));
        }
    }

    // The stroke in progress, and the brush under the pointer.
    let painter = ui.painter().with_clip_rect(frame);
    if let Some(stroke) = &editor.stroke {
        let colour = if stroke.erase { t.canvas_bg.gamma_multiply(t.dim) } else { t.mask_overlay };
        let points: Vec<Pos2> = stroke.points.iter().map(|p| at(p[0] * frame_w, p[1] * frame_h)).collect();
        for pair in points.windows(2) {
            if let [a, b] = pair {
                painter.line_segment([*a, *b], egui::Stroke::new(radius * 2.0, colour));
            }
        }
        for p in &points {
            painter.circle_filled(*p, radius, colour);
        }
    }
    if let Some(hover) = response.hover_pos() {
        let ring = if editor.erase { t.text_muted } else { t.accent };
        painter.circle_stroke(hover, radius, egui::Stroke::new(t.handle_stroke, ring));
    }
}
