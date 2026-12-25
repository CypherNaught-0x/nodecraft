//! Text layers: laid out by `shaping`, outlined with `skrifa`, in the layer's own box. Lines
//! break only at newlines; each line is aligned within the box's width, and the first line's top
//! sits at the box's top.
use super::{
    Align, Content, Layer, bad,
    fonts::{Fonts, guarded},
    shaping::{Setting, TextReport, lay_out, report},
};
use crate::image::ImageError;
use skrifa::MetadataProvider;
use skrifa::instance::Size;
use skrifa::outline::{DrawSettings, OutlinePen};
use vello_cpu::kurbo::BezPath;

struct Pen<'a> {
    path: &'a mut BezPath,
    x: f64,
    y: f64,
}

impl Pen<'_> {
    fn at(&self, x: f32, y: f32) -> (f64, f64) {
        (self.x + f64::from(x), self.y - f64::from(y))
    }
}

impl OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = self.at(x, y);
        self.path.move_to(p);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.at(x, y);
        self.path.line_to(p);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (c, p) = (self.at(cx0, cy0), self.at(x, y));
        self.path.quad_to(c, p);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (c0, c1, p) = (self.at(cx0, cy0), self.at(cx1, cy1), self.at(x, y));
        self.path.curve_to(c0, c1, p);
    }
    fn close(&mut self) {
        self.path.close_path();
    }
}

fn setting(layer: &Layer) -> Result<(Setting<'_>, Align), ImageError> {
    match &layer.content {
        Content::Text { text, font, size, line_spacing, tracking, align, .. } => {
            Ok((Setting { text, font, size: *size, line_spacing: *line_spacing, tracking: *tracking }, *align))
        }
        _ => Err(bad("text layer")),
    }
}

/// What a text layer needs beyond its own font and Lato: the characters no font here has, and
/// the fonts found for the rest. Empty for a layer that isn't text.
pub fn text_report(layer: &Layer, fonts: &Fonts<'_>) -> Result<TextReport, ImageError> {
    match &layer.content {
        Content::Text { text, font, .. } => string_report(text, font, fonts),
        _ => Ok(TextReport::default()),
    }
}

/// [`text_report`] for `text` in the font named `font`.
pub fn string_report(text: &str, font: &str, fonts: &Fonts<'_>) -> Result<TextReport, ImageError> {
    guarded(|| report(text, font, fonts))
}

/// The box a text layer's text needs, drawn with its font from `fonts`: its widest line, and its
/// lines' height.
pub fn text_size(layer: &Layer, fonts: &Fonts<'_>) -> Result<(f64, f64), ImageError> {
    let (setting, _) = setting(layer)?;
    let laid = guarded(|| lay_out(&setting, fonts))?;
    let width = laid.lines.iter().map(|l| l.width).fold(0.0, f64::max);
    let count = laid.lines.len().max(1) as f64;
    Ok((width.ceil().max(1.0), (laid.line_height * count).ceil().max(1.0)))
}

/// A text layer's glyph outlines, in its own box.
pub(super) fn outline(layer: &Layer, fonts: &Fonts<'_>) -> Result<BezPath, ImageError> {
    let (setting, align) = setting(layer)?;
    guarded(|| draw(layer, &setting, align, fonts))
}

fn draw(layer: &Layer, setting: &Setting<'_>, align: Align, fonts: &Fonts<'_>) -> Result<BezPath, ImageError> {
    let laid = lay_out(setting, fonts)?;
    let outlines: Vec<_> = laid.faces().into_iter().map(|face| face.map(|face| (face.font.outline_glyphs(), face.at))).collect();
    let size = Size::new(setting.size as f32);
    let mut path = BezPath::new();
    for (row, line) in laid.lines.iter().enumerate() {
        let left = match align {
            Align::Left => 0.0,
            Align::Center => (layer.width - line.width) / 2.0,
            Align::Right => layer.width - line.width,
        };
        let baseline = laid.ascent + laid.line_height * row as f64;
        // Glyph 0 is a font's box for a character it lacks, which is never drawn.
        for glyph in line.glyphs.iter().filter(|glyph| glyph.id != 0) {
            let Some((outlines, at)) = outlines.get(glyph.face).and_then(Option::as_ref) else { continue };
            let Some(outline) = outlines.get(skrifa::GlyphId::new(glyph.id)) else { continue };
            let mut pen = Pen { path: &mut path, x: left + glyph.x, y: baseline - glyph.y };
            // A glyph that won't draw is left out rather than failing the whole layer.
            let _ = outline.draw(DrawSettings::unhinted(size, at), &mut pen);
        }
    }
    Ok(path)
}
