//! Which results are out of date (#211): a card whose stored result no longer matches its inputs says
//! so in its title row, and a click there quotes a refresh of that card with whatever upstream it needs. The set comes
//! from `canvas.stale`, asked once per document revision and canvas, never per frame.
//! The first card whose inputs can't be hashed says "Can't check" instead, with the engine's bounded
//! reason on hover (#254).
use super::stale::{MAX_REASON, kind, normalized};
use super::*;
use crate::card::states::{Act, Kind, Mark};

/// At most this many badges are kept; a larger report keeps the first ones.
const MAX_BADGES: usize = 4096;

pub(super) struct StaleBadges {
    session: Arc<()>,
    canvas: CanvasId,
    revision: u64,
    pub(super) nodes: BTreeSet<NodeId>,
    /// What changed about those where that can be told.
    changed: BTreeMap<NodeId, &'static str>,
    /// The first checked card whose inputs couldn't be hashed, and the hover text naming why.
    pub(super) unchecked: Option<(NodeId, String)>,
    /// What can't get past a bypassed card (#1258).
    pub(super) stuck: bypass::Stuck,
}

/// At most this many bytes of the failing card's name are shown.
const MAX_NAME: usize = 128;

/// The hover text for the report's first unhashable card, or `None` when there is none or the
/// report is malformed: every field is checked and the reason bounded and sanitised, as the
/// palette's summary does. `name` gives a card's title (or kind label); the engine's reason
/// already carries the failing card's id, so the hover names it by title, never by id again.
pub(super) fn unchecked(report: &serde_json::Value, name: impl Fn(NodeId) -> Option<String>) -> Option<(NodeId, String)> {
    let diagnostic = report.get("unknown").filter(|d| !d.is_null())?;
    let total = report.get("unknown_total").and_then(serde_json::Value::as_u64).filter(|n| *n >= 1)?;
    let uuid = |field: &str| diagnostic.get(field).and_then(serde_json::Value::as_str).filter(|s| s.len() == 36)?.parse::<NodeId>().ok();
    let node = uuid("node")?;
    let cause = uuid("cause")?;
    let category = diagnostic.get("kind").and_then(serde_json::Value::as_str).and_then(kind)?;
    let reason = diagnostic.get("reason").and_then(serde_json::Value::as_str).filter(|s| s.len() <= MAX_REASON)?;
    let mut text = String::new();
    text.push_str("Can't check whether this result matches its inputs, so it may be out of date. ");
    if cause == node {
        text.push_str("This card");
    } else if let Some(title) = name(cause).filter(|t| !t.trim().is_empty()) {
        text.push_str("Upstream card \u{201c}");
        let mut bytes = 0;
        for c in title.chars() {
            bytes += c.len_utf8();
            if bytes > MAX_NAME {
                text.push('\u{2026}');
                break;
            }
            normalized(&mut text, c.encode_utf8(&mut [0; 4])).ok()?;
        }
        text.push('\u{201d}');
    } else {
        text.push_str("An upstream card");
    }
    text.push_str(" failed (");
    text.push_str(category);
    text.push_str("): ");
    normalized(&mut text, reason).ok()?;
    match total.saturating_sub(1) {
        0 => {}
        1 => text.push_str("\n1 more result can't be checked either; List stale results reports them."),
        others => text.push_str(&format!("\n{others} more results can't be checked either; List stale results reports them.")),
    }
    Some((node, text))
}

impl NodeCraftApp {
    /// Asks the engine which cards are stale when the document or canvas changed since last
    /// asked. A failed check shows no badges rather than guessing.
    pub(super) fn refresh_stale_badges(&mut self) {
        let session = self.session.view_identity();
        let revision = self.session.revision();
        if self.stale_badges.as_ref().is_some_and(|b| Arc::ptr_eq(&b.session, &session) && b.canvas == self.canvas && b.revision == revision) {
            return;
        }
        let (nodes, unchecked) = match self.session.dispatch("canvas.stale", &json!({"canvas": self.canvas})) {
            Ok(report) => (
                report
                    .get("nodes")
                    .and_then(serde_json::Value::as_array)
                    .map(|nodes| nodes.iter().take(MAX_BADGES).filter_map(|id| serde_json::from_value::<NodeId>(id.clone()).ok()).collect())
                    .unwrap_or_default(),
                unchecked(&report, |id| {
                    let node = self.session.document().canvases().get(&self.canvas)?.nodes().get(&id)?;
                    Some(if node.title.is_empty() {
                        self.session.kinds().get(&node.kind).ok().map_or_else(|| node.kind.clone(), |kind| kind.descriptor().label.clone())
                    } else {
                        node.title.clone()
                    })
                }),
            ),
            Err(_) => (BTreeSet::new(), None),
        };
        let changed = self.session.document().canvases().get(&self.canvas).map(|canvas| changes(canvas, &nodes)).unwrap_or_default();
        let stuck = self.session.document().canvases().get(&self.canvas).map(|canvas| bypass::Stuck::of(canvas, self.session.kinds())).unwrap_or_default();
        self.stale_badges = Some(StaleBadges { session, canvas: self.canvas, revision, nodes, changed, unchecked, stuck });
    }
}

impl StaleBadges {
    /// What changed since `node`'s result was made; `None` when it still matches.
    pub(super) fn changed(&self, node: NodeId) -> Option<&'static str> {
        self.nodes.contains(&node).then(|| self.changed.get(&node).copied().unwrap_or("An input or a setting changed"))
    }
}

/// What changed about the stale cards `nodes`, where the canvas and what was recorded with each result
/// say so for certain.
fn changes(canvas: &Canvas, nodes: &BTreeSet<NodeId>) -> BTreeMap<NodeId, &'static str> {
    use nodecraft_nodes::generation::{MODEL, PROMPT};
    let mut changed = BTreeMap::new();
    for (id, node) in nodes.iter().filter_map(|id| Some((id, canvas.nodes().get(id)?))) {
        let Some(made) = node.active.and_then(|active| node.history.iter().find(|result| result.id == active)) else { continue };
        let Some(settings) = made.settings.first() else { continue };
        let now = |name: &str| match node.params.get(name) {
            Some(Value::Text(text)) => Some(text.as_str()),
            _ => None,
        };
        if settings.catalog.as_ref().zip(now(MODEL)).is_some_and(|(then, now)| then.model != now) {
            changed.insert(*id, "The model changed");
            continue;
        }
        // A prompt that names Elements or cards was sent with them spelt out.
        let sent = settings.inputs.iter().find(|input| input.role == PROMPT).map(|input| &input.value);
        if let (Some(Value::Text(sent)), Some(now)) = (sent, now(PROMPT))
            && sent != now
            && !now.contains(['#', '@'])
        {
            changed.insert(*id, "The prompt changed");
        }
    }
    for edge in canvas.edges().values().filter(|edge| nodes.contains(&edge.to.node)) {
        if edge.to.port == PROMPT {
            changed.remove(&edge.to.node);
        }
        if nodes.contains(&edge.from.node) {
            changed.insert(edge.to.node, "A card before it is out of date");
        }
    }
    changed
}

/// What a stale card says.
pub(super) fn stale_mark() -> Mark {
    Mark {
        kind: Kind::Stale,
        word: "Out of date".into(),
        said: "Stale result: refresh".into(),
        about: "This result no longer matches its inputs. Click to refresh it.".into(),
        act: Some(Act::Refresh),
    }
}

/// What a card whose inputs can't be checked says, with `why` naming the failing input and the reason.
/// It offers no refresh: a run would hit the same failure.
pub(super) fn unchecked_mark(why: &str) -> Mark {
    Mark { kind: Kind::Unchecked, word: "Can't check".into(), said: "Inputs can't be checked".into(), about: why.to_owned().into(), act: None }
}
