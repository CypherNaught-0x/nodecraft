//! Explicit, bounded presentation of the engine's read-only last staleness check.
use super::*;
use crate::controls;
use crate::navigation::{Geometry, SessionIdentity};
use nodecraft_types::ProjectId;
use std::sync::Arc;

const MAX_TEXT: usize = 1536;
pub(super) const MAX_REASON: usize = 512;
const MALFORMED: &str = "The staleness report could not be displayed safely.";

pub(super) struct StaleSnapshot {
    identity: Arc<SessionIdentity>,
    project: ProjectId,
    canvas: CanvasId,
    revision: u64,
    text: String,
}
impl StaleSnapshot {
    fn capture(app: &mut NodeCraftApp) -> Self {
        Self {
            identity: Geometry::identity(&mut app.session),
            project: app.session.document().id(),
            canvas: app.canvas,
            revision: app.session.revision(),
            text: String::new(),
        }
    }
    fn matches(&self, app: &mut NodeCraftApp) -> bool {
        Arc::ptr_eq(&self.identity, &Geometry::identity(&mut app.session))
            && self.project == app.session.document().id()
            && self.canvas == app.canvas
            && self.revision == app.session.revision()
            && app.session.document().canvases().contains_key(&app.canvas)
    }
}
pub(super) fn append(text: &mut String, value: &str) -> Result<(), &'static str> {
    if text.len().checked_add(value.len()).is_none_or(|n| n > MAX_TEXT) {
        return Err(MALFORMED);
    }
    text.push_str(value);
    Ok(())
}
/// Appends `value` with control and bidirectional-override characters blanked, within `MAX_TEXT`.
pub(super) fn normalized(text: &mut String, value: &str) -> Result<(), &'static str> {
    for c in value.chars() {
        let c = if c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') { ' ' } else { c };
        append(text, c.encode_utf8(&mut [0; 4]))?;
    }
    Ok(())
}
/// The error kinds the report may name; anything else is refused.
pub(super) fn kind(value: &str) -> Option<&'static str> {
    Some(match value {
        "invalid_input" => "invalid_input",
        "unsupported" => "unsupported",
        "not_found" => "not_found",
        "conflict" => "conflict",
        "overflow" => "overflow",
        "underflow" => "underflow",
        "currency_mismatch" => "currency_mismatch",
        "authentication" => "authentication",
        "network" => "network",
        "timeout" => "timeout",
        "busy" => "busy",
        "budget" => "budget",
        "content_blocked" => "content_blocked",
        "forbidden" => "forbidden",
        "internal" => "internal",
        "unknown" => "unknown",
        _ => return None,
    })
}
fn summary(report: &serde_json::Value, total: usize) -> Result<String, &'static str> {
    let stale = report.get("nodes").and_then(serde_json::Value::as_array).ok_or(MALFORMED)?.len();
    let unknown = report.get("unknown_total").and_then(serde_json::Value::as_u64).and_then(|n| usize::try_from(n).ok()).ok_or(MALFORMED)?;
    if stale > total || unknown > total {
        return Err(MALFORMED);
    }
    let diagnostic = report.get("unknown").ok_or(MALFORMED)?;
    let mut text = String::new();
    text.try_reserve_exact(MAX_TEXT).map_err(|_| MALFORMED)?;
    append(&mut text, "Last staleness check: ")?;
    append(&mut text, &stale.to_string())?;
    append(&mut text, " stale results; ")?;
    append(&mut text, &unknown.to_string())?;
    append(&mut text, " checked results could not be hashed.")?;
    if unknown == 0 {
        if !diagnostic.is_null() {
            return Err(MALFORMED);
        }
        if stale == 0 {
            append(&mut text, " No stale or locally invalid checked results reported.")?;
        }
    } else {
        let uuid = |field: &str| -> Result<&str, &'static str> {
            let value = diagnostic.get(field).and_then(serde_json::Value::as_str).filter(|s| s.len() == 36).ok_or(MALFORMED)?;
            value.parse::<NodeId>().map_err(|_| MALFORMED)?;
            Ok(value)
        };
        let node = uuid("node")?;
        let cause = uuid("cause")?;
        let category = diagnostic.get("kind").and_then(serde_json::Value::as_str).and_then(kind).ok_or(MALFORMED)?;
        let reason = diagnostic.get("reason").and_then(serde_json::Value::as_str).filter(|s| s.len() <= MAX_REASON).ok_or(MALFORMED)?;
        append(&mut text, "\nFirst invalid checked result: ")?;
        append(&mut text, node)?;
        append(&mut text, ". Failing input card: ")?;
        append(&mut text, cause)?;
        append(&mut text, ". ")?;
        append(&mut text, category)?;
        append(&mut text, ": ")?;
        normalized(&mut text, reason)?;
    }
    append(
        &mut text,
        "\nOnly results with recorded hashes are hash-checked; stale status can propagate downstream. Unrecorded results are not verified fresh.",
    )?;
    Ok(text)
}
impl NodeCraftApp {
    /// Run changed (Command+Enter) or Run workflow (#965), from the shortcut or the palette:
    /// quotes the run and asks, or starts it at once where the person's settings let a run that small
    /// (`press_run`), or says there is nothing to run. For a person's own press only.
    /// Whether it ran: false when it was refused (and the notice says why).
    pub(super) fn run_whole_command(&mut self, id: &str) -> bool {
        let kind = if id == "run.workflow" { super::generate::RunKind::Workflow } else { super::generate::RunKind::Changed };
        match self.request_whole(kind) {
            Ok(_) => true,
            Err(error) => {
                self.notice = self.notices.error(error.message);
                false
            }
        }
    }
    pub(super) fn palette_command_params(&self, id: &str) -> serde_json::Value {
        if let Some(params) = self.canvas_command_params(id) {
            return params;
        }
        if let Some(params) = self.selected_run_params(id) {
            return params;
        }
        if matches!(id, "canvas.stale" | "run.changed" | "run.workflow" | super::publish_technique::COMMAND) {
            json!({"canvas": self.canvas})
        } else {
            json!({})
        }
    }
    /// Runs a command chosen in the palette; whether it ran (the notice says why not).
    pub(super) fn dispatch_palette_command(&mut self, id: &str) -> bool {
        // Chosen by the person: it asks with its price, or starts at once if their settings allow it.
        if matches!(id, "run.changed" | "run.workflow") {
            return self.run_whole_command(id);
        }
        if let Some(done) = self.selected_run_command(id) {
            return done;
        }
        if let Some(done) = self.canvas_command(id) {
            return done;
        }
        if id == "share.stop" && self.asks_before_stop() {
            return true;
        }
        // The draft is filled in further in its panel.
        if id == super::publish_technique::COMMAND {
            return self.publish_canvas(None);
        }
        // The text is shown before it is copied (rec-6).
        if id == nodecraft_engine::diagnostics_cmds::REPORT {
            return self.open_diagnostics();
        }
        // The review is read a page at a time in its panel.
        #[cfg(not(target_arch = "wasm32"))]
        if id == "usage.ownership" || id == "usage.unresolved" {
            return self.open_ownership_review();
        }
        let stamp = (id == "canvas.stale").then(|| StaleSnapshot::capture(self));
        let result = if matches!(id, "edit.undo" | "edit.redo") {
            self.step_history(id).map(|()| serde_json::Value::Null)
        } else {
            self.session.dispatch(id, &self.palette_command_params(id))
        };
        let Some(mut stamp) = stamp else {
            return match result {
                Ok(_) => {
                    self.notice = None;
                    true
                }
                Err(error) => {
                    self.notice = self.notices.error(error.message);
                    false
                }
            };
        };
        self.stale_snapshot = None;
        let outcome = match result {
            Ok(report) if stamp.matches(self) => {
                let total = self.session.document().canvases().get(&self.canvas).map_or(0, |canvas| canvas.nodes().len());
                summary(&report, total)
            }
            Ok(_) => Err("The staleness check changed context; run it again."),
            Err(error) => {
                let mut message = String::new();
                if message.try_reserve_exact(MAX_TEXT).is_err() {
                    self.notice = self.notices.error(MALFORMED);
                    return false;
                }
                let _ = append(&mut message, "Staleness check failed (");
                let category = match error.kind {
                    ErrorKind::InvalidInput => "invalid_input",
                    ErrorKind::Unsupported => "unsupported",
                    ErrorKind::NotFound => "not_found",
                    ErrorKind::Conflict => "conflict",
                    ErrorKind::Overflow => "overflow",
                    ErrorKind::Underflow => "underflow",
                    ErrorKind::CurrencyMismatch => "currency_mismatch",
                    ErrorKind::Authentication => "authentication",
                    ErrorKind::Network => "network",
                    ErrorKind::Timeout => "timeout",
                    ErrorKind::Busy => "busy",
                    ErrorKind::Budget => "budget",
                    ErrorKind::ContentBlocked => "content_blocked",
                    ErrorKind::Forbidden => "forbidden",
                    ErrorKind::Internal => "internal",
                    _ => "unknown",
                };
                let _ = append(&mut message, category);
                let _ = append(&mut message, "): ");
                let mut bytes = 0;
                for c in error.message.chars() {
                    if bytes + c.len_utf8() > MAX_REASON {
                        break;
                    }
                    bytes += c.len_utf8();
                    let _ = normalized(&mut message, c.encode_utf8(&mut [0; 4]));
                }
                self.notice = self.notices.error(message);
                return false;
            }
        };
        match outcome {
            Ok(text) => {
                stamp.text = text;
                self.stale_snapshot = Some(stamp);
                true
            }
            Err(message) => {
                self.notice = self.notices.with_action(notices::NoticeKind::Error, message, "Check again", "canvas.stale");
                false
            }
        }
    }
    pub(super) fn show_notices(&mut self, ui: &egui::Ui, t: &Tokens) {
        if let Some(snapshot) = self.stale_snapshot.take()
            && snapshot.matches(self)
        {
            self.stale_snapshot = Some(snapshot);
        }
        self.tell_read_only();
        // A change of the latest-message slot made without the typed helpers still shows (#1110).
        self.notices.sync(&self.notice);
        self.keep_current_offers();
        let offer = self.has_offer();
        let hidden = self
            .editors
            .values()
            .any(|editor| editor.hidden_dirty)
            .then_some("Unsaved draft in a hidden card or field. Zoom or pan back to edit it, or discard drafts.");
        let ground = self.notice_ground(ui.ctx());
        // A pending drop shows its own progress here.
        if (offer || !self.notices.is_empty() || hidden.is_some() || self.stale_snapshot.is_some()) && !self.drop_pending() {
            self.notices.begin(ui.ctx());
            let mut dismiss_check = false;
            let mut shown = notices::Shown::default();
            let notice_id = ui.id().with("notice");
            let previous_size = egui::AreaState::load(ui.ctx(), notice_id).map(|state| state.rect().size());
            let place = self.notices.make_room(ui.ctx(), &ground, previous_size, t);
            let area =
                egui::Area::new(notice_id).order(egui::Order::Foreground).pivot(egui::Align2::CENTER_BOTTOM).fixed_pos(place.foot).show(ui.ctx(), |ui| {
                    crate::theme::bar_frame(t).inner_margin(Vec2::new(t.space_m, t.space_s)).show(ui, |ui| {
                        ui.set_max_width(place.width);
                        let mut add = |ui: &mut egui::Ui| {
                            if offer {
                                self.show_offer(ui, t);
                                if !self.notices.is_empty() || hidden.is_some() || self.stale_snapshot.is_some() {
                                    ui.separator();
                                }
                            }
                            shown = self.notices.show(ui, t);
                            // The hidden-draft reminder is a standing state, not a message: it shows
                            // when no notice is up, and its button stays either way.
                            if let Some(hidden) = hidden
                                && self.notices.is_empty()
                            {
                                crate::feedback::remark(ui, t, crate::feedback::Tone::Warning, hidden);
                            }
                            let button = |words| controls::button(words).size(controls::Size::Card);
                            if hidden.is_some() && button("Discard drafts").show(ui, t).clicked() {
                                self.editors.clear();
                            }
                            if let Some(snapshot) = &self.stale_snapshot {
                                ui.add(egui::Label::new(snapshot.text.as_str()).wrap());
                                dismiss_check = button("Dismiss check").show(ui, t).clicked();
                            }
                        };
                        match place.height {
                            // Below a panel: the newest in sight, the others a scroll away.
                            Some(height) => {
                                egui::ScrollArea::vertical().id_salt("notices").min_scrolled_height(height).max_height(height).show(ui, add);
                            }
                            None => add(ui),
                        }
                    });
                });
            // An editor that takes the window comes to the top when it is pressed. What there is to say stays
            // over it, though not over its menus or a question.
            if self.window_editor() && editor_frame::on_top(ui.ctx()) {
                ui.ctx().move_to_top(area.response.layer_id);
            }
            // A changed bottom-anchored area needs a settled frame before its controls are hit-tested.
            if previous_size != Some(area.response.rect.size()) {
                ui.ctx().request_repaint();
            }
            let taken = area.response.rect.height() + t.space_s;
            shell::notice_place::publish(ui.ctx(), shell::notice_place::Place { foot: place.foot - Vec2::new(0.0, taken), ..place }, true);
            if dismiss_check {
                self.stale_snapshot = None;
            }
            for id in shown.dismissed {
                self.notices.dismiss(id, &mut self.notice);
            }
            if let Some((id, target)) = shown.action {
                self.notices.dismiss(id, &mut self.notice);
                self.notice_action(ui.ctx(), target);
            }
            for (open, id) in [(self.palette.is_some(), "quick_add_palette"), (self.turn_into.is_some(), "turn_into_menu")] {
                if open {
                    ui.ctx().move_to_top(egui::LayerId::new(egui::Order::Foreground, egui::Id::new(id)));
                }
            }
        } else {
            self.notices.idle();
            let tall = shell::notice_place::height_above(ui.ctx());
            let place = ground.beside(tall, 0.0, t).unwrap_or_else(|| ground.below(tall, t));
            shell::notice_place::publish(ui.ctx(), place, false);
        }
    }
}

#[cfg(test)]
mod tests;
