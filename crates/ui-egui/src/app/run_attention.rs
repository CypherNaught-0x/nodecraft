//! Asking for the person while the window isn't in front (#1233): the dock icon bounces or the
//! taskbar entry flashes, once for each run that is over or waits for a decision.
//!
//! Only reads what a pump of the runs brought ([`RunNews`]). It runs from `App::logic`, which eframe
//! calls for a minimised or covered window too, without drawing it; `tick_runs` asks for the next
//! call while anything is going. The desktop only: a page has no say over its browser's window.
use super::NodeCraftApp;
use egui::{UserAttentionType, ViewportCommand};
use nodecraft_engine::run_host::{NewsKind, RunNews};
use std::collections::BTreeSet;

/// A run this short that ended this soon after the window was left is no news: the person has just
/// looked. One that failed, or needs them, is.
pub(super) const SHORT_MS: u64 = 5_000;

#[derive(Default)]
pub(super) struct RunAttention {
    /// When the window was left, on the run host's clock; `None` while it is in front.
    left_ms: Option<u64>,
    /// The person was asked for and hasn't come back yet.
    asking: bool,
    /// The runs that go on and were asked for already.
    told: BTreeSet<u64>,
    /// A run waited for an answer when this last looked: at its price, and in the agent's panel.
    questions: [bool; 2],
    /// The agent's panel waits for a yes to a run.
    agent_waits: bool,
}

impl RunAttention {
    /// Takes over from the session before: the window is the same and what it asked for is still to
    /// be taken back, but the runs of the next session have numbers and a clock of their own.
    pub(super) fn carry(&mut self, before: &Self) {
        self.asking = before.asking;
    }
}

impl NodeCraftApp {
    /// The host's agent waits, or no longer waits, for a yes to a run.
    pub fn set_agent_run_waits(&mut self, waits: bool) {
        self.attention.agent_waits = waits;
    }

    /// One frame, after the runs were pumped: asks for the person if the window isn't in front and
    /// one of them ended or needs a decision, and takes that back once it is. `unquoted`: a run that
    /// waited for its provider couldn't be priced and won't start.
    pub(super) fn attention_frame(&mut self, ctx: &egui::Context, news: &[RunNews], unquoted: bool) {
        let now = self.runs.as_ref().map_or(0, super::runs::Runs::now_ms);
        // `input.focused` is only as new as the last frame that was drawn.
        let front = ctx.input(|input| input.raw.focused);
        let priced = self.run_confirm.as_ref().is_some_and(super::generate::RunConfirm::is_answerable);
        let attention = &mut self.attention;
        let questions = [priced, attention.agent_waits];
        let asked = questions.iter().zip(attention.questions).any(|(now, before)| *now && !before);
        attention.questions = questions;
        let away = if front {
            attention.left_ms = None;
            None
        } else {
            Some(now.saturating_sub(*attention.left_ms.get_or_insert(now)))
        };
        let mut call = asked || unquoted;
        for news in news {
            let wanted = match news.kind {
                NewsKind::Stopped => false,
                NewsKind::Ended => away.is_some_and(|away| away >= SHORT_MS) || news.took_ms.is_none_or(|took| took >= SHORT_MS),
                NewsKind::Failed | NewsKind::Decision => true,
            };
            // One that was told of while the person looked is still to be told of when it ends.
            if wanted && !front {
                call |= news.run.is_none_or(|run| attention.told.insert(run));
            }
            if let Some(run) = news.run.filter(|_| news.is_over()) {
                attention.told.remove(&run);
            }
        }
        if front {
            if std::mem::take(&mut attention.asking) {
                ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(UserAttentionType::Reset));
            }
            return;
        }
        // Saving what was paid for holds a window open that is closing: it needs nobody.
        if !call || super::paid_results::is_closing(ctx) || !self.may_call() {
            return;
        }
        self.attention.asking = true;
        log::debug!("asked for attention: a run is over or needs a decision");
        ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(UserAttentionType::Informational));
    }

    /// Whether the setting is on, in the file too: another window may have turned it off since this
    /// one was last in front.
    fn may_call(&mut self) -> bool {
        if let Some(store) = &mut self.store {
            store.refresh();
        }
        self.use_merged();
        self.store.as_ref().is_none_or(|store| store.get().notices.runs)
    }
}
