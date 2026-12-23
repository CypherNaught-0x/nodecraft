//! Masks that drifted (#546): one whose image changed since its strokes were painted says so in its
//! title row, and a click there opens the mask editor, where the strokes are kept or fitted. The set comes
//! from `mask.status`, asked once per document revision and canvas, never per frame.
use super::*;
use crate::card::states::{Act, Kind, Mark};

/// At most this many badges are kept; the engine lists no more.
const MAX_BADGES: usize = 4096;

/// How a mask's strokes relate to the image under it, as `mask.status` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Drift {
    /// The image changed but kept its shape.
    Changed,
    /// The image changed shape: a run using the mask is blocked until the strokes are kept or fitted.
    Reshaped,
}

pub(super) struct MaskBadges {
    session: Arc<()>,
    canvas: CanvasId,
    revision: u64,
    pub(super) masks: BTreeMap<NodeId, Drift>,
}

impl NodeCraftApp {
    /// Asks the engine which masks drifted from their image when the document or canvas changed
    /// since last asked. A failed check shows no badges rather than guessing.
    pub(super) fn refresh_mask_badges(&mut self) {
        let session = self.session.view_identity();
        let revision = self.session.revision();
        if self.mask_badges.as_ref().is_some_and(|b| Arc::ptr_eq(&b.session, &session) && b.canvas == self.canvas && b.revision == revision) {
            return;
        }
        let masks = match self.session.dispatch("mask.status", &json!({"canvas": self.canvas})) {
            Ok(report) => report
                .get("masks")
                .and_then(serde_json::Value::as_array)
                .map(|masks| {
                    masks
                        .iter()
                        .take(MAX_BADGES)
                        .filter_map(|m| {
                            let id = serde_json::from_value::<NodeId>(m.get("id")?.clone()).ok()?;
                            let drift = match m.get("binding")?.as_str()? {
                                "changed" => Drift::Changed,
                                "reshaped" => Drift::Reshaped,
                                _ => return None,
                            };
                            Some((id, drift))
                        })
                        .collect()
                })
                .unwrap_or_default(),
            Err(_) => BTreeMap::new(),
        };
        self.mask_badges = Some(MaskBadges { session, canvas: self.canvas, revision, masks });
    }
}

impl Drift {
    /// What the mask's card says.
    pub(super) fn mark(self) -> Mark {
        let (word, said, about) = match self {
            Self::Changed => (
                "Image changed",
                "Mask image changed: check the strokes",
                "The image under this mask changed since it was painted. Click to check the strokes still cover the right area.",
            ),
            Self::Reshaped => (
                "Image reshaped",
                "Mask image reshaped: keep or fit the strokes",
                "The image under this mask changed shape, so its strokes would stretch. Click to keep them or fit them onto the new image.",
            ),
        };
        Mark { kind: Kind::Drifted(self == Self::Reshaped), word: word.into(), said: said.into(), about: about.into(), act: Some(Act::Mask) }
    }
}
