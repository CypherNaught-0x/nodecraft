use super::*;
use crate::layers::{BUILTIN_FONT, FallbackFonts};
use skrifa::instance::LocationRef;
use std::sync::Arc;

static LATO: &[u8] = include_bytes!("../../../../../assets/fonts/Lato-Regular.ttf");

/// Lato drawing each `from` with the glyph it has for `to`, and with no other characters: a
/// font for a script Lato lacks, made from nothing but Lato.
pub(crate) fn lato_for(pairs: &[(char, char)]) -> Vec<u8> {
    let lato = FontRef::new(LATO).unwrap();
    let mut pairs: Vec<(u32, u32)> = pairs.iter().map(|(from, to)| (u32::from(*from), glyph(&lato, *to))).collect();
    pairs.sort_unstable();
    let mut cmap: Vec<u8> = [0u16, 1, 3, 10].iter().flat_map(|v| v.to_be_bytes()).collect();
    cmap.extend(12u32.to_be_bytes());
    cmap.extend([12u16, 0].iter().flat_map(|v| v.to_be_bytes()));
    cmap.extend([16 + 12 * pairs.len() as u32, 0, pairs.len() as u32].iter().flat_map(|v| v.to_be_bytes()));
    cmap.extend(pairs.iter().flat_map(|(c, g)| [*c, *c, *g]).flat_map(u32::to_be_bytes));
    let mut bytes = LATO.to_vec();
    let tables = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
    let record = (0..tables).map(|i| 12 + 16 * i).find(|at| &bytes[*at..*at + 4] == b"cmap").unwrap();
    let start = bytes.len() as u32;
    bytes[record + 8..record + 12].copy_from_slice(&start.to_be_bytes());
    bytes[record + 12..record + 16].copy_from_slice(&(cmap.len() as u32).to_be_bytes());
    bytes.extend(cmap);
    bytes
}

fn glyph(font: &FontRef<'_>, c: char) -> u32 {
    font.charmap().map(c).unwrap().to_u32()
}

/// Always offers this one font, whether or not it has the character.
pub(crate) struct Only(pub FallbackFont);
impl FallbackFonts for Only {
    fn find(&self, _: &str, _: &str) -> Option<FallbackFont> {
        Some(self.0.clone())
    }
}

pub(crate) fn only(name: &str, bytes: Vec<u8>) -> Fonts<'static> {
    Fonts::default().with_fallback(Some(Arc::new(Only(FallbackFont { name: name.into(), data: bytes.into(), index: 0 }))))
}

fn set(text: &str, tracking: f64) -> Setting<'_> {
    Setting { text, font: BUILTIN_FONT, size: 40.0, line_spacing: 1.0, tracking }
}

/// The Lato letters each line draws, left to right, from either font.
fn read(text: &str, fonts: &Fonts<'_>, letters: &str) -> Vec<String> {
    let lato = FontRef::new(LATO).unwrap();
    let names: HashMap<u32, char> = letters.chars().map(|c| (glyph(&lato, c), c)).collect();
    let laid = lay_out(&set(text, 0.0), fonts).unwrap();
    laid.lines
        .iter()
        .map(|line| {
            assert!(line.glyphs.windows(2).all(|pair| pair[0].x <= pair[1].x), "drawn left to right");
            line.glyphs.iter().map(|g| *names.get(&g.id).unwrap_or(&'?')).collect()
        })
        .collect()
}

#[test]
fn text_lato_has_is_laid_out_as_one_run_wherever_it_is_drawn() {
    let lato = FontRef::new(LATO).unwrap();
    for text in ["Hello, world! 123", "AV To Ty. fi ffl", "caf\u{e9} \u{416}\u{443}\u{43a} is \u{3b1}\u{3b2}", "  (12.5 %)  "] {
        for tracking in [0.0, 0.13] {
            let laid = lay_out(&set(text, tracking), &Fonts::default()).unwrap();
            // The line shaped whole, as text was before any other font could join in.
            let font = for_shaper(&lato).unwrap();
            let data = ShaperData::new(&font);
            let mut buffer = UnicodeBuffer::new();
            buffer.push_str(text);
            buffer.guess_segment_properties();
            let shaped = data.shaper(&font).build().shape(buffer, harfrust::ShapeOptions::new());
            let px = 40.0 / f64::from(lato.metrics(Size::new(40.0), LocationRef::default()).units_per_em);
            let (mut pen, mut expected) = (0.0, Vec::new());
            for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
                expected.push((0, info.glyph_id, pen + f64::from(pos.x_offset) * px));
                pen += f64::from(pos.x_advance) * px + tracking * 40.0;
            }
            let got: Vec<_> = laid.lines[0].glyphs.iter().map(|g| (g.face, g.id, g.x)).collect();
            assert_eq!(got, expected, "{text:?} at {tracking}");
            assert_eq!(laid.lines[0].width, pen - tracking * 40.0);
        }
    }
}

#[test]
fn text_runs_the_way_its_script_does() {
    // Hebrew letters drawn as A, B and C.
    let fonts = only("Hebrew", lato_for(&[('\u{5d0}', 'A'), ('\u{5d1}', 'B'), ('\u{5d2}', 'C')]));
    let letters = "ABCxy12 ()";
    assert_eq!(read("\u{5d0}\u{5d1}\u{5d2}", &fonts, letters), ["CBA"]);
    // A Hebrew word in an English line, with its number on the far side of it.
    assert_eq!(read("x \u{5d0}\u{5d1}\u{5d2} 12 y", &fonts, letters), ["x 12 CBA y"]);
    // A Hebrew line with English in it, brackets facing the right way.
    assert_eq!(read("\u{5d0} (xy) \u{5d1}", &fonts, letters), ["B (xy) A"]);
    // Each line for itself.
    assert_eq!(read("x \u{5d0}\u{5d1}\n\u{5d0}\u{5d1} x", &fonts, letters), ["x BA", "x BA"]);
    // Marks that force a direction work with any font.
    assert_eq!(read("\u{202e}ABC\u{202c}x", &Fonts::default(), "ABCx").concat().replace('?', ""), "CBAx");
}

#[test]
fn a_font_found_for_what_lato_lacks_draws_only_that() {
    let fonts = only("Kana", lato_for(&[('\u{3053}', 'A'), ('\u{3093}', 'B')]));
    let laid = lay_out(&set("x\u{3053}\u{3093}x", 0.0), &fonts).unwrap();
    assert_eq!(laid.lines[0].glyphs.iter().map(|g| g.face).collect::<Vec<_>>(), [0, 2, 2, 0]);
    let report = report("x\u{3053}\u{3093} \u{3053}", BUILTIN_FONT, &fonts).unwrap();
    assert_eq!(report, TextReport { missing: Vec::new(), fallback: vec!["Kana".into()] });
    // One the font offered lacks is a space, never its box, and is named once.
    let text = "x\u{3053}\u{4e00}\u{4e00}x";
    let laid = lay_out(&set(text, 0.0), &fonts).unwrap();
    assert!(laid.lines[0].glyphs.iter().all(|g| g.id != 0));
    assert_eq!(laid.lines[0].glyphs.len(), 5);
    assert_eq!(super::report(text, BUILTIN_FONT, &fonts).unwrap().missing, ["\u{4e00}"]);
    // A font that maps a character to an empty glyph, as colour emoji fonts do, doesn't have it.
    let empty = only("Empty", lato_for(&[('\u{1f600}', ' ')]));
    assert_eq!(super::report("\u{1f600}", BUILTIN_FONT, &empty).unwrap().missing, ["\u{1f600}"]);
}

/// `fonts` as one collection file, which computers keep many of their fonts in.
fn collection(fonts: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"ttcf\0\x01\0\0".to_vec();
    out.extend((fonts.len() as u32).to_be_bytes());
    let mut at = (12 + 4 * fonts.len()) as u32;
    let mut bodies = Vec::new();
    for font in fonts {
        out.extend(at.to_be_bytes());
        // Tables are found from the start of the file, not of their font.
        let mut font = font.clone();
        for table in 0..usize::from(u16::from_be_bytes([font[4], font[5]])) {
            let offset = 12 + 16 * table + 8;
            let from = u32::from_be_bytes(font[offset..offset + 4].try_into().unwrap());
            font[offset..offset + 4].copy_from_slice(&(from + at).to_be_bytes());
        }
        font.resize(font.len().next_multiple_of(4), 0);
        at += font.len() as u32;
        bodies.extend(font);
    }
    out.extend(bodies);
    out
}

/// The shaper is handed the same font of a collection as everything else reads.
#[test]
fn a_font_from_a_collection_is_shaped_as_itself() {
    let file = collection(&[lato_for(&[('\u{5d0}', 'C')]), lato_for(&[('\u{3053}', 'A'), ('\u{3093}', 'B')])]);
    let found = |index| Fonts::default().with_fallback(Some(Arc::new(Only(FallbackFont { name: "Kana".into(), data: file.clone().into(), index }))));
    assert_eq!(read("x\u{3053}\u{3093}x", &found(1), "ABCx"), ["xABx"]);
    assert_eq!(read("\u{5d0}", &found(0), "ABCx"), ["C"]);
    assert_eq!(report("\u{3053}", BUILTIN_FONT, &found(0)).unwrap().missing, ["\u{3053}"]);
}

#[test]
fn a_taller_font_makes_room_for_itself() {
    let mut tall = lato_for(&[('\u{3053}', 'A')]);
    // Half the units to the em: everything twice as large.
    let tables = u16::from_be_bytes([tall[4], tall[5]]) as usize;
    let head = (0..tables).map(|i| 12 + 16 * i).find(|at| &tall[*at..*at + 4] == b"head").unwrap();
    let em = u32::from_be_bytes(tall[head + 8..head + 12].try_into().unwrap()) as usize + 18;
    let half = u16::from_be_bytes([tall[em], tall[em + 1]]) / 2;
    tall[em..em + 2].copy_from_slice(&half.to_be_bytes());
    let fonts = only("Tall", tall);
    let (plain, mixed) = (lay_out(&set("x", 0.0), &fonts).unwrap(), lay_out(&set("x\u{3053}", 0.0), &fonts).unwrap());
    assert!((mixed.ascent - plain.ascent * 2.0).abs() < 0.01 && mixed.line_height > plain.line_height * 1.9, "{} {}", mixed.ascent, mixed.line_height);
}

#[test]
fn tracking_goes_between_characters_and_never_breaks_joined_letters() {
    let fonts = only("Arabic", lato_for(&[('\u{628}', 'A'), ('\u{62a}', 'B'), ('\u{3053}', 'A'), ('\u{3093}', 'B')]));
    let width = |text: &str, tracking| lay_out(&set(text, tracking), &fonts).unwrap().lines[0].width;
    assert_eq!(width("\u{628}\u{62a}", 0.5), width("\u{628}\u{62a}", 0.0), "Arabic letters stay joined");
    assert!((width("\u{3053}\u{3093}", 0.5) - width("\u{3053}\u{3093}", 0.0) - 20.0).abs() < 1e-9);
    // A letter and an accent Lato has no single glyph for are one character.
    assert!((width("x\u{301}x", 0.5) - width("x\u{301}x", 0.0) - 20.0).abs() < 1e-9);
}

#[test]
fn an_invisible_mark_the_shaper_does_not_know_takes_no_room() {
    let laid = |text: &str| lay_out(&set(text, 0.0), &Fonts::default()).unwrap();
    let (plain, marked) = (laid("xx"), laid("x\u{180f}x"));
    assert_eq!((marked.lines[0].width, marked.lines[0].glyphs.len()), (plain.lines[0].width, 2));
    assert_eq!((laid("\u{180f}").lines[0].width, laid("\u{180f}").lines[0].glyphs.len()), (0.0, 0));
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig { cases: 256, ..Default::default() })]
    /// Any text is laid out, in numbers that can be drawn, with a space for what no font has.
    #[test]
    fn any_text_is_laid_out_without_boxes(text in "(\\PC|[\u{590}-\u{6ff}\u{900}-\u{97f}\u{200b}-\u{202e}\u{fe00}-\u{fe0f}\u{0}-\u{20}]){0,40}", tracking in -0.5f64..1.0) {
        let fonts = only("Some", lato_for(&[('\u{5d0}', 'A'), ('\u{628}', 'B'), ('\u{915}', 'C'), ('\u{3053}', 'D')]));
        let laid = lay_out(&set(&text, tracking), &fonts).unwrap();
        proptest::prop_assert_eq!(laid.lines.len(), text.split('\n').count());
        proptest::prop_assert!(laid.ascent.is_finite() && laid.line_height.is_finite());
        for glyph in laid.lines.iter().flat_map(|line| &line.glyphs) {
            proptest::prop_assert!(glyph.x.is_finite() && glyph.y.is_finite());
            proptest::prop_assert!(glyph.id != 0, "a box in {:?}", text);
        }
    }
}

/// How far, in font units, the heaviest [`weighted`] glyph is moved and widened.
const HEAVIEST: i16 = 800;

/// [`lato_for`] `\u{3053}` as A, on a weight axis from `min` to `max` that starts at `min`. The
/// heaviest moves A and its advance right by [`HEAVIEST`], so the weight it is drawn at shows.
fn weighted(min: i32, max: i32) -> Vec<u8> {
    use skrifa::raw::TableProvider;
    use skrifa::raw::tables::glyf::Glyph as Outline;
    let bytes = lato_for(&[('\u{3053}', 'A')]);
    let font = FontRef::new(&bytes).unwrap();
    let id = GlyphId::new(glyph(&font, '\u{3053}'));
    let Some(Outline::Simple(outline)) = font.loca(None).unwrap().get_glyf(id, &font.glyf().unwrap()).unwrap() else { panic!("a simple glyph") };
    let points = outline.num_points();

    let words = |values: &[u16]| values.iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>();
    let mut fvar = words(&[1, 0, 16, 2, 1, 20, 0, 8]);
    fvar.extend(b"wght");
    fvar.extend([min, min, max].iter().flat_map(|v| (v << 16).to_be_bytes()));
    fvar.extend(words(&[0, 256]));

    // One tuple with its own peak at the heaviest, for every point and the four that hold the
    // metrics, of which the second is the advance.
    let moved: Vec<i16> = (0..points + 4).map(|n| if n < points || n == points + 1 { HEAVIEST } else { 0 }).collect();
    let mut deltas = vec![0u8];
    for run in moved.chunks(64) {
        deltas.push(0x40 | (run.len() - 1) as u8);
        deltas.extend(run.iter().flat_map(|v| v.to_be_bytes()));
    }
    deltas.extend(moved.chunks(64).map(|run| 0x80 | (run.len() - 1) as u8));
    let mut data = words(&[1, 10, deltas.len() as u16, 0xa000, 0x4000]);
    data.extend(deltas);
    data.resize(data.len().next_multiple_of(4), 0);
    let count = font.maxp().unwrap().num_glyphs();
    let start = 20 + 4 * (u32::from(count) + 1);
    let mut gvar = words(&[1, 0, 1, 0]);
    gvar.extend(start.to_be_bytes());
    gvar.extend(words(&[count, 1]));
    gvar.extend(start.to_be_bytes());
    gvar.extend((0..=u32::from(count)).flat_map(|n| if n > id.to_u32() { data.len() as u32 } else { 0 }.to_be_bytes()));
    gvar.extend(data);

    let mut tables: Vec<([u8; 4], Vec<u8>)> = vec![(*b"fvar", fvar), (*b"gvar", gvar)];
    for record in font.table_directory().table_records() {
        tables.push((record.tag().to_be_bytes(), font.table_data(record.tag()).unwrap().as_bytes().to_vec()));
    }
    tables.sort();
    let mut out = bytes[..4].to_vec();
    out.extend(words(&[tables.len() as u16, 0, 0, 0]));
    let mut at = 12 + 16 * tables.len();
    for (tag, table) in &tables {
        out.extend(tag);
        out.extend([0, at as u32, table.len() as u32].iter().flat_map(|v| v.to_be_bytes()));
        at += table.len().next_multiple_of(4);
    }
    for (_, table) in &tables {
        out.extend(table);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

/// Some fonts for Chinese, Japanese and Korean are one file for every weight, starting at Thin.
#[test]
fn a_borrowed_variable_font_is_drawn_at_its_regular_weight() {
    use vello_cpu::kurbo::Shape;
    // The width of the text as laid out, and where its ink starts.
    let drawn = |text: &str, font: &str, fonts: &Fonts<'_>| {
        let layer = serde_json::json!({"id": "t", "name": "t", "x": 0, "y": 0, "width": 100, "height": 50,
            "content": {"kind": "text", "text": text, "font": font, "size": 40.0, "color": "#000000"}});
        let layer = serde_json::from_value(layer).unwrap();
        let laid = lay_out(&Setting { font, ..set(text, 0.0) }, fonts).unwrap();
        (laid.lines[0].width, crate::layers::text::outline(&layer, fonts).unwrap().bounding_box().x0)
    };
    let px = 40.0 / f64::from(FontRef::new(LATO).unwrap().metrics(Size::new(40.0), LocationRef::default()).units_per_em);
    let plain = drawn("A", BUILTIN_FONT, &Fonts::default());
    // 400 where the axis has it, else the end nearest to it.
    for (min, max, share) in [(100, 900, 0.375), (500, 900, 0.0), (100, 300, 1.0)] {
        let got = drawn("\u{3053}", BUILTIN_FONT, &only("Kana", weighted(min, max)));
        let by = f64::from(HEAVIEST) * share * px;
        assert!((got.0 - plain.0 - by).abs() < 0.05 && (got.1 - plain.1 - by).abs() < 0.05, "{min} to {max}: {got:?}, {plain:?} moved by {by}");
    }
    // A font the project holds is drawn as its file declares it, as before.
    let bytes = weighted(100, 900);
    let mut held = Fonts::default();
    held.add("Kana", &bytes).unwrap();
    assert_eq!(drawn("\u{3053}", "Kana", &held), plain);
}
