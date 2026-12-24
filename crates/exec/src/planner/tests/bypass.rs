//! Bypassed cards (#1258) and running from chosen cards: what is planned, and what never is.
use super::*;
use nodecraft_graph::BYPASS_CONFIG;
use nodecraft_nodes::{batch, router};

fn off(mut node: Node) -> Node {
    node.config.insert(BYPASS_CONFIG.into(), Value::Bool(true));
    node
}
/// From a node's output to a node's input, both by number and port.
type Wire = ((u8, &'static str), (u8, &'static str));

fn wired(nodes: Vec<Node>, wires: &[Wire]) -> Project {
    let mut p = project(nodes, &[]);
    let mut orders: BTreeMap<(u8, &str), u32> = BTreeMap::new();
    let mut next = |to: (u8, &'static str)| -> u32 { orders.entry(to).and_modify(|n| *n += 1).or_insert(0).to_owned() };
    let changes = wires.iter().enumerate().map(|(e, (from, to))| wire(u16::try_from(e).unwrap(), *from, *to, next(*to))).collect();
    nodecraft_graph::Changeset::new(changes).apply(&mut p).unwrap();
    p
}
fn canvas(p: &Project) -> &Canvas {
    p.canvases().get(&C).unwrap()
}
fn planned(p: &Project, mode: &RunMode, requested: &[u8], stale: &[u8]) -> Planned {
    plan_run(canvas(p), &kinds(), mode, &ids(requested), &ids(stale)).unwrap()
}
fn blocked(planned: Planned, p: &Project) -> Vec<String> {
    let Planned::Blocked(blockers) = planned else { panic!("{planned:?}") };
    blockers.iter().map(|b| b.message(canvas(p))).collect()
}
fn origins(plan: &RunPlan, n: u8) -> Vec<Vec<NodeId>> {
    plan.steps.iter().find(|step| step.node == id(n)).unwrap().inputs.iter().map(|input| input.origins.clone()).collect()
}
/// The card each value really comes from, whichever it counts as; `None` where it is known already.
fn sources(input: &PlannedInput) -> Vec<Option<NodeId>> {
    let from = |source: &InputSource| match source {
        InputSource::Step { node, .. } | InputSource::Item { node, .. } => Some(*node),
        InputSource::Value(_) => None,
    };
    input.from.iter().map(from).collect()
}
fn titled(mut node: Node, title: &str) -> Node {
    node.title = title.into();
    node
}

#[test]
fn a_bypassed_card_passes_its_input_on_and_never_runs() {
    let p = wired(vec![text(1, "dawn"), off(relay(2, Some("old"))), relay(3, None)], &[((1, "out"), (2, "in")), ((2, "out"), (3, "in"))]);
    for mode in [RunMode::Selected, RunMode::WithUpstream] {
        let plan = ready(planned(&p, &mode, &[2, 3], &[2]));
        assert_eq!(order(&plan), [id(3)]);
        assert_eq!(origins(&plan, 3), [vec![id(2)]], "it still counts as the bypassed card's");
        assert_eq!(plan.steps[0].inputs[0].from, [InputSource::Value(Value::Text("dawn".into()))], "its own old result isn't used");
    }
    for mode in [RunMode::AllStale, RunMode::Pending, RunMode::Workflow] {
        assert!(!order(&ready(planned(&p, &mode, &[], &[2]))).contains(&id(2)), "{mode:?}");
    }
    let error = plan_run(canvas(&p), &kinds(), &RunMode::Selected, &ids(&[2]), &BTreeSet::new()).unwrap_err();
    assert!(error.message.contains("switch bypass off"), "{}", error.message);
}

#[test]
fn what_feeds_only_a_bypassed_card_isnt_run_for_it() {
    // 1 → 2 (no result) → 3 (bypassed, but wired to 4's other input too)
    let p = wired(
        vec![text(1, "a"), relay(2, None), off(of_kind(3, "test.pair", None)), of_kind(4, "test.single", None)],
        &[((1, "out"), (2, "in")), ((1, "out"), (3, "a")), ((2, "out"), (3, "b")), ((3, "out"), (4, "in"))],
    );
    let plan = ready(planned(&p, &RunMode::WithUpstream, &[3, 4], &[]));
    assert_eq!(order(&plan), [id(4)], "the first wired text passes; the second is asked for by nobody");
    assert_eq!(plan.steps[0].inputs[0].from, [InputSource::Value(Value::Text("a".into()))]);
    assert_eq!(origins(&plan, 4), [vec![id(3)]]);
}

#[test]
fn a_chain_of_bypassed_cards_and_routers_passes_through() {
    let router = |n: u8| {
        let config: BTreeMap<String, Value> = router::config(Modality::Text);
        kinds().get(router::ID).unwrap().instantiate_instance(id(n), config, &BTreeMap::new()).unwrap()
    };
    let p = wired(
        vec![text(1, "a"), text(2, "b"), router(3), off(relay(4, None)), off(relay(5, None)), router(6), relay(7, None)],
        &[((1, "out"), (3, "in")), ((2, "out"), (3, "in")), ((3, "out"), (4, "in")), ((4, "out"), (5, "in")), ((5, "out"), (6, "in")), ((6, "out"), (7, "in"))],
    );
    let plan = ready(planned(&p, &RunMode::Selected, &[7], &[]));
    assert_eq!(plan.steps[0].inputs[0].from, ["a", "b"].map(|text| InputSource::Value(Value::Text(text.into()))));
    assert_eq!(origins(&plan, 7), [vec![id(5), id(5)]], "of several, the one nearest to the card that reads it");
    // Everything after any of them can be run from it.
    for from in [1, 3, 4, 5, 6, 7] {
        assert_eq!(order(&ready(planned(&p, &RunMode::FromHere, &[from], &[]))), [id(7)], "from {from}");
    }
}

#[test]
fn a_card_with_nothing_to_pass_on_blocks_what_follows_by_name() {
    let split = || titled(off(of_kind(2, "test.split", None)), "Splitter");
    let p = wired(vec![text(1, "a"), split(), relay(3, None)], &[((2, "items"), (3, "in")), ((1, "out"), (3, "in"))]);
    assert_eq!(
        blocked(planned(&p, &RunMode::WithUpstream, &[3], &[]), &p),
        ["Can't run Relay: Splitter is bypassed and has nothing to pass on to its in input. Switch bypass off, or wire something of that type into Splitter."],
        "another wire beside it doesn't hide it"
    );
    // A batch collects past it as well.
    let config: BTreeMap<String, Value> = batch::config(Modality::Text);
    let list = kinds().get(batch::ID).unwrap().instantiate_instance(id(4), config, &BTreeMap::new()).unwrap();
    let p = wired(vec![split(), list, of_kind(5, "test.single", None)], &[((2, "items"), (4, "in")), ((4, "item"), (5, "in"))]);
    let said = blocked(planned(&p, &RunMode::Selected, &[5], &[]), &p);
    assert!(said[0].contains("Splitter is bypassed"), "{said:?}");
}

#[test]
fn several_values_for_an_input_that_takes_one_are_refused_by_name() {
    let p = wired(
        vec![text(1, "a"), text(2, "b"), titled(off(relay(3, None)), "Mix"), of_kind(4, "test.single", None)],
        &[((1, "out"), (3, "in")), ((2, "out"), (3, "in")), ((3, "out"), (4, "in"))],
    );
    let said = blocked(planned(&p, &RunMode::Selected, &[4], &[]), &p);
    assert!(said[0].contains("receives several through Mix, which is bypassed"), "{said:?}");
}

#[test]
fn a_batch_goes_past_a_bypassed_card_as_it_is() {
    let items = |n: u8| {
        let config: BTreeMap<String, Value> = batch::config(Modality::Text);
        let params = [("text".to_owned(), Value::Text("a\nb\nc".into())), ("split".to_owned(), Value::Text("line".into()))].into();
        kinds().get(batch::ID).unwrap().instantiate_instance(id(n), config, &params).unwrap()
    };
    let p = wired(vec![items(1), off(of_kind(2, "test.single", None)), of_kind(3, "test.single", None)], &[((1, "item"), (2, "in")), ((2, "out"), (3, "in"))]);
    let plan = ready(planned(&p, &RunMode::Selected, &[3], &[]));
    assert_eq!(plan.steps[0].fanout.as_ref().unwrap().items.len(), 3, "one run per item, as if it were wired to the batch");
}

/// Where a value goes on to: past routers and bypassed cards, by the outputs that pass that input on, and past
/// batches where that is asked for.
#[test]
fn what_goes_into_an_input_is_followed_to_the_cards_that_take_it() {
    let of = |n: u8, kind: &str| {
        let config: BTreeMap<String, Value> = if kind == batch::ID { batch::config(Modality::Text) } else { router::config(Modality::Text) };
        kinds().get(kind).unwrap().instantiate_instance(id(n), config, &BTreeMap::new()).unwrap()
    };
    // 1 → router 2 → 3 (bypassed: the first of its inputs passes) → batch 4 → 5, and router 2 → 6
    let pair = || off(of_kind(3, "test.pair", None));
    let wires: [Wire; 6] =
        [((1, "out"), (2, "in")), ((2, "out"), (3, "a")), ((3, "out"), (4, "in")), ((4, "item"), (5, "in")), ((2, "out"), (6, "in")), ((7, "out"), (3, "b"))];
    let nodes = |third: Node| vec![text(1, "a"), of(2, router::ID), third, of(4, batch::ID), of_kind(5, "test.single", None), relay(6, None), text(7, "b")];
    let onward = |p: &Project, from: (u8, &'static str), batches: bool| {
        let found = crate::routing::onward(canvas(p), &kinds(), vec![(id(from.0), from.1)], batches);
        (found.inputs.iter().map(|(node, port)| (*node, (*port).to_owned())).collect::<Vec<_>>(), found.passed.into_iter().collect::<Vec<_>>())
    };
    let input = |n: u8, port: &str| (id(n), port.to_owned());
    let p = wired(nodes(pair()), &wires);
    assert_eq!(onward(&p, (2, "in"), true), (vec![input(5, "in"), input(6, "in")], vec![id(2), id(3), id(4)]));
    assert_eq!(onward(&p, (2, "in"), false), (vec![input(4, "in"), input(6, "in")], vec![id(2), id(3)]));
    assert_eq!(onward(&p, (3, "b"), true), (vec![], vec![id(3)]), "of two texts the bypassed card passes on the first");
    let p = wired(nodes(of_kind(3, "test.pair", None)), &wires);
    assert_eq!(onward(&p, (2, "in"), true), (vec![input(3, "a"), input(6, "in")], vec![id(2)]), "it takes them itself again");
}

#[test]
fn running_from_a_card_takes_what_follows_and_nothing_before() {
    // 1 → 2 → 3 → 4, and 5 (no result) → 4
    let p = wired(
        vec![text(1, "a"), relay(2, Some("two")), relay(3, Some("three")), relay(4, Some("four")), relay(5, Some("five")), relay(6, Some("six"))],
        &[((1, "out"), (2, "in")), ((2, "out"), (3, "in")), ((3, "out"), (4, "in")), ((1, "out"), (5, "in")), ((5, "out"), (4, "in")), ((5, "out"), (6, "in"))],
    );
    let run = |requested: &[u8], stale: &[u8]| order(&ready(planned(&p, &RunMode::FromHere, requested, stale)));
    assert_eq!(run(&[3], &[]), [id(3), id(4)], "fresh or not, what follows is out of date by the run");
    assert_eq!(run(&[3], &[2, 3, 4, 5, 6]), [id(3), id(4)], "nothing before it, and nothing beside it");
    // From a source: only what is already out of date, since the source itself doesn't run.
    assert_eq!(run(&[1], &[]), []);
    assert_eq!(run(&[1], &[3, 4]), [id(3), id(4)]);
    // A chosen card that holds its result puts nothing out of date.
    let expanded = Expanded::plain(canvas(&p));
    let none = BTreeSet::new();
    let (targets, options) = (&nodecraft_types::EMPTY_TARGET_SELECTION, &nodecraft_types::NoOptions);
    let settled = |stale: &[u8]| plan_waiting(&expanded, &kinds(), &RunMode::FromHere, &ids(&[3]), &ids(&[3]), &ids(stale), targets, options).unwrap();
    assert_eq!((order(&ready(settled(&[]).0)), settled(&[]).1), (vec![], none));
    assert_eq!(order(&ready(settled(&[4]).0)), [id(4)]);
}

/// A chosen card that only reaches an input which a bypassed card doesn't pass on has nothing to do with
/// what mentions that card, or reads it by a wire.
#[test]
fn a_run_from_here_leaves_out_what_a_bypassed_card_doesnt_pass_on() {
    let p = wired(
        vec![text(1, "a"), text(2, "b"), off(of_kind(3, "test.pair", None)), writer(4, mentioned(3), false), relay(5, None), relay(6, None)],
        &[((1, "out"), (3, "a")), ((2, "out"), (3, "b")), ((3, "out"), (5, "in")), ((4, "out"), (6, "in"))],
    );
    let run = |from: u8| order(&ready(planned(&p, &RunMode::FromHere, &[from], &[])));
    assert_eq!(run(2), [], "the second text goes nowhere");
    for from in [1, 3] {
        assert_eq!(run(from).into_iter().collect::<BTreeSet<_>>(), ids(&[4, 5, 6]), "from {from}: what it passes on, and what passes it on");
    }
    // The same past a router, which is where a wire is followed from.
    let router = kinds().get(router::ID).unwrap().instantiate_instance(id(7), router::config(Modality::Text), &BTreeMap::new()).unwrap();
    let p = wired(
        vec![text(1, "a"), text(2, "b"), off(of_kind(3, "test.pair", None)), writer(4, mentioned(3), false), router],
        &[((1, "out"), (3, "a")), ((2, "out"), (7, "in")), ((7, "out"), (3, "b"))],
    );
    assert_eq!(order(&ready(planned(&p, &RunMode::FromHere, &[7], &[]))), []);
}

#[test]
fn running_from_a_card_names_a_missing_result_before_it() {
    let p = wired(vec![text(1, "a"), titled(relay(2, None), "Sketch"), relay(3, None)], &[((1, "out"), (2, "in")), ((2, "out"), (3, "in"))]);
    assert_eq!(blocked(planned(&p, &RunMode::FromHere, &[3], &[]), &p), ["Can't run Relay yet: its in input needs a result from Sketch."]);
}

#[test]
fn what_follows_a_batch_the_run_feeds_waits() {
    let config: BTreeMap<String, Value> = batch::config(Modality::Text);
    let list = kinds().get(batch::ID).unwrap().instantiate_instance(id(3), config, &BTreeMap::new()).unwrap();
    let p = wired(
        vec![text(1, "a"), relay(2, Some("two")), list, of_kind(4, "test.single", Some(Value::Text("four".into())))],
        &[((1, "out"), (2, "in")), ((2, "out"), (3, "in")), ((3, "item"), (4, "in"))],
    );
    let (targets, options) = (&nodecraft_types::EMPTY_TARGET_SELECTION, &nodecraft_types::NoOptions);
    let expanded = Expanded::plain(canvas(&p));
    let none = BTreeSet::new();
    let (plan, waiting) = plan_waiting(&expanded, &kinds(), &RunMode::FromHere, &ids(&[2]), &none, &none, targets, options).unwrap();
    assert_eq!((order(&ready(plan)), waiting), (vec![id(2)], ids(&[4])));
}

#[test]
fn an_out_of_date_result_before_the_run_is_named() {
    let list = kinds().get(batch::ID).unwrap().instantiate_instance(id(3), batch::config(Modality::Text), &BTreeMap::new()).unwrap();
    let p = wired(
        vec![relay(1, Some("1")), relay(2, Some("2")), list, of_kind(4, "test.pair", None), off(relay(5, Some("5"))), relay(6, None)],
        &[((1, "out"), (3, "in")), ((3, "item"), (4, "a")), ((2, "out"), (5, "in")), ((5, "out"), (4, "b")), ((4, "out"), (6, "in"))],
    );
    let named = |stale: &[u8]| outdated_inputs(canvas(&p), &kinds(), &ids(&[4, 6]), &ids(stale)).unwrap();
    assert_eq!(named(&[]), []);
    assert_eq!(named(&[4, 5, 6]), [], "what runs, and a bypassed card, are nobody's input from before");
    let mut both = named(&[1, 2]);
    both.sort_unstable();
    assert_eq!(both, [(id(4), id(1)), (id(4), id(2))], "through a batch and past a bypassed card");
}

/// What `(node, port)` reads, by definition: along the wires, past each bypassed card by the first
/// wired input of the output's type. Each with the card at the end of the wire, which it counts as.
/// `None`: a bypassed card on the way has nothing to pass on.
fn read(canvas: &Canvas, node: NodeId, port: &str) -> Option<Vec<(NodeId, NodeId)>> {
    let mut edges: Vec<_> = canvas.edges().values().filter(|e| e.to.node == node && e.to.port == port).collect();
    edges.sort_by_key(|e| e.order);
    let mut all = Vec::new();
    for edge in edges {
        let from = canvas.nodes().get(&edge.from.node).unwrap();
        if !from.bypass_switch() || from.kind == "source.text" {
            all.push((from.id, from.id));
            continue;
        }
        let first = from.inputs.iter().find(|input| canvas.edges().values().any(|e| e.to.node == from.id && e.to.port == input.name))?;
        all.extend(read(canvas, from.id, &first.name)?.into_iter().map(|(source, _)| (source, from.id)));
    }
    Some(all)
}
/// Whether a run leaves `node` out, by its switch and its kind.
fn is_off(node: &Node) -> bool {
    node.bypass_switch() && !["source.text", router::ID, batch::ID].contains(&node.kind.as_str())
}
/// Every card that has a hand in what a wire or a mention from `from` gives: `from` itself, and where it
/// only passes values on, those behind it, for a bypassed card along the one input it passes on.
fn heard(canvas: &Canvas, from: NodeId, all: &mut BTreeSet<NodeId>) {
    all.insert(from);
    let node = canvas.nodes().get(&from).unwrap();
    let wired = |port: &str| canvas.edges().values().any(|e| e.to.node == from && e.to.port == port);
    let first = node.inputs.iter().find(|input| wired(&input.name)).map(|input| input.name.as_str());
    let takes = |port: &str| node.kind == router::ID || (is_off(node) && first == Some(port));
    for edge in canvas.edges().values().filter(|e| e.to.node == from && takes(&e.to.port)) {
        heard(canvas, edge.from.node, all);
    }
}
/// The cards made from one of `from` or from what one of them passes on, directly or not, by definition. A
/// router and a bypassed card make nothing.
fn descendants(canvas: &Canvas, from: &BTreeSet<NodeId>) -> BTreeSet<NodeId> {
    let reads = |node: &Node| {
        let mut all = BTreeSet::new();
        canvas.edges().values().filter(|e| e.to.node == node.id).for_each(|e| heard(canvas, e.from.node, &mut all));
        if let Some(Value::Text(prompt)) = node.params.get("prompt") {
            nodecraft_nodes::mention::ids(prompt).into_iter().for_each(|id| heard(canvas, id, &mut all));
        }
        all
    };
    let made: Vec<(NodeId, BTreeSet<NodeId>)> =
        canvas.nodes().values().filter(|node| node.kind != router::ID && !is_off(node)).map(|node| (node.id, reads(node))).collect();
    let mut found = BTreeSet::new();
    loop {
        let next: BTreeSet<NodeId> = made.iter().filter(|(_, reads)| !reads.is_disjoint(from) || !reads.is_disjoint(&found)).map(|(id, _)| *id).collect();
        if next == found {
            return found;
        }
        found = next;
    }
}

/// A text card that writes from its typed prompt alone, and can mention others in it.
const WRITER: &str = nodecraft_nodes::generation::TEXT_KIND;
/// A pair that needs neither of its inputs.
const TWO: &str = "test.two";

/// Runs whatever is wired into it, also nothing.
struct Undemanding(Relay);
impl NodeKind for Undemanding {
    fn descriptor(&self) -> &NodeDescriptor {
        self.0.descriptor()
    }
    fn mode(&self, _inputs: &[PortType]) -> Option<ModeId> {
        ModeId::new("write").ok()
    }
    fn plan(&self, ctx: &PlanCtx<'_>) -> Result<Vec<JobSpec>, Error> {
        self.0.plan(ctx)
    }
}
/// The kinds of the other tests, and these two.
fn kinds() -> Registry {
    let mut kinds = super::kinds();
    for (id, like) in [(WRITER, "test.prompted"), (TWO, "test.pair")] {
        let like = kinds.get(like).unwrap().descriptor().clone();
        kinds.register(Box::new(Undemanding(Relay(NodeDescriptor { id: id.into(), label: "Writer".into(), ..like })))).unwrap();
    }
    kinds
}
static ALL: std::sync::LazyLock<Registry> = std::sync::LazyLock::new(kinds);
fn passing(n: u8, kind: &str, config: BTreeMap<String, Value>) -> Node {
    ALL.get(kind).unwrap().instantiate_instance(id(n), config, &BTreeMap::new()).unwrap()
}
/// A card, with a result of its own or without.
fn made_by(n: u8, kind: &str, result: bool) -> Node {
    let mut node = ALL.get(kind).unwrap().descriptor().instantiate(id(n), &BTreeMap::new()).unwrap();
    if result {
        node.history.push(Generation::new(GenerationId::from_bytes([n; 16]), vec![Value::Text("r".into())]));
        node.active = Some(GenerationId::from_bytes([n; 16]));
    }
    node
}
fn writer(n: u8, prompt: String, result: bool) -> Node {
    let mut node = made_by(n, WRITER, result);
    node.params.insert("prompt".into(), Value::Text(prompt));
    node
}
fn mentioned(n: u8) -> String {
    nodecraft_nodes::mention::token("Card", id(n))
}

/// Random acyclic graphs of texts, relays and pairs, some bypassed; what is out of date and what is
/// asked for.
fn bypassed_graph() -> impl Strategy<Value = (Project, BTreeSet<NodeId>, BTreeSet<NodeId>)> {
    graph(&["source.text", "test.relay", "test.relay", "test.pair", "test.pair"], 5, 24)
}
/// The same with routers, batches and writers that mention cards before them. Its cards run without an input,
/// so that few of these runs are blocked.
fn passing_graph() -> impl Strategy<Value = (Project, BTreeSet<NodeId>, BTreeSet<NodeId>)> {
    graph(&["source.text", "source.text", TWO, TWO, TWO, router::ID, router::ID, batch::ID, WRITER, WRITER, WRITER], 3, 10)
}
fn graph(shapes: &'static [&'static str], ask: usize, wires: usize) -> impl Strategy<Value = (Project, BTreeSet<NodeId>, BTreeSet<NodeId>)> {
    (3u8..10)
        .prop_flat_map(move |n| {
            let nodes = proptest::collection::vec((proptest::sample::select(shapes), any::<bool>(), 0u8..3, any::<[u8; 2]>()), usize::from(n));
            let links = proptest::collection::vec((0..n, 0..n, any::<bool>()), 0..wires);
            (nodes, links, proptest::collection::btree_set(0..n, 0..5), proptest::collection::btree_set(0..n, 1..ask))
        })
        .prop_map(|(nodes, links, stale, requested)| {
            let kind = |n: u8| nodes.get(usize::from(n)).map_or("", |(kind, ..)| *kind);
            let two = |kind: &str| kind == TWO || kind == "test.pair";
            // On a source the switch means nothing.
            let off_at = |n: u8| nodes.get(usize::from(n)).is_some_and(|(kind, _, switch, _)| *switch == 0 || (*kind == TWO && *switch == 1));
            // A mention is of a card with two inputs that is off, where there is one: of those it reads one side.
            let mention = |n: u8, m: u8| {
                let one_sided: Vec<u8> = (0..n).filter(|k| two(kind(*k)) && off_at(*k)).collect();
                one_sided.get(usize::from(m).checked_rem(one_sided.len()).unwrap_or(0)).copied().or_else(|| m.checked_rem(n))
            };
            let made = (0u8..)
                .zip(&nodes)
                .map(|(n, (kind, result, _, mentions))| {
                    let node = match *kind {
                        "source.text" => text(n, "t"),
                        router::ID => passing(n, kind, router::config(Modality::Text)),
                        batch::ID => passing(n, kind, batch::config(Modality::Text)),
                        WRITER => writer(n, mentions.iter().filter_map(|m| mention(n, *m)).map(mentioned).collect(), *result),
                        _ => made_by(n, kind, *result),
                    };
                    if off_at(n) { off(node) } else { node }
                })
                .collect();
            let mut taken = BTreeSet::new();
            // Both inputs of the undemanding pairs are wired first.
            let both = (0u8..)
                .zip(&nodes)
                .filter(|(n, (kind, ..))| *n > 0 && *kind == TWO)
                .flat_map(|(n, (.., from))| [(from[0] % n, n, false), (from[1] % n, n, true)]);
            let wires: Vec<Wire> = both
                .chain(links)
                .filter_map(|(a, b, second)| {
                    let (from, to) = (a.min(b), a.max(b));
                    let port = match kind(to) {
                        "source.text" => return None,
                        kind if two(kind) => ["a", "b"][usize::from(second)],
                        _ => "in",
                    };
                    let output = if kind(from) == batch::ID { "item" } else { "out" };
                    (from != to && (port == "in" || taken.insert((to, port)))).then_some(((from, output), (to, port)))
                })
                .collect();
            let ids = |set: BTreeSet<u8>| set.into_iter().map(id).collect::<BTreeSet<_>>();
            (wired(made, &wires), ids(stale), ids(requested))
        })
}

/// A Timeline's clips and a Layers card's layers are stored for the card on the wire: they stay with it
/// while it is bypassed, and only then does what these cards read say so.
#[test]
fn clips_and_layers_stay_with_the_bypassed_card_on_the_wire() {
    use crate::staleness::input_hash;
    let asset = |mime: &str| {
        let asset = nodecraft_types::AssetRef { hash: nodecraft_types::Blake3::from_bytes([9; 32]), mime: mime.parse().unwrap(), meta: Default::default() };
        Value::Media(asset)
    };
    for (source, mime, between, port, editor, input) in [
        ("source.image", "image/png", "image.blur", "image", nodecraft_nodes::layers::ID, "layers"),
        ("source.video", "video/webm", "video.reverse", "video", nodecraft_nodes::timeline::ID, "clips"),
    ] {
        let card = |n: u8, kind: &str| kinds().get(kind).unwrap().instantiate_instance(id(n), BTreeMap::new(), &BTreeMap::new()).unwrap();
        let first = || {
            let mut node = card(1, source);
            node.params.insert("asset".into(), asset(mime));
            node
        };
        let through = wired(vec![first(), off(card(2, between)), card(3, editor)], &[((1, "out"), (2, port)), ((2, "out"), (3, input))]);
        let direct = wired(vec![first(), card(2, between), card(3, editor)], &[((1, "out"), (3, input))]);
        let planned = |p: &Project| ready(planned(p, &RunMode::Selected, &[3], &[]));
        assert_eq!((origins(&planned(&through), 3), origins(&planned(&direct), 3)), (vec![vec![id(2)]], vec![vec![id(1)]]), "{editor}");
        assert_eq!(planned(&through).steps[0].inputs[0].from, planned(&direct).steps[0].inputs[0].from, "{editor}: the same picture");
        let hash = |p: &Project| input_hash(canvas(p), &kinds(), id(3)).unwrap();
        assert_ne!(hash(&through), hash(&direct), "{editor}: other edits apply to it");
    }
    // Any other card only reads the value: past a bypassed card or straight from its source is the same.
    let through = wired(vec![text(1, "a"), off(relay(2, None)), relay(3, None)], &[((1, "out"), (2, "in")), ((2, "out"), (3, "in"))]);
    let direct = wired(vec![text(1, "a"), relay(3, None)], &[((1, "out"), (3, "in"))]);
    assert_eq!(input_hash(canvas(&through), &kinds(), id(3)).unwrap(), input_hash(canvas(&direct), &kinds(), id(3)).unwrap());
}

/// The switch means nothing on a sheet: a row there runs, and what is wired to it reads its result.
#[test]
fn a_switch_on_a_sheets_row_is_ignored() {
    let p = wired(vec![text(1, "a"), off(relay(2, Some("two"))), relay(3, None)], &[((1, "out"), (2, "in")), ((2, "out"), (3, "in"))]);
    let mut changes = vec![Change::AddCanvas { canvas: Canvas::sheet(C, "Rows") }];
    changes.extend(canvas(&p).nodes().values().cloned().map(|node| Change::AddNode { canvas: C, node }));
    changes.extend(canvas(&p).edges().values().cloned().map(|edge| Change::Connect { canvas: C, edge }));
    let mut p2 = Project::new(p.id(), "P").unwrap();
    nodecraft_graph::Changeset::new(changes).apply(&mut p2).unwrap();
    assert_eq!(order(&ready(planned(&p2, &RunMode::Selected, &[2], &[2]))), [id(2)]);
    let plan = ready(planned(&p2, &RunMode::Selected, &[3], &[]));
    assert_eq!((origins(&plan, 3), &plan.steps[0].inputs[0].from), (vec![vec![id(2)]], &vec![InputSource::Value(Value::Text("two".into()))]));
    let incoming = crate::routing::incoming(canvas(&p2), &kinds()).unwrap();
    assert!(incoming.bypassed.is_empty() && incoming.passed.is_empty());
}

proptest! {
    #[test]
    fn no_plan_holds_a_bypassed_card((p, stale, requested) in bypassed_graph()) {
        let (canvas, kinds) = (canvas(&p), kinds());
        let bypassed = |id: &NodeId| canvas.nodes().get(id).is_some_and(|node| nodecraft_nodes::bypass::is_on(canvas, &kinds, node));
        for mode in [RunMode::Selected, RunMode::WithUpstream, RunMode::FromHere, RunMode::AllStale, RunMode::Pending, RunMode::Workflow] {
            let Ok(planned) = plan_run(canvas, &kinds, &mode, &requested, &stale) else {
                prop_assert!(requested.iter().all(bypassed), "{:?}", mode);
                continue;
            };
            match planned {
                Planned::Ready(plan) => for step in &plan.steps {
                    prop_assert!(!bypassed(&step.node) && !step.after.iter().any(bypassed), "{:?}", mode);
                    for input in &step.inputs {
                        let read = read(canvas, step.node, &input.port).unwrap();
                        let (wanted, counted): (Vec<NodeId>, Vec<NodeId>) = read.into_iter().unzip();
                        prop_assert_eq!(&input.origins, &counted, "{:?}", mode);
                        let sources = sources(input);
                        prop_assert_eq!(sources.len(), wanted.len());
                        prop_assert!(sources.iter().zip(&wanted).all(|(source, wanted)| source.is_none_or(|source| source == *wanted)), "{:?}", mode);
                    }
                },
                // Blocked by a bypassed card exactly when nothing comes through to that input.
                Planned::Blocked(blockers) => for blocker in blockers {
                    prop_assert!(!bypassed(&blocker.node));
                    if blocker.reason == Reason::Bypassed {
                        prop_assert_eq!(read(canvas, blocker.node, blocker.port.as_deref().unwrap()), None);
                        prop_assert!(blocker.upstream.as_ref().is_some_and(bypassed));
                    }
                },
            }
        }
    }

    #[test]
    fn switching_twice_leaves_every_hash_as_it_was((p, _stale, requested) in bypassed_graph()) {
        let kinds = kinds();
        let hashes = |p: &Project| canvas(p).nodes().keys().map(|id| crate::staleness::input_hash(canvas(p), &kinds, *id).ok()).collect::<Vec<_>>();
        let before = hashes(&p);
        let mut other = p.clone();
        for id in &requested {
            let mut node = canvas(&other).nodes().get(id).unwrap().clone();
            let was = node.config.remove(BYPASS_CONFIG);
            if was.is_none() {
                node = off(node);
            }
            let back = canvas(&other).nodes().get(id).unwrap().clone();
            Change::SetNode { canvas: C, node }.apply(&mut other).unwrap();
            // Only what follows is out of date by it, never the card itself.
            let own = |p: &Project| crate::staleness::input_hash(canvas(p), &kinds, *id).ok();
            let mut alone = other.clone();
            let switched = own(&alone);
            Change::SetNode { canvas: C, node: back }.apply(&mut alone).unwrap();
            prop_assert_eq!(switched, own(&alone));
        }
        for id in &requested {
            let node = canvas(&p).nodes().get(id).unwrap().clone();
            Change::SetNode { canvas: C, node }.apply(&mut other).unwrap();
        }
        prop_assert_eq!(hashes(&other), before);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2048))]

    #[test]
    fn a_run_from_here_never_goes_before_or_beside((p, stale, requested) in passing_graph()) {
        let (canvas, kinds) = (canvas(&p), &*ALL);
        let expanded = Expanded::plain(canvas);
        let (targets, options, none) = (&nodecraft_types::EMPTY_TARGET_SELECTION, &nodecraft_types::NoOptions, BTreeSet::new());
        let (planned, waiting) = plan_waiting(&expanded, kinds, &RunMode::FromHere, &requested, &none, &stale, targets, options).unwrap();
        let mut after = descendants(canvas, &requested);
        after.extend(&requested);
        prop_assert!(waiting.is_subset(&after), "{:?} outside {:?}", waiting, after);
        let run: BTreeSet<NodeId> = match planned {
            Planned::Ready(plan) => plan.steps.iter().map(|step| step.node).collect(),
            Planned::Blocked(blockers) => {
                prop_assert!(blockers.iter().all(|blocker| after.contains(&blocker.node)), "{:?} outside {:?}", blockers, after);
                return Ok(());
            }
        };
        prop_assert!(run.is_subset(&after), "{:?} outside {:?}", run, after);
        let works = |node: &&Node| !["source.text", router::ID, batch::ID].contains(&node.kind.as_str());
        for node in canvas.nodes().values().filter(works).filter(|node| requested.contains(&node.id)) {
            prop_assert_eq!(run.contains(&node.id), !is_off(node) && !waiting.contains(&node.id), "each chosen card runs");
        }
    }

    /// What the plan reads, Run from here, a run that goes on after a failure and the switch itself all ask
    /// the same links what follows a card and what lies between two.
    #[test]
    fn what_follows_and_what_lies_between_is_what_reads_it((p, _stale, requested) in passing_graph()) {
        let (canvas, kinds) = (canvas(&p), &*ALL);
        let links = Links::of(canvas, kinds).unwrap();
        let after = links.after(&requested);
        let truth = descendants(canvas, &requested);
        prop_assert!(after.is_subset(&truth), "{:?} outside {:?}", after, truth);
        let incoming = crate::routing::incoming(canvas, kinds).unwrap();
        // Where an input or a mention can't be read, a card reads nothing there.
        if !incoming.invalid.is_empty() || !incoming.mention_problems.is_empty() {
            return Ok(());
        }
        prop_assert_eq!(&after, &truth);
        let works = |node: &&Node| !is_off(node) && !["source.text", router::ID, batch::ID].contains(&node.kind.as_str());
        let feeds_one = |node: &&Node| !descendants(canvas, &[node.id].into()).is_disjoint(&requested);
        let candidates = canvas.nodes().values().filter(|node| truth.contains(&node.id) && !requested.contains(&node.id));
        let between: BTreeSet<NodeId> = candidates.filter(works).filter(feeds_one).map(|node| node.id).collect();
        // A card is made for one that runs: what is asked of a router or a bypassed card has nothing before it.
        if requested.iter().all(|id| canvas.nodes().get(id).is_some_and(|node| node.kind != router::ID && !is_off(node))) {
            prop_assert_eq!(links.between(&requested), between);
        }
        // Continue follows the wires by port, and finds no card that doesn't follow.
        for id in &requested {
            let wires: Vec<_> = canvas.edges().values().filter(|e| e.from.node == *id).map(|e| (e.to.node, e.to.port.as_str())).collect();
            let reads: BTreeSet<NodeId> = crate::routing::onward(canvas, kinds, wires, false).inputs.into_iter().map(|(node, _)| node).collect();
            prop_assert!(reads.is_subset(&links.after(&[*id].into())), "{:?} of {}", reads, id);
        }
    }
}
