//! Presenting a deck (#122): a full-window view of a Deck card's slides, one at a time. The arrow
//! keys, Space, Page Up/Down, Home and End move through them, a click goes on, and Escape leaves.
//! Slides draw with the Layer Editor's on-screen drawing, so a slide looks the same in both; each
//! source layer shows what its node shows now, and one whose node is gone or has nothing yet is
//! an empty box. Presenting a selection first makes a Deck card from it (`deck.create`), so what
//! was presented can be kept, reordered and shown again.
use super::NodeCraftApp;
use super::layer_editor::{Art, Rendered, Stage, draw_layer, render, render_key, render_scale};
use super::layer_fonts::{FontFiles, HeldFont};
use crate::type_roles::Role;
use crate::{controls, icons::Icon, ids};
use egui::{Pos2, Rect, Sense, Vec2};
use nodecraft_actions::deck::{self, Shown, Slide};
use nodecraft_actions::layers::{self, Content, Frame};
use nodecraft_types::{AssetRef, CanvasId, FieldId, NodeId};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::collections::HashMap;

/// How far right of the selection a new Deck card goes.
const GAP: f32 = 360.0;

/// Below this width the buttons under a slide are icons.
const BRIEF: f32 = 480.0;

pub(super) struct Presenter {
    pub(super) canvas: CanvasId,
    pub(super) node: NodeId,
    /// The slide shown, from 0.
    pub(super) index: usize,
    listing: Option<(u64, Listing)>,
    /// The current slide's rendered text and shape layers, by layer id.
    textures: HashMap<String, Rendered>,
    pub(super) font_files: FontFiles,
    /// The characters no font here has on the slide shown, by document revision, slide and fonts.
    gaps: Option<((u64, usize, u64), Vec<String>)>,
}

impl Presenter {
    pub(super) fn new(canvas: CanvasId, node: NodeId) -> Self {
        Self { canvas, node, index: 0, listing: None, textures: HashMap::new(), font_files: FontFiles::default(), gaps: None }
    }
}

/// A deck as `deck.list` returns it.
struct Listing {
    /// False for a deck from a newer NodeCraft, which lists with no slides.
    writable: bool,
    frame: Frame,
    slides: Vec<(Slide, Vec<Source>)>,
    fonts: Vec<HeldFont>,
}

#[derive(Deserialize)]
struct Listed {
    writable: bool,
    width: u32,
    height: u32,
    background: String,
    slides: Vec<Json>,
    #[serde(default)]
    fonts: Vec<HeldFont>,
}

#[derive(Deserialize)]
struct Source {
    origin: String,
    nth: u32,
    #[serde(default)]
    image: Option<AssetRef>,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
struct Sources {
    #[serde(default)]
    sources: Vec<Source>,
}

fn listing(value: Json) -> Option<Listing> {
    let listed: Listed = serde_json::from_value(value).ok()?;
    let background = layers::parse_color(&listed.background).ok()?;
    let slides = listed
        .slides
        .into_iter()
        .filter_map(|raw| {
            let sources = serde_json::from_value::<Sources>(raw.clone()).ok()?.sources;
            Some((serde_json::from_value::<Slide>(raw).ok()?, sources))
        })
        .collect();
    Some(Listing { writable: listed.writable, frame: Frame { width: listed.width, height: listed.height, background }, slides, fonts: listed.fonts })
}

/// Where a key moves the presenter: to a slide, or out.
enum Step {
    To(usize),
    Leave,
}

fn step(ctx: &egui::Context, index: usize, count: usize) -> Option<Step> {
    let last = count.saturating_sub(1);
    ctx.input_mut(|i| {
        let mut pressed = |keys: &[egui::Key]| keys.iter().any(|key| i.consume_key(egui::Modifiers::NONE, *key));
        if pressed(&[egui::Key::Escape]) {
            Some(Step::Leave)
        } else if pressed(&[egui::Key::ArrowRight, egui::Key::ArrowDown, egui::Key::Space, egui::Key::PageDown]) {
            Some(Step::To(index.saturating_add(1).min(last)))
        } else if pressed(&[egui::Key::ArrowLeft, egui::Key::ArrowUp, egui::Key::PageUp]) {
            Some(Step::To(index.saturating_sub(1)))
        } else if pressed(&[egui::Key::Home]) {
            Some(Step::To(0))
        } else if pressed(&[egui::Key::End]) {
            Some(Step::To(last))
        } else {
            None
        }
    })
}

impl NodeCraftApp {
    pub(super) fn open_presenter(&mut self, node: NodeId) {
        // A notice from the canvas isn't about the deck.
        self.notice = None;
        self.selection.only(node);
        self.presenter = Some(Presenter::new(self.canvas, node));
    }

    /// Makes a Deck card from the selected cards, right of them, and presents it. A field whose
    /// cards are all selected becomes one slide, its cards where they sit.
    pub(super) fn present_selection(&mut self) {
        let document = self.session.document();
        let Some(canvas) = document.canvases().get(&self.canvas) else { return };
        let picked: Vec<_> = self.selection.nodes().iter().filter_map(|id| canvas.nodes().get(id)).filter(|n| n.kind != nodecraft_nodes::deck::ID).collect();
        let (Some(right), Some(top)) = (picked.iter().map(|n| n.pos.x).reduce(f32::max), picked.iter().map(|n| n.pos.y).reduce(f32::min)) else {
            self.notice = self.notices.warning("Select cards to present.");
            return;
        };
        let nodes: Vec<NodeId> = picked.iter().map(|n| n.id).collect();
        let fields: Vec<FieldId> = canvas
            .fields()
            .keys()
            .copied()
            .filter(|field| {
                let mut members = canvas.nodes().values().filter(|n| n.field == Some(*field)).peekable();
                members.peek().is_some() && members.all(|n| self.selection.contains(n.id))
            })
            .collect();
        let Some(id) = ids::node_id(document, ("deck", self.session.revision())) else {
            self.notice = self.notices.error("Couldn't make an ID for the new card; try again.");
            return;
        };
        let params = json!({"canvas": self.canvas, "id": id, "pos": {"x": right + GAP, "y": top}, "title": "Deck", "nodes": nodes, "fields": fields});
        if self.layer_dispatch("deck.create", &params) {
            self.open_presenter(id);
        }
    }

    /// The presenter, while one is open. True when it owns the frame.
    pub(super) fn deck_overlay(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(mut presenter) = self.presenter.take() else {
            return false;
        };
        let present = (presenter.canvas == self.canvas)
            .then(|| self.session.document().canvases().get(&self.canvas).and_then(|c| c.nodes().get(&presenter.node)))
            .flatten()
            .is_some_and(|n| n.kind == nodecraft_nodes::deck::ID);
        if !present {
            // The deck went (undo, another canvas): nothing left to present.
            return false;
        }
        let revision = self.session.revision();
        if presenter.listing.as_ref().is_none_or(|(r, _)| *r != revision) {
            let listed = self.session.dispatch("deck.list", &json!({"canvas": presenter.canvas, "id": presenter.node})).map_err(|e| e.message);
            match listed.and_then(|v| listing(v).ok_or_else(|| "The deck's slides can't be read.".to_owned())) {
                Ok(listing) => presenter.listing = Some((revision, listing)),
                Err(message) => {
                    self.notice = self.notices.error(message);
                    return false;
                }
            }
        }
        let Some((_, listing)) = presenter.listing.take() else {
            return false;
        };
        let ctx = ui.ctx().clone();
        let count = listing.slides.len();
        presenter.index = presenter.index.min(count.saturating_sub(1));
        let mut close = false;
        match step(&ctx, presenter.index, count) {
            Some(Step::Leave) => close = true,
            Some(Step::To(index)) if index != presenter.index => {
                presenter.index = index;
                presenter.textures.clear();
            }
            _ => {}
        }

        // What each layer of the slide shows.
        let slide = listing.slides.get(presenter.index);
        let drawn = slide.map(|(slide, sources)| {
            deck::drawable(slide, listing.frame, |origin, nth| match sources.iter().find(|s| s.origin == origin && s.nth == nth) {
                Some(Source { image: Some(image), .. }) => Shown::Image(image.clone()),
                Some(Source { text: Some(text), .. }) => Shown::Text(text.clone()),
                _ => Shown::Missing,
            })
        });

        presenter.font_files.load(&ctx, self.session.assets(), &listing.fonts);
        let mut missing_fonts: Vec<&str> = Vec::new();
        let mut waits = false;
        for layer in listing.slides.get(presenter.index).into_iter().flat_map(|(slide, _)| slide.layers.iter().filter_map(|item| item.layer())) {
            if layer.visible
                && let Content::Text { font, .. } = &layer.content
                && !presenter.font_files.readable(&listing.fonts, font)
                && !missing_fonts.iter().any(|name| layers::same_name(name, font))
            {
                waits |= presenter.font_files.waits(&listing.fonts, font);
                missing_fonts.push(font);
            }
        }
        let font_notice = match missing_fonts.as_slice() {
            [] => None,
            _ if waits => Some("Using Lato until the project's storage is free".to_owned()),
            [name] => Some(format!("Using Lato for {name}")),
            names => Some(format!("Using Lato for {} unavailable fonts", names.len())),
        };
        let fonts = presenter.font_files.fonts(&listing.fonts);
        let fonts_key = presenter.font_files.render_key(&listing.fonts);
        // Looked up once a slide: it reads every character.
        let asked = (revision, presenter.index, fonts_key);
        if presenter.gaps.as_ref().is_none_or(|(key, _)| *key != asked) {
            let mut missing: Vec<String> = Vec::new();
            for layer in drawn.iter().flat_map(|d| &d.layers).filter(|l| l.visible) {
                for c in layers::text_report(layer, &fonts).unwrap_or_default().missing {
                    if !missing.contains(&c) {
                        missing.push(c);
                    }
                }
            }
            presenter.gaps = Some((asked, missing));
        }
        let missing = presenter.gaps.as_ref().map_or(&[][..], |(_, missing)| missing);
        // What a font lacks isn't known before it is read.
        let gaps = (!missing.is_empty() && !waits).then(|| format!("No font here has {}", layers::quoted(missing)));
        let font_notice = match (font_notice, gaps) {
            (Some(font), Some(gaps)) => Some(format!("{font} · {gaps}")),
            (font, gaps) => font.or(gaps),
        };
        let t = *self.theme.tokens();
        let content = ctx.content_rect();
        let gap = t.control_gap * 2.0;
        let footer = t.control_height + if font_notice.is_some() { Role::Hint.line_height() + t.space_s } else { 0.0 };
        let frame = listing.frame;
        let (fw, fh) = (f64::from(frame.width), f64::from(frame.height));
        // Between the slide and the buttons as well as round them.
        let room = (content.size() - Vec2::new(gap * 2.0, gap * 3.0 + footer)).max(Vec2::splat(1.0));
        let scale = (f64::from(room.x) / fw).min(f64::from(room.y) / fh);
        let size = Vec2::new((fw * scale) as f32, (fh * scale) as f32);
        let slide_rect = Rect::from_center_size(Pos2::new(content.center().x, content.min.y + gap + room.y / 2.0), size);
        let stage = Stage { origin: slide_rect.min, scale };

        let edge = (content.size().max_elem() * ctx.pixels_per_point()).min(2048.0);
        let render_at = render_scale(scale * f64::from(ctx.pixels_per_point()));
        let mut art = HashMap::new();
        for layer in drawn.iter().flat_map(|d| &d.layers) {
            let shown = match &layer.content {
                Content::Image { input, fit } => {
                    let image = drawn.as_ref().and_then(|d| d.images.get(*input as usize));
                    let texture = image.and_then(|asset| {
                        let assets = self.session.assets();
                        match self.previews.request_asset(&ctx, asset, edge, || assets.preview_read(asset)) {
                            crate::preview::Preview::Ready { texture, source_size, .. } => Some((texture, source_size)),
                            _ => None,
                        }
                    });
                    Art::Image { texture, fit: *fit }
                }
                Content::Source { fit, .. } => Art::Image { texture: None, fit: *fit },
                Content::Text { .. } | Content::Shape { .. } => {
                    let key = render_key(layer, render_at, fonts_key);
                    if presenter.textures.get(&layer.id).is_none_or(|r| r.key != key) {
                        presenter.textures.insert(layer.id.clone(), render(&ctx, layer, render_at, &fonts, fonts_key));
                    }
                    let rendered = presenter.textures.get(&layer.id);
                    Art::Vector { texture: rendered.and_then(|r| r.texture.as_ref().map(|t| t.id())), pad: rendered.map_or(0.0, |r| r.pad) }
                }
            };
            art.insert(layer.id.clone(), shown);
        }
        presenter.textures.retain(|id, _| art.contains_key(id));
        drop(fonts);

        let [r, g, b, a] = frame.background;
        let background = egui::Color32::from_rgba_unmultiplied(r, g, b, a);
        let shell = egui::Frame::NONE.fill(t.canvas_bg).inner_margin(gap);
        let notice = self.notice.clone();
        egui::Modal::new(egui::Id::new("deck_presenter")).frame(shell).backdrop_color(t.canvas_bg).show(&ctx, |ui| {
            ui.set_min_size((content.size() - Vec2::splat(gap * 2.0)).max(Vec2::splat(1.0)));
            let response = ui.allocate_rect(slide_rect, Sense::click());
            let painter = ui.painter_at(slide_rect);
            painter.rect_filled(slide_rect, egui::CornerRadius::ZERO, background);
            for layer in drawn.iter().flat_map(|d| &d.layers) {
                draw_layer(&painter, stage, layer, art.get(&layer.id), &t);
            }
            if count == 0 {
                painter.text(
                    slide_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    if listing.writable { "This deck has no slides yet." } else { "This deck was made by a newer NodeCraft and can't be shown here." },
                    egui::FontId::proportional(t.display_size),
                    t.text_muted,
                );
            }
            if response.clicked() {
                presenter.index = presenter.index.saturating_add(1).min(count.saturating_sub(1));
                presenter.textures.clear();
            }
            let shown = presenter.index.saturating_add(1);
            let bar = Rect::from_min_max(Pos2::new(content.min.x + gap, slide_rect.max.y + gap), Pos2::new(content.max.x - gap, content.max.y - gap));
            ui.scope_builder(egui::UiBuilder::new().max_rect(bar), |ui| {
                if let Some(message) = &font_notice {
                    ui.add(egui::Label::new(Role::Hint.text(message, t.stale)).truncate()).on_hover_text(missing_fonts.join("\n"));
                    ui.add_space(t.space_s);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = t.space_s;
                    // In a narrow window the arrows go without their words.
                    let brief = bar.width() < BRIEF;
                    close |= controls::button("Done").show(ui, &t).on_hover_text("Esc").clicked();
                    let last = (presenter.index.saturating_add(1) >= count).then_some("This is the last slide");
                    let first = (presenter.index == 0).then_some("This is the first slide");
                    let next = if brief {
                        controls::tool_button(ui, &t, Icon::Right, "Next", None, "Show the next slide", last)
                    } else {
                        controls::button("Next").icon_after(Icon::Right).enabled(last).show(ui, &t)
                    };
                    if next.clicked() {
                        presenter.index = presenter.index.saturating_add(1);
                        presenter.textures.clear();
                    }
                    let previous = if brief {
                        controls::tool_button(ui, &t, Icon::Left, "Previous", None, "Show the slide before", first)
                    } else {
                        controls::button("Previous").icon(Icon::Left).enabled(first).show(ui, &t)
                    };
                    if previous.clicked() {
                        presenter.index = presenter.index.saturating_sub(1);
                        presenter.textures.clear();
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let line = |ui: &mut egui::Ui, text| ui.add(egui::Label::new(text).truncate());
                        if let Some(notice) = &notice {
                            line(ui, Role::Hint.text(notice, t.danger));
                        }
                        let name = slide.map_or("", |(s, _)| s.name.as_str());
                        let place = if count == 0 { "0 / 0".to_owned() } else { format!("{shown} / {count}") };
                        let words = if name.is_empty() { place } else { format!("{place} · {name}") };
                        line(ui, Role::Name.text(words, t.text));
                        let missing = drawn.as_ref().map_or(0, |d| d.missing.len());
                        if missing > 0 {
                            let what = if missing == 1 { "1 source has nothing to show".to_owned() } else { format!("{missing} sources have nothing to show") };
                            line(ui, Role::Hint.text(what, t.text_muted));
                        }
                    });
                });
            });
        });
        presenter.listing = Some((revision, listing));
        if !close {
            self.presenter = Some(presenter);
        }
        true
    }
}
