//! The queue panel (#82): every job the run host is running or recently ran, in three groups (now,
//! needs you, finished) with the newest first in each, and with its card, provider and model, status
//! and price. A live job can be cancelled; a failed or cancelled model job can be retried, which
//! quotes it again first like Generate does. A card that was never sent, because it or a card it
//! waited for was stopped, has a row too. Cancel all stops what waits behind the running jobs as well.
//!
//! Before the failed jobs, results a run couldn't keep (#369) wait for a decision: record again,
//! put on the canvas, or discard. None of these calls the provider again.
//!
//! Filters list the running, failed or unresolved jobs alone, where there are others too. More than
//! one job has a total over the list, of the jobs listed.
mod costs;

use self::costs::{Filter, price, status, totals};
use super::shell::open_charges::is_open;
use super::*;
use crate::controls::{self, Look, Size, Tile};
use crate::icons::Icon;
use crate::type_roles::Role;
use nodecraft_engine::provider_names::provider_name;
use nodecraft_engine::run_host::{HeldAction, HeldView, MAX_HELD};
use nodecraft_engine::run_jobs::{JobState, JobView, cause_of, failure_label, is_limit_stop, names_a_charge};

/// What a click in the panel asked for, applied after it is drawn.
enum Action {
    Cancel(nodecraft_engine::run_jobs::JobKey),
    /// Every job that hasn't ended.
    CancelAll,
    Show(CanvasId, NodeId),
    Retry(NodeId),
    /// A failed card and the cards that were waiting for it.
    Continue(Vec<NodeId>),
    /// What a run that stopped at its limit left out.
    Further(Vec<NodeId>),
    Clear,
    /// A held result's command (`run.held_retry`, …) and its id.
    Held(&'static str, u64),
    /// Every held result of the open project goes on the canvas.
    PlaceAll,
    /// Settle what may have been billed.
    #[cfg(not(target_arch = "wasm32"))]
    Charges,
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
            // Opened again, it shows everything: a filter left behind would hide what is new.
            ctx.data_mut(|data| data.remove::<Filter>(filter_id()));
            return;
        }
        let Some(runs) = &self.runs else { return };
        let jobs: Vec<JobView> = runs.jobs().iter().rev().cloned().collect();
        let held: Vec<HeldView> = runs.held().to_vec();
        let mut open = true;
        let mut action = None;
        let pictures = pictures(&mut self.previews, &self.session, &jobs, ctx, t);
        let Some(runs) = &self.runs else { return };
        let mut filter = chosen(ctx);
        let filters = Filter::offered(&jobs, filter);
        let left = self.session.document().canvases().get(&self.canvas).and_then(|canvas| runs.left_waiting(canvas));
        self.shell.charges.read(&self.session);
        let charges = self.shell.charges.count();
        let empty = jobs.is_empty() && held.is_empty() && charges == 0;
        let finished = jobs.iter().any(|view| view.state.is_final());
        // The room at the right of every row for the button that stops one, while any has one.
        let stops = if jobs.iter().any(|view| !view.state.is_final()) { t.card_row_height } else { 0.0 };
        let session = crate::budgets::session_line(&runs.spent(&self.session), &self.budget_caps);
        let panel = crate::floating::panel(ctx, "Queue", egui::Id::new("nodecraft.queue"), crate::floating::Home::RightTop, t)
            .open(&mut open)
            .hint(counts(&jobs))
            .default_width(t.side_panel_width.min(crate::floating::body_width(ctx, t)));
        let body = |ui: &mut egui::Ui| {
            if empty {
                controls::empty(ui, t, Icon::Queue, "Nothing has run yet", "Jobs appear here while they run.", None);
                return;
            }
            let row = |ui: &mut egui::Ui, view: &JobView, offers: bool, action: &mut Option<Action>| {
                let picture = pictures.get(&view.key).copied();
                self.queue_row(ui, view, picture, stops, left.as_ref(), offers, t, action);
            };
            if !filters.is_empty() {
                controls::segmented(ui, t, "Jobs to show", &mut filter, &filters);
            }
            if jobs.len() > 1 {
                totals_row(ui, jobs.iter().filter(|view| filter.has(view)), t);
            }
            let group_of = |view: &JobView| match Group::of(view) {
                Group::NeedsYou if runs.is_put_right(view.key) && !is_open(view) => Group::Finished,
                group => group,
            };
            let of = |group: Group| jobs.iter().filter(move |view| group_of(view) == group && filter.has(view)).peekable();
            let held_too = !held.is_empty() && filter == Filter::All;
            // One can be left of a job that isn't listed any more.
            let charges = if matches!(filter, Filter::All | Filter::Unresolved) { charges } else { 0 };
            let live = of(Group::Now).peek().is_some();
            let yours = held_too || charges > 0 || of(Group::NeedsYou).peek().is_some();
            let above = !filters.is_empty() || jobs.len() > 1;
            let head = |ui: &mut egui::Ui, title: &str, first: bool| {
                if first && !above {
                    controls::first_head(ui, t, title)
                } else {
                    controls::section_head(ui, t, title, "")
                };
            };
            if live {
                now(ui, &jobs, runs.behind(), !above, t, &mut action);
                of(Group::Now).for_each(|view| row(ui, view, true, &mut action));
            }
            if yours {
                head(ui, "Needs you", !live);
                #[cfg(not(target_arch = "wasm32"))]
                if charges > 0 && open_charges(ui, charges, t) {
                    action = Some(Action::Charges);
                }
                if held_too {
                    self.held_section(ui, &held, t, &mut action);
                }
                for (view, offers) in once_per_card(of(Group::NeedsYou).collect(), |view| self.goes_on(view)) {
                    row(ui, view, offers, &mut action);
                }
            }
            if of(Group::Finished).peek().is_some() {
                head(ui, "Finished", !live && !yours);
                of(Group::Finished).for_each(|view| row(ui, view, true, &mut action));
            }
            if !yours && !jobs.iter().any(|view| filter.has(view)) {
                ui.add_space(t.space_s);
                controls::note(ui, t, filter.nothing());
            }
        };
        let mut clear = false;
        let footer = |ui: &mut egui::Ui| {
            if finished {
                clear = crate::floating::flush(ui, t, controls::button("Clear finished").look(Look::Quiet)).clicked();
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(Role::Hint.text(session, t.text_muted)).wrap());
            });
        };
        if empty {
            panel.show(ctx, body);
        } else {
            panel.show_with_footer(ctx, body, footer);
        }
        if clear {
            action = Some(Action::Clear);
        }
        self.queue_open = open;
        ctx.data_mut(|data| data.insert_temp(filter_id(), filter));
        let result = match action {
            Some(Action::Cancel(key)) => self.runs.as_mut().map_or(Ok(()), |runs| runs.cancel(key)),
            Some(Action::CancelAll) => self.session.dispatch("run.cancel_all", &serde_json::json!({"accept_loss": true})).map(|_| ()),
            Some(Action::Show(canvas, node)) => {
                self.show_card(canvas, node);
                Ok(())
            }
            Some(Action::Continue(nodes)) => self.request_runs(nodes, super::generate::RunKind::Continue),
            Some(Action::Further(nodes)) => self.request_runs(nodes, super::generate::RunKind::Further),
            Some(Action::Retry(node)) => self.request_run(node, super::generate::RunKind::Again),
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
            Some(Action::PlaceAll) => self.place_all_held(),
            #[cfg(not(target_arch = "wasm32"))]
            Some(Action::Charges) => {
                self.open_ownership_review();
                Ok(())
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
            full_heading(held)
        } else if held.len() == 1 {
            "1 result isn't on its card".to_owned()
        } else {
            format!("{} results aren't on their cards", held.len())
        };
        if full {
            crate::feedback::inline_error(ui, t, &heading);
        } else {
            ui.label(Role::Name.text(heading, t.text));
        }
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
        controls::note(ui, t, kept);
        ui.add_space(t.space_xs);
        if held.len() > 1 {
            let waiting = held.iter().any(|view| view.pending.is_none());
            let why_not = (!waiting).then_some("Wait for their pending requests to finish");
            let place = controls::button("Place all").size(Size::Card).enabled(why_not).show(ui, t);
            if place.on_hover_text("Add the outputs of every result here as source cards beside their cards").clicked() {
                *action = Some(Action::PlaceAll);
            }
            ui.add_space(t.space_xs);
        }
        let marked = held.iter().any(|view| view.saved) && held.iter().any(|view| !view.saved);
        for view in held {
            let node = self.session.document().canvases().get(&view.canvas).and_then(|canvas| canvas.nodes().get(&view.node));
            controls::entry(ui, t, self.tile_of(node, t), 0.0, |ui| {
                let made_by = format!("{} · {}", provider_name(&view.provider), view.model);
                ui.label(Role::Name.text(self.title_of(node), t.text)).on_hover_text(&made_by);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = t.space_xs;
                    controls::mark(ui, t, Icon::Warning, t.stale, Role::Hint.line_height());
                    ui.label(Role::Hint.text(
                        match (view.paid, view.pending) {
                            (_, Some(HeldAction::Use)) => "Used by a run now",
                            (true, _) => "Paid for, not on its card yet",
                            (false, _) => "Made, not on its card yet",
                        },
                        t.text,
                    ));
                    if let Some(items) = for_items(&view.items) {
                        ui.label(Role::Hint.text(items, t.text_muted));
                    }
                    if marked && !view.saved {
                        ui.label(Role::Hint.text("until quit", t.text_muted)).on_hover_text("Too large to keep across restarts, or it couldn't be saved");
                    }
                });
                let why = crate::palette::sentence(&view.reason);
                // Without its card there is nothing to run.
                if view.reuse && view.pending.is_none() && node.is_some() {
                    let again = "Run its card again to use it. It is only made, and charged, again if something before it changed.";
                    controls::note(ui, t, &format!("{}. {again}", why.trim_end_matches('.')));
                } else {
                    controls::note(ui, t, &why);
                }
                controls::entry_buttons(ui, t, |ui| {
                    let busy = view
                        .pending
                        .map(|pending| if pending == HeldAction::Use { "A run of its card is using it" } else { "Wait for its pending request to finish" });
                    let why_not = if view.retry { busy } else { Some("Its step needed other jobs' results too") };
                    // Not "Retry", which on a failed job below runs the card again and pays again.
                    let keep = controls::button("Keep result").size(Size::Card).enabled(why_not).show(ui, t);
                    if keep.on_hover_text("Record it on its card; nothing is sent or charged").clicked() {
                        *action = Some(Action::Held("run.held_retry", view.id));
                    }
                    // The next has no ground of its own: closer, it stands on the same line in a panel as wide as it opens.
                    ui.spacing_mut().item_spacing.x = t.space_xs;
                    let place = controls::button("Put on canvas").size(Size::Card).enabled(busy).show(ui, t);
                    if place.on_hover_text("Add its outputs as cards beside its own").clicked() {
                        *action = Some(Action::Held("run.held_place", view.id));
                    }
                    let discard = controls::button("Discard").look(Look::Danger).size(Size::Card).enabled(busy).show(ui, t);
                    if discard.on_hover_text("Let it go; its charge stands").clicked() {
                        *action = Some(Action::Held("run.held_discard", view.id));
                    }
                    let doing = match view.pending {
                        Some(HeldAction::Retry) => Some("Keeping…"),
                        Some(HeldAction::Place) => Some("Placing…"),
                        Some(HeldAction::Use) | None => None,
                    };
                    if let Some(doing) = doing {
                        ui.label(Role::Hint.text(doing, t.text_muted));
                    }
                });
            });
        }
    }

    fn place_all_held(&mut self) -> Result<(), nodecraft_types::Error> {
        let asked = self.session.dispatch("run.held_place_all", &serde_json::json!({}))?;
        if let Some(runs) = &mut self.runs {
            runs.refresh_held();
        }
        let count = |key: &str| asked.get(key).and_then(serde_json::Value::as_u64).unwrap_or(0);
        if count("in_other_projects") > 0 {
            let (are, them) = if count("in_other_projects") == 1 { ("1 result is", "it") } else { ("Some results are", "them") };
            let said = format!("{are} of another project. Open that project to put {them} on its canvas.");
            self.notice = self.notices.notify(super::notices::NoticeKind::Warning, said);
        }
        Ok(())
    }

    fn title_of(&self, node: Option<&nodecraft_graph::Node>) -> String {
        node.map_or_else(|| "Deleted card".to_owned(), |node| crate::card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor())))
    }

    /// What a card makes, in the colour of that type.
    fn tile_of(&self, node: Option<&nodecraft_graph::Node>, t: &Tokens) -> Tile<'static> {
        node.and_then(|node| node.outputs.first())
            .map_or(Tile::Kind(Icon::File, t.text_muted), |port| Tile::Kind(Icon::of(port.port_type.modality), t.wire(port.port_type.modality)))
    }

    /// One job. `stops` is the width kept free at the right for a stop button, whether this one has
    /// it or not, so that every price, status and progress line ends at the same edge. `offers`: what
    /// can be done about it stands here, not on another row of its card.
    #[allow(clippy::too_many_arguments)]
    fn queue_row(
        &self,
        ui: &mut egui::Ui,
        view: &JobView,
        picture: Option<Tile<'_>>,
        stops: f32,
        left: Option<&super::runs::LeftWaiting>,
        offers: bool,
        t: &Tokens,
        action: &mut Option<Action>,
    ) {
        let node = self.session.document().canvases().get(&view.canvas).and_then(|canvas| canvas.nodes().get(&view.node));
        let title = self.title_of(node);
        let column = if stops > 0.0 { stops + t.space_s } else { 0.0 };
        controls::entry(ui, t, picture.unwrap_or_else(|| self.tile_of(node, t)), column, |ui| {
            let line = ui.available_rect_before_wrap();
            let button = (!view.state.is_final()).then(|| {
                let centre = Pos2::new(line.right() + column - stops / 2.0, line.top() + t.min_target / 2.0);
                Rect::from_center_size(centre, Vec2::splat(stops))
            });
            ui.horizontal(|ui| {
                let price = price(view);
                let wide = controls::width_of(ui, &price, Role::Name.weight(500.0));
                let room = (ui.available_width() - wide - t.space_m).max(t.control_height);
                ui.scope(|ui| {
                    ui.set_max_width(room);
                    if node.is_none() {
                        ui.add(egui::Label::new(Role::Name.text(&title, t.text)).truncate());
                    } else if controls::name_link(ui, t, &title).on_hover_text("Show this card").clicked() {
                        *action = Some(Action::Show(view.canvas, view.node));
                    }
                });
                // Its own child: the button is higher than the line, which it must not stretch.
                if let Some(rect) = button {
                    let icon = if matches!(view.state, JobState::Queued) { Icon::Close } else { Icon::Stop };
                    let mut beside = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                    let stop = beside.add_enabled_ui(!view.cancel_requested, |ui| controls::icon_button(ui, t, icon, "Cancel", None, Size::Panel, false)).inner;
                    if stop.on_hover_text("Stop this job").on_disabled_hover_text("It is already stopping").clicked() {
                        *action = Some(Action::Cancel(view.key));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(Role::Name.text(price, t.text));
                });
            });
            ui.spacing_mut().interact_size.y = Role::Hint.line_height();
            self.made_by_and_status(ui, view, t);
            if let JobState::Running { fraction: Some(fraction), .. } = &view.state {
                ui.add_space(t.space_s);
                controls::progress(ui, t, *fraction);
            }
            if offers && matches!(view.state, JobState::Failed { .. } | JobState::Cancelled) && (view.provider.is_some() || view.skipped) {
                self.try_again(ui, view, node.is_some(), left, t, action);
            }
        });
    }

    /// Who makes it, and how far it is: on one line where both fit.
    fn made_by_and_status(&self, ui: &mut egui::Ui, view: &JobView, t: &Tokens) {
        let made_by = match (&view.provider, &view.model) {
            (Some(provider), Some(model)) => format!("{} · {model}", provider_name(provider)),
            (Some(provider), None) => provider_name(provider).to_owned(),
            _ if view.skipped => String::new(),
            _ => "Local".to_owned(),
        };
        let made_by_label = |ui: &mut egui::Ui| {
            if !made_by.is_empty() {
                ui.add(egui::Label::new(Role::Hint.text(&made_by, t.text_muted)).wrap());
            }
        };
        let JobState::Failed { reason, cause } = &view.state else {
            let status = status(view);
            let color = if view.state.is_final() { t.text_muted } else { t.text };
            let say = |ui: &mut egui::Ui| {
                let said = ui.add(egui::Label::new(Role::Hint.text(&status, color)).wrap());
                if view.skipped {
                    said.on_hover_text(NEVER_SENT);
                }
            };
            let size = |text: &str| controls::width_of(ui, text, Role::Hint.weight(400.0));
            if size(&made_by) + t.space_m + size(&status) <= ui.available_width() {
                ui.horizontal(|ui| {
                    made_by_label(ui);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), say);
                });
            } else {
                made_by_label(ui);
                ui.add_space(t.space_xs);
                say(ui);
            }
            return;
        };
        made_by_label(ui);
        ui.add_space(t.space_xs);
        // The reason stands above it.
        let said = !view.is_open_charge() || names_a_charge(reason);
        let hint =
            cause.or_else(|| cause_of(reason)).map(|cause| super::card_states::hint(cause, reason, self.goes_on(view) && !self.is_technique(view), said));
        let hint = hint.as_deref();
        let id = details_id(view.key);
        let mut unfolded = ui.data(|data| data.get_temp::<bool>(id)).unwrap_or(false);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = t.space_xs;
            // The error icon beside the danger colour: colour is never the only cue (#1110).
            controls::mark(ui, t, Icon::Error, t.danger, Role::Hint.line_height());
            ui.label(Role::Hint.text(status(view), t.text)).on_hover_text(hint.map_or_else(|| reason.clone(), |hint| format!("{reason}\n\n{hint}")));
            ui.add_space(t.space_xs);
            // A selectable link is read out as plain text.
            ui.style_mut().interaction.selectable_labels = false;
            let link = if unfolded { HIDE_DETAILS } else { SHOW_DETAILS };
            // In one piece: a link broken over two lines has no middle to press.
            if controls::width_of(ui, link, Role::Hint.weight(400.0)) > ui.available_size_before_wrap().x {
                ui.end_row();
            }
            if ui.text_link(link).clicked() {
                unfolded = !unfolded;
                ui.data_mut(|data| data.insert_temp(id, unfolded));
            }
        });
        if unfolded {
            ui.add_space(t.space_xs);
            crate::floating::facts(ui, t, |ui| details(ui, view, reason, hint, t));
        }
    }

    fn is_technique(&self, view: &JobView) -> bool {
        self.runs.as_ref().is_some_and(|runs| runs.is_technique(view.canvas, view.node))
    }

    /// Whether the run that sent `view` stopped at its limit and another can go on from there.
    fn goes_on(&self, view: &JobView) -> bool {
        let stopped = matches!(&view.state, JobState::Failed { reason, .. } if is_limit_stop(reason));
        stopped && self.runs.as_ref().is_some_and(|runs| runs.goes_on_from(&self.session, view))
    }

    /// Runs a card again that failed or was stopped, alone or with what waited for it.
    fn try_again(&self, ui: &mut egui::Ui, view: &JobView, exists: bool, left: Option<&super::runs::LeftWaiting>, t: &Tokens, action: &mut Option<Action>) {
        let can = view.canvas == self.canvas && exists && self.runs.as_ref().is_some_and(|runs| !runs.is_running(view.canvas, view.node));
        const WAIT: &str = "Open its canvas, and wait for its card to finish running, to retry it";
        let waiting = left.filter(|_| can).map(|left| left.with(view.node)).filter(|cards| cards.iter().any(|id| *id != view.node));
        // Nothing already paid for is paid for again on the side: a held result waits for its
        // own decision, and another card that may have been charged for its own Retry.
        let now = left.zip(waiting.as_ref()).map(|(left, cards)| left.now(cards)).unwrap_or_default();
        let waiting = waiting.filter(|_| {
            self.runs.as_ref().is_some_and(|runs| {
                let paid = |node: NodeId| {
                    let card = runs.card(view.canvas, node);
                    card.held || (node != view.node && card.maybe_charged)
                };
                !now.iter().copied().any(paid)
            })
        });
        if let Some(runs) = self.runs.as_ref().filter(|_| self.goes_on(view)) {
            // What is held may be what is missing, and paid for.
            let held = runs.card(view.canvas, view.node).held.then_some("Keep, place or discard its held result first");
            controls::entry_buttons(ui, t, |ui| {
                let more = controls::button(super::generate::CONTINUE_HIGHER).size(Size::Card).enabled((!can).then_some(WAIT).or(held)).show(ui, t);
                let about = if self.is_technique(view) {
                    "Quote this card again, and choose how much more it may cost"
                } else {
                    "Quote only what is missing, and choose how much more it may cost"
                };
                if more.on_hover_text(about).clicked() {
                    *action = Some(Action::Further(waiting.unwrap_or_else(|| vec![view.node])));
                }
            });
            return;
        }
        controls::entry_buttons(ui, t, |ui| {
            let retry = controls::button("Retry").size(Size::Card).enabled((!can).then_some(WAIT)).show(ui, t);
            if retry.on_hover_text("Quote this card again and run it").clicked() {
                *action = Some(Action::Retry(view.node));
            }
            // Retry runs this card alone, and what needed its result would still wait.
            if let Some(cards) = waiting {
                let others = now.iter().filter(|id| **id != view.node).count();
                let hint = match (others, if others == 1 { "" } else { "s" }) {
                    (_, s) if !cards.contains(&view.node) => {
                        format!("This card is bypassed. Quote the {others} card{s} that waited for it, with what goes on past it, as one run")
                    }
                    (_, s) if !now.contains(&view.node) => format!("Quote the {others} card{s} whose results this one waits for as one run"),
                    (0, _) => "Quote this card again. The cards after a batch wait for its result".into(),
                    (_, s) => format!("Quote this card and the {others} card{s} that couldn't run without it as one run"),
                };
                if controls::button(super::generate::CONTINUE).size(Size::Card).show(ui, t).on_hover_text(hint).clicked() {
                    *action = Some(Action::Continue(cards));
                }
            }
        });
    }
}

/// `rows` with those of a card that `goes_on` next to each other, where the first of them is: one run
/// makes them all, so only the last offers it. Whether each row offers what can be done.
pub(super) fn once_per_card<'a>(rows: Vec<&'a JobView>, goes_on: impl Fn(&JobView) -> bool) -> Vec<(&'a JobView, bool)> {
    let of = |view: &JobView| (view.canvas, view.node);
    let mut cards: BTreeMap<(CanvasId, NodeId), Vec<&'a JobView>> = BTreeMap::new();
    let rows: Vec<_> = rows.into_iter().map(|view| (view, goes_on(view))).collect();
    for (view, _) in rows.iter().filter(|(_, goes_on)| *goes_on) {
        cards.entry(of(view)).or_default().push(view);
    }
    let mut placed = Vec::with_capacity(rows.len());
    for (view, goes_on) in rows {
        if !goes_on {
            placed.push((view, true));
        } else if let Some(mut same) = cards.remove(&of(view)) {
            let last = same.pop();
            placed.extend(same.into_iter().map(|view| (view, false)).chain(last.map(|view| (view, true))));
        }
    }
    placed
}

/// That no more is run until some of the `held` results are dealt with: none that costs something, and
/// nothing at all once that many of them were free.
fn full_heading(held: &[HeldView]) -> String {
    let free = held.iter().filter(|view| !view.paid).count();
    let (what, waits) = match free {
        0 => ("paid results", "anything else that costs something runs"),
        MAX_HELD.. => ("results", "anything else runs"),
        _ => ("results", "anything else that costs something runs"),
    };
    format!("{} {what} need a decision before {waits}", held.len())
}

/// Which items of its batch a held result is for, as a person counts them.
fn for_items(items: &[u32]) -> Option<String> {
    let item = |index: &u32| u64::from(*index).saturating_add(1);
    Some(match items {
        [] => return None,
        [one] => format!("for item {}", item(one)),
        [one, two] => format!("for items {} and {}", item(one), item(two)),
        [one, two, three] => format!("for items {}, {} and {}", item(one), item(two), item(three)),
        more => format!("for {} items", more.len()),
    })
}

/// Where the panel remembers which jobs it lists.
fn filter_id() -> egui::Id {
    egui::Id::new("nodecraft.queue.filter")
}

fn chosen(ctx: &egui::Context) -> Filter {
    ctx.data(|data| data.get_temp(filter_id())).unwrap_or_default()
}

/// What the listed jobs cost together; nothing when none costs anything.
fn totals_row<'a>(ui: &mut egui::Ui, jobs: impl Iterator<Item = &'a JobView>, t: &Tokens) {
    let lines = totals(jobs);
    if lines.is_empty() {
        return;
    }
    ui.add_space(t.space_xs);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = t.space_m;
        ui.label(Role::Name.text("Total", t.text));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for line in lines {
                // An amount stays on one line with what it is.
                let line = line.split(", ").map(|part| part.replace(' ', "\u{a0}")).collect::<Vec<_>>().join(", ");
                ui.add(egui::Label::new(Role::Name.weight(400.0).text(line, t.text)).wrap());
            }
        });
    });
}

/// Where a job is listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    Now,
    /// It failed: read why, and run it again or let it be. Or it ended, and may have been billed without
    /// anybody knowing.
    NeedsYou,
    Finished,
}

impl Group {
    fn of(view: &JobView) -> Self {
        match view.state {
            JobState::Failed { .. } => Self::NeedsYou,
            JobState::Done | JobState::Cancelled if is_open(view) => Self::NeedsYou,
            JobState::Done | JobState::Cancelled => Self::Finished,
            _ => Self::Now,
        }
    }
}

/// "1 running, 2 waiting"; nothing when nothing is.
fn counts(jobs: &[JobView]) -> String {
    let live = jobs.iter().filter(|view| !view.state.is_final());
    let (waiting, running): (Vec<_>, Vec<_>) = live.partition(|view| matches!(view.state, JobState::Queued));
    let parts = [(running.len(), "running"), (waiting.len(), "waiting")];
    parts.iter().filter(|(count, _)| *count > 0).map(|(count, what)| format!("{count} {what}")).collect::<Vec<_>>().join(", ")
}

/// The most finished jobs whose picture is shown: more would push the cards' own out of the cache.
const MOST_PICTURES: usize = 24;

/// What the newest finished jobs made, whatever their cards show now.
fn pictures(
    previews: &mut crate::preview::Previews,
    session: &Session,
    jobs: &[JobView],
    ctx: &egui::Context,
    t: &Tokens,
) -> std::collections::BTreeMap<nodecraft_engine::run_jobs::JobKey, Tile<'static>> {
    let edge = t.object_picture * ctx.pixels_per_point();
    let done = jobs.iter().filter(|view| view.state == JobState::Done).take(MOST_PICTURES);
    done.filter_map(|view| {
        let node = session.document().canvases().get(&view.canvas)?.nodes().get(&view.node)?;
        let asset = nodecraft_engine::split::image_made(node, &view.made.as_ref()?.assets)?;
        match previews.request_asset(ctx, asset, edge, || session.assets().preview_read(asset)) {
            crate::preview::Preview::Ready { texture, size, .. } => Some((view.key, Tile::Picture(texture, size))),
            _ => None,
        }
    })
    .collect()
}

/// The jobs a cancel of everything would stop now: not ended, and not stopping already.
fn stoppable(jobs: &[JobView]) -> impl Iterator<Item = &JobView> {
    jobs.iter().filter(|view| !view.state.is_final() && !view.cancel_requested)
}

/// What stopping all of them can't take back, and whether there is any such: those of them already
/// sent, then those asked to stop before. Jobs that ended aren't spoken of: their rows say what they
/// cost.
pub(super) fn may_be_billed(jobs: &[JobView]) -> (String, bool) {
    let billable = |view: &&JobView| view.may_still_be_billed();
    let sent = stoppable(jobs).filter(billable).count();
    let stopping = jobs.iter().filter(|view| !view.state.is_final() && view.cancel_requested).filter(billable).count();
    let billed = match sent {
        // With nothing left to ask, "none" would read as if nothing could be billed.
        0 if stoppable(jobs).next().is_none() => String::new(),
        0 if stoppable(jobs).any(|view| view.sent) => {
            // What runs is free. What waits may not be, but isn't sent.
            if stoppable(jobs).any(|view| view.priced) { "Nothing that costs money has been sent yet" } else { "None of these costs anything" }.to_owned()
        }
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

/// What stopping everything can't take back, and what is then never sent, in whole sentences; and
/// whether any of it may be billed. `behind` is [`super::runs::Runs::behind`].
pub(super) fn cancel_note(jobs: &[JobView], (waiting, more): (usize, bool)) -> (String, bool) {
    let (billed, may_be) = may_be_billed(jobs);
    let unsent = match waiting {
        0 if more => "Their next steps won't be sent".to_owned(),
        0 => String::new(),
        1 => "1 waiting card won't be sent".to_owned(),
        cards => format!("{cards} waiting cards won't be sent"),
    };
    let said: Vec<_> = [billed, unsent].into_iter().filter(|text| !text.is_empty()).map(|text| text + ".").collect();
    (said.join(" "), may_be)
}

/// The heading of the running jobs, with the button that stops every one and what waits behind them,
/// over what it can't take back. No button when there is one job and nothing behind it: its own row
/// does the same. `behind` is [`super::runs::Runs::behind`].
fn now(ui: &mut egui::Ui, jobs: &[JobView], behind: (usize, bool), first: bool, t: &Tokens, action: &mut Option<Action>) {
    let head = |ui: &mut egui::Ui| if first { controls::first_head(ui, t, "Now") } else { controls::section_head(ui, t, "Now", "") };
    let count = stoppable(jobs).count();
    if count < 2 && !behind.1 {
        head(ui);
        return;
    }
    let label = if count < 2 { "Cancel all".to_owned() } else { format!("Cancel all {count} jobs") };
    // The button is taller than the head: the middle of both is on one line.
    let half = t.card_row_height / 2.0;
    let middle = t.space_xs + Role::Caps.line_height() / 2.0;
    if first {
        ui.add_space(half - middle);
    }
    let bottom = head(ui).rect.right_bottom();
    let button = controls::button(label).size(Size::Card);
    let width = button.width(ui, t);
    let place = egui::Rect::from_min_max(bottom - Vec2::new(width, middle + half), bottom + Vec2::new(0.0, half - middle));
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let button = ui.scope_builder(egui::UiBuilder::new().max_rect(place).layout(layout), |ui| button.show(ui, t)).inner;
    if button.on_hover_text("Stop everything running or queued, and what waits for it").clicked() {
        *action = Some(Action::CancelAll);
    }
    let (text, may_be) = cancel_note(jobs, behind);
    if may_be {
        ui.scope(|ui| {
            ui.style_mut().override_text_style = Some(egui::TextStyle::Small);
            crate::feedback::remark(ui, t, crate::feedback::Tone::Warning, text);
        });
    } else {
        ui.label(Role::Hint.text(text, t.text_muted));
    }
    ui.add_space(t.space_xs);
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
    ui.add(egui::Label::new(Role::Hint.text(crate::palette::sentence(reason), t.text)).wrap());
    if let Some(hint) = hint {
        ui.add(egui::Label::new(Role::Hint.text(hint, t.text)).wrap());
    }
    if let Some(detail) = &view.detail {
        ui.label(Role::Hint.text("The video tool said:", t.text_muted));
        ui.add(egui::Label::new(egui::RichText::new(detail).monospace().color(t.text)).wrap());
    }
}

impl NodeCraftApp {
    /// Opens the queue at card `node`'s failed job, with its details shown.
    pub(super) fn show_failure(&mut self, ctx: &egui::Context, node: NodeId) {
        if let Some(key) = self.runs.as_ref().and_then(|runs| runs.failed_job(self.canvas, node)) {
            ctx.data_mut(|data| {
                data.insert_temp(details_id(key), true);
                data.insert_temp(filter_id(), Filter::All);
            });
            self.queue_open = true;
        }
    }
}

/// The charges that may have been billed, with the way to settle them. Returns whether that was asked for.
#[cfg(not(target_arch = "wasm32"))]
fn open_charges(ui: &mut egui::Ui, charges: usize, t: &Tokens) -> bool {
    let mut review = false;
    controls::entry(ui, t, Tile::Kind(Icon::Wallet, t.stale), 0.0, |ui| {
        let title = if charges == 1 { "1 charge may have been billed".to_owned() } else { format!("{charges} charges may have been billed") };
        ui.label(Role::Name.text(title, t.text));
        controls::note(ui, t, "NodeCraft didn't learn what became of it. Check your provider's records, then say what it billed.");
        controls::entry_buttons(ui, t, |ui| {
            let button = controls::button("Review charges").size(Size::Card).show(ui, t);
            review = button.on_hover_text("Record what was billed, or that nothing was").clicked();
        });
    });
    review
}

/// Why a card stopped before it got a job has nothing to show.
const NEVER_SENT: &str = "It was stopped, or a card it waits for was, so nothing of it was sent";

/// The run status a card shows in its title row.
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
        let goes_on = runs.left(canvas, node).is_known() && !runs.is_technique(canvas, node);
        let text = cause.map_or_else(|| "Run failed".to_owned(), |cause| format!("Run failed: {}", failure_label(cause, why)));
        let open = runs.card(canvas, node).open_charge;
        let hint = |cause| format!("{why}\n\n{}", super::card_states::hint(cause, why, goes_on, !open || names_a_charge(why)));
        let mut why = cause.map_or_else(|| why.to_owned(), hint);
        if open && !names_a_charge(&why) {
            why = format!("{} {}", super::card_states::sentence(&why), super::card_states::MAYBE);
        }
        return Some(CardStatus { text, color: t.danger, why: Some(why), failed: true, live: false });
    }
    let unsent = runs.stopped(canvas, node)?;
    let why = if unsent {
        NEVER_SENT
    } else if runs.card(canvas, node).open_charge {
        "It was stopped after it was sent, so it may still be billed"
    } else if runs.card(canvas, node).maybe_charged {
        "It was stopped after it was sent, and it was billed"
    } else {
        "It was stopped before it finished"
    };
    Some(CardStatus { text: "Stopped".into(), color: t.text_muted, why: Some(why.into()), failed: false, live: false })
}
