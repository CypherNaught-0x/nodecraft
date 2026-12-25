use super::*;
use crate::planner::{InputSource, Planned, Reason, RunMode, plan};
use nodecraft_graph::{Change, Edge, Endpoint, Generation, Port, Project};
use nodecraft_nodes::{Category, JobSpec, ModeId, NodeDescriptor, NodeKind, PlanCtx, Registry};
use nodecraft_types::{CanvasId, EdgeId, Error, GenerationId, ParamControl, ParamSchema, ParamSpec, PortType, ProjectId};

const C: CanvasId = CanvasId::from_bytes([1; 16]);
const TEXT: PortType = PortType { modality: Modality::Text, many: false };

/// A text generator stand-in under the real kind id: its plan echoes what reached it.
struct Writer(NodeDescriptor);
impl NodeKind for Writer {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.0
    }
    fn mode(&self, connected: &[PortType]) -> Option<ModeId> {
        // The mention port never counts as connected: only a wired prompt does.
        ModeId::new(if connected.is_empty() { "write" } else { "rewrite" }).ok()
    }
    fn plan(&self, ctx: &PlanCtx<'_>) -> Result<Vec<JobSpec>, Error> {
        let value = Value::List(ctx.inputs.iter().map(|input| input.value.clone()).collect());
        Ok(vec![JobSpec::Source { node: ctx.node.id, output: "text".into(), value }])
    }
}

fn kinds() -> Registry {
    let mut kinds = Registry::builtins().unwrap();
    let prompt = ParamSpec {
        name: generation::PROMPT.into(),
        label: "Prompt".into(),
        description: None,
        control: ParamControl::Text { multiline: true, max_bytes: 64 * 1024 },
        required: false,
        default: None,
        visible_if: None,
    };
    kinds
        .register(Box::new(Writer(NodeDescriptor {
            id: generation::TEXT_KIND.into(),
            label: "Writer".into(),
            category: Category::Generation,
            inputs: vec![Port { name: generation::PROMPT.into(), port_type: TEXT }],
            outputs: vec![Port { name: "text".into(), port_type: TEXT }],
            params: ParamSchema { params: vec![prompt] },
            quick_add: None,
        })))
        .unwrap();
    kinds
}

fn id(n: u8) -> NodeId {
    NodeId::from_bytes([n; 16])
}

fn token(n: u8, title: &str) -> String {
    mention::token(title, id(n))
}

fn with_result(mut node: Node, n: u8, value: Value) -> Node {
    let generation = GenerationId::from_bytes([n; 16]);
    node.history.push(Generation {
        id: generation,
        outputs: vec![value],
        input_hash: None,
        items: Vec::new(),
        settings: Vec::new(),
        source_versions: Vec::new(),
        job_keys: None,
        incomplete: None,
    });
    node.active = Some(generation);
    node
}

/// A writer with `prompt` and a result, so it is used as is unless it is run.
fn writer(n: u8, prompt: &str) -> Node {
    let mut node = kinds().get(generation::TEXT_KIND).unwrap().descriptor().instantiate(id(n), &BTreeMap::new()).unwrap();
    node.params.insert(generation::PROMPT.into(), Value::Text(prompt.into()));
    with_result(node, n, Value::Text(format!("answer {n}")))
}

fn text_source(n: u8, text: &str) -> Node {
    let supplied = [("text".to_owned(), Value::Text(text.into()))].into_iter().collect();
    kinds().get("source.text").unwrap().instantiate_instance(id(n), BTreeMap::new(), &supplied).unwrap()
}

fn image_source(n: u8) -> Node {
    kinds().get("source.image").unwrap().instantiate_instance(id(n), BTreeMap::new(), &Default::default()).unwrap()
}

fn project(nodes: Vec<Node>, wires: &[(u8, &str, u8, &str)]) -> Project {
    let mut project = Project::new(ProjectId::from_bytes([2; 16]), "Mentions").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    for node in nodes {
        Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    }
    let mut orders: BTreeMap<(u8, &str), u32> = BTreeMap::new();
    for (e, (from, out, to, port)) in wires.iter().enumerate() {
        // Each input numbers its own wires from 0.
        let order = orders.entry((*to, *port)).or_insert(0);
        let edge = Edge {
            id: EdgeId::from_bytes([u8::try_from(e).unwrap().wrapping_add(100); 16]),
            from: Endpoint { node: id(*from), port: (*out).into() },
            to: Endpoint { node: id(*to), port: (*port).into() },
            order: *order,
        };
        *order += 1;
        Change::Connect { canvas: C, edge }.apply(&mut project).unwrap();
    }
    project
}

fn canvas(p: &Project) -> &Canvas {
    p.canvases().get(&C).unwrap()
}

fn planned(p: &Project, n: u8, stale: &[u8]) -> Result<Planned, Error> {
    plan(canvas(p), &kinds(), &RunMode::WithUpstream, &[id(n)].into_iter().collect(), &stale.iter().map(|n| id(*n)).collect())
}

fn mentions(p: &Project, n: u8) -> Vec<(String, Result<String, Problem>)> {
    let incoming = crate::routing::incoming(canvas(p), &kinds()).unwrap();
    of(canvas(p), canvas(p).nodes().get(&id(n)).unwrap(), &incoming.mention_loops)
        .into_iter()
        .map(|found| (found.title.to_owned(), found.resolved.map(str::to_owned)))
        .collect()
}

fn blocked_because(p: &Project, n: u8, stale: &[u8]) -> String {
    let Planned::Blocked(blockers) = planned(p, n, stale).unwrap() else { panic!("planned") };
    let [blocker] = blockers.as_slice() else { panic!("{blockers:?}") };
    assert_eq!(blocker.node, id(n));
    let Reason::PublicInvalid(message) = &blocker.reason else { panic!("{blocker:?}") };
    message.clone()
}

#[test]
fn mentioned_cards_feed_their_text_in_prompt_order_and_run_first() {
    let prompt = format!("Combine {} with {}, then {} again", token(2, "Style"), token(1, "Story"), token(2, "Style"));
    let p = project(vec![text_source(1, "a tale"), writer(2, "style notes"), writer(3, &prompt)], &[]);
    assert_eq!(mentions(&p, 3), vec![("Style".into(), Ok("text".into())), ("Story".into(), Ok("out".into()))]);
    // 2 is stale, so it runs before 3; 1 is a source and lends its text.
    let Planned::Ready(run) = planned(&p, 3, &[2, 3]).unwrap() else { panic!("blocked") };
    let steps: Vec<NodeId> = run.steps.iter().map(|step| step.node).collect();
    assert_eq!(steps, vec![id(2), id(3)]);
    let consumer = run.steps.last().unwrap();
    let input = consumer.inputs.iter().find(|input| input.port == mention::PORT).unwrap();
    assert_eq!(input.from, vec![InputSource::Step { node: id(2), port: "text".into(), list: false }, InputSource::Value(Value::Text("a tale".into()))]);
    assert_eq!(input.origins, vec![id(2), id(1)]);
}

#[test]
fn a_wired_prompt_feeds_no_mentions() {
    let prompt = format!("about {}", token(9, "Gone"));
    let p = project(vec![text_source(1, "wired"), writer(3, &prompt)], &[(1, "out", 3, generation::PROMPT)]);
    assert!(mentions(&p, 3).is_empty());
    assert!(matches!(planned(&p, 3, &[3]).unwrap(), Planned::Ready(_)));
}

#[test]
fn a_missing_or_non_text_card_blocks_the_run() {
    let gone = project(vec![writer(3, &format!("about {}", token(9, "Gone")))], &[]);
    assert_eq!(mentions(&gone, 3), vec![("Gone".into(), Err(Problem::Missing))]);
    assert!(blocked_because(&gone, 3, &[3]).contains("@Gone, which is no longer on this canvas"));

    let picture = project(vec![image_source(1), writer(3, &format!("about {}", token(1, "Photo")))], &[]);
    assert_eq!(mentions(&picture, 3), vec![("Photo".into(), Err(Problem::NotText))]);
    assert!(blocked_because(&picture, 3, &[3]).contains("@Photo, which makes no single text"));
}

#[test]
fn a_mention_of_a_card_made_from_this_one_is_a_loop_not_a_hang() {
    // 3 feeds 4 by wire; 3's prompt mentions 4, and 5 mentions itself.
    let p = project(
        vec![writer(3, &format!("from {}", token(4, "Later"))), writer(4, ""), writer(5, &format!("me: {}", token(5, "Me")))],
        &[(3, "text", 4, generation::PROMPT)],
    );
    assert_eq!(mentions(&p, 3), vec![("Later".into(), Err(Problem::Loop))]);
    assert!(blocked_because(&p, 3, &[3]).contains("@Later, which is made from this card"));
    assert_eq!(mentions(&p, 5), vec![("Me".into(), Err(Problem::Loop))]);
    assert!(blocked_because(&p, 5, &[5]).contains("loop"));
    // Two cards mentioning each other are both loops.
    let pair = project(vec![writer(3, &token(4, "B")), writer(4, &token(3, "A"))], &[]);
    assert_eq!(mentions(&pair, 3), vec![("B".into(), Err(Problem::Loop))]);
    assert_eq!(mentions(&pair, 4), vec![("A".into(), Err(Problem::Loop))]);
    let _ = crate::staleness::stale(canvas(&pair), &kinds());
}

#[test]
fn editing_a_mentioned_card_makes_its_mentioner_stale() {
    let p = project(vec![text_source(1, "a tale"), writer(3, &format!("retell {}", token(1, "Story")))], &[]);
    let before = crate::staleness::input_hash(canvas(&p), &kinds(), id(3)).unwrap();
    let mut changed = p.clone();
    Change::SetNode { canvas: C, node: text_source(1, "another tale") }.apply(&mut changed).unwrap();
    assert_ne!(crate::staleness::input_hash(canvas(&changed), &kinds(), id(3)).unwrap(), before);
    // Without mentions the hash is what it was before mentions existed: no extra port is hashed.
    let plain = project(vec![text_source(1, "a tale"), writer(3, "retell")], &[]);
    let plain_changed = project(vec![text_source(1, "another tale"), writer(3, "retell")], &[]);
    assert_eq!(
        crate::staleness::input_hash(canvas(&plain), &kinds(), id(3)).unwrap(),
        crate::staleness::input_hash(canvas(&plain_changed), &kinds(), id(3)).unwrap()
    );
}

fn batch(n: u8, items: &str) -> Node {
    let mut node = kinds().get(nodecraft_nodes::batch::ID).unwrap().instantiate_instance(id(n), BTreeMap::new(), &Default::default()).unwrap();
    node.params.insert("text".into(), Value::Text(items.into()));
    node
}

#[test]
fn a_card_with_several_texts_blocks_its_mention() {
    // A batch, and a router (which passes on whatever reaches it), make no single text.
    let p = project(vec![batch(1, "a\nb"), writer(3, &format!("about {}", token(1, "Lines")))], &[]);
    assert_eq!(mentions(&p, 3), vec![("Lines".into(), Err(Problem::NotText))]);
    let router = kinds().get(nodecraft_nodes::router::ID).unwrap().instantiate_instance(id(1), BTreeMap::new(), &Default::default()).unwrap();
    let p = project(vec![router, writer(3, &format!("about {}", token(1, "Hub")))], &[]);
    assert_eq!(mentions(&p, 3), vec![("Hub".into(), Err(Problem::NotText))]);
    // A writer the batch runs once per item gives a text per item: only one fits the token.
    let p = project(vec![batch(1, "a\nb"), writer(2, ""), writer(3, &format!("about {}", token(2, "Each")))], &[(1, "item", 2, generation::PROMPT)]);
    assert_eq!(mentions(&p, 3), vec![("Each".into(), Ok("text".into()))]);
    assert!(blocked_because(&p, 3, &[2, 3]).contains("@Each, which makes several texts"));
}

#[test]
fn a_prompt_with_more_mentions_than_are_fed_blocks_the_run() {
    let cards: Vec<Node> = (1..=17).map(|n| text_source(n, "t")).collect();
    let prompt: String = (1..=17).map(|n| token(n, "C")).collect::<Vec<_>>().join(" ");
    let p = project(cards.into_iter().chain([writer(30, &prompt)]).collect(), &[]);
    assert!(blocked_because(&p, 30, &[30]).contains("more than 16 cards"));
    // The same card mentioned past the token limit.
    let p = project(vec![text_source(1, "t"), writer(30, &token(1, "C").repeat(mention::MAX_TOKENS + 1))], &[]);
    assert!(blocked_because(&p, 30, &[30]).contains("mentions; mention fewer"));
}

#[test]
fn a_loop_through_a_long_chain_is_found_without_a_budget() {
    // 1 → 2 → … → 200 by wire; 1 mentions 200, which is made from it.
    let nodes: Vec<Node> = (1..=200).map(|n| writer(n, "")).collect();
    let wires: Vec<(u8, &str, u8, &str)> = (1..200).map(|n| (n, "text", n + 1, generation::PROMPT)).collect();
    let mut p = project(nodes, &wires);
    let first = writer(1, &format!("from {}", token(200, "End")));
    Change::SetNode { canvas: C, node: first }.apply(&mut p).unwrap();
    assert_eq!(mentions(&p, 1), vec![("End".into(), Err(Problem::Loop))]);
    // Not a loop the other way round: 200 mentioning 1 is downstream use.
    let incoming = crate::routing::incoming(canvas(&p), &kinds()).unwrap();
    assert!(!incoming.mention_loops.contains(&(id(200), id(1))));
}

#[test]
fn components_group_exactly_the_nodes_on_a_cycle() {
    let next: BTreeMap<NodeId, BTreeSet<NodeId>> =
        [(id(1), [id(2)].into()), (id(2), [id(3)].into()), (id(3), [id(1), id(4)].into()), (id(4), BTreeSet::new())].into_iter().collect();
    let c = components(&next);
    assert_eq!(c.get(&id(1)), c.get(&id(2)));
    assert_eq!(c.get(&id(2)), c.get(&id(3)));
    assert_ne!(c.get(&id(3)), c.get(&id(4)));
    assert!(c.contains_key(&id(4)));
}

/// Records the inputs `n` has now with the result it holds.
fn stamp(p: &mut Project, n: u8) {
    let hash = crate::staleness::input_hash(canvas(p), &kinds(), id(n)).unwrap();
    let mut node = canvas(p).nodes().get(&id(n)).unwrap().clone();
    node.history.last_mut().unwrap().input_hash = Some(hash);
    Change::SetNode { canvas: C, node }.apply(p).unwrap();
}

/// A mention goes stale like a wire: with the card it reads out of date, one run makes both again.
#[test]
fn a_card_that_mentions_an_out_of_date_card_is_out_of_date_with_it() {
    let mut p = project(vec![text_source(1, "a tale"), writer(2, ""), writer(3, &token(2, "Story"))], &[(1, "out", 2, "prompt")]);
    for n in [2, 3] {
        stamp(&mut p, n);
    }
    let stale = |p: &Project| crate::staleness::stale(canvas(p), &kinds()).unwrap();
    assert!(stale(&p).is_empty());
    Change::SetParam { canvas: C, id: id(1), name: "text".into(), value: Some(Value::Text("a saga".into())) }.apply(&mut p).unwrap();
    assert_eq!(stale(&p), [id(2), id(3)].into_iter().collect());
    let Planned::Ready(run) = plan(canvas(&p), &kinds(), &RunMode::Pending, &BTreeSet::new(), &stale(&p)).unwrap() else { panic!("blocked") };
    assert_eq!(run.steps.iter().map(|step| step.node).collect::<Vec<_>>(), vec![id(2), id(3)]);
    // 2's new result is what 3 is made from, so with both made again nothing is left to run.
    let node = with_result(canvas(&p).nodes().get(&id(2)).unwrap().clone(), 20, Value::Text("a new answer".into()));
    Change::SetNode { canvas: C, node }.apply(&mut p).unwrap();
    for n in [2, 3] {
        stamp(&mut p, n);
    }
    assert!(stale(&p).is_empty());
    // A mentioned source is read for what it holds, as a wired one is: its own old result says nothing.
    let mut p = project(vec![with_result(text_source(1, "a tale"), 1, Value::Text("a tale".into())), writer(3, &token(1, "Story"))], &[]);
    stamp(&mut p, 1);
    Change::SetParam { canvas: C, id: id(1), name: "text".into(), value: Some(Value::Text("a saga".into())) }.apply(&mut p).unwrap();
    stamp(&mut p, 3);
    assert_eq!(stale(&p), [id(1)].into_iter().collect());
}

/// A mentioned card that is bypassed (#1258) gives the text wired into it, under the name the prompt
/// uses; with none wired in, the mentioning card says so before anything is paid for.
#[test]
fn a_mention_of_a_bypassed_card_gives_what_it_passes_on() {
    let off = |mut node: Node| {
        node.config.insert(nodecraft_graph::BYPASS_CONFIG.into(), Value::Bool(true));
        node
    };
    let prompt = token(2, "Style");
    let nodes = || vec![text_source(1, "a tale"), off(writer(2, "")), writer(3, &prompt)];
    let p = project(nodes(), &[(1, "out", 2, "prompt")]);
    let Planned::Ready(plan) = planned(&p, 3, &[3]).unwrap() else { panic!() };
    assert_eq!(plan.steps.iter().map(|step| step.node).collect::<Vec<_>>(), [id(3)]);
    let input = plan.steps[0].inputs.iter().find(|input| input.port == mention::PORT).unwrap();
    assert_eq!(input.from, [InputSource::Value(Value::Text("a tale".into()))]);
    assert_eq!(input.origins, [id(2)], "the token names card 2");
    assert!(blocked_because(&project(nodes(), &[]), 3, &[3]).contains("@Style, which is bypassed"));
    // What it passes on is made from the mentioning card.
    let p = project(nodes(), &[(3, "text", 2, "prompt")]);
    assert!(blocked_because(&p, 3, &[3]).contains("that would be a loop"));
    // Several texts don't fit where one is written.
    let mut list = kinds().get(nodecraft_nodes::batch::ID).unwrap().instantiate_instance(id(1), BTreeMap::new(), &Default::default()).unwrap();
    list.params.insert("text".into(), Value::Text("a\nb".into()));
    list.params.insert("split".into(), Value::Text("line".into()));
    let p = project(vec![list, off(writer(2, "")), writer(3, &prompt)], &[(1, "item", 2, "prompt")]);
    assert!(blocked_because(&p, 3, &[3]).contains("@Style, which makes several texts"));
}

/// What lies between two cards of a run is found as a plan reads the canvas: through a prompt's
/// mention, which is no wire, and past what has nothing to run.
#[test]
fn the_cards_between_two_others_are_found_through_mentions() {
    let mentioning = writer(3, &format!("Shorten {}", token(2, "Second")));
    let p = project(
        vec![text_source(9, "a fox"), writer(1, ""), writer(2, ""), mentioning, writer(4, ""), writer(5, "")],
        &[(9, "out", 1, "prompt"), (1, "text", 2, "prompt"), (3, "text", 4, "prompt"), (1, "text", 5, "prompt")],
    );
    let links = crate::planner::Links::of(&p.canvases()[&C], &kinds()).unwrap();
    let ids = |of: &[u8]| of.iter().map(|n| id(*n)).collect::<BTreeSet<_>>();
    assert_eq!(links.between(&ids(&[1, 4])), ids(&[2, 3]));
    assert_eq!(links.between(&ids(&[1, 3, 5])), ids(&[2]));
    assert_eq!(links.between(&ids(&[9, 2])), ids(&[1]));
    assert_eq!(links.between(&ids(&[4])), ids(&[]));
    assert_eq!((links.after(&ids(&[2])), links.before(&ids(&[2]))), (ids(&[3, 4]), ids(&[1, 9])));
}
