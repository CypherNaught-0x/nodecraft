//! `quote`: what running a project would cost, priced by the engine's `run.quote` exactly as the
//! canvas prices it. Nothing is run or charged.
//!
//! Like the app, the CLI routes each card a run reaches to its provider's adapter first; building
//! an adapter reads its key from the keychain, so only the adapters the run needs are built. A
//! provider that can't run (no key, no server) is named with what to do about it.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use nodecraft_engine::Session;
use nodecraft_engine::provider_setup::{Readiness, slot_for};
use nodecraft_engine::run_cmds::BudgetState;
use nodecraft_engine::settings::ProviderSettings;
use nodecraft_exec::cost::{Budgets, Spent};
use nodecraft_graph::Canvas;
use nodecraft_providers::Provider;
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId};
use serde_json::{Value, json};

use crate::inspect::{has_result, model_of};
mod routing;
pub use routing::Routing;

/// Builds one provider's adapter (the CLI's reads the keychain; tests pass their own).
pub type Maker<'a> = dyn FnMut(&str) -> Result<Arc<dyn Provider>, Readiness> + 'a;
/// The adapter each card runs on, and the technique node each inlined card runs for.
type Adapters = (BTreeMap<NodeId, String>, BTreeMap<NodeId, NodeId>);

/// The canvas `wanted` names, or the project's one node canvas.
pub fn canvas_of(session: &Session, wanted: Option<&str>) -> Result<CanvasId, Error> {
    let canvases = session.document().canvases();
    if let Some(wanted) = wanted {
        let id: CanvasId = wanted.parse().map_err(|_| Error::new(ErrorKind::InvalidInput, "`--canvas` must be a canvas id (see `inspect`)"))?;
        let canvas = canvases.get(&id).ok_or_else(|| Error::new(ErrorKind::NotFound, "the project has no canvas with that id"))?;
        if !canvas.kind().is_canvas() {
            return Err(Error::new(ErrorKind::InvalidInput, "that canvas isn't a node canvas; nothing on it runs"));
        }
        return Ok(id);
    }
    let mut graphs = canvases.values().filter(|c| c.kind().is_canvas());
    match (graphs.next(), graphs.next()) {
        (Some(only), None) => Ok(only.id()),
        (None, _) => Err(Error::new(ErrorKind::NotFound, "the project has no node canvas")),
        (Some(_), Some(_)) => Err(Error::new(ErrorKind::InvalidInput, "the project has several canvases; pick one with `--canvas <id>` (see `inspect`)")),
    }
}

/// The cards a run is asked for, and which others it takes along.
#[derive(Clone, Copy)]
pub enum Cards<'a> {
    /// With their stale or never-run upstream; without any, every stale card.
    WithUpstream(&'a [NodeId]),
    /// With what follows them, and nothing before them (#1258).
    FromHere(&'a [NodeId]),
}

impl<'a> From<&'a [NodeId]> for Cards<'a> {
    fn from(nodes: &'a [NodeId]) -> Self {
        Self::WithUpstream(nodes)
    }
}
impl<'a> From<&'a Vec<NodeId>> for Cards<'a> {
    fn from(nodes: &'a Vec<NodeId>) -> Self {
        Self::WithUpstream(nodes)
    }
}
impl<'a, const N: usize> From<&'a [NodeId; N]> for Cards<'a> {
    fn from(nodes: &'a [NodeId; N]) -> Self {
        Self::WithUpstream(nodes)
    }
}

impl Cards<'_> {
    /// The parameters `run.quote`, `run.estimate` and `run.start` share.
    pub fn request(self, canvas: CanvasId) -> Value {
        match self {
            // Nothing to run still gets a (empty) quote: `all_stale` on a canvas with nothing stale.
            Self::WithUpstream([]) => json!({"canvas": canvas, "mode": "all_stale"}),
            Self::WithUpstream(nodes) => json!({"canvas": canvas, "mode": "with_upstream", "nodes": nodes}),
            Self::FromHere(nodes) => json!({"canvas": canvas, "mode": nodecraft_engine::run_cmds::FROM_HERE_MODE, "nodes": nodes}),
        }
    }
}

/// `nodes` and the upstream cards a run of them also runs: those stale or without a result. The
/// graph may have cycles; the seen-set ends the walk.
fn with_upstream(canvas: &Canvas, kinds: &nodecraft_nodes::Registry, nodes: &[NodeId], stale: &BTreeSet<NodeId>) -> BTreeSet<NodeId> {
    let mut seen: BTreeSet<NodeId> = nodes.iter().copied().collect();
    let inputs = nodecraft_exec::routing::reads(canvas, kinds);
    let mut next = nodes.to_vec();
    while let Some(node) = next.pop() {
        for from in inputs.get(&node).into_iter().flatten() {
            let runs = canvas.nodes().get(from).is_some_and(|up| stale.contains(from) || !has_result(up));
            if runs && seen.insert(*from) {
                next.push(*from);
            }
        }
    }
    seen
}

/// The adapter each card with a catalog model runs on (cards a technique inlines included), and
/// the technique node each inlined card runs for. A ComfyUI card's is the slot of the server it
/// picked, or of the default (#864).
fn adapters_of(session: &Session, canvas: &Canvas, settings: &ProviderSettings) -> Result<Adapters, Error> {
    let catalog = session.generation_catalog()?.run_catalog();
    let expanded = nodecraft_exec::technique::expand(session.document().canvases(), canvas, session.kinds())
        .unwrap_or_else(|_| nodecraft_exec::technique::Expanded::plain(canvas));
    let adapters = expanded
        .canvas
        .nodes()
        .iter()
        .filter(|(_, node)| !nodecraft_nodes::bypass::is_on(&expanded.canvas, session.kinds(), node))
        .filter_map(|(id, node)| catalog.catalog().get(model_of(node)?).map(|descriptor| (*id, slot_for(&descriptor.provider, node, settings))))
        .collect();
    Ok((adapters, expanded.inner))
}

/// The cards a quote is for: `nodes`, or every stale or never-run card that isn't bypassed when it is
/// empty.
pub fn targets(session: &Session, canvas: CanvasId, nodes: &[NodeId]) -> Result<Vec<NodeId>, Error> {
    let graph = session.document().canvases().get(&canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "no such canvas"))?;
    for node in nodes {
        if !graph.nodes().contains_key(node) {
            return Err(Error::new(ErrorKind::NotFound, format!("the canvas has no node {node}")));
        }
    }
    if !nodes.is_empty() {
        return Ok(nodes.to_vec());
    }
    let stale = nodecraft_exec::staleness::stale(graph, session.kinds())?;
    let due = |n: &&nodecraft_graph::Node| (stale.contains(&n.id) || !has_result(n)) && !nodecraft_nodes::bypass::is_on(graph, session.kinds(), n);
    Ok(graph.nodes().values().filter(due).map(|n| n.id).collect())
}

/// Builds the adapters a run of `cards` needs with `maker`, routes the canvas's cards to them and
/// installs empty budgets: what `run.quote` reads.
pub fn prepare<'a>(session: &mut Session, canvas: CanvasId, cards: impl Into<Cards<'a>>, maker: &mut Maker<'_>) -> Result<(), Error> {
    // A one-shot CLI quote starts with an empty budget, including local-only or empty runs.
    session.swap_resource(Some(BudgetState { budgets: Budgets::default(), spent: Spent::default() }));
    let mut routing = Routing::new(nodecraft_engine::settings::peek().providers);
    match cards.into() {
        Cards::WithUpstream(nodes) => routing.prepare(session, canvas, nodes, maker, true),
        Cards::FromHere(nodes) => routing.prepare_from(session, canvas, nodes, maker),
    }
}

/// The `run.quote` result for a run of `cards`.
pub fn quote<'a>(session: &mut Session, canvas: CanvasId, cards: impl Into<Cards<'a>>) -> Result<Value, Error> {
    session.dispatch("run.quote", &cards.into().request(canvas))
}

/// Whether some of `quote`'s price is the most it can cost, not what it will cost.
pub fn up_to(quote: &Value) -> bool {
    quote["up_to"].as_array().is_some_and(|nodes| !nodes.is_empty())
}

/// What a run at `quote` pays for although an earlier one may already have, if anything.
pub fn pays_again(quote: &Value) -> Option<String> {
    let again: u64 = quote["may_pay_again"].as_array().into_iter().flatten().filter_map(|node| node["requests"].as_u64()).fold(0, u64::saturating_add);
    let said = match again {
        0 => return None,
        1 => "1 request of the last run may already have been charged without bringing a result. It is sent anew, and charged again".to_owned(),
        _ => format!("{again} requests of the last run may already have been charged without bringing a result. They are sent anew, and charged again"),
    };
    Some(format!("{said}: look in your account at the provider first"))
}

/// A quote in words. Node titles come from `session`'s canvas.
pub fn quote_text(session: &Session, canvas: CanvasId, quote: &Value) -> String {
    let graph = session.document().canvases().get(&canvas);
    let name = |node: &Value| -> String {
        let id = node.as_str().and_then(|s| s.parse::<NodeId>().ok());
        let found = id.and_then(|id| graph.and_then(|g| g.nodes().get(&id)));
        match found {
            Some(node) if !node.title.is_empty() => format!("{} ({})", node.title, node.kind),
            Some(node) => node.kind.clone(),
            None => node.as_str().unwrap_or_default().to_owned(),
        }
    };
    let strings = |key: &str| quote[key].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>();
    let mut out = String::new();
    let steps = quote["steps"].as_array().map_or(&[][..], Vec::as_slice);
    let total_steps = quote["steps_total"].as_u64().unwrap_or(u64::try_from(steps.len()).unwrap_or(u64::MAX));
    out.push_str(&match total_steps {
        0 => "Nothing to run.\n".to_owned(),
        1 => "1 step:\n".to_owned(),
        n => format!("{n} steps:\n"),
    });
    let up_to = strings("up_to");
    // It has the steps without a price, in their order. All of a Technique go by its own id.
    let mut usual = quote["usual"].as_array().into_iter().flatten().peekable();
    for step in steps {
        let price = match (step["price"]["text"].as_str(), step["unpriced"].as_str()) {
            (Some(text), _) if step["node"].as_str().is_some_and(|node| up_to.iter().any(|id| id == node)) => format!("up to {text}"),
            (Some(text), _) => text.to_owned(),
            (None, Some(why)) => format!("priced during the run: {why}"),
            (None, None) => "free".to_owned(),
        };
        out.push_str(&format!("  {}  {price}\n", name(&step["node"])));
        // Something to go by, never this run's price.
        let models: Vec<_> = step["models"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let same = |known: &&Value| step["unpriced"].is_string() && known["node"] == step["node"] && known["model"] == models.join("+");
        if let Some(listed) = usual.next_if(same).and_then(|known| known["listed"]["text"].as_str()) {
            out.push_str(&format!("    your LiteLLM server's list price, not a quote: {listed}\n"));
        }
    }
    if u64::try_from(steps.len()).is_ok_and(|n| n < total_steps) {
        out.push_str(&format!("  … and {} more\n", total_steps.saturating_sub(u64::try_from(steps.len()).unwrap_or(0))));
    }
    let totals: Vec<String> = quote["totals"].as_object().into_iter().flatten().filter_map(|(_, t)| t["text"].as_str().map(str::to_owned)).collect();
    let complete = quote["complete"] == true;
    let total = match (totals.is_empty(), complete) {
        (true, true) => "Free".to_owned(),
        (true, false) => "Unknown price".to_owned(),
        (false, true) if !up_to.is_empty() => format!("up to {}", totals.join(" + ")),
        (false, true) => totals.join(" + "),
        (false, false) if !up_to.is_empty() => format!("up to {} so far; some steps are priced during the run", totals.join(" + ")),
        (false, false) => format!("{} so far; some steps are priced during the run", totals.join(" + ")),
    };
    out.push_str(&format!("Total: {total}\n"));
    if quote["alike"].as_array().is_some_and(|nodes| !nodes.is_empty()) {
        out.push_str(
            "Some nodes ask for several variations with a fixed seed: a model that follows its seed returns the same result each time, and each is charged\n",
        );
    }
    if let Some(again) = pays_again(quote) {
        out.push_str(&format!("{again}\n"));
    }
    if quote["resumable"].as_array().is_some_and(|nodes| !nodes.is_empty()) {
        out.push_str("Some batches may run only the items they lack, so this total is an upper bound\n");
    }
    for read in quote["reads"].as_array().into_iter().flatten() {
        let (node, from) = (name(&read["node"]), name(&read["from"]));
        out.push_str(&match read["state"].as_str() {
            Some("missing") => format!("{node} needs a result from {from}, which has none: run that first\n"),
            Some("bypassed") => format!("{node} gets nothing from {from}, which is bypassed and has nothing to pass on\n"),
            Some("outdated") => format!("{from} is out of date; its result is used as it is for {node}\n"),
            _ => continue,
        });
    }
    if let Some(waiting) = quote["waiting_total"].as_u64().filter(|waiting| *waiting > 0) {
        out.push_str(&format!("Left for a run after this one, because they follow a batch it feeds: {waiting}\n"));
    }
    let reasons: Vec<_> = strings("blocked").into_iter().chain(strings("blocks")).chain(quote["no_room"].as_str().map(str::to_owned)).collect();
    for reason in &reasons {
        out.push_str(&format!("Blocked: {reason}\n"));
    }
    if quote["allowed"] != true && reasons.is_empty() {
        out.push_str("Blocked: the run isn't allowed\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_graph::{Change, Project};
    use nodecraft_types::{ProjectId, Value as V};

    const CANVAS: CanvasId = CanvasId::from_bytes([1; 16]);
    const NODE: NodeId = NodeId::from_bytes([3; 16]);

    fn project(canvases: u8, model: &str) -> Project {
        let mut project = Project::new(ProjectId::from_bytes([2; 16]), "Quote").unwrap();
        for n in 0..canvases {
            Change::AddCanvas { canvas: Canvas::new(CanvasId::from_bytes([n.wrapping_add(1); 16]), "Canvas") }.apply(&mut project).unwrap();
        }
        // Instantiated by its kind, as the canvas adds it, so its parameters are complete.
        let blank = Session::new(project.clone()).unwrap();
        let kinds = blank.kinds();
        let mut values: BTreeMap<String, V> = [("prompt".into(), V::Text("a fox".into()))].into();
        if !model.is_empty() {
            values.insert("model".into(), V::Text(model.into()));
        }
        let node = kinds.get(nodecraft_nodes::generation::KIND).unwrap().instantiate_instance(NODE, Default::default(), &values).unwrap();
        Change::AddNode { canvas: CANVAS, node }.apply(&mut project).unwrap();
        project
    }

    fn first_model(adapter: &str) -> String {
        let session = Session::new(project(1, "")).unwrap();
        let catalog = session.generation_catalog().unwrap().run_catalog();
        catalog.catalog().models().find(|m| m.provider == adapter).unwrap().id.clone()
    }

    #[test]
    fn a_provider_without_a_key_is_named_and_nothing_else_is_built() {
        let mut session = Session::new(project(1, &first_model("openai-images"))).unwrap();
        let mut asked = Vec::new();
        let targets = targets(&session, CANVAS, &[]).unwrap();
        let error = prepare(&mut session, CANVAS, &targets, &mut |adapter| {
            asked.push(adapter.to_owned());
            Err(Readiness::NeedsKey { account: "openai".into() })
        })
        .err()
        .unwrap();
        assert_eq!(asked, vec!["openai-images".to_owned()], "only the adapter the run needs is built");
        assert!(error.message.contains("needs an API key"), "{}", error.message);
    }

    #[test]
    fn a_card_without_a_catalog_model_builds_no_provider_and_still_quotes() {
        let mut session = Session::new(project(1, "")).unwrap();
        let mut asked = 0;
        prepare(&mut session, CANVAS, &[NODE], &mut |_| {
            asked += 1;
            Err(Readiness::NotSetUp("unused".into()))
        })
        .unwrap();
        assert_eq!(asked, 0);
        let quote = quote(&mut session, CANVAS, &[NODE]).unwrap();
        let text = quote_text(&session, CANVAS, &quote);
        assert!(text.contains("Total:"), "{text}");
    }

    #[test]
    fn a_total_that_is_a_bound_says_up_to_even_when_part_of_the_price_is_unknown() {
        let session = Session::new(project(1, "")).unwrap();
        let mut quote = json!({
            "steps": [{"node": NODE, "price": {"text": "0.67 USD"}}, {"node": NodeId::from_bytes([4; 16]), "unpriced": "usage based"}],
            "steps_total": 2, "totals": {"USD": {"text": "0.67 USD"}}, "complete": false, "allowed": true, "up_to": [NODE],
        });
        let text = quote_text(&session, CANVAS, &quote);
        assert!(text.contains("Total: up to 0.67 USD so far; some steps are priced during the run\n"), "{text}");
        quote["up_to"] = json!([]);
        assert!(quote_text(&session, CANVAS, &quote).contains("Total: 0.67 USD so far;"));
    }

    #[test]
    fn a_step_without_a_price_says_what_is_known_and_the_total_stays_unknown() {
        let session = Session::new(project(1, "")).unwrap();
        let mut quote = json!({
            "steps": [{"node": NODE, "models": ["litellm.paint"], "price": null, "unpriced": "usage based"}], "steps_total": 1, "totals": {},
            "complete": false, "allowed": true, "usual": [{"node": NODE, "model": "litellm.paint", "listed": {"text": "0.04 USD per image"}, "last": null}],
        });
        let text = quote_text(&session, CANVAS, &quote);
        assert!(text.contains("    your LiteLLM server's list price, not a quote: 0.04 USD per image\n"), "{text}");
        assert!(text.contains("Total: Unknown price\n"), "{text}");
        quote["usual"][0]["listed"] = Value::Null;
        assert!(!quote_text(&session, CANVAS, &quote).contains("list price"));
    }

    /// The steps inside a Technique all go by its id.
    #[test]
    fn each_step_of_a_technique_has_the_list_price_of_its_own_model() {
        let session = Session::new(project(1, "")).unwrap();
        let step = |model: &str, unpriced: Value| json!({"node": NODE, "models": [model], "price": null, "unpriced": unpriced});
        let usual = |model: &str, listed: Value| json!({"node": NODE, "model": model, "listed": listed});
        let quote = json!({
            "steps": [step("local.free", Value::Null), step("litellm.write", json!("usage based")), step("fal.other", json!("usage based")),
                step("litellm.paint", json!("usage based"))],
            "steps_total": 4, "totals": {}, "complete": false, "allowed": true,
            "usual": [usual("litellm.write", json!({"text": "2.50 / 10.00 USD per 1M tokens in / out"})), usual("fal.other", Value::Null),
                usual("litellm.paint", json!({"text": "0.04 USD per image"}))],
        });
        let text = quote_text(&session, CANVAS, &quote);
        let lines: Vec<_> = text.lines().skip(1).map(|line| line.rsplit(": ").next().unwrap_or_default().trim()).collect();
        assert!(
            lines[0].ends_with("free") && lines[1..5] == ["usage based", "2.50 / 10.00 USD per 1M tokens in / out", "usage based", "usage based"],
            "{text}"
        );
        assert_eq!(lines[5], "0.04 USD per image", "{text}");
    }

    /// A LiteLLM server that lists prices for two of its three models, from fixtures.
    struct Listing;
    impl nodecraft_providers::Http for Listing {
        fn send(
            &self,
            _: nodecraft_providers::HttpRequest,
        ) -> nodecraft_providers::BoxFuture<'_, Result<nodecraft_providers::HttpResponse, nodecraft_providers::ProviderError>> {
            panic!("the key must not follow a redirect")
        }
        fn send_no_redirect(
            &self,
            request: nodecraft_providers::HttpRequest,
        ) -> nodecraft_providers::BoxFuture<'_, Result<nodecraft_providers::HttpResponse, nodecraft_providers::ProviderError>> {
            let body = match request.url.strip_prefix("https://litellm.example").unwrap() {
                "/v1/models" => json!({"data": [{"id": "small"}, {"id": "large"}, {"id": "house"}]}),
                "/model/info" => json!({"data": [
                    {"model_name": "small", "model_info": {"mode": "chat", "input_cost_per_token": 1e-6, "output_cost_per_token": 2e-6}},
                    {"model_name": "large", "model_info": {"mode": "chat", "input_cost_per_token": 3e-6, "output_cost_per_token": 9e-6}},
                    {"model_name": "house", "model_info": {"mode": "chat"}}]}),
                other => panic!("asked {other}"),
            };
            Box::pin(async move { Ok(nodecraft_providers::HttpResponse { status: 200, headers: Vec::new(), body: serde_json::to_vec(&body).unwrap() }) })
        }
    }

    /// The same with what `run.quote` really gives for a Technique placed twice beside a card.
    #[test]
    fn a_real_quote_of_techniques_names_each_steps_own_list_price() {
        use nodecraft_engine::provider_setup::HostEnv;
        use nodecraft_engine::secrets::{Account, MemoryStore, Secret, SecretStore};
        let keys = MemoryStore::default();
        keys.set(&Account::new("litellm").unwrap(), &Secret::new("sk-litellm-fixture-not-real").unwrap()).unwrap();
        let settings = ProviderSettings { litellm_url: Some("https://litellm.example".into()), ..Default::default() };
        let env = HostEnv { keys: &keys, http: Arc::new(Listing), settings: &settings, now_ms: Arc::new(|| 0), progress: None };
        let fetched = tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(nodecraft_engine::model_catalogs::fetch(&env));

        let id = |n: u8| NodeId::from_bytes([n; 16]);
        let mut session = Session::new(project(1, "")).unwrap();
        assert_eq!(nodecraft_engine::model_catalogs::finish(&mut session, 1, fetched).text, 3);
        session.dispatch("node.remove", &json!({"canvas": CANVAS, "id": NODE})).unwrap();
        let inside = [(11, "large"), (12, "house"), (13, "small"), (14, "large"), (15, "house")];
        for (n, model) in inside {
            let values = [("prompt".into(), V::Text("a fox".into())), ("model".into(), V::Text(format!("litellm.{model}")))].into();
            let writer = session.kinds().get(nodecraft_nodes::generation::TEXT_KIND).unwrap();
            let node = writer.instantiate_instance(id(n), Default::default(), &values).unwrap();
            session.dispatch("node.add", &json!({"canvas": CANVAS, "node": node})).unwrap();
        }
        let version = CanvasId::from_bytes([20; 16]);
        let outputs: Vec<_> = inside.iter().map(|(n, _)| json!({"node": id(*n), "name": format!("Text {n}")})).collect();
        let publish = json!({"canvas": CANVAS, "published": version, "seed": id(21), "technique": nodecraft_types::TechniqueId::from_bytes([22; 16]),
            "name": "Five texts", "outputs": outputs});
        session.dispatch("technique.publish", &publish).unwrap();
        for (n, x) in [(31, 400.0), (32, 800.0)] {
            session.dispatch("technique.place", &json!({"canvas": CANVAS, "version": version, "id": id(n), "pos": {"x": x, "y": 0.0}})).unwrap();
        }

        let (_, quote) = asked(&mut session, Cards::WithUpstream(&[id(31), id(13), id(32)]));
        assert_eq!(quote["complete"], false, "a list price prices nothing: {quote}");
        let text = quote_text(&session, CANVAS, &quote);
        let mut lines = text.lines().skip(1).peekable();
        let steps = quote["steps"].as_array().unwrap();
        assert_eq!(quote["usual"].as_array().map(Vec::len), Some(11), "{quote}");
        assert!(steps.len() > 11, "the Techniques' own steps are free: {quote}");
        for step in steps {
            let price = if step["unpriced"].is_string() { "priced during the run" } else { "free" };
            assert!(lines.next().unwrap().contains(price), "{text}");
            let listed = lines.next_if(|line| line.contains("list price")).map(|line| line.rsplit(": ").next().unwrap());
            let own = match step["models"][0].as_str() {
                Some("litellm.small") => Some("1.00 / 2.00 USD per 1M tokens in / out"),
                Some("litellm.large") => Some("3.00 / 9.00 USD per 1M tokens in / out"),
                _ => None,
            };
            assert_eq!(listed, own, "{step} in {text}");
        }
        assert!(lines.next().unwrap().starts_with("Total: Unknown price"), "{text}");
    }

    #[test]
    fn an_unknown_node_is_refused() {
        let session = Session::new(project(1, "")).unwrap();
        let error = targets(&session, CANVAS, &[NodeId::from_bytes([7; 16])]).unwrap_err();
        assert_eq!(error.kind, ErrorKind::NotFound);
    }

    /// The mock provider stands in for a ready adapter: the catalog prices the card.
    fn ready(adapter: &str) -> Result<Arc<dyn Provider>, Readiness> {
        use nodecraft_testkit::mock::{MockModel, MockOutput, MockProvider};
        Ok(Arc::new(MockProvider::new(adapter, [(first_model(adapter), MockModel::new(MockOutput::Image))])))
    }

    #[test]
    fn a_ready_provider_prices_the_run() {
        // Seedream's first model has one price per call.
        let mut session = Session::new(project(1, &first_model("seedream"))).unwrap();
        let targets = targets(&session, CANVAS, &[]).unwrap();
        assert_eq!(targets, vec![NODE], "a never-run card is quoted by default");
        prepare(&mut session, CANVAS, &targets, &mut ready).unwrap();
        let quote = quote(&mut session, CANVAS, &targets).unwrap();
        assert_eq!(quote["steps"].as_array().map(Vec::len), Some(1), "{quote}");
        assert!(quote["totals"]["USD"]["micros"].as_u64().is_some_and(|m| m > 0), "{quote}");
        let text = quote_text(&session, CANVAS, &quote);
        assert!(text.contains("1 step:") && !text.contains("Total: Free") && !text.contains("Unknown"), "{text}");
    }

    #[test]
    fn by_default_a_card_with_a_current_result_needs_no_key() {
        let mut project = project(1, &first_model("openai-images"));
        let generation = nodecraft_types::GenerationId::from_bytes([5; 16]);
        // No input hash: a result recorded that way is never stale.
        let made = nodecraft_graph::Generation::new(generation, Vec::new());
        Change::AddGeneration { canvas: CANVAS, id: NODE, index: 0, generation: made }.apply(&mut project).unwrap();
        Change::SetActiveGeneration { canvas: CANVAS, id: NODE, generation: Some(generation) }.apply(&mut project).unwrap();
        let mut session = Session::new(project).unwrap();
        let targets = targets(&session, CANVAS, &[]).unwrap();
        assert!(targets.is_empty(), "{targets:?}");
        let mut asked = 0;
        prepare(&mut session, CANVAS, &targets, &mut |_| {
            asked += 1;
            Err(Readiness::NeedsKey { account: "openai".into() })
        })
        .unwrap();
        assert_eq!(asked, 0, "no adapter is built for a card that won't run");
        let quote = quote(&mut session, CANVAS, &targets).unwrap();
        let text = quote_text(&session, CANVAS, &quote);
        assert!(text.starts_with("Nothing to run."), "{text}");
    }

    #[test]
    fn several_canvases_need_a_choice() {
        let one = Session::new(project(1, "")).unwrap();
        assert_eq!(canvas_of(&one, None).unwrap(), CANVAS);
        assert!(canvas_of(&one, Some("not-an-id")).is_err());
        let two = Session::new(project(2, "")).unwrap();
        assert!(canvas_of(&two, None).unwrap_err().message.contains("--canvas"));
        let second = CanvasId::from_bytes([2; 16]);
        assert_eq!(canvas_of(&two, Some(&second.to_string())).unwrap(), second);
    }

    const NEXT: NodeId = NodeId::from_bytes([4; 16]);

    /// Two writers in a row, `model` and then `next`; the first with a result when `made`.
    fn chain(model: &str, next: &str, made: bool) -> Session {
        let mut project = project(1, "");
        let blank = Session::new(project.clone()).unwrap();
        Change::RemoveNode { canvas: CANVAS, id: NODE }.apply(&mut project).unwrap();
        let writer = blank.kinds().get(nodecraft_nodes::generation::TEXT_KIND).unwrap();
        for (id, model) in [(NODE, model), (NEXT, next)] {
            let values = [("prompt".into(), V::Text("a fox".into())), ("model".into(), V::Text(model.into()))].into();
            Change::AddNode { canvas: CANVAS, node: writer.instantiate_instance(id, Default::default(), &values).unwrap() }.apply(&mut project).unwrap();
        }
        let edge = json!({"id": nodecraft_types::EdgeId::from_bytes([5; 16]), "from": {"node": NODE, "port": "out"}, "to": {"node": NEXT, "port": "prompt"}, "order": 0});
        Change::Connect { canvas: CANVAS, edge: serde_json::from_value(edge).unwrap() }.apply(&mut project).unwrap();
        if made {
            let generation = nodecraft_types::GenerationId::from_bytes([5; 16]);
            let result = nodecraft_graph::Generation::new(generation, vec![V::Text("a red fox".into())]);
            Change::AddGeneration { canvas: CANVAS, id: NODE, index: 0, generation: result }.apply(&mut project).unwrap();
            Change::SetActiveGeneration { canvas: CANVAS, id: NODE, generation: Some(generation) }.apply(&mut project).unwrap();
        }
        Session::new(project).unwrap()
    }

    fn writers() -> [(String, String); 2] {
        let session = Session::new(project(1, "")).unwrap();
        let catalog = session.generation_catalog().unwrap().run_catalog();
        ["anthropic", "openai"].map(|adapter| {
            let found = catalog.catalog().models().find(|m| m.provider == adapter);
            let found = found.unwrap_or_else(|| panic!("no {adapter}"));
            (found.provider.clone(), found.id.clone())
        })
    }

    /// Which providers `cards` asks for, and its quote.
    fn asked(session: &mut Session, cards: Cards<'_>) -> (Vec<String>, Value) {
        let mut asked = Vec::new();
        prepare(session, CANVAS, cards, &mut |adapter| {
            asked.push(adapter.to_owned());
            use nodecraft_testkit::mock::MockProvider;
            Ok(Arc::new(MockProvider::new(adapter, [])))
        })
        .unwrap();
        (asked, quote(session, CANVAS, cards).unwrap())
    }

    #[test]
    fn a_run_from_a_node_asks_only_for_the_providers_of_what_it_runs() {
        let [(first, a), (second, b)] = writers();
        let mut session = chain(&a, &b, true);
        let (providers, quote) = asked(&mut session, Cards::FromHere(&[NEXT]));
        assert_eq!((providers, quote["steps_total"].clone()), (vec![second.clone()], json!(1)), "{quote}");
        let (providers, quote) = asked(&mut session, Cards::FromHere(&[NODE]));
        assert_eq!((providers.into_iter().collect::<BTreeSet<_>>(), quote["steps_total"].clone()), ([first, second.clone()].into(), json!(2)), "{quote}");

        let mut session = chain(&a, &b, false);
        let (providers, quote) = asked(&mut session, Cards::FromHere(&[NEXT]));
        let text = quote_text(&session, CANVAS, &quote);
        assert!(text.contains("which has none: run that first") && text.contains("Blocked:"), "{text}");
        assert!(providers == [second.clone()] && !text.contains("endpoint"), "what is set up is no reason beside it: {providers:?} {text}");
    }

    #[test]
    fn a_bypassed_node_needs_no_provider_and_is_no_target() {
        let [(_, a), (second, b)] = writers();
        let mut session = chain(&a, &b, false);
        session.dispatch("node.bypass_set", &json!({"canvas": CANVAS, "nodes": [NODE], "bypassed": true})).unwrap();
        let wanted = targets(&session, CANVAS, &[]).unwrap();
        assert_eq!(wanted, [NEXT]);
        let (providers, quote) = asked(&mut session, (&wanted).into());
        // Nothing is wired into the bypassed one, so there is nothing for the next.
        assert!(providers.is_empty() || providers == [second], "{providers:?}");
        let text = quote_text(&session, CANVAS, &quote);
        assert!(text.contains("which is bypassed and has nothing to pass on"), "{text}");
        let listed = crate::inspect::inspect_text(&crate::inspect::inspect(&session).unwrap());
        assert_eq!(listed.lines().filter(|line| line.ends_with("bypassed")).count(), 1, "{listed}");
    }
}
