use nodecraft_graph::{Canvas, Change, Edge, Endpoint, Node, Port, Project};
use nodecraft_types::{CanvasId, EdgeId, Modality, NodeId, PortType, ProjectId};

pub fn canvas() -> CanvasId {
    CanvasId::from_bytes([1; 16])
}
pub fn node_id(n: u8) -> NodeId {
    NodeId::from_bytes([n; 16])
}
pub fn node(n: u8) -> Node {
    let mut node = Node::new(node_id(n), "test.text");
    node.inputs.push(Port { name: "in".into(), port_type: PortType { modality: Modality::Text, many: false } });
    node.outputs.push(Port { name: "out".into(), port_type: PortType { modality: Modality::Text, many: false } });
    node
}
pub fn edge() -> Edge {
    Edge {
        id: EdgeId::from_bytes([3; 16]),
        from: Endpoint { node: node_id(1), port: "out".into() },
        to: Endpoint { node: node_id(2), port: "in".into() },
        order: 0,
    }
}
pub fn project() -> Project {
    let mut project = Project::new(ProjectId::from_bytes([0; 16]), "Commands").unwrap();
    Change::AddCanvas { canvas: Canvas::new(canvas(), "Canvas") }.apply(&mut project).unwrap();
    for n in [1, 2] {
        Change::AddNode { canvas: canvas(), node: node(n) }.apply(&mut project).unwrap();
    }
    Change::Connect { canvas: canvas(), edge: edge() }.apply(&mut project).unwrap();
    project
}

#[allow(dead_code)]
pub fn layout_context(session: &nodecraft_engine::Session) -> nodecraft_engine::layout_cmds::LayoutContext {
    use nodecraft_graph::layout::Extent;
    let selection = vec![node_id(1), node_id(2)];
    nodecraft_engine::layout_cmds::LayoutContext {
        project: session.document().id(),
        canvas: canvas(),
        revision: session.revision(),
        extents: selection.iter().map(|id| Extent { id: *id, width: 320.0, height: 220.0, left: 0.0, top: 22.5, right: 10.0, bottom: 10.0 }).collect(),
        selection,
        gap: 64.0,
        group_frame: Default::default(),
        card_layout: Default::default(),
        blocked: false,
    }
}

/// The identity of a file's storage, where the platform says it: device and inode on Unix.
/// Disk calibrations (#367) count a file met under two names once, as the disk stores it: a walk
/// isn't atomic, so a file renamed while it runs can be seen before and after the rename.
/// A directory entry's metadata read from the file itself. On Windows `DirEntry::metadata` returns
/// the size cached in the directory listing, which lags behind a file still being written, so a
/// sampler walking the tree would miss a save's temporary copy (#367). Like `DirEntry::metadata`,
/// this does not follow symlinks.
#[allow(dead_code)]
pub fn live_metadata(entry: &std::fs::DirEntry) -> std::io::Result<std::fs::Metadata> {
    std::fs::symlink_metadata(entry.path())
}

#[allow(dead_code)]
pub fn disk_identity(metadata: &std::fs::Metadata) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        None
    }
}
