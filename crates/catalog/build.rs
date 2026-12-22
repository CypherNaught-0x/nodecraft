//! Compress the catalog files for the browser build, since hosts cap the size of the `.wasm`.
//! `src/packed.rs` unpacks them. Packed on every platform, so the native tests check the copy.

use std::io::{self, Write};

const CATALOG: &str = "../../assets/catalog";

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={CATALOG}");
    let mut files = std::fs::read_dir(CATALOG)?.map(|entry| Ok(entry?.path())).collect::<io::Result<Vec<_>>>()?;
    files.retain(|file| file.extension().is_some_and(|extension| extension == "toml"));
    files.sort();
    // Each file is a list of `[[model]]` tables, so one after the other they are one such file.
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    for file in files {
        println!("cargo:rerun-if-changed={}", file.display());
        packed.write_all(&std::fs::read(file)?)?;
        packed.write_all(b"\n")?;
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or(io::ErrorKind::NotFound)?);
    std::fs::write(out.join("catalog.toml.z"), packed.finish()?)
}
