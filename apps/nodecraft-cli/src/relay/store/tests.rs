use super::*;
use nodecraft_sync::{Frame, Mirror, Role};

fn grant(role: Role, name: &str, expires: Option<u64>) -> Grant {
    Grant { role, name: name.into(), expires }
}

fn asset(bytes: Vec<u8>) -> ([u8; 32], Asset) {
    let hash = *blake3::hash(&bytes).as_bytes();
    (hash, Asset::new(hash, bytes))
}

/// A room holding a little document, one link and one asset, as a relay would hand it over.
fn snapshot(used: u64) -> Snapshot {
    let mut project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([1; 16]), "Kept").unwrap();
    nodecraft_graph::Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(nodecraft_types::CanvasId::from_bytes([2; 16]), "Main") }
        .apply(&mut project)
        .unwrap();
    let (_, document) = Mirror::share(&project).unwrap();
    let bytes = b"pixels".to_vec();
    Snapshot {
        document: Document::Whole(document),
        links: Links { open: vec![([9; 32], grant(Role::View, "Ana", None))], revoked: Vec::new() },
        assets: vec![asset(bytes)],
        used,
    }
}

#[test]
fn a_kept_room_comes_back_after_the_store_is_opened_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), 3600, 1 << 30, 100).unwrap();
    let room = key(&nodecraft_sync::RoomId::from_bytes([7; 32]));
    store.save(room, snapshot(100), &BTreeSet::new()).unwrap();
    // The folder is named by the hash, and the room id is written nowhere.
    let id = nodecraft_sync::RoomId::from_bytes([7; 32]);
    for entry in walk(dir.path()) {
        let name = entry.to_string_lossy().into_owned();
        assert!(!name.contains(id.as_str()), "{name}");
        assert!(!fs::read(&entry).unwrap_or_default().windows(id.as_str().len()).any(|w| w == id.as_str().as_bytes()), "{name}");
    }
    drop(store);

    let mut store = Store::open(dir.path(), 3600, 1 << 30, 200).unwrap();
    assert!(store.has(&room));
    assert_eq!(store.index(), ([room].into(), [([9; 32], room)].into()));
    let mut restored = store.load(&room).unwrap();
    assert_eq!(restored.links().count(), 1);
    assert_eq!(restored.assets().count(), 1);
    let out = restored.join_link(1, [9; 32], 200);
    assert!(out.iter().any(|o| matches!(o, nodecraft_sync::Out::Send(1, Frame::Welcome { role: Role::View, .. }))), "{out:?}");
}

/// The links taken back are kept with the room, so none comes back once the room was let go of. A
/// store written before they were still opens, and one that names something else isn't believed.
#[test]
fn links_taken_back_are_kept_with_the_room() {
    let dir = tempfile::tempdir().unwrap();
    let open = || Store::open(dir.path(), 3600, 1 << 30, 100).unwrap();
    let mut store = open();
    let mut kept = snapshot(100);
    kept.links.revoked = (0..nodecraft_sync::MAX_REVOKED).map(|n| *blake3::hash(&n.to_le_bytes()).as_bytes()).collect();
    let revoked = kept.links.revoked.clone();
    store.save([1; 32], kept, &BTreeSet::new()).unwrap();
    store.save([2; 32], snapshot(100), &BTreeSet::new()).unwrap();
    store.save([3; 32], snapshot(100), &BTreeSet::new()).unwrap();
    drop(store);
    for (n, revoked) in [(2, None), (3, Some(json!("all of them")))] {
        let file = dir.path().join(hex(&[n; 32])).join("links.json");
        let mut links: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        let fields = links.as_object_mut().unwrap();
        fields.remove("revoked");
        fields.extend(revoked.map(|revoked| ("revoked".to_owned(), revoked)));
        fs::write(&file, serde_json::to_vec(&links).unwrap()).unwrap();
    }
    let mut store = open();
    let room = store.load(&[1; 32]).unwrap();
    assert!(room.revoked().eq(&revoked));
    assert!(room.grant(&[9; 32]).is_some(), "the others still let people in");
    let older = store.load(&[2; 32]).unwrap();
    assert_eq!((older.links().count(), older.revoked().count()), (1, 0));
    assert!(!store.has(&[3; 32]));
}

/// A document of `cards` cards with long texts, and the update each later card adds.
fn growing(cards: u8) -> (Vec<u8>, impl FnMut() -> Document) {
    let canvas = nodecraft_types::CanvasId::from_bytes([2; 16]);
    let mut project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([1; 16]), "Kept").unwrap();
    nodecraft_graph::Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(canvas, "Main") }.apply(&mut project).unwrap();
    let add = move |project: &mut nodecraft_graph::Project, n: u8| {
        let mut node = nodecraft_graph::Node::new(nodecraft_types::NodeId::from_bytes([n; 16]), "text");
        node.title = format!("Card {n} {}", "long ".repeat(100));
        nodecraft_graph::Change::AddNode { canvas, node }.apply(project).unwrap();
    };
    for n in 1..=cards {
        add(&mut project, n);
    }
    let (mut mirror, document) = Mirror::share(&project).unwrap();
    let mut n = cards;
    (document, move || {
        n += 1;
        add(&mut project, n);
        Document::More(vec![Arc::new(Frame::Update(mirror.publish(&project).unwrap().unwrap()))])
    })
}

fn cards(room: &Room) -> usize {
    let mut mirror = Mirror::join();
    mirror.receive(&room.document().unwrap()).unwrap();
    mirror.materialize().unwrap().unwrap().project.canvases().values().map(|canvas| canvas.nodes().len()).sum()
}

fn saved(document: Document, used: u64) -> Snapshot {
    Snapshot { document, links: Links { open: vec![([9; 32], grant(Role::View, "Ana", None))], revoked: Vec::new() }, assets: Vec::new(), used }
}

/// An edit to a large room adds the edit to what is on disk and leaves the rest as it is; the
/// room comes back with both, and with what a relay stopped while it wrote had finished.
#[test]
fn an_edit_costs_the_store_no_more_than_the_edit() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), u64::MAX, 1 << 30, 0).unwrap();
    let (document, mut edit) = growing(100);
    let whole = byte_len(&document);
    store.save([1; 32], saved(Document::Whole(document), 0), &BTreeSet::new()).unwrap();
    let folder = dir.path().join(hex(&[1; 32]));
    let len = |name: &str| fs::metadata(folder.join(name)).map_or(0, |meta| meta.len());
    let written = fs::read(folder.join("room")).unwrap();
    for n in 1..=3 {
        store.save([1; 32], saved(edit(), n), &BTreeSet::new()).unwrap();
    }
    assert_eq!(fs::read(folder.join("room")).unwrap(), written, "the document isn't written again");
    assert!(len("log") < whole / 10, "{} of {whole}", len("log"));
    assert_eq!(store.held().1, len("room") + len("log"));
    // Nothing new, but a use: the log stays as it is.
    let log = len("log");
    store.save([1; 32], saved(Document::More(Vec::new()), 9), &BTreeSet::new()).unwrap();
    assert_eq!(len("log"), log);
    assert_eq!(cards(&store.load(&[1; 32]).unwrap()), 103);

    // Stopped half way through the fourth edit: the three before it come back, and later edits
    // go where the half one was.
    store.save([1; 32], saved(edit(), 10), &BTreeSet::new()).unwrap();
    drop(store);
    let torn = len("log") - 5;
    fs::OpenOptions::new().write(true).open(folder.join("log")).unwrap().set_len(torn).unwrap();
    let mut store = Store::open(dir.path(), u64::MAX, 1 << 30, 10).unwrap();
    // Before it was read, only the whole document may be saved: where the log ends isn't known.
    assert_eq!(store.save([1; 32], saved(edit(), 11), &BTreeSet::new()), Err(NotKept::Io));
    assert_eq!(cards(&store.load(&[1; 32]).unwrap()), 103);
    let (document, mut edit) = growing(110);
    store.save([1; 32], saved(Document::More(vec![Arc::new(Frame::Update(document))]), 11), &BTreeSet::new()).unwrap();
    store.save([1; 32], saved(edit(), 12), &BTreeSet::new()).unwrap();
    drop(store);
    let mut store = Store::open(dir.path(), u64::MAX, 1 << 30, 12).unwrap();
    assert_eq!(cards(&store.load(&[1; 32]).unwrap()), 111);
}

/// A log that has grown large goes into the document, away from the store; what is on disk is the
/// same room, however far it got.
#[test]
fn a_long_log_is_folded_into_the_document() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), u64::MAX, 1 << 30, 0).unwrap();
    let (document, mut edit) = growing(10);
    // A room new to the store begins with its log alone.
    let first = Document::More(vec![Arc::new(Frame::Update(document))]);
    store.save([1; 32], saved(first, 0), &BTreeSet::new()).unwrap();
    store.save([1; 32], saved(edit(), 1), &BTreeSet::new()).unwrap();
    assert!(store.to_fold(&[1; 32]).is_none(), "a short one stays");
    let folder = dir.path().join(hex(&[1; 32]));
    assert!(!folder.join("room").exists());
    store.rooms.get_mut(&[1; 32]).unwrap().fold_past = 1;

    // One that can't be folded grows on, to twice its size before the next try.
    store.folded(&[1; 32], None);
    assert!(store.to_fold(&[1; 32]).is_none());
    store.rooms.get_mut(&[1; 32]).unwrap().fold_past = 1;

    let log = fs::read(folder.join("log")).unwrap();
    let folded = store.to_fold(&[1; 32]).unwrap().run();
    assert!(folded.is_some());
    store.folded(&[1; 32], folded);
    assert!(folder.join("room").exists() && !folder.join("log").exists());
    assert_eq!(store.held().1, fs::metadata(folder.join("room")).unwrap().len());
    // The relay stopped between the two: the old log over the new document changes nothing.
    fs::write(folder.join("log"), log).unwrap();
    drop(store);
    let mut store = Store::open(dir.path(), u64::MAX, 1 << 30, 1).unwrap();
    assert_eq!(cards(&store.load(&[1; 32]).unwrap()), 11);
    store.save([1; 32], saved(edit(), 2), &BTreeSet::new()).unwrap();
    assert_eq!(cards(&store.load(&[1; 32]).unwrap()), 12);
}

/// Whatever a log holds, reading it neither panics nor gives more than was written.
#[test]
fn a_garbled_log_reads_back_up_to_where_it_is_garbled() {
    let part = log_part(&[Arc::new(Frame::Update(vec![1, 2, 3])), Arc::new(Frame::Update(vec![4]))]);
    let (updates, rest) = next_part(&part).unwrap();
    assert_eq!((updates, rest.len()), (vec![vec![1, 2, 3], vec![4]], 0));
    assert!(log_part(&[]).is_empty() && next_part(&[]).is_none());
    for end in 0..part.len() {
        assert!(next_part(&part[..end]).is_none(), "cut at {end}");
        let mut garbled = part.clone();
        garbled[end] ^= 0x80;
        assert!(next_part(&garbled).is_none(), "changed at {end}");
    }
    // A part that is what its hash says, with lengths that don't add up.
    for body in [&[9, 0, 0, 0, 1][..], &[1, 0][..], &[0xff; 6][..]] {
        let mut lying = u64::try_from(body.len()).unwrap().to_le_bytes().to_vec();
        lying.extend_from_slice(blake3::hash(body).as_bytes());
        lying.extend_from_slice(body);
        assert!(next_part(&lying).is_none());
    }
}

#[test]
fn rooms_nobody_used_for_the_keep_are_forgotten_and_a_busy_one_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), 3600, 1 << 30, 0).unwrap();
    let (old, busy) = ([1; 32], [2; 32]);
    store.save(old, snapshot(0), &BTreeSet::new()).unwrap();
    store.save(busy, snapshot(0), &BTreeSet::new()).unwrap();
    store.expire(10_000, &[busy].into());
    assert!(!store.has(&old) && store.has(&busy));
    assert!(!dir.path().join(hex(&old)).exists(), "its files go too");
    // Opened again later, nothing is busy and both are past the keep.
    drop(store);
    let store = Store::open(dir.path(), 3600, 1 << 30, 10_000).unwrap();
    assert_eq!(store.held().0, 0);
}

#[test]
fn past_its_bytes_a_kept_room_that_grows_lets_the_longest_unused_go_first_and_a_new_one_takes_only_free_space() {
    let dir = tempfile::tempdir().unwrap();
    let one = {
        let mut probe = Store::open(&dir.path().join("probe"), 3600, 1 << 30, 0).unwrap();
        probe.save([0; 32], snapshot(0), &BTreeSet::new()).unwrap();
        probe.held().1
    };
    // Room for three rooms' bytes, not four. Half a room of slack: rooms that differ in a few
    // bytes (a longer `used`, the document's encoding) must not decide whether the third fits.
    let cap = one * 3 + one / 2;
    let mut store = Store::open(&dir.path().join("store"), u64::MAX, cap, 0).unwrap();
    store.save([1; 32], snapshot(10), &BTreeSet::new()).unwrap();
    store.save([2; 32], snapshot(5), &BTreeSet::new()).unwrap();
    // A new room fits in the free space; the next new one doesn't, and pushes nobody out
    // (anyone can open a room, so new ones never take kept rooms' places).
    store.save([3; 32], snapshot(20), &BTreeSet::new()).unwrap();
    assert_eq!(store.save([4; 32], snapshot(30), &BTreeSet::new()), Err(NotKept::Full));
    assert!([[1; 32], [2; 32], [3; 32]].iter().all(|key| store.has(key)) && !store.has(&[4; 32]));
    // A kept room that grows makes space once the others have gone unused long enough: the one
    // used longest ago goes, never a busy one.
    let mut grown = snapshot(20 + MIN_AGE);
    let more = vec![7u8; usize::try_from(one).unwrap()];
    grown.assets.push(asset(more));
    store.save([1; 32], grown, &[[2; 32]].into()).unwrap();
    assert!(store.has(&[1; 32]) && store.has(&[2; 32]) && !store.has(&[3; 32]), "the oldest idle room went: {:?}", store.held());
    assert!(store.held().1 <= cap);
    // Saving a room again doesn't count its old bytes twice.
    store.save([2; 32], snapshot(50 + MIN_AGE), &BTreeSet::new()).unwrap();
    assert!(store.has(&[1; 32]) && store.has(&[2; 32]), "{:?}", store.held());
}

/// Anyone can open a room and, once it is kept, fill it. That takes no room others used lately,
/// and what the store had of the one that can't grow stays, but for links taken back.
#[test]
fn a_room_that_grows_takes_no_room_used_lately_and_keeps_what_the_store_had_of_it() {
    let dir = tempfile::tempdir().unwrap();
    let one = {
        let mut probe = Store::open(&dir.path().join("probe"), 3600, 1 << 30, 0).unwrap();
        probe.save([0; 32], snapshot(0), &BTreeSet::new()).unwrap();
        probe.held().1
    };
    let path = dir.path().join("store");
    let mut store = Store::open(&path, u64::MAX, one * 3 + one / 2, 0).unwrap();
    for n in 1..=3 {
        store.save([n; 32], snapshot(u64::from(n)), &BTreeSet::new()).unwrap();
    }
    let mut grown = snapshot(MIN_AGE);
    grown.assets.push(asset(vec![7; usize::try_from(one).unwrap()]));
    grown.links = Links { open: Vec::new(), revoked: vec![[9; 32]] };
    let (links, used) = (grown.links.clone(), grown.used);
    assert_eq!(store.save([3; 32], grown, &BTreeSet::new()), Err(NotKept::Full));
    store.keep_links(&[3; 32], &links, used);
    assert!((1..=3).all(|n| store.has(&[n; 32])), "nobody's room went");
    // Read back from disk: the older document and media, and no link that was taken back.
    drop(store);
    let mut store = Store::open(&path, u64::MAX, 1 << 30, MIN_AGE).unwrap();
    assert_eq!(store.index().1.get(&[9; 32]).filter(|key| **key == [3; 32]), None);
    let room = store.load(&[3; 32]).unwrap();
    assert_eq!((room.assets().count(), room.links().count()), (1, 0));
    assert_eq!(room.revoked().collect::<Vec<_>>(), [&[9; 32]], "nor may it come back");
    // One the store never had leaves nothing behind.
    store.keep_links(&[4; 32], &links, used);
    assert!(!store.has(&[4; 32]) && !path.join(hex(&[4; 32])).exists());
}

/// A room that wouldn't fit even with every unused room gone takes none of them.
#[test]
fn a_room_that_cant_fit_whoever_goes_takes_nobodys_place() {
    let dir = tempfile::tempdir().unwrap();
    let one = {
        let mut probe = Store::open(&dir.path().join("probe"), 3600, 1 << 30, 0).unwrap();
        probe.save([0; 32], snapshot(0), &BTreeSet::new()).unwrap();
        probe.held().1
    };
    let now = 2 * MIN_AGE;
    let mut store = Store::open(&dir.path().join("store"), u64::MAX, one * 4 + one / 2, 0).unwrap();
    store.save([1; 32], snapshot(1), &BTreeSet::new()).unwrap();
    for n in 2..=4 {
        store.save([n; 32], snapshot(now), &BTreeSet::new()).unwrap();
    }
    let grown = |by: u64| {
        let mut grown = snapshot(now);
        grown.assets.push(asset(vec![7; usize::try_from(by).unwrap()]));
        grown
    };
    // The one unused room isn't enough for two rooms' bytes more, so it stays.
    assert_eq!(store.save([4; 32], grown(one * 2), &BTreeSet::new()), Err(NotKept::Full));
    assert!((1..=4).all(|n| store.has(&[n; 32])), "{:?}", store.held());
    assert!(store.load(&[1; 32]).is_some(), "with its files");
    // It is enough for one room's.
    store.save([4; 32], grown(one), &BTreeSet::new()).unwrap();
    assert!(!store.has(&[1; 32]) && (2..=4).all(|n| store.has(&[n; 32])), "{:?}", store.held());
}

/// When nothing can be written, a room whose links are as they were keeps what the store has of
/// it, and one with a link taken back is forgotten.
#[cfg(unix)]
#[test]
fn a_full_disk_costs_a_room_its_copy_only_if_its_links_changed() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), u64::MAX, 1 << 30, 0).unwrap();
    store.save([1; 32], snapshot(0), &BTreeSet::new()).unwrap();
    let folder = dir.path().join(hex(&[1; 32]));
    let writable = |yes: bool| fs::set_permissions(&folder, fs::Permissions::from_mode(if yes { 0o755 } else { 0o555 })).unwrap();
    writable(false);
    if tempfile::NamedTempFile::new_in(&folder).is_ok() {
        eprintln!("skipped: this user may write anywhere");
        return;
    }
    let links = snapshot(0).links;
    store.keep_links(&[1; 32], &links, 60);
    let kept = store.load(&[1; 32]).map(|room| (room.assets().count(), room.links().count()));
    store.keep_links(&[1; 32], &Links::default(), 70);
    let forgotten = !store.has(&[1; 32]);
    writable(true);
    assert_eq!(kept, Some((1, 1)));
    assert!(forgotten, "its link on disk still lets someone in");
}

#[test]
fn what_doesnt_read_back_is_forgotten_and_never_panics() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), 3600, 1 << 30, 0).unwrap();
    store.save([1; 32], snapshot(0), &BTreeSet::new()).unwrap();
    store.save([2; 32], snapshot(0), &BTreeSet::new()).unwrap();
    store.save([3; 32], snapshot(0), &BTreeSet::new()).unwrap();
    // A garbled document, a links file that isn't JSON, and a stray folder and file.
    fs::write(dir.path().join(hex(&[1; 32])).join("room"), b"NCRROOM1garbage").unwrap();
    fs::write(dir.path().join(hex(&[2; 32])).join("links.json"), b"{nope").unwrap();
    fs::create_dir_all(dir.path().join("not-a-room")).unwrap();
    fs::write(dir.path().join("notes.txt"), b"mine").unwrap();
    drop(store);
    let mut store = Store::open(dir.path(), 3600, 1 << 30, 0).unwrap();
    assert!(!store.has(&[2; 32]), "an unreadable links file is forgotten when opened");
    assert!(store.load(&[1; 32]).is_none(), "a garbled document doesn't restore");
    assert!(!store.has(&[1; 32]));
    assert!(store.load(&[3; 32]).is_some());
    assert!(dir.path().join("not-a-room").exists() && dir.path().join("notes.txt").exists(), "what isn't a room is left alone");
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        out.push(path.clone());
        if path.is_dir() {
            out.extend(walk(&path));
        }
    }
    out
}
