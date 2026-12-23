//! Reviewing quarantined charges (#362, #384): charges recorded before NodeCraft kept which
//! session's total held each one. The panel lists the groups `usage.ownership` reports; a group
//! shows what was known at import (its evidence), the totals it may move between, and its charges
//! a page at a time. The person picks the total that holds them (marking any that belong to the
//! other), previews the outcome with a dry run, and only then can confirm it. Confirming
//! dispatches `usage.reconcile_ownership`, which only a person may run; it settles nothing.
//!
//! A reconciled charge no run is left to settle is listed below the groups (#332, from
//! `usage.unsettled`). The person states what their provider's records show, the billed amount
//! or that it was never billed, previews the totals it leaves, and confirms
//! `usage.resolve_charge`, which is also a person's alone.
//!
//! Below those, ordinary charges that may have been billed (#298, from `usage.unresolved`): a
//! job whose outcome NodeCraft couldn't see (a lost reply, an error after sending) keeps its
//! estimate. The person resolves one the same way, with an optional note of what they checked,
//! and confirms `usage.resolve_unresolved`; the host refuses while a run might still settle it.
use super::*;
use crate::controls::{self, Look, Size};
use crate::icons::Icon;
use crate::type_roles::Role;
use nodecraft_engine::provider_names::provider_name;
use serde_json::Value;
use std::collections::BTreeSet;

/// Charges one page of the panel shows.
const PAGE: usize = 50;
/// Characters the note field takes; the command refuses more than 256 bytes.
const MAX_NOTE_CHARS: usize = 64;

/// Which total holds a group's charges, apart from those marked as the other's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Holder {
    Named,
    Earlier,
}

impl Holder {
    fn param(self) -> &'static str {
        match self {
            Self::Named => "named",
            Self::Earlier => "earlier",
        }
    }
}

/// One group under review.
struct Group {
    session: String,
    currency: String,
    /// The `usage.ownership` page: the group's evidence, totals and token, and its charges.
    detail: Value,
    offset: usize,
    holder: Holder,
    /// Charges (provider, key) held by the other total.
    except: BTreeSet<(String, String)>,
    /// The dry run of the decision as it stands; any change clears it.
    preview: Option<Value>,
    /// Why the last preview or confirmation was refused.
    refused: Option<String>,
}

/// Which list a charge being resolved came from, and so which command decides it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Path {
    /// A reconciled legacy charge (#332).
    Reconciled,
    /// An ordinary unresolved charge (#298).
    Unresolved,
}

impl Path {
    fn command(self) -> &'static str {
        match self {
            Self::Reconciled => "usage.resolve_charge",
            Self::Unresolved => "usage.resolve_unresolved",
        }
    }
}

/// One open charge being resolved.
struct Resolving {
    path: Path,
    /// Its `usage.unsettled` or `usage.unresolved` row, with the token the decision carries.
    charge: Value,
    /// Billed (at `amount`), or never billed.
    billed: bool,
    /// The billed amount as typed, in the charge's currency.
    amount: String,
    /// What the person checked (unresolved charges only).
    note: String,
    /// The dry run of the decision as it stands; any change clears it.
    preview: Option<Value>,
    refused: Option<String>,
}

/// The open panel.
#[derive(Default)]
pub(super) struct OwnershipReview {
    /// The `usage.ownership` listing of groups.
    groups: Value,
    /// The first `usage.unsettled` page.
    unsettled: Value,
    /// The first `usage.unresolved` page.
    unresolved: Value,
    group: Option<Group>,
    resolving: Option<Resolving>,
}

/// What a click asked for, applied after the panel is drawn.
enum Action {
    Review(String, String),
    Page(usize),
    Back,
    Holder(Holder),
    Toggle(String, String),
    Preview,
    Confirm,
    Resolve(Path, usize),
    Billed(bool),
    Amount(String),
    Note(String),
    ResolvePreview,
    ResolveConfirm,
}

fn text<'a>(value: &'a Value, pointer: &str) -> &'a str {
    value.pointer(pointer).and_then(Value::as_str).unwrap_or("")
}

fn count(value: &Value, pointer: &str) -> u64 {
    value.pointer(pointer).and_then(Value::as_u64).unwrap_or(0)
}

/// "1 charge", "2 charges".
fn charges(n: u64) -> String {
    if n == 1 { "1 charge".into() } else { format!("{n} charges") }
}

/// Micros as a decimal amount: 7 -> "0.000007".
fn decimal(micros: u64) -> String {
    format!("{}.{:06}", micros / 1_000_000, micros % 1_000_000)
}

/// A typed decimal amount as micros, at most six decimals; `None` for anything else.
fn micros(text: &str) -> Option<u64> {
    let text = text.trim();
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if (whole.is_empty() && fraction.is_empty()) || fraction.len() > 6 || !whole.bytes().chain(fraction.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    let whole: u64 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
    let fraction: u64 = if fraction.is_empty() { 0 } else { format!("{fraction:0<6}").parse().ok()? };
    whole.checked_mul(1_000_000)?.checked_add(fraction)
}

/// A session id short enough for a heading.
fn short(session: &str) -> String {
    let head: String = session.chars().take(8).collect();
    if head.len() < session.len() { format!("{head}…") } else { head }
}

impl Group {
    /// What the preview says it changes.
    fn outcome(&self) -> Option<String> {
        self.preview.as_ref().map(|preview| {
            format!(
                "{}: {} held by this session's total, {} by the earlier one; {} moves from the earlier total. Afterwards this session's total is {} and the earlier one {}.",
                charges(count(preview, "/charges")),
                count(preview, "/named"),
                count(preview, "/earlier"),
                text(preview, "/moved_from_earlier/text"),
                text(preview, "/named_total/text"),
                text(preview, "/earlier_total/text"),
            )
        })
    }

    fn decision(&self, dry_run: bool) -> Value {
        let except: Vec<Value> = self.except.iter().map(|(provider, key)| json!({"provider": provider, "key": key})).collect();
        json!({"session": self.session, "currency": self.currency, "token": self.detail.pointer("/group/token"),
            "holder": self.holder.param(), "except": except, "dry_run": dry_run})
    }
}

impl Resolving {
    /// What the preview says it leaves.
    fn outcome(&self) -> Option<String> {
        self.preview.as_ref().map(|preview| {
            let outcome = match text(preview, "/outcome") {
                "settled" => format!("Settles at {}", text(preview, "/cost/text")),
                _ => "Leaves the totals".to_owned(),
            };
            let (session, project) = (text(preview, "/session_total/text"), text(preview, "/project_total/text"));
            format!("{outcome}. Afterwards this session's total is {session} and the project's {project}.")
        })
    }

    fn decision(&self, dry_run: bool) -> Result<Value, String> {
        let c = &self.charge;
        let mut decision = json!({"provider": text(c, "/provider"), "key": text(c, "/key"), "token": text(c, "/token"), "dry_run": dry_run});
        if self.path == Path::Unresolved {
            decision["instance"] = c.get("instance").cloned().unwrap_or(Value::Null);
            if !self.note.trim().is_empty() {
                decision["note"] = json!(self.note.trim());
            }
        }
        if self.billed {
            let micros = micros(&self.amount).ok_or("Enter the billed amount as a number, with at most six decimals")?;
            decision["outcome"] = json!("settled");
            decision["currency"] = json!(text(c, "/amount/currency"));
            decision["micros"] = json!(micros);
        } else {
            decision["outcome"] = json!("released");
        }
        Ok(decision)
    }
}

impl NodeCraftApp {
    /// Opens the review on the list of groups and the reconciled charges still open.
    /// Whether it opened: false when a listing failed (the notice says why).
    pub(super) fn open_ownership_review(&mut self) -> bool {
        match self.ownership_listings() {
            Ok((groups, unsettled, unresolved)) => {
                self.notice = None;
                self.ownership = Some(OwnershipReview { groups, unsettled, unresolved, group: None, resolving: None });
                true
            }
            Err(error) => {
                self.notice = self.notices.error(error.message);
                false
            }
        }
    }

    fn ownership_listings(&mut self) -> Result<(Value, Value, Value), Error> {
        let groups = self.session.dispatch("usage.ownership", &json!({}))?;
        let unsettled = self.session.dispatch("usage.unsettled", &json!({"limit": PAGE}))?;
        let unresolved = self.session.dispatch("usage.unresolved", &json!({"limit": PAGE}))?;
        Ok((groups, unsettled, unresolved))
    }

    fn refresh_ownership(&mut self, review: &mut OwnershipReview) {
        match self.ownership_listings() {
            Ok((groups, unsettled, unresolved)) => (review.groups, review.unsettled, review.unresolved) = (groups, unsettled, unresolved),
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }

    fn load_group(&mut self, session: String, currency: String, offset: usize) -> Result<Group, Error> {
        let detail = self.session.dispatch("usage.ownership", &json!({"session": session, "currency": currency, "offset": offset, "limit": PAGE}))?;
        Ok(Group { session, currency, detail, offset, holder: Holder::Named, except: BTreeSet::new(), preview: None, refused: None })
    }

    pub(super) fn ownership_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(review) = &self.ownership else { return };
        let mut open = true;
        let mut action = None;
        let panel = crate::floating::panel(ctx, "Charges to review", egui::Id::new("nodecraft.ownership"), crate::floating::Home::CenterTop, t);
        let panel = panel.open(&mut open).default_width(t.dialog_width.min(crate::floating::body_width(ctx, t)));
        let mut steps = None;
        match (&review.group, &review.resolving) {
            (Some(group), _) => {
                let body = |ui: &mut egui::Ui| group_view(ui, group, t, &mut action);
                panel.show_with_footer(ctx, body, |ui| steps = decide(ui, group.preview.is_some(), GROUP_HOVERS, t));
                action = steps.map(|step| if step == Step::Preview { Action::Preview } else { Action::Confirm }).or(action);
            }
            (None, Some(resolving)) => {
                let body = |ui: &mut egui::Ui| resolve_view(ui, resolving, t, &mut action);
                panel.show_with_footer(ctx, body, |ui| steps = decide(ui, resolving.preview.is_some(), CHARGE_HOVERS, t));
                action = steps.map(|step| if step == Step::Preview { Action::ResolvePreview } else { Action::ResolveConfirm }).or(action);
            }
            (None, None) => {
                panel.show(ctx, |ui| {
                    groups(ui, &review.groups, t, &mut action);
                    let more = "No run is left to settle these. Check each one against your provider's billing records, then record the \
                                amount it billed, or that it never billed it.";
                    open_charges(ui, &review.unsettled, Path::Reconciled, ["Reconciled charges still open", more], t, &mut action);
                    unresolved(ui, &review.unresolved, t, &mut action);
                });
            }
        }
        if !open {
            self.ownership = None;
            return;
        }
        if let Some(action) = action {
            self.apply_ownership(action);
        }
    }

    fn apply_ownership(&mut self, action: Action) {
        let Some(mut review) = self.ownership.take() else { return };
        match action {
            Action::Review(session, currency) => match self.load_group(session, currency, 0) {
                Ok(group) => review.group = Some(group),
                Err(error) => self.notice = self.notices.error(error.message),
            },
            Action::Back => {
                review.group = None;
                review.resolving = None;
            }
            Action::Page(offset) => {
                if let Some(group) = review.group.take() {
                    match self.load_group(group.session.clone(), group.currency.clone(), offset) {
                        // The decision carries over: the token is the group's, not the page's. If the
                        // group changed meanwhile, what was previewed no longer holds.
                        Ok(page) => {
                            let same = page.detail.pointer("/group/token") == group.detail.pointer("/group/token");
                            let preview = if same { group.preview } else { None };
                            review.group = Some(Group { detail: page.detail, offset, preview, ..group });
                        }
                        Err(error) => review.group = Some(Group { refused: Some(error.message), ..group }),
                    }
                }
            }
            Action::Holder(holder) => {
                if let Some(group) = &mut review.group {
                    group.holder = holder;
                    group.preview = None;
                }
            }
            Action::Toggle(provider, key) => {
                if let Some(group) = &mut review.group {
                    let charge = (provider, key);
                    if !group.except.remove(&charge) {
                        group.except.insert(charge);
                    }
                    group.preview = None;
                }
            }
            Action::Preview => {
                if let Some(group) = &mut review.group {
                    match self.session.dispatch("usage.reconcile_ownership", &group.decision(true)) {
                        Ok(preview) => {
                            group.preview = Some(preview);
                            group.refused = None;
                        }
                        Err(error) => {
                            group.preview = None;
                            group.refused = Some(error.message);
                        }
                    }
                }
            }
            Action::Confirm => {
                if let Some(mut group) = review.group.take() {
                    let decision = group.decision(false);
                    match self.session.dispatch("usage.reconcile_ownership", &decision) {
                        Ok(record) => {
                            if let Some(runs) = &self.runs {
                                runs.sync_usage(&mut self.session);
                            }
                            self.notice = self.notices.success(format!(
                                "Recorded which total holds {} of session {}. Nothing was settled or refunded.",
                                charges(count(&record, "/charges")),
                                short(&group.session)
                            ));
                            self.refresh_ownership(&mut review);
                        }
                        Err(error) => {
                            group.preview = None;
                            group.refused = Some(error.message);
                            review.group = Some(group);
                        }
                    }
                }
            }
            Action::Resolve(path, index) => {
                let listing = if path == Path::Reconciled { &review.unsettled } else { &review.unresolved };
                if let Some(charge) = listing.get("charges").and_then(|rows| rows.get(index)) {
                    let amount = decimal(count(charge, "/amount/micros"));
                    review.resolving =
                        Some(Resolving { path, charge: charge.clone(), billed: true, amount, note: String::new(), preview: None, refused: None });
                }
            }
            Action::Note(note) => {
                if let Some(resolving) = &mut review.resolving {
                    resolving.note = note;
                    resolving.preview = None;
                }
            }
            Action::Billed(billed) => {
                if let Some(resolving) = &mut review.resolving {
                    resolving.billed = billed;
                    resolving.preview = None;
                }
            }
            Action::Amount(amount) => {
                if let Some(resolving) = &mut review.resolving {
                    resolving.amount = amount;
                    resolving.preview = None;
                }
            }
            Action::ResolvePreview => {
                if let Some(resolving) = &mut review.resolving {
                    let command = resolving.path.command();
                    let preview = resolving.decision(true).and_then(|d| self.session.dispatch(command, &d).map_err(|e| e.message));
                    (resolving.preview, resolving.refused) = match preview {
                        Ok(preview) => (Some(preview), None),
                        Err(refused) => (None, Some(refused)),
                    };
                }
            }
            Action::ResolveConfirm => {
                if let Some(mut resolving) = review.resolving.take() {
                    let command = resolving.path.command();
                    let confirmed = resolving.decision(false).and_then(|d| self.session.dispatch(command, &d).map_err(|e| e.message));
                    match confirmed {
                        Ok(record) => {
                            if let Some(runs) = &self.runs {
                                runs.sync_usage(&mut self.session);
                            }
                            self.notice = self.notices.success(match text(&record, "/outcome") {
                                "settled" => format!("Settled the charge {} at {}.", text(&record, "/key"), text(&record, "/cost/text")),
                                _ => format!("Released the charge {}; it no longer counts toward any total.", text(&record, "/key")),
                            });
                            self.refresh_ownership(&mut review);
                        }
                        Err(refused) => {
                            resolving.preview = None;
                            resolving.refused = Some(refused);
                            review.resolving = Some(resolving);
                        }
                    }
                }
            }
        }
        self.ownership = Some(review);
    }
}

fn quiet(ui: &mut egui::Ui, words: impl Into<String>, t: &Tokens) {
    ui.add(egui::Label::new(Role::Hint.text(words, t.text_muted)).wrap());
}

fn rows<'a>(listing: &'a Value, of: &str) -> &'a [Value] {
    listing.get(of).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

/// Whether there is more than `listing`'s first page.
fn goes_on(listing: &Value) -> bool {
    listing.get("next_offset").is_some_and(|next| !next.is_null())
}

/// One charge or group: whose it is, `more` about it below, and at the right how much and what `add`
/// does with it. `hover` says more about the name.
fn row(ui: &mut egui::Ui, name: &str, hover: &str, amount: &str, t: &Tokens, more: impl FnOnce(&mut egui::Ui), add: impl FnOnce(&mut egui::Ui)) {
    let line = Vec2::new(ui.available_width(), t.card_row_height);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.allocate_ui_with_layout(line, egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = t.space_m;
            add(ui);
            ui.label(Role::Name.text(amount, t.text));
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let name = ui.add(egui::Label::new(Role::Name.text(name, t.text)).truncate());
                if !hover.is_empty() {
                    name.on_hover_text(hover);
                }
            });
        });
        more(ui);
    });
    ui.add_space(t.space_xs);
}

/// A charge's idempotency key.
fn key_of(ui: &mut egui::Ui, key: &str, t: &Tokens) {
    let key = ui.add(egui::Label::new(Role::Hint.text(key, t.text_muted)).wrap());
    key.on_hover_text("The charge's idempotency key, as your provider's records show it");
}

/// Where a charge comes from, for its name's tooltip.
fn made_by(charge: &Value) -> String {
    let session = match text(charge, "/session") {
        "" => "Node".to_owned(),
        session => format!("Session {}, node", short(session)),
    };
    format!("{session} {}, recorded at {} ms since 1970", text(charge, "/node"), count(charge, "/at_ms"))
}

fn who(charge: &Value) -> String {
    format!("{} · {}", provider_name(text(charge, "/provider")), text(charge, "/model"))
}

fn groups(ui: &mut egui::Ui, listing: &Value, t: &Tokens, action: &mut Option<Action>) {
    let groups = rows(listing, "groups");
    if groups.is_empty() {
        let done = match count(listing, "/reconciled") {
            0 => String::new(),
            1 => " (1 decision recorded)".into(),
            n => format!(" ({n} decisions recorded)"),
        };
        quiet(ui, format!("No quarantined charges are waiting for review{done}."), t);
        return;
    }
    quiet(
        ui,
        "These charges were recorded before NodeCraft kept which session's total held each one, so they are set \
         apart until you decide. Compare them with your provider's billing records, then say which total they belong \
         to. Nothing is settled, released or refunded.",
        t,
    );
    ui.add_space(t.space_s);
    for group in groups {
        let session = text(group, "/session");
        let (name, open) = (format!("Session {}", short(session)), format!("{} open", text(group, "/original_open/text")));
        row(
            ui,
            &name,
            "",
            &open,
            t,
            |ui| quiet(ui, charges(count(group, "/charges_total")), t),
            |ui| {
                if controls::button("Review").size(Size::Card).show(ui, t).clicked() {
                    *action = Some(Action::Review(session.to_owned(), text(group, "/currency").to_owned()));
                }
            },
        );
    }
    if goes_on(listing) {
        quiet(ui, format!("{} groups in all; review these first.", count(listing, "/total")), t);
    }
}

/// A list of charges a person has to decide, under what they are and what to do.
fn open_charges(ui: &mut egui::Ui, listing: &Value, path: Path, [title, intro]: [&str; 2], t: &Tokens, action: &mut Option<Action>) {
    let charges = rows(listing, "charges");
    if charges.is_empty() {
        return;
    }
    controls::section_head(ui, t, title, "");
    quiet(ui, intro, t);
    ui.add_space(t.space_s);
    for (index, charge) in charges.iter().enumerate() {
        let held = if path == Path::Unresolved { "held" } else { text(charge, "/status") };
        let amount = format!("{} {held}", text(charge, "/amount/text"));
        row(
            ui,
            &who(charge),
            &made_by(charge),
            &amount,
            t,
            |ui| key_of(ui, text(charge, "/key"), t),
            |ui| {
                let resolve = controls::button("Resolve").size(Size::Card).show(ui, t);
                if resolve.on_hover_text("Record what your provider's records show for this charge").clicked() {
                    *action = Some(Action::Resolve(path, index));
                }
            },
        );
    }
    if goes_on(listing) {
        quiet(ui, format!("{} charges in all; resolve these first.", count(listing, "/total")), t);
    }
}

fn unresolved(ui: &mut egui::Ui, listing: &Value, t: &Tokens, action: &mut Option<Action>) {
    let dropped = count(listing, "/dropped");
    if dropped > 0 {
        // Their charges were already settled or released; only the record of the decision went.
        let older = if dropped == 1 { "1 older decision is".to_owned() } else { format!("{dropped} older decisions are") };
        quiet(ui, format!("{older} no longer kept in the usage log; the charges they decided were already settled or released."), t);
    }
    let intro = "These jobs ended without NodeCraft learning whether your provider billed them (a lost reply, an error after \
                 the request was sent), so their estimate still counts toward your budgets. Check each one against your \
                 provider's billing records, then record the amount it billed, or that it never billed it. NodeCraft then \
                 stops asking for that job's result, so run its card once more first if you still want it.";
    open_charges(ui, listing, Path::Unresolved, ["Charges that may have been billed", intro], t, action);
}

/// The way back to the lists, and what is being decided.
fn head(ui: &mut egui::Ui, back: &str, title: String, t: &Tokens, action: &mut Option<Action>) {
    if controls::button(back).icon(Icon::Left).size(Size::Card).show(ui, t).clicked() {
        *action = Some(Action::Back);
    }
    ui.add_space(t.space_s);
    ui.add(egui::Label::new(Role::Title.text(title, t.text)).wrap());
}

/// What is known, one fact on each line.
fn known<'a>(ui: &mut egui::Ui, t: &Tokens, facts: impl Iterator<Item = (&'a str, String)>) {
    crate::floating::facts(ui, t, |ui| {
        ui.spacing_mut().interact_size.y = Role::Name.line_height();
        for (label, value) in facts {
            ui.horizontal(|ui| {
                ui.label(Role::Body.text(label, t.text_muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.add(egui::Label::new(Role::Name.text(value, t.text)).truncate()));
            });
        }
    });
}

/// A decision is looked at first, then confirmed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Preview,
    Confirm,
}

/// What the two steps say on hover, for a group and for a charge.
const GROUP_HOVERS: [&str; 2] = ["Check the decision and show what it changes, changing nothing", "Record this decision in the usage log"];
const CHARGE_HOVERS: [&str; 2] = ["Check the decision and show the totals it leaves, changing nothing", "Record this in the usage log"];

/// The panel's footer: the two steps. The second waits for the first.
fn decide(ui: &mut egui::Ui, previewed: bool, [look, record]: [&str; 2], t: &Tokens) -> Option<Step> {
    let mut step = None;
    let why_not = (!previewed).then_some("Preview the decision first");
    if controls::button("Confirm").look(Look::Primary).enabled(why_not).show(ui, t).on_hover_text(record).clicked() {
        step = Some(Step::Confirm);
    }
    if controls::button("Preview").show(ui, t).on_hover_text(look).clicked() {
        step = Some(Step::Preview);
        ui.ctx().data_mut(|data| data.insert_temp(answered(), true));
    }
    step
}

/// Set while the answer to a preview hasn't been scrolled to yet.
fn answered() -> egui::Id {
    egui::Id::new("nodecraft.ownership.answered")
}

/// The last thing above the steps: what the preview found, or why the decision was refused.
fn found(ui: &mut egui::Ui, outcome: Option<String>, refused: Option<&String>, t: &Tokens) {
    let said = ui.scope(|ui| {
        if let Some(outcome) = outcome {
            ui.add_space(t.space_s);
            crate::floating::facts(ui, t, |ui| ui.add(egui::Label::new(Role::Body.text(outcome, t.text)).wrap()));
        }
        if let Some(refused) = refused {
            ui.add_space(t.space_s);
            crate::feedback::inline_error(ui, t, refused);
        }
    });
    if ui.data_mut(|data| data.remove_temp::<bool>(answered())).is_some() {
        ui.scroll_to_rect_animation(said.response.rect, Some(egui::Align::Max), egui::style::ScrollAnimation::none());
    }
}

fn resolve_view(ui: &mut egui::Ui, resolving: &Resolving, t: &Tokens, action: &mut Option<Action>) {
    let c = &resolving.charge;
    head(ui, "All charges", who(c), t, action);
    let facts = [
        ("Idempotency key", text(c, "/key").to_owned()),
        ("Session", short(text(c, "/session"))),
        ("Open amount", format!("{} ({})", text(c, "/amount/text"), text(c, "/status"))),
    ];
    known(ui, t, facts.into_iter());
    ui.add_space(t.space_s);
    let question = "Your provider's records show it:";
    ui.label(Role::Label.text(question, t.text_muted));
    let mut billed = resolving.billed;
    if controls::segmented(ui, t, question, &mut billed, &[(true, "Billed"), (false, "Never billed")]).changed() {
        *action = Some(Action::Billed(billed));
    }
    if resolving.billed {
        let mut amount = resolving.amount.clone();
        let label = format!("Billed amount ({})", text(c, "/amount/currency"));
        if (controls::Field { label: &label, ..Default::default() }).text(ui, t, &mut amount).changed() {
            *action = Some(Action::Amount(amount));
        }
    }
    if resolving.path == Path::Unresolved {
        let mut note = resolving.note.clone();
        let field =
            controls::Field { label: "What you checked (optional)", empty: Some("e.g. invoice line"), limit: Some(MAX_NOTE_CHARS), ..Default::default() };
        if field.text(ui, t, &mut note).changed() {
            *action = Some(Action::Note(note));
        }
    }
    found(ui, resolving.outcome(), resolving.refused.as_ref(), t);
}

fn group_view(ui: &mut egui::Ui, group: &Group, t: &Tokens, action: &mut Option<Action>) {
    let d = &group.detail;
    head(ui, "All groups", format!("Session {} · {}", short(&group.session), group.currency), t, action);
    controls::section_head(ui, t, "When these charges were imported", "");
    let facts = [
        ("This session's total", "/group/evidence/original_named/text"),
        ("The earlier total", "/group/evidence/original_earlier/text"),
        ("Open charges", "/group/evidence/original_open/text"),
        ("Project total", "/group/evidence/original_project/text"),
        ("This session's total could hold up to", "/group/max_named/text"),
        ("The earlier total could hold up to", "/group/max_earlier/text"),
    ];
    known(ui, t, facts.into_iter().map(|(label, pointer)| (label, text(d, pointer).to_owned())));
    controls::section_head(ui, t, &charges(count(d, "/total")), "");
    quiet(ui, "Tick the ones that belong to the other total.", t);
    ui.add_space(t.space_xs);
    for charge in rows(d, "charges") {
        let (provider, key) = (text(charge, "/provider"), text(charge, "/key"));
        let kept = match text(charge, "/location") {
            "pending" => "waiting to settle",
            "evicted" => "only in the totals",
            _ => "in the usage list",
        };
        let more = |ui: &mut egui::Ui| {
            quiet(ui, format!("{}, {kept}", text(charge, "/status")), t);
            key_of(ui, key, t);
        };
        row(ui, &who(charge), &made_by(charge), text(charge, "/amount/text"), t, more, |ui| {
            let charge = (provider.to_owned(), key.to_owned());
            let mut other = group.except.contains(&charge);
            if controls::checkbox(ui, t, "Other total", &mut other).changed() {
                *action = Some(Action::Toggle(charge.0, charge.1));
            }
        });
    }
    let next = d.get("next_offset").and_then(Value::as_u64).and_then(|next| usize::try_from(next).ok());
    if group.offset > 0 || next.is_some() {
        ui.horizontal(|ui| {
            let first = (group.offset == 0).then_some("These are the first");
            if controls::button("Previous").size(Size::Card).enabled(first).show(ui, t).clicked() {
                *action = Some(Action::Page(group.offset.saturating_sub(PAGE)));
            }
            if let Some(next) = next
                && controls::button("Next").size(Size::Card).show(ui, t).clicked()
            {
                *action = Some(Action::Page(next));
            }
        });
    }
    ui.add_space(t.space_s);
    let question = "The rest are held by:";
    ui.label(Role::Label.text(question, t.text_muted));
    let mut holder = group.holder;
    let holders = [(Holder::Named, "This session's total"), (Holder::Earlier, "The earlier total")];
    if controls::segmented(ui, t, question, &mut holder, &holders).changed() {
        *action = Some(Action::Holder(holder));
    }
    found(ui, group.outcome(), group.refused.as_ref(), t);
}

#[cfg(test)]
mod tests;
