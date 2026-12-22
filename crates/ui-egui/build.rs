//! Browser build only: compress egui's default fonts, 1.4 MB of the `.wasm` hosts cap per file.
//! `src/web_fonts.rs` unpacks them at startup. Every other target embeds them as egui does.

use std::io::{self, Write};

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("wasm32") {
        return Ok(());
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or(io::ErrorKind::NotFound)?);
    for (name, font) in [
        ("hack", epaint_default_fonts::HACK_REGULAR),
        ("noto-emoji", epaint_default_fonts::NOTO_EMOJI_REGULAR),
        ("ubuntu-light", epaint_default_fonts::UBUNTU_LIGHT),
        ("emoji-icon", epaint_default_fonts::EMOJI_ICON),
    ] {
        let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        packed.write_all(font)?;
        std::fs::write(out.join(format!("{name}.ttf.z")), packed.finish()?)?;
    }
    Ok(())
}
