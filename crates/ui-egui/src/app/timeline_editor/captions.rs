//! The Timeline editor's captions (#574): a list to add, pick, enable and delete them, the picked
//! one's fields, and the ones the playhead is in drawn over the preview. Each change is one
//! `timeline.caption_*` command, so one undo step.
use super::{Commands, TimelineEditor, duration, micros, seconds};
use crate::app::NodeCraftApp;
use crate::app::editor_frame::{either, pair};
use crate::app::layer_editor::{Font, caution, colour_field, font_choice, font_fallback, held_fonts, number, text_field, text_notes};
use crate::app::layer_fonts::HeldFont;
use crate::controls::{self, PartRow, PartTool, Size, note, part_head, section_head};
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::type_roles::Role;
use egui::{Color32, Pos2, Rect};
use nodecraft_actions::image::ImageLimits;
use nodecraft_actions::layers::{self, Fonts, TextReport, caption as draw};
use nodecraft_nodes::timeline::caption::{self, Align, Caption, Position};
use nodecraft_nodes::timeline::{MAX_CAPTIONS, MAX_US};
use serde_json::{Value as Json, json};

/// A new caption shows this long from the playhead.
const NEW_US: u64 = 2_000_000;

fn on(editor: &TimelineEditor, id: &str) -> Json {
    json!({"canvas": editor.canvas, "id": editor.node, "caption": id})
}

fn update(editor: &TimelineEditor, id: &str, set: Json) -> (&'static str, Json) {
    let mut params = on(editor, id);
    params["set"] = set;
    ("timeline.caption_update", params)
}

/// The draft key for a caption's field; `held` reads the caption back from one.
fn key(id: &str, field: &str) -> String {
    format!("caption:{id}.{field}")
}

pub(super) fn held(draft: Option<&(String, String)>) -> Option<String> {
    draft.and_then(|(key, _)| key.strip_prefix("caption:")?.split_once('.').map(|(id, _)| id.to_owned()))
}

/// The caption's first line, for lists and labels.
fn title(c: &Caption) -> &str {
    c.text.lines().next().unwrap_or("")
}

/// Puts a caption at the playhead and picks it.
pub(super) fn add(editor: &mut TimelineEditor, captions: &[Caption], commands: &mut Commands) {
    let id = Caption::fresh_id(captions);
    let start = editor.playhead_us.min(MAX_US.saturating_sub(NEW_US));
    let mut params = on(editor, &id);
    for (field, value) in [("text", json!("Caption")), ("start_us", json!(start)), ("end_us", json!(start.saturating_add(NEW_US)))] {
        params[field] = value;
    }
    commands.push(("timeline.caption_add", params));
    editor.selected = None;
    editor.caption = Some(id);
}

/// Why no caption can be added now.
pub(super) fn full(captions: &[Caption]) -> Option<&'static str> {
    (captions.len() >= MAX_CAPTIONS).then_some("A timeline has at most 64 captions")
}

/// The Captions section of the clips panel.
pub(super) fn list(ui: &mut egui::Ui, editor: &mut TimelineEditor, captions: &[Caption], t: &Tokens, commands: &mut Commands) {
    let delete = PartTool { icon: Icon::Trash, name: "Delete caption", about: "Undo brings it back", why_not: None };
    let tools = if editor.caption.is_some() { std::slice::from_ref(&delete) } else { &[] };
    ui.add_space(t.space_s);
    if part_head(ui, t, "Captions", tools).is_some()
        && let Some(id) = editor.caption.take()
    {
        commands.push(("timeline.caption_remove", on(editor, &id)));
    }
    if captions.is_empty() {
        note(ui, t, "None yet. A caption is drawn over the picture.");
    }
    for c in captions {
        let label = title(c);
        let row = PartRow {
            tick: (&format!("Show caption {label}"), "Draw in the output", c.enabled),
            kind: (Icon::Text, t.wire_text),
            name: label,
            hint: &format!("{} – {}", duration(c.start_us), duration(c.end_us)),
            locked: false,
            faint: !c.enabled,
            picked: editor.caption.as_ref() == Some(&c.id),
        };
        let press = ui.push_id(("caption", &c.id), |ui| row.show(ui, t)).inner;
        if let Some(enabled) = press.ticked {
            commands.push(update(editor, &c.id, json!({"enabled": enabled})));
        }
        if press.words.clicked() {
            editor.selected = None;
            editor.caption = Some(c.id.clone());
        }
    }
}

/// The picked caption's fields; false when it isn't there.
pub(super) fn properties(
    ui: &mut egui::Ui,
    editor: &mut TimelineEditor,
    captions: &[Caption],
    id: &str,
    held_by_card: &[HeldFont],
    t: &Tokens,
    commands: &mut Commands,
) -> bool {
    let Some(c) = captions.iter().find(|c| c.id == id) else {
        // Its caption went (an undo, an agent): the edit has nothing left to apply to.
        if held(editor.draft.as_ref()).as_deref() == Some(id) {
            editor.draft = None;
        }
        return false;
    };
    ui.add(egui::Label::new(Role::Name.text(format!("Caption · {}", title(c)), t.text)).truncate());
    ui.add_space(t.space_xs);
    if let Some(text) = text_field(ui, t, &mut editor.draft, &key(id, "text"), "Text", &c.text, true)
        && !text.trim().is_empty()
    {
        commands.push(update(editor, id, json!({"text": text})));
    }
    let most = seconds(MAX_US);
    let step = seconds(super::MIN_US);
    if let Some(v) = number(ui, t, &mut editor.draft, &key(id, "start"), "Starts at (s)", seconds(c.start_us), 0.0..=seconds(c.end_us) - step, 0.05, 2) {
        commands.push(update(editor, id, json!({"start_us": micros(v).min(c.end_us.saturating_sub(1))})));
    }
    if let Some(v) = number(ui, t, &mut editor.draft, &key(id, "end"), "Ends at (s)", seconds(c.end_us), seconds(c.start_us) + step..=most, 0.05, 2) {
        commands.push(update(editor, id, json!({"end_us": micros(v).max(c.start_us.saturating_add(1)).min(MAX_US)})));
    }
    let to_playhead = [("Start at playhead", true), ("End at playhead", false)];
    let mut moves = |ui: &mut egui::Ui, (name, starts): (&str, bool)| {
        if !controls::button(name).size(Size::Card).at_least(ui.available_width()).show(ui, t).clicked() {
            return;
        }
        if starts && editor.playhead_us < c.end_us {
            commands.push(update(editor, id, json!({"start_us": editor.playhead_us})));
        } else if !starts && editor.playhead_us > c.start_us {
            commands.push(update(editor, id, json!({"end_us": editor.playhead_us.min(MAX_US)})));
        }
    };
    let half = (ui.available_width() - t.space_xs) / 2.0;
    if to_playhead.iter().all(|(name, _)| controls::button(*name).size(Size::Card).width(ui, t) <= half) {
        pair(ui, t, to_playhead, moves);
    } else {
        to_playhead.into_iter().for_each(|part| moves(ui, part));
    }
    section_head(ui, t, "Place", "");
    let mut align = c.align;
    if either(ui, t, "Across", &mut align, &[(Align::Left, "Left"), (Align::Center, "Centre"), (Align::Right, "Right")]) {
        let word = match align {
            Align::Left => "left",
            Align::Center => "center",
            Align::Right => "right",
        };
        commands.push(update(editor, id, json!({"align": word})));
    }
    let mut position = c.position;
    if either(ui, t, "Up and down", &mut position, &[(Position::Top, "Top"), (Position::Middle, "Middle"), (Position::Bottom, "Bottom")]) {
        let word = match position {
            Position::Top => "top",
            Position::Middle => "middle",
            Position::Bottom => "bottom",
        };
        commands.push(update(editor, id, json!({"position": word})));
    }
    note(ui, t, "Drawn over the picture from its start to its end, a twentieth of the frame from the edge it sits by; past the output's end it is cut.");
    section_head(ui, t, "Look", "");
    match font_choice(ui, t, &c.font, held_by_card) {
        Some(Font::Named(font)) => commands.push(update(editor, id, json!({"font": font}))),
        Some(Font::File) => editor.add_font = Some(Some(id.to_owned())),
        None => {}
    }
    if let Some(why) = font_fallback(&editor.font_files, held_by_card, &c.font) {
        caution(ui, t, &why);
    }
    let report = report(editor, c, held_by_card);
    // What the font lacks isn't known before it is read.
    if !editor.font_files.waits(held_by_card, &c.font) {
        text_notes(ui, &report, t);
        if !report.missing.is_empty() && c.enabled {
            caution(ui, t, "The timeline won't render until then.");
        }
    }
    let (low, high) = (f64::from(caption::MIN_CAPTION_SIZE), f64::from(caption::MAX_CAPTION_SIZE));
    if let Some(v) = number(ui, t, &mut editor.draft, &key(id, "size"), "Size (px)", f64::from(c.size), low..=high, 1.0, 0) {
        commands.push(update(editor, id, json!({"size": v.round().clamp(low, high) as u32})));
    }
    let widest = f64::from(caption::MAX_CAPTION_STROKE);
    if let Some(v) = number(ui, t, &mut editor.draft, &key(id, "stroke_width"), "Outline (px)", f64::from(c.stroke_width), 0.0..=widest, 0.5, 0) {
        commands.push(update(editor, id, json!({"stroke_width": v.round().clamp(0.0, widest) as u32})));
    }
    for (field, label, value) in [("color", "Colour", &c.color), ("stroke", "Outline colour", &c.stroke)] {
        if let Some(Some(v)) = colour_field(ui, &mut editor.draft, &key(id, field), label, Some(value), t)
            && caption::valid_color(&v)
        {
            commands.push(update(editor, id, json!({field: v})));
        }
    }
    ui.push_id("caption_fonts", |ui| {
        let (removed, add) = held_fonts(ui, held_by_card, &editor.font_files, t);
        if let Some(name) = removed {
            commands.push(("timeline.font_remove", json!({"canvas": editor.canvas, "id": editor.node, "name": name})));
        }
        if add {
            editor.add_font = Some(None);
        }
    });
    true
}

/// A caption as drawn for the preview, or as looked through for its notes.
#[derive(Default)]
pub(super) struct Drawn {
    key: u64,
    /// The picture and where it goes in the preview, in its pixels; None when nothing shows.
    picture: Option<(egui::TextureHandle, [u32; 2])>,
    /// The key and result of the last look through its characters.
    report: (u64, TextReport),
}

fn hashed(parts: impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

/// What the caption's text needs beyond its own font and Lato, looked up when either changes.
fn report(editor: &mut TimelineEditor, c: &Caption, held: &[HeldFont]) -> TextReport {
    let key = hashed((&c.text, &c.font, editor.font_files.render_key(held)));
    if let Some(drawn) = editor.drawn.get(&c.id)
        && drawn.report.0 == key
    {
        return drawn.report.1.clone();
    }
    let report = layers::string_report(&c.text, &c.font, &editor.font_files.fonts(held)).unwrap_or_default();
    editor.drawn.entry(c.id.clone()).or_default().report = (key, report.clone());
    report
}

/// The caption drawn as the render draws it, for a frame `scale` times the output's size.
/// Characters no font has are left out; the caption's notes name them.
fn picture(c: &Caption, fonts: &Fonts<'_>, frame: [u32; 2], scale: f64) -> Option<draw::PlacedCaption> {
    let colour = |text: &str, otherwise: [u8; 4]| layers::parse_color(text).unwrap_or(otherwise);
    let style = |text| draw::CaptionStyle {
        text,
        font: &c.font,
        size: (f64::from(c.size) * scale).clamp(layers::MIN_TEXT_SIZE, layers::MAX_TEXT_SIZE),
        align: match c.align {
            Align::Left => layers::Align::Left,
            Align::Center => layers::Align::Center,
            Align::Right => layers::Align::Right,
        },
        vertical: match c.position {
            Position::Top => draw::Vertical::Top,
            Position::Middle => draw::Vertical::Middle,
            Position::Bottom => draw::Vertical::Bottom,
        },
        color: colour(&c.color, [255; 4]),
        stroke: (c.stroke_width > 0).then(|| (colour(&c.stroke, [0, 0, 0, 255]), (f64::from(c.stroke_width) * scale).min(draw::MAX_CAPTION_STROKE))),
    };
    match draw::caption(&style(&c.text), fonts, frame[0], frame[1], ImageLimits::default()) {
        Err(draw::CaptionError::Characters(missing)) => {
            let text = missing.iter().fold(c.text.clone(), |text, gone| text.replace(gone, " "));
            draw::caption(&style(&text), fonts, frame[0], frame[1], ImageLimits::default()).ok()?
        }
        drawn => drawn.ok()?,
    }
}

/// The captions the playhead is in, over a `size` output frame fitted in the preview.
pub(super) fn preview(painter: &egui::Painter, editor: &mut TimelineEditor, size: [f32; 2], captions: &[Caption], held: &[HeldFont]) {
    let area = editor.preview;
    let fitted = (area.width() / size[0].max(1.0)).min(area.height() / size[1].max(1.0));
    if !fitted.is_finite() || fitted <= 0.0 {
        return;
    }
    let frame = Rect::from_center_size(area.center(), egui::vec2(size[0], size[1]) * fitted);
    // Lines break only at newlines, as in the render, and are cut at the frame's edge.
    let painter = painter.with_clip_rect(frame.intersect(painter.clip_rect()));
    let ppp = painter.ctx().pixels_per_point().max(0.1);
    let largest = painter.ctx().input(|i| i.max_texture_side).max(1) as f32;
    let edge = |points: f32| (points * ppp).round().clamp(1.0, largest.min(8192.0)) as u32;
    let pixels = [edge(frame.width()), edge(frame.height())];
    let fonts_key = editor.font_files.render_key(held);
    editor.drawn.retain(|id, _| captions.iter().any(|c| &c.id == id));
    for c in captions.iter().filter(|c| c.enabled && c.start_us <= editor.playhead_us && editor.playhead_us < c.end_us) {
        let look = (&c.text, &c.font, c.size, &c.color, &c.stroke, c.stroke_width, format!("{:?}{:?}", c.align, c.position));
        let key = hashed((look, pixels, fonts_key));
        let drawn = editor.drawn.entry(c.id.clone()).or_default();
        if drawn.key != key {
            drawn.key = key;
            let scale = f64::from(fitted) * f64::from(ppp);
            drawn.picture = picture(c, &editor.font_files.fonts(held), pixels, scale).map(|placed| {
                let size = [placed.raster.width() as usize, placed.raster.height() as usize];
                let image = egui::ColorImage::from_rgba_unmultiplied(size, placed.raster.pixels());
                (painter.ctx().load_texture(format!("caption-{}", c.id), image, egui::TextureOptions::LINEAR), [placed.x, placed.y])
            });
        }
        if let Some((texture, [x, y])) = &drawn.picture {
            let at = Rect::from_min_size(frame.min + egui::vec2(*x as f32, *y as f32) / ppp, texture.size_vec2() / ppp);
            painter.image(texture.id(), at, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
    }
}

impl NodeCraftApp {
    /// Starts a font pick that was asked for and moves one along; a font read is added to the
    /// card, then set on the caption it was picked for.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn caption_font_pick(&mut self, editor: &mut TimelineEditor, ctx: &egui::Context, captions: &[Caption], commands: &mut Commands) {
        use crate::app::layer_fonts::{Picking, Polled};
        if let Some(caption) = editor.add_font.take()
            && editor.picking.is_none()
        {
            editor.picking = Some(Picking::start(caption));
            editor.picking_lineage = Some(self.session.document_lineage());
        }
        let Some(picking) = editor.picking.take() else { return };
        let lineage = editor.picking_lineage.take();
        if !lineage.as_ref().is_some_and(|lineage| self.session.is_current_document(lineage)) {
            self.notice = self.notices.warning("Another project opened; choose the font file again.");
            return;
        }
        match picking.poll(ctx) {
            Polled::Waiting(picking) => {
                editor.picking = Some(picking);
                editor.picking_lineage = lineage;
            }
            Polled::Cancelled => {}
            Polled::Failed(message) => self.notice = self.notices.error(message),
            Polled::Read(caption, bytes) => match nodecraft_engine::timeline_fonts::import(&mut self.session, editor.canvas, editor.node, &bytes) {
                Ok(name) => {
                    editor.font_files.forget_missing();
                    self.notice = None;
                    // A caption deleted while the file was read leaves the font on the card.
                    if let Some(id) = caption.filter(|id| captions.iter().any(|c| &c.id == id)) {
                        commands.push(update(editor, &id, json!({"font": name})));
                    }
                }
                Err(error) => self.notice = self.notices.error(error.message),
            },
        }
    }

    /// The browser has no font picker yet; fonts are added through `timeline.font_add`.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn caption_font_pick(&mut self, editor: &mut TimelineEditor, _: &egui::Context, _: &[Caption], _: &mut Commands) {
        editor.add_font = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caption(text: &str) -> Caption {
        serde_json::from_value(json!({"id": "c", "text": text, "start_us": 0, "end_us": 10, "size": 48, "stroke_width": 2, "align": "left"})).unwrap()
    }

    #[test]
    fn the_preview_is_the_render_made_small_without_the_characters_no_font_has() {
        let fonts = Fonts::default();
        let full = picture(&caption("Hello"), &fonts, [1280, 720], 1.0).unwrap();
        let half = picture(&caption("Hello"), &fonts, [640, 360], 0.5).unwrap();
        let centre = |p: &draw::PlacedCaption| (f64::from(p.x) + f64::from(p.raster.width()) / 2.0, f64::from(p.y) + f64::from(p.raster.height()) / 2.0);
        let (full, half) = (centre(&full), centre(&half));
        assert!((full.0 / 2.0 - half.0).abs() < 3.0 && (full.1 / 2.0 - half.1).abs() < 3.0, "{full:?} {half:?}");
        let ink = |p: Option<draw::PlacedCaption>| p.map_or(0, |p| p.raster.pixels().chunks(4).filter(|p| p[3] > 0).count());
        let plain = ink(picture(&caption("Hi"), &fonts, [640, 360], 0.5));
        assert_eq!(ink(picture(&caption("Hi \u{3053}"), &fonts, [640, 360], 0.5)), plain, "a space, not a box");
        assert_eq!(ink(picture(&caption("\u{3053}"), &fonts, [640, 360], 0.5)), 0);
    }
}
