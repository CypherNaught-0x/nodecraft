//! Lays out a line of text: which font draws each character, which way each
//! stretch runs, and where its glyphs go.
//!
//! A line is cut into stretches of one direction (`unicode-bidi`), then of one font and script,
//! and each is shaped by `harfrust` with the text around it as context, so Arabic letters join
//! and Indic syllables form even where the font changes. A character is drawn with the first of
//! these that has it: the font the text names, Lato, a [`FallbackFonts`] font already drawing
//! this text, another one it finds. One that none has is left as a space and named in
//! [`TextReport::missing`]; a box is never drawn in its place.
//!
//! A variable font found this way is drawn at its regular weight ([`regular`]): some, like Noto
//! Sans CJK, start at Thin. The font a text names is drawn as its file declares it.
use super::bad;
use super::fonts::{FallbackFont, Fonts};
use crate::image::ImageError;
use harfrust::{Direction, Script, ShaperData, ShaperInstance, UnicodeBuffer, script};
use skrifa::instance::{Location, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use std::collections::HashMap;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// What a text needs that its own font and Lato don't have.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextReport {
    /// The characters no font has, once each, in the text's order. They are drawn as spaces.
    pub missing: Vec<String>,
    /// The names of the fonts found for characters the text's font and Lato lack.
    pub fallback: Vec<String>,
}

pub(super) struct Glyph {
    /// Which of [`Laid::faces`] draws it.
    pub face: usize,
    pub id: u32,
    pub x: f64,
    pub y: f64,
}

pub(super) struct Line {
    pub glyphs: Vec<Glyph>,
    pub width: f64,
}

pub(super) struct Laid<'f> {
    pub lines: Vec<Line>,
    pub ascent: f64,
    pub line_height: f64,
    chosen: Chosen<'f>,
}

impl Laid<'_> {
    pub(super) fn faces(&self) -> Vec<Option<Face<'_>>> {
        self.chosen.faces()
    }
}

/// A font, and where on its axes it is drawn.
pub(super) struct Face<'a> {
    pub font: FontRef<'a>,
    pub at: Location,
}

/// How a text is set: its size in pixels, line height as a multiple of the font's own, and
/// tracking in ems.
pub(super) struct Setting<'a> {
    pub text: &'a str,
    pub font: &'a str,
    pub size: f64,
    pub line_spacing: f64,
    pub tracking: f64,
}

/// The fonts a text draws with, by number: the one it names, Lato, then those found for it.
struct Chosen<'f> {
    own: [FontRef<'f>; 2],
    found: Vec<FallbackFont>,
    missing: Vec<String>,
}

impl Chosen<'_> {
    fn face(&self, index: usize) -> Option<FontRef<'_>> {
        match self.own.get(index) {
            Some(font) => Some(font.clone()),
            None => self.found.get(index.checked_sub(self.own.len())?).and_then(FallbackFont::font),
        }
    }

    fn faces(&self) -> Vec<Option<Face<'_>>> {
        let own = self.own.iter().map(|font| Some(Face { font: font.clone(), at: Location::default() }));
        let found = self.found.iter().map(|found| {
            let font = found.font()?;
            Some(Face { at: regular(&font), font })
        });
        own.chain(found).collect()
    }
}

/// A stretch of a line drawn with one font, one script and in one direction.
struct Stretch {
    text: Range<usize>,
    face: usize,
    script: Option<Script>,
    rtl: bool,
    /// No font has it: a space stands in.
    missing: bool,
}

struct Chooser<'a, 'f> {
    fonts: &'a Fonts<'f>,
    text: &'a str,
    chosen: Chosen<'f>,
    /// The font found for each character looked up so far; None for one no font has.
    known: HashMap<String, Option<usize>>,
}

impl<'a, 'f> Chooser<'a, 'f> {
    fn new(text: &'a str, font: &str, fonts: &'a Fonts<'f>) -> Result<Self, ImageError> {
        let own = [fonts.resolve(font)?, fonts.resolve(super::BUILTIN_FONT)?];
        Ok(Self { fonts, text, chosen: Chosen { own, found: Vec::new(), missing: Vec::new() }, known: HashMap::new() })
    }

    /// The font that draws `cluster`, or None when none has it.
    fn face(&mut self, cluster: &str) -> Option<usize> {
        if let Some(known) = self.known.get(cluster) {
            return *known;
        }
        let own = self.chosen.own.iter().position(|font| covers(font, cluster));
        let face = own.or_else(|| {
            let offset = self.chosen.own.len();
            let held = self.chosen.found.iter().position(|found| found.font().is_some_and(|font| draws(&font, cluster)));
            if let Some(held) = held {
                return Some(held.saturating_add(offset));
            }
            let found = self.fonts.fallback()?.find(cluster, self.text)?;
            // Checked here too, so a wrong answer can't put a box or a blank in the picture.
            if !found.font().is_some_and(|font| draws(&font, cluster)) {
                return None;
            }
            self.chosen.found.push(found);
            Some(self.chosen.found.len().saturating_sub(1).saturating_add(offset))
        });
        if face.is_none() {
            self.chosen.missing.push(cluster.to_owned());
        }
        self.known.insert(cluster.to_owned(), face);
        face
    }

    /// The font for `cluster`, which is only space or invisible marks: `near`'s, or the first of
    /// the text's own fonts with a space.
    fn spaced(&self, near: Option<usize>, cluster: &str) -> usize {
        let has = |face: &usize| self.chosen.face(*face).is_some_and(|font| cluster.chars().all(invisible) || font.charmap().map(' ').is_some());
        near.into_iter().chain(0..self.chosen.own.len()).find(has).unwrap_or(0)
    }

    /// `line` cut into stretches, in the order they are drawn from left to right.
    fn stretches(&mut self, line: &str) -> Vec<Stretch> {
        if line.is_empty() {
            // `unicode-bidi` 0.3.18 indexes past an empty paragraph's end.
            return Vec::new();
        }
        let bidi = unicode_bidi::ParagraphBidiInfo::new(line, None);
        let (levels, runs) = bidi.visual_runs(0..line.len());
        let mut out = Vec::new();
        for run in runs {
            let rtl = levels.get(run.start).is_some_and(|level| level.is_rtl());
            let mut stretches = self.run(line, run, rtl);
            if rtl {
                stretches.reverse();
            }
            out.append(&mut stretches);
        }
        out
    }

    /// One run of a single direction, cut where the font or script changes, in reading order.
    fn run(&mut self, line: &str, run: Range<usize>, rtl: bool) -> Vec<Stretch> {
        let mut out: Vec<Stretch> = Vec::new();
        for (at, cluster) in line.get(run.clone()).unwrap_or_default().grapheme_indices(true) {
            let start = run.start.saturating_add(at);
            let text = start..start.saturating_add(cluster.len());
            let last = out.last_mut().filter(|last| !last.missing);
            // A space or an invisible mark belongs to the text it follows, if its font has one.
            let face = if cluster.chars().all(blank) { Some(self.spaced(last.as_ref().map(|last| last.face), cluster)) } else { self.face(cluster) };
            let script = script_of(cluster);
            let Some(face) = face else {
                out.push(Stretch { text, face: self.spaced(None, " "), script: None, rtl, missing: true });
                continue;
            };
            match last {
                Some(last) if last.face == face && together(last.script, script) => {
                    last.text.end = text.end;
                    last.script = last.script.or(script);
                }
                // Punctuation and digits take the script of the text they follow.
                last => {
                    let script = script.or(last.and_then(|last| last.script));
                    out.push(Stretch { text, face, script, rtl, missing: false });
                }
            }
        }
        out
    }
}

/// The ISO 15924 tag of the script `cluster` is written in, like `Arab`; None for characters
/// every script shares.
pub fn script_tag(cluster: &str) -> Option<[u8; 4]> {
    script_of(cluster).map(|script| script.tag().to_be_bytes())
}

/// The script `cluster` is written in; None for characters every script shares.
fn script_of(cluster: &str) -> Option<Script> {
    match cluster.as_bytes() {
        [byte] if byte.is_ascii_alphabetic() => return Some(script::LATIN),
        [_] => return None,
        _ => {}
    }
    let mut buffer = UnicodeBuffer::new();
    buffer.push_str(cluster);
    buffer.guess_segment_properties();
    Some(buffer.script()).filter(|s| ![script::COMMON, script::INHERITED, script::UNKNOWN].contains(s))
}

/// Whether text in these scripts is shaped as one stretch: the same one, or two of the simple
/// alphabets, which shape alike (and kern across the space between them).
fn together(a: Option<Script>, b: Option<Script>) -> bool {
    let simple = |s: Script| [script::LATIN, script::GREEK, script::CYRILLIC].contains(&s);
    match (a, b) {
        (Some(a), Some(b)) => a == b || (simple(a) && simple(b)),
        _ => true,
    }
}

/// Scripts whose letters join, which space between letters would break.
fn joined(script: Option<Script>) -> bool {
    const JOINED: [Script; 9] = [
        script::ARABIC,
        script::SYRIAC,
        script::MONGOLIAN,
        script::NKO,
        script::MANDAIC,
        script::MANICHAEAN,
        script::PHAGS_PA,
        script::ADLAM,
        script::HANIFI_ROHINGYA,
    ];
    script.is_some_and(|s| JOINED.contains(&s))
}

/// Characters that say how others are drawn and never draw anything themselves.
fn invisible(c: char) -> bool {
    matches!(
        u32::from(c),
        0xAD | 0x34F
            | 0x61C
            | 0x17B4..=0x17B5
            | 0x180B..=0x180F
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0xFE00..=0xFE0F
            | 0xFEFF
            | 0xFFF0..=0xFFF8
            | 0x1D173..=0x1D17A
            | 0xE0000..=0xE0FFF
    )
}

/// Characters that take up room or guide the shaper, but need no glyph. The Ogham space is a
/// visible stroke.
pub fn blank(c: char) -> bool {
    invisible(c) || (c.is_whitespace() && c != '\u{1680}')
}

/// Characters a font rightly draws as nothing: the empty braille cell and Hangul fillers.
fn blank_by_design(c: char) -> bool {
    matches!(u32::from(c), 0x2800 | 0x115F | 0x1160 | 0x3164 | 0xFFA0)
}

/// Whether `font` has every character of `cluster` that needs a glyph.
fn covers(font: &FontRef<'_>, cluster: &str) -> bool {
    let map = font.charmap();
    let mapped = |c| blank(c) || map.map(c).is_some_and(|glyph| glyph != GlyphId::NOTDEF);
    cluster.chars().all(mapped) || (composes(cluster) && shapes(font, cluster))
}

/// Whether shaping may draw `cluster` from characters other than its own: a letter and its
/// accent as one, or one accented letter as two.
fn composes(cluster: &str) -> bool {
    let mut chars = cluster.chars();
    match (chars.next().map(u32::from), chars.next()) {
        (Some(_), Some(_)) => true,
        (Some(only), None) => only < 0x3000 || (0xAC00..=0xD7A3).contains(&only),
        _ => false,
    }
}

/// `font` as the shaper takes it: `harfrust` is built on another version of the font crate than
/// `skrifa`, whose `FontRef` is a type of its own. Both read the same bytes, and the same font of
/// a collection.
fn for_shaper<'a>(font: &FontRef<'a>) -> Result<harfrust::FontRef<'a>, ImageError> {
    harfrust::FontRef::from_index(font.data().as_bytes(), font.ttc_index().unwrap_or(0)).map_err(|_| bad("font: its tables can't be read"))
}

fn shapes(font: &FontRef<'_>, cluster: &str) -> bool {
    let Ok(font) = for_shaper(font) else { return false };
    let data = ShaperData::new(&font);
    let mut buffer = UnicodeBuffer::new();
    buffer.push_str(cluster);
    buffer.guess_segment_properties();
    let shaped = data.shaper(&font).build().shape(buffer, harfrust::ShapeOptions::new());
    !shaped.is_empty() && shaped.glyph_infos().iter().all(|info| info.glyph_id != 0)
}

/// Notes whether an outline has anything in it.
#[derive(Default)]
struct Inked(bool);

impl OutlinePen for Inked {
    fn move_to(&mut self, _: f32, _: f32) {}
    fn line_to(&mut self, _: f32, _: f32) {
        self.0 = true;
    }
    fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {
        self.0 = true;
    }
    fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
        self.0 = true;
    }
    fn close(&mut self) {}
}

/// Where a font found for other characters is drawn: at its regular weight, or the nearest it
/// has, and at its default on every other axis. Nothing for a font without axes.
fn regular(font: &FontRef<'_>) -> Location {
    font.axes().location([("wght", 400.0)])
}

/// Whether `font`, at its [`regular`] weight, covers `cluster` with outlines that can be drawn. A colour emoji font maps
/// its characters to pictures, which this renderer has no use for.
pub(super) fn draws(font: &FontRef<'_>, cluster: &str) -> bool {
    let (map, outlines, at) = (font.charmap(), font.outline_glyphs(), regular(font));
    let inked = |c: char| {
        let Some(glyph) = map.map(c) else { return true };
        let mut pen = Inked::default();
        let drawn = outlines.get(glyph).is_some_and(|o| o.draw(DrawSettings::unhinted(Size::new(16.0), &at), &mut pen).is_ok());
        drawn && pen.0
    };
    covers(font, cluster) && cluster.chars().all(|c| blank(c) || blank_by_design(c) || inked(c))
}

/// The text's lines, without what ends them, and with tabs and other control characters as
/// spaces.
fn lines(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split('\n').map(|line| {
        let line = line.trim_end_matches('\r');
        line.chars().map(|c| if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') { ' ' } else { c }).collect()
    })
}

/// What `text` in `font` needs beyond that font and Lato, without shaping it.
pub(super) fn report(text: &str, font: &str, fonts: &Fonts<'_>) -> Result<TextReport, ImageError> {
    let mut chooser = Chooser::new(text, font, fonts)?;
    for line in lines(text) {
        // In reading order, so the first character missing is the first one named.
        for cluster in line.graphemes(true).filter(|cluster| !cluster.chars().all(blank)) {
            chooser.face(cluster);
        }
    }
    let Chosen { found, missing, .. } = chooser.chosen;
    let mut fallback: Vec<String> = Vec::new();
    for font in found {
        if !fallback.contains(&font.name) {
            fallback.push(font.name);
        }
    }
    Ok(TextReport { missing, fallback })
}

pub(super) fn lay_out<'f>(setting: &Setting<'_>, fonts: &Fonts<'f>) -> Result<Laid<'f>, ImageError> {
    let mut chooser = Chooser::new(setting.text, setting.font, fonts)?;
    let cut: Vec<(String, Vec<Stretch>)> = lines(setting.text)
        .map(|line| {
            let stretches = chooser.stretches(&line);
            (line, stretches)
        })
        .collect();
    let chosen = chooser.chosen;
    let faces = chosen.faces();
    let mut used = vec![false; faces.len()];
    if let Some(first) = used.first_mut() {
        *first = true;
    }
    for stretch in cut.iter().flat_map(|(_, stretches)| stretches) {
        if let Some(used) = used.get_mut(stretch.face) {
            *used = true;
        }
    }
    let size = Size::new(setting.size as f32);
    let metrics: Vec<_> = faces.iter().map(|face| face.as_ref().map(|face| face.font.metrics(size, &face.at))).collect();
    // What the shaper needs of each font that is used. A used font it can't read is an error, not
    // text left out.
    let shaped: Vec<_> = faces
        .iter()
        .zip(&used)
        .map(|(face, used)| face.as_ref().filter(|_| *used).map(|face| Ok((for_shaper(&face.font)?, face.at.coords()))).transpose())
        .collect::<Result<_, ImageError>>()?;
    let data: Vec<_> = shaped
        .iter()
        .map(|face| face.as_ref().map(|(font, at)| (font, ShaperData::new(font), ShaperInstance::from_coords(font, at.iter().copied()))))
        .collect();
    let shapers: Vec<_> = data.iter().map(|face| face.as_ref().map(|(font, data, instance)| data.shaper(font).instance(Some(instance)).build())).collect();

    // The named font sets the lines' height; another that reaches further makes room for itself.
    let (mut ascent, mut natural) = (0.0, 0.0);
    if let Some(Some(own)) = metrics.first() {
        ascent = f64::from(own.ascent);
        natural = f64::from(own.ascent - own.descent + own.leading);
        let mut depth = f64::from(-own.descent);
        for other in metrics.iter().zip(&used).skip(1).filter(|(_, used)| **used).filter_map(|(other, _)| other.as_ref()) {
            let (up, down) = (f64::from(other.ascent), f64::from(-other.descent));
            if up > ascent || down > depth {
                (ascent, depth) = (ascent.max(up), depth.max(down));
                natural = ascent + depth + f64::from(own.leading);
            }
        }
    }

    let gap = setting.tracking * setting.size;
    let mut out = Vec::new();
    for (line, stretches) in &cut {
        let mut glyphs = Vec::new();
        let (mut pen, mut trailing) = (0.0, 0.0);
        for stretch in stretches {
            let (Some(Some(shaper)), Some(Some(metrics))) = (shapers.get(stretch.face), metrics.get(stretch.face)) else { continue };
            let px = setting.size / f64::from(metrics.units_per_em.max(1));
            let mut buffer = UnicodeBuffer::new();
            if stretch.missing {
                buffer.push_str(" ");
            } else {
                buffer.push_str(line.get(stretch.text.clone()).unwrap_or_default());
                buffer.set_pre_context(line.get(..stretch.text.start).unwrap_or_default());
                buffer.set_post_context(line.get(stretch.text.end..).unwrap_or_default());
            }
            if let Some(script) = stretch.script {
                buffer.set_script(script);
            }
            buffer.set_direction(if stretch.rtl { Direction::RightToLeft } else { Direction::LeftToRight });
            buffer.guess_segment_properties();
            let shaped = shaper.shape(buffer, harfrust::ShapeOptions::new());
            let gap = if joined(stretch.script) { 0.0 } else { gap };
            let infos = shaped.glyph_infos();
            for (n, (info, pos)) in infos.iter().zip(shaped.glyph_positions()).enumerate() {
                // Every character that needs a glyph has one by now. What is left without is an
                // invisible mark the shaper doesn't know as one (U+180F): no box, and no room.
                let drawn = info.glyph_id != 0;
                if drawn {
                    glyphs.push(Glyph { face: stretch.face, id: info.glyph_id, x: pen + f64::from(pos.x_offset) * px, y: f64::from(pos.y_offset) * px });
                }
                // Tracking adds space between characters, not between the parts of one.
                let ends = infos.get(n.saturating_add(1)).is_none_or(|next| next.cluster != info.cluster);
                trailing = if ends { gap } else { 0.0 };
                pen += if drawn { f64::from(pos.x_advance) * px } else { 0.0 } + trailing;
            }
        }
        // Nor after the last one.
        let width = if glyphs.is_empty() { 0.0 } else { (pen - trailing).max(0.0) };
        out.push(Line { glyphs, width });
    }
    drop(shapers);
    drop(data);
    drop(shaped);
    drop(faces);
    Ok(Laid { lines: out, ascent, line_height: natural * setting.line_spacing, chosen })
}

#[cfg(test)]
pub(crate) mod tests;
