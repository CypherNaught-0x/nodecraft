//! The project a new window starts with, and `file.new` puts in place of the open one: one canvas
//! holding a sample Text node.
use std::collections::BTreeMap;

use nodecraft_graph::{Canvas, Change, Position, Project};
use nodecraft_nodes::Registry;
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId, ProjectId, Value};

/// What every new project is called until it is saved.
const TITLE: &str = "Untitled";
/// What the canvas a project starts with is called.
pub const CANVAS_TITLE: &str = "Canvas";

/// A starter project with identity `id`, and its canvas.
pub fn project(kinds: &Registry, id: ProjectId) -> Result<(Project, CanvasId), Error> {
    let canvas = CanvasId::from_bytes([1; 16]);
    let mut document = Project::new(id, TITLE)?;
    Change::AddCanvas { canvas: Canvas::roomy(canvas, CANVAS_TITLE) }.apply(&mut document)?;
    let mut values = BTreeMap::new();
    values.insert("text".into(), Value::Text("A quiet forest at dawn, soft light through the trees.".into()));
    let mut node = kinds.get("source.text")?.descriptor().instantiate(NodeId::from_bytes([3; 16]), &values)?;
    node.pos = Position { x: -160.0, y: -110.0 };
    Change::AddNode { canvas, node }.apply(&mut document)?;
    Ok((document, canvas))
}

/// An identity no other project has: spending caps, saved jobs and held results are kept by it, so
/// a new project never takes over another's.
pub(crate) fn fresh_id() -> Result<ProjectId, Error> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).map_err(|_| Error::new(ErrorKind::Internal, "a new project's identity couldn't be made; try again"))?;
    Ok(ProjectId::from_bytes(id))
}
