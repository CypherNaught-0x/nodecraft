use super::*;

#[test]
fn only_an_absolute_file_path_is_taken() {
    // `/tmp/out.png` has no drive on Windows, so the absolute path comes from the platform.
    let root = std::env::temp_dir();
    assert!(check(&root.join("out.png")).is_ok());
    for bad in ["", "out.png", "../out.png", "/"] {
        let error = check(Path::new(bad)).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidInput, "{bad:?}");
        assert!(bad.is_empty() || !error.message.contains(bad), "{}", error.message);
    }
    assert!(check(&root.join("a".repeat(MAX_PATH_BYTES))).is_err());
    assert!(check(&root.join("a\0b")).is_err());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn write_failures_say_what_to_do() {
    use std::io::ErrorKind as Io;
    assert_eq!(io_error(Io::AlreadyExists).kind, ErrorKind::Conflict);
    assert!(io_error(Io::StorageFull).message.contains("disk is full"));
    assert!(io_error(Io::QuotaExceeded).message.contains("disk is full"));
    assert!(io_error(Io::PermissionDenied).message.contains("another folder"));
    assert!(io_error(Io::Interrupted).message.contains("couldn't be written"));
}

/// A copy of the project saved while a large import uses the storage waits for it: it used to be
/// refused at once.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_copy_of_the_project_waits_for_busy_storage() {
    use nodecraft_graph::{Canvas, Change, Node, Project};
    use nodecraft_types::{CanvasId, NodeId, ProjectId, Value};
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([1; 16]), "Copied").unwrap();
    let canvas = CanvasId::from_bytes([2; 16]);
    Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
    let snapshot = nodecraft_format::Snapshot { project, assets: Default::default(), epoch: 0 };
    let storage = nodecraft_format::NativeStorage::new(dir.path().join("recovery")).unwrap();
    let mut s = crate::Session::with_storage(snapshot, Box::new(storage)).unwrap();
    let hash = s.import_asset(b"the card's media").unwrap();
    let mut node = Node::new(NodeId::from_bytes([3; 16]), "text");
    node.params.insert("file".into(), Value::Media(AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: Default::default() }));
    s.dispatch("node.add", &serde_json::json!({"canvas": canvas, "node": node})).unwrap();
    let what = Exported::Project(Box::new(s.document().clone()));
    let path = dir.path().join("Copy.ncraft");
    let written = busy::while_busy(s.assets(), Some(Duration::from_millis(300)), || write(s.assets(), &what, &path, false)).unwrap();
    assert_eq!(written["bytes"], std::fs::metadata(&path).unwrap().len());
    let copy = nodecraft_format::decode(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(copy.project, *s.document());
    assert_eq!(copy.assets.get(&hash).unwrap()[..], b"the card's media"[..]);
}
