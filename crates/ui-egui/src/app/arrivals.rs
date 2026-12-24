//! Results that arrive while the window is open: a new picture or clip comes in once, out of its own
//! average colour. Nothing else does that: not one that scrolls back into sight, one in a project that
//! opens, one that undo brings back, nor an older one somebody picks. View state: nothing of it is saved.
use super::*;
use crate::{preview::Preview, video::VideoView};
use nodecraft_engine::run_jobs::{JobKey, JobState, JobView};
use nodecraft_types::Blake3;

/// How long a result may take from its arrival until there is something of it to draw, in seconds. One
/// that takes longer is simply there.
const READY_WITHIN: f64 = 3.0;

/// What a card's jobs have just made.
struct Arrived {
    at: f64,
    /// The files, and since when each is on screen.
    files: BTreeMap<Blake3, Option<f64>>,
    /// A job that ended without saying what it made: whatever is new on its card in that frame is it.
    unsaid: bool,
    /// The card was drawn in the last frame.
    seen: bool,
}

#[derive(Default)]
pub(super) struct Arrivals {
    canvas: Option<CanvasId>,
    /// The cards at work in the last frame, with their jobs.
    working: BTreeMap<NodeId, BTreeSet<JobKey>>,
    /// The files those cards have shown meanwhile: one of these that is made again looks no different.
    shown: BTreeMap<NodeId, BTreeSet<Blake3>>,
    arrived: BTreeMap<NodeId, Arrived>,
}

impl Arrivals {
    /// Notes what arrived since the last frame. Call before the cards are drawn.
    pub(super) fn refresh(&mut self, jobs: &[JobView], canvas: CanvasId, ctx: &egui::Context) {
        if self.canvas != Some(canvas) {
            *self = Self { canvas: Some(canvas), ..Self::default() };
        }
        if jobs.is_empty() && self.working.is_empty() && self.arrived.is_empty() {
            return;
        }
        let now = ctx.input(|i| i.time);
        let mut working: BTreeMap<NodeId, BTreeSet<JobKey>> = BTreeMap::new();
        for job in jobs.iter().filter(|job| job.canvas == canvas) {
            if !job.state.is_final() {
                working.entry(job.node).or_default().insert(job.key);
            } else if job.state == JobState::Done && self.working.get(&job.node).is_some_and(|jobs| jobs.contains(&job.key)) {
                let arrived = self.arrived.entry(job.node).or_insert_with(|| Arrived { at: now, files: BTreeMap::new(), unsaid: false, seen: true });
                arrived.at = now;
                let shown = self.shown.get(&job.node);
                match &job.made {
                    Some(made) => {
                        let new = made.assets.iter().filter(|file| !shown.is_some_and(|shown| shown.contains(file)));
                        arrived.files.extend(new.map(|file| (*file, None)));
                    }
                    None => arrived.unsaid = true,
                }
            }
        }
        let settle = f64::from(theme::DARK.motion_settle);
        self.arrived.retain(|node, arrived| {
            // Its card shows all of a run at once: until the last job is done there is nothing to see.
            if working.contains_key(node) {
                arrived.at = now;
                arrived.seen = true;
            }
            let seen = std::mem::take(&mut arrived.seen);
            // A clock that went backwards has waited long enough.
            let waits = (0.0..READY_WITHIN).contains(&(now - arrived.at));
            arrived.files.retain(|_, since| since.map_or(waits, |since| (0.0..settle).contains(&(now - since))));
            seen && (!arrived.files.is_empty() || arrived.unsaid && waits)
        });
        self.shown.retain(|node, _| working.contains_key(node) || self.arrived.contains_key(node));
        self.working = working;
        if theme::reduced_motion(ctx) {
            self.arrived.clear();
        }
    }

    /// How far `file` has come in on `node`'s card, from 0 to 1, now that it is drawn there if `ready`.
    fn share(&mut self, ctx: &egui::Context, node: NodeId, file: Blake3, ready: bool) -> f32 {
        let works = self.working.contains_key(&node);
        let Some(arrived) = self.arrived.get_mut(&node) else {
            if works {
                self.shown.entry(node).or_default().insert(file);
            }
            return 1.0;
        };
        arrived.seen = true;
        let now = ctx.input(|i| i.time);
        if arrived.unsaid && arrived.at == now && !works && !self.shown.get(&node).is_some_and(|shown| shown.contains(&file)) {
            arrived.files.entry(file).or_insert(None);
        }
        let Some(since) = arrived.files.get_mut(&file).filter(|_| ready) else { return 1.0 };
        let share = (now - *since.get_or_insert(now)) / f64::from(theme::DARK.motion_settle);
        if share >= 1.0 {
            return 1.0;
        }
        ctx.request_repaint();
        egui::emath::easing::quadratic_out(share.max(0.0) as f32)
    }

    pub(super) fn picture(&mut self, ctx: &egui::Context, node: NodeId, file: Blake3, mut picture: Preview) -> Preview {
        let ready = matches!(picture, Preview::Ready { .. });
        let share = self.share(ctx, node, file, ready);
        if let Preview::Ready { developed, .. } = &mut picture {
            *developed = share;
        }
        picture
    }

    pub(super) fn clip(&mut self, ctx: &egui::Context, node: NodeId, file: Blake3, mut clip: VideoView) -> VideoView {
        let ready = matches!(clip, VideoView::Frame { .. });
        let share = self.share(ctx, node, file, ready);
        if let VideoView::Frame { developed, .. } = &mut clip {
            *developed = share;
        }
        clip
    }
}
