//! The project a new window starts with, and `file.new` puts in place of the open one: one empty
//! canvas.
use nodecraft_graph::{Canvas, Change, Project};
use nodecraft_types::{CanvasId, Error, ErrorKind, ProjectId};

/// What every new project is called until it is saved.
const TITLE: &str = "Untitled";
/// What the canvas a project starts with is called.
pub const CANVAS_TITLE: &str = "Canvas";

/// A starter project with identity `id`, and its canvas.
pub fn project(id: ProjectId) -> Result<(Project, CanvasId), Error> {
    let canvas = CanvasId::from_bytes([1; 16]);
    let mut document = Project::new(id, TITLE)?;
    Change::AddCanvas { canvas: Canvas::roomy(canvas, CANVAS_TITLE) }.apply(&mut document)?;
    Ok((document, canvas))
}

/// An identity no other project has: spending caps, saved jobs and held results are kept by it, so
/// a new project never takes over another's.
pub(crate) fn fresh_id() -> Result<ProjectId, Error> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).map_err(|_| Error::new(ErrorKind::Internal, "a new project's identity couldn't be made; try again"))?;
    Ok(ProjectId::from_bytes(id))
}
