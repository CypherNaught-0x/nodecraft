//! The queue panel (#82): every job the run host is running or recently ran, newest first, with
//! its card, provider and model, status and price. A live job can be cancelled; a failed or
//! cancelled model job can be retried, which quotes it again first like Generate does. A card that
//! was never sent, because it or a card it waited for was stopped, has a row too. Cancel all stops
//! what waits behind the running jobs as well.
//!
//! Above the jobs, paid results a run couldn't keep (#369) wait for a decision: record again,
//! put on the canvas, or discard. None of these calls the provider again.
use super::*;
use nodecraft_engine::provider_names::provider_name;
use nodecraft_engine::run_host::{HeldAction, HeldView, MAX_HELD};
use nodecraft_engine::run_jobs::{JobState, JobView, cause_of, failure_hint, failure_label};

/// What a click in the panel asked for, applied after it is drawn.
enum Action {
    Cancel(nodecraft_engine::run_jobs::JobKey),
    /// Every job that hasn't ended.
    CancelAll,
    Show(CanvasId, NodeId),
    Retry(NodeId),
    /// A failed card and the cards that were waiting for it.
    Continue(Vec<NodeId>),
    Clear,
    /// A held result's command (`run.held_retry`, …) and its id.
    Held(&'static str, u64),
}

impl NodeCraftApp {
    /// The toggle's label: "Queue", or "Queue (N)" while N jobs are queued or running.
    pub(super) fn queue_label(&self) -> Option<String> {
        let runs = self.runs.as_ref()?;
        let live = runs.jobs().iter().filter(|view| !view.state.is_final()).count();
        let held = runs.held().len();
        Some(match (live, held) {
            (0, 0) => "Queue".into(),
            (live, 0) => format!("Queue ({live})"),
            (0, held) => format!("Queue ({held} held)"),
            (live, held) => format!("Queue ({live}, {held} held)"),
        })
    }

    pub(super) fn queue_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        if !self.queue_open {
            return;
        }
        let Some(runs) = &self.runs else { return };
        let jobs: Vec<JobView> = runs.jobs().iter().rev().cloned().collect();
        let held: Vec<HeldView> = runs.held().to_vec();
        let mut open = true;
        let mut action = None;
        crate::floating::panel(ctx, "Queue", egui::Id::new("nodecraft.queue"), crate::floating::Home::RightTop, t).open(&mut open).show(ctx, |ui| {
            if !held.is_empty() {
                self.held_section(ui, &held, t, &mut action);
            }
            if jobs.is_empty() && held.is_empty() {
                ui.label(egui::RichText::new("Nothing has run yet. Jobs appear here while they run.").color(t.text_muted));
                return;
            }
            if jobs.is_empty() {
                return;
            }
            cancel_all(ui, &jobs, runs.behind(), t, &mut action);
            let left = self.session.document().canvases().get(&self.canvas).and_then(|canvas| runs.left_waiting(canvas));
            rows(ui, "queue_rows_scroll", t.minimap_height * 2.0, t, |ui| {
                egui::Grid::new("queue_rows").num_columns(5).spacing([t.control_gap * 2.0, t.control_gap]).striped(true).show(ui, |ui| {
                    for view in &jobs {
                        self.queue_row(ui, view, left.as_ref(), t, &mut action);
                        ui.end_row();
                    }
                });
            });
            if jobs.iter().any(|view| view.state.is_final()) && ui.button("Clear finished").clicked() {
                action = Some(Action::Clear);
            }
        });
        self.queue_open = open;
        let result = match action {
            Some(Action::Cancel(key)) => self.runs.as_mut().map_or(Ok(()), |runs| runs.cancel(key)),
            Some(Action::CancelAll) => self.session.dispatch("run.cancel_all", &serde_json::json!({"accept_loss": true})).map(|_| ()),
            Some(Action::Show(canvas, node)) => {
                self.show_card(canvas, node);
                Ok(())
            }
            Some(Action::Continue(nodes)) => self.request_runs(nodes, super::generate::RunKind::Continue),
            Some(Action::Retry(node)) => self.request_run(node, super::generate::RunKind::Generate),
            Some(Action::Clear) => {
                if let Some(runs) = &mut self.runs {
                    runs.clear_finished();
                }
                Ok(())
            }
            Some(Action::Held(command, id)) => {
                let done = self.session.dispatch(command, &serde_json::json!({"id": id})).map(|_| ());
                if let Some(runs) = &mut self.runs {
                    runs.refresh_held();
                }
                done
            }
            None => Ok(()),
        };
        if let Err(error) = result {
            self.notice = self.notices.error(error.message);
        }
    }

    /// The held results, each with what can be done with it.
    fn held_section(&self, ui: &mut egui::Ui, held: &[HeldView], t: &Tokens, action: &mut Option<Action>) {
        let full = held.len() >= MAX_HELD;
        let heading = if full {
            format!("{} paid results need a decision before anything else runs", held.len())
        } else if held.len() == 1 {
            "1 result isn't on its card".to_owned()
        } else {
            format!("{} results aren't on their cards", held.len())
        };
        ui.label(egui::RichText::new(heading).color(if full { t.danger } else { t.text }));
        let kept = if let [view] = held {
            if view.saved {
                "It is kept across restarts until you decide. Nothing here is sent or charged again."
            } else {
                "It is kept until NodeCraft quits. Nothing here is sent or charged again."
            }
        } else if held.iter().all(|view| view.saved) {
            "They are kept across restarts until you decide. Nothing here is sent or charged again."
        } else if held.iter().any(|view| view.saved) {
            "Those marked “until quit” are lost when NodeCraft quits; the rest are kept across restarts. Nothing here is sent or charged again."
        } else {
            "They are kept until NodeCraft quits. Nothing here is sent or charged again."
        };
        ui.label(egui::RichText::new(kept).color(t.text_muted));
        let marked = held.iter().any(|view| view.saved) && held.iter().any(|view| !view.saved);
        let grid = egui::Grid::new("queue_held").num_columns(3).spacing([t.control_gap * 2.0, t.control_gap]).striped(true);
        let list = |ui: &mut egui::Ui| {
            for view in held {
                let node = self.session.document().canvases().get(&view.canvas).and_then(|canvas| canvas.nodes().get(&view.node));
                let title = node.map_or_else(
                    || "Deleted card".to_owned(),
                    |node| crate::card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor())),
                );
                ui.label(title).on_hover_text(format!("{} · {}", provider_name(&view.provider), view.model));
                ui.horizontal(|ui| {
                    ui.add(crate::icons::Icon::Error.image(ui.ctx(), t.icon_size, t).tint(t.danger));
                    ui.label(egui::RichText::new(&view.reason).color(t.danger));
                    if marked && !view.saved {
                        ui.label(egui::RichText::new("until quit").color(t.text_muted))
                            .on_hover_text("Too large to keep across restarts, or it couldn't be saved");
                    }
                });
                ui.horizontal(|ui| {
                    let idle = view.pending.is_none();
                    let retry = ui.add_enabled(idle && view.retry, egui::Button::new("Retry"));
                    let retry = if view.retry {
                        retry.on_hover_text("Record it on its card; nothing is sent or charged")
                    } else {
                        retry.on_disabled_hover_text("Its step needed other jobs' results too")
                    };
                    if retry.clicked() {
                        *action = Some(Action::Held("run.held_retry", view.id));
                    }
                    if ui
                        .add_enabled(idle, egui::Button::new("Put on canvas"))
                        .on_hover_text("Add its outputs as source nodes beside its card")
                        .on_disabled_hover_text("Wait for its pending request to finish")
                        .clicked()
                    {
                        *action = Some(Action::Held("run.held_place", view.id));
                    }
                    if ui
                        .add_enabled(idle, egui::Button::new("Discard"))
                        .on_hover_text("Let it go; its charge stands")
                        .on_disabled_hover_text("Wait for its pending request to finish")
                        .clicked()
                    {
                        *action = Some(Action::Held("run.held_discard", view.id));
                    }
                    if let Some(pending) = view.pending {
                        ui.label(egui::RichText::new(if pending == HeldAction::Retry { "Retrying…" } else { "Placing…" }).color(t.text_muted));
                    }
                });
                ui.end_row();
            }
        };
        rows(ui, "queue_held_scroll", f32::INFINITY, t, |ui| {
            grid.show(ui, list);
        });
        ui.separator();
    }

    fn queue_row(&self, ui: &mut egui::Ui, view: &JobView, left: Option<&super::runs::LeftWaiting>, t: &Tokens, action: &mut Option<Action>) {
        let node = self.session.document().canvases().get(&view.canvas).and_then(|canvas| canvas.nodes().get(&view.node));
        let title = node.map_or_else(
            || "Deleted card".to_owned(),
            |node| crate::card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor())),
        );
        if node.is_none() {
            ui.label(title);
        } else if ui.add(egui::Button::new(title).frame(false)).on_hover_text("Show this card").clicked() {
            *action = Some(Action::Show(view.canvas, view.node));
        }
        match (&view.provider, &view.model) {
            (Some(provider), Some(model)) => ui.label(format!("{} · {model}", provider_name(provider))),
            (Some(provider), None) => ui.label(provider_name(provider)),
            _ if view.skipped => ui.label(""),
            _ => ui.label(egui::RichText::new("Local").color(t.text_muted)),
        };
        let color = match &view.state {
            JobState::Failed { .. } => t.danger,
            JobState::Done | JobState::Cancelled => t.text_muted,
            _ => t.accent_text,
        };
        if let JobState::Failed { reason, cause } = &view.state {
            let hint = cause.or_else(|| cause_of(reason)).map(|cause| failure_hint(cause, reason));
            ui.vertical(|ui| {
                let id = details_id(view.key);
                let mut open = ui.data(|data| data.get_temp::<bool>(id)).unwrap_or(false);
                ui.horizontal(|ui| {
                    // The error icon beside the danger colour: colour is never the only cue (#1110).
                    ui.add(crate::icons::Icon::Error.image(ui.ctx(), t.icon_size, t).tint(color));
                    ui.label(egui::RichText::new(view.status()).color(color))
                        .on_hover_text(hint.map_or_else(|| reason.clone(), |hint| format!("{reason}\n\n{hint}")));
                    // A selectable link is read out as plain text.
                    ui.style_mut().interaction.selectable_labels = false;
                    if ui.link(if open { HIDE_DETAILS } else { SHOW_DETAILS }).clicked() {
                        open = !open;
                        ui.data_mut(|data| data.insert_temp(id, open));
                    }
                });
                if open {
                    details(ui, view, reason, hint, t);
                }
            });
        } else {
            let status = ui.label(egui::RichText::new(view.status()).color(color));
            if view.skipped {
                status.on_hover_text(NEVER_SENT);
            }
        }
        ui.label(price(view));
        if !view.state.is_final() {
            if ui
                .add_enabled(!view.cancel_requested, egui::Button::new("Cancel"))
                .on_hover_text("Stop this job")
                .on_disabled_hover_text("It is already stopping")
                .clicked()
            {
                *action = Some(Action::Cancel(view.key));
            }
        } else if matches!(view.state, JobState::Failed { .. } | JobState::Cancelled) && (view.provider.is_some() || view.skipped) {
            let can = view.canvas == self.canvas && node.is_some() && self.runs.as_ref().is_some_and(|runs| !runs.is_running(view.canvas, view.node));
            const WAIT: &str = "Open its canvas, and wait for its card to finish running, to retry it";
            let waiting = left.filter(|_| can).map(|left| left.with(view.node)).filter(|cards| cards.len() > 1);
            // Nothing already paid for is paid for again on the side: a held result waits for its
            // own decision, and another card that may have been charged for its own Retry.
            let waiting = waiting.filter(|cards| {
                self.runs.as_ref().is_some_and(|runs| {
                    let paid = |node: NodeId| {
                        let card = runs.card(view.canvas, node);
                        card.held || (node != view.node && card.maybe_charged)
                    };
                    !cards.iter().copied().any(paid)
                })
            });
            ui.horizontal(|ui| {
                if ui.add_enabled(can, egui::Button::new("Retry")).on_hover_text("Quote this card again and run it").on_disabled_hover_text(WAIT).clicked() {
                    *action = Some(Action::Retry(view.node));
                }
                // Retry runs this card alone, and what needed its result would still wait.
                if let Some(cards) = waiting {
                    let others = cards.len().saturating_sub(1);
                    let hint = format!("Quote this card and the {others} card{} that couldn't run without it as one run", if others == 1 { "" } else { "s" });
                    if ui.button(super::generate::CONTINUE).on_hover_text(hint).clicked() {
                        *action = Some(Action::Continue(cards));
                    }
                }
            });
        } else {
            ui.label("");
        }
    }
}

/// The jobs a cancel of everything would stop now: not ended, and not stopping already.
fn stoppable(jobs: &[JobView]) -> impl Iterator<Item = &JobView> {
    jobs.iter().filter(|view| !view.state.is_final() && !view.cancel_requested)
}

/// What stopping all of them can't take back, and whether there is any such: those of them already
/// sent, then those asked to stop before. Jobs that ended aren't spoken of: their rows say what they
/// cost.
pub(super) fn may_be_billed(jobs: &[JobView]) -> (String, bool) {
    let billable = |view: &&JobView| view.sent && view.provider.is_some();
    let sent = stoppable(jobs).filter(billable).count();
    let stopping = jobs.iter().filter(|view| !view.state.is_final() && view.cancel_requested).filter(billable).count();
    let billed = match sent {
        // With nothing left to ask, "none" would read as if nothing could be billed.
        0 if stoppable(jobs).next().is_none() => String::new(),
        0 => "None of these has been sent yet".to_owned(),
        1 => "1 is already running and may still be billed".to_owned(),
        more => format!("{more} are already running and may still be billed"),
    };
    let other = if billed.is_empty() { "" } else { "more " };
    let stopping = match stopping {
        0 => String::new(),
        1 => format!("1 {other}is already stopping and may still be billed"),
        jobs => format!("{jobs} {other}are already stopping and may still be billed"),
    };
    let may_be = sent > 0 || !stopping.is_empty();
    (
        match (billed.is_empty(), stopping.is_empty()) {
            (false, false) => format!("{billed}. {stopping}"),
            _ => billed + &stopping,
        },
        may_be,
    )
}

/// The button that stops every job, and what waits behind them, over what it can't take back.
/// Nothing when there is one job and nothing behind it: its own row does the same. `behind` is
/// [`super::runs::Runs::behind`].
fn cancel_all(ui: &mut egui::Ui, jobs: &[JobView], behind: (usize, bool), t: &Tokens, action: &mut Option<Action>) {
    let count = stoppable(jobs).count();
    let (waiting, more) = behind;
    if count < 2 && !more {
        return;
    }
    let label = if count < 2 { "Cancel all".to_owned() } else { format!("Cancel all {count} jobs") };
    if ui.button(label).on_hover_text("Stop everything running or queued, and what waits for it").clicked() {
        *action = Some(Action::CancelAll);
    }
    let (billed, may_be) = may_be_billed(jobs);
    let unsent = match waiting {
        0 if more => "Their next steps won't be sent".to_owned(),
        0 => String::new(),
        1 => "1 waiting card won't be sent".to_owned(),
        cards => format!("{cards} waiting cards won't be sent"),
    };
    let text = [billed, unsent].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join(". ");
    // On a line of its own, where it wraps: beside the button it would push the panel wider than
    // a small window.
    ui.label(egui::RichText::new(text).color(if may_be { t.stale } else { t.text_muted }));
}

/// The panel's rows, at most `height` tall: as wide as they are, or as the window leaves room for,
/// and scrolled sideways past that, so their last buttons can always be reached.
fn rows(ui: &mut egui::Ui, id: &str, height: f32, t: &Tokens, add: impl FnOnce(&mut egui::Ui)) {
    let key = ui.id().with((id, "width"));
    // Measured by the last pass: a scroll area takes the width it is given, not its content's.
    let last = ui.data(|data| data.get_temp::<f32>(key)).unwrap_or_default();
    let room = crate::floating::body_width(ui.ctx(), t);
    ui.set_min_width(last.min(room));
    let shown = egui::ScrollArea::both().id_salt(id).max_height(height).show(ui, |ui| {
        add(ui);
        if last > room {
            // The bar that scrolls sideways floats over the content: keep it off the last row.
            let bar = ui.spacing().scroll;
            ui.add_space(bar.bar_inner_margin + bar.bar_width + bar.bar_outer_margin);
        }
    });
    let width = shown.content_size.x;
    if width.is_finite() && (width - last).abs() > 0.5 {
        ui.data_mut(|data| data.insert_temp(key, width));
        ui.ctx().request_discard("the queue's rows changed width");
    }
}

/// The stop button beside a running card's status. `at` is where it starts, in the canvas's
/// world space. Returns whether it was clicked.
#[allow(clippy::too_many_arguments)]
pub(super) fn stop_button(ui: &egui::Ui, painter: &egui::Painter, view: &CanvasView, viewport: Rect, card: Rect, at: Pos2, node: NodeId, t: &Tokens) -> bool {
    let rect = Rect::from_min_size(at, Vec2::splat(t.label_size));
    let hit = crate::theme::badge_hit(view.rect_to_screen(viewport.min, rect), t.min_target, view.rect_to_screen(viewport.min, card).bottom());
    let response = ui.interact(hit, ui.id().with(("run_stop", node)), Sense::click());
    let state = crate::theme::State::of(&response);
    if state != crate::theme::State::Rest {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    crate::icons::Icon::Close.paint(ui.ctx(), painter, rect, state.tint(t.text_muted, t.text), t);
    crate::focus::ring_if_focused(ui, painter, &response, rect, t.control_gap, 1.0 / view.zoom, t);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, STOP));
    response.on_hover_text("Stop this card for this run, and what waits for it. A job already sent may still be billed.").clicked()
}

/// The stop button's name.
pub(super) const STOP: &str = "Stop this card";

/// The link beside a failure that says more about it, and what it says once it does.
pub(super) const SHOW_DETAILS: &str = "Show details";
const HIDE_DETAILS: &str = "Hide details";

/// Where the panel remembers that a failed job's details are shown.
fn details_id(key: nodecraft_engine::run_jobs::JobKey) -> egui::Id {
    egui::Id::new(("queue_details", key.run, key.job.0))
}

/// Why a job failed, what to do about it and what the tool it ran said, to read and copy.
fn details(ui: &mut egui::Ui, view: &JobView, reason: &str, hint: Option<&str>, t: &Tokens) {
    ui.set_max_width(t.minimap_height * 2.0);
    ui.add(egui::Label::new(reason).wrap());
    if let Some(hint) = hint {
        ui.add(egui::Label::new(hint).wrap());
    }
    if let Some(detail) = &view.detail {
        ui.label(egui::RichText::new("The video tool said:").color(t.text_muted));
        ui.add(egui::Label::new(egui::RichText::new(detail).monospace()).wrap());
    }
}

impl NodeCraftApp {
    /// Opens the queue at card `node`'s failed job, with its details shown.
    pub(super) fn show_failure(&mut self, ctx: &egui::Context, node: NodeId) {
        if let Some(key) = self.runs.as_ref().and_then(|runs| runs.failed_job(self.canvas, node)) {
            ctx.data_mut(|data| data.insert_temp(details_id(key), true));
            self.queue_open = true;
        }
    }
}

/// The price column: the run's estimate, since the settled charge isn't shown here yet. A job
/// that may have reached the provider is never shown as refunded or free.
fn price(view: &JobView) -> String {
    if view.skipped {
        return "Not charged".into();
    }
    if view.provider.is_none() {
        return "Free".into();
    }
    let estimate = view.estimate.map(|estimate| {
        let estimate = nodecraft_exec::cost::format_money(estimate);
        if view.up_to { format!("Up to {estimate}") } else { format!("{estimate} est.") }
    });
    match (&view.state, estimate) {
        (JobState::Cancelled | JobState::Failed { .. }, _) if !view.sent => "Not charged".into(),
        (JobState::Cancelled | JobState::Failed { .. }, Some(estimate)) => format!("{estimate}, unresolved"),
        (JobState::Cancelled | JobState::Failed { .. }, None) => "Unresolved".into(),
        (_, Some(estimate)) => estimate,
        (_, None) => "Unpriced".into(),
    }
}

/// Why a card stopped before it got a job has nothing to show.
const NEVER_SENT: &str = "It was stopped, or a card it waits for was, so nothing of it was sent";

/// The run status a card shows under itself.
pub(super) struct CardStatus {
    pub text: String,
    pub color: egui::Color32,
    /// More about it, on hover.
    pub why: Option<String>,
    /// Its run failed: the error icon leads the text.
    pub failed: bool,
    /// It has a job queued or running.
    pub live: bool,
}

/// What a card's job is doing, why its last run failed, or that it was stopped.
pub(super) fn card_status(runs: &super::runs::Runs, canvas: CanvasId, node: NodeId, t: &Tokens) -> Option<CardStatus> {
    if let Some(text) = runs.card_status(canvas, node) {
        return Some(CardStatus { text, color: t.accent_text, why: None, failed: false, live: true });
    }
    if let Some(why) = runs.failure(canvas, node) {
        let cause = cause_of(why);
        let text = cause.map_or_else(|| "Run failed".to_owned(), |cause| format!("Run failed: {}", failure_label(cause, why)));
        let why = cause.map_or_else(|| why.to_owned(), |cause| format!("{why}\n\n{}", failure_hint(cause, why)));
        return Some(CardStatus { text, color: t.danger, why: Some(why), failed: true, live: false });
    }
    let unsent = runs.stopped(canvas, node)?;
    let why = if unsent {
        NEVER_SENT
    } else if runs.card(canvas, node).maybe_charged {
        "It was stopped after it was sent, so it may still be billed"
    } else {
        "It was stopped before it finished"
    };
    Some(CardStatus { text: "Stopped".into(), color: t.text_muted, why: Some(why.into()), failed: false, live: false })
}
