//! Compress the bundled templates for the browser build, since hosts cap the size of the `.wasm`.
//! `src/templates/packed.rs` unpacks them. Packed on every platform, so the native tests check the
//! copy.

use nodecraft_template_data::{FILES, INDEX};
use std::io::{self, Write};

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    packed.write_all(INDEX.as_bytes())?;
    // The index's length, then each file's name and length, in the order they are packed.
    let mut contents = format!("({}, &[", INDEX.len());
    for (name, bytes) in FILES {
        packed.write_all(bytes)?;
        contents.push_str(&format!("({name:?}, {}),", bytes.len()));
    }
    contents.push_str("])");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or(io::ErrorKind::NotFound)?);
    std::fs::write(out.join("templates.z"), packed.finish()?)?;
    std::fs::write(out.join("templates.rs"), contents)
}
