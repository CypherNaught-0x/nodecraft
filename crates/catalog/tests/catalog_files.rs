//! `cargo xtask catalog-check`: every file in `assets/catalog` parses, validates, merges without
//! duplicate ids and is embedded in the build (`BUILTIN`), and nothing embedded is missing. It
//! also warns about prices nobody has compared with their source for a while.
use nodecraft_catalog::{BUILTIN, Catalog, Date, PRICE_CHECK_DAYS};
use std::path::Path;

#[test]
fn catalog_files_are_valid_and_embedded() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/catalog");
    let mut files: Vec<_> =
        std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().path()).filter(|path| path.extension().is_some_and(|ext| ext == "toml")).collect();
    files.sort();
    let mut all = Catalog::default();
    for path in &files {
        let name = path.file_name().unwrap().to_str().unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        let catalog = Catalog::from_toml(&text).unwrap_or_else(|error| panic!("{name}: {}", error.message));
        println!("  {name}: {} models", catalog.len());
        all.merge(catalog).unwrap_or_else(|error| panic!("{name}: {}", error.message));
        let embedded = BUILTIN.iter().find(|(built, _)| *built == name);
        assert!(embedded.is_some(), "{name} is not embedded; add it to `BUILTIN` in crates/catalog/src/lib.rs");
        assert_eq!(embedded.map(|(_, built)| *built), Some(text.as_str()), "{name}");
    }
    for (built, _) in BUILTIN {
        assert!(files.iter().any(|path| path.file_name().and_then(|n| n.to_str()) == Some(built)), "`BUILTIN` lists {built}, which is not in assets/catalog");
    }
    assert_eq!(Catalog::builtin().unwrap().len(), all.len());
    // A reminder, never a failure: a build must not start failing because a date has passed.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let old = all.unchecked_prices(Date::from_unix_ms(u64::try_from(now.as_millis()).unwrap_or(u64::MAX)));
    for (model, days) in &old {
        let source = model.price_source.as_deref().unwrap_or_default();
        println!("warning: {}: price last checked {days} days ago; compare it with {source} and update `price_checked`", model.id);
    }
    if !old.is_empty() {
        println!("warning: {} prices were last checked more than {PRICE_CHECK_DAYS} days ago", old.len());
    }
    println!("catalog-check: ok ({} models in {} files)", all.len(), files.len());
}
