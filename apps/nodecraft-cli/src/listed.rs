//! LiteLLM servers' models in the CLI (#1270): a project whose cards name one (`litellm.…`) reads the lists
//! of the main server and of the named LiteLLM keys (#1282) before it is planned, as the desktop does at start, once per process. Other projects
//! send nothing. `serve` doesn't read it, so a served Technique naming such a model is refused.
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use nodecraft_engine::Session;
use nodecraft_engine::model_catalogs::{self, Fetched};
use nodecraft_engine::provider_setup::HostEnv;
use nodecraft_engine::secrets::KeyringStore;
use nodecraft_types::{Error, ErrorKind, Value};

/// Whether any card names a listed model, by its catalog id.
fn names_listed(session: &Session) -> bool {
    let mut nodes = session.document().canvases().values().flat_map(|canvas| canvas.nodes().values());
    nodes.any(|node| matches!(node.params.get(nodecraft_nodes::generation::MODEL), Some(Value::Text(model)) if model.starts_with("litellm.")))
}

/// Reads the list when the project needs it. A failure is reported on stderr and the command goes on: a
/// card whose model wasn't listed is then refused with its own reason.
pub fn install_if_named(session: &mut Session) {
    // Once: a run opens several sessions (bindings, the run, each batch row), which must all see the
    // same models and prices.
    static FETCHED: OnceLock<Result<Fetched, Error>> = OnceLock::new();
    if let Some(problem) = install(session, &FETCHED, read) {
        eprintln!("warning: LiteLLM's models couldn't be read: {problem}");
    }
}

/// Publishes what `fetched` holds, reading it first if nothing did; why there are no models, if it failed.
fn install(session: &mut Session, fetched: &OnceLock<Result<Fetched, Error>>, read: impl FnOnce() -> Result<Fetched, Error>) -> Option<String> {
    if !names_listed(session) {
        return None;
    }
    match fetched.get_or_init(read).clone() {
        // Says which key's list is missing; the others' models are there.
        Ok(fetched) => model_catalogs::finish(session, 1, fetched).error,
        Err(error) => Some(error.message),
    }
}

fn read() -> Result<Fetched, Error> {
    let saved = nodecraft_engine::settings::peek();
    // Without a server nothing is asked, neither the keychain nor the network.
    if model_catalogs::sources(&saved.providers).is_empty() {
        return Ok(Fetched::default());
    }
    let http = nodecraft_providers::http::ReqwestHttp::new().map_err(|e| Error::new(ErrorKind::Unsupported, e.message))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Error::new(ErrorKind::Unsupported, "can't start reading the model list"))?;
    let env = HostEnv { keys: &KeyringStore, http: Arc::new(http), settings: &saved.providers, now_ms: Arc::new(|| 0), progress: None };
    let mut read = Vec::new();
    // Those that answered in time count.
    let _ = runtime.block_on(async { tokio::time::timeout(Duration::from_secs(60), model_catalogs::fetch_each(&env, |one| read.push(one))).await });
    let late = Error::new(ErrorKind::Timeout, "the server didn't answer within 60 seconds");
    Ok(Fetched::with_rest_failed(&saved.providers, read, &late))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_graph::{Canvas, Change, Project};
    use nodecraft_nodes::generation::{KIND, MODEL};
    use nodecraft_types::{CanvasId, NodeId, ProjectId};
    use std::cell::Cell;

    /// A project with one image card that names `model`.
    fn project(model: &str) -> Session {
        let canvas = CanvasId::from_bytes([2; 16]);
        let mut project = Project::new(ProjectId::from_bytes([1; 16]), "Public fixture").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
        let mut session = Session::new(project).unwrap();
        let params = [(MODEL.into(), Value::Text(model.into()))].into();
        let node = session.kinds().get(KIND).unwrap().instantiate_instance(NodeId::from_bytes([3; 16]), Default::default(), &params).unwrap();
        session.dispatch("node.add", &serde_json::json!({"canvas": canvas, "node": node})).unwrap();
        session
    }

    #[test]
    fn a_project_that_names_no_listed_model_reads_nothing() {
        let read = || panic!("nothing may be asked");
        assert_eq!(install(&mut project("openai.gpt-image-2"), &OnceLock::new(), read), None);
    }

    #[test]
    fn the_list_is_read_once_and_a_failure_lets_the_command_go_on() {
        let (reads, fetched) = (Cell::new(0), OnceLock::new());
        for _ in 0..2 {
            let mut session = project("litellm.studio-paint");
            let problem = install(&mut session, &fetched, || {
                reads.set(reads.get() + 1);
                Err(Error::new(ErrorKind::Network, "the server can't be reached"))
            });
            assert_eq!(problem.as_deref(), Some("the server can't be reached"));
            assert!(session.dispatch("models.catalog_status", &serde_json::json!({})).is_ok(), "the session goes on");
        }
        assert_eq!(reads.get(), 1);
    }
}
