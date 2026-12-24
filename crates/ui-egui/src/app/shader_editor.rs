//! The shader editor (#90): a window over a custom shader card where its WGSL and declared
//! parameters are edited, checked as they are typed, and stored with `node.shader_set`. A text
//! model can write or fix the shader: `shader.write` adds a request card, which is quoted and run
//! like any other, and once it has an answer `shader.apply` stores it, or says why not, so the
//! model can be asked to fix that too. A stored shader can be saved to the shader library as the
//! next version of a name (`shader.save`, then `shader.update` records it on the card), and a card
//! from the library can be moved to a newer version.
//!
//! What is typed is never dropped without being asked: closing the window, opening another card's
//! shader or another canvas puts the unapplied draft aside, and opening the card's shader again
//! brings it back. A draft nobody changed isn't kept: it follows its card. A model's answer doesn't
//! replace a draft changed since it was asked for.
use super::NodeCraftApp;
use super::generate::RunKind;
use super::notices::{NoticeKind, Target};
use crate::controls::{self, Look, note, number_row, section_head, standing};
use crate::icons::Icon;
use crate::ids;
use crate::stock::StockUi as _;
use crate::theme::Tokens;
use crate::type_roles::Role;
use nodecraft_engine::shader_assist_cmds::{MAX_ERROR_BYTES, MAX_REQUEST_BYTES, answer, parse_reply};
use nodecraft_engine::shader_library::{MAX_NAME_CHARS, valid_name};
use nodecraft_gpu::shader::{MAX_PARAMS, MAX_SOURCE, ShaderParam, ShaderSpec, validate};
use nodecraft_nodes::shader::{Pin, StoredParam, StoredShader, pinned, stored};
use nodecraft_types::{CanvasId, GenerationId, NodeId, ProjectId};
use serde_json::json;
use std::collections::BTreeMap;

/// Editors put aside with a draft their card doesn't have yet, by card. The project is part of the
/// key so one project's drafts never show on another's cards.
pub(super) type ShaderDrafts = BTreeMap<(ProjectId, CanvasId, NodeId), ShaderEditor>;

/// The shader library's names and latest versions as listed, or why it couldn't be read; `None`
/// where there is no shader library.
pub(super) type ShaderListing = Option<Result<Vec<(String, u32)>, String>>;

pub(super) struct ShaderEditor {
    /// The project the card is in: another surface can open a different one while this is open.
    project: ProjectId,
    canvas: CanvasId,
    pub(super) node: NodeId,
    /// The shader as edited, not yet stored.
    pub(super) draft: StoredShader,
    /// The card's own shader, as last seen.
    base: StoredShader,
    /// The draft's check: `Err` holds the compiler's message. `None` until checked.
    check: Option<Result<(), String>>,
    /// What to ask a model for.
    pub(super) request: String,
    /// A request card waiting for its answer, and the answer it had when asked.
    pub(super) pending: Option<(NodeId, Option<GenerationId>)>,
    /// The draft as it was when the pending request was made; `None` when its answer must not be
    /// used on its own.
    asked: Option<StoredShader>,
    /// A request card whose answer came after the draft was changed or while the editor was closed:
    /// used only when chosen.
    pub(super) offered: Option<NodeId>,
    /// Why a model's answer was refused, for a fix request to carry when the draft itself checks.
    pub(super) refusal: Option<String>,
    /// Why the last store or request failed.
    pub(super) error: Option<String>,
    /// The name to save the shader to the library as.
    pub(super) save_as: String,
    /// The library's shaders and their latest versions, as listed when the editor opened or
    /// last saved.
    library: ShaderListing,
    /// What the last save did.
    pub(super) saved: Option<String>,
}

impl ShaderEditor {
    fn new((project, canvas, node): (ProjectId, CanvasId, NodeId), shader: StoredShader, from: Option<&Pin>, library: ShaderListing) -> Self {
        let save_as = from.map(|pin| pin.name.clone()).unwrap_or_default();
        let mut editor = Self {
            project,
            canvas,
            node,
            base: shader.clone(),
            draft: shader,
            check: None,
            request: String::new(),
            pending: None,
            asked: None,
            offered: None,
            refusal: None,
            error: None,
            save_as,
            library,
            saved: None,
        };
        editor.recheck();
        editor
    }

    /// Whether the draft has something its card, as last seen, doesn't.
    fn changed(&self) -> bool {
        self.draft != self.base
    }

    /// Takes note of the card's shader. A draft nobody changed becomes it.
    fn follow(&mut self, on_card: StoredShader) {
        if on_card == self.base {
            return;
        }
        if !self.changed() {
            self.draft = on_card.clone();
            self.recheck();
        }
        self.base = on_card;
    }

    pub(super) fn recheck(&mut self) {
        let spec = ShaderSpec {
            source: self.draft.source.clone(),
            params: self
                .draft
                .params
                .iter()
                .map(|p| ShaderParam { name: p.name.clone(), label: p.label.clone(), min: p.min as f32, max: p.max as f32, default: p.default as f32 })
                .collect(),
        };
        self.check = Some(validate(&spec).map(|_| ()).map_err(|e| e.0));
    }

    /// What a fix request carries: the compiler's message for the draft, else why the model's
    /// last answer was refused. Cut to the request's limit.
    pub(super) fn message(&self) -> Option<String> {
        match &self.check {
            Some(Err(message)) => Some(clip(message, MAX_ERROR_BYTES)),
            _ => self.refusal.as_ref().map(|message| clip(message, MAX_ERROR_BYTES)),
        }
    }
}

/// `text` cut at a char boundary to at most `limit` bytes.
fn clip(text: &str, limit: usize) -> String {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or_default().to_owned()
}

/// What the window asked for, applied after it is drawn.
enum Action {
    Store,
    Revert,
    Write {
        fix: bool,
    },
    /// Save the card's shader to the library under the typed name.
    Save,
    /// Give the card the latest version of the library shader it came from.
    Update,
    /// Use the answer that came after the draft was changed, or leave the draft as it is.
    Answer(bool),
}

impl NodeCraftApp {
    /// Opens the editor on `node`, with what was put aside for it if there is anything.
    pub(super) fn open_shader_editor(&mut self, node: NodeId) {
        self.put_shader_aside();
        // Until the editor is open, what was kept stays kept: the card may be missing for now.
        if !self.open_stored_shader(node) {
            return;
        }
        let Some(kept) = self.shader_drafts.remove(&(self.session.document().id(), self.canvas, node)) else { return };
        let Some(editor) = &mut self.shader_editor else { return };
        if kept.changed() {
            let (library, base) = (std::mem::take(&mut editor.library), editor.base.clone());
            *editor = ShaderEditor { library, base, ..kept };
        } else {
            // Only what was asked of a model: the card may have another shader by now.
            editor.request = kept.request;
            editor.pending = kept.pending;
            editor.asked = kept.asked;
            editor.offered = kept.offered;
        }
        // An answer that came meanwhile is offered, not used: the person had moved on.
        if self.new_answer().is_some()
            && let Some(editor) = &mut self.shader_editor
        {
            editor.asked = None;
        }
    }

    /// Closes the editor, keeping what it has that its card doesn't.
    pub(super) fn put_shader_aside(&mut self) {
        let Some(mut editor) = self.shader_editor.take() else { return };
        if let Some(on_card) = self.card_shader(&editor) {
            editor.follow(on_card);
        }
        if editor.changed() || editor.pending.is_some() || editor.offered.is_some() || !editor.request.trim().is_empty() {
            self.shader_drafts.insert((editor.project, editor.canvas, editor.node), editor);
        }
    }

    /// The shader on `editor`'s card now; `None` if the card isn't in the open project, or its
    /// shader can't be read.
    fn card_shader(&self, editor: &ShaderEditor) -> Option<StoredShader> {
        let document = self.session.document();
        if document.id() != editor.project {
            return None;
        }
        document.canvases().get(&editor.canvas)?.nodes().get(&editor.node).and_then(|card| stored(card).ok())
    }

    /// A card in this project whose shader has changes that aren't applied, in the open editor or
    /// put aside.
    pub(super) fn unapplied_shader(&self) -> Option<(CanvasId, NodeId)> {
        self.shader_editor
            .iter()
            .chain(self.shader_drafts.values())
            .find(|editor| editor.changed() && self.card_shader(editor).is_some_and(|on_card| on_card != editor.draft))
            .map(|editor| (editor.canvas, editor.node))
    }

    /// Whether another project may be opened over this one as far as shaders go; if not, says why.
    pub(super) fn shaders_applied(&mut self) -> bool {
        let Some((canvas, node)) = self.unapplied_shader() else { return true };
        let text = "A custom shader has changes that aren't applied. Apply or revert them before opening a project.";
        self.notice = self.notices.with_target(NoticeKind::Warning, text, "Show shader", Target::Shader(canvas, node));
        false
    }

    /// After a save: says so when a shader's unapplied changes aren't in the file.
    pub(super) fn say_unapplied_shader(&mut self) {
        if let Some((canvas, node)) = self.unapplied_shader() {
            let text = "Saved without the changes to a custom shader that aren't applied yet. They are still in its editor.";
            self.notice = self.notices.with_target(NoticeKind::Warning, text, "Show shader", Target::Shader(canvas, node));
        }
    }

    /// Opens the editor on the card's own shader; whether it did. If not, says why.
    fn open_stored_shader(&mut self, node: NodeId) -> bool {
        let Some(card) = self.session.document().canvases().get(&self.canvas).and_then(|c| c.nodes().get(&node)) else {
            self.notice = self.notices.warning("That shader's card is no longer on this canvas.");
            return false;
        };
        let from = pinned(card);
        match stored(card) {
            Ok(shader) => {
                let library = self.library_shaders();
                let at = (self.session.document().id(), self.canvas, node);
                self.shader_editor = Some(ShaderEditor::new(at, shader, from.as_ref(), library));
                true
            }
            Err(error) => {
                self.notice = self.notices.error(error.message);
                false
            }
        }
    }

    /// The shader library's names and latest versions, read afresh, or why they couldn't be.
    pub(super) fn library_shaders(&mut self) -> ShaderListing {
        // Disabled only where the host keeps no shader library.
        self.session.enabled("library.shaders", &json!({})).ok()?;
        let listed = match self.session.dispatch("library.shaders", &json!({})) {
            Ok(listed) => listed,
            Err(error) => return Some(Err(error.message)),
        };
        let Some(shaders) = listed.get("shaders").and_then(|shaders| shaders.as_array()) else {
            return Some(Err("The shader library's list couldn't be read.".to_owned()));
        };
        Some(Ok(shaders
            .iter()
            .filter_map(|shader| {
                let latest = u32::try_from(shader.get("latest")?.as_u64()?).ok()?;
                Some((shader.get("name")?.as_str()?.to_owned(), latest))
            })
            .collect()))
    }

    /// The editor's window, while it is open on a card that still exists.
    pub(super) fn shader_editor_window(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(editor) = &self.shader_editor else { return };
        let document = self.session.document();
        let exists = document.canvases().get(&editor.canvas).is_some_and(|c| c.nodes().contains_key(&editor.node));
        if !exists || editor.canvas != self.canvas || editor.project != document.id() {
            self.put_shader_aside();
            return;
        }
        let on_card = self.card_shader(editor);
        if let (Some(editor), Some(on_card)) = (&mut self.shader_editor, on_card) {
            editor.follow(on_card);
        }
        self.shader_answered();
        let busy = self.run_confirm.is_some();
        let Some(editor) = &self.shader_editor else { return };
        let card = self.session.document().canvases().get(&editor.canvas).and_then(|c| c.nodes().get(&editor.node));
        let on_card = card.and_then(|n| stored(n).ok());
        let from = card.and_then(pinned);
        let Some(editor) = &mut self.shader_editor else { return };
        let latest = from.as_ref().and_then(|pin| {
            let library = editor.library.as_ref()?.as_ref().ok()?;
            library.iter().find(|(name, _)| name.to_lowercase() == pin.name.to_lowercase()).map(|(_, latest)| *latest)
        });
        let applied = on_card.as_ref() == Some(&editor.draft);
        let mut open = true;
        let mut action = None;
        let title = card.map(|card| card.title.clone()).unwrap_or_default();
        let valid = matches!(editor.check, Some(Ok(())));
        let mut decided = None;
        // Opens at the right, below the toolbar, leaving the canvas and its card in view.
        let id = egui::Id::new("nodecraft.shader_editor");
        let high = source_height(crate::floating::body_room(ctx, id, t), t);
        let panel = crate::floating::panel(ctx, "Custom shader", id, crate::floating::Home::Beside, t);
        panel.hint(title).open(&mut open).default_width(t.shader_editor_width).show_with_footer(
            ctx,
            |ui| {
                ui.spacing_mut().item_spacing.y = t.space_xs;
                let mut changed = source(ui, &mut editor.draft.source, high, t);
                match &editor.check {
                    Some(Err(message)) => wrong(ui, "shader-check", message, true, t),
                    Some(Ok(())) => {
                        standing(ui, t, Icon::Check, t.done, "The shader is valid.");
                    }
                    None => {}
                }
                for (salt, message) in [("shader-refusal", &editor.refusal), ("shader-error", &editor.error)] {
                    if let Some(message) = message {
                        wrong(ui, salt, message, false, t);
                    }
                }
                note(ui, t, "fn effect(color: vec4<f32>, uv: vec2<f32>) -> vec4<f32>, run once a pixel. Read a parameter as name(); pixel(x, y) and size() read the image.");
                changed |= params(ui, &mut editor.draft.params, t);
                if changed {
                    editor.recheck();
                    editor.refusal = None;
                    editor.error = None;
                }
                if let Some(asked) = library(ui, editor, from.as_ref(), latest, applied, t) {
                    action = Some(asked);
                }
                if let Some(asked) = model(ui, editor, busy, t) {
                    action = Some(asked);
                }
            },
            |ui| {
                let why_not = (!valid).then_some("Fix the shader's errors first; it applies once it compiles");
                if controls::button("Apply").look(Look::Primary).enabled(why_not).show(ui, t).on_hover_text("Store this shader on the card; one undo step").clicked() {
                    decided = Some(Action::Store);
                }
                if controls::button("Revert").look(Look::Quiet).show(ui, t).on_hover_text("Go back to the card's shader").clicked() {
                    decided = Some(Action::Revert);
                }
                if !applied {
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = t.space_xs;
                        controls::mark(ui, t, Icon::Warning, t.stale, t.control_height);
                        ui.add(egui::Label::new(Role::Hint.text("Not applied yet", t.text_muted)).truncate());
                    });
                }
            },
        );
        let action = decided.or(action);
        let Some(editor) = &mut self.shader_editor else { return };
        if !open {
            self.put_shader_aside();
            return;
        }
        match action {
            Some(Action::Store) => self.store_shader(),
            Some(Action::Revert) => {
                let node = editor.node;
                self.open_stored_shader(node);
            }
            Some(Action::Write { fix }) => self.write_shader(fix),
            Some(Action::Save) => self.save_shader(),
            Some(Action::Update) => self.update_shader(),
            Some(Action::Answer(use_it)) => {
                if let Some(card) = editor.offered.take()
                    && use_it
                {
                    self.take_answer(card);
                }
            }
            None => {}
        }
    }

    /// Saves the card's shader to the library as the next version of the typed name, and records
    /// that version on the card.
    fn save_shader(&mut self) {
        let Some(editor) = &self.shader_editor else { return };
        let (canvas, node, name) = (editor.canvas, editor.node, editor.save_as.trim().to_owned());
        let result = self.session.dispatch("shader.save", &json!({"canvas": canvas, "id": node, "name": name})).map(|saved| {
            let (name, version) = (saved.get("name").cloned().unwrap_or_default(), saved.get("version").cloned().unwrap_or_default());
            let line = format!("{} v{version}", name.as_str().unwrap_or_default());
            let line = if saved.get("saved") == Some(&json!(true)) { format!("Saved as {line}.") } else { format!("{line} is this shader already.") };
            // The library has it either way; say so even if the card can't record where it came from.
            match self.session.dispatch("shader.update", &json!({"canvas": canvas, "id": node, "name": name, "version": version})) {
                Ok(_) => line,
                Err(error) => format!("{line} The card couldn't record it: {}", error.message),
            }
        });
        let library = self.library_shaders();
        // The Techniques panel lists the library again, so it shows this save too.
        self.library.reset();
        let Some(editor) = &mut self.shader_editor else { return };
        editor.library = library;
        match result {
            Ok(saved) => {
                editor.saved = Some(saved);
                editor.error = None;
            }
            Err(error) => {
                editor.saved = None;
                editor.error = Some(error.message);
            }
        }
    }

    /// Gives the card the latest version of the library shader it came from, and edits that.
    fn update_shader(&mut self) {
        let Some(editor) = &self.shader_editor else { return };
        let (canvas, node) = (editor.canvas, editor.node);
        match self.session.dispatch("shader.update", &json!({"canvas": canvas, "id": node})) {
            Ok(_) => {
                self.open_stored_shader(node);
            }
            Err(error) => {
                if let Some(editor) = &mut self.shader_editor {
                    editor.error = Some(error.message);
                }
            }
        }
    }

    fn store_shader(&mut self) {
        let Some(editor) = &mut self.shader_editor else { return };
        let params = json!({"canvas": editor.canvas, "id": editor.node, "source": editor.draft.source, "params": editor.draft.params});
        editor.error = self.session.dispatch("node.shader_set", &params).err().map(|error| error.message);
    }

    /// Adds a request card for the shader, and asks to run it (the price shows first).
    fn write_shader(&mut self, fix: bool) {
        let Some(editor) = &self.shader_editor else { return };
        let (canvas, node) = (editor.canvas, editor.node);
        let request = editor.request.trim();
        // The model sees the draft, which is what the message is about, not the stored shader.
        let mut params = json!({"canvas": canvas, "node": node, "shader": {"source": editor.draft.source, "params": editor.draft.params}});
        if !request.is_empty() {
            params["request"] = json!(clip(request, MAX_REQUEST_BYTES));
        }
        if fix && let Some(message) = editor.message() {
            params["error"] = json!(message);
        }
        let Some(card) = ids::node_id(self.session.document(), ("shader-write", node, self.session.revision())) else {
            self.notice = self.notices.error("Couldn't allocate a node id; try again.");
            return;
        };
        params["id"] = json!(card);
        let result = self.session.dispatch("shader.write", &params).and_then(|_| self.request_runs(vec![card], RunKind::Generate));
        let Some(editor) = &mut self.shader_editor else { return };
        match result {
            Ok(()) => {
                editor.pending = Some((card, None));
                editor.asked = Some(editor.draft.clone());
                editor.offered = None;
                editor.refusal = None;
                editor.error = None;
            }
            Err(error) => editor.error = Some(error.message),
        }
    }

    /// The pending request card, once it has an answer it didn't have when asked.
    fn new_answer(&self) -> Option<NodeId> {
        let editor = self.shader_editor.as_ref()?;
        let (card, before) = editor.pending?;
        let active = self.session.document().canvases().get(&editor.canvas)?.nodes().get(&card)?.active;
        (active.is_some() && active != before).then_some(card)
    }

    /// Once the pending request card has a new answer, stores it as the shader, or offers it if
    /// the draft was changed since it was asked for.
    fn shader_answered(&mut self) {
        let Some(editor) = &self.shader_editor else { return };
        let Some((card, _)) = editor.pending else { return };
        if !self.session.document().canvases().get(&editor.canvas).is_some_and(|c| c.nodes().contains_key(&card)) {
            // The card went (undone or deleted): nothing to wait for.
            if let Some(editor) = &mut self.shader_editor {
                editor.pending = None;
            }
            return;
        }
        if self.new_answer().is_none() {
            return;
        }
        if let Some(editor) = &mut self.shader_editor {
            editor.pending = None;
            if editor.asked.take().as_ref() != Some(&editor.draft) {
                editor.offered = Some(card);
                return;
            }
        }
        self.take_answer(card);
    }

    /// Card menu → Use as shader: stores a request card's answer on the shader card it was
    /// written for, and opens the editor there to show the result or why it was refused. Changes
    /// there that aren't applied are kept, and the answer offered beside them.
    pub(super) fn use_shader_answer(&mut self, card: NodeId, target: NodeId) {
        self.open_shader_editor(target);
        let Some(editor) = self.shader_editor.as_mut().filter(|editor| editor.node == target) else { return };
        // This is the answer that was waited for, if one was: it is dealt with here.
        editor.pending.take_if(|(asked, _)| *asked == card);
        if editor.changed() {
            editor.offered = Some(card);
        } else {
            editor.offered.take_if(|offered| *offered == card);
            self.take_answer(card);
        }
    }

    /// Stores `card`'s answer as the editor's shader. A refused answer that still reads as a
    /// shader becomes the draft, so the compiler's message and a fix are about what the model
    /// wrote.
    fn take_answer(&mut self, card: NodeId) {
        let Some(editor) = &self.shader_editor else { return };
        let (canvas, node) = (editor.canvas, editor.node);
        let result = self.session.dispatch("shader.apply", &json!({"canvas": canvas, "id": node, "from": card}));
        let nodes = self.session.document().canvases().get(&canvas).map(|c| c.nodes());
        let shader = nodes.and_then(|nodes| nodes.get(&node)).map(stored);
        let reply = nodes.and_then(|nodes| nodes.get(&card)).and_then(|card| answer(card).ok()).map(parse_reply);
        let Some(editor) = &mut self.shader_editor else { return };
        editor.error = None;
        editor.refusal = None;
        match (result, shader) {
            (Ok(_), Some(Ok(shader))) => {
                editor.draft = shader;
                editor.recheck();
            }
            (Ok(_), _) => editor.error = Some("The answer was stored, but the card's shader can't be read back.".into()),
            (Err(error), _) => {
                let parsed = matches!(reply, Some(Ok(_)));
                if let Some(Ok(written)) = reply {
                    editor.draft = written;
                    editor.recheck();
                }
                // A written draft that fails its check already shows the compiler's message.
                if !(parsed && matches!(editor.check, Some(Err(_)))) {
                    editor.refusal = Some(error.message);
                }
            }
        }
    }
}

/// How high the code is in a panel with `room` for its body: in a low window it leaves what is said about it in
/// sight, under it and above the buttons.
fn source_height(room: f32, t: &Tokens) -> f32 {
    let around = Role::Name.line_height() + t.space_xs * 4.0 + t.bar_height;
    let answer = Role::Hint.line_height() * 2.0;
    (room - around - answer).max(t.control_height * 2.0).min(t.shader_editor_height)
}

/// The shader's code, in a field `high` at most that scrolls by itself; whether it changed.
fn source(ui: &mut egui::Ui, code: &mut String, high: f32, t: &Tokens) -> bool {
    let name = controls::first_head(ui, t, "WGSL source");
    let id = ui.make_persistent_id("shader-wgsl");
    let edge = if ui.memory(|memory| memory.has_focus(id)) {
        egui::Stroke::new(t.stroke_strong, t.accent)
    } else {
        egui::Stroke::new(t.stroke_hairline, t.control_stroke)
    };
    let ground = egui::Frame::NONE.fill(t.prompt_fill).corner_radius(t.control_radius).inner_margin(t.stroke_strong);
    let shown = ground.show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("shader-source").max_height(high).show(ui, |ui| {
            // No more empty lines than are in sight: they alone would make it scroll.
            let line = ui.text_style_height(&egui::TextStyle::Monospace).max(1.0);
            let rows = ((high - t.space_s * 2.0) / line).floor().clamp(1.0, 12.0) as usize;
            let source = egui::TextEdit::multiline(code)
                .id(id)
                .code_editor()
                .frame(egui::Frame::NONE.inner_margin(t.space_s))
                .char_limit(MAX_SOURCE)
                .desired_rows(rows)
                .desired_width(f32::INFINITY)
                .hint_text("WGSL");
            ui.add(source).labelled_by(name.id).changed()
        })
    });
    // Around what scrolls, so that it is whole wherever that stands.
    ui.painter().rect_stroke(shown.response.rect, t.control_radius, edge, egui::StrokeKind::Inside);
    shown.inner.inner
}

/// What is wrong. Compiler reports run long; they scroll rather than push the rest away. One that points at a
/// place in the `code` is written like it.
fn wrong(ui: &mut egui::Ui, salt: &str, message: &str, code: bool, t: &Tokens) {
    let list = egui::ScrollArea::vertical().id_salt(salt).max_height(t.shader_message_height).auto_shrink([false, true]);
    list.show(ui, |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = t.space_xs;
            let text = if code { egui::RichText::new(message).monospace().color(t.text) } else { Role::Hint.text(message, t.text) };
            controls::mark(ui, t, Icon::Error, t.danger, Role::Hint.line_height());
            ui.add(egui::Label::new(text).wrap());
        });
    });
}

/// Where the shader came from, and keeping it for every project.
fn library(ui: &mut egui::Ui, editor: &mut ShaderEditor, from: Option<&Pin>, latest: Option<u32>, applied: bool, t: &Tokens) -> Option<Action> {
    let listed = editor.library.as_ref()?;
    let mut action = None;
    section_head(ui, t, "Library", "");
    if let Err(error) = listed {
        standing(ui, t, Icon::Warning, t.stale, &format!("The shader library can't be used: {error}"));
        return None;
    }
    if let Some(pin) = from {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = t.space_s;
            note(ui, t, &format!("From the library: {} v{}", super::sheet_view::line(&pin.name), pin.version));
            if let Some(latest) = latest.filter(|latest| *latest > pin.version)
                && controls::button(format!("Update to v{latest}"))
                    .size(controls::Size::Card)
                    .enabled((!applied).then_some("Apply or revert the draft first"))
                    .show(ui, t)
                    .on_hover_text("Give the card the library's latest version; one undo step")
                    .clicked()
            {
                action = Some(Action::Update);
            }
        });
    }
    let label = ui.label(Role::Label.text("Save as", t.text_muted));
    let ready = applied && matches!(editor.check, Some(Ok(()))) && valid_name(editor.save_as.trim());
    let save = controls::button("Save to library").enabled((!ready).then_some("Name a valid, applied shader to save it"));
    beside(ui, save.width(ui, t), t, |ui, width| {
        ui.add_field(egui::TextEdit::singleline(&mut editor.save_as).char_limit(MAX_NAME_CHARS).desired_width(width).hint_text("Name")).labelled_by(label.id);
        if save.show(ui, t).on_hover_text("Keep the card's shader as the next version of this name, for every project").clicked() {
            action = Some(Action::Save);
        }
    });
    if let Some(saved) = &editor.saved {
        standing(ui, t, Icon::Check, t.done, saved);
    }
    action
}

/// A field, as wide as what is left beside a button `wide`, or a line of its own where that is too little.
fn beside(ui: &mut egui::Ui, wide: f32, t: &Tokens, add: impl FnOnce(&mut egui::Ui, f32)) {
    let room = ui.available_width();
    let left = room - wide - t.space_s;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = t.space_s;
        ui.spacing_mut().interact_size.y = t.control_height;
        add(ui, if left < t.shader_name_width { room } else { left });
    });
}

/// Having a model write or fix the shader, and what became of that.
fn model(ui: &mut egui::Ui, editor: &mut ShaderEditor, busy: bool, t: &Tokens) -> Option<Action> {
    let mut action = None;
    let label = section_head(ui, t, "Ask a model", "");
    ui.add_field(
        egui::TextEdit::multiline(&mut editor.request)
            .char_limit(MAX_REQUEST_BYTES)
            .desired_rows(2)
            .desired_width(f32::INFINITY)
            .hint_text("Describe the filter, or how to change it"),
    )
    .labelled_by(label.id);
    ui.add_space(t.space_xs);
    let writing = busy.then_some("A text card is already writing; wait for it");
    // Asking again isn't blocked by a request still waiting: its run may have been
    // declined or failed, and the newest request is the one waited for.
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = t.space_s;
        let why_not = if editor.request.trim().is_empty() { Some("Say what the shader should do first") } else { writing };
        let write = controls::button("Write with a model").icon(Icon::Wand).enabled(why_not).show(ui, t);
        if write.on_hover_text("Add a text card asked for this shader; you see its price before it runs").clicked() {
            action = Some(Action::Write { fix: false });
        }
        if editor.message().is_some()
            && controls::button("Fix with a model")
                .enabled(writing)
                .show(ui, t)
                .on_hover_text("Add a text card asked to fix the shader for this message; you see its price before it runs")
                .clicked()
        {
            action = Some(Action::Write { fix: true });
        }
    });
    if editor.offered.is_some() {
        let kept = if editor.changed() { "Your changes are kept." } else { "It hasn't replaced the shader shown here." };
        standing(ui, t, Icon::Info, t.text, &format!("The model's answer is ready. {kept}"));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = t.space_s;
            let answer = controls::button("Use the answer").show(ui, t);
            if answer.on_hover_text("Replace the shader here, and any changes you made to it, with the model's").clicked() {
                action = Some(Action::Answer(true));
            }
            if controls::button("Keep mine").look(Look::Quiet).show(ui, t).on_hover_text("The answer stays on its text card").clicked() {
                action = Some(Action::Answer(false));
            }
        });
    }
    if editor.pending.is_some() {
        standing(ui, t, Icon::Clock, t.text_muted, "Waiting for the model's answer; run its card to get one.");
    }
    action
}

/// The declared parameters: a table, or two rows for each where that has no room. Whether any changed.
fn params(ui: &mut egui::Ui, params: &mut Vec<StoredParam>, t: &Tokens) -> bool {
    /// How wide the table's numbers are.
    const NUMBER: f32 = 64.0;
    fn number(value: &mut f64) -> egui::DragValue<'_> {
        egui::DragValue::new(value).speed(0.01).max_decimals(4)
    }
    let mut changed = false;
    let mut remove = None;
    section_head(ui, t, "Parameters", "");
    let gap = t.space_xs;
    let room = ui.available_width() - t.min_target - gap;
    let words = (room - (NUMBER + gap) * 3.0) / 2.0 - gap;
    let table = words >= t.shader_name_width;
    let words = if table { words } else { (room / 2.0 - gap).max(t.min_target) };
    if table && !params.is_empty() {
        let row = egui::vec2(ui.available_width(), Role::Hint.line_height());
        ui.allocate_ui_with_layout(row, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (heading, width) in [("Name", words), ("Label", words), ("Min", NUMBER), ("Max", NUMBER), ("Default", NUMBER)] {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(width, Role::Hint.line_height()), egui::Sense::hover());
                let heading = controls::cut(ui, heading, Role::Hint.weight(400.0), width);
                ui.painter().galley(rect.min, heading, t.text_muted);
            }
        });
    }
    // Each field says what it is, also where a heading does so for the eye.
    let mut take = |response: egui::Response, name: &str| {
        response.ctx.accesskit_node_builder(response.id, |node| node.set_label(name));
        changed |= response.changed();
    };
    for (n, param) in params.iter_mut().enumerate() {
        ui.push_id(("shader-param", n), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (name, value, limit) in [("Name", &mut param.name, 32), ("Label", &mut param.label, 64)] {
                    take(ui.add_field(egui::TextEdit::singleline(value).char_limit(limit).desired_width(words)), name);
                }
                if table {
                    ui.spacing_mut().interact_size.x = NUMBER;
                    for (name, value) in [("Min", &mut param.min), ("Max", &mut param.max), ("Default", &mut param.default)] {
                        take(ui.add_field(number(value)), name);
                    }
                }
                if controls::small_tool(ui, t, Icon::Trash, "Remove", None).on_hover_text("Stop declaring this parameter").clicked() {
                    remove = Some(n);
                }
            });
            if !table {
                ui.columns_const(|[low, high, start]| {
                    take(number_row(low, t, "Min", number(&mut param.min)), "Min");
                    take(number_row(high, t, "Max", number(&mut param.max)), "Max");
                    take(number_row(start, t, "Default", number(&mut param.default)), "Default");
                });
                ui.add_space(t.space_xs);
            }
        });
    }
    if let Some(n) = remove
        && n < params.len()
    {
        params.remove(n);
        changed = true;
    }
    let why_not = (params.len() >= MAX_PARAMS).then_some("A shader declares at most 16 parameters");
    if controls::button("Add parameter").size(controls::Size::Card).icon(Icon::Plus).enabled(why_not).show(ui, t).clicked() {
        let name = (1..=MAX_PARAMS).map(|n| format!("value{n}")).find(|name| params.iter().all(|p| p.name != *name)).unwrap_or_default();
        params.push(StoredParam { label: "Value".into(), name, min: 0.0, max: 1.0, default: 0.5 });
        changed = true;
    }
    changed
}
