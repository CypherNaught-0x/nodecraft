//! Noodles: the bezier connections between an output port and an input port.
//!
//! Pure geometry and graph lookups, shared by painting and hit testing. All positions are world
//! coordinates unless a name says otherwise.
use egui::{Pos2, Rect, Vec2};
use nodecraft_graph::{Canvas, Endpoint, Node, Project};
use nodecraft_types::{EdgeId, PortType};

/// Line segments per noodle for hit testing and box selection.
pub const SAMPLES: usize = 24;
/// Horizontal pull of a control point where the ends aren't far apart sideways, so that steep and
/// backward noodles still leave and arrive sideways.
pub const MIN_PULL: f32 = 60.0;
/// No pull is more than this much of the way between the ends, or a short noodle would be mostly hook.
const PULL_OF_WAY: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Side {
    Input,
    Output,
}

/// The middle of the first row of ports, under a card's title row, from the card's top.
pub const FIRST_ROW: f32 = 52.0;
/// How tall a row of ports is.
pub const ROW: f32 = 24.0;

/// How tall a card is that holds nothing but its title and `rows` rows of ports.
pub fn rows_height(rows: usize) -> f32 {
    rows_bottom(rows) + 4.0
}

/// Where the rows of ports end, from the card's top; without any, where its title row does.
pub fn rows_bottom(rows: usize) -> f32 {
    // Between the title row and the first of them there are four points.
    if rows == 0 { FIRST_ROW - ROW / 2.0 - 4.0 } else { FIRST_ROW + ROW * (rows as f32 - 0.5) }
}

/// Where port `index` of `count` sits on a card's edge: inputs on the left, outputs on the right, each on
/// its row under the title. Nothing else about a card moves them. The only place that knows.
pub fn anchor(card: Rect, side: Side, index: usize, count: usize) -> Pos2 {
    let x = match side {
        Side::Input => card.left(),
        Side::Output => card.right(),
    };
    Pos2::new(x, card.top() + FIRST_ROW + ROW * index.min(count.saturating_sub(1)) as f32)
}

/// The anchor of a named port on `node`, given its card rect.
pub fn port_anchor(node: &Node, card: Rect, side: Side, port: &str) -> Option<Pos2> {
    let ports = match side {
        Side::Input => &node.inputs,
        Side::Output => &node.outputs,
    };
    ports.iter().position(|p| p.name == port).map(|index| anchor(card, side, index, ports.len()))
}

/// Control points of the cubic bezier from an output anchor to an input anchor. Its bend grows with the
/// way between them, from none at all to its full size at twice [`MIN_PULL`].
pub fn bezier(from: Pos2, to: Pos2) -> [Pos2; 4] {
    let least = (from.distance(to) * PULL_OF_WAY).min(MIN_PULL);
    let pull = ((to.x - from.x).abs() * 0.5).max(least);
    [from, from + Vec2::new(pull, 0.0), to - Vec2::new(pull, 0.0), to]
}

/// The point a fraction `t` (0 to 1) along the curve.
pub fn point(curve: &[Pos2; 4], t: f32) -> Pos2 {
    let [a, b, c, d] = *curve;
    let u = 1.0 - t;
    let v = a.to_vec2() * (u * u * u) + b.to_vec2() * (3.0 * u * u * t) + c.to_vec2() * (3.0 * u * t * t) + d.to_vec2() * (t * t * t);
    v.to_pos2()
}

/// Evenly spaced points along the curve, both ends included.
pub fn samples(curve: &[Pos2; 4]) -> impl Iterator<Item = Pos2> + '_ {
    (0..=SAMPLES).map(move |i| point(curve, i as f32 / SAMPLES as f32))
}

/// Distance from `p` to the curve, measured on its sampled polyline.
pub fn distance(curve: &[Pos2; 4], p: Pos2) -> f32 {
    let points: Vec<Pos2> = samples(curve).collect();
    points.windows(2).filter_map(|w| Some(segment_distance(*w.first()?, *w.get(1)?, p))).fold(f32::INFINITY, f32::min)
}

/// A curve one can go along by its length.
pub struct Measured {
    curve: [Pos2; 4],
    /// How long it is up to each of its samples.
    up_to: Vec<f32>,
}

/// Into how many parts of `t` a curve is measured.
const PARTS: usize = 48;

impl Measured {
    pub fn of(curve: &[Pos2; 4]) -> Self {
        let (mut last, mut sum) = (point(curve, 0.0), 0.0);
        let up_to = (0..=PARTS).map(|i| {
            let next = point(curve, i as f32 / PARTS as f32);
            sum += last.distance(next);
            last = next;
            sum
        });
        Self { curve: *curve, up_to: up_to.collect() }
    }

    pub fn length(&self) -> f32 {
        self.up_to.last().copied().unwrap_or(0.0)
    }

    /// The `t` at which the curve is `way` long.
    fn at(&self, way: f32) -> f32 {
        let next = self.up_to.partition_point(|sum| *sum < way);
        let Some(before) = next.checked_sub(1).and_then(|i| self.up_to.get(i)) else { return 0.0 };
        let Some(after) = self.up_to.get(next) else { return 1.0 };
        ((next - 1) as f32 + (way - before) / (after - before).max(f32::MIN_POSITIVE)) / PARTS as f32
    }

    /// The part of the curve from one length along it to another, as points close enough to look round.
    /// Empty where that is all before its start or past its end.
    pub fn between(&self, from: f32, to: f32) -> Vec<Pos2> {
        const STEPS: usize = 8;
        let (from, to) = (from.max(0.0), to.min(self.length()));
        if from >= to {
            return Vec::new();
        }
        let (start, end) = (self.at(from), self.at(to));
        (0..=STEPS).map(|i| point(&self.curve, start + (end - start) * i as f32 / STEPS as f32)).collect()
    }
}

fn segment_distance(a: Pos2, b: Pos2, p: Pos2) -> f32 {
    let ab = b - a;
    let len = ab.length_sq();
    let t = if len > 0.0 { ((p - a).dot(ab) / len).clamp(0.0, 1.0) } else { 0.0 };
    (a + ab * t).distance(p)
}

/// Whether the curve's sampled polyline passes through `rect`.
pub fn touches(curve: &[Pos2; 4], rect: Rect) -> bool {
    let points: Vec<Pos2> = samples(curve).collect();
    points.windows(2).any(|w| matches!(w, [a, b] if segment_hits_rect(*a, *b, rect)))
}

/// Liang–Barsky: whether segment `a`–`b` has any point inside `rect`.
fn segment_hits_rect(a: Pos2, b: Pos2, rect: Rect) -> bool {
    let d = b - a;
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [(-d.x, a.x - rect.min.x), (d.x, rect.max.x - a.x), (-d.y, a.y - rect.min.y), (d.y, rect.max.y - a.y)] {
        if p == 0.0 {
            if q < 0.0 {
                return false;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                t0 = t0.max(r);
            } else {
                t1 = t1.min(r);
            }
        }
    }
    t0 <= t1
}

/// A modality as it reads after an article: "a text", "an image".
pub fn modality_phrase(modality: nodecraft_types::Modality) -> &'static str {
    use nodecraft_types::Modality;
    match modality {
        Modality::Text => "a text",
        Modality::Image => "an image",
        Modality::Video => "a video",
        Modality::Audio => "an audio",
        Modality::Mesh => "a 3D",
        Modality::Document => "a document",
        Modality::Style => "a style",
    }
}

/// The same typing rule the document enforces: equal modality, and a list output only into a
/// list input.
pub fn compatible(output: PortType, input: PortType) -> bool {
    nodecraft_engine::turn_into_cmds::compatible(output, input)
}

/// A modality as a capitalised noun, for accessible names: "Image", "3D".
pub fn modality_noun(modality: nodecraft_types::Modality) -> &'static str {
    use nodecraft_types::Modality;
    match modality {
        Modality::Text => "Text",
        Modality::Image => "Image",
        Modality::Video => "Video",
        Modality::Audio => "Audio",
        Modality::Mesh => "3D",
        Modality::Document => "Document",
        Modality::Style => "Style",
    }
}

/// A port's name as a person reads it: `reference_images` is "Reference images", and a port
/// with a generic name (`out`, `in`) goes by its media type.
pub fn port_phrase(port: &nodecraft_graph::Port) -> String {
    let name = port.name.trim();
    if name.is_empty() || matches!(name, "out" | "in" | "output" | "input") {
        return modality_noun(port.port_type.modality).to_owned();
    }
    let spaced = name.replace(['_', '-', '.'], " ");
    let mut chars = spaced.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// A port's accessible name (#1109): "Image output of Generate 1", or "Prompt input of Text 2,
/// connected to Text 1" with the cards wired to it.
pub fn port_label(side: Side, port: &nodecraft_graph::Port, owner: &str, peers: &[String]) -> String {
    let side = match side {
        Side::Input => "input",
        Side::Output => "output",
    };
    let mut label = format!("{} {side} of {owner}", port_phrase(port));
    if !peers.is_empty() {
        label.push_str(", connected to ");
        label.push_str(&peers.join(", "));
    }
    label
}

/// A connection's accessible name (#1109): "Image from A to B · reference", naming the input
/// it lands on.
pub fn edge_label(modality: nodecraft_types::Modality, from: &str, to: &str, input: &nodecraft_graph::Port) -> String {
    format!("{} from {from} to {to} · {}", modality_noun(modality), port_phrase(input).to_lowercase())
}

/// Edges currently feeding `to`, in input order.
pub fn into_port<'a>(canvas: &'a Canvas, to: &Endpoint) -> Vec<&'a nodecraft_graph::Edge> {
    let mut edges: Vec<_> = canvas.edges().values().filter(|e| e.to == *to).collect();
    edges.sort_by_key(|e| e.order);
    edges
}

/// The order for a new edge into a list input: after the last one other than `except` (an edge
/// being rerouted), or `None` if exhausted.
pub fn next_order(canvas: &Canvas, to: &Endpoint, except: Option<EdgeId>) -> Option<u32> {
    into_port(canvas, to).into_iter().rev().find(|e| Some(e.id) != except).map_or(Some(0), |e| e.order.checked_add(1))
}

/// A new edge id, unique across the whole project (see [`crate::ids`]).
pub fn new_edge_id(project: &Project, from: &Endpoint, to: &Endpoint, salt: u64) -> Option<EdgeId> {
    crate::ids::edge_id(project, (from.node, &from.port, to.node, &to.port, salt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_graph::{Change, Edge, Port};
    use nodecraft_types::{CanvasId, Modality, NodeId, ProjectId};

    const C: CanvasId = CanvasId::from_bytes([1; 16]);

    fn text(many: bool) -> PortType {
        PortType { modality: Modality::Text, many }
    }
    fn end(n: u8, port: &str) -> Endpoint {
        Endpoint { node: NodeId::from_bytes([n; 16]), port: port.into() }
    }
    fn project() -> Project {
        let mut project = Project::new(ProjectId::from_bytes([2; 16]), "Wires").unwrap();
        Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
        for n in 1..=3 {
            let mut node = Node::new(NodeId::from_bytes([n; 16]), "test");
            node.inputs = vec![Port { name: "list".into(), port_type: text(true) }];
            node.outputs = vec![Port { name: "out".into(), port_type: text(false) }];
            Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
        }
        for (e, from, to, order) in [(10, 1, 2, 0), (11, 3, 2, 5)] {
            let edge = Edge { id: EdgeId::from_bytes([e; 16]), from: end(from, "out"), to: end(to, "list"), order };
            Change::Connect { canvas: C, edge }.apply(&mut project).unwrap();
        }
        project
    }

    #[test]
    fn a_measured_curve_is_gone_along_by_its_length() {
        let curve = bezier(Pos2::new(0.0, 0.0), Pos2::new(300.0, 120.0));
        let wire = Measured::of(&curve);
        assert!((Pos2::ZERO.distance(Pos2::new(300.0, 120.0))..500.0).contains(&wire.length()), "{}", wire.length());
        let along = |points: &[Pos2]| points.windows(2).map(|pair| pair[0].distance(pair[1])).sum::<f32>();
        // As long wherever it is, though the curve's own parameter runs faster in the middle.
        for from in [0.0, 60.0, 150.0, wire.length() - 40.0] {
            let part = wire.between(from, from + 40.0);
            assert!((along(&part) - 40.0).abs() < 1.5, "from {from}: {}", along(&part));
            assert!(part.iter().all(|p| distance(&curve, *p) < 1.0), "from {from}: on the wire");
        }
        let all = wire.between(-50.0, wire.length() + 50.0);
        assert_eq!((all.first(), all.last()), (Some(&curve[0]), Some(&curve[3])), "no farther than its ends");
        assert!(wire.between(-60.0, -10.0).is_empty() && wire.between(wire.length() + 1.0, wire.length() + 9.0).is_empty());
        // One without a length stays where it is, and one that leads nowhere goes wrong nowhere.
        let point = Pos2::new(5.0, 5.0);
        assert!(Measured::of(&[point; 4]).between(0.0, 10.0).iter().all(|p| p.distance(point) < 0.001));
        for bad in [f32::NAN, f32::INFINITY] {
            Measured::of(&[Pos2::ZERO, Pos2::new(bad, 0.0), Pos2::new(0.0, bad), point]).between(0.0, 10.0);
            wire.between(bad, bad);
        }
    }

    #[test]
    fn ports_sit_on_rows_under_the_title_whatever_the_card_holds() {
        for height in [rows_height(2), 90.0, 700.0] {
            let card = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(100.0, height));
            assert_eq!(anchor(card, Side::Output, 0, 1), Pos2::new(110.0, 72.0));
            assert_eq!(anchor(card, Side::Input, 0, 2), Pos2::new(10.0, 72.0), "both sides share the rows");
            assert_eq!(anchor(card, Side::Input, 1, 2), Pos2::new(10.0, 96.0));
            // Out-of-range indices clamp instead of leaving the card.
            assert_eq!(anchor(card, Side::Input, 9, 2), Pos2::new(10.0, 96.0));
            assert_eq!(anchor(card, Side::Input, usize::MAX, 0), Pos2::new(10.0, 72.0));
        }
        assert_eq!([0, 1, 2, 3].map(rows_height), [40.0, 68.0, 92.0, 116.0]);
    }

    #[test]
    fn curve_hits_and_box_touches() {
        let curve = bezier(Pos2::new(0.0, 0.0), Pos2::new(200.0, 100.0));
        assert!(distance(&curve, Pos2::new(100.0, 50.0)) < 1.0);
        assert!(distance(&curve, Pos2::new(100.0, -40.0)) > 30.0);
        assert!(touches(&curve, Rect::from_center_size(Pos2::new(100.0, 50.0), Vec2::splat(10.0))));
        // A tiny box between two samples still catches the segment through it.
        let between = point(&curve, 0.52);
        assert!(samples(&curve).all(|p| p.distance(between) > 1.0));
        assert!(touches(&curve, Rect::from_center_size(between, Vec2::splat(1.0))));
        assert!(!touches(&curve, Rect::from_center_size(Pos2::new(100.0, 200.0), Vec2::splat(10.0))));
        // Backward noodles keep a minimum pull so they turn round rather than collapse.
        let back = bezier(Pos2::new(100.0, 0.0), Pos2::new(0.0, 80.0));
        assert_eq!(back[1], Pos2::new(160.0, 0.0));
    }

    /// Every 15 degrees, back over the card included.
    fn directions() -> impl Iterator<Item = Vec2> {
        (0..24).map(|i| Vec2::angled(i as f32 * std::f32::consts::TAU / 24.0))
    }

    /// How far the curve goes past its ends, to either side.
    fn strays(curve: &[Pos2; 4]) -> f32 {
        let ends = Rect::from_two_pos(curve[0], curve[3]);
        (0..=200).map(|i| ends.distance_to_pos(point(curve, i as f32 / 200.0))).fold(0.0, f32::max)
    }

    #[test]
    fn a_short_noodle_bends_no_more_than_its_length_allows() {
        let from = Pos2::new(40.0, -7.0);
        assert_eq!(bezier(from, from), [from; 4], "nothing where it leads nowhere");
        for way in [0.5, 2.0, 5.0, 10.0, 25.0, 60.0, 119.0] {
            for direction in directions() {
                let curve = bezier(from, from + direction * way);
                assert!(strays(&curve) <= way * 0.15, "{way} {direction:?}: strays {}", strays(&curve));
                assert!(Measured::of(&curve).length() <= way * 1.35, "{way} {direction:?}: {} long", Measured::of(&curve).length());
                if direction.x >= 0.71 {
                    assert!(strays(&curve) < 0.001, "{way} {direction:?}: straight out it never turns back");
                }
                // Clicks go by the same curve.
                assert!(samples(&curve).all(|p| distance(&curve, p) < 0.001));
            }
        }
    }

    #[test]
    fn a_noodle_grows_without_a_jump() {
        for direction in directions() {
            let mut before = bezier(Pos2::ZERO, Pos2::ZERO);
            for step in 1..=800 {
                let curve = bezier(Pos2::ZERO, (direction * step as f32 * 0.5).to_pos2());
                let moved = before.iter().zip(&curve).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max);
                assert!(moved <= 0.76, "{direction:?} at {}: {moved}", step as f32 * 0.5);
                before = curve;
            }
        }
    }

    #[test]
    fn a_longer_noodle_is_drawn_as_ever() {
        for way in [120.5, 180.0, 400.0, 3000.0] {
            for direction in directions() {
                let to = (direction * way).to_pos2();
                let pull = Vec2::new((to.x.abs() * 0.5).max(60.0), 0.0);
                assert_eq!(bezier(Pos2::ZERO, to), [Pos2::ZERO, Pos2::ZERO + pull, to - pull, to], "{way} {direction:?}");
            }
        }
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX] {
            let _ = distance(&bezier(Pos2::ZERO, Pos2::new(bad, bad)), Pos2::ZERO);
        }
    }

    #[test]
    fn typing_order_cycles_and_ids() {
        assert!(compatible(text(false), text(true)));
        assert!(compatible(text(true), text(true)));
        assert!(!compatible(text(true), text(false)));
        assert!(!compatible(text(false), PortType { modality: Modality::Image, many: false }));
        let project = project();
        let canvas = project.canvases().get(&C).unwrap();
        assert_eq!(into_port(canvas, &end(2, "list")).len(), 2);
        assert_eq!(next_order(canvas, &end(2, "list"), None), Some(6));
        assert_eq!(next_order(canvas, &end(3, "list"), None), Some(0));
        assert_eq!(modality_phrase(Modality::Image), "an image");
        let a = new_edge_id(&project, &end(1, "out"), &end(3, "list"), 0).unwrap();
        let b = new_edge_id(&project, &end(1, "out"), &end(3, "list"), 1).unwrap();
        assert_ne!(a, b);
        assert!(!canvas.edges().contains_key(&a));
    }

    #[test]
    fn ports_and_connections_read_as_sentences() {
        let image = PortType { modality: Modality::Image, many: false };
        let out = Port { name: "out".into(), port_type: image };
        let reference = Port { name: "reference_images".into(), port_type: PortType { many: true, ..image } };
        assert_eq!(port_phrase(&out), "Image");
        assert_eq!(port_phrase(&reference), "Reference images");
        assert_eq!(port_label(Side::Output, &out, "Generate 1", &[]), "Image output of Generate 1");
        assert_eq!(port_label(Side::Input, &reference, "Edit", &["A".into(), "B".into()]), "Reference images input of Edit, connected to A, B");
        assert_eq!(edge_label(Modality::Image, "A", "B", &reference), "Image from A to B · reference images");
        assert_eq!(port_phrase(&Port { name: String::new(), port_type: PortType { modality: Modality::Mesh, many: false } }), "3D");
    }
}
