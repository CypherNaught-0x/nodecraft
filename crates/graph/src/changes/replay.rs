//! Replays a recorded run of changesets on one document.
//!
//! A single edit is staged on a copy so that a refused one leaves the document untouched. Doing
//! that for every edit of a long recording copies the whole project thousands of times. Here the
//! edits go straight onto one draft, and a copy from a little earlier, with the changesets since,
//! is what a refused one is undone from.
use super::*;

/// How many changesets, or how many recorded bytes of them, are kept before the copy moves on.
const KEPT: usize = 64;
const KEPT_BYTES: usize = 8 * 1024 * 1024;

pub struct Replay {
    draft: Project,
    /// The document before everything in `since`.
    earlier: Project,
    since: Vec<Changeset>,
    bytes: usize,
}

impl Replay {
    pub fn new(project: Project) -> Self {
        Self { earlier: project.clone(), draft: project, since: Vec::new(), bytes: 0 }
    }

    pub fn document(&self) -> &Project {
        &self.draft
    }

    pub fn into_document(self) -> Project {
        self.draft
    }

    /// Applies the next changeset with the same checks as [`Changeset::apply`]. A refused one
    /// leaves the document as it was. `bytes` is about what the changeset takes in memory.
    pub fn apply(&mut self, changes: Changeset, bytes: usize) -> Result<(), Error> {
        if self.since.len() >= KEPT || self.bytes.saturating_add(bytes) > KEPT_BYTES {
            self.earlier = self.draft.clone();
            self.since.clear();
            self.bytes = 0;
        }
        if needs_pin_certification(&changes.changes, &self.draft) {
            // Proving that undo restores a comment's pin needs copies of its own.
            self.draft = Changeset::prepare_certified(&changes.changes, &self.draft, validate::MAX_CHANGESET_BYTES)?.document;
        } else if let Err(error) = stage_once(&changes.changes, &mut self.draft, validate::MAX_CHANGESET_BYTES) {
            self.rebuild()?;
            return Err(error);
        }
        self.since.push(changes);
        self.bytes = self.bytes.saturating_add(bytes);
        Ok(())
    }

    /// Takes the last applied changeset back, for a caller whose own checks refused the result.
    pub fn take_back(&mut self) -> Result<(), Error> {
        self.since.pop().ok_or_else(|| validate::invalid("nothing was replayed"))?;
        self.rebuild()
    }

    fn rebuild(&mut self) -> Result<(), Error> {
        let mut draft = self.earlier.clone();
        for changes in &self.since {
            stage_once(&changes.changes, &mut draft, validate::MAX_CHANGESET_BYTES)?;
        }
        self.draft = draft;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(n: u8) -> NodeId {
        NodeId::from_bytes([n; 16])
    }
    fn start() -> (Project, CanvasId) {
        let canvas = CanvasId::from_bytes([1; 16]);
        let mut project = Project::new(ProjectId::from_bytes([0; 16]), "Replay").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
        Change::AddNode { canvas, node: Node::new(node(1), "source.text") }.apply(&mut project).unwrap();
        (project, canvas)
    }

    #[test]
    fn a_long_replay_matches_applying_each_changeset_alone() {
        let (project, canvas) = start();
        let mut expected = project.clone();
        let mut replay = Replay::new(project);
        for step in 0..(KEPT as u32 * 2 + 5) {
            let changes = Changeset::new(vec![
                Change::MoveNode { canvas, id: node(1), pos: Position { x: step as f32, y: 1.0 } },
                Change::SetProjectTitle { title: format!("Step {step}") },
            ]);
            changes.apply(&mut expected).unwrap();
            replay.apply(changes, 100).unwrap();
            assert_eq!(replay.document(), &expected);
        }
        assert_eq!(replay.into_document(), expected);
    }

    #[test]
    fn a_refused_changeset_leaves_nothing_of_itself_behind() {
        let (project, canvas) = start();
        for before in [0, 1, KEPT - 1, KEPT, KEPT + 1] {
            let mut replay = Replay::new(project.clone());
            for step in 0..before {
                replay.apply(Changeset::new(vec![Change::SetProjectTitle { title: format!("Step {step}") }]), 10).unwrap();
            }
            let kept = replay.document().clone();
            // The first two are applied to the draft before the third is refused.
            let refused = Changeset::new(vec![
                Change::SetProjectTitle { title: "Never".into() },
                Change::AddNode { canvas, node: Node::new(node(2), "source.text") },
                Change::RemoveNode { canvas, id: node(9) },
            ]);
            assert!(replay.apply(refused, 10).is_err());
            assert_eq!(replay.document(), &kept, "after {before}");
            replay.apply(Changeset::new(vec![Change::SetProjectTitle { title: "After".into() }]), 10).unwrap();
            assert_eq!(replay.document().title(), "After");
            replay.take_back().unwrap();
            assert_eq!(replay.document(), &kept);
        }
    }

    #[test]
    fn a_comment_pin_is_still_proven_and_a_replay_with_nothing_has_nothing_to_take_back() {
        let (project, canvas) = start();
        let root = CommentId::from_bytes([3; 16]);
        let mut replay = Replay::new(project);
        assert!(replay.take_back().is_err());
        replay.apply(Changeset::new(vec![Change::PutComment { canvas, comment: Comment::new(root, "Root", Position::default()) }]), 10).unwrap();
        let pin = Changeset::new(vec![
            Change::SetCommentPin { canvas, id: root, node: Some(node(2)), pos: Position { x: 1.0, y: 2.0 } },
            Change::AddNode { canvas, node: Node::new(node(2), "source.text") },
        ]);
        let mut expected = replay.document().clone();
        pin.apply(&mut expected).unwrap();
        replay.apply(pin, 10).unwrap();
        assert_eq!(replay.document(), &expected);
    }
}
