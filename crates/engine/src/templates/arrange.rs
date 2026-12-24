//! Room for the cards of a template. One published before cards were as tall as what they show has them
//! 270 points below one another, on top of each other by now, and some with their wires running backwards.
//! A published version never changes, so its cards are arranged when it is added, as **Tidy up** would.
use crate::Session;
use crate::card_layout_cmds::{CARD_STEP, SOURCE_STEP};
use nodecraft_graph::layout::{self, Arranged, Extent, GroupFrame, Mode};
use nodecraft_graph::{Canvas, CanvasKind, CardLayout, Change, Field, Position};
use nodecraft_nodes::Category;
use nodecraft_types::NodeId;

/// What the window says about the size of cards that aren't in the project yet. Without it, as headless, they
/// get the room any card needs.
#[derive(Clone, Copy)]
pub struct CardSizes {
    /// The cards of a canvas on its way into the project, on a roomy one.
    pub measure: fn(&Session, &Canvas) -> Vec<Extent>,
    pub gap: f64,
    pub group_frame: GroupFrame,
}

/// Between cards of an estimated size; their heights hold some already.
const GAP: f64 = 40.0;
/// How wide a card is, a little more than it is drawn. Published rows have them 350 apart.
const WIDTH: f64 = 340.0;

fn estimated(session: &Session, canvas: &Canvas) -> Vec<Extent> {
    let height = |kind: &str| match session.kinds().get(kind).map(|kind| kind.descriptor().category) {
        Ok(Category::Source | Category::Structure) => SOURCE_STEP,
        _ => CARD_STEP,
    };
    let extent = |node: &nodecraft_graph::Node| Extent {
        id: node.id,
        width: WIDTH,
        height: f64::from(height(&node.kind)),
        left: 0.0,
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
    };
    canvas.nodes().values().map(extent).collect()
}

/// Without wires the order is in the rows the cards were saved in. They stay, further apart.
fn rows(canvas: &Canvas, extents: &[Extent], gap: f64) -> Vec<(NodeId, Position)> {
    let mut saved: Vec<f32> = Vec::new();
    for y in canvas.nodes().values().map(|node| node.pos.y) {
        let at = saved.partition_point(|above| *above < y);
        if saved.get(at) != Some(&y) {
            saved.insert(at, y);
        }
    }
    let row = |pos: &Position| saved.partition_point(|y| *y < pos.y);
    let cards: Vec<_> = extents.iter().filter_map(|size| Some((size, canvas.nodes().get(&size.id)?.pos))).collect();
    let mut tall = vec![0.0_f64; saved.len()];
    for (size, pos) in &cards {
        if let Some(tall) = tall.get_mut(row(pos)) {
            *tall = tall.max(size.top + size.height + size.bottom);
        }
    }
    // How far down each row goes.
    let mut top = saved.first().map_or(0.0, |y| f64::from(*y));
    let mut down = tall;
    for (tall, y) in down.iter_mut().zip(&saved) {
        let next = top + *tall + gap;
        *tall = top - f64::from(*y);
        top = next;
    }
    let moved = |(size, pos): (&Extent, Position)| {
        let down = down.get(row(&pos)).filter(|down| **down != 0.0)?;
        Some((size.id, Position { y: (f64::from(pos.y) + down) as f32, ..pos }))
    };
    cards.into_iter().filter_map(moved).collect()
}

/// What makes room on `canvas`, which comes in with the same edit. Nothing for one whose cards were arranged
/// for the height they have now, nor for a published Technique, which is pinned as it is.
pub(crate) fn changes(session: &Session, canvas: &Canvas) -> Vec<Change> {
    if canvas.card_layout() == CardLayout::Roomy || canvas.kind() != CanvasKind::Canvas {
        return Vec::new();
    }
    let sizes = CardSizes { measure: estimated, gap: GAP, group_frame: GroupFrame { padding: GAP, header: GAP, least: [WIDTH, WIDTH] } };
    let sizes = session.resource::<CardSizes>().copied().unwrap_or(sizes);
    let extents = (sizes.measure)(session, canvas);
    if extents.len() != canvas.nodes().len() {
        return Vec::new();
    }
    let arranged = if canvas.edges().is_empty() && canvas.fields().is_empty() {
        Arranged { cards: rows(canvas, &extents, sizes.gap), groups: Vec::new() }
    } else {
        let mode = if canvas.edges().is_empty() { Mode::Grid } else { Mode::Layered };
        // One that can't be arranged comes in as it was published.
        let Ok(arranged) = layout::arrange_all(canvas, &extents, mode, None, sizes.gap, sizes.group_frame) else { return Vec::new() };
        arranged
    };
    let id = canvas.id();
    let mut changes = vec![Change::SetCanvasCardLayout { canvas: id, layout: CardLayout::Roomy }];
    changes.extend(arranged.cards.into_iter().map(|(node, pos)| Change::MoveNode { canvas: id, id: node, pos }));
    for (group, rect) in arranged.groups {
        if let Some(field) = canvas.fields().get(&group) {
            changes.push(Change::PutField { canvas: id, field: Field { rect, ..field.clone() } });
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_graph::Project;
    use nodecraft_types::ProjectId;
    use serde_json::json;

    #[test]
    fn without_a_window_every_card_gets_the_room_any_of_its_sort_needs() {
        for entry in crate::templates::entries().unwrap() {
            let mut session = Session::new(Project::new(ProjectId::from_bytes([7; 16]), "Room").unwrap()).unwrap();
            session.dispatch("template.add", &json!({"id": entry.id})).unwrap();
            for canvas in session.document().canvases().values() {
                if canvas.kind() == CanvasKind::Technique {
                    let published = crate::templates::load(&entry.id).unwrap();
                    assert_eq!(canvas, &published.project.canvases()[&canvas.id()], "{}: what was published is pinned", entry.id);
                    continue;
                }
                if canvas.kind() == CanvasKind::Sheet {
                    // Its cards are in its rows.
                    continue;
                }
                let sizes = estimated(&session, canvas);
                for (n, a) in sizes.iter().enumerate() {
                    for b in sizes.iter().skip(n + 1) {
                        let [at, other] = [a, b].map(|size| canvas.nodes()[&size.id].pos);
                        let beside = f64::from((at.x - other.x).abs()) >= WIDTH;
                        let below = f64::from((at.y - other.y).abs()) >= if at.y < other.y { a.height } else { b.height };
                        assert!(beside || below, "{}: {at:?} and {other:?}", entry.id);
                    }
                }
                assert!(canvas.edges().values().all(|edge| canvas.nodes()[&edge.from.node].pos.x < canvas.nodes()[&edge.to.node].pos.x), "{}", entry.id);
            }
        }
    }

    #[test]
    fn a_canvas_arranged_for_tall_cards_is_left_as_it_is() {
        let entry = crate::templates::entries().unwrap().into_iter().find(|entry| entry.id == "storyboard").unwrap();
        let mut project = crate::templates::load("storyboard").unwrap().project;
        let session = Session::new(Project::new(ProjectId::from_bytes([7; 16]), "Room").unwrap()).unwrap();
        assert!(changes(&session, &project.canvases()[&entry.canvas]).len() > 1);
        Change::SetCanvasCardLayout { canvas: entry.canvas, layout: CardLayout::Roomy }.apply(&mut project).unwrap();
        assert!(changes(&session, &project.canvases()[&entry.canvas]).is_empty());
    }
}
