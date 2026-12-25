//! Browser build only: compress the bundled font, since hosts cap the size of the `.wasm`.
//! `src/layers/fonts.rs` unpacks it when a text layer first needs it.

use std::io::{self, Write};

const LATO: &str = "../../assets/fonts/Lato-Regular.ttf";

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={LATO}");
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("wasm32") {
        return Ok(());
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or(io::ErrorKind::NotFound)?);
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    packed.write_all(&std::fs::read(LATO)?)?;
    std::fs::write(out.join("lato.ttf.z"), packed.finish()?)
}
