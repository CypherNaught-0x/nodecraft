//! What changed between two states of a project, in plain words, for a person choosing among its
//! kept versions: which cards were added, removed, changed or only moved, by name.
use super::{Namer, count, quoted};
use nodecraft_graph::{Canvas, Node, Project};
use nodecraft_nodes::Registry;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

/// The cards of one kind of change: how many, and the first few names.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Cards(Vec<String>);

impl Cards {
    fn say(&self, what: &str, lines: &mut Vec<String>) {
        if !self.0.is_empty() {
            lines.push(format!("{} {what}: {}", count(self.0.len(), "card"), self.names()));
        }
    }
    /// The first few names, each once with how many cards have it, and how many cards that leaves out.
    fn names(&self) -> String {
        let mut names: Vec<(&str, usize)> = Vec::new();
        let mut at = BTreeMap::new();
        for name in &self.0 {
            let place = *at.entry(name.as_str()).or_insert(names.len());
            match names.get_mut(place) {
                Some((_, times)) => *times = times.saturating_add(1),
                None => names.push((name, 1)),
            }
        }
        let shown: Vec<_> = names.into_iter().take(super::MAX_NAMES).collect();
        let more = self.0.len().saturating_sub(shown.iter().map(|(_, times)| times).sum());
        let said = shown.into_iter().map(|(name, times)| if times == 1 { name.to_owned() } else { format!("{name} ({times})") });
        let said = said.collect::<Vec<_>>().join(", ");
        if more == 0 { said } else { format!("{said} and {more} more") }
    }
    fn json(&self) -> Json {
        json!({"count": self.0.len(), "names": self.0.iter().take(super::MAX_NAMES).collect::<Vec<_>>()})
    }
}

/// How `new` differs from `old`.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Since {
    added: Cards,
    removed: Cards,
    changed: Cards,
    moved: Cards,
    /// Everything but the cards, a line each.
    rest: Vec<String>,
}

impl Since {
    pub(crate) fn of(old: &Project, new: &Project, kinds: &Registry) -> Self {
        let (was, is) = (Namer { document: old, kinds }, Namer { document: new, kinds });
        let mut since = Self::default();
        if old.title() != new.title() {
            since.rest.push(format!("The project was renamed from {} to {}", quoted(old.title()), quoted(new.title())));
        }
        let (mut wires_in, mut wires_out, mut layout) = (0usize, 0usize, false);
        let mut canvases: Vec<String> = Vec::new();
        for (id, canvas) in old.canvases() {
            let now = new.canvases().get(id);
            match now {
                None => canvases.push(format!("Canvas removed: {}", quoted(canvas.title()))),
                Some(now) if now.title() != canvas.title() => {
                    canvases.push(format!("Canvas renamed from {} to {}", quoted(canvas.title()), quoted(now.title())));
                }
                Some(_) => {}
            }
            let node_now = |node: &Node| now.and_then(|now| now.nodes().get(&node.id));
            for node in canvas.nodes().values() {
                match node_now(node) {
                    None => since.removed.0.push(was.shown(node)),
                    Some(now) if now == node => {}
                    Some(now) if moved_only(node, now) => since.moved.0.push(is.shown(now)),
                    Some(now) => since.changed.0.push(is.shown(now)),
                }
            }
            if let Some(now) = now {
                wires_out = wires_out.saturating_add(canvas.edges().iter().filter(|(id, edge)| now.edges().get(id) != Some(edge)).count());
                wires_in = wires_in.saturating_add(now.edges().iter().filter(|(id, edge)| canvas.edges().get(id) != Some(edge)).count());
                layout |= rest_differs(canvas, now);
            }
        }
        for (id, canvas) in new.canvases() {
            let before = old.canvases().get(id);
            if before.is_none() {
                canvases.push(format!("Canvas added: {}", quoted(canvas.title())));
            }
            let fresh = canvas.nodes().values().filter(|node| before.is_none_or(|before| !before.nodes().contains_key(&node.id)));
            since.added.0.extend(fresh.map(|node| is.shown(node)));
        }
        since.rest.extend(canvases);
        if wires_in > 0 {
            since.rest.push(format!("{} added", count(wires_in, "connection")));
        }
        if wires_out > 0 {
            since.rest.push(format!("{} removed", count(wires_out, "connection")));
        }
        if layout {
            since.rest.push("Groups, tags, discussions or canvas settings changed".into());
        }
        if old.skills() != new.skills() {
            since.rest.push("The project's skills changed".into());
        }
        since
    }

    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Each kind of change as one line, the cards first.
    pub(crate) fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        self.added.say("added", &mut lines);
        self.removed.say("removed", &mut lines);
        self.changed.say("changed", &mut lines);
        self.moved.say("moved", &mut lines);
        let room = super::MAX_LINES.saturating_sub(lines.len());
        lines.extend(self.rest.iter().take(room).cloned());
        let more = self.rest.len().saturating_sub(room);
        if more > 0 {
            lines.push(format!("and {}", count(more, "other change")));
        }
        lines
    }

    pub(crate) fn json(&self) -> Json {
        json!({"same": self.is_empty(), "added": self.added.json(), "removed": self.removed.json(), "changed": self.changed.json(),
            "moved": self.moved.json(), "lines": self.lines()})
    }
}

/// Whether two states of one card differ only in where it is.
fn moved_only(old: &Node, new: &Node) -> bool {
    Node { pos: new.pos, field: new.field, ..old.clone() } == *new
}

/// Whether anything of a canvas but its cards, connections and title differs.
fn rest_differs(old: &Canvas, new: &Canvas) -> bool {
    old.fields() != new.fields()
        || old.tags() != new.tags()
        || old.comments() != new.comments()
        || old.is_private() != new.is_private()
        || old.variation_cards() != new.variation_cards()
        || old.card_layout() != new.card_layout()
}
