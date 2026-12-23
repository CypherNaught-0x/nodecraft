//! The catalog in the browser build, unpacked from the copy `build.rs` turned into JSON and
//! compressed: 280 kB of text that takes 24.

use crate::Catalog;
use nodecraft_types::{Error, ErrorKind};
use std::io::Read as _;

pub(crate) fn builtin() -> Result<Catalog, Error> {
    let packed: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/catalog.json.z"));
    let mut text = String::new();
    flate2::read::ZlibDecoder::new(packed)
        .read_to_string(&mut text)
        .map_err(|error| Error::new(ErrorKind::Internal, format!("the built-in model catalog can't be unpacked: {error}")))?;
    let file: crate::File =
        serde_json::from_str(&text).map_err(|error| Error::new(ErrorKind::Internal, format!("the built-in model catalog can't be read: {error}")))?;
    Catalog::from_models(file.model)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_browser_gets_the_same_catalog() {
        let packed = super::builtin().unwrap();
        assert!(!packed.is_empty());
        assert_eq!(packed, crate::Catalog::builtin().unwrap());
    }
}
