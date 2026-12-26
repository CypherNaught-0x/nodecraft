//! What an edit changes, in words: the document before it compared with the document it would
//! leave, so an undo, a paste and a setting read alike and nothing an edit does goes unsaid.
use super::{Effects, Gather, MAX_NAME_CHARS, MAX_VALUE_CHARS, clip, count, list, quoted};
use nodecraft_graph::{Canvas, Edge, Endpoint, Node, Project};
use nodecraft_nodes::Registry;
use nodecraft_types::{CanvasId, NodeId, Value};
use std::collections::BTreeMap;

/// Names cards and their settings as the canvas shows them.
pub(crate) struct Namer<'a> {
    pub(crate) document: &'a Project,
    pub(crate) kinds: &'a Registry,
}

impl Namer<'_> {
    /// A card's title in quotes, so it can't read as part of the sentence; or what kind of card it
    /// is when it has none.
    pub(super) fn card(&self, node: &Node) -> String {
        if !node.title.trim().is_empty() {
            return quoted(node.title.trim());
        }
        self.kind(&node.kind)
    }

    /// A card by what the canvas shows as its title: its own, else the start of what is written on it,
    /// else what kind of card it is.
    pub(super) fn shown(&self, node: &Node) -> String {
        if node.title.trim().is_empty() {
            let written = ["prompt", "text"].into_iter().find_map(|name| match node.params.get(name) {
                Some(Value::Text(text)) => Some(nodecraft_nodes::mention::display_start(text, 256)),
                _ => None,
            });
            if let Some(line) = written.as_deref().and_then(|text| text.lines().map(str::trim).find(|line| !line.is_empty())) {
                return quoted(line);
            }
        }
        self.card(node)
    }

    fn kind(&self, kind: &str) -> String {
        clip(self.kinds.get(kind).map_or(kind, |kind| &kind.descriptor().label), MAX_NAME_CHARS)
    }

    /// The card `id` on `canvas`, or on any canvas; `None` when there is no such card.
    pub(crate) fn known(&self, canvas: Option<CanvasId>, id: NodeId) -> Option<String> {
        let canvases = self.document.canvases();
        let node = match canvas.and_then(|canvas| canvases.get(&canvas)) {
            Some(canvas) => canvas.nodes().get(&id),
            None => canvases.values().find_map(|canvas| canvas.nodes().get(&id)),
        };
        node.map(|node| self.card(node))
    }

    pub(super) fn card_in(&self, canvas: CanvasId, id: NodeId) -> String {
        self.known(Some(canvas), id).unwrap_or_else(|| "a card".into())
    }

    /// A setting's label on its card.
    fn setting(&self, node: &Node, name: &str) -> String {
        let label = self.kinds.get(&node.kind).ok().and_then(|kind| kind.descriptor().params.params.iter().find(|param| param.name == name));
        clip(label.map_or(name, |param| &param.label), MAX_NAME_CHARS)
    }

    /// What `old` becoming the document would change.
    pub(crate) fn between(&self, new: &Project) -> Effects {
        let old = self.document;
        let mut said = Gather::default();
        if old.id() != new.id() {
            said.line("Gives the project a new identity".into(), false);
        }
        if old.title() != new.title() {
            said.line(format!("Renames the project from {} to {}", quoted(old.title()), quoted(new.title())), false);
            said.mark(new.title());
        }
        for (id, skill) in old.skills() {
            match new.skills().get(id) {
                None => said.line(format!("Removes the skill {}", quoted(&skill.name)), true),
                Some(now) if now != skill => {
                    said.line(format!("Changes the skill {}", quoted(&skill.name)), false);
                    said.mark(whole(now));
                }
                Some(_) => {}
            }
        }
        for skill in new.skills().values().filter(|skill| !old.skills().contains_key(&skill.id)) {
            said.line(format!("Adds the skill {}", quoted(&skill.name)), false);
            said.mark(whole(skill));
        }
        for (id, version) in old.versions() {
            match new.versions().get(id) {
                None => said.line(format!("Deletes the version {}", quoted(&version.name)), true),
                Some(now) if now != version => {
                    said.line(format!("Changes the version {}", quoted(&version.name)), false);
                    said.mark(whole(now));
                }
                Some(_) => {}
            }
        }
        for version in new.versions().values().filter(|version| !old.versions().contains_key(&version.id)) {
            // Not its id or its time, which are new each time it is asked.
            said.line(format!("Keeps this project as the version {}", quoted(&version.name)), false);
            said.mark(version.state.to_string());
        }
        for (id, canvas) in old.canvases() {
            match new.canvases().get(id) {
                None => {
                    said.mark(id.to_string());
                    said.line(format!("Removes the canvas {} with its {}", quoted(canvas.title()), count(canvas.nodes().len(), "card")), true);
                }
                Some(now) if now != canvas => self.canvas(canvas, now, &mut said),
                Some(_) => {}
            }
        }
        for canvas in new.canvases().values().filter(|canvas| !old.canvases().contains_key(&canvas.id())) {
            said.line(format!("Adds the canvas {} with {}", quoted(canvas.title()), count(canvas.nodes().len(), "card")), false);
            let mut parts: Vec<String> = canvas.nodes().values().map(content).collect();
            parts.sort();
            for part in &parts {
                said.mark(part);
            }
        }
        said.done()
    }

    fn canvas(&self, old: &Canvas, new: &Canvas, said: &mut Gather) {
        said.mark(old.id().to_string());
        if old.title() != new.title() {
            said.line(format!("Renames the canvas {} to {}", quoted(old.title()), quoted(new.title())), false);
            said.mark(new.title());
        }
        if old.is_private() != new.is_private() {
            let what = if new.is_private() { "Keeps the canvas out of a shared project" } else { "Lets a shared project show the canvas" };
            said.line(format!("{what}: {}", quoted(old.title())), !new.is_private());
        }
        if old.variation_cards() != new.variation_cards() {
            let what = if new.variation_cards() { "on cards beside their source" } else { "in the card's history" };
            said.line(format!("Puts extra variations {what}"), false);
        }
        if old.card_layout() != new.card_layout() {
            let what = if new.card_layout().is_compact() { "Keeps the cards of this canvas low" } else { "Makes every card as tall as what it shows" };
            said.line(what.to_owned(), false);
        }
        self.cards(old, new, said);
        self.wires(old, new, said);
        named(said, "field", old.fields(), new.fields(), |field| &field.title);
        named(said, "tag", old.tags(), new.tags(), |tag| &tag.title);
        named(said, "comment", old.comments(), new.comments(), |comment| &comment.text);
    }

    fn cards(&self, old: &Canvas, new: &Canvas, said: &mut Gather) {
        let removed: Vec<&Node> = old.nodes().values().filter(|node| !new.nodes().contains_key(&node.id)).collect();
        if !removed.is_empty() {
            for node in &removed {
                said.mark(node.id.to_string());
            }
            let names: Vec<String> = removed.iter().map(|node| self.card(node)).collect();
            said.line(format!("Removes {}: {}", count(names.len(), "card"), list(&names)), true);
        }
        let added: Vec<&Node> = new.nodes().values().filter(|node| !old.nodes().contains_key(&node.id)).collect();
        if !added.is_empty() {
            // Their ids are new, and may be others when this is worked out again; what they hold
            // isn't. In order of what they hold, as they are kept by id.
            let mut parts: Vec<(String, &Node)> = added.iter().map(|node| (content(node), *node)).collect();
            parts.sort_by(|a, b| a.0.cmp(&b.0));
            for (part, _) in &parts {
                said.mark(part);
            }
            let names: Vec<String> = parts.iter().map(|(_, node)| self.card(node)).collect();
            said.line(format!("Adds {}: {}", count(names.len(), "card"), list(&names)), false);
            // What a card made to say something says.
            for (_, node) in &parts {
                for (name, value) in &node.params {
                    if let Value::Text(text) = value
                        && !text.trim().is_empty()
                        && self.written(node, name)
                    {
                        said.line(format!("{} says {}", self.card(node), shown(value)), false);
                    }
                }
            }
        }
        let mut moved = Vec::new();
        for (id, was) in old.nodes() {
            let Some(now) = new.nodes().get(id).filter(|now| *now != was) else { continue };
            said.mark(id.to_string());
            differences(was, now, said);
            if was.pos != now.pos {
                moved.push(self.card(was));
            }
            self.card_changes(was, now, new, said);
        }
        if !moved.is_empty() {
            said.line(format!("Moves {}: {}", count(moved.len(), "card"), list(&moved)), false);
        }
    }

    /// Whether `name` is a setting the card's maker writes in, not one that comes with its kind.
    fn written(&self, node: &Node, name: &str) -> bool {
        let Ok(kind) = self.kinds.get(&node.kind) else { return true };
        let Some(param) = kind.descriptor().params.params.iter().find(|param| param.name == name) else { return true };
        param.default.as_ref() != node.params.get(name)
    }

    fn card_changes(&self, was: &Node, now: &Node, canvas: &Canvas, said: &mut Gather) {
        let card = self.card(was);
        if was.title != now.title {
            let named = if now.title.is_empty() { format!("Takes the name off {card}") } else { format!("Renames {card} to {}", quoted(&now.title)) };
            said.line(named, false);
        }
        if was.kind != now.kind {
            said.line(format!("Turns {card} into {}", self.kind(&now.kind)), true);
        }
        for (name, value) in &now.params {
            match was.params.get(name) {
                Some(before) if before == value => {}
                Some(before) => said.line(format!("Sets {} on {card} from {} to {}", self.setting(now, name), shown(before), shown(value)), false),
                None => said.line(format!("Sets {} on {card} to {}", self.setting(now, name), shown(value)), false),
            }
        }
        for (name, before) in was.params.iter().filter(|(name, _)| !now.params.contains_key(*name)) {
            said.line(format!("Clears {} on {card}, which was {}", self.setting(was, name), shown(before)), true);
        }
        // What a bypassed card remembers of the cards after it is no setting of its own, nor is which result was
        // chosen on a card: that it shows another one is said below.
        let apart = |key: &String| {
            [nodecraft_nodes::bypass::BYPASS_CONFIG, nodecraft_nodes::bypass::SHOWN_CONFIG, nodecraft_exec::chosen::CHOSEN_CONFIG].contains(&key.as_str())
        };
        if was.bypass_switch() != now.bypass_switch() {
            said.line(if now.bypass_switch() { format!("Bypasses {card}, so runs leave it out") } else { format!("Switches bypass off on {card}") }, false);
        }
        let rest = |node: &Node| node.config.iter().filter(|(key, _)| !apart(key)).map(|(key, value)| (key.clone(), value.clone())).collect::<Vec<_>>();
        if rest(was) != rest(now) || was.inputs != now.inputs || was.outputs != now.outputs {
            let keys: Vec<String> = now
                .config
                .iter()
                .filter(|(key, value)| was.config.get(*key) != Some(value))
                .map(|(key, _)| key)
                .chain(was.config.keys().filter(|key| !now.config.contains_key(*key)))
                .filter(|key| !apart(key))
                .map(|key| clip(key, MAX_NAME_CHARS))
                .collect();
            let what = if keys.is_empty() { "its inputs and outputs".to_owned() } else { list(&keys) };
            said.line(format!("Changes how {card} is set up: {what}"), false);
        }
        let gone = was.history.iter().filter(|result| !now.history.iter().any(|kept| kept.id == result.id)).count();
        if gone > 0 {
            said.line(format!("Removes {} of {card}", count(gone, "result")), true);
        }
        let new = now.history.iter().filter(|result| !was.history.iter().any(|kept| kept.id == result.id)).count();
        if new > 0 {
            said.line(format!("Adds {} to {card}", count(new, "result")), false);
        }
        if gone == 0 && new == 0 && was.history != now.history {
            said.line(format!("Changes the results of {card}"), false);
        }
        if was.active != now.active {
            said.line(format!("Shows {} on {card}", if now.active.is_some() { "another result" } else { "no result" }), false);
        }
        if was.tag != now.tag {
            let tag = now.tag.and_then(|tag| canvas.tags().get(&tag));
            said.line(tag.map_or_else(|| format!("Takes the tag off {card}"), |tag| format!("Tags {card} with {}", quoted(&tag.title))), false);
        }
        if was.field != now.field {
            let field = now.field.and_then(|field| canvas.fields().get(&field));
            said.line(
                field.map_or_else(|| format!("Takes {card} out of its field"), |field| format!("Puts {card} in the field {}", quoted(&field.title))),
                false,
            );
        }
    }

    fn wires(&self, old: &Canvas, new: &Canvas, said: &mut Gather) {
        let named = |canvas: &Canvas, edge: &Edge| {
            let card = |id: &NodeId| canvas.nodes().get(id).map_or_else(|| "a card".into(), |node| self.card(node));
            // Which input it goes into, where there is a choice.
            let choice = canvas.nodes().get(&edge.to.node).is_some_and(|node| node.inputs.len() > 1);
            let input = if choice { format!(" ({})", clip(&edge.to.port, MAX_NAME_CHARS)) } else { String::new() };
            format!("{} → {}{input}", card(&edge.from.node), card(&edge.to.node))
        };
        // Those that go with a removed card go without saying.
        let gone: Vec<&Edge> = old
            .edges()
            .values()
            .filter(|edge| !new.edges().contains_key(&edge.id) && new.nodes().contains_key(&edge.from.node) && new.nodes().contains_key(&edge.to.node))
            .collect();
        for edge in &gone {
            said.mark(edge.id.to_string());
        }
        if !gone.is_empty() {
            let names: Vec<String> = gone.iter().map(|edge| named(old, edge)).collect();
            said.line(format!("Disconnects {}", list(&names)), true);
        }
        let mut made: Vec<(String, String)> = Vec::new();
        let mut rerouted: Vec<String> = Vec::new();
        for edge in new.edges().values() {
            let ports = |edge: &Edge| format!("{} {} {}", edge.from.port, edge.to.port, edge.order);
            match old.edges().get(&edge.id) {
                Some(before) if before == edge => {}
                Some(_) => {
                    said.mark(ports(edge));
                    rerouted.push(named(new, edge));
                }
                None => {
                    // The connection's id is new, and so may a card's be: others next time. A card
                    // that was there tells two of one name apart.
                    let end = |end: &Endpoint| old.nodes().get(&end.node).map(|node| node.id.to_string()).unwrap_or_default();
                    made.push((named(new, edge), format!("{} {} {}", end(&edge.from), end(&edge.to), ports(edge))));
                }
            }
        }
        // In order of what they connect, as they are kept by id.
        made.sort();
        if !made.is_empty() {
            for (name, ends) in &made {
                said.mark(name);
                said.mark(ends);
            }
            let names: Vec<String> = made.into_iter().map(|(name, _)| name).collect();
            said.line(format!("Connects {}", list(&names)), false);
        }
        if !rerouted.is_empty() {
            said.line(format!("Changes the connection {}", list(&rerouted)), false);
        }
    }
}

/// A value on one line, cut short; what it is for a file.
fn shown(value: &Value) -> String {
    match value {
        Value::Text(text) if text.is_empty() => "nothing".into(),
        Value::Text(text) => format!("“{}”", clip(text, MAX_VALUE_CHARS).replace(['“', '”'], "\"")),
        Value::Media(asset) => format!("a file ({})", clip(asset.mime.essence(), MAX_NAME_CHARS)),
        Value::List(values) => count(values.len(), "value"),
        Value::Bool(on) => (if *on { "on" } else { "off" }).into(),
        Value::Integer(number) => number.0.to_string(),
        Value::Unsigned(number) => number.0.to_string(),
        Value::Number(number) => number.get().to_string(),
    }
}

/// Marks what tells `now` from `was`, uncut: each setting that changes with both its values, and
/// the new value of anything else. What the edit leaves alone may change before it runs, and it
/// still does the same.
fn differences(was: &Node, now: &Node, said: &mut Gather) {
    for name in was.params.keys().chain(now.params.keys().filter(|name| !was.params.contains_key(*name))) {
        let (before, after) = (was.params.get(name), now.params.get(name));
        if before != after {
            said.mark(name);
            said.mark(whole(&before));
            said.mark(whole(&after));
        }
    }
    let parts = |node: &Node| serde_json::to_value(node).ok().and_then(|stored| stored.as_object().cloned()).unwrap_or_default();
    let (before, after) = (parts(was), parts(now));
    for name in before.keys().chain(after.keys().filter(|name| !before.contains_key(*name))) {
        if name != "params" && before.get(name) != after.get(name) {
            said.mark(name);
            said.mark(whole(&after.get(name)));
        }
    }
}

/// Everything a part holds.
fn whole(part: &impl serde::Serialize) -> String {
    serde_json::to_string(part).unwrap_or_default()
}

/// What a new card holds, but for the ids it was given.
fn content(node: &Node) -> String {
    let mut stored = serde_json::to_value(node).unwrap_or_default();
    if let Some(fields) = stored.as_object_mut() {
        fields.remove("id");
        fields.remove("field");
        fields.remove("tag");
        fields.remove("active");
        for result in fields.get_mut("history").and_then(|history| history.as_array_mut()).into_iter().flatten() {
            if let Some(result) = result.as_object_mut() {
                result.remove("id");
            }
        }
    }
    stored.to_string()
}

/// Fields, tags or comments that came, went or changed.
fn named<K: Ord, V: PartialEq + serde::Serialize>(said: &mut Gather, what: &str, old: &BTreeMap<K, V>, new: &BTreeMap<K, V>, name: impl Fn(&V) -> &String) {
    let mut say = |verb: &str, parts: Vec<&V>, removes: bool| {
        if parts.is_empty() {
            return;
        }
        let names: Vec<String> = parts.iter().map(|part| quoted(name(part))).collect();
        said.line(format!("{verb} {}: {}", count(names.len(), what), list(&names)), removes);
        for part in parts {
            said.mark(name(part));
        }
    };
    say("Removes", old.iter().filter(|(id, _)| !new.contains_key(id)).map(|(_, part)| part).collect(), true);
    say("Adds", new.iter().filter(|(id, _)| !old.contains_key(id)).map(|(_, part)| part).collect(), false);
    let changed: Vec<&V> = new.iter().filter(|(id, part)| old.get(id).is_some_and(|was| was != *part)).map(|(_, part)| part).collect();
    let wholes: Vec<String> = changed.iter().map(whole).collect();
    say("Changes", changed, false);
    for part in wholes {
        said.mark(part);
    }
}

#[cfg(test)]
mod tests {
    use super::super::MAX_LINES;
    use super::*;
    use nodecraft_graph::{Change, Port};
    use nodecraft_types::{EdgeId, Modality, PortType, ProjectId};

    /// A new connection is told from another by the input it goes into and the cards it joins, and
    /// not by its own id, which is another each time.
    #[test]
    fn two_connections_between_the_same_names_arent_the_same_change() {
        let kinds = Registry::builtins().unwrap();
        let canvas = CanvasId::from_bytes([1; 16]);
        let mut old = Project::new(ProjectId::from_bytes([2; 16]), "Sea").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut old).unwrap();
        let port = |name: &str| Port { name: name.into(), port_type: PortType { modality: Modality::Text, many: false } };
        for (n, title) in [(1, "A"), (2, "B"), (3, "B")] {
            let mut node = Node { title: title.into(), ..Node::new(NodeId::from_bytes([n; 16]), "text") };
            node.outputs = vec![port("text")];
            node.inputs = if n == 1 { Vec::new() } else { vec![port("prompt"), port("style")] };
            Change::AddNode { canvas, node }.apply(&mut old).unwrap();
        }
        let names = Namer { document: &old, kinds: &kinds };
        let connected = |id: u8, to: u8, input: &str| {
            let end = |n: u8, port: &str| Endpoint { node: NodeId::from_bytes([n; 16]), port: port.into() };
            let mut new = old.clone();
            let edge = Edge { id: EdgeId::from_bytes([id; 16]), from: end(1, "text"), to: end(to, input), order: 0 };
            Change::Connect { canvas, edge }.apply(&mut new).unwrap();
            names.between(&new)
        };
        let prompt = connected(10, 2, "prompt");
        assert_eq!(prompt.lines[0].text, "Connects “A” → “B” (prompt)");
        assert_eq!(prompt, connected(11, 2, "prompt"), "made again");
        assert_ne!(prompt, connected(10, 2, "style"));
        let other = connected(10, 3, "prompt");
        assert_eq!(prompt.lines, other.lines, "they read alike");
        assert_ne!(prompt, other);
    }

    /// What the lines leave out is counted, and still tells two changes apart.
    #[test]
    fn a_long_list_is_cut_but_counted_and_compared_whole() {
        let kinds = Registry::builtins().unwrap();
        let canvas = CanvasId::from_bytes([1; 16]);
        let mut old = Project::new(ProjectId::from_bytes([2; 16]), "Sea").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut old).unwrap();
        for n in 0..40u8 {
            let id = NodeId::from_bytes([n + 1; 16]);
            Change::AddNode { canvas, node: Node { title: format!("Card {n}"), ..Node::new(id, "text") } }.apply(&mut old).unwrap();
        }
        let titled = |from: u8, title: &str| {
            let mut new = old.clone();
            for n in from..40 {
                Change::SetNodeTitle { canvas, id: NodeId::from_bytes([n + 1; 16]), title: title.into() }.apply(&mut new).unwrap();
            }
            new
        };
        let names = Namer { document: &old, kinds: &kinds };
        let all = names.between(&titled(0, "Same"));
        assert_eq!((all.lines.len(), all.more), (MAX_LINES, 40 - MAX_LINES));
        assert_eq!(all, names.between(&titled(0, "Same")));
        let mut one_more = titled(0, "Same");
        Change::SetNodeTitle { canvas, id: NodeId::from_bytes([40; 16]), title: "Other".into() }.apply(&mut one_more).unwrap();
        let other = names.between(&one_more);
        assert_eq!((&all.lines, all.more), (&other.lines, other.more), "they read alike");
        assert_ne!(all, other);
        let mut gone = old.clone();
        for n in 0..40u8 {
            Change::RemoveNode { canvas, id: NodeId::from_bytes([n + 1; 16]) }.apply(&mut gone).unwrap();
        }
        let gone = names.between(&gone);
        assert_eq!(gone.lines.len(), 1);
        assert!(
            gone.lines[0].removes && gone.lines[0].text.starts_with("Removes 40 cards: “Card 0”") && gone.lines[0].text.ends_with("and 32 more"),
            "{gone:?}"
        );
    }
}
