//! A card's ports: under its title a row for each, which names it and says what is wired to it, and on
//! the card's edge a socket. Inputs are on the left and outputs on the right of the same rows.
use super::*;
use crate::type_roles::Role;
use nodecraft_graph::{Canvas, Edge, Port};

/// How far past a port's dot a wire may be let go of, in screen points, so that small dots stay easy
/// to reach when zoomed out.
pub const PORT_HIT: f32 = 10.0;

/// From the card's edge to the names of its ports.
const LABEL: f32 = 18.0;
/// The most pictures shown on the row they are wired to.
pub const PICTURES: usize = 3;
/// How large they are.
pub const PICTURE: f32 = 20.0;
/// Between a port's name and what is wired to it.
const APART: f32 = 8.0;
/// Narrower than this nothing is said about a wire: it would be all ellipsis.
const LEAST: f32 = 24.0;
/// How much taller than a round one the socket of a port that takes several is, up and down each.
const TALLER: f32 = 2.0;

/// A port of a canvas: its card, its side and its name.
type At<'a> = (NodeId, Side, &'a str);

/// The wires of a canvas by the port they end at, in input order. Built once a frame rather than once
/// a card, so it is two lists: a map for each port of a large canvas costs far more.
pub struct Wires<'a> {
    /// Those of one port side by side.
    edges: Vec<&'a Edge>,
    /// Where the ones of each port are, by port.
    ports: Vec<(At<'a>, std::ops::Range<usize>)>,
}

impl<'a> Wires<'a> {
    pub fn of(canvas: &'a Canvas) -> Self {
        let ends = |edge: &'a Edge| [(&edge.to, Side::Input), (&edge.from, Side::Output)].map(|(end, side)| ((end.node, side, end.port.as_str()), edge));
        let mut ends: Vec<_> = canvas.edges().values().flat_map(ends).collect();
        ends.sort_by(|(a, first), (b, second)| a.cmp(b).then(first.order.cmp(&second.order)));
        let mut ports: Vec<(At<'a>, std::ops::Range<usize>)> = Vec::new();
        for (n, (port, _)) in ends.iter().enumerate() {
            match ports.last_mut() {
                Some((last, range)) if last == port => range.end = n.saturating_add(1),
                _ => ports.push((*port, n..n.saturating_add(1))),
            }
        }
        Self { edges: ends.into_iter().map(|(_, edge)| edge).collect(), ports }
    }

    pub fn at(&self, node: NodeId, side: Side, port: &str) -> &[&'a Edge] {
        let found = self.ports.binary_search_by(|(at, _)| at.cmp(&(node, side, port))).ok();
        found.and_then(|n| self.ports.get(n)).and_then(|(_, range)| self.edges.get(range.clone())).unwrap_or_default()
    }
}

/// What a card's ports read to say what they are connected to (#1109).
#[derive(Clone, Copy)]
pub struct PortLinks<'a> {
    pub canvas: &'a Canvas,
    pub kinds: &'a nodecraft_nodes::Registry,
    pub wires: &'a Wires<'a>,
}

impl PortLinks<'_> {
    /// The title of the card at the other end of `edge` from `side`, as its own heading shows it.
    fn peer(&self, edge: &Edge, side: Side) -> Option<String> {
        let other = if side == Side::Input { edge.from.node } else { edge.to.node };
        let node = self.canvas.nodes().get(&other)?;
        Some(title(node, self.kinds.get(&node.kind).ok().map(|kind| kind.descriptor())))
    }

    /// What a row says `edge` comes from: that title, or the kind of the card where the title is a number,
    /// which beside a port would read as how many there are.
    fn source(&self, edge: &Edge) -> Option<String> {
        let title = self.peer(edge, Side::Input)?;
        if title.chars().any(|c| !c.is_numeric() && !c.is_whitespace()) {
            return Some(title);
        }
        let node = self.canvas.nodes().get(&edge.from.node)?;
        Some(self.kinds.get(&node.kind).map_or(title, |kind| kind.descriptor().label.clone()))
    }

    fn at(&self, node: NodeId, side: Side, port: &str) -> &[&Edge] {
        self.wires.at(node, side, port)
    }
}

/// The pictures wired into an input, as many as its row shows, and how many there are.
pub struct Wired {
    pub port: String,
    pub pictures: Vec<connected::Thumb>,
    pub count: usize,
}

/// A card's ports and what is known about them.
#[derive(Clone, Copy)]
pub(super) struct Ports<'a> {
    pub node: &'a Node,
    pub descriptor: Option<&'a NodeDescriptor>,
    /// The saved inputs, or those a migration would give the card.
    pub inputs: &'a [Port],
    pub links: Option<PortLinks<'a>>,
    pub wired: &'a [Wired],
}

impl<'a> Ports<'a> {
    fn edges(&self, side: Side, port: &str) -> &'a [&'a Edge] {
        self.links.map_or(&[], |links| links.wires.at(self.node.id, side, port))
    }

    /// How many rows they take.
    pub fn rows(&self) -> usize {
        self.inputs.len().max(self.node.outputs.len())
    }

    /// Names the ports on the rows of `card`, and says beside an input what is wired to it. One row keeps
    /// room for a chip this wide, if any: the first without an output, or else the first. Returns what
    /// each row leaves free between its names, for the rows on screen, and the middle of the chip's right end.
    pub fn names(&self, ui: &egui::Ui, card: Rect, chip: f32, t: &Tokens) -> (BTreeMap<usize, egui::Rangef>, Option<Pos2>) {
        let clip = ui.clip_rect();
        let mut free = BTreeMap::new();
        let mut chip_at = None;
        let outputs = self.node.outputs.len();
        let chip_row = if chip <= 0.0 {
            None
        } else if outputs < self.rows() {
            Some(outputs)
        } else {
            Some(0)
        };
        for index in 0..self.rows() {
            let y = noodle::anchor(card, Side::Input, index, self.rows()).y;
            if y + noodle::ROW < clip.top() || y - noodle::ROW > clip.bottom() {
                continue;
            }
            let mut room = egui::Rangef::new(card.left() + LABEL, card.right() - LABEL);
            let input = self.inputs.get(index);
            if let Some(port) = self.node.outputs.get(index) {
                let most = if input.is_some() { room.span() / 2.0 } else { room.span() };
                let name = self.name(ui, Side::Output, port, most, t);
                room.max -= name.size().x;
                put(ui, Pos2::new(room.max, y), name, t);
                room.max -= APART;
            } else if chip_row == Some(index) {
                // Nothing reaches out of the card's edge here.
                room.max = card.right() - layout::MARGIN;
            }
            if chip_row == Some(index) {
                chip_at = Some(Pos2::new(room.max, y));
                room.max -= chip + APART;
            }
            if let Some(port) = input {
                let name = self.name(ui, Side::Input, port, room.span(), t);
                let width = name.size().x;
                put(ui, Pos2::new(room.min, y), name, t);
                room.min += width + APART;
                room.min = self.source(ui, port, room, y, t);
            }
            free.insert(index, room);
        }
        (free, chip_at)
    }

    fn name(&self, ui: &egui::Ui, side: Side, port: &Port, width: f32, t: &Tokens) -> std::sync::Arc<egui::Galley> {
        let ink = if self.edges(side, &port.name).is_empty() { t.text_muted } else { t.text };
        line(ui, noodle::port_phrase(port), Role::Label.format(ink), width)
    }

    /// What is wired into the input `port`, within `room`: its pictures, or the name of the card it comes
    /// from. Returns where that ends.
    fn source(&self, ui: &egui::Ui, port: &Port, room: egui::Rangef, y: f32, t: &Tokens) -> f32 {
        let hint = |words: String, x: f32| {
            let galley = line(ui, words, Role::Hint.format(t.text_muted), room.max - x);
            let width = galley.size().x;
            put(ui, Pos2::new(x, y), galley, t);
            x + width + APART
        };
        let mut x = room.min;
        if let Some(wired) = self.wired.iter().find(|wired| wired.port == port.name && wired.count > 0) {
            let mut shown = 0_usize;
            for thumb in wired.pictures.iter().take(PICTURES) {
                if x + PICTURE > room.max {
                    break;
                }
                connected::small(ui, Rect::from_min_size(Pos2::new(x, y - PICTURE / 2.0), Vec2::splat(PICTURE)), thumb, t);
                x += PICTURE + t.space_xs;
                shown = shown.saturating_add(1);
            }
            let rest = wired.count.saturating_sub(shown);
            return if rest > 0 && x + LEAST <= room.max { hint(format!("+{rest}"), x) } else { x + APART - t.space_xs };
        }
        let edges = self.edges(Side::Input, &port.name);
        let Some(first) = self.links.zip(edges.first()).and_then(|(links, edge)| links.source(edge)) else { return x };
        if x + LEAST > room.max {
            return x;
        }
        if let Some(more) = edges.len().checked_sub(1).filter(|more| *more > 0) {
            // How many more there are stays readable however long the first one's name is.
            let more = line(ui, format!("+{more}"), Role::Hint.format(t.text_muted), room.max - x);
            let name = line(ui, first, Role::Hint.format(t.text_muted), room.max - x - more.size().x - t.space_xs);
            let (at, width) = (x + name.size().x + t.space_xs, more.size().x);
            put(ui, Pos2::new(x, y), name, t);
            put(ui, Pos2::new(at, y), more, t);
            return at + width + APART;
        }
        hint(first, x)
    }

    /// The sockets on the edges of `card`, always painted last, and what takes the pointer and the focus
    /// there. Too far out for rows they are painted only under the pointer or with the focus, though they
    /// take wires as ever.
    pub fn sockets(&self, ui: &egui::Ui, card: Rect, selected: bool, bypassed: bool, zoom: f32, t: &Tokens) -> Vec<(Side, String, egui::Response)> {
        let mut ports = Vec::new();
        let framed = zoom >= BODY_MIN_ZOOM;
        let radius = t.port_radius.max(t.port_min_radius / zoom);
        for (side, list) in [(Side::Input, self.inputs), (Side::Output, self.node.outputs.as_slice())] {
            for (index, port) in list.iter().enumerate() {
                let c = noodle::anchor(card, side, index, list.len());
                let salt = if side == Side::Input { "in" } else { "out" };
                let r = ui.interact(hit(card, side, index, list.len(), zoom, t), ui.id().with((salt, &port.name)), Sense::drag());
                let busy = r.contains_pointer() || r.has_focus() || r.dragged();
                // An output says what can be done with it as soon as its card is looked at.
                let open = side == Side::Output && (busy || selected && framed);
                let open = ui.ctx().animate_bool_with_time(r.id.with("open"), open, crate::theme::press_time(ui.ctx()));
                let mut reach = radius;
                if framed || busy {
                    let color = t.wire(port.port_type.modality);
                    if framed && !bypassed {
                        recess(ui.painter(), c, side, port.port_type.many, if selected { t.selection_ring } else { t.stroke_hairline / 2.0 } / zoom, zoom, t);
                    }
                    if open > 0.0 {
                        reach = egui::lerp(radius..=t.handle_radius.max(t.handle_min_screen_radius / zoom), open);
                        handle(ui.painter(), c, reach, color, open, t);
                    } else {
                        dot(ui.painter(), c, port.port_type.many, !self.edges(side, &port.name).is_empty(), radius, color, t);
                    }
                }
                r.widget_info(|| self.info(side, port));
                if r.has_focus() {
                    ui.painter().circle_stroke(c, reach + t.drop_ring_gap / zoom, Stroke::new(t.port_focus_width / zoom, t.accent));
                }
                let hint = match side {
                    Side::Output => format!("Drag to connect {}", port.name),
                    Side::Input if self.node.inputs.iter().any(|saved| saved == port) => port.name.clone(),
                    Side::Input => format!("{}: connect to add the new inputs to this older card. Undo restores its saved inputs.", port.name),
                };
                ports.push((side, port.name.clone(), r.on_hover_text(hint)));
            }
        }
        ports
    }

    /// A port's accessible name (#1109): "Image output of Generate 1", or "Prompt input of Text 2,
    /// connected to Text 1". Ports are buttons: Enter or Space starts a keyboard connection.
    fn info(&self, side: Side, port: &Port) -> egui::WidgetInfo {
        let owner = title(self.node, self.descriptor);
        let peers: Vec<_> =
            self.links.map(|links| links.at(self.node.id, side, &port.name).iter().filter_map(|edge| links.peer(edge, side)).collect()).unwrap_or_default();
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, noodle::port_label(side, port, &owner, &peers))
    }
}

/// One line of `words` no wider than `width`.
fn line(ui: &egui::Ui, words: String, format: egui::TextFormat, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(words, format);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

/// Paints `galley` from `at`, the middle of its left end.
fn put(ui: &egui::Ui, at: Pos2, galley: std::sync::Arc<egui::Galley>, t: &Tokens) {
    ui.painter().galley(at - Vec2::new(0.0, galley.size().y / 2.0), galley, t.text);
}

/// Where a port takes the pointer: its row, 24 points across the card's edge. Zoomed out it stays that
/// wide on screen; upwards and downwards only the outermost rows reach further, so that no row takes
/// what is over another.
pub(super) fn hit(card: Rect, side: Side, index: usize, count: usize, zoom: f32, t: &Tokens) -> Rect {
    let center = noodle::anchor(card, side, index, count);
    let half = noodle::ROW / 2.0;
    let reach = half.max(t.min_target / 2.0 / zoom);
    // Neither into the title row nor into what the card holds.
    let beyond = if zoom >= BODY_MIN_ZOOM { reach.min(noodle::FIRST_ROW - t.card_head_height) } else { reach };
    let up = if index == 0 { beyond } else { half };
    let down = if index.saturating_add(1) >= count { beyond } else { half };
    Rect::from_min_max(center - Vec2::new(reach, up), center + Vec2::new(reach, down))
}

/// The half-round recess a dot sits in, in the colour of the canvas, as if the card had been notched. It
/// reaches `out` of the card, over the ring of a selected one.
fn recess(painter: &egui::Painter, center: Pos2, side: Side, many: bool, out: f32, zoom: f32, t: &Tokens) {
    let inward = if side == Side::Input { 1.0 } else { -1.0 };
    let taller = if many { TALLER } else { 0.0 };
    const STEPS: u8 = 8;
    // From the top round to the bottom; one that takes several has a straight piece in the middle.
    let quarter = |first: bool| {
        (0..=STEPS).map(move |step| {
            let turn = std::f32::consts::FRAC_PI_2 * (f32::from(step) / f32::from(STEPS) + if first { 0.0 } else { 1.0 });
            let middle = center.y + if first { -taller } else { taller };
            Pos2::new(center.x + inward * t.socket_radius * turn.sin(), middle - t.socket_radius * turn.cos())
        })
    };
    let arc: Vec<Pos2> = quarter(true).chain(quarter(false)).collect();
    let half = t.socket_radius + taller;
    let outside = center.x - inward * out;
    let mut shape = vec![Pos2::new(outside, center.y - half)];
    shape.extend(&arc);
    shape.push(Pos2::new(outside, center.y + half));
    painter.add(egui::Shape::convex_polygon(shape, t.canvas_bg, Stroke::NONE));
    painter.add(egui::Shape::line(arc, Stroke::new(t.stroke_hairline / zoom, t.panel_stroke)));
}

/// The dots of the ports of `node` again, over what was painted on its edges: `card` and the painter are on
/// screen. `taken` is the one input a wire is about to go into.
pub(crate) fn dots_again(painter: &egui::Painter, card: Rect, (node, inputs): (&Node, &[Port]), canvas: &Canvas, taken: &str, zoom: f32, t: &Tokens) {
    let mut wired = BTreeSet::from([(true, taken)]);
    for edge in canvas.edges().values() {
        for (into, end) in [(true, &edge.to), (false, &edge.from)] {
            if end.node == node.id {
                wired.insert((into, end.port.as_str()));
            }
        }
    }
    let world = Rect::from_min_size(Pos2::ZERO, card.size() / zoom);
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(card.expand(t.handle_radius * zoom.max(1.0))));
    for (side, ports) in [(Side::Input, inputs), (Side::Output, node.outputs.as_slice())] {
        for (index, port) in ports.iter().enumerate() {
            let at = card.min + noodle::anchor(world, side, index, ports.len()).to_vec2() * zoom;
            let radius = (t.port_radius * zoom).max(t.port_min_radius);
            let filled = wired.contains(&(side == Side::Input, port.name.as_str()));
            dot(&painter, at, port.port_type.many, filled, radius, t.wire(port.port_type.modality), t);
        }
    }
}

/// A port's dot: a ring while nothing is wired to it, and longer where it takes several.
fn dot(painter: &egui::Painter, center: Pos2, many: bool, wired: bool, radius: f32, color: egui::Color32, t: &Tokens) {
    let size = Vec2::splat(radius * 2.0) + Vec2::new(0.0, if many { TALLER * 2.0 * radius / t.port_radius } else { 0.0 });
    let rect = Rect::from_center_size(center, size);
    if wired {
        painter.rect_filled(rect, radius, color);
    } else {
        painter.rect(rect, radius, t.canvas_bg, Stroke::new(t.port_stroke, color), StrokeKind::Inside);
    }
}

/// An output that offers a new wire: a circle with a plus, which grows out of the dot as it `open`s.
fn handle(painter: &egui::Painter, center: Pos2, radius: f32, color: egui::Color32, open: f32, t: &Tokens) {
    let width = t.handle_stroke;
    painter.circle(center, radius - width / 2.0, t.control_fill, Stroke::new(width, color));
    for axis in [Vec2::X, Vec2::Y] {
        let arm = axis * radius * 0.4;
        painter.line_segment([center - arm, center + arm], Stroke::new(width, t.text.gamma_multiply(open)));
    }
}
