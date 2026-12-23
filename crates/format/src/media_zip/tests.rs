use super::*;
use std::io::{Cursor, Read, SeekFrom};

fn built(names: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = MediaZip::new(Cursor::new(Vec::new()));
    for (name, bytes) in names {
        zip.add_bytes(name, bytes, &TransferCancel::default()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn entries_keep_their_order_names_and_bytes_and_are_not_compressed() {
    let entries: [(&str, &[u8]); 3] = [("b.txt", &[b'x'; 4000]), ("a.txt", b""), ("sub/ü.txt", b"two")];
    let bytes = built(&entries);
    let mut zip = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
    assert_eq!(zip.len(), entries.len());
    for (index, (name, content)) in entries.iter().enumerate() {
        let mut entry = zip.by_index(index).unwrap();
        assert_eq!((entry.name().unwrap().as_ref(), entry.compression()), (*name, CompressionMethod::Stored));
        let mut read = Vec::new();
        entry.read_to_end(&mut read).unwrap();
        assert_eq!(&read, content);
    }
    assert_eq!(bytes, built(&entries), "the same contents make the same file");
}

#[test]
fn unsafe_names_and_names_that_differ_only_in_case_are_refused() {
    let none = TransferCancel::default();
    let long = "n".repeat(MAX_ENTRY_NAME_BYTES + 1);
    let deep = "n/".repeat(MAX_ENTRY_PATH_BYTES / 2) + "n";
    for name in ["", "/a", "../a", "a/../b", "a//b", "./a", "a/", "a\\b", "C:a", "a\nb", &long, &format!("a/{long}"), &format!("{long}/a"), &deep] {
        let mut zip = MediaZip::new(Cursor::new(Vec::new()));
        assert_eq!(zip.add_bytes(name, b"x", &none).unwrap_err().kind, ErrorKind::InvalidInput, "{name:?}");
    }
    let mut zip = MediaZip::new(Cursor::new(Vec::new()));
    zip.add_bytes("Größe.PNG", b"x", &none).unwrap();
    assert!(zip.holds("größe.png"));
    assert_eq!(zip.add_bytes("GRÖßE.png", b"x", &none).unwrap_err().kind, ErrorKind::InvalidInput);
    zip.add_bytes("sub/Größe.PNG", b"x", &none).unwrap();
    // The limit is each name's, as in a folder, not that of the names together.
    let longest = "n".repeat(MAX_ENTRY_NAME_BYTES);
    zip.add_bytes(&format!("{longest}/{longest}/{longest}"), b"x", &none).unwrap();
}

/// A file whose first bytes are a hole, so an archive past 4 GiB takes no such space.
struct Far {
    start: u64,
    at: u64,
    bytes: Vec<u8>,
}

impl Far {
    fn index(&self) -> std::io::Result<usize> {
        self.at.checked_sub(self.start).and_then(|at| usize::try_from(at).ok()).ok_or_else(|| std::io::Error::other("written in the hole"))
    }
}

impl Write for Far {
    fn write(&mut self, part: &[u8]) -> std::io::Result<usize> {
        let at = self.index()?;
        self.bytes.resize(self.bytes.len().max(at + part.len()), 0);
        self.bytes[at..at + part.len()].copy_from_slice(part);
        self.at += part.len() as u64;
        Ok(part.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Read for Far {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let count = if self.at < self.start {
            let count = out.len().min(usize::try_from(self.start - self.at).unwrap_or(usize::MAX));
            out[..count].fill(0);
            count
        } else {
            let rest = self.bytes.get(self.index()?..).unwrap_or_default();
            let count = rest.len().min(out.len());
            out[..count].copy_from_slice(&rest[..count]);
            count
        };
        self.at += count as u64;
        Ok(count)
    }
}

impl Seek for Far {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let end = self.start + self.bytes.len() as u64;
        self.at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => end.checked_add_signed(by),
        }
        .ok_or_else(|| std::io::Error::other("before the start"))?;
        Ok(self.at)
    }
}

#[test]
fn an_archive_past_4_gib_and_an_entry_that_long_are_zip64() {
    let start = 5 * 1024 * 1024 * 1024;
    let mut zip = MediaZip::new(Far { start, at: start, bytes: Vec::new() });
    zip.add_bytes("small.txt", b"small", &TransferCancel::default()).unwrap();
    zip.add("long.bin", start, |out| out.write_all(b"announced as 5 GiB").map_err(|_| failed())).unwrap();
    let far = zip.finish().unwrap();
    // The ZIP64 end record and its locator, which carry the offsets that don't fit in 32 bits.
    for signature in [b"PK\x06\x06", b"PK\x06\x07"] {
        assert!(far.bytes.windows(4).any(|bytes| bytes == signature));
    }
    let mut zip = zip::ZipArchive::new(far).unwrap();
    for (name, content) in [("small.txt", "small"), ("long.bin", "announced as 5 GiB")] {
        let mut read = String::new();
        zip.by_name(name).unwrap().read_to_string(&mut read).unwrap();
        assert_eq!(read, content);
    }
}

#[test]
fn a_cancel_stops_an_entry_and_media_counts_its_bytes() {
    let mut assets = AssetStore::default();
    let content = vec![7u8; crate::asset_source::TRANSFER_BYTES + 9];
    let asset = AssetRef { hash: assets.insert(&content).unwrap(), mime: "image/png".parse().unwrap(), meta: Default::default() };
    let cancel = TransferCancel::default();
    let media = open_media(&assets, &asset, &cancel).unwrap();
    let mut status = Progress { total_bytes: content.len() as u64, ..Default::default() };
    let mut seen = Vec::new();
    let mut out = Vec::new();
    assert_eq!(copy_media(&media, &mut out, &cancel, &mut status, &mut |now| seen.push(now.copied_bytes)).unwrap(), content.len() as u64);
    assert_eq!((out, status.copied_bytes), (content.clone(), content.len() as u64));
    assert!(seen.is_sorted() && seen.last() == Some(&(content.len() as u64)));

    cancel.cancel();
    let mut zip = MediaZip::new(Cursor::new(Vec::new()));
    assert!(TransferCancel::is_cancellation(&zip.add_bytes("a", b"x", &cancel).unwrap_err()));
    let mut status = Progress { total_bytes: content.len() as u64, ..Default::default() };
    let error = zip.add("b", 9, |out| copy_media(&media, out, &cancel, &mut status, &mut |_| {})).unwrap_err();
    assert!(TransferCancel::is_cancellation(&error));
}

/// Counts what reaches the file, and fails once `room` is used up.
struct Small<'a> {
    file: Cursor<Vec<u8>>,
    room: usize,
    written: &'a std::cell::Cell<usize>,
}
impl Write for Small<'_> {
    fn write(&mut self, part: &[u8]) -> std::io::Result<usize> {
        self.room = self.room.checked_sub(part.len()).ok_or(std::io::ErrorKind::StorageFull)?;
        self.written.set(self.written.get() + part.len());
        self.file.write(part)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Seek for Small<'_> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(to)
    }
}

/// `ZipWriter` completes the file when it is dropped, and panicked when that failed too.
#[test]
fn an_archive_that_is_given_up_writes_nothing_more() {
    let none = TransferCancel::default();
    let content = [9u8; 100];
    let attempt = |room: usize| {
        let written = std::cell::Cell::new(0);
        let mut zip = MediaZip::new(Small { file: Cursor::new(Vec::new()), room, written: &written });
        let whole = zip.add_bytes("a", &content, &none).and_then(|()| zip.add_bytes("b", &content, &none)).and_then(|()| zip.finish().map(|_| ()));
        (whole.is_ok(), written.get())
    };
    let (whole, size) = attempt(usize::MAX);
    assert!(whole);
    for room in 0..size {
        assert!(!attempt(room).0, "{room} of {size} bytes free");
    }
    let written = std::cell::Cell::new(0);
    let mut zip = MediaZip::new(Small { file: Cursor::new(Vec::new()), room: usize::MAX, written: &written });
    zip.add_bytes("a", &content, &none).unwrap();
    let before = written.get();
    drop(zip);
    assert_eq!(written.get(), before, "dropped unfinished");
}
