//! egui's default fonts in the browser, unpacked from the copies `build.rs` compressed: they are
//! 1.4 MB, and hosts cap the size of the `.wasm`. `egui::FontDefinitions::default()` is empty there
//! (`default_fonts` is off for wasm), so the names, order and scales it has elsewhere are repeated
//! here; the test below notices when a new egui changes them.

use egui::{FontDefinitions, FontFamily};

/// Each font's name and scale, in the order [`install`] unpacks them.
const FONTS: [(&str, f32); 4] = [("Hack", 1.0), ("NotoEmoji-Regular", 0.81), ("Ubuntu-Light", 1.0), ("emoji-icon-font", 0.90)];
const MONOSPACE: &[&str] = &["Hack", "Ubuntu-Light", "NotoEmoji-Regular", "emoji-icon-font"];
const PROPORTIONAL: &[&str] = &["Ubuntu-Light", "NotoEmoji-Regular", "emoji-icon-font"];

/// Gives `ctx` the default fonts. Before the first frame: egui can't lay out text without any.
#[cfg(target_arch = "wasm32")]
pub(crate) fn install(ctx: &egui::Context) {
    const PACKED: [&[u8]; 4] = [
        include_bytes!(concat!(env!("OUT_DIR"), "/hack.ttf.z")),
        include_bytes!(concat!(env!("OUT_DIR"), "/noto-emoji.ttf.z")),
        include_bytes!(concat!(env!("OUT_DIR"), "/ubuntu-light.ttf.z")),
        include_bytes!(concat!(env!("OUT_DIR"), "/emoji-icon.ttf.z")),
    ];
    let mut unpacked = Vec::new();
    for ((name, _), packed) in FONTS.into_iter().zip(PACKED) {
        let mut font = Vec::new();
        // The bytes are ours, so this can't fail; egui would panic on half a font.
        match std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(packed), &mut font) {
            Ok(_) => unpacked.push((name, font)),
            Err(error) => log::error!("the {name} font can't be unpacked: {error}"),
        }
    }
    ctx.set_fonts(definitions(unpacked));
}

/// egui's default definitions, with the fonts in `unpacked`.
fn definitions(unpacked: Vec<(&str, Vec<u8>)>) -> FontDefinitions {
    let mut fonts = FontDefinitions::empty();
    for (name, font) in unpacked {
        let scale = FONTS.iter().find(|(known, _)| *known == name).map_or(1.0, |(_, scale)| *scale);
        let data = egui::FontData::from_owned(font).tweak(egui::FontTweak { scale, ..Default::default() });
        fonts.font_data.insert(name.to_owned(), std::sync::Arc::new(data));
    }
    for (family, names) in [(FontFamily::Monospace, MONOSPACE), (FontFamily::Proportional, PROPORTIONAL)] {
        let names = names.iter().filter(|name| fonts.font_data.contains_key(**name)).map(|name| (*name).to_owned()).collect();
        fonts.families.insert(family, names);
    }
    fonts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_browser_gets_the_fonts_egui_has_everywhere_else() {
        let default = FontDefinitions::default();
        let ours = definitions(FONTS.iter().map(|(name, _)| (*name, default.font_data[*name].font.to_vec())).collect());
        assert_eq!(ours.families, default.families);
        assert_eq!(ours.font_data, default.font_data);
        // `build.rs` packs the fonts of its own copy of the crate egui takes them from.
        let packed = [
            epaint_default_fonts::HACK_REGULAR,
            epaint_default_fonts::NOTO_EMOJI_REGULAR,
            epaint_default_fonts::UBUNTU_LIGHT,
            epaint_default_fonts::EMOJI_ICON,
        ];
        for ((name, _), bytes) in FONTS.iter().zip(packed) {
            assert!(default.font_data[*name].font.as_ref() == bytes, "{name}");
        }
    }

    #[test]
    fn a_font_that_is_missing_is_not_named_in_a_family() {
        let fonts = definitions(Vec::new());
        assert_eq!(fonts, FontDefinitions::empty());
    }
}
