//! Bypassed cards in the file (#1258): which builds may open one, and that nothing is lost either way.
use nodecraft_format::{AssetStore, Snapshot, decode, encode, journal};
use nodecraft_graph::{BYPASS_CONFIG, Canvas, Change, Node, Project};
use nodecraft_types::{CanvasId, NodeId, ProjectId, Value};

const CANVAS: CanvasId = CanvasId::from_bytes([1; 16]);

fn project(switch: Option<Value>) -> Snapshot {
    let mut node = Node::new(NodeId::from_bytes([2; 16]), "image.adjust");
    if let Some(value) = switch {
        node.config.insert(BYPASS_CONFIG.into(), value);
    }
    let mut project = Project::new(ProjectId::from_bytes([3; 16]), "Sea").unwrap();
    Change::AddCanvas { canvas: Canvas::new(CANVAS, "Canvas") }.apply(&mut project).unwrap();
    Change::AddNode { canvas: CANVAS, node }.apply(&mut project).unwrap();
    Snapshot { project, assets: AssetStore::default(), epoch: 1 }
}

fn declared(archive: &[u8]) -> u64 {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive)).unwrap();
    let manifest: serde_json::Value = serde_json::from_reader(zip.by_name("project.json").unwrap()).unwrap();
    manifest["version"].as_u64().unwrap()
}

/// 0.6.0 reads 1 to 4 and refuses any other number as needing a compatible build. It would keep
/// the switch, not obey it, and bill the card.
#[test]
fn only_a_project_with_a_bypassed_card_needs_a_newer_build() {
    let on = project(Some(Value::Bool(true)));
    let archive = encode(&on).unwrap();
    assert_eq!(declared(&archive), 5);
    assert_eq!(decode(&archive).unwrap(), on);
    for off in [None, Some(Value::Bool(false)), Some(Value::Text("true".into()))] {
        let snapshot = project(off);
        let archive = encode(&snapshot).unwrap();
        assert_eq!(declared(&archive), 3, "earlier builds open it");
        assert_eq!(decode(&archive).unwrap(), snapshot, "and what it holds is kept");
    }
}

/// An earlier build in the same shared room keeps the switch and saves its copy under the number it
/// knows, so a lower number with a bypassed card isn't damage.
#[test]
fn a_bypassed_card_under_an_earlier_number_opens() {
    let on = project(Some(Value::Bool(true)));
    let archive = encode(&on).unwrap();
    let from = b"\"version\":5";
    let mut json = Vec::new();
    std::io::Read::read_to_end(&mut zip::ZipArchive::new(std::io::Cursor::new(&archive)).unwrap().by_name("project.json").unwrap(), &mut json).unwrap();
    let start = json.windows(from.len()).position(|w| w == from).unwrap();
    json[start..start + from.len()].copy_from_slice(b"\"version\":3");
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    out.start_file("project.json", zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
    std::io::Write::write_all(&mut out, &json).unwrap();
    assert_eq!(decode(&out.finish().unwrap().into_inner()).unwrap(), on);
}

#[test]
fn a_recovery_file_holds_a_bypassed_card() {
    let on = project(Some(Value::Bool(true)));
    assert_eq!(journal::recover(&journal::checkpoint(&on).unwrap().bytes).unwrap().snapshot, on);
}

/// On a sheet the switch means nothing: a row runs whatever it says, here and in earlier builds.
#[test]
fn a_switch_on_a_sheets_row_needs_no_newer_build() {
    let mut node = Node::new(NodeId::from_bytes([2; 16]), "image.adjust");
    node.config.insert(BYPASS_CONFIG.into(), Value::Bool(true));
    let mut project = Project::new(ProjectId::from_bytes([3; 16]), "Sea").unwrap();
    Change::AddCanvas { canvas: Canvas::sheet(CANVAS, "Rows") }.apply(&mut project).unwrap();
    let empty = encode(&Snapshot { project: project.clone(), assets: AssetStore::default(), epoch: 1 }).unwrap();
    Change::AddNode { canvas: CANVAS, node }.apply(&mut project).unwrap();
    let snapshot = Snapshot { project, assets: AssetStore::default(), epoch: 1 };
    let archive = encode(&snapshot).unwrap();
    assert_eq!(declared(&archive), declared(&empty));
    assert_eq!(decode(&archive).unwrap(), snapshot);
}
