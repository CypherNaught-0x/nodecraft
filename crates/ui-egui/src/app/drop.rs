//! Bounded native acquisition is asynchronous; only accepted bytes reach one engine import.
use super::NodeCraftApp;
#[cfg(not(target_arch = "wasm32"))]
use crate::ids;
use crate::theme::Tokens;
use egui::{Pos2, Rect};
#[cfg(not(target_arch = "wasm32"))]
use nodecraft_engine::import::{Incoming, MAX_MEDIA_BYTES, MAX_PROJECT_MEDIA_BYTES};
use nodecraft_graph::Position;
#[cfg(not(target_arch = "wasm32"))]
pub const MAX_DROP_BYTES: usize = MAX_MEDIA_BYTES;
#[cfg(not(target_arch = "wasm32"))]
pub const MAX_DROP_TOTAL_BYTES: usize = MAX_PROJECT_MEDIA_BYTES;
/// Most dropped paths checked for folders: as many as a drop of files reads.
#[cfg(not(target_arch = "wasm32"))]
const MAX_FILES_LOOKED_AT: usize = nodecraft_engine::import::MAX_FILES;
#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
mod probe;
#[cfg(any(test, target_arch = "wasm32"))]
pub(super) mod web;
#[cfg(not(target_arch = "wasm32"))]
struct Pending {
    ticket: native::Ticket,
    probe: Option<probe::Pending>,
    identity: std::sync::Arc<crate::navigation::SessionIdentity>,
    project: nodecraft_types::ProjectId,
    canvas: nodecraft_types::CanvasId,
    revision: u64,
    position: Position,
    step: f32,
}
#[cfg(not(target_arch = "wasm32"))]
impl Pending {
    fn current(&self, app: &mut NodeCraftApp) -> bool {
        self.canvas == app.canvas
            && self.project == app.session.document().id()
            && self.revision == app.session.revision()
            && std::sync::Arc::ptr_eq(&self.identity, &crate::navigation::Geometry::identity(&mut app.session))
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct Acquisition {
    service: Result<native::Service, native::Failure>,
    pending: Option<Pending>,
    rect: Rect,
    pointer_owned: bool,
}
#[cfg(not(target_arch = "wasm32"))]
impl Acquisition {
    pub(super) fn new() -> Self {
        Self { service: native::Service::global(), pending: None, rect: Rect::NOTHING, pointer_owned: false }
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct ClipboardFiles(native::Ticket);

#[cfg(not(target_arch = "wasm32"))]
pub(super) struct ClipboardFileReader(native::Service);
#[cfg(not(target_arch = "wasm32"))]
impl ClipboardFileReader {
    pub(super) fn read(&self, paths: &[std::path::PathBuf]) -> Result<ClipboardFiles, String> {
        self.0.start_paths(paths).map(ClipboardFiles).map_err(|error| error.message().to_owned())
    }
}
impl NodeCraftApp {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn clipboard_file_reader(&self) -> Result<ClipboardFileReader, String> {
        self.drop_acquisition.service.as_ref().map(|service| ClipboardFileReader(service.clone())).map_err(|error| error.message().to_owned())
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn adopt_clipboard_files(&mut self, files: ClipboardFiles, target: super::paste_media::Target) {
        if !target.current(self) {
            self.notice = self.notices.warning("The document changed while reading the clipboard; nothing was added. Paste again.");
            return;
        }
        if self.drop_acquisition.pending.is_some() || self.drop_pointer_owned() {
            self.notice = self.notices.warning("File reading is already in progress; paste again after it finishes.");
            return;
        }
        self.drop_acquisition.pending = Some(Pending {
            ticket: files.0,
            probe: None,
            identity: target.identity,
            project: target.project,
            canvas: target.canvas,
            revision: target.revision,
            position: target.position,
            step: target.step,
        });
        self.notice = Some("Reading copied files…".into());
    }
    pub(super) fn drop_pointer_owned(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.drop_acquisition.pointer_owned
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn import_drop(&mut self, batch: native::Batch, pending: &Pending, movies: &[nodecraft_engine::import::ProbedMovie]) {
        if !pending.current(self) || batch.check().is_err() {
            self.notice = self.notices.warning("The pending drop no longer belongs to this document; nothing was added.");
            return;
        }
        let mut incoming = Vec::new();
        let mut new_ids = Vec::new();
        if incoming.try_reserve_exact(batch.files.len()).is_err() || new_ids.try_reserve_exact(batch.files.len()).is_err() {
            self.notice = self.notices.error(native::Failure::Allocation.message());
            return;
        }
        for (index, file) in batch.files.iter().enumerate() {
            let fresh =
                ids::node_id(self.session.document(), ("drop", self.session.revision(), index, pending.position.x.to_bits(), pending.position.y.to_bits()))
                    .filter(|id| !new_ids.contains(id));
            let Some(id) = fresh else {
                self.notice = self.notices.error("Couldn't make IDs for the new cards; try again.");
                return;
            };
            new_ids.push(id);
            incoming.push(Incoming { name: &file.name, bytes: &file.bytes });
        }
        if !pending.current(self) || batch.check().is_err() {
            self.notice = self.notices.warning("The pending drop expired or changed document; nothing was added.");
            return;
        }
        let t = self.theme.tokens();
        let heights = self.card_heights();
        match nodecraft_engine::import::import_files_positioned(
            &mut self.session,
            pending.canvas,
            pending.position,
            pending.step,
            &incoming,
            &new_ids,
            movies,
            &|node, kinds| Self::creation_position(node, kinds, heights, t),
        ) {
            Ok(imported) => {
                if !imported.nodes.is_empty() {
                    self.selection.replace(imported.nodes.iter().copied().collect());
                }
                // Only files left out are told: a partial drop is a warning.
                self.notice = batch.skipped.notice(&imported).and_then(|notice| self.notices.warning(notice));
                self.offer_rebuilds(imported.offers, imported.unoffered, pending.position);
            }
            Err(e) => self.notice = self.notices.error(e.message),
        }
        // The raw payload and occupied process slot end only after synchronous import returns.
    }
    /// Poll before canvas input; no backend or filesystem call executes here.
    pub(super) fn poll_drop(&mut self, ui: &mut egui::Ui, t: &Tokens) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = t;
            self.poll_web_drop(ui.ctx());
            if self.web_drop.is_some() {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
            }
            false
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Native tests drive the browser drop's import (#319).
            #[cfg(test)]
            self.poll_web_drop(ui.ctx());
            if self.drop_acquisition.pending.is_none() && !self.drop_acquisition.pointer_owned {
                self.drop_acquisition.rect = Rect::NOTHING;
            }
            let other_owner = self.drag.is_some()
                || self.wiring.is_some()
                || self.reordering.is_some()
                || self.keys.open
                || self.marquee.is_some()
                || self.navigation.pointer_owned
                || self.palette.is_some()
                || self.turn_into.is_some()
                || egui::Popup::is_any_open(ui.ctx())
                || crate::canvas::text_input_focused(ui.ctx());
            if !ui.input(|i| i.pointer.primary_down() || i.pointer.any_released()) {
                self.drop_acquisition.pointer_owned = false;
            }
            if self.drop_acquisition.pending.is_some() {
                let shown = super::shell::notice_place::above(ui.ctx(), ui.id().with("pending_drop"), t, |ui, width| {
                    crate::theme::bar_frame(t)
                        .inner_margin(egui::Vec2::splat(t.space_m))
                        .show(ui, |ui| {
                            ui.set_max_width(width);
                            ui.label(crate::type_roles::Role::Name.text("Reading files…", t.text));
                            let why_not = other_owner.then_some("Finish the text edit, menu or gesture first");
                            let button = crate::controls::button("Cancel file reading").size(crate::controls::Size::Card).enabled(why_not).show(ui, t);
                            // egui can report a click from the previous pointer position
                            // when release precedes PointerMoved in this input frame.
                            // Refuse ambiguous bursts and any actual outside release.
                            let release_inside = ui.input(|i| {
                                i.events.len() <= 64
                                    && i.events.iter().all(|event| {
                                        !matches!(event,
                                        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, .. }
                                            if !button.rect.contains(*pos))
                                    })
                            });
                            let cancel = button.clicked() && release_inside;
                            if let Some(notice) = &self.notice {
                                ui.add(egui::Label::new(crate::type_roles::Role::Hint.text(notice, t.text_muted)).wrap());
                            }
                            cancel
                        })
                        .inner
                });
                self.drop_acquisition.rect = shown.response.rect;
                if shown.inner {
                    self.drop_acquisition.pending = None;
                    self.notice = Some(native::Failure::Cancelled.message().into());
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
            }
            let rect = self.drop_acquisition.rect;
            if !other_owner
                && ui.input(|i| {
                    i.events.iter().any(|event| {
                        matches!(event,
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, .. } if rect.contains(*pos))
                    })
                })
            {
                self.drop_acquisition.pointer_owned = true;
            }
            if let Some(mut pending) = self.drop_acquisition.pending.take() {
                if !pending.current(self) {
                    self.notice = self.notices.warning("The document changed while reading files; nothing was added. Drop them again.");
                } else if self.drop_acquisition.pointer_owned {
                    // A press belongs to this control through release. Do not remove Cancel
                    // underneath a held gesture just because the worker became ready.
                    match pending.ticket.check() {
                        Ok(()) => self.drop_acquisition.pending = Some(pending),
                        Err(e) => self.notify(e.kind(), e.message()),
                    }
                } else {
                    let failed = if pending.probe.is_none() {
                        match pending.ticket.poll() {
                            native::Poll::Pending => false,
                            native::Poll::Failed(e) => {
                                self.notify(e.kind(), e.message());
                                true
                            }
                            native::Poll::Ready(batch) => {
                                pending.probe = Some(probe::Pending::new(batch));
                                false
                            }
                        }
                    } else {
                        false
                    };
                    if !failed {
                        let finished = pending.probe.as_mut().is_some_and(|probe| probe.poll(&mut self.videos, ui.ctx()));
                        if finished {
                            if let Some(probe) = pending.probe.take() {
                                self.import_drop(probe.batch, &pending, &probe.movies);
                            }
                        } else {
                            self.drop_acquisition.pending = Some(pending);
                        }
                    }
                }
            }
            if self.drop_acquisition.pending.is_none() && !self.drop_acquisition.pointer_owned {
                self.drop_acquisition.rect = Rect::NOTHING;
            }
            self.drop_acquisition.pointer_owned
                || (self.drop_acquisition.pending.is_some()
                    && ui.input(|i| !i.pointer.primary_down() && i.pointer.hover_pos().is_some_and(|p| rect.contains(p))))
        }
    }
    pub(super) fn drop_pending(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.drop_acquisition.pending.is_some()
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.web_drop.is_some()
        }
    }
    pub(super) fn drop_files(&mut self, ui: &egui::Ui, viewport: Rect, t: &Tokens) {
        // Out of egui first, as what is dropped is.
        let hovered = ui.input(|i| i.raw.hovered_files.clone());
        if !hovered.is_empty() {
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, ui.id().with("drop_hint")));
            painter.rect_filled(viewport, 0.0, t.marquee_fill);
            // On a sheet (#163) dropped files are sources to wire into rows; only a table is rows (#1251).
            let hint = match self.files_refused() {
                Some(why) => why,
                None if self.on_sheet() && super::sheet_view::import::hovers(&hovered) => "Drop to add its rows".into(),
                None if self.on_sheet() => "Drop to add as sources for the rows' references".into(),
                None => "Drop to add as cards".into(),
            };
            let words = painter.layout(hint, egui::FontId::proportional(t.heading_size), t.text, (viewport.width() - t.space_l * 2.0).max(1.0));
            painter.galley(viewport.center() - words.size() / 2.0, words, t.text);
        }
        // Out of egui first: its input stays locked in there, and what is done with them takes other locks.
        let dropped = ui.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() {
            return;
        }
        if let Some(why) = self.files_refused() {
            self.notice = self.notices.warning(why);
            return;
        }
        if self.comments.drag.is_some() || self.comments.gesture_cancelled {
            self.notice = self.notices.warning("Finish moving the discussion pin before dropping files.");
            return;
        }
        #[cfg(target_arch = "wasm32")]
        {
            let at = ui.input(|i| i.pointer.hover_pos()).filter(|p| viewport.contains(*p)).unwrap_or(viewport.center());
            let world = self.view.to_world(viewport.min, at);
            let position = Position { x: world.x, y: world.y };
            let files: Vec<_> = dropped.iter().map(|file| (web::name(file.path()), file.web_file().cloned())).collect();
            if self.take_table(ui.ctx(), &files) {
                return;
            }
            self.start_web_drop(ui.ctx(), files, position, step(t));
            ui.ctx().request_repaint();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.drop_pointer_owned() {
                self.notice = self.notices.warning("Drop onto the canvas after releasing the file-reading control.");
                return;
            }
            // A dropped folder becomes a Folder card, or refills the one it is dropped on.
            let at: Pos2 = ui.input(|i| i.pointer.hover_pos()).filter(|p| viewport.contains(*p)).unwrap_or(viewport.center());
            let world = self.view.to_world(viewport.min, at);
            let paths: Vec<std::path::PathBuf> = dropped.iter().take(MAX_FILES_LOOKED_AT).map(|f| f.path().to_path_buf()).collect();
            if self.take_table(ui.ctx(), &paths) {
                return;
            }
            let position = crate::card::position(world - egui::Vec2::new(t.card_width, t.card_min_height) * 0.5, t);
            if self.drop_folders(&paths, world, position) {
                ui.ctx().request_repaint();
                return;
            }
            let ticket = match &self.drop_acquisition.service {
                Ok(service) => service.start(&dropped),
                Err(e) => Err(*e),
            };
            if !self.await_files(ticket, world, t) {
                return;
            }
            self.notice = None;
            ui.ctx().request_repaint();
        }
    }
    /// Imports what `ticket` reads once it is read, the first file's card centred on `world`; whether it
    /// is being read.
    #[cfg(not(target_arch = "wasm32"))]
    fn await_files(&mut self, ticket: Result<native::Ticket, native::Failure>, world: Pos2, t: &Tokens) -> bool {
        let ticket = match ticket {
            Ok(ticket) => ticket,
            Err(e) => {
                self.notify(e.kind(), e.message());
                return false;
            }
        };
        let identity = crate::navigation::Geometry::identity(&mut self.session);
        self.drop_acquisition.pending = Some(Pending {
            ticket,
            probe: None,
            identity,
            project: self.session.document().id(),
            canvas: self.canvas,
            revision: self.session.revision(),
            position: Position { x: world.x, y: world.y },
            step: step(t),
        });
        true
    }
    /// Puts files a person chose where they would go had they been dropped in the middle of `viewport`,
    /// side by side round it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn add_files(&mut self, ctx: &egui::Context, paths: Vec<std::path::PathBuf>, viewport: Rect, t: &Tokens) {
        if self.drop_acquisition.pending.is_some() || self.drop_pointer_owned() {
            self.notice = self.notices.warning("File reading is already in progress; open the files again after it finishes.");
            return;
        }
        let world = self.row_round_the_middle(paths.len(), viewport, t);
        let ticket = match &self.drop_acquisition.service {
            Ok(service) => service.start_paths(&paths),
            Err(e) => Err(*e),
        };
        if self.await_files(ticket, world, t) {
            self.notice = None;
            ctx.request_repaint();
        }
    }
    #[cfg(target_arch = "wasm32")]
    pub(super) fn add_files(&mut self, ctx: &egui::Context, files: Vec<web_sys::File>, viewport: Rect, t: &Tokens) {
        let world = self.row_round_the_middle(files.len(), viewport, t);
        let files = files.into_iter().map(|file| (web::name(std::path::Path::new(&file.name())), Some(file))).collect();
        self.start_web_drop(ctx, files, Position { x: world.x, y: world.y }, step(t));
        ctx.request_repaint();
    }
    /// Where the first of `count` cards side by side goes, for all of them to stand round the middle of
    /// `viewport`; for more than fit, the first is still in sight.
    fn row_round_the_middle(&self, count: usize, viewport: Rect, t: &Tokens) -> Pos2 {
        let [middle, corner] = [viewport.center(), self.clear_of_the_frame(viewport, t).min].map(|at| self.view.to_world(self.viewport.min, at));
        let back = count.clamp(1, 32).saturating_sub(1) as f32 * step(t) / 2.0;
        let first = corner.x + t.card_width / 2.0 + t.space_xl;
        Pos2::new((middle.x - back).max(first.min(middle.x)), middle.y)
    }
}
/// From one card of several files to the next.
fn step(t: &Tokens) -> f32 {
    t.card_width + t.card_padding * 4.0
}
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests;
