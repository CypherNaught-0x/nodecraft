//! Text stored inside PNG files: reading the few keywords a caller asks for, and adding one chunk
//! while a file is copied. Every length, checksum and compressed stream is hostile input: the
//! walk reads headers and seeks over bodies, and nothing is allocated beyond the caller's cap.
use crate::MediaError;
use std::io::{self, Read, Seek, SeekFrom, Write};

const SIGNATURE: [u8; 8] = *b"\x89PNG\r\n\x1a\n";
/// The signature and the whole header chunk (length, type, 13 bytes, checksum), after which a
/// text chunk may stand.
const HEAD: usize = 33;
/// At most this many chunks are walked. Real files have a handful before the image data.
const MAX_CHUNKS: usize = 256;
/// The longest keyword the format allows.
const MAX_KEYWORD: usize = 79;
/// The most entries one read returns, whatever the caller asks for.
const MAX_WANTED: usize = 16;

/// One text found under a keyword the caller asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PngText {
    pub keyword: String,
    /// The text, or why it can't be used (too large, damaged).
    pub text: Result<String, MediaError>,
}

/// Whether the file starts like a PNG.
pub fn is_png(input: &mut (impl Read + Seek)) -> bool {
    input.seek(SeekFrom::Start(0)).is_ok() && array::<8>(input) == Some(SIGNATURE)
}

/// The texts stored in a PNG under `wanted` keywords, each at most `max_text` bytes. Only chunks
/// before the image data are read, where NodeCraft and ComfyUI both put them; the first chunk
/// with a keyword wins. Bytes that aren't a PNG hold none. A chunk that can't be used is
/// reported in its entry, so one damaged text doesn't hide another.
pub fn png_texts(input: &mut (impl Read + Seek), wanted: &[&str], max_text: usize) -> Result<Vec<PngText>, MediaError> {
    let mut found: Vec<PngText> = Vec::new();
    if !is_png(input) {
        return Ok(found);
    }
    // Everything kept together stays under the cap too, so many keywords can't multiply it.
    let mut left = max_text;
    for _ in 0..MAX_CHUNKS {
        let Some([l0, l1, l2, l3, t0, t1, t2, t3]) = array::<8>(input) else { return Err(damaged()) };
        let kind = [t0, t1, t2, t3];
        let len = u32::from_be_bytes([l0, l1, l2, l3]);
        if len > i32::MAX as u32 {
            return Err(damaged());
        }
        let mut seen = 0;
        match &kind {
            b"IDAT" | b"IEND" => return Ok(found),
            b"tEXt" | b"zTXt" | b"iTXt" => {
                let mut prefix = Vec::with_capacity(MAX_KEYWORD + 1);
                (&mut *input).take(u64::from(len).min(MAX_KEYWORD as u64 + 1)).read_to_end(&mut prefix).map_err(|_| damaged())?;
                seen = prefix.len();
                let keyword = prefix.iter().position(|b| *b == 0).and_then(|end| prefix.get(..end)).map(latin1);
                if let Some(keyword) = keyword
                    && wanted.contains(&keyword.as_str())
                    && found.len() < MAX_WANTED
                    && !found.iter().any(|t| t.keyword == keyword)
                {
                    let text = if len as usize > left.saturating_add(MAX_KEYWORD + 256) {
                        Err(MediaError::TooLarge { size: u64::from(len), limit: left as u64 })
                    } else {
                        let rest = u64::from(len).saturating_sub(seen as u64);
                        let mut body = prefix;
                        (&mut *input).take(rest).read_to_end(&mut body).map_err(|_| damaged())?;
                        seen = body.len();
                        if seen != len as usize {
                            return Err(damaged());
                        }
                        let Some(stored) = array::<4>(input) else { return Err(damaged()) };
                        input.seek(SeekFrom::Current(-4)).map_err(|_| damaged())?;
                        if crc(&kind, &body) == u32::from_be_bytes(stored) { decode(&kind, &body, keyword.len(), left) } else { Err(damaged()) }
                    };
                    left = left.saturating_sub(text.as_ref().map_or(0, String::len));
                    found.push(PngText { keyword, text });
                }
            }
            _ => {}
        }
        // The rest of the body, and its checksum.
        let rest = i64::from(len).checked_sub(i64::try_from(seen).map_err(|_| damaged())?).and_then(|n| n.checked_add(4)).ok_or_else(damaged)?;
        input.seek(SeekFrom::Current(rest)).map_err(|_| damaged())?;
    }
    Ok(found)
}

/// The text of a chunk body whose keyword is `keyword` bytes long.
fn decode(kind: &[u8; 4], body: &[u8], keyword: usize, max: usize) -> Result<String, MediaError> {
    let after = body.get(keyword.saturating_add(1)..).ok_or_else(damaged)?;
    let too_large = |size: usize| MediaError::TooLarge { size: size as u64, limit: max as u64 };
    let text = match kind {
        b"tEXt" => latin1(after),
        b"zTXt" => match after.split_first() {
            Some((0, packed)) => latin1(&inflate(packed, max)?),
            _ => return Err(damaged()),
        },
        _ => {
            let [packed, method, rest @ ..] = after else { return Err(damaged()) };
            // The language tag and the translated keyword, both ended by a zero byte.
            let mut parts = rest.splitn(3, |b| *b == 0);
            let (Some(_), Some(_), Some(text)) = (parts.next(), parts.next(), parts.next()) else { return Err(damaged()) };
            let bytes = match (packed, method) {
                (0, _) => text.to_vec(),
                (1, 0) => inflate(text, max)?,
                _ => return Err(damaged()),
            };
            String::from_utf8(bytes).map_err(|_| damaged())?
        }
    };
    if text.len() > max { Err(too_large(text.len())) } else { Ok(text) }
}

/// Inflates at most `max` bytes; a stream that holds more is refused, not cut short.
fn inflate(packed: &[u8], max: usize) -> Result<Vec<u8>, MediaError> {
    let mut out = Vec::new();
    let limit = (max as u64).saturating_add(1);
    flate2::read::ZlibDecoder::new(packed).take(limit).read_to_end(&mut out).map_err(|_| damaged())?;
    if out.len() > max { Err(MediaError::TooLarge { size: out.len() as u64, limit: max as u64 }) } else { Ok(out) }
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|b| char::from(*b)).collect()
}

fn array<const N: usize>(input: &mut impl Read) -> Option<[u8; N]> {
    let mut out = [0; N];
    input.read_exact(&mut out).ok().map(|()| out)
}

fn crc(kind: &[u8], body: &[u8]) -> u32 {
    let mut hash = crc32fast::Hasher::new();
    hash.update(kind);
    hash.update(body);
    hash.finalize()
}

fn damaged() -> MediaError {
    MediaError::Decode("the PNG's text is damaged".into())
}

/// An uncompressed `iTXt` chunk holding `text` as UTF-8 under `keyword`.
fn text_chunk(keyword: &str, text: &str) -> Result<Vec<u8>, MediaError> {
    let printable = keyword.bytes().all(|b| (0x20..0x7f).contains(&b));
    if keyword.is_empty() || keyword.len() > MAX_KEYWORD || !printable || keyword.trim() != keyword || text.contains('\0') {
        return Err(MediaError::InvalidParameter("a PNG text needs a short ASCII keyword and no zero bytes"));
    }
    // Keyword, its end, uncompressed, method 0, no language, no translated keyword.
    let body = [keyword.as_bytes(), &[0, 0, 0, 0, 0], text.as_bytes()].concat();
    let len = u32::try_from(body.len()).ok().filter(|n| *n <= i32::MAX as u32).ok_or(MediaError::InvalidParameter("the PNG text is too long"))?;
    let sum = crc(b"iTXt", &body).to_be_bytes();
    Ok([&len.to_be_bytes()[..], b"iTXt", &body, &sum].concat())
}

/// Copies a PNG through to `out`, adding one text chunk straight after its header. The image
/// data and every other chunk pass through byte for byte; bytes that aren't a PNG pass through
/// with nothing added, which [`Self::finish`] reports.
pub struct PngTextWriter<W> {
    out: W,
    head: Vec<u8>,
    chunk: Vec<u8>,
    /// Set once the head was written: whether the chunk went in after it.
    added: Option<bool>,
}

impl<W: Write> PngTextWriter<W> {
    pub fn new(out: W, keyword: &str, text: &str) -> Result<Self, MediaError> {
        Ok(Self { out, head: Vec::with_capacity(HEAD), chunk: text_chunk(keyword, text)?, added: None })
    }
    /// Writes whatever is still held back; returns the writer and how many bytes were added:
    /// `None` when the bytes weren't a PNG.
    pub fn finish(mut self) -> io::Result<(W, Option<u64>)> {
        self.settle()?;
        let added = (self.added == Some(true)).then_some(self.chunk.len() as u64);
        Ok((self.out, added))
    }
    fn settle(&mut self) -> io::Result<()> {
        if self.added.is_some() {
            return Ok(());
        }
        let header = self.head.get(12..16) == Some(b"IHDR") && self.head.get(8..12) == Some(&13u32.to_be_bytes());
        let png = self.head.len() == HEAD && self.head.starts_with(&SIGNATURE) && header;
        self.added = Some(png);
        self.out.write_all(&self.head)?;
        if png { self.out.write_all(&self.chunk) } else { Ok(()) }
    }
}

impl<W: Write> Write for PngTextWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.added.is_some() {
            return self.out.write(bytes);
        }
        let taken = bytes.len().min(HEAD.saturating_sub(self.head.len()));
        self.head.extend_from_slice(bytes.get(..taken).unwrap_or_default());
        if self.head.len() == HEAD {
            self.settle()?;
        }
        Ok(taken)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [&u32::try_from(body.len()).unwrap().to_be_bytes()[..], kind, body, &crc(kind, body).to_be_bytes()].concat()
    }
    fn image() -> Vec<u8> {
        crate::encode_png(3, 2, &[7; 24], &Default::default()).unwrap()
    }
    /// The image with `extra` after its header.
    fn with(extra: &[u8]) -> Vec<u8> {
        let png = image();
        [&png[..HEAD], extra, &png[HEAD..]].concat()
    }
    fn packed(text: &[u8]) -> Vec<u8> {
        let mut out = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        out.write_all(text).unwrap();
        out.finish().unwrap()
    }
    fn read(bytes: &[u8], max: usize) -> Vec<PngText> {
        png_texts(&mut Cursor::new(bytes), &["recipe", "prompt"], max).unwrap()
    }
    fn only(bytes: &[u8], max: usize) -> Result<String, MediaError> {
        let [found] = <[PngText; 1]>::try_from(read(bytes, max)).unwrap();
        found.text
    }

    #[test]
    fn an_added_text_reads_back_and_leaves_the_image_alone() {
        let png = image();
        // Whatever sizes the bytes arrive in.
        for size in [1, 7, HEAD, HEAD + 1, png.len()] {
            let mut out = PngTextWriter::new(Vec::new(), "recipe", "größe 1").unwrap();
            for part in png.chunks(size) {
                out.write_all(part).unwrap();
            }
            let (saved, added) = out.finish().unwrap();
            assert_eq!(added, Some((saved.len() - png.len()) as u64));
            assert_eq!(only(&saved, 100), Ok("größe 1".into()));
            // Only the chunk was added, right after the header.
            let end = HEAD + usize::try_from(added.unwrap()).unwrap();
            assert_eq!([&saved[..HEAD], &saved[end..]].concat(), png);
            assert_eq!(crate::decode_image(&saved, &Default::default()).unwrap().1.to_rgba8().into_raw(), [7; 24]);
        }
    }

    #[test]
    fn other_formats_pass_through_unchanged() {
        for bytes in [&b""[..], b"short", b"\xff\xd8\xff\xe0 a jpeg with more than thirty-three bytes in it", &image()[..20]] {
            let mut out = PngTextWriter::new(Vec::new(), "recipe", "text").unwrap();
            out.write_all(bytes).unwrap();
            assert_eq!(out.finish().unwrap(), (bytes.to_vec(), None));
            // A file cut off after its signature is damaged; anything else just has no texts.
            assert_eq!(png_texts(&mut Cursor::new(bytes), &["recipe"], 100).is_err(), bytes.starts_with(&SIGNATURE));
        }
        assert!(PngTextWriter::new(Vec::new(), "", "text").is_err());
        assert!(PngTextWriter::new(Vec::new(), &"k".repeat(80), "text").is_err());
        assert!(PngTextWriter::new(Vec::new(), "recipe", "a\0b").is_err());
    }

    #[test]
    fn every_kind_of_text_chunk_is_read_and_the_first_one_wins() {
        let plain = chunk(b"tEXt", b"prompt\0{\"a\":\"\xe9\"}");
        assert_eq!(only(&with(&plain), 100), Ok("{\"a\":\"é\"}".into()));
        let small = chunk(b"zTXt", &[b"prompt\0\0".as_slice(), &packed(b"{}")].concat());
        assert_eq!(only(&with(&small), 100), Ok("{}".into()));
        let unicode = chunk(b"iTXt", &[b"recipe\0\x01\0en\0Rezept\0".as_slice(), &packed("größe".as_bytes())].concat());
        assert_eq!(only(&with(&unicode), 100), Ok("größe".into()));
        let both = [chunk(b"tEXt", b"other\0x"), plain.clone(), small, unicode].concat();
        let found = read(&with(&both), 100);
        assert_eq!(found.iter().map(|t| t.keyword.as_str()).collect::<Vec<_>>(), ["prompt", "recipe"]);
        assert_eq!(found[0].text, Ok("{\"a\":\"é\"}".into()));
        // Text after the image data isn't looked for.
        let png = image();
        let end = png.len() - 12;
        assert!(read(&[&png[..end], &plain, &png[end..]].concat(), 100).is_empty());
    }

    #[test]
    fn oversized_and_compressed_bombs_are_refused_within_the_cap() {
        let bomb = packed(&vec![b' '; 40 << 20]);
        assert!(bomb.len() < 64 * 1024);
        for kind in [chunk(b"zTXt", &[b"prompt\0\0".as_slice(), &bomb].concat()), chunk(b"iTXt", &[b"prompt\0\x01\0\0\0".as_slice(), &bomb].concat())] {
            assert!(matches!(only(&with(&kind), 64 * 1024), Err(MediaError::TooLarge { size, limit: 65536 }) if size == 65537));
        }
        let long = chunk(b"tEXt", &[b"prompt\0".as_slice(), &vec![b'x'; 2000]].concat());
        assert!(matches!(only(&with(&long), 1000), Err(MediaError::TooLarge { .. })));
        // Latin-1 text that doubles as UTF-8 counts by what it takes up.
        let wide = chunk(b"tEXt", &[b"prompt\0".as_slice(), &[0xe9; 900]].concat());
        assert!(matches!(only(&with(&wide), 1000), Err(MediaError::TooLarge { size: 1800, .. })));
        // The cap is shared, so a second text can't add another whole one.
        let two = [chunk(b"tEXt", &[b"prompt\0".as_slice(), &[b'x'; 700]].concat()), chunk(b"tEXt", &[b"recipe\0".as_slice(), &[b'x'; 700]].concat())].concat();
        assert_eq!(read(&with(&two), 1000).iter().map(|t| t.text.is_ok()).collect::<Vec<_>>(), [true, false]);
    }

    #[test]
    fn damaged_chunks_never_panic_or_allocate_what_they_claim() {
        let good = with(&chunk(b"tEXt", b"prompt\0{}"));
        let mut wrong_sum = good.clone();
        wrong_sum[HEAD + 8 + 8] ^= 1;
        assert!(only(&wrong_sum, 100).is_err());
        // A length far past the end of the file.
        for len in [u32::MAX, i32::MAX as u32, 1 << 30] {
            let mut claimed = good.clone();
            claimed[HEAD..HEAD + 4].copy_from_slice(&len.to_be_bytes());
            let read = png_texts(&mut Cursor::new(&claimed), &["prompt"], 100);
            assert!(read.is_err() || read.unwrap()[0].text.is_err());
        }
        for body in [&b"prompt\0"[..], b"prompt\0\x01rest", b"prompt\0\0junk", b"prompt\0\x01\0", b"prompt\0\x01\x05\0\0x", b"prompt\0\0\0\0\0\xff"] {
            for kind in [b"zTXt", b"iTXt"] {
                assert!(only(&with(&chunk(kind, body)), 100).is_err(), "{kind:?} {body:?}");
            }
        }
        // Every truncation and every single changed byte is an answer, not a panic.
        for end in 0..good.len() {
            let _ = png_texts(&mut Cursor::new(&good[..end]), &["prompt"], 100);
        }
        for at in 0..good.len() {
            for flip in [0x01, 0x80, 0xff] {
                let mut bytes = good.clone();
                bytes[at] ^= flip;
                let _ = png_texts(&mut Cursor::new(&bytes), &["prompt"], 100);
            }
        }
        // Endless little chunks end at the walk's bound.
        let many = with(&chunk(b"tEXt", b"other\0x").repeat(MAX_CHUNKS * 4));
        assert!(read(&many, 100).is_empty());
    }
}
