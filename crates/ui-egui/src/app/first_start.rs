//! What an empty canvas asks, right after the first start and any time later (#1231): what are we
//! making? A line for it that puts a card with those words on the canvas, a way to open files, the
//! templates, and that nothing runs before a price is confirmed.
//!
//! It is view state, drawn by the shell only, like the rest of the guidance ([`super::empty_canvas`]).
//! Nothing here runs anything: a card is put down as the quick-add palette would, and files go the way
//! dropped ones do.
use super::*;
use crate::controls::{self, Look, Size, StartRow, Tile};
use crate::icons::Icon;
use crate::type_roles::Role;
use nodecraft_engine::session::DocumentLineage;
use nodecraft_nodes::generation;
use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};

const QUESTION: &str = "What are we making?";
const PUT: &str = "Put on the canvas";
/// Said wherever the question is, however little room there is.
pub(super) const NOTHING_RUNS: &str = "Nothing runs until you confirm a price.";
/// Between the lines of the question.
const QUESTION_LINE: f32 = 26.0;
/// The least the whole of it takes across; with less, or too little height, the ways in are short.
const LEAST_WIDTH: f32 = 300.0;
/// As many characters as a card's prompt always has room for, whatever they are.
const PROMPT_CHARS: usize = generation::MAX_PROMPT_BYTES / 4;

/// What the card that is put on the canvas makes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Make {
    #[default]
    Image,
    Video,
    Audio,
}

impl Make {
    const ALL: [(Self, &'static str); 3] = [(Self::Image, "Image"), (Self::Video, "Video"), (Self::Audio, "Audio")];

    fn kind(self) -> &'static str {
        match self {
            Self::Image => generation::KIND,
            Self::Video => generation::VIDEO_KIND,
            Self::Audio => generation::AUDIO_KIND,
        }
    }

    /// What the empty line stands for.
    fn describe(self) -> &'static str {
        match self {
            Self::Image => "Describe a picture",
            Self::Video => "Describe a clip",
            Self::Audio => "Describe a sound",
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
type Picked = std::path::PathBuf;
#[cfg(target_arch = "wasm32")]
type Picked = web_sys::File;
type Choosing = Pin<Box<dyn Future<Output = Vec<Picked>>>>;

#[derive(Default)]
pub(super) struct FirstStart {
    pub(super) prompt: String,
    pub(super) make: Make,
    /// The line it is described in.
    field: Option<egui::Id>,
    /// The files being chosen, and the project they are for.
    choosing: Option<(DocumentLineage, Choosing)>,
    /// What a test's picker answers.
    #[cfg(test)]
    pub(super) answer: Vec<Picked>,
}

/// Draws the shell again when something it waits for is there.
pub(super) struct Repaint(pub(super) egui::Context);
impl Wake for Repaint {
    fn wake(self: Arc<Self>) {
        crate::wake::wake(&self.0);
    }
    fn wake_by_ref(self: &Arc<Self>) {
        crate::wake::wake(&self.0);
    }
}

/// What was pressed.
enum Way {
    Put,
    Files,
    Template,
}

/// How it is laid out where it stands.
struct Fit {
    width: f32,
    /// What is made is chosen in the row of the question, or in one of its own.
    beside: bool,
    /// Too little room for all of it: the question in one line, the ways in as two buttons.
    small: bool,
}

impl Fit {
    fn of(ui: &egui::Ui, free: Rect, t: &Tokens) -> Self {
        let width = (free.width() - t.space_s * 2.0).clamp(1.0, t.dialog_width);
        let choice = controls::segmented_width(ui, t, &Make::ALL);
        let question = ui.painter().layout_job(egui::text::LayoutJob::single_section(QUESTION.to_owned(), question(t.text, t))).size().x;
        let beside = question + t.space_m + choice <= width;
        let own_row = if beside { 0.0 } else { t.control_height + t.space_s };
        let height = t.control_height + t.space_m + own_row + t.bar_height + t.space_s + t.object_row_low + t.space_m + Role::Hint.line_height();
        Self { width, beside, small: width < LEAST_WIDTH || height > free.height() }
    }

    /// How low it gets when it is small, in one line each.
    fn least_height(t: &Tokens) -> f32 {
        t.control_height * 2.0 + t.space_xs * 2.0 + t.space_s + t.card_row_height + Role::Hint.line_height()
    }
}

/// The one text of the interface that is larger than a title.
fn question(color: egui::Color32, t: &Tokens) -> egui::text::TextFormat {
    let mut format = Role::Title.weight(600.0).format(color);
    format.font_id.size = t.heading_size;
    format.line_height = Some(QUESTION_LINE);
    format
}

impl NodeCraftApp {
    /// The question in the middle of an empty canvas.
    pub(super) fn first_start(&mut self, ctx: &egui::Context, viewport: Rect, blocked: bool, t: &Tokens) {
        let frame = self.shell_frame();
        if frame.dock.is_some() && !frame.beside {
            // A panel has the whole canvas.
            return;
        }
        // It makes way for what lies on it, but never from under someone who is typing in it.
        let field = self.first_start.field;
        let typing = ctx.memory(|memory| field.is_some() && memory.focused() == field);
        let mut free = self.clear_of_the_frame(viewport, t);
        if let Some(top) = shell::notice_place::top(ctx).filter(|top| *top < free.bottom()) {
            // It stands above what there is to say, and makes way where that leaves no room.
            if top - free.top() >= Fit::least_height(t) {
                free.set_bottom(top);
            } else if !typing {
                return;
            }
        }
        let id = egui::Id::new("nodecraft.empty_canvas");
        let size = super::empty_canvas::size_of(ctx, id);
        // In the middle of the window, unless a panel or a bar is there.
        let middle = Rect::from_center_size(viewport.center(), size);
        let place = if free.contains_rect(middle) { middle } else { Rect::from_center_size(free.center(), size) };
        if !typing && crate::floating::reaches(ctx, place.shrink(1.0), true) {
            return;
        }
        let mut start = std::mem::take(&mut self.first_start);
        let mut way = None;
        egui::Area::new(id).order(egui::Order::Background).fixed_pos(super::empty_canvas::kept_in(free, place)).constrain(false).interactable(!blocked).show(
            ctx,
            |ui| {
                let fit = Fit::of(ui, free, t);
                // The canvas' dots end a little before the words, which takes no room of its own.
                let round = t.space_s as i8;
                egui::Frame::NONE.fill(t.canvas_bg).inner_margin(round).outer_margin(-round).show(ui, |ui| {
                    ui.set_width(fit.width);
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    way = start.show(ui, &fit, t);
                });
            },
        );
        self.first_start = start;
        match way {
            Some(Way::Put) => self.put_prompt(free),
            Some(Way::Files) => self.choose_files(),
            Some(Way::Template) => self.show_templates(),
            None => {}
        }
    }

    /// Puts a card with what was typed in the middle of the canvas, as one step to undo.
    fn put_prompt(&mut self, free: Rect) {
        let t = self.theme.tokens();
        let kind = self.first_start.make.kind();
        let prompt = self.first_start.prompt.trim().to_owned();
        let world = self.view.to_world(self.viewport.min, free.center());
        let zero = nodecraft_graph::Position { x: 0.0, y: 0.0 };
        let made = ids::node_id(self.session.document(), ("first_start", kind, self.session.revision(), world.x.to_bits(), world.y.to_bits()))
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "Couldn't make an ID for the new card; try again."))
            .and_then(|id| {
                let size = self.creation_size(kind, id, zero, None, t)?;
                let mut node = nodecraft_engine::create_cmds::instance(self.session.kinds(), kind, id)?;
                node.pos = card::position(world - size * 0.5, t);
                if !prompt.is_empty() {
                    node.params.insert(generation::PROMPT.into(), Value::Text(prompt));
                }
                self.session.dispatch("node.add", &json!({"canvas": self.canvas, "node": node})).map(|_| id)
            });
        match made {
            Ok(id) => {
                self.notice = None;
                self.first_start.prompt.clear();
                self.selection.only(id);
                self.show_to_run(id, t);
            }
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }

    /// Shows the card that was just put down as far as the button that runs it: smaller where the canvas is
    /// too low for it, or from its foot up where it would be too small to read.
    fn show_to_run(&mut self, id: NodeId, t: &Tokens) {
        self.bring_into_view(&[id]);
        let area = self.usable_canvas(t);
        let Some(card) = self.navigation.geometry.rects.get(&id).copied() else { return };
        let shown = self.view.rect_to_screen(self.viewport.min, card);
        if !canvas::valid_rect(area) || !canvas::valid_rect(shown) || shown.bottom() <= area.bottom() {
            return;
        }
        if (area.size() / card.size()).min_elem() >= card::BODY_MIN_ZOOM {
            self.view.fit(self.viewport.min, area, card, 0.0);
        } else {
            // The button is at the card's right end, which may be past the edge too.
            self.view.pan_by(Vec2::new((area.right() - shown.right()).min(0.0), area.bottom() - shown.bottom()));
        }
        self.centred = true;
    }

    /// Opens the system's picker for files of any kind.
    fn choose_files(&mut self) {
        // Asked twice, the picker that is open already answers. A browser may never say that one was
        // cancelled, so there the new one takes its place.
        if cfg!(not(target_arch = "wasm32")) && self.first_start.choosing.is_some() {
            return;
        }
        let project = self.session.document_lineage();
        #[cfg(test)]
        {
            let answer = std::mem::take(&mut self.first_start.answer);
            self.first_start.choosing = Some((project, Box::pin(std::future::ready(answer))));
        }
        #[cfg(all(not(test), not(target_arch = "wasm32")))]
        {
            // Built on the UI thread: AppKit finds its window here.
            match std::panic::catch_unwind(|| rfd::AsyncFileDialog::new().set_title("Open files").pick_files()) {
                Ok(picked) => {
                    let files = async move { picked.await.unwrap_or_default().iter().map(|file| file.path().to_path_buf()).collect() };
                    self.first_start.choosing = Some((project, Box::pin(files)));
                }
                Err(_) => self.notice = self.notices.error("The file picker could not be opened. Drop the files on the canvas instead."),
            }
        }
        #[cfg(all(not(test), target_arch = "wasm32"))]
        {
            self.first_start.choosing = Some((project, Box::pin(super::web_files::pick_files())));
        }
    }

    /// Takes the files once they are chosen, whichever canvas of the project is open by then: they go
    /// where they would had they been dropped in its middle.
    pub(super) fn poll_chosen_files(&mut self, ctx: &egui::Context, viewport: Rect, t: &Tokens) {
        let Some((project, mut choosing)) = self.first_start.choosing.take() else { return };
        let waker = Waker::from(Arc::new(Repaint(ctx.clone())));
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| choosing.as_mut().poll(&mut Context::from_waker(&waker)))) {
            Ok(Poll::Pending) => self.first_start.choosing = Some((project, choosing)),
            Ok(Poll::Ready(files)) if files.is_empty() => {}
            Ok(Poll::Ready(_)) if !self.session.is_current_document(&project) => {
                self.notice = self.notices.warning("Another project was opened while the file picker was open, so nothing was added. Choose the files again.");
            }
            Ok(Poll::Ready(files)) => {
                // A project is opened, not put on the canvas; it asks about unsaved changes itself.
                #[cfg(not(target_arch = "wasm32"))]
                if let [file] = files.as_slice()
                    && file.extension().is_some_and(|end| end.eq_ignore_ascii_case("ncraft"))
                {
                    if !self.open_picked(file, ctx) {
                        self.first_start.choosing = Some((project, Box::pin(std::future::ready(files))));
                    }
                    return;
                }
                #[cfg(target_arch = "wasm32")]
                let named = &files.iter().map(|file| (file.name(), Some(file.clone()))).collect::<Vec<_>>();
                #[cfg(not(target_arch = "wasm32"))]
                let named = &files;
                match self.files_refused() {
                    Some(why) => self.notice = self.notices.warning(why),
                    // On a sheet a table is rows.
                    None if self.take_table(ctx, named) => {}
                    None => self.add_files(ctx, files, viewport, t),
                }
            }
            Err(_) => self.notice = self.notices.error("The file picker failed; nothing was added."),
        }
    }
}

impl FirstStart {
    fn show(&mut self, ui: &mut egui::Ui, fit: &Fit, t: &Tokens) -> Option<Way> {
        let mut way = None;
        let words =
            egui::text::LayoutJob::single_section(QUESTION.to_owned(), if fit.small { Role::Name.weight(600.0).format(t.text) } else { question(t.text, t) });
        let asked = if fit.small {
            ui.label(words)
        } else {
            let row = Vec2::new(fit.width, t.control_height);
            let asked = ui.allocate_ui_with_layout(row, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let asked = ui.label(words);
                if fit.beside {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.choice(ui, t));
                }
                asked
            });
            if !fit.beside {
                ui.add_space(t.space_s);
                self.choice(ui, t);
            }
            asked.inner
        };
        ui.add_space(if fit.small { t.space_xs } else { t.space_m });
        if self.line(ui, fit, asked.id, t) {
            way = Some(Way::Put);
        }
        ui.add_space(t.space_s);
        let ways = [
            (Way::Files, Icon::Open, "Open files", "Or drop them here", if cfg!(target_arch = "wasm32") { FILES } else { FILES_OR_PROJECT }),
            (Way::Template, Icon::Technique, "Use a template", "Free to look at", "Place a saved Technique or a starter template"),
        ];
        let half = ((fit.width - t.space_s) / 2.0).max(1.0);
        // As buttons, what is left beside their words is shared.
        let short = |name: &'static str| controls::button(name).size(Size::Card);
        let spare = ways.iter().fold(fit.width - t.space_s, |left, (_, _, name, ..)| left - short(name).width(ui, t)) / 2.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = t.space_s;
            for (to, icon, name, hint, about) in ways {
                let pressed = if fit.small {
                    let width = short(name).width(ui, t) + spare.max(0.0);
                    short(name).at_least(width).show(ui, t)
                } else {
                    StartRow { tile: Tile::Kind(icon, t.text_muted), name, hint }.show(ui, t, half)
                };
                if pressed.on_hover_text(about).clicked() {
                    way = Some(to);
                }
            }
        });
        ui.add_space(if fit.small { t.space_xs } else { t.space_m });
        ui.add(egui::Label::new(Role::Hint.text(NOTHING_RUNS, t.text_muted)).wrap());
        way
    }

    fn choice(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        controls::segmented(ui, t, "What the card makes", &mut self.make, &Make::ALL);
    }

    /// The line to describe it in and, inside it at the right, what puts it on the canvas. Enter does
    /// the same once something is typed.
    fn line(&mut self, ui: &mut egui::Ui, fit: &Fit, asked: egui::Id, t: &Tokens) -> bool {
        let height = if fit.small { t.control_height } else { t.bar_height };
        let (rect, _) = ui.allocate_exact_size(Vec2::new(fit.width, height), Sense::hover());
        let id = ui.id().with("prompt");
        self.field = Some(id);
        let near = ui.ctx().read_response(id).is_some_and(|field| field.hovered());
        let typing = ui.memory(|memory| memory.has_focus(id));
        let edge = match (typing, near) {
            (true, _) => egui::Stroke::new(t.selection_ring, t.accent),
            (false, true) => egui::Stroke::new(t.stroke_hairline, t.text_muted),
            (false, false) => egui::Stroke::new(t.stroke_hairline, t.control_stroke),
        };
        let radius = if fit.small { t.control_radius } else { t.panel_radius };
        ui.painter().rect(rect, radius, t.prompt_fill, edge, egui::StrokeKind::Inside);
        let put = controls::button(PUT).look(Look::Primary).size(Size::Card);
        let within = (height - t.card_row_height) / 2.0;
        // Where the words would leave no room to type, the button is an icon. The plus is the rail's, which
        // stands near it then and does something else.
        let words = put.width(ui, t);
        let brief = rect.width() - words < t.field_min_width;
        let side = if brief { t.min_target } else { t.card_row_height };
        let within = if brief { (height - side) / 2.0 } else { within };
        let across = if brief { side } else { words };
        let button = Rect::from_min_max(Pos2::new(rect.right() - within - across, rect.top() + within), rect.max - Vec2::splat(within));
        let field = Rect::from_min_max(rect.min, Pos2::new(button.left(), rect.bottom()));
        let role = Role::Body;
        let edit = egui::TextEdit::singleline(&mut self.prompt)
            .id(id)
            .hint_text(role.text(self.make.describe(), t.text_muted))
            .font(role.format(t.text).font_id)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(if fit.small { 8 } else { 14 }, 0)))
            .vertical_align(egui::Align::Center)
            .char_limit(PROMPT_CHARS);
        let edit = ui.put(field, edit).labelled_by(asked);
        let entered = edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) && !self.prompt.trim().is_empty();
        let mut place = ui.new_child(egui::UiBuilder::new().id_salt("put").max_rect(button));
        let pressed =
            if brief { controls::tool(&mut place, t, Icon::Check, PUT, side, true, false, false).on_hover_text(PUT) } else { put.show(&mut place, t) };
        pressed.clicked() || entered
    }
}

const FILES: &str = "Put pictures, clips, sound, text or documents on the canvas";
const FILES_OR_PROJECT: &str = "Put pictures, clips, sound, text or documents on the canvas, or open a NodeCraft project";

#[cfg(test)]
mod tests;
