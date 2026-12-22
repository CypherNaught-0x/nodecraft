//! Browser build only: compress the interface's fonts, which would take 0.9 MB of the `.wasm` hosts cap
//! per file. `src/fonts.rs` unpacks them at startup. Every other target embeds them as they are.

use std::io::{self, Write};

const OURS: [(&str, &str); 3] =
    [("geist", "assets/fonts/geist-lc.ttf"), ("geist-mono", "assets/fonts/geistmono-lc.ttf"), ("inter", "assets/fonts/inter-fallback-450.ttf")];

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    for (_, path) in OURS {
        println!("cargo:rerun-if-changed={path}");
    }
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("wasm32") {
        return Ok(());
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or(io::ErrorKind::NotFound)?);
    let pack = |name: &str, font: &[u8]| {
        let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        packed.write_all(font)?;
        std::fs::write(out.join(format!("{name}.ttf.z")), packed.finish()?)
    };
    for (name, path) in OURS {
        pack(name, &std::fs::read(path)?)?;
    }
    pack("noto-emoji", epaint_default_fonts::NOTO_EMOJI_REGULAR)?;
    pack("emoji-icon", epaint_default_fonts::EMOJI_ICON)
}
