//! What a run reads of cards it doesn't run (#1258): a result that is missing stops it, and one that is
//! out of date is used as it is. Both are said by the cards' names.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Missing,
    /// It is bypassed and has nothing to pass on.
    Bypassed,
    Outdated,
}

/// `node` reads what `from` made.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Read {
    node: NodeId,
    from: NodeId,
    state: State,
}

impl Read {
    pub(super) fn all(quote: &Json) -> Vec<Self> {
        let id = |read: &Json, key: &str| serde_json::from_value(read.get(key)?.clone()).ok();
        let read = |read: &Json| {
            let state = match read.get("state")?.as_str()? {
                "missing" => State::Missing,
                "bypassed" => State::Bypassed,
                "outdated" => State::Outdated,
                _ => return None,
            };
            Some(Self { node: id(read, "node")?, from: id(read, "from")?, state })
        };
        quote.get("reads").and_then(Json::as_array).map(Vec::as_slice).unwrap_or_default().iter().filter_map(read).collect()
    }

    /// Whether `reason`, which names cards by their ids, says the same.
    pub(super) fn is_said_by(&self, reason: &str) -> bool {
        self.state != State::Outdated && [self.node, self.from].iter().all(|id| reason.contains(&id.to_string()))
    }
}

impl NodeCraftApp {
    /// Why the run of `quote` can't start, without the card it is about unless another one is in its way.
    pub(in crate::app) fn refusal(&self, quote: &Quote) -> Option<String> {
        let blocks: Vec<Read> = quote.reads.iter().filter(|read| read.state != State::Outdated).cloned().collect();
        quote.refusal().map(str::to_owned).or_else(|| self.read_lines(&blocks).into_iter().next())
    }

    pub(super) fn read_lines(&self, reads: &[Read]) -> Vec<String> {
        let canvas = self.session.document().canvases().get(&self.canvas);
        let named = |id: NodeId| {
            canvas
                .and_then(|canvas| canvas.nodes().get(&id))
                .map_or_else(|| "A card".to_owned(), |node| format!("“{}”", bypass::named(node, self.session.kinds())))
        };
        // A Batch has no run of its own: a card in it is what has no result.
        let batch = |id: NodeId| canvas.and_then(|canvas| canvas.nodes().get(&id)).is_some_and(|node| node.kind == nodecraft_nodes::batch::ID);
        let mut lines: Vec<String> = Vec::new();
        for Read { node, from, state } in reads {
            let line = match state {
                State::Missing if batch(*from) => {
                    format!("{} needs the results in {}, and a card in there has none. Run that card first.", named(*node), named(*from))
                }
                State::Missing => format!("{} needs a result from {1}, which has none. Run {1} first.", named(*node), named(*from)),
                State::Bypassed => format!("{} gets nothing from {}, which is bypassed and has nothing to pass on.", named(*node), named(*from)),
                State::Outdated => format!("{} is out of date. Its result is used as it is.", named(*from)),
            };
            // One card may be read by several.
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
        if lines.len() > NAMED {
            let more = lines.len().saturating_sub(NAMED);
            lines.truncate(NAMED);
            lines.push(format!("And {more} more like this."));
        }
        lines
    }
}
