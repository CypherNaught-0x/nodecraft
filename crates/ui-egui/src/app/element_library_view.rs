//! The Elements library (#552) from the canvas: an Element card's menu saves it to the library
//! or updates it from there, and the Elements panel places a saved Element in this project,
//! renames, shares, exports or removes it, and imports one someone sent (#765). The list is read
//! when the panel opens and after every change.
use super::*;
use crate::controls::{self, Look, Size, Tile};
use crate::icons::Icon;
use crate::type_roles::Role;
use nodecraft_engine::element_bundle::BUNDLE_EXTENSION;
use nodecraft_engine::element_library_cmds::ENTRY_CONFIG;
use serde::Deserialize;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::task::{Context as TaskContext, Poll, Wake, Waker};

type Pick = Pin<Box<dyn Future<Output = Option<PathBuf>>>>;

/// The Elements panel's state: whether it is open and the library as last listed.
#[derive(Default)]
pub(super) struct ElementLibraryView {
    pub(super) open: bool,
    /// The last `library.elements` answer; `None` reads it again when next needed.
    listed: Option<Result<Listing, String>>,
    /// The entry being renamed and the name typed so far.
    renaming: Option<(String, String)>,
    /// The rename field takes the keyboard when next drawn.
    focus_rename: bool,
    /// The entry asked to be removed, and whether it is a damaged one.
    removing: Option<(String, bool)>,
    /// A bundle to import is being chosen.
    importing: Option<Pick>,
    /// A chosen bundle whose Element's name the library has already: replace it, or not.
    clashing: Option<PathBuf>,
    /// What the test file dialog answers.
    #[cfg(test)]
    pub(super) answer: Option<PathBuf>,
}

/// One entry, as `library.elements` describes it.
#[derive(Clone, Debug, Deserialize)]
struct Listed {
    name: String,
    category: String,
    images: usize,
    sheet: bool,
    shared: bool,
}

/// An entry in the library file this build can't use, as `library.elements` reports it.
#[derive(Clone, Debug, Deserialize)]
struct Damaged {
    index: usize,
    name: Option<String>,
    reason: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Listing {
    elements: Vec<Listed>,
    #[serde(default)]
    damaged: Vec<Damaged>,
    #[serde(default)]
    file: Option<String>,
}

/// What an Element card's menu asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CardAction {
    /// Keep the Element in the library, over an entry of its name when `replace`.
    Save { id: NodeId, replace: bool },
    /// Bring it up to date with the library's entry it was placed from (or of its name).
    Update(NodeId),
}

/// What the panel asked for, applied after it is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Place(String),
    StartRename(String),
    /// The name typed so far for the entry being renamed.
    Draft(String),
    Rename {
        name: String,
        to: String,
    },
    StopRename,
    Share {
        name: String,
        shared: bool,
    },
    Export(String),
    AskRemove {
        name: String,
        damaged: bool,
    },
    Remove {
        name: String,
        damaged: bool,
    },
    KeepIt,
    Import,
    ImportReplacing(PathBuf),
    CancelImport,
}

impl ElementLibraryView {
    /// Whether the library (as last listed) has an entry called `name`.
    fn has(&self, name: &str) -> bool {
        matches!(&self.listed, Some(Ok(listing)) if listing.elements.iter().any(|l| l.name.eq_ignore_ascii_case(name)))
    }

    /// The entry `node` updates from: the one it was placed from, else the one of its name.
    pub(super) fn source(&self, node: &Node) -> Option<String> {
        // As `element.update` picks: its own name first, then the entry it was placed from.
        let placed_from = match node.config.get(ENTRY_CONFIG) {
            Some(Value::Text(entry)) => Some(entry.as_str()),
            _ => None,
        };
        nodecraft_nodes::element::name(node).into_iter().chain(placed_from).find(|name| self.has(name)).map(str::to_owned)
    }
}

impl ElementLibraryView {
    /// A saved Element, the field that renames it, or the question whether to remove it.
    fn row(&self, ui: &mut egui::Ui, t: &Tokens, entry: &Listed, action: &mut Option<Action>) {
        if let Some((_, draft)) = self.renaming.as_ref().filter(|(name, _)| *name == entry.name) {
            let mut draft = draft.clone();
            let label = format!("New name of #{}", sheet_view::line(&entry.name));
            let field = controls::Field {
                label: &label,
                hint: Some("Enter renames it; Escape or clicking away keeps its name"),
                limit: Some(nodecraft_nodes::element::MAX_NAME),
                id: Some(rename_id()),
                ..Default::default()
            };
            let edit = field.text(ui, t, &mut draft);
            if self.focus_rename {
                edit.request_focus();
            }
            if edit.lost_focus() {
                // Enter renames; Escape or a click elsewhere keeps the name.
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                *action = Some(if enter { Action::Rename { name: entry.name.clone(), to: draft } } else { Action::StopRename });
            } else if edit.changed() {
                *action = Some(Action::Draft(draft));
            }
            return;
        }
        controls::entry(ui, t, Tile::Kind(Icon::Elements, t.text_muted), 0.0, |ui| {
            let images = if entry.images == 1 { "1 image".to_owned() } else { format!("{} images", entry.images) };
            let sheet = if entry.sheet { " + sheet" } else { "" };
            let (name, about) = (format!("#{}", sheet_view::line(&entry.name)), format!("{} · {images}{sheet}", entry.category));
            let both = format!("{name} · {about}");
            let words = ui.vertical(|ui| {
                ui.add(egui::Label::new(Role::Name.text(name, t.text)).truncate());
                ui.add(egui::Label::new(Role::Hint.text(about, t.text_muted)).truncate());
            });
            words.response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &both));
            controls::entry_buttons(ui, t, |ui| {
                if self.asks(&entry.name, false) {
                    self.answers(ui, t, &entry.name, false, "Projects that placed it keep their copy", action);
                    return;
                }
                let place = controls::button("Place").size(Size::Card).show(ui, t);
                if place.on_hover_text("Copy it into this project, in the middle of the view").clicked() {
                    *action = Some(Action::Place(entry.name.clone()));
                }
                let mut shared = entry.shared;
                let share = controls::checkbox(ui, t, "Shared", &mut shared);
                if share.on_hover_text("Mark it meant for others; Elements are private until you do").changed() {
                    *action = Some(Action::Share { name: entry.name.clone(), shared });
                }
                more_menu(ui, t, &entry.name, action);
            });
        });
    }

    /// An entry this build can't use. One with a name can be taken out here; the rest only in the file.
    fn damaged_row(&self, ui: &mut egui::Ui, t: &Tokens, damaged: &Damaged, action: &mut Option<Action>) {
        let name = damaged.name.as_deref().map_or_else(|| format!("entry {}", damaged.index.saturating_add(1)), |name| format!("#{}", sheet_view::line(name)));
        controls::note(ui, t, &format!("{name}: {}", damaged.reason));
        let Some(name) = &damaged.name else { return };
        controls::entry_buttons(ui, t, |ui| {
            if self.asks(name, true) {
                self.answers(ui, t, name, true, "Its images go too unless another entry shows them", action);
            } else if controls::button("Remove")
                .look(Look::Danger)
                .size(Size::Card)
                .show(ui, t)
                .on_hover_text("Take this entry out of the library file")
                .clicked()
            {
                *action = Some(Action::AskRemove { name: name.clone(), damaged: true });
            }
        });
    }

    /// Whether the person was asked to confirm removing this entry.
    fn asks(&self, name: &str, damaged: bool) -> bool {
        self.removing.as_ref().is_some_and(|(asked, broken)| *broken == damaged && asked == name)
    }

    fn answers(&self, ui: &mut egui::Ui, t: &Tokens, name: &str, damaged: bool, hover: &str, action: &mut Option<Action>) {
        let remove = controls::button("Yes, remove").look(Look::DangerFinal).size(Size::Card).show(ui, t);
        if remove.on_hover_text(hover).clicked() {
            *action = Some(Action::Remove { name: name.to_owned(), damaged });
        }
        if controls::button("Keep").size(Size::Card).show(ui, t).clicked() {
            *action = Some(Action::KeepIt);
        }
    }
}

/// What is done less often with a saved Element.
fn more_menu(ui: &mut egui::Ui, t: &Tokens, name: &str, action: &mut Option<Action>) {
    // The glyph alone isn't a name (#1118).
    let label = format!("More for {}", sheet_view::line(name));
    let more = controls::icon_button(ui, t, Icon::More, &label, None, Size::Card, false);
    crate::stock::menu_popup(egui::Popup::menu(&more)).show(|ui| {
        ui.set_min_width(t.tag_panel_width);
        ui.set_max_width(t.tag_panel_width);
        let rename = ui.menu_row(Icon::Text, "Rename", None);
        if rename.on_hover_text("Elements already on a canvas update from it only if they carry its new name").clicked() {
            *action = Some(Action::StartRename(name.to_owned()));
        }
        let export = ui.menu_row(Icon::Share, "Export…", None);
        if export.on_hover_text("Save it as a file someone else imports: its settings and images, nothing else").clicked() {
            *action = Some(Action::Export(name.to_owned()));
        }
        let remove = ui.menu_row(Icon::Trash, "Remove", None);
        if remove.on_hover_text("Take it out of the library; projects that placed it keep their copy").clicked() {
            *action = Some(Action::AskRemove { name: name.to_owned(), damaged: false });
        }
    });
}

/// The rename field's id, so starting a rename can focus it.
fn rename_id() -> egui::Id {
    egui::Id::new("nodecraft.element_library.rename")
}

struct Repaint(egui::Context);
impl Wake for Repaint {
    fn wake(self: Arc<Self>) {
        crate::wake::wake(&self.0);
    }
    fn wake_by_ref(self: &Arc<Self>) {
        crate::wake::wake(&self.0);
    }
}

/// The Element card menu's library entries; what was clicked.
pub(super) fn menu(ui: &mut egui::Ui, view: &ElementLibraryView, node: &Node) -> Option<CardAction> {
    let name = nodecraft_nodes::element::name(node)?;
    let kept = view.has(name);
    let mut action = None;
    let (label, hint) = if kept {
        ("Replace in Elements library", "The library has an Element with this name: keep this one instead")
    } else {
        ("Save to Elements library", "Keep its settings and images for every project")
    };
    if ui.menu_row(Icon::Save, label, None).on_hover_text(hint).clicked() {
        action = Some(CardAction::Save { id: node.id, replace: kept });
        ui.close();
    }
    if let Some(source) = view.source(node)
        && ui
            .menu_row(Icon::Download, "Update from Elements library", None)
            .on_hover_text(format!("Take the images, category and guidelines of the library's {source}"))
            .clicked()
    {
        action = Some(CardAction::Update(node.id));
        ui.close();
    }
    action
}

impl NodeCraftApp {
    pub(super) fn toggle_elements(&mut self) {
        self.element_library.open = !self.element_library.open;
        self.element_library.listed = None;
    }

    /// Whether this window keeps an Elements library.
    fn has_element_library(&self) -> bool {
        self.session.enabled("library.elements", &json!({})).is_ok()
    }

    /// Reads the library's list when it isn't at hand, so Element card menus know what it holds.
    pub(super) fn element_library_listed(&mut self) -> &ElementLibraryView {
        if self.element_library.listed.is_none() && self.has_element_library() {
            let listed = self
                .session
                .dispatch("library.elements", &json!({}))
                .map_err(|error| error.message)
                .and_then(|listed| serde_json::from_value::<Listing>(listed).map_err(|_| "The Elements library's list couldn't be read.".to_owned()));
            self.element_library.listed = Some(listed);
        }
        &self.element_library
    }

    /// The panel listing the library's Elements.
    pub(super) fn elements_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        self.poll_element_import(ctx);
        if !self.element_library.open {
            return;
        }
        self.element_library_listed();
        let mut action = None;
        let mut import = false;
        let mut open = self.element_library.open;
        let view = &self.element_library;
        let width = t.side_panel_width.min(crate::floating::body_width(ctx, t));
        let panel = crate::floating::panel(ctx, "Elements", egui::Id::new("nodecraft.element_library"), crate::floating::Home::RightTop, t);
        let body = |ui: &mut egui::Ui| {
            if let Some(path) = &view.clashing {
                crate::floating::facts(ui, t, |ui| {
                    crate::feedback::remark(ui, t, crate::feedback::Tone::Warning, "The library already has an Element with that bundle's name.");
                    controls::entry_buttons(ui, t, |ui| {
                        let button = |text| controls::button(text).size(Size::Card);
                        let replace = button("Replace it").look(Look::Danger).show(ui, t);
                        if replace.on_hover_text("Import the bundle over the library's Element of that name").clicked() {
                            action = Some(Action::ImportReplacing(path.clone()));
                        }
                        if button("Cancel").show(ui, t).on_hover_text("Rename the library's Element first to keep both").clicked() {
                            action = Some(Action::CancelImport);
                        }
                    });
                });
            }
            let listing = match &view.listed {
                Some(Ok(listing)) => listing,
                Some(Err(error)) => {
                    crate::feedback::inline_error(ui, t, error);
                    return;
                }
                None => return,
            };
            if listing.elements.is_empty() {
                controls::note(ui, t, "The library is empty. Save an Element from its card's menu to use it in other projects.");
            }
            for entry in &listing.elements {
                view.row(ui, t, entry, &mut action);
            }
            if listing.damaged.is_empty() {
                return;
            }
            controls::section_head(ui, t, "Can't be used", "");
            let count = listing.damaged.len();
            let file = listing.file.as_deref().map(|file| format!(" in {file}")).unwrap_or_default();
            let (entries, kept) = if count == 1 { ("entry", "it is") } else { ("entries", "they are") };
            crate::feedback::inline_error(ui, t, &format!("{count} {entries} can't be used; kept as {kept}{file}:"));
            for damaged in &listing.damaged {
                view.damaged_row(ui, t, damaged, &mut action);
            }
        };
        panel.open(&mut open).default_width(width).show_with_footer(ctx, body, |ui| {
            import = controls::button("Import…").show(ui, t).on_hover_text("Add an Element someone sent you (.ncelement)").clicked();
        });
        if import {
            action = Some(Action::Import);
        }
        self.element_library.open = open;
        self.element_library.focus_rename = false;
        if let Some(action) = action {
            let view = &mut self.element_library;
            let result = match action {
                Action::Place(name) => self.place_element(t, &name),
                Action::StartRename(name) => {
                    view.renaming = Some((name.clone(), name));
                    view.removing = None;
                    view.focus_rename = true;
                    return;
                }
                Action::Draft(draft) => {
                    if let Some((_, typed)) = &mut view.renaming {
                        *typed = draft;
                    }
                    return;
                }
                Action::StopRename => {
                    view.renaming = None;
                    return;
                }
                Action::Rename { name, to } => {
                    if name == to {
                        view.renaming = None;
                        return;
                    }
                    let renamed = self.session.dispatch("library.rename_element", &json!({"name": name, "to": to})).map(|_| ());
                    // A refused name stays in the field to correct.
                    if renamed.is_ok() {
                        self.element_library.renaming = None;
                    } else {
                        self.element_library.focus_rename = true;
                    }
                    renamed
                }
                Action::Share { name, shared } => self.session.dispatch("library.share_element", &json!({"name": name, "shared": shared})).map(|_| ()),
                Action::Export(name) => {
                    let file = format!("{name}.{BUNDLE_EXTENSION}");
                    self.pick_export(export::Target::File("library.export_element", json!({"name": name})), &file);
                    return;
                }
                Action::AskRemove { name, damaged } => {
                    view.removing = Some((name, damaged));
                    view.renaming = None;
                    return;
                }
                Action::KeepIt => {
                    view.removing = None;
                    return;
                }
                Action::Remove { name, damaged } => {
                    view.removing = None;
                    self.session.dispatch("library.remove_element", &json!({"name": name, "damaged": damaged})).map(|_| ())
                }
                Action::Import => {
                    view.clashing = None;
                    self.start_element_import();
                    return;
                }
                Action::ImportReplacing(path) => {
                    view.clashing = None;
                    self.session.dispatch("library.import_element", &json!({"path": path, "replace": true})).map(|_| ())
                }
                Action::CancelImport => {
                    view.clashing = None;
                    return;
                }
            };
            self.element_library_done(result);
        }
    }

    fn start_element_import(&mut self) {
        if self.element_library.importing.is_some() {
            return;
        }
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.element_import_pick())) {
            Ok(Some(pick)) => self.element_library.importing = Some(pick),
            Ok(None) => self.notice = Some("Importing an Element works in the desktop app.".into()),
            Err(_) => self.notice = self.notices.error("The file picker failed; nothing was imported."),
        }
    }

    #[cfg(all(not(test), not(target_arch = "wasm32")))]
    fn element_import_pick(&self) -> Option<Pick> {
        // Built on the UI thread: AppKit finds its window here.
        let future = rfd::AsyncFileDialog::new().set_title("Import an Element").add_filter("Element", &[BUNDLE_EXTENSION]).pick_file();
        Some(Box::pin(async move { future.await.map(|file| file.path().to_path_buf()) }))
    }
    #[cfg(all(not(test), target_arch = "wasm32"))]
    fn element_import_pick(&self) -> Option<Pick> {
        None
    }
    #[cfg(test)]
    fn element_import_pick(&self) -> Option<Pick> {
        Some(Box::pin(std::future::ready(self.element_library.answer.clone())))
    }

    /// Moves an open import dialog along; a chosen bundle is imported at once.
    fn poll_element_import(&mut self, ctx: &egui::Context) {
        let Some(mut pick) = self.element_library.importing.take() else {
            return;
        };
        let waker = Waker::from(Arc::new(Repaint(ctx.clone())));
        let mut cx = TaskContext::from_waker(&waker);
        let path = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pick.as_mut().poll(&mut cx))) {
            Ok(Poll::Pending) => {
                self.element_library.importing = Some(pick);
                return;
            }
            Ok(Poll::Ready(None)) => return,
            Ok(Poll::Ready(Some(path))) => path,
            Err(_) => {
                self.notice = self.notices.error("The file picker failed; nothing was imported.");
                return;
            }
        };
        let result = self.session.dispatch("library.import_element", &json!({"path": path}));
        match result {
            Err(error) if error.kind == ErrorKind::Conflict => {
                self.element_library.open = true;
                self.element_library.clashing = Some(path);
                self.element_library.listed = None;
            }
            result => self.element_library_done(result.map(|_| ())),
        }
    }

    pub(super) fn element_library_action(&mut self, action: CardAction) {
        let result = match action {
            CardAction::Save { id, replace } => {
                self.session.dispatch("element.save", &json!({"canvas": self.canvas, "id": id, "replace": replace})).map(|_| ())
            }
            CardAction::Update(id) => match ids::node_id(self.session.document(), ("element-update", id, self.session.revision())) {
                Some(seed) => self.session.dispatch("element.update", &json!({"canvas": self.canvas, "id": id, "seed": seed})).map(|_| ()),
                None => Err(Error::new(ErrorKind::Conflict, "Couldn't make IDs for the new cards; try again.")),
            },
        };
        self.element_library_done(result);
    }

    fn element_library_done(&mut self, result: Result<(), Error>) {
        // What the library holds may have changed, even for a refused request (another window).
        self.element_library.listed = None;
        match result {
            Ok(()) => self.notice = None,
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }

    /// Places the library's `name` in the middle of the view, under a free name when an Element
    /// here has it already, and selects it.
    fn place_element(&mut self, t: &Tokens, name: &str) -> Result<(), Error> {
        let usable = self.usable_canvas(t);
        let centre = self.view.to_world(self.viewport.min, usable.center());
        if !canvas::valid_rect(usable) || !centre.is_finite() {
            return Err(Error::new(ErrorKind::Conflict, "There is no canvas space to place it in."));
        }
        let document = self.session.document();
        let id = ids::node_id(document, ("element-place", name, self.session.revision()))
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "Couldn't make an ID for the new card; try again."))?;
        let canvas = document.canvases().get(&self.canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "The canvas is gone."))?;
        let taken: BTreeSet<String> = canvas.nodes().values().filter_map(nodecraft_nodes::element::name).map(str::to_ascii_lowercase).collect();
        let free = (1..=1000u32)
            .map(|n| if n == 1 { name.to_owned() } else { format!("{name}-{n}") })
            .find(|candidate| candidate.len() <= nodecraft_nodes::element::MAX_NAME && !taken.contains(&candidate.to_ascii_lowercase()))
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "Every name for it is taken here; rename an Element first."))?;
        let mut params = json!({"canvas": self.canvas, "name": name, "id": id, "pos": {"x": centre.x, "y": centre.y}});
        if free != name {
            params["as"] = json!(free);
        }
        self.centered_command("element.place", &mut params, id)?;
        Ok(())
    }
}
