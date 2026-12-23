//! Atomic selected-node layout using a revision-stamped, scoped host geometry capability.
use crate::commands::{CommandSpec, Context, Effect, Phase, params};
use nodecraft_graph::{
    CardLayout, Change, Changeset, Field, MAX_CHANGES,
    layout::{self, Arranged, Extent, GroupFrame, Mode},
};
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId, ProjectId};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
/// A trusted host computes actual-instance logical geometry at reference zoom 1.0, including
/// decoration insets; camera zoom must never affect persistent positions. The engine enforces the
/// document stamp, exact selection membership, counts and all numeric/output bounds.
#[derive(Clone, Debug)]
pub struct LayoutContext {
    pub project: ProjectId,
    pub canvas: CanvasId,
    pub revision: u64,
    pub selection: Vec<NodeId>,
    pub extents: Vec<Extent>,
    pub gap: f64,
    /// What the frames of groups leave free around their cards.
    pub group_frame: GroupFrame,
    /// The card layout the extents were measured for.
    pub card_layout: CardLayout,
    pub blocked: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum LayoutMode {
    Grid,
    Layered,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    mode: LayoutMode,
    #[serde(default, deserialize_with = "columns")]
    columns: Option<usize>,
    /// The nodes to arrange when the caller has no selection to point at (agents, #360). The
    /// host builds its geometry for exactly these; absent means the host's current selection.
    #[serde(default, deserialize_with = "nodes")]
    nodes: Option<Vec<NodeId>>,
    /// How tall the canvas's cards may be from then on, set in the same step as they are arranged for
    /// it. The host measures them so.
    #[serde(default)]
    card_layout: Option<CardLayout>,
}
/// The card layout a trusted host should measure for, when the params ask for one.
pub fn requested_card_layout(value: &Value) -> Option<CardLayout> {
    serde_json::from_value(value.get("card_layout")?.clone()).ok()
}
/// The explicit `nodes` a trusted host should measure, when the params name them. The engine
/// checks them again against the host's geometry; this only tells the host what to measure.
pub fn requested_nodes(value: &Value) -> Option<Vec<NodeId>> {
    let nodes = value.get("nodes")?.as_array()?;
    if nodes.len() > MAX_CHANGES {
        return None;
    }
    nodes.iter().map(|id| serde_json::from_value(id.clone()).ok()).collect()
}
fn nodes<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<NodeId>>, D::Error> {
    Vec::<NodeId>::deserialize(d).map(Some)
}
fn columns<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<usize>, D::Error> {
    usize::deserialize(d).map(Some)
}
/// A checked request: what the host measured, the canvas, and what to do.
type Checked<'a> = (&'a LayoutContext, &'a nodecraft_graph::Canvas, Mode, Option<usize>, Option<CardLayout>);
fn preflight<'a>(c: &'a Context<'_>, value: &Value) -> Result<Checked<'a>, Error> {
    c.editable()?;
    let p: Params = params(value)?;
    let host = c.resources.require::<LayoutContext>()?;
    let conflict = |m| Error::new(ErrorKind::Conflict, m);
    if host.project != c.document.id() || host.revision != c.revision {
        return Err(conflict("layout geometry is stale; refresh the live canvas"));
    }
    if host.blocked {
        return Err(conflict("finish the active editor or gesture before formatting"));
    }
    let canvas = c.document.canvases().get(&host.canvas).ok_or_else(|| conflict("layout canvas is unavailable"))?;
    // Preflight before copying vectors/building adjacency or sets.
    let n = host.selection.len();
    if !(2..=MAX_CHANGES).contains(&n) || n > canvas.nodes().len() || host.extents.len() != n {
        return Err(conflict("select at least two nodes with complete current geometry"));
    }
    let selected: BTreeSet<_> = host.selection.iter().copied().collect();
    if selected.len() != n || selected.iter().any(|id| !canvas.nodes().contains_key(id)) {
        return Err(conflict("layout selection is invalid"));
    }
    if let Some(nodes) = &p.nodes
        && (nodes.len() != n || nodes.iter().collect::<BTreeSet<_>>() != selected.iter().collect())
    {
        return Err(conflict("layout geometry does not match the requested nodes"));
    }
    let metrics: BTreeSet<_> = host.extents.iter().map(|e| e.id).collect();
    if metrics != selected {
        return Err(conflict("layout geometry does not match selection"));
    }
    let layout = p.card_layout.filter(|layout| *layout != canvas.card_layout());
    if p.card_layout.unwrap_or(canvas.card_layout()) != host.card_layout {
        return Err(conflict("layout geometry was measured for other card heights"));
    }
    // It changes every card's height, so none may be left where it was.
    if layout.is_some() && n != canvas.nodes().len() {
        return Err(conflict("card heights change on the whole canvas: name all of its nodes, or leave out card_layout"));
    }
    let mode = match p.mode {
        LayoutMode::Grid => Mode::Grid,
        LayoutMode::Layered => Mode::Layered,
    };
    layout::validate_input(canvas, &host.extents, mode, p.columns, host.gap)?;
    Ok((host, canvas, mode, p.columns, layout))
}
#[cfg(test)]
thread_local! { static ARRANGEMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
fn run(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let (host, canvas, mode, columns, card_layout) = preflight(c, value)?;
    if c.phase == Phase::Preview {
        // Availability admits structure only; Dispatch retains normal staged persistence admission.
        return Ok(Effect::None { result: Value::Null });
    }
    #[cfg(test)]
    ARRANGEMENTS.with(|n| n.set(n.get() + 1));
    // Where all cards move, none may be moved out of its group.
    let Arranged { cards, groups } = if host.extents.len() == canvas.nodes().len() && !canvas.fields().is_empty() {
        layout::arrange_all(canvas, &host.extents, mode, columns, host.gap, host.group_frame)?
    } else {
        Arranged { cards: layout::arrange(canvas, &host.extents, mode, columns, host.gap)?, groups: Vec::new() }
    };
    let result = json!({"moved":cards.len()});
    if cards.is_empty() && groups.is_empty() && card_layout.is_none() {
        return Ok(Effect::None { result });
    }
    let heights = card_layout.map(|layout| Change::SetCanvasCardLayout { canvas: host.canvas, layout });
    let cards = cards.into_iter().map(|(id, pos)| Change::MoveNode { canvas: host.canvas, id, pos });
    let frames = groups.into_iter().filter_map(|(id, rect)| {
        let field = Field { rect, ..canvas.fields().get(&id)?.clone() };
        Some(Change::PutField { canvas: host.canvas, field })
    });
    let changes = Changeset::new(heights.into_iter().chain(cards).chain(frames).collect());
    Ok(Effect::Edit { changes, result, gesture: None })
}
fn enabled(c: &Context<'_>, v: &Value) -> Result<(), Error> {
    // Advisory structural admission: arrange/output range and transaction validation happen
    // exactly once during dispatch. Menu queries never clone the project or rank the DAG.
    preflight(c, v)?;
    Ok(())
}
fn schema() -> Value {
    json!({"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"mode":{"type":"string","enum":["grid","layered"]},"columns":{"type":"integer","minimum":1,"maximum":MAX_CHANGES},"nodes":{"type":"array","items":{"type":"string","format":"uuid"},"minItems":2,"maxItems":MAX_CHANGES,"uniqueItems":true,"description":"Nodes on the shown canvas to arrange; absent means the current selection"},"card_layout":{"type":"string","enum":["compact","roomy"],"description":"How tall the cards of the canvas may be from then on; needs all of its nodes"}},"required":["mode"],"additionalProperties":false,"allOf":[{"if":{"properties":{"mode":{"const":"layered"}}},"then":{"not":{"required":["columns"]}}}]})
}
pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "canvas.auto_format",
        label: "Format selection",
        shortcut: None,
        alternate_shortcuts: &[],
        input_schema: schema,
        params_doc: "{mode:grid|layered,columns?:integer,nodes?:[uuid],card_layout?:compact|roomy}; atomic layout of `nodes` on the shown canvas (agents: name them rather than relying on the selection), else of the selection, using current host geometry; columns is grid-only. card_layout also sets how tall this canvas's cards may be (see canvas.set_card_layout) and arranges them for that, in the same undo step; it needs every node of the canvas. When every node is named, each field stays together: its nodes are arranged inside it, its frame is fitted to them, and it is placed as one (columns then counts it as one). Otherwise fields stay where they are.",
        enabled,
        run,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;
    use nodecraft_graph::{Canvas, Node, Project};
    #[test]
    fn thousand_selected_repeated_enabled_checks_never_arrange_or_preview_edits() {
        let canvas = CanvasId::from_bytes([1; 16]);
        let mut project = Project::new(ProjectId::from_bytes([2; 16]), "Admission").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
        let ids: Vec<_> = (0u128..1000).map(|n| NodeId::from_bytes(n.to_le_bytes())).collect();
        Changeset::new(ids.iter().map(|id| Change::AddNode { canvas, node: Node::new(*id, "test.text") }).collect()).apply(&mut project).unwrap();
        let mut session = Session::new(project).unwrap();
        session.swap_resource(Some(LayoutContext {
            project: session.document().id(),
            canvas,
            revision: 0,
            selection: ids.clone(),
            extents: ids.iter().map(|id| Extent { id: *id, width: 320.0, height: 220.0, left: 0.0, top: 24.0, right: 16.0, bottom: 8.0 }).collect(),
            gap: 64.0,
            group_frame: Default::default(),
            card_layout: CardLayout::Compact,
            blocked: false,
        }));
        ARRANGEMENTS.with(|n| n.set(0));
        for _ in 0..20 {
            for mode in ["grid", "layered"] {
                session.enabled("canvas.auto_format", &json!({"mode":mode})).unwrap();
            }
        }
        ARRANGEMENTS.with(|n| assert_eq!(n.get(), 0));
        assert_eq!(session.revision(), 0);
        session.dispatch("canvas.auto_format", &json!({"mode":"grid"})).unwrap();
        ARRANGEMENTS.with(|n| assert_eq!(n.get(), 1));
        assert_eq!(session.revision(), 1);
    }
    #[test]
    fn named_nodes_must_be_exactly_what_the_host_measured() {
        let canvas = CanvasId::from_bytes([1; 16]);
        let mut project = Project::new(ProjectId::from_bytes([2; 16]), "Named").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
        let ids: Vec<_> = (0u128..3).map(|n| NodeId::from_bytes(n.to_le_bytes())).collect();
        Changeset::new(ids.iter().map(|id| Change::AddNode { canvas, node: Node::new(*id, "test.text") }).collect()).apply(&mut project).unwrap();
        let mut session = Session::new(project).unwrap();
        let measured = &ids[..2];
        session.swap_resource(Some(LayoutContext {
            project: session.document().id(),
            canvas,
            revision: 0,
            selection: measured.to_vec(),
            extents: measured.iter().map(|id| Extent { id: *id, width: 320.0, height: 220.0, left: 0.0, top: 24.0, right: 16.0, bottom: 8.0 }).collect(),
            gap: 64.0,
            group_frame: Default::default(),
            card_layout: CardLayout::Compact,
            blocked: false,
        }));
        // A host that measured something else than the caller named must not move either set.
        for nodes in [json!(ids), json!([ids[0], ids[2]]), json!([ids[0], ids[0]])] {
            let error = session.dispatch("canvas.auto_format", &json!({"mode":"grid","nodes":nodes})).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Conflict, "{nodes}");
        }
        assert_eq!(session.revision(), 0);
        session.dispatch("canvas.auto_format", &json!({"mode":"grid","nodes":[ids[1], ids[0]]})).unwrap();
        assert_eq!(session.revision(), 1);
        assert_eq!(requested_nodes(&json!({"nodes":[ids[1]]})), Some(vec![ids[1]]));
        assert_eq!(requested_nodes(&json!({"nodes":["not an id"]})), None);
        assert_eq!(requested_nodes(&json!({"mode":"grid"})), None);
    }
    #[test]
    fn tidying_a_whole_canvas_changes_its_card_heights_in_the_same_step() {
        let canvas = CanvasId::from_bytes([1; 16]);
        let mut project = Project::new(ProjectId::from_bytes([2; 16]), "Tidy").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
        let ids: Vec<_> = (0u128..3).map(|n| NodeId::from_bytes(n.to_le_bytes())).collect();
        Changeset::new(ids.iter().map(|id| Change::AddNode { canvas, node: Node::new(*id, "test.text") }).collect()).apply(&mut project).unwrap();
        let mut session = Session::new(project).unwrap();
        let measured = |session: &Session, ids: &[NodeId], card_layout| LayoutContext {
            project: session.document().id(),
            canvas,
            revision: session.revision(),
            selection: ids.to_vec(),
            extents: ids.iter().map(|id| Extent { id: *id, width: 320.0, height: 220.0, left: 0.0, top: 24.0, right: 16.0, bottom: 8.0 }).collect(),
            gap: 64.0,
            group_frame: Default::default(),
            card_layout,
            blocked: false,
        };
        let ask = json!({"mode": "grid", "card_layout": "roomy"});
        assert_eq!(requested_card_layout(&ask), Some(CardLayout::Roomy));
        assert_eq!(requested_card_layout(&json!({"card_layout": 3})), None);
        // Part of the canvas, or heights measured for the other layout: nothing changes.
        for (some, layout) in [(&ids[..2], CardLayout::Roomy), (&ids[..], CardLayout::Compact)] {
            let host = measured(&session, some, layout);
            session.swap_resource(Some(host));
            assert_eq!(session.dispatch("canvas.auto_format", &ask).unwrap_err().kind, ErrorKind::Conflict);
        }
        assert_eq!(session.revision(), 0);
        let host = measured(&session, &ids, CardLayout::Roomy);
        session.swap_resource(Some(host));
        session.dispatch("canvas.auto_format", &ask).unwrap();
        let now = |session: &Session| session.document().canvases().get(&canvas).unwrap().clone();
        assert_eq!((now(&session).card_layout(), session.revision()), (CardLayout::Roomy, 1));
        assert!(now(&session).nodes().values().any(|node| node.pos != Default::default()));
        session.dispatch("edit.undo", &json!({})).unwrap();
        assert_eq!(now(&session).card_layout(), CardLayout::Compact);
        assert!(now(&session).nodes().values().all(|node| node.pos == Default::default()), "one step takes back both");
    }
}
