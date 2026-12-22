//! This computer's own fonts, for characters a card's fonts and Lato lack. The desktop app and
//! the CLI turn them on at start ([`enable`]); tests, and the browser, which can't read them,
//! leave them off. Text Lato or a card's own font covers draws the same on every computer; what
//! falls to these fonts may not, so every place that draws text names the font it borrowed
//! (`docs/decisions/2026-12-22-text-falls-back-to-system-fonts.md`).
//!
//! The answer for a character is a font known to be good for its script, by name, then any
//! other installed font that has it, always in the same order.
use nodecraft_actions::layers::FallbackFonts;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Lets text draw with this computer's fonts, or stops it. `NODECRAFT_SYSTEM_FONTS=0` keeps
/// them off. The first text that needs one lists them, unless [`warm`] did.
pub fn enable(on: bool) {
    let refused = std::env::var("NODECRAFT_SYSTEM_FONTS").is_ok_and(|value| value == "0");
    ENABLED.store(on && !refused, Ordering::Release);
}

/// Lists this computer's fonts on a thread of their own, so a frame that draws the first text
/// that needs one rarely waits. Does nothing while they are off.
pub fn warm() {
    #[cfg(not(target_arch = "wasm32"))]
    if ENABLED.load(Ordering::Acquire) {
        // Without a thread the first text that needs them lists them itself.
        let _ = std::thread::Builder::new().name("nodecraft-fonts".into()).spawn(|| native::shared().warm());
    }
}

/// The fonts a render may fall back to; None where they are off or can't be read.
pub fn fallback() -> Option<Arc<dyn FallbackFonts>> {
    #[cfg(not(target_arch = "wasm32"))]
    if ENABLED.load(Ordering::Acquire) {
        return Some(native::shared());
    }
    None
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use fontdb::{Database, FaceInfo, ID, Source, Style};
    use nodecraft_actions::layers::{FallbackFont, FallbackFonts, font_characters, font_draws, needs_no_glyph, script_tag};
    use std::collections::HashMap;
    use std::io::Read;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, OnceLock, PoisonError};

    /// Largest font file used. The largest that ship with a system, for Chinese and Japanese,
    /// are under 100 MiB.
    const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;
    /// Font files kept in memory for the next render.
    const MAX_KEPT_BYTES: usize = 192 * 1024 * 1024;
    /// Characters whose font is remembered.
    const MAX_KNOWN: usize = 8192;
    /// Fonts that have a character but don't draw it: Apple's and Adobe's stand-ins.
    const EXCLUDED: [&str; 3] = ["LastResort", "Adobe Blank", "Adobe NotDef"];
    /// Tried for characters of any script: symbols, arrows, mathematics.
    const GENERAL: [&str; 9] = [
        "Apple Symbols",
        "Segoe UI",
        "Segoe UI Symbol",
        "Cambria Math",
        "Noto Sans",
        "Noto Sans Symbols",
        "Noto Sans Symbols 2",
        "DejaVu Sans",
        "Arial Unicode MS",
    ];

    pub(super) fn shared() -> Arc<SystemFonts> {
        static SHARED: OnceLock<Arc<SystemFonts>> = OnceLock::new();
        Arc::clone(SHARED.get_or_init(Default::default))
    }

    #[derive(Default)]
    pub(super) struct SystemFonts {
        listed: OnceLock<Listed>,
        kept: Mutex<Kept>,
    }

    /// The installed fonts, best first where names tie.
    struct Listed {
        db: Database,
        order: Vec<ID>,
        by_name: HashMap<String, Vec<ID>>,
        /// The characters each font maps, so asking for one reads only the fonts that have it.
        characters: HashMap<ID, Vec<(u32, u32)>>,
    }

    #[derive(Default)]
    struct Kept {
        /// The font for each character asked about, by the character and its language.
        known: HashMap<(String, &'static str), Option<ID>>,
        /// Files read, least recently used first.
        files: Vec<(PathBuf, Arc<[u8]>)>,
    }

    impl Listed {
        fn new(db: Database) -> Self {
            let mut faces: Vec<&FaceInfo> = db.faces().filter(|face| !excluded(face)).collect();
            // An upright regular weight first, then a fixed order whatever the disk listed first,
            // with the fonts a system keeps for itself, named with a dot, last.
            faces.sort_by_cached_key(|face| {
                let name = family(face);
                (style(face), name.starts_with('.'), name.to_owned(), path(face).map(Path::to_owned), face.index)
            });
            let order: Vec<ID> = faces.iter().map(|face| face.id).collect();
            let mut by_name: HashMap<String, Vec<ID>> = HashMap::new();
            for face in faces {
                for (name, _) in &face.families {
                    let ids = by_name.entry(name.to_lowercase()).or_default();
                    if !ids.contains(&face.id) {
                        ids.push(face.id);
                    }
                }
            }
            let characters = order.iter().filter_map(|id| Some((*id, db.with_face_data(*id, font_characters)?))).collect();
            Self { db, order, by_name, characters }
        }

        /// Whether `id` maps `c`, or `c` is one of the marks that need no glyph.
        fn has(&self, id: ID, c: char) -> bool {
            let at = u32::from(c);
            let within = |ranges: &Vec<(u32, u32)>| {
                let after = ranges.partition_point(|(start, _)| *start <= at);
                after.checked_sub(1).and_then(|n| ranges.get(n)).is_some_and(|(_, end)| at <= *end)
            };
            needs_no_glyph(c) || self.characters.get(&id).is_some_and(within)
        }

        /// The first font that draws `cluster`: one named for its language, then any.
        fn find(&self, cluster: &str, language: &'static str) -> Option<ID> {
            let draws = |id: &&ID| {
                cluster.chars().all(|c| self.has(**id, c)) && self.db.with_face_data(**id, |data, index| font_draws(data, index, cluster)).unwrap_or(false)
            };
            let named = preferred(language).iter().chain(&GENERAL).filter_map(|name| self.by_name.get(&name.to_lowercase())).flatten();
            named.into_iter().find(draws).or_else(|| self.order.iter().find(draws)).copied()
        }
    }

    fn excluded(face: &FaceInfo) -> bool {
        face.families.iter().any(|(name, _)| EXCLUDED.iter().any(|out| name.trim_start_matches('.').starts_with(out)))
            || path(face).and_then(|path| std::fs::metadata(path).ok()).is_none_or(|meta| !meta.is_file() || meta.len() > MAX_FILE_BYTES)
    }

    fn path(face: &FaceInfo) -> Option<&Path> {
        match &face.source {
            Source::File(path) | Source::SharedFile(path, _) => Some(path),
            Source::Binary(_) => None,
        }
    }

    fn family(face: &FaceInfo) -> &str {
        face.families.first().map_or("", |(name, _)| name)
    }

    /// How far a face is from upright, normal width and regular weight.
    fn style(face: &FaceInfo) -> (bool, bool, u16) {
        (face.style != Style::Normal, face.stretch != fontdb::Stretch::Normal, face.weight.0.abs_diff(400))
    }

    impl SystemFonts {
        pub(super) fn warm(&self) {
            self.listed();
        }

        fn listed(&self) -> &Listed {
            self.listed.get_or_init(|| {
                // A damaged font must not take the app down; without fonts, text says what it lacks.
                let load = || {
                    let mut db = Database::new();
                    db.load_system_fonts();
                    db
                };
                Listed::new(catch_unwind(AssertUnwindSafe(load)).unwrap_or_default())
            })
        }

        #[cfg(test)]
        pub(super) fn of(db: Database) -> Self {
            let fonts = Self::default();
            let _ = fonts.listed.set(Listed::new(db));
            fonts
        }

        /// The whole of a font file, from memory when it was used lately.
        fn read(&self, path: &Path) -> Option<Arc<[u8]>> {
            let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(at) = kept.files.iter().position(|(held, _)| held == path) {
                let file = kept.files.remove(at);
                let bytes = Arc::clone(&file.1);
                kept.files.push(file);
                return Some(bytes);
            }
            let mut bytes = Vec::new();
            std::fs::File::open(path).ok()?.take(MAX_FILE_BYTES.saturating_add(1)).read_to_end(&mut bytes).ok()?;
            if u64::try_from(bytes.len()).ok()? > MAX_FILE_BYTES {
                return None;
            }
            let bytes: Arc<[u8]> = bytes.into();
            kept.files.push((path.to_owned(), Arc::clone(&bytes)));
            while kept.files.len() > 1 && kept.files.iter().map(|(_, bytes)| bytes.len()).sum::<usize>() > MAX_KEPT_BYTES {
                kept.files.remove(0);
            }
            Some(bytes)
        }
    }

    impl FallbackFonts for SystemFonts {
        fn find(&self, cluster: &str, text: &str) -> Option<FallbackFont> {
            // What a private character means is up to the font it was typed for.
            if cluster.chars().any(|c| matches!(u32::from(c), 0xE000..=0xF8FF | 0xF_0000..)) {
                return None;
            }
            let language = language(cluster, text);
            let listed = self.listed();
            let asked = (cluster.to_owned(), language);
            let known = self.kept.lock().unwrap_or_else(PoisonError::into_inner).known.get(&asked).copied();
            let id = known.unwrap_or_else(|| {
                let id = listed.find(cluster, language);
                let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
                if kept.known.len() >= MAX_KNOWN {
                    kept.known.clear();
                }
                kept.known.insert(asked, id);
                id
            })?;
            let face = listed.db.face(id)?;
            let name = family(face).trim_start_matches('.').to_owned();
            Some(FallbackFont { name, data: self.read(path(face)?)?, index: face.index })
        }
    }

    /// The script `cluster` is drawn for, as its ISO 15924 tag. Han characters, and the
    /// punctuation East Asian scripts share, look different by language: Japanese where the
    /// text has kana, Korean where it has hangul, traditional Chinese where it has bopomofo,
    /// simplified Chinese otherwise.
    pub(super) fn language(cluster: &str, text: &str) -> &'static str {
        let own = script_tag(cluster);
        let known = |tag: &[u8]| SCRIPTS.iter().find(|(script, _)| script.as_bytes() == tag).map(|(script, _)| *script);
        match own.as_ref().map(|tag| &tag[..]) {
            Some(b"Kana") => "Hira",
            Some(b"Hani") | None => {
                let mut han = false;
                for c in text.chars() {
                    match script_tag(c.encode_utf8(&mut [0; 4])).as_ref() {
                        Some(b"Hira" | b"Kana") => return "Hira",
                        Some(b"Hang") => return "Hang",
                        Some(b"Bopo") => return "Bopo",
                        Some(b"Hani") => han = true,
                        _ => {}
                    }
                }
                if han { "Hani" } else { "" }
            }
            Some(tag) => known(tag).unwrap_or(""),
        }
    }

    fn preferred(language: &str) -> &'static [&'static str] {
        SCRIPTS.iter().find(|(script, _)| *script == language).map_or(&[], |(_, names)| names)
    }

    /// Fonts made for each script on macOS, Windows and Linux, the plainest first. A script not
    /// here, or with none of these installed, takes any font that has it.
    const SCRIPTS: &[(&str, &[&str])] = &[
        ("Arab", &["Geeza Pro", "SF Arabic", "Segoe UI", "Noto Sans Arabic", "Noto Naskh Arabic", "Arial", "DejaVu Sans"]),
        ("Hebr", &["Arial Hebrew", "SF Hebrew", "Segoe UI", "Noto Sans Hebrew", "Arial", "DejaVu Sans"]),
        ("Deva", &["Kohinoor Devanagari", "Devanagari Sangam MN", "Nirmala UI", "Noto Sans Devanagari", "Mangal", "Lohit Devanagari"]),
        ("Beng", &["Kohinoor Bangla", "Bangla Sangam MN", "Nirmala UI", "Noto Sans Bengali", "Vrinda", "Lohit Bengali"]),
        ("Gujr", &["Kohinoor Gujarati", "Gujarati Sangam MN", "Nirmala UI", "Noto Sans Gujarati", "Shruti", "Lohit Gujarati"]),
        ("Guru", &["Gurmukhi Sangam MN", "Gurmukhi MN", "Nirmala UI", "Noto Sans Gurmukhi", "Raavi", "Lohit Gurmukhi"]),
        ("Orya", &["Noto Sans Oriya", "Oriya Sangam MN", "Nirmala UI", "Kalinga", "Lohit Odia"]),
        ("Taml", &["Tamil Sangam MN", "Nirmala UI", "Noto Sans Tamil", "Latha", "Lohit Tamil"]),
        ("Telu", &["Kohinoor Telugu", "Telugu Sangam MN", "Nirmala UI", "Noto Sans Telugu", "Gautami", "Lohit Telugu"]),
        ("Knda", &["Noto Sans Kannada", "Kannada Sangam MN", "Nirmala UI", "Tunga", "Lohit Kannada"]),
        ("Mlym", &["Malayalam Sangam MN", "Nirmala UI", "Noto Sans Malayalam", "Kartika", "Lohit Malayalam"]),
        ("Sinh", &["Sinhala Sangam MN", "Nirmala UI", "Noto Sans Sinhala", "Iskoola Pota"]),
        ("Thai", &["Thonburi", "Leelawadee UI", "Noto Sans Thai", "Tahoma"]),
        ("Laoo", &["Lao Sangam MN", "Leelawadee UI", "Noto Sans Lao"]),
        ("Khmr", &["Khmer Sangam MN", "Leelawadee UI", "Noto Sans Khmer"]),
        ("Mymr", &["Noto Sans Myanmar", "Myanmar Sangam MN", "Myanmar Text"]),
        ("Tibt", &["Kailasa", "Microsoft Himalaya", "Noto Serif Tibetan"]),
        ("Ethi", &["Kefa", "Ebrima", "Noto Sans Ethiopic"]),
        ("Geor", &["Segoe UI", "Noto Sans Georgian", "Arial Unicode MS", "DejaVu Sans"]),
        ("Armn", &["Noto Sans Armenian", "Mshtakan", "Segoe UI", "DejaVu Sans"]),
        (
            "Hira",
            &[
                "Hiragino Sans",
                "Hiragino Kaku Gothic ProN",
                "Yu Gothic",
                "Meiryo",
                "MS Gothic",
                "Noto Sans CJK JP",
                "Noto Sans JP",
                "Source Han Sans JP",
                "IPAexGothic",
                "IPAGothic",
                "TakaoGothic",
                "VL Gothic",
            ],
        ),
        ("Hang", &["Apple SD Gothic Neo", "Malgun Gothic", "Noto Sans CJK KR", "Noto Sans KR", "Source Han Sans KR", "NanumGothic", "UnDotum"]),
        (
            "Hani",
            &[
                "PingFang SC",
                "Hiragino Sans GB",
                "Microsoft YaHei",
                "Noto Sans CJK SC",
                "Noto Sans SC",
                "Source Han Sans SC",
                "WenQuanYi Micro Hei",
                "WenQuanYi Zen Hei",
                "Droid Sans Fallback",
            ],
        ),
        ("Bopo", &["PingFang TC", "Microsoft JhengHei", "Noto Sans CJK TC", "Noto Sans TC", "Source Han Sans TC", "Heiti TC"]),
    ];

    #[cfg(test)]
    mod tests;
}
