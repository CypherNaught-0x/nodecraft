//! A batch cut off by a restart: what it finished is on its card at the next launch (#1239).
use super::*;
use nodecraft_providers::{BoxFuture, JobHandle, JobInput, JobProgress, Provider, ProviderError, ProviderJob, Submission};
use std::sync::atomic::AtomicBool;

const BATCH: NodeId = NodeId::from_bytes([98; 16]);

/// Answers at once, but for the owl, which it paints until told to finish.
#[derive(Clone)]
struct Painter {
    go: Arc<AtomicBool>,
    sent: Arc<AtomicUsize>,
}
impl Provider for Painter {
    fn id(&self) -> &str {
        "mock"
    }
    fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        self.sent.fetch_add(1, Ordering::SeqCst);
        let asks = |what: &str| job.inputs.iter().any(|input| matches!(input, JobInput::Text { text, .. } if text.contains(what)));
        let submission = if asks("owl") {
            Submission::Queued(JobHandle { remote_id: "owl".into(), data: serde_json::Value::Null })
        } else {
            Submission::Finished(picture(if asks("fox") { [200, 110, 50] } else { [190, 170, 90] }))
        };
        Box::pin(async move { Ok(submission) })
    }
    fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        let progress = if self.go.load(Ordering::SeqCst) {
            JobProgress::Done(picture([70, 90, 150]))
        } else {
            JobProgress::Running { fraction: None, message: None, partial: None }
        };
        Box::pin(async move { Ok(progress) })
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async { Ok(()) })
    }
    fn poll_interval_ms(&self, _: &JobProgress) -> u64 {
        2
    }
}

pub(super) fn picture([r, g, b]: [u8; 3]) -> nodecraft_providers::Completed {
    let png = nodecraft_media::encode_png(64, 48, &[r, g, b, 255].repeat(64 * 48), &nodecraft_media::Limits::default()).unwrap();
    nodecraft_providers::Completed::new(vec![nodecraft_providers::Output::Bytes { mime: "image/png".into(), bytes: png.into() }])
}

/// A launch of the app, its run journal at `path`: on `project`, or on N fed by a batch of three.
fn launch(provider: &Painter, path: &std::path::Path, opened: Option<Project>) -> Harness<'static, NodeCraftApp> {
    let made = provider.clone();
    let mut h = scene_with(Box::new(move |_, _| Ok(Arc::new(made.clone()))), |project, kinds| {
        if let Some(opened) = opened {
            *project = opened;
            return;
        }
        let mut batch = kinds.get(nodecraft_nodes::batch::ID).unwrap().instantiate_instance(BATCH, Default::default(), &Default::default()).unwrap();
        batch.params.insert("text".into(), Value::Text("A fox\nAn owl\nA hen".into()));
        batch.pos = nodecraft_graph::Position { x: -230.0, y: 120.0 };
        Change::AddNode { canvas: C, node: batch }.apply(project).unwrap();
        Change::SetParam { canvas: C, id: N, name: "prompt".into(), value: Some(Value::Text(String::new())) }.apply(project).unwrap();
        let edge = nodecraft_graph::Edge {
            id: EdgeId::from_bytes([99; 16]),
            from: nodecraft_graph::Endpoint { node: BATCH, port: "item".into() },
            to: nodecraft_graph::Endpoint { node: N, port: "prompt".into() },
            order: 0,
        };
        Change::Connect { canvas: C, edge }.apply(project).unwrap();
    });
    let app = h.state_mut();
    app.runs.as_mut().unwrap().open_journal(path.to_owned());
    // Both cards beside the queue panel.
    app.view.pan -= Vec2::new(165.0, 0.0);
    h
}

fn missing(app: &NodeCraftApp) -> Option<usize> {
    let [result] = &node(app).history[..] else { return None };
    Some(result.incomplete.as_ref().map_or(0, |incomplete| incomplete.missing.len()))
}

#[test]
fn a_batch_cut_off_by_a_restart_is_on_its_card_and_goes_on() {
    let provider = Painter { go: Arc::default(), sent: Arc::default() };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runs.json");
    let mut h = launch(&provider, &path, None);
    h.state_mut().request_runs(vec![N], super::super::generate::RunKind::Generate).unwrap();
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    let held = dir.path().join("held");
    let saved = || std::fs::read_dir(&held).map_or(0, |files| files.flatten().filter(|file| file.path().extension().is_some_and(|ext| ext == "held")).count());
    // The two that finished are on disk, and only the owl is still followed.
    frames_until(&mut h, |_| saved() == 2 && std::fs::read_to_string(&path).is_ok_and(|journal| journal.matches("\"remote_id\"").count() == 1));
    assert_eq!(missing(h.state()), None, "nothing is on the card yet");
    let project = h.state().session.document().clone();
    drop(h);

    let mut h = launch(&provider, &path, Some(project));
    frames_until(&mut h, |app| missing(app) == Some(1) && app.runs.as_ref().is_some_and(|runs| !runs.jobs().is_empty()));
    super::super::tests::pictures(&mut h);
    super::super::tests::cards_done(&mut h);
    assert!(h.query_by_label("Can't preview this image").is_none(), "the pictures came with their result");
    assert!(h.state().runs.as_ref().unwrap().held().is_empty(), "nothing asks for a decision");
    assert_eq!(saved(), 0);
    open_queue(&mut h);
    h.run();
    stop_at::pictured(&mut h, "partial-batch-after-restart");
    assert_eq!(provider.sent.load(Ordering::SeqCst), 3);

    // The owl was still being made: it goes where it is missing.
    provider.go.store(true, Ordering::SeqCst);
    frames_until(&mut h, |app| idle(app) && missing(app) == Some(0));
    assert_eq!(provider.sent.load(Ordering::SeqCst), 3, "nothing is bought twice");
}
