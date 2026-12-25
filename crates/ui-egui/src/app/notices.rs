//! Typed notices (#1110): errors kept apart from successes, stacked, dismissible and announced.
//!
//! `NodeCraftApp::notice` stays the single "latest message" slot that most of the shell (and its
//! tests) reads and writes. This queue is what the canvas shows for it: a call site that knows
//! its message's kind goes through [`Notices::error`], [`Notices::success`] and friends, which
//! queue a typed entry and hand back the text for the slot; any other change of the slot is
//! picked up once a frame by [`Notices::sync`] and shown as information that follows the slot.
//!
//! Errors are sticky until dismissed; information, successes and warnings time out after
//! [`TIMEOUT_SECS`] while visible, paused while the pointer is over them or they hold focus.
//! Each entry has its kind's icon in its colour (colour is never the only cue), a close
//! button (Escape dismisses the focused one) and an optional command button. Only the newest
//! [`VISIBLE`] show, newest on top. All of it is view state: nothing here touches the document.
use super::shell::notice_place::{self, Ground, Place};
use super::*;
pub(crate) use crate::card::states::Work;
use crate::controls::{self, Look, Size};
use crate::icons::Icon;
use crate::type_roles::Role as Type;
use std::time::Duration;

/// How many notices show at once, newest on top.
pub(crate) const VISIBLE: usize = 3;
/// How many are kept in all; past this the oldest non-sticky one goes first.
const MAX_ENTRIES: usize = 8;
/// How long a visible information, success or warning notice stays, in seconds.
pub(crate) const TIMEOUT_SECS: f32 = 6.0;
/// The accessible label of each notice's close button.
pub(crate) const DISMISS: &str = "Dismiss notice";

/// Ordered by severity, so the most severe of several can be picked with `max`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum NoticeKind {
    Info,
    Success,
    Warning,
    Error,
}

impl NoticeKind {
    /// The icon's colour, from the theme.
    pub(crate) fn color(self, t: &Tokens) -> egui::Color32 {
        match self {
            Self::Info => t.text_muted,
            Self::Success => t.done,
            Self::Warning => t.stale,
            Self::Error => t.danger,
        }
    }
    pub(crate) fn icon(self) -> Icon {
        match self {
            Self::Info => Icon::Info,
            Self::Success => Icon::Success,
            Self::Warning => Icon::Warning,
            Self::Error => Icon::Error,
        }
    }
    /// Errors interrupt a screen reader; everything else waits its turn.
    pub(crate) fn live(self) -> egui::accesskit::Live {
        match self {
            Self::Error => egui::accesskit::Live::Assertive,
            Self::Info | Self::Success | Self::Warning => egui::accesskit::Live::Polite,
        }
    }
}

/// The kind of notice an engine run event shows, or `None` for one that shows none: the one
/// place run events (failures, refusals such as a budget's, provider errors, a journal that
/// can't be saved, a placed held result) map to a kind.
pub(crate) fn kind_for(event: &nodecraft_engine::run_host::RunNotice) -> Option<NoticeKind> {
    use nodecraft_engine::run_host::RunNotice;
    match event {
        RunNotice::Failed { .. } | RunNotice::Unaccounted { .. } | RunNotice::Refused { .. } | RunNotice::Unsaved { .. } => Some(NoticeKind::Error),
        RunNotice::Partial { .. } | RunNotice::CutShort { .. } => Some(NoticeKind::Warning),
        RunNotice::Placed { .. } => Some(NoticeKind::Success),
        RunNotice::Started { .. }
        | RunNotice::Recorded { .. }
        | RunNotice::Cancelled { .. }
        | RunNotice::Stopped { .. }
        | RunNotice::Finished { .. }
        | RunNotice::Estimated { .. }
        | RunNotice::NotEstimated { .. } => None,
    }
}

/// What a notice's button does, carried out in `notice_actions`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// Runs a command by its id, as the palette would.
    Command(&'static str),
    /// Shows this card.
    Card(nodecraft_types::CanvasId, nodecraft_types::NodeId),
    /// Shows this custom shader card with its editor open.
    Shader(nodecraft_types::CanvasId, nodecraft_types::NodeId),
    /// Opens where ComfyUI servers are set up.
    Comfy,
    /// Opens this canvas.
    Canvas(nodecraft_types::CanvasId),
    /// Shows what is being filled in to publish from this canvas.
    Publishing(nodecraft_types::CanvasId),
    /// Lets go of what was filled in to publish from these canvases, which were removed.
    DiscardPublishing(Vec<nodecraft_types::CanvasId>),
    /// Takes back what was last done to this canvas, unless something else came after it.
    UndoCanvas(nodecraft_types::CanvasId),
    /// Open the project that was held back.
    HeldOpen,
    /// Asks anew for the run that waited until its provider was set up.
    AskAgain,
    /// Stops these cards of this canvas, which began to run without a question.
    Stop(nodecraft_types::CanvasId, Vec<nodecraft_types::NodeId>),
    /// Asks whether to run these cards of this canvas, at the price it shows then.
    Run(nodecraft_types::CanvasId, Vec<nodecraft_types::NodeId>),
}

/// A card, and the canvas it is on.
type Card = (nodecraft_types::CanvasId, nodecraft_types::NodeId);

/// What goes on with results that were sent on, which a notice says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Sent {
    pub canvas: nodecraft_types::CanvasId,
    /// The card they are on now.
    pub on: nodecraft_types::NodeId,
    /// Those that take them, none of which has run yet.
    pub into: Vec<nodecraft_types::NodeId>,
}

/// A button on a notice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NoticeAction {
    pub label: &'static str,
    pub target: Target,
}

#[derive(Clone, Debug)]
pub(crate) struct Notice {
    pub kind: NoticeKind,
    pub text: String,
    pub action: Option<NoticeAction>,
    /// The cards whose failures it tells and nothing else, and of what, as long as those stand.
    failed: Vec<(Card, Work)>,
    /// What it says goes on where. It goes when that is taken back or has run.
    sent: Option<Sent>,
    /// It says that the project is read-only, and goes when it no longer is.
    read_only: bool,
    /// Stays until dismissed (errors).
    pub sticky: bool,
    id: u64,
    /// Mirrors the legacy slot: shown while the slot holds its text, never timed out.
    legacy: bool,
    /// Seconds left while visible, for a timed notice.
    remaining: f32,
    /// It has been on screen. Until then its time doesn't run: the window may not have been drawn
    /// for long when it is queued.
    shown: bool,
}

impl Notice {
    fn new(kind: NoticeKind, text: String, action: Option<NoticeAction>) -> Self {
        Self {
            kind,
            text,
            action,
            failed: Vec::new(),
            sent: None,
            read_only: false,
            sticky: kind == NoticeKind::Error,
            id: 0,
            legacy: false,
            remaining: TIMEOUT_SECS,
            shown: false,
        }
    }

    fn timed(&self) -> bool {
        !self.sticky && !self.legacy
    }

    /// The cards it is about.
    fn cards(&self) -> Vec<Card> {
        if !self.failed.is_empty() {
            return self.failed.iter().map(|(card, _)| *card).collect();
        }
        if let Some(sent) = &self.sent {
            return sent.into.iter().map(|node| (sent.canvas, *node)).collect();
        }
        match self.action.as_ref().map(|action| &action.target) {
            Some(Target::Card(canvas, node) | Target::Shader(canvas, node)) => vec![(*canvas, *node)],
            _ => Vec::new(),
        }
    }
}

/// Work going on, above the notices, and the button that stops it. `ratio` is how far it is, where
/// that is known. Returns whether to stop.
pub(super) fn working(ctx: &egui::Context, t: &Tokens, id: &str, words: String, ratio: Option<f32>, stop: &str) -> bool {
    let shown = notice_place::above(ctx, egui::Id::new(id), t, |ui, width| {
        let frame = crate::theme::bar_frame(t).inner_margin(Vec2::splat(t.space_m));
        frame.show(ui, |ui| {
            ui.set_max_width(width);
            ui.spacing_mut().item_spacing.y = t.space_s;
            ui.add(egui::Label::new(Type::Name.text(words, t.text)).wrap());
            if let Some(ratio) = ratio {
                controls::progress(ui, t, ratio);
            }
            controls::button(stop).size(Size::Card).show(ui, t).clicked()
        })
    });
    shown.inner.inner
}

/// What one frame of the stack asked for.
#[derive(Default)]
pub(crate) struct Shown {
    pub dismissed: Vec<u64>,
    pub action: Option<(u64, Target)>,
}

#[derive(Default)]
pub(crate) struct Notices {
    /// Oldest first.
    entries: Vec<Notice>,
    /// The slot's text as last seen, to tell a change made outside these helpers.
    seen: Option<String>,
    next_id: u64,
    /// `ctx.input().time` when the stack was last shown; none while it isn't.
    last_time: Option<f64>,
    /// The notice whose close or action button held focus last frame (Escape dismisses it, in
    /// [`Notices::take_escape`]; egui drops focus on Escape before this frame's widgets run).
    focused: Option<u64>,
    /// The notices that were hovered or focused last frame: their timers wait.
    paused: Vec<u64>,
    /// Set while the stack stands below the open panels: how much of the window it takes there.
    strip: Option<f32>,
    /// How tall it was when it last stood where it likes.
    tall: f32,
}

impl Notices {
    /// The stack never lies on an open panel's controls, a bar or the zoom pill: it stands beside them,
    /// or, in a window with no room for that, keeps to a few lines at the bottom, which panels then
    /// leave free ([`Self::strip`]). `size` is what it took last.
    pub(crate) fn make_room(&mut self, ctx: &egui::Context, ground: &Ground, size: Option<Vec2>, t: &Tokens) -> Place {
        match (size, self.strip) {
            (Some(size), None) => self.tall = size.y,
            (None, None) => self.tall = t.card_row_height + 2.0 * t.space_s,
            _ => {}
        }
        let above = notice_place::height_above(ctx);
        let (place, strip) = match ground.beside(self.tall + above, self.strip.unwrap_or(0.0), t) {
            Some(place) => (place, None),
            None => {
                // Two lines of words and a button below them.
                let around = 2.0 * t.space_s;
                let most = ground.strip - ground.margin - t.space_s - around;
                let height = (t.icon_button_height + Type::Body.line_height() + t.card_row_height).min(most).max(t.icon_button_height);
                let taken = size.map_or(height + around, |size| size.y);
                let place = Place { height: Some(height), ..ground.below(height + around, t) };
                (place, Some(taken + ground.margin + t.space_s))
            }
        };
        if self.strip != strip {
            self.strip = strip;
            ctx.request_repaint();
        }
        place
    }

    /// How much of the window's bottom panels leave to the stack.
    pub(crate) fn strip(&self) -> f32 {
        self.strip.unwrap_or(0.0)
    }

    /// Queue `text` as `kind` and return it for the legacy slot:
    /// `self.notice = self.notices.notify(kind, text)`.
    pub(crate) fn notify(&mut self, kind: NoticeKind, text: impl Into<String>) -> Option<String> {
        self.push(Notice::new(kind, text.into(), None))
    }
    pub(crate) fn error(&mut self, text: impl Into<String>) -> Option<String> {
        self.notify(NoticeKind::Error, text)
    }
    pub(crate) fn success(&mut self, text: impl Into<String>) -> Option<String> {
        self.notify(NoticeKind::Success, text)
    }
    pub(crate) fn warning(&mut self, text: impl Into<String>) -> Option<String> {
        self.notify(NoticeKind::Warning, text)
    }
    /// Queue `text` with a button that runs `command`.
    pub(crate) fn with_action(&mut self, kind: NoticeKind, text: impl Into<String>, label: &'static str, command: &'static str) -> Option<String> {
        self.with_target(kind, text, label, Target::Command(command))
    }
    /// Queue `text` with a button that goes to `target`.
    pub(crate) fn with_target(&mut self, kind: NoticeKind, text: impl Into<String>, label: &'static str, target: Target) -> Option<String> {
        self.push(Notice::new(kind, text.into(), Some(NoticeAction { label, target })))
    }

    /// Queue `text` with a button for something the person asked for before, until they take it or dismiss it.
    pub(crate) fn offer(&mut self, text: impl Into<String>, label: &'static str, target: Target) -> Option<String> {
        self.push(Notice { sticky: true, ..Notice::new(NoticeKind::Info, text.into(), Some(NoticeAction { label, target })) })
    }

    /// Queue `text`, which says that the project is read-only; until it is dismissed if it is to `stay`.
    pub(crate) fn read_only(&mut self, kind: NoticeKind, text: impl Into<String>, stay: bool) -> Option<String> {
        self.push(Notice { read_only: true, sticky: stay, ..Notice::new(kind, text.into(), None) })
    }

    /// Take back that the project is read-only.
    pub(crate) fn withdraw_read_only(&mut self, slot: &mut Option<String>) {
        self.take_back(&|entry| entry.read_only, slot);
    }

    /// Take back the notices whose button goes to `target`.
    pub(crate) fn withdraw(&mut self, target: &Target, slot: &mut Option<String>) {
        self.take_back(&|entry| entry.action.as_ref().is_some_and(|action| action.target == *target), slot);
    }

    /// Queue `text`, which tells that this work of these cards failed, with a button that does something about it. It
    /// goes when all of that is put right ([`Self::settled`]) or said elsewhere ([`Self::told`]). With no cards it
    /// tells of something else as well, and stays.
    pub(crate) fn failure(
        &mut self,
        kind: NoticeKind,
        text: impl Into<String>,
        failed: impl Into<Vec<(Card, Work)>>,
        action: Option<NoticeAction>,
    ) -> Option<String> {
        self.push(Notice { failed: failed.into(), ..Notice::new(kind, text.into(), action) })
    }

    /// Take back what was said about the failures of `cards`: it was put right.
    pub(crate) fn settled(&mut self, cards: &[Card], slot: &mut Option<String>) {
        self.stands_no_more(&|(card, _)| cards.contains(&card), slot);
    }

    /// Take back what was said about this failure: it is said where the person is.
    pub(crate) fn told(&mut self, failed: (Card, Work), slot: &mut Option<String>) {
        self.stands_no_more(&|each| each == failed, slot);
    }

    /// `which` of the failures were dealt with: a notice goes with the last of its own.
    fn stands_no_more(&mut self, which: &dyn Fn((Card, Work)) -> bool, slot: &mut Option<String>) {
        let mut over = Vec::new();
        for entry in &mut self.entries {
            let told = !entry.failed.is_empty();
            entry.failed.retain(|failed| !which(*failed));
            if told && entry.failed.is_empty() {
                over.push(entry.id);
            }
        }
        for id in over {
            self.dismiss(id, slot);
        }
    }

    /// Queue `text`, which says where results were sent on to and what comes next. `check`: it asks for something
    /// to be looked at before that, which nothing else says, so it stays until it is taken or dismissed.
    pub(crate) fn sent_on(
        &mut self,
        kind: NoticeKind,
        text: impl Into<String>,
        sent: Option<Sent>,
        action: Option<NoticeAction>,
        check: bool,
    ) -> Option<String> {
        let notice = Notice::new(kind, text.into(), action);
        self.push(Notice { sticky: check || notice.sticky, sent, ..notice })
    }

    /// Take back what was said to come next for results whose card is gone: sending them on was undone.
    pub(crate) fn follow(&mut self, there: impl Fn(Card) -> bool, slot: &mut Option<String>) {
        self.take_back(&|entry| entry.sent.as_ref().is_some_and(|sent| !there((sent.canvas, sent.on))), slot);
    }

    /// A run of `cards` was accepted: take back that nothing of them has run yet. If it `goes_on` after one that
    /// stopped at its limit, that they weren't finished as well.
    pub(crate) fn started(&mut self, canvas: nodecraft_types::CanvasId, cards: &[nodecraft_types::NodeId], goes_on: bool, slot: &mut Option<String>) {
        let ran = |sent: &Sent| sent.canvas == canvas && !sent.into.is_empty() && sent.into.iter().all(|card| cards.contains(card));
        let went_on = |failed: (Card, Work)| goes_on && failed.1 == Work::Limit && failed.0.0 == canvas && cards.contains(&failed.0.1);
        self.take_back(&|entry| entry.sent.as_ref().is_some_and(ran), slot);
        self.stands_no_more(&went_on, slot);
    }

    fn take_back(&mut self, which: &dyn Fn(&Notice) -> bool, slot: &mut Option<String>) {
        while let Some(id) = self.entries.iter().find(|entry| which(entry)).map(|entry| entry.id) {
            self.dismiss(id, slot);
        }
    }

    /// The cards the notices on screen are about.
    pub(crate) fn cards(&self) -> impl Iterator<Item = Card> {
        self.visible().flat_map(Notice::cards)
    }

    fn push(&mut self, notice: Notice) -> Option<String> {
        // The slot is about to hold this text, so the entry that mirrored it goes.
        self.entries.retain(|entry| !entry.legacy);
        let text = notice.text.clone();
        self.insert(notice);
        self.seen = Some(text.clone());
        Some(text)
    }

    fn insert(&mut self, mut notice: Notice) {
        // The same message again moves to the top rather than showing twice.
        if let Some(index) = self.entries.iter().position(|entry| entry.text == notice.text) {
            let old = self.entries.remove(index);
            if notice.legacy {
                notice = Notice { remaining: TIMEOUT_SECS, shown: false, ..old };
            } else {
                notice.id = old.id;
            }
        } else {
            notice.id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
        }
        self.entries.push(notice);
        while self.entries.len() > MAX_ENTRIES {
            let index = self.entries.iter().position(|entry| !entry.sticky).unwrap_or(0);
            if index >= self.entries.len() {
                break;
            }
            self.entries.remove(index);
        }
    }

    /// Follow a change of the legacy slot made without these helpers: the mirrored entry goes,
    /// and new text shows as information. Typed entries stay (errors until dismissed).
    pub(crate) fn sync(&mut self, slot: &Option<String>) {
        if self.seen.as_deref() == slot.as_deref() {
            return;
        }
        self.entries.retain(|entry| !entry.legacy);
        if let Some(text) = slot {
            self.insert(Notice { legacy: true, ..Notice::new(NoticeKind::Info, text.clone(), None) });
        }
        self.seen = slot.clone();
    }

    /// Take back a message that no longer holds (a fit that is no longer clamped): every entry
    /// with this text goes, and the slot is cleared when it holds it.
    pub(crate) fn retract(&mut self, text: &str, slot: &mut Option<String>) {
        self.retract_where(|entry| entry == text, slot);
    }

    /// [`Self::retract`] for messages that carry a name, matched by `stale`.
    pub(crate) fn retract_where(&mut self, stale: impl Fn(&str) -> bool, slot: &mut Option<String>) {
        self.entries.retain(|entry| !stale(&entry.text));
        if slot.as_deref().is_some_and(&stale) {
            *slot = None;
            self.seen = None;
        }
    }

    /// Queue `text` beside whatever the slot already says, rather than replacing it, and return
    /// the slot's text: both messages joined, `text` first when `first`. A message already shown
    /// typed keeps its own entry and kind, so it neither shows twice nor takes `kind`; an untyped
    /// one is folded into this entry, as one message.
    pub(crate) fn add(&mut self, kind: NoticeKind, slot: Option<String>, text: impl Into<String>, first: bool) -> Option<String> {
        let text = text.into();
        let Some(previous) = slot else { return self.push(Notice::new(kind, text, None)) };
        let joined = if first { format!("{text} {previous}") } else { format!("{previous} {text}") };
        if self.entries.iter().any(|entry| !entry.legacy && entry.text == previous) {
            self.entries.retain(|entry| !entry.legacy);
            self.insert(Notice::new(kind, text, None));
            // The slot holds both; the stack shows each with its own kind.
            self.seen = Some(joined.clone());
            Some(joined)
        } else {
            self.push(Notice::new(kind, joined, None))
        }
    }

    /// Remove one notice; the slot is cleared too when it still holds that message.
    pub(crate) fn dismiss(&mut self, id: u64, slot: &mut Option<String>) {
        if let Some(index) = self.entries.iter().position(|entry| entry.id == id) {
            let entry = self.entries.remove(index);
            if slot.as_deref() == Some(entry.text.as_str()) {
                *slot = None;
                self.seen = None;
            }
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The notices on screen, newest first.
    pub(crate) fn visible(&self) -> impl Iterator<Item = &Notice> {
        self.entries.iter().rev().take(VISIBLE)
    }

    /// The stack isn't on screen this frame: timers and focus wait.
    pub(crate) fn idle(&mut self) {
        self.last_time = None;
        self.focused = None;
        self.paused.clear();
        self.strip = None;
    }

    /// Escape dismisses the notice that held focus, and is consumed so nothing else that frame
    /// (a canvas gesture, a tool) also answers it. Called before anything else reads the keys.
    pub(crate) fn take_escape(&mut self, ctx: &egui::Context, slot: &mut Option<String>) {
        let Some(id) = self.focused else { return };
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.focused = None;
            self.dismiss(id, slot);
        }
    }

    /// Start a shown frame: visible timed notices that weren't hovered or focused count down;
    /// the expired ones go.
    pub(crate) fn begin(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let elapsed = self.last_time.map_or(0.0, |last| now - last);
        // A clock that jumps back or isn't finite counts as no time.
        let elapsed = if elapsed.is_finite() && elapsed > 0.0 { elapsed as f32 } else { 0.0 };
        self.last_time = Some(now);
        let visible: Vec<u64> = self.visible().map(|entry| entry.id).collect();
        for entry in &mut self.entries {
            if !visible.contains(&entry.id) {
                continue;
            }
            if entry.timed() && std::mem::replace(&mut entry.shown, true) && !self.paused.contains(&entry.id) {
                entry.remaining -= elapsed;
            }
        }
        self.entries.retain(|entry| !entry.timed() || entry.remaining > 0.0);
        // Wake for the next visible timed notice to leave.
        let next = self.visible().filter(|entry| entry.timed() && !self.paused.contains(&entry.id)).map(|entry| entry.remaining).fold(f32::INFINITY, f32::min);
        if let Ok(after) = Duration::try_from_secs_f32(next) {
            ctx.request_repaint_after(after);
        }
    }

    /// Lay out the visible notices, newest on top, and say what was clicked.
    pub(crate) fn show(&mut self, ui: &mut egui::Ui, t: &Tokens) -> Shown {
        let mut shown = Shown::default();
        let mut focused = None;
        let mut paused = Vec::new();
        ui.spacing_mut().item_spacing = Vec2::new(t.space_s, 0.0);
        // As wide as the longest of them needs, up to where its words wrap.
        let chrome = t.icon_size + t.icon_button_height + t.space_s * 3.0;
        let button = |label| controls::button(label).look(Look::Secondary).size(Size::Card);
        let visible = || self.entries.iter().rev().take(VISIBLE);
        let beside = |ui: &egui::Ui, notice: &Notice| notice.action.as_ref().map_or(0.0, |action| button(action.label).width(ui, t) + t.space_s);
        let widest = visible().map(|notice| controls::width_of(ui, &notice.text, Type::Body.weight(400.0)) + beside(ui, notice)).fold(0.0, f32::max);
        let width = (widest + chrome).ceil().min(ui.available_width());
        let mut lines = Vec::new();
        for (index, notice) in visible().enumerate() {
            if index > 0 {
                ui.add_space(t.space_xs);
                lines.push(ui.cursor().top());
                ui.add_space(t.space_xs);
            }
            let row = ui.push_id(("notice", notice.id), |ui| {
                // The button stands beside words that fit on a line with it, and below others.
                let aside = beside(ui, notice);
                let fits = controls::width_of(ui, &notice.text, Type::Body.weight(400.0)) + chrome + aside <= width;
                let room = (width - chrome - if fits { aside } else { 0.0 }).max(t.icon_size);
                // The sign, the button and the first line of the words share a middle.
                let over = |height: f32| ((t.card_row_height - height) / 2.0).max(0.0);
                let act = |ui: &mut egui::Ui| notice.action.as_ref().map(|action| (&action.target, button(action.label).show(ui, t)));
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.add_space(over(t.icon_size));
                        ui.add(notice.kind.icon().image(ui.ctx(), t.icon_size, t).tint(notice.kind.color(t)));
                    });
                    let (label, below) = ui
                        .vertical(|ui| {
                            ui.set_width(room);
                            ui.add_space(over(Type::Body.line_height()));
                            let label = ui.add(egui::Label::new(Type::Body.text(notice.text.as_str(), t.text)).wrap());
                            ui.add_space(over(Type::Body.line_height()));
                            (label, if fits { None } else { act(ui) })
                        })
                        .inner;
                    let action = below.or_else(|| if fits { act(ui) } else { None });
                    let close = ui.vertical(|ui| {
                        ui.add_space(over(t.icon_button_height));
                        controls::icon_button(ui, t, Icon::Close, DISMISS, None, Size::Card, false)
                    });
                    let close = close.inner;
                    (label, action, close)
                })
            });
            let (label, action, close) = row.inner.inner;
            let rect = row.response.rect;
            ui.ctx().accesskit_node_builder(label.id, |node| {
                node.set_live(notice.kind.live());
                node.set_live_atomic();
            });
            let action_focus = action.as_ref().is_some_and(|(_, button)| button.has_focus());
            if close.has_focus() || action_focus {
                focused = Some(notice.id);
            }
            if close.has_focus() || action_focus || ui.rect_contains_pointer(rect) {
                paused.push(notice.id);
            }
            if close.clicked() {
                shown.dismissed.push(notice.id);
            }
            if let Some((target, button)) = action
                && button.clicked()
            {
                shown.action = Some((notice.id, target.clone()));
            }
        }
        // From sign to sign: as far from the edge at the right, where the button keeps room round its own.
        let across = ui.min_rect().x_range();
        let across = across.min..=(across.max - (t.card_row_height - t.icon_size) / 2.0).max(across.min);
        for y in lines {
            ui.painter().hline(across.clone(), y, egui::Stroke::new(t.stroke_hairline, t.hairline));
        }
        self.focused = focused;
        self.paused = paused;
        shown
    }
}

#[cfg(test)]
impl Notices {
    /// The kind of the notice showing `text`, if one does.
    pub(crate) fn kind_of(&self, text: &str) -> Option<NoticeKind> {
        self.entries.iter().find(|entry| entry.text == text).map(|entry| entry.kind)
    }
}

impl NodeCraftApp {
    /// Show `text` as a notice of `kind`, and keep it in the latest-message slot.
    pub(crate) fn notify(&mut self, kind: NoticeKind, text: impl Into<String>) {
        self.notice = self.notices.notify(kind, text);
    }
}
