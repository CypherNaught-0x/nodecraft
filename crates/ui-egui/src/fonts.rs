//! The interface's fonts, one definition for the desktop and the browser: Geist and Geist Mono with
//! a weight axis, Inter for what they lack (Greek, Vietnamese, key signs), then egui's emoji fonts.
//!
//! `build.rs` packs them for the browser, where hosts cap the size of the `.wasm`. How the files are
//! made is in `docs/decisions/2026-12-22-geist-for-the-interface.md`.
//!
//! Only egui's two built-in families are ever bound. A weight is a variation of the text
//! ([`Role`](crate::type_roles::Role)), never a family of its own: egui panics on a family nobody
//! bound, and a context without our theme has bound none.

use std::sync::{Arc, OnceLock};

use egui::{FontData, FontDefinitions, FontFamily, FontTweak};

/// Each font's name and scale. The emoji fonts keep egui's own names and scales.
const FONTS: [(&str, f32); 5] = [("Geist", 1.0), ("GeistMono", 1.0), ("Inter", 1.0), ("NotoEmoji-Regular", 0.81), ("emoji-icon-font", 0.90)];
const PROPORTIONAL: &[&str] = &["Geist", "Inter", "NotoEmoji-Regular", "emoji-icon-font"];
const MONOSPACE: &[&str] = &["GeistMono", "Inter", "NotoEmoji-Regular", "emoji-icon-font"];

/// The fonts' bytes, in the order of [`FONTS`].
#[cfg(not(target_arch = "wasm32"))]
fn files() -> [Option<FontData>; 5] {
    // egui embeds the emoji fonts here already: take its copies.
    let mut egui = FontDefinitions::default().font_data;
    let mut emoji = |name: &str| egui.remove(name).map(Arc::unwrap_or_clone);
    [
        Some(FontData::from_static(include_bytes!("../assets/fonts/geist-lc.ttf"))),
        Some(FontData::from_static(include_bytes!("../assets/fonts/geistmono-lc.ttf"))),
        Some(FontData::from_static(include_bytes!("../assets/fonts/inter-fallback-450.ttf"))),
        emoji("NotoEmoji-Regular"),
        emoji("emoji-icon-font"),
    ]
}

/// The fonts' bytes, unpacked from the copies `build.rs` compressed.
#[cfg(target_arch = "wasm32")]
fn files() -> [Option<FontData>; 5] {
    const PACKED: [&[u8]; 5] = [
        include_bytes!(concat!(env!("OUT_DIR"), "/geist.ttf.z")),
        include_bytes!(concat!(env!("OUT_DIR"), "/geist-mono.ttf.z")),
        include_bytes!(concat!(env!("OUT_DIR"), "/inter.ttf.z")),
        include_bytes!(concat!(env!("OUT_DIR"), "/noto-emoji.ttf.z")),
        include_bytes!(concat!(env!("OUT_DIR"), "/emoji-icon.ttf.z")),
    ];
    PACKED.map(|packed| {
        let mut font = Vec::new();
        // The bytes are ours, so this can't fail; egui would panic on half a font.
        match std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(packed), &mut font) {
            Ok(_) => Some(FontData::from_owned(font)),
            Err(error) => {
                log::error!("a font can't be unpacked: {error}");
                None
            }
        }
    })
}

/// Every font the interface draws with.
pub fn definitions() -> FontDefinitions {
    static ONCE: OnceLock<FontDefinitions> = OnceLock::new();
    ONCE.get_or_init(|| bind(files())).clone()
}

fn bind(files: [Option<FontData>; 5]) -> FontDefinitions {
    let mut fonts = FontDefinitions::empty();
    for ((name, scale), data) in FONTS.into_iter().zip(files) {
        if let Some(data) = data {
            let data = data.tweak(FontTweak { scale, ..Default::default() });
            fonts.font_data.insert(name.to_owned(), Arc::new(data));
        }
    }
    for (family, names) in [(FontFamily::Proportional, PROPORTIONAL), (FontFamily::Monospace, MONOSPACE)] {
        // A font that is missing isn't named: egui panics on a name without its data.
        let names = names.iter().filter(|name| fonts.font_data.contains_key(**name)).map(|name| (*name).to_owned()).collect();
        fonts.families.insert(family, names);
    }
    fonts
}

/// Gives `ctx` the interface's fonts, once. They are in use from its next pass; whether they were
/// new to it, so the pass that asked can be drawn again.
pub(crate) fn install(ctx: &egui::Context) -> bool {
    let marker = egui::Id::new("nodecraft.fonts.installed");
    if ctx.data(|data| data.get_temp::<bool>(marker)).unwrap_or(false) {
        return false;
    }
    ctx.set_fonts(definitions());
    ctx.data_mut(|data| data.insert_temp(marker, true));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::FontId;

    /// Lays out one line with the interface's fonts.
    fn with_fonts<R>(run: impl FnOnce(&egui::Context) -> R) -> R {
        let ctx = egui::Context::default();
        assert!(install(&ctx) && !install(&ctx), "installed once");
        let mut run = Some(run);
        let mut result = None;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            if let Some(run) = run.take() {
                result = Some(run(ui.ctx()));
            }
        });
        output.textures_delta.clear();
        result.unwrap()
    }

    /// egui panics on a font it can't read, at the first letter drawn: every bundled file is read
    /// here, in both families, at each weight the roles use.
    #[test]
    fn every_bundled_font_is_read_and_bound() {
        let fonts = definitions();
        assert_eq!(fonts.font_data.len(), FONTS.len());
        assert!(
            fonts.families.len() == 2 && fonts.families.keys().all(|family| matches!(family, FontFamily::Proportional | FontFamily::Monospace)),
            "no named family"
        );
        for (family, names) in &fonts.families {
            for name in names {
                // Alone in the family, so nothing falls through to another font.
                let mut one = fonts.clone();
                one.families = [FontFamily::Proportional, FontFamily::Monospace].into_iter().map(|family| (family, vec![name.clone()])).collect();
                let ctx = egui::Context::default();
                ctx.set_fonts(one);
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    ui.label("Aa 1 ⌘ α \u{1f600}");
                });
                output.textures_delta.clear();
                assert!(!output.shapes.is_empty(), "{family:?} {name}");
            }
        }
    }

    /// The browser gets the emoji fonts egui has everywhere else, at egui's scales.
    #[test]
    fn the_emoji_fonts_are_eguis() {
        let (egui, ours) = (FontDefinitions::default(), definitions());
        for (name, packed) in [("NotoEmoji-Regular", epaint_default_fonts::NOTO_EMOJI_REGULAR), ("emoji-icon-font", epaint_default_fonts::EMOJI_ICON)] {
            assert!(ours.font_data[name].font == egui.font_data[name].font && ours.font_data[name].tweak == egui.font_data[name].tweak, "{name}");
            assert!(egui.font_data[name].font.as_ref() == packed, "{name}: `build.rs` packs the same");
        }
    }

    #[test]
    fn a_font_that_is_missing_is_not_named_in_a_family() {
        let fonts = bind([const { None }; 5]);
        assert!(fonts.font_data.is_empty() && fonts.families.values().all(Vec::is_empty));
    }

    /// Letters, digits and signs people see: ASCII, Latin, Cyrillic, Greek, Vietnamese, key signs.
    #[test]
    fn the_fonts_cover_what_the_interface_and_its_people_write() {
        // Without the soft hyphen, the Dutch digraphs and the Afrikaans letter that Unicode keeps only
        // for old files: people type them as two letters.
        let latin: String = (' '..='~').chain('\u{a1}'..='\u{17f}').filter(|c| !"\u{ad}\u{132}\u{133}\u{149}".contains(*c)).collect();
        let cyrillic: String = ('А'..='я').chain("ЁёІіЇїЄєҐґ".chars()).collect();
        let greek = "ΑΒΓΔΕΖΗΘΙΚΛΜΝΞΟΠΡΣΤΥΦΧΨΩαβγδεζηθικλμνξοπρςστυφχψωάέήίόύώ";
        let vietnamese = "ĂăÂâĐđÊêÔôƠơƯưạảấầẩẫậắằẳẵặẹẻẽếềểễệỉịọỏốồổỗộớờởỡợụủứừửữựỳỵỷỹ";
        let signs = "⌘⌥⇧⌃↵⌫←↑→↓↻↺…–—‘’“”•·×−≤≥≈∞€₴₽™";
        let missing = with_fonts(|ctx| {
            let mut missing = Vec::new();
            for font in [FontId::proportional(13.0), FontId::monospace(12.0)] {
                for text in [latin.as_str(), &cyrillic, greek, vietnamese, signs] {
                    missing.extend(text.chars().filter(|c| !ctx.fonts_mut(|fonts| fonts.has_glyph(&font, *c))).map(|c| (font.family.clone(), c)));
                }
            }
            missing
        });
        assert!(missing.is_empty(), "{missing:?}");
    }

    /// Every sign the shell's own strings use can be drawn, so none turns into a box.
    #[test]
    fn every_sign_in_the_shells_strings_can_be_drawn() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut signs = std::collections::BTreeMap::new();
        let mut stack = vec![root.join("src"), root.join("../../apps/nodecraft/src")];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
                if path.is_dir() {
                    if name != "tests" {
                        stack.push(path);
                    }
                    continue;
                }
                if !name.ends_with(".rs") || name == "tests.rs" || name.ends_with("_tests.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for line in crate::theme::non_test_code(&text).lines().filter(|line| !line.trim_start().starts_with("//")) {
                    let code = line.split(" // ").next().unwrap_or_default();
                    for sign in code.chars().filter(|c| !c.is_ascii()) {
                        signs.entry(sign).or_insert_with(|| path.display().to_string());
                    }
                }
            }
        }
        assert!(signs.len() > 10, "the strings were read: {signs:?}");
        let missing: Vec<_> =
            with_fonts(|ctx| signs.into_iter().filter(|(sign, _)| !ctx.fonts_mut(|fonts| fonts.has_glyph(&FontId::proportional(13.0), *sign))).collect());
        assert!(missing.is_empty(), "{missing:?}");
    }

    /// Prices, times and percentages keep their width as they count.
    #[test]
    fn digits_are_equally_wide_at_every_weight() {
        use crate::type_roles::Role;
        let widths: Vec<(Role, char, f32)> = with_fonts(|ctx| {
            let mut widths = Vec::new();
            for role in Role::ALL {
                for digit in '0'..='9' {
                    let mut job = egui::text::LayoutJob::default();
                    job.append(&digit.to_string().repeat(20), 0.0, role.format(egui::Color32::WHITE));
                    widths.push((role, digit, ctx.fonts_mut(|fonts| fonts.layout_job(job)).size().x));
                }
            }
            widths
        });
        for role in Role::ALL {
            let of: Vec<f32> = widths.iter().filter(|(at, _, _)| *at == role).map(|(_, _, width)| *width).collect();
            assert!(of.iter().all(|width| (width - of[0]).abs() < 0.01 && *width > 0.0), "{role:?}: {of:?}");
        }
    }

    /// A weight is a variation, never a family: egui panics when a named family isn't bound, and a
    /// bare context has none.
    #[test]
    fn no_font_family_is_named_anywhere() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut found = Vec::new();
        let mut stack = vec![root.join("src"), root.join("../../apps/nodecraft/src"), root.join("../../apps/nodecraft-web/src")];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    let needle = concat!("FontFamily", "::Name");
                    let text = std::fs::read_to_string(&path).unwrap();
                    found.extend(text.lines().enumerate().filter(|(_, line)| line.contains(needle)).map(|(n, _)| format!("{}:{}", path.display(), n + 1)));
                }
            }
        }
        assert!(found.is_empty(), "use a Role's weight instead: {found:#?}");
    }
}
