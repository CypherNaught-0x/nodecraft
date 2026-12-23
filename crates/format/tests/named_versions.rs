//! Named project versions in the file: what they keep, and which builds may open such a file.
use nodecraft_format::{
    ArchivePlan, AssetStore, MemoryStorage, NativeStorage, ProjectStorage, Snapshot, StorageCapability, StorageLocation,
    asset_source::{StreamMetrics, TransferCancel},
    assets_in_changes, decode, encode, journal, versions,
};
use nodecraft_graph::{Canvas, Change, Changeset, Node, Project, Version};
use nodecraft_types::{AssetRef, Blake3, CanvasId, ErrorKind, MediaMeta, NodeId, ProjectId, Value, VersionId};

fn card(hash: Blake3) -> Node {
    let mut node = Node::new(NodeId::from_bytes([2; 16]), "source.text");
    let asset = AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: MediaMeta::default() };
    node.config.insert("asset".into(), Value::Media(asset));
    node
}

/// A project whose one card has gone since the version "First" kept it.
fn kept(mut assets: AssetStore) -> (Snapshot, Project, Version) {
    let canvas = CanvasId::from_bytes([1; 16]);
    let media = assets.insert(b"the only copy").unwrap();
    let mut project = Project::new(ProjectId::from_bytes([3; 16]), "Sea").unwrap();
    Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
    Change::AddNode { canvas, node: card(media) }.apply(&mut project).unwrap();
    let before = project.clone();
    let captured = versions::capture(&project).unwrap();
    assert_eq!(captured.media, [media].into());
    let version = Version {
        id: VersionId::from_bytes([4; 16]),
        name: "First".into(),
        note: String::new(),
        created_ms: 1,
        canvases: 1,
        cards: 1,
        state: assets.insert(&captured.state).unwrap(),
        media: captured.media,
    };
    Change::PutVersion { version: version.clone() }.apply(&mut project).unwrap();
    Change::RemoveNode { canvas, id: NodeId::from_bytes([2; 16]) }.apply(&mut project).unwrap();
    (Snapshot { project, assets, epoch: 1 }, before, version)
}

/// The number the file's manifest declares, as any build reads it first.
fn declared(archive: &[u8]) -> u64 {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive)).unwrap();
    let manifest: serde_json::Value = serde_json::from_reader(zip.by_name("project.json").unwrap()).unwrap();
    manifest["version"].as_u64().unwrap()
}

#[test]
fn a_version_keeps_the_media_the_project_no_longer_shows() {
    let (snapshot, before, version) = kept(AssetStore::default());
    let back = decode(&encode(&snapshot).unwrap()).unwrap();
    assert_eq!(back, snapshot, "saved with the file, its media too");
    assert_eq!(versions::read(&version, &back.assets).unwrap(), before);
    // The media outlives the card only for the version.
    let used = back.assets.validate_project_presence(&back.project).unwrap();
    assert!(version.assets().all(|hash| used.contains(&hash)));
    let undo = Change::RemoveVersion { id: version.id }.apply(&mut back.project.clone()).unwrap();
    assert_eq!(assets_in_changes(&undo).unwrap(), version.assets().collect(), "and undoing its delete needs it");
    let mut without = back.clone();
    Change::RemoveVersion { id: version.id }.apply(&mut without.project).unwrap();
    assert!(without.assets.validate_project_presence(&without.project).unwrap().is_empty());
}

/// A build from before named versions would read the graph and drop them at its next save, so
/// such a file has a version number it refuses; any other file keeps the one it opens.
#[test]
fn only_a_file_with_versions_needs_a_newer_build() {
    let (mut snapshot, _, version) = kept(AssetStore::default());
    let archive = encode(&snapshot).unwrap();
    assert_eq!(declared(&archive), 5);
    let renumber = |archive: &[u8], from: &[u8], to: &[u8]| {
        let mut json = decode_manifest(archive);
        let start = json.windows(from.len()).position(|w| w == from).unwrap();
        json[start..start + from.len()].copy_from_slice(to);
        rezip(archive, &json)
    };
    // What a later format looks like to this build is what this one looks like to an older one.
    let later = decode(&renumber(&archive, b"\"version\":5", b"\"version\":6")).unwrap_err();
    assert_eq!(later.kind, ErrorKind::Unsupported);
    assert!(later.message.contains("compatible NodeCraft"), "{}", later.message);
    // Versions under an older number are no build's.
    assert!(decode(&renumber(&archive, b"\"version\":5", b"\"version\":3")).is_err());
    Change::RemoveVersion { id: version.id }.apply(&mut snapshot.project).unwrap();
    assert_eq!(declared(&encode(&snapshot).unwrap()), 3, "older builds open it again");
}

fn decode_manifest(archive: &[u8]) -> Vec<u8> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive)).unwrap();
    let mut json = Vec::new();
    std::io::Read::read_to_end(&mut zip.by_name("project.json").unwrap(), &mut json).unwrap();
    json
}
fn rezip(archive: &[u8], manifest: &[u8]) -> Vec<u8> {
    use std::io::{Read, Write};
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive)).unwrap();
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        out.start_file(&name, options).unwrap();
        out.write_all(if name == "project.json" { manifest } else { &bytes }).unwrap();
    }
    out.finish().unwrap().into_inner()
}

#[test]
fn a_file_that_lies_about_a_version_is_refused_when_it_matters() {
    let (snapshot, _, version) = kept(AssetStore::default());
    // The project doesn't hold what the version names.
    let mut missing = snapshot.clone();
    missing.assets = AssetStore::default();
    assert!(encode(&missing).is_err());
    let mut assets = snapshot.assets.clone();
    // Its state names media the version doesn't list, so nothing kept that media for it.
    assert!(versions::read(&Version { media: Default::default(), ..version.clone() }, &assets).is_err());
    for state in [b"not a project".as_slice(), b"{\"version\":3}", b"{}"] {
        let state = assets.insert(state).unwrap();
        assert!(versions::read(&Version { state, ..version.clone() }, &assets).is_err());
    }
    let newer = assets.insert(b"{\"version\":7,\"project\":{\"shape\":\"unknown\"}}").unwrap();
    let error = versions::read(&Version { state: newer, ..version }, &assets).unwrap_err();
    assert!(error.kind == ErrorKind::Unsupported && error.message.contains("newer NodeCraft"), "{error:?}");
}

#[test]
fn keeping_a_version_is_journalled_with_its_files_on_every_host() {
    let (after, _, version) = kept(AssetStore::default());
    let mut before = after.clone();
    Change::RemoveVersion { id: version.id }.apply(&mut before.project).unwrap();
    before.assets = AssetStore::default();
    let put = Changeset::new(vec![Change::PutVersion { version: version.clone() }]);
    let checkpoint = journal::checkpoint(&before).unwrap();
    let mut bytes = checkpoint.bytes;
    let files = version.assets().collect();
    bytes.extend(journal::frame(checkpoint.identity, 1, &put, &after.assets, &files).unwrap());
    let recovered = journal::recover(&bytes).unwrap();
    assert_eq!((recovered.snapshot.project, recovered.applied), (after.project.clone(), 1));
    // Without them the frame isn't one this build wrote.
    assert!(journal::frame(checkpoint.identity, 1, &put, &before.assets, &Default::default()).is_err());
    // A checkpoint that already holds versions replays under the same envelope.
    assert_eq!(journal::recover(&journal::checkpoint(&after).unwrap().bytes).unwrap().snapshot, after);
    let mut memory = MemoryStorage::default();
    let location = StorageLocation::from_command("project".into()).unwrap();
    memory.save(&location, &encode(&after).unwrap()).unwrap();
    assert_eq!(decode(&memory.load(&location).unwrap()).unwrap(), after);
}

#[test]
fn native_storage_saves_and_opens_versions() {
    let dir = std::env::temp_dir().join(format!("nodecraft-named-versions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (cancel, metrics) = (TransferCancel::default(), StreamMetrics::default());
    let file = StorageLocation::Path(dir.join("sea.ncraft"));
    {
        let mut storage = NativeStorage::new(dir.join("session.journal")).unwrap();
        let (snapshot, before, version) = kept(AssetStore::with_context(storage.asset_context().unwrap()));
        let plan = ArchivePlan::prepare(&snapshot, StorageCapability::StreamingV2, &cancel, &metrics).unwrap();
        let estimate = ArchivePlan::estimate_bytes(&snapshot.project, &snapshot.assets, 1, StorageCapability::StreamingV2).unwrap();
        assert_eq!(estimate, plan.byte_len());
        storage.save_plan(&file, &plan, &cancel, &metrics).unwrap();
        assert_eq!(declared(&std::fs::read(dir.join("sea.ncraft")).unwrap()), 5);
        drop(plan);
        let (opened, checkpoint, _) = storage.prepare_open_snapshot(&file, &cancel, &metrics).unwrap().into_parts();
        storage.checkpoint_plan(&checkpoint, &cancel, &metrics).unwrap();
        storage.commit_open();
        assert_eq!(opened.project, snapshot.project);
        assert_eq!(versions::read(&version, &opened.assets).unwrap(), before);
        assert_eq!(storage.recover().unwrap().snapshot.project, snapshot.project);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
