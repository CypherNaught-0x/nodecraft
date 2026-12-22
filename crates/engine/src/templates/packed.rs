//! The bundled templates in the browser build, unpacked on first use from the copy `build.rs`
//! compressed: 460 kB of JSON that takes 70.

use std::io::Read as _;
use std::sync::LazyLock;

/// The length of the index, then the name and length of each file after it.
const CONTENTS: (usize, &[(&str, usize)]) = include!(concat!(env!("OUT_DIR"), "/templates.rs"));

/// Empty if it can't be unpacked, which reads as a damaged index.
static UNPACKED: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let packed: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/templates.z"));
    let mut bytes = Vec::new();
    match flate2::read::ZlibDecoder::new(packed).read_to_end(&mut bytes) {
        Ok(_) => bytes,
        Err(_) => Vec::new(),
    }
});

pub(super) fn index() -> &'static [u8] {
    UNPACKED.get(..CONTENTS.0).unwrap_or_default()
}

pub(super) fn count() -> usize {
    CONTENTS.1.len()
}

pub(super) fn file(wanted: &str) -> Option<&'static [u8]> {
    let mut start = CONTENTS.0;
    for (name, length) in CONTENTS.1 {
        let end = start.checked_add(*length)?;
        if *name == wanted {
            return UNPACKED.get(start..end);
        }
        start = end;
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_browser_gets_the_same_templates() {
        assert_eq!(super::index(), nodecraft_template_data::INDEX.as_bytes());
        assert_eq!(super::count(), nodecraft_template_data::FILES.len());
        for (name, bytes) in nodecraft_template_data::FILES {
            assert_eq!(super::file(name), Some(*bytes), "{name}");
        }
        assert_eq!(super::file("templates/none.ncraft"), None);
    }
}
