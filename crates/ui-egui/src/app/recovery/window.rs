//! The Recovery window (documents-i2): every copy of unsaved work kept from sessions that ended
//! unexpectedly, with what it holds, so an older one can be opened, shown in its folder or deleted
//! without knowing what the files are called. It opens from the File menu, and from the startup
//! question, which waits behind it and is asked again when it closes.
//!
//! What a copy holds is read off the UI thread, without its media ([`kept_copies::glance`]).
//! Opening one is `recovery.open_copy`, which reads and checks all of it and leaves it where it is.
use super::{RecoveryOffer, SavedFile, origin};
use crate::app::NodeCraftApp;
use crate::controls::{self, Look, Size};
use crate::feedback::inline_error;
use crate::theme::Tokens;
use crate::type_roles::Role;
use egui::{Pos2, Rect, Stroke, StrokeKind, vec2};
use nodecraft_format::asset_source::TransferCancel;
use nodecraft_format::{FileChange, KeptCopy, journal::RecoveryDamageReason, kept_copies};
use nodecraft_graph::Project;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

/// More than this can't be told apart in a preview.
const MAX_DRAWN: usize = 400;

#[derive(Default)]
pub(in crate::app) struct RecoveryWindow {
    pub(in crate::app) open: bool,
    /// The journal whose copies these are, whether or not this window could take it over.
    pub(in crate::app) journal: Option<PathBuf>,
    copies: Vec<KeptCopy>,
    /// What each copy holds, by its id, as far as they were read.
    held: BTreeMap<String, Result<Held, String>>,
    reading: Option<Reading>,
    /// The copy asked about before it is deleted.
    deleting: Option<String>,
    error: Option<String>,
    /// The startup question, while a copy opens in its place, and that copy's file. It is asked again
    /// if the copy doesn't open.
    set_aside: Option<(Box<RecoveryOffer>, PathBuf)>,
}

type Kinds = nodecraft_nodes::Registry;

/// What a copy holds, for its row.
struct Held {
    name: String,
    changes: u64,
    /// About the project file, and whether it is a warning.
    file: (String, bool),
    /// Why not all of it can be opened.
    short: Option<&'static str>,
    preview: Preview,
}

/// The first canvas, seen from far away: its cards and wires in a unit square's coordinates.
#[derive(Default)]
struct Preview {
    says: String,
    cards: Vec<Rect>,
    wires: Vec<[Pos2; 2]>,
    /// Height over width.
    aspect: f32,
}

/// Reads the copies one after the other on a thread, until dropped.
struct Reading {
    found: Receiver<(String, Result<Held, String>)>,
    cancel: TransferCancel,
}
impl Drop for Reading {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
impl Reading {
    fn start(copies: Vec<(String, PathBuf)>, t: Tokens, ctx: egui::Context) -> Option<Self> {
        let (send, found) = channel();
        let cancel = TransferCancel::default();
        let cancelled = cancel.clone();
        let spawned = std::thread::Builder::new().name("nodecraft-recovery-list".into()).spawn(move || {
            // A kind it doesn't know is drawn as the smallest card.
            let kinds = nodecraft_engine::generation_catalog::default_registry().map(|(kinds, _)| kinds).ok();
            for (id, path) in copies {
                let held = Held::read(&path, kinds.as_ref(), &t, &cancelled);
                if cancelled.check().is_err() || send.send((id, held)).is_err() {
                    return;
                }
                crate::wake::wake(&ctx);
            }
        });
        match spawned {
            Ok(_) => Some(Self { found, cancel }),
            Err(error) => {
                log::warn!("recovery: the copies couldn't be looked into: {error}");
                None
            }
        }
    }
}

impl Held {
    fn read(path: &Path, kinds: Option<&Kinds>, t: &Tokens, cancel: &TransferCancel) -> Result<Self, String> {
        let glance = kept_copies::glance(path, cancel).map_err(|error| error.message)?;
        let worked = crate::app::when::written(path);
        let (origin, unknown) = origin::belonging(path, Some(glance.checkpoint));
        let file = origin.file.as_ref().and_then(|file| file.file_name()).map(|name| super::plain(&name.to_string_lossy()));
        // Dates decide where nothing was recorded: a file written since is newer.
        let saved = origin.file.as_ref().map(|at| SavedFile::look(at, origin.baseline, worked, false, cancel));
        let about = match (&file, saved) {
            (Some(name), Some(saved)) => {
                let date = saved.written.and_then(crate::app::when::date).unwrap_or_else(|| "at an unknown time".into());
                match saved.change {
                    FileChange::Unchanged => (format!("{name} hasn't changed since."), false),
                    FileChange::Changed if saved.written > worked => (format!("{name} is newer: saved {date}."), true),
                    FileChange::Changed => (format!("{name} isn't the version this was made from: saved {date}."), true),
                    FileChange::Missing => (format!("{name} isn't where it was."), true),
                }
            }
            _ if unknown => ("Which project file it belongs to isn't known.".to_owned(), true),
            _ => ("Never saved to a file.".to_owned(), false),
        };
        Ok(Self {
            name: file.unwrap_or_else(|| super::untitled(glance.project.title())),
            changes: glance.changes,
            file: about,
            short: glance.damage.map(|damage| match damage.reason {
                RecoveryDamageReason::UnreadableChange => "This version of NodeCraft can read only a part of it.",
                _ => "Its end is damaged. What stands before that can be opened.",
            }),
            preview: Preview::of(&glance.project, kinds, t),
        })
    }
}

impl Preview {
    fn of(project: &Project, kinds: Option<&Kinds>, t: &Tokens) -> Self {
        let Some(canvas) = crate::app::sheet_view::home_canvas(project).and_then(|id| project.canvases().get(&id)) else {
            return Self::default();
        };
        let count = canvas.nodes().len();
        let says = format!("{count} card{} on {}", if count == 1 { "" } else { "s" }, super::plain(canvas.title()));
        let finite = |rect: &Rect| rect.min.is_finite() && rect.max.is_finite() && rect.is_positive();
        let kind = |node: &nodecraft_graph::Node| kinds.and_then(|kinds| kinds.get(&node.kind).ok()).map(|kind| kind.descriptor());
        // As tall as the canvas itself lays them out.
        let wires = crate::card::Wires::of(canvas);
        let rect = |node| crate::card::rect(node, &crate::card::Basis::on(Some(canvas), Some(&wires), node, kind(node), None, None), t);
        let nodes = canvas.nodes().values().take(MAX_DRAWN);
        let rects: BTreeMap<_, Rect> = nodes.map(|node| (node.id, rect(node))).filter(|(_, rect)| finite(rect)).collect();
        let all = rects.values().copied().reduce(|all, rect| all.union(rect)).filter(finite);
        let Some(all) = all else { return Self { says, ..Default::default() } };
        let unit = |at: Pos2| Pos2::new((at.x - all.left()) / all.width(), (at.y - all.top()) / all.height());
        let ends = |edge: &nodecraft_graph::Edge| Some([rects.get(&edge.from.node)?.center(), rects.get(&edge.to.node)?.center()].map(unit));
        Self {
            says,
            wires: canvas.edges().values().take(MAX_DRAWN).filter_map(ends).collect(),
            cards: rects.values().map(|rect| Rect::from_min_max(unit(rect.min), unit(rect.max))).collect(),
            aspect: all.height() / all.width(),
        }
    }

    /// Draws it as large as it fits into a picture of `size`.
    fn show(&self, ui: &mut egui::Ui, size: egui::Vec2, t: &Tokens) {
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, &self.says));
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        painter.rect(rect, t.tile_radius, t.canvas_bg, Stroke::new(t.stroke_hairline, t.panel_stroke), StrokeKind::Inside);
        let room = rect.shrink(t.space_s);
        if self.cards.is_empty() || !room.is_positive() || !(self.aspect.is_finite() && self.aspect > 0.0) {
            return;
        }
        let width = room.width().min(room.height() / self.aspect);
        let field = Rect::from_center_size(room.center(), vec2(width, width * self.aspect));
        let place = |at: &Pos2| field.lerp_inside(at.to_vec2());
        for [from, to] in &self.wires {
            painter.line_segment([place(from), place(to)], Stroke::new(t.stroke_hairline, t.text_muted));
        }
        for card in &self.cards {
            painter.rect_filled(Rect::from_min_max(place(&card.min), place(&card.max)), 1.0, t.text_muted);
        }
    }
}

enum Asked {
    Open(KeptCopy),
    Reveal(KeptCopy),
    Delete(KeptCopy),
}

impl RecoveryWindow {
    pub(in crate::app) fn open(&mut self, t: &Tokens, ctx: &egui::Context) {
        self.open = true;
        self.deleting = None;
        self.error = None;
        self.refresh(t, ctx);
    }

    /// Lists the copies again, and reads those not read yet.
    fn refresh(&mut self, t: &Tokens, ctx: &egui::Context) {
        self.reading = None;
        self.copies = self.journal.as_deref().map(kept_copies::list).unwrap_or_default();
        let copies = &self.copies;
        self.held.retain(|id, _| copies.iter().any(|copy| copy.id == *id));
        let unread = copies.iter().filter(|copy| !self.held.contains_key(&copy.id));
        let unread: Vec<_> = unread.filter_map(|copy| Some((copy.id.clone(), self.file(copy)?))).collect();
        if !unread.is_empty() {
            self.reading = Reading::start(unread, *t, ctx.clone());
        }
    }

    fn file(&self, copy: &KeptCopy) -> Option<PathBuf> {
        Some(self.journal.as_ref()?.with_file_name(&copy.name))
    }
    fn close(&mut self) {
        self.open = false;
        self.reading = None;
        self.held.clear();
    }
    /// Whether the startup question waits for a copy opening in its place.
    pub(super) fn decides(&self) -> bool {
        self.set_aside.is_some()
    }
}

impl NodeCraftApp {
    pub(in crate::app) fn open_recovery_window(&mut self, ctx: &egui::Context) {
        let t = *self.theme.tokens();
        self.recovery_window.open(&t, ctx);
        ctx.request_repaint();
    }

    /// Draws the window while it is open. Whether it is: the startup question then waits.
    pub(super) fn recovery_window_shown(&mut self, ctx: &egui::Context, t: &Tokens) -> bool {
        self.settle_set_aside();
        if !self.recovery_window.open {
            return false;
        }
        let window = &mut self.recovery_window;
        if let Some(reading) = &window.reading {
            window.held.extend(reading.found.try_iter());
        }
        let why_not_open = (!self.session.file_status().available).then_some("Close this window and reopen NodeCraft first");
        let id = egui::Id::new("nodecraft.recovery.copies");
        let keys = crate::floating::answer_keys(ctx, id, None, crate::floating::Keys::EscapeOnly);
        let mut close = keys.escape;
        let mut asked = None;
        crate::floating::ask(ctx, id, "Recovery copies", t, |ui| {
            controls::note(
                ui,
                t,
                "Unsaved work NodeCraft kept when it ended unexpectedly. Work you recover at startup leaves this list once you save it. Work you open from here stays in it until you delete it.",
            );
            if let Some(error) = &window.error {
                inline_error(ui, t, error);
            }
            if window.copies.is_empty() {
                ui.label("There are no recovery copies.");
            }
            for copy in &window.copies {
                let held = window.held.get(&copy.id);
                if let Some(wanted) = crate::floating::facts(ui, t, |ui| row(ui, copy, held, &mut window.deleting, why_not_open, t)) {
                    asked = Some(wanted);
                }
            }
            crate::floating::answers(ui, t, |ui| close |= controls::button("Close").show(ui, t).clicked());
        });
        if close {
            window.close();
            ctx.request_repaint();
        }
        if let Some(asked) = asked {
            self.recovery_copy_asked(ctx, asked, t);
            ctx.request_repaint();
        }
        true
    }

    fn recovery_copy_asked(&mut self, ctx: &egui::Context, asked: Asked, t: &Tokens) {
        let window = &mut self.recovery_window;
        window.error = None;
        let copy = match &asked {
            Asked::Open(copy) | Asked::Reveal(copy) | Asked::Delete(copy) => copy,
        };
        let Some(path) = window.file(copy) else { return };
        match asked {
            Asked::Reveal(_) => {
                if let Err(error) = crate::app::reveal::in_folder(&path) {
                    window.error = Some(format!("The recovery folder couldn't be opened ({error})."));
                }
            }
            Asked::Open(copy) => {
                let name = match window.held.get(&copy.id) {
                    Some(Ok(held)) => format!("the recovery copy of {}", held.name),
                    _ => "the recovery copy".to_owned(),
                };
                window.close();
                window.set_aside = self.recovery.take().map(|mut offer| {
                    if offer.kept == path {
                        offer.let_go();
                    }
                    (Box::new(offer), path)
                });
                // The copy may take the project's place now, which is what the question holds.
                self.hold_while_asking();
                self.open_kept(crate::app::versions::Kept { command: "recovery.open_copy", params: json!({"id": copy.id}), name }, ctx);
            }
            Asked::Delete(copy) => {
                window.deleting = None;
                let deleted = if self.session.file_status().available {
                    // Deleting a copy changes nothing the question holds.
                    self.session.hold_for_recovery(false);
                    let deleted = self.session.dispatch("recovery.delete", &json!({"id": copy.id, "confirm": true}));
                    self.hold_while_asking();
                    deleted.map(|_| ()).map_err(|error| error.message)
                } else {
                    // Without storage there is no command to ask: with every slot taken, deleting
                    // one here is what lets the next launch keep its work.
                    kept_copies::remove(&path).map_err(|error| error.to_string())
                };
                match deleted {
                    Ok(()) if self.recovery.as_ref().is_some_and(|offer| offer.kept == path) => {
                        self.recovery = None;
                        self.hold_while_asking();
                    }
                    Ok(()) => {}
                    Err(why) => self.recovery_window.error = Some(format!("The copy couldn't be deleted: {why}.")),
                }
                self.recovery_window.refresh(t, ctx);
                if let Some(offer) = &mut self.recovery {
                    offer.count_others();
                }
            }
        }
    }

    /// Once the copy opened in place of the startup question has settled: the question is answered
    /// by it, and what it was about stays; or it didn't open, and the question is asked again, unless
    /// it was about that very copy.
    fn settle_set_aside(&mut self) {
        if !self.recovery_window.decides() || self.files.owns_input() || self.session.file_status().operation.is_some() {
            return;
        }
        let Some((offer, opened)) = self.recovery_window.set_aside.take() else { return };
        if offer.offered_over.as_ref().is_none_or(|lineage| self.session.is_current_document(lineage)) {
            if offer.kept != opened {
                self.ask_again(*offer);
                return;
            }
            // Its media went to let the copy open. It is asked about again at the next start.
            self.hold_while_asking();
            let why = self.notice.clone().unwrap_or_default();
            self.notice = self.notices.warning(format!("{why} The unsaved work stays under File > Copies and backups.").trim());
        } else if offer.kept != opened {
            log::info!("recovery: another copy was opened; {} stays", offer.kept_name());
            let opened = self.notice.as_deref().unwrap_or_default().to_owned();
            self.notice = self.notices.success(format!("{opened} The other unsaved work stays under File > Copies and backups.").trim());
        }
    }
}

/// One copy: what it is, what it holds, and what can be done with it.
fn row(
    ui: &mut egui::Ui,
    copy: &KeptCopy,
    held: Option<&Result<Held, String>>,
    deleting: &mut Option<String>,
    why_not_open: Option<&str>,
    t: &Tokens,
) -> Option<Asked> {
    let date = copy.changed_ms.and_then(crate::app::versions::date).unwrap_or_else(|| "Unknown date".into());
    let size = crate::app::project_storage::amount(copy.bytes);
    let unread = Preview { says: "Preview".into(), ..Default::default() };
    let (name, preview) = match held {
        Some(Ok(held)) => (held.name.as_str(), &held.preview),
        _ => (copy.name.as_str(), &unread),
    };
    let wrapped = |ui: &mut egui::Ui, text: &str| ui.add(egui::Label::new(Role::Hint.text(text, t.text_muted)).wrap());
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = t.space_m;
        preview.show(ui, vec2(t.object_picture * 2.5, t.object_picture * 1.75), t);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = t.space_xs;
            ui.add(egui::Label::new(Role::Name.text(name, t.text)).truncate());
            match held {
                Some(Ok(held)) => {
                    let changes = if held.changes == 1 { "1 unsaved change".to_owned() } else { format!("{} unsaved changes", held.changes) };
                    wrapped(ui, &format!("{date} · {changes}"));
                    wrapped(ui, &format!("{} · {size}", held.preview.says));
                }
                Some(Err(_)) => {
                    wrapped(ui, &format!("{date} · {size}"));
                }
                None => {
                    wrapped(ui, &format!("{date} · {size}"));
                    controls::busy(ui, t, "Reading it…");
                }
            }
        });
    });
    match held {
        Some(Ok(held)) => {
            if held.file.1 {
                inline_error(ui, t, &held.file.0);
            } else {
                wrapped(ui, &held.file.0);
            }
            if let Some(short) = held.short {
                inline_error(ui, t, short);
            }
        }
        Some(Err(why)) => {
            inline_error(ui, t, &format!("This version of NodeCraft can't read it ({why})."));
        }
        None => {}
    }
    let mut asked = None;
    if deleting.as_ref() == Some(&copy.id) {
        wrapped(ui, "Delete this unsaved work for good? This can't be undone.");
        crate::floating::answers(ui, t, |ui| {
            if controls::button("Delete for good").look(Look::DangerFinal).show(ui, t).clicked() {
                asked = Some(Asked::Delete(copy.clone()));
            }
            if controls::button("Keep").look(Look::Quiet).show(ui, t).clicked() {
                *deleting = None;
            }
        });
        return asked;
    }
    controls::entry_buttons(ui, t, |ui| {
        let button = |label: &'static str| controls::button(label).size(Size::Card);
        let named = |what: &str| format!("{what}, {name}, {date}");
        let why_not = why_not_open.or(held.is_some_and(Result::is_err).then_some("This copy can't be read"));
        let open = button("Open as copy").name(&named("Open as copy")).enabled(why_not).show(ui, t);
        if open.on_hover_text("Open it in this window as an unsaved project. The copy stays here, and no project file is changed.").clicked() {
            asked = Some(Asked::Open(copy.clone()));
        }
        if button("Show in folder").name(&named("Show in folder")).show(ui, t).clicked() {
            asked = Some(Asked::Reveal(copy.clone()));
        }
        if button("Delete…").name(&named("Delete")).look(Look::Quiet).show(ui, t).clicked() {
            *deleting = Some(copy.id.clone());
        }
    });
    asked
}

#[cfg(test)]
mod tests;
