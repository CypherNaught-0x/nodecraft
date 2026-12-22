//! The queue panel (#82): every job the run host is running or recently ran, newest first, with
//! its card, provider and model, status and price. A live job can be cancelled; a failed or
//! cancelled model job can be retried, which quotes it again first like Generate does.
//!
//! Above the jobs, paid results a run couldn't keep (#369) wait for a decision: record again,
//! put on the canvas, or discard. None of these calls the provider again.
use super::*;
use nodecraft_engine::run_host::{HeldAction, HeldView, MAX_HELD};
use nodecraft_engine::run_jobs::{JobState, JobView, cause_of, failure_hint, failure_label};

/// What a click in the panel asked for, applied after it is drawn.
enum Action {
    Cancel(nodecraft_engine::run_jobs::JobKey),
    Retry(NodeId),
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
            egui::ScrollArea::vertical().max_height(t.minimap_height * 2.0).show(ui, |ui| {
                egui::Grid::new("queue_rows").num_columns(5).spacing([t.control_gap * 2.0, t.control_gap]).striped(true).show(ui, |ui| {
                    for view in &jobs {
                        self.queue_row(ui, view, t, &mut action);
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
        egui::Grid::new("queue_held").num_columns(3).spacing([t.control_gap * 2.0, t.control_gap]).striped(true).show(ui, |ui| {
            for view in held {
                let node = self.session.document().canvases().get(&view.canvas).and_then(|canvas| canvas.nodes().get(&view.node));
                let title = node.map_or_else(
                    || "Deleted card".to_owned(),
                    |node| crate::card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor())),
                );
                ui.label(title).on_hover_text(format!("{} · {}", view.provider, view.model));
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
        });
        ui.separator();
    }

    fn queue_row(&self, ui: &mut egui::Ui, view: &JobView, t: &Tokens, action: &mut Option<Action>) {
        let node = self.session.document().canvases().get(&view.canvas).and_then(|canvas| canvas.nodes().get(&view.node));
        let title = node.map_or_else(
            || "Deleted card".to_owned(),
            |node| crate::card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor())),
        );
        ui.label(title);
        match (&view.provider, &view.model) {
            (Some(provider), Some(model)) => ui.label(format!("{provider} · {model}")),
            (Some(provider), None) => ui.label(provider.as_str()),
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
            ui.label(egui::RichText::new(view.status()).color(color));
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
        } else if matches!(view.state, JobState::Failed { .. } | JobState::Cancelled) && view.provider.is_some() {
            let can = view.canvas == self.canvas && node.is_some() && self.runs.as_ref().is_some_and(|runs| !runs.is_running(view.canvas, view.node));
            if ui
                .add_enabled(can, egui::Button::new("Retry"))
                .on_hover_text("Quote this card again and run it")
                .on_disabled_hover_text("Open its canvas, and wait for its card to finish running, to retry it")
                .clicked()
            {
                *action = Some(Action::Retry(view.node));
            }
        } else {
            ui.label("");
        }
    }
}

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

/// The run status a card shows under itself: what its job is doing, or why its last run failed.
pub(super) fn card_status(runs: &super::runs::Runs, canvas: CanvasId, node: NodeId, t: &Tokens) -> Option<(String, egui::Color32, Option<String>)> {
    if let Some(status) = runs.card_status(canvas, node) {
        return Some((status, t.accent_text, None));
    }
    let why = runs.failure(canvas, node)?;
    let cause = cause_of(why);
    let label = cause.map_or_else(|| "Run failed".to_owned(), |cause| format!("Run failed: {}", failure_label(cause, why)));
    let hover = cause.map_or_else(|| why.to_owned(), |cause| format!("{why}\n\n{}", failure_hint(cause, why)));
    Some((label, t.danger, Some(hover)))
}
