//! Compress the catalog files for the browser build, since hosts cap the size of the `.wasm`.
//! `src/packed.rs` unpacks them. They go in as JSON, which the app reads anyway, so that the module
//! needs no TOML parser. Packed on every platform, so the native tests check the copy.

use std::collections::BTreeMap;
use std::io::{self, Write};

const CATALOG: &str = "../../assets/catalog";

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={CATALOG}");
    let mut files = std::fs::read_dir(CATALOG)?.map(|entry| Ok(entry?.path())).collect::<io::Result<Vec<_>>>()?;
    files.retain(|file| file.extension().is_some_and(|extension| extension == "toml"));
    files.sort();
    // Each file is a list of `[[model]]` tables; together they are one such list.
    let mut models = Vec::new();
    for file in files {
        println!("cargo:rerun-if-changed={}", file.display());
        let invalid = |why: &dyn std::fmt::Display| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {why}", file.display()));
        let mut tables: BTreeMap<String, Vec<serde_json::Value>> = toml::from_str(&std::fs::read_to_string(&file)?).map_err(|error| invalid(&error))?;
        models.append(tables.entry("model".into()).or_default());
        if let Some(other) = tables.into_iter().find(|(name, _)| name != "model") {
            return Err(invalid(&format!("only `[[model]]` tables belong here, not `{}`", other.0)));
        }
    }
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    packed.write_all(serde_json::json!({ "model": models }).to_string().as_bytes())?;
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or(io::ErrorKind::NotFound)?);
    std::fs::write(out.join("catalog.json.z"), packed.finish()?)
}
