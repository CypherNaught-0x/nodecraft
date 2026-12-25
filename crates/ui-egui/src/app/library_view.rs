//! The Techniques panel (#96): the project's published technique versions and the library every
//! project shares. Placing, adding and removing dispatch `technique.place` and the `library.*`
//! commands; the library list is read when the panel opens and after every change. Below them,
//! the shader library (#90): each saved shader's latest version is placed with `shader.place`.
//! The panel's other tabs browse the project's assets, past results and trained styles
//! (`library_browsers`).
use super::*;
use crate::controls::{self, Look, Size};
use crate::icons::Icon;
use crate::type_roles::Role;
use nodecraft_types::TechniqueId;
use serde::Deserialize;
use serde_json::Value as Json;

/// The Techniques panel's state: whether it is open and the library as last listed.
#[derive(Default)]
pub(super) struct LibraryView {
    pub(super) open: bool,
    /// The last `library.list` answer; `None` reads it again on the next frame it shows.
    listed: Option<Result<Vec<Kept>, String>>,
    pub(super) templates: Option<Result<nodecraft_engine::templates::catalog::Listing, String>>,
    /// What the project's versions say and do, as the library's are listed, at this revision: worked out for
    /// those whose number the library has.
    contents: (u64, BTreeMap<CanvasId, String>),
    template_owner: Option<std::sync::Arc<()>>,
    template_stamp: Option<u64>,
    pub(super) template_query: String,
    /// The starter templates are what the panel was opened for: it scrolls to them once it lists them.
    to_templates: bool,
    /// The shader library's names and latest versions, read with the techniques.
    shaders: super::shader_editor::ShaderListing,
    /// The Assets, History and Styles tabs.
    pub(super) browsers: super::library_browsers::Browsers,
    /// A removal waiting for its second click (#1111), and whether Keep still needs focus.
    pub(super) confirm: Option<Confirm>,
    confirm_focus: bool,
    /// Whether the question was drawn last frame: Escape answers it only then, and a question
    /// whose row is gone (another tab, the item removed elsewhere) is dropped.
    confirm_shown: bool,
}

/// A removal from outside the document's undo history, asked about inline before it happens
/// (#1111). Commands stay non-interactive: only the panel asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Confirm {
    Technique(TechniqueId, u32),
    Shader(String),
    ClearTemplates,
}

/// The question that stands in a row's place: "Remove *name*?" and what that takes, then **Remove**
/// and **Keep**, with focus on Keep the first frame so Enter or Space keeps it. `Some(true)`
/// removes, `Some(false)` keeps.
fn confirm_row(ui: &mut egui::Ui, question: &str, hint: &str, focus: &mut bool, t: &Tokens) -> Option<bool> {
    let mut answer = None;
    crate::floating::facts(ui, t, |ui| {
        ui.add(egui::Label::new(Role::Name.text(question, t.text)).wrap());
        controls::note(ui, t, hint);
        crate::floating::answers(ui, t, |ui| {
            if controls::button("Remove").look(Look::DangerFinal).show(ui, t).clicked() {
                answer = Some(true);
            }
            let keep = controls::button("Keep").look(Look::Quiet).show(ui, t);
            if std::mem::take(focus) {
                // It is taller than the row it stands for.
                keep.scroll_to_me(None);
                keep.request_focus();
            }
            if keep.clicked() {
                answer = Some(false);
            }
        });
    });
    answer
}

/// What a person wrote about a version, as one paragraph of a few lines at most.
fn about(description: &str) -> String {
    let words = description.split_whitespace().collect::<Vec<_>>().join(" ");
    let start = super::library_browsers::bounded(&words, 280);
    if start.len() < words.len() { format!("{start}…") } else { words }
}

/// A thing kept here: its name, what it is, and what can be done with it.
fn kept_row(ui: &mut egui::Ui, t: &Tokens, icon: Icon, name: &str, hint: &str, buttons: impl FnOnce(&mut egui::Ui)) {
    let picture = Some(controls::Tile::Kind(icon, t.text_muted));
    controls::Entry { picture, name, hint, whole: true, say: None }.show(ui, t, buttons);
}

/// **Place**, with what it does; or why it can't.
fn place_button(ui: &mut egui::Ui, t: &Tokens, hover: Result<&str, &str>) -> bool {
    let button = controls::button("Place").size(Size::Card).enabled(hover.err()).show(ui, t);
    hover.map_or(button.clone(), |hover| button.on_hover_text(hover)).clicked()
}

fn remove_button(ui: &mut egui::Ui, t: &Tokens, hover: &str) -> bool {
    controls::icon_button(ui, t, Icon::Trash, "Remove", None, Size::Card, false).on_hover_text(hover).clicked()
}

impl LibraryView {
    /// Lists the libraries again the next frame the panel shows.
    pub(super) fn reset(&mut self) {
        self.listed = None;
    }
}

/// One version the library keeps, as `library.list` describes it.
#[derive(Clone, Debug, Deserialize)]
struct Kept {
    technique: TechniqueId,
    version: u32,
    name: String,
    #[serde(default)]
    description: String,
    /// What it says and does, as a hash: two versions can have one number.
    content: String,
    /// Cards in it that name a Soul ID, which works only on the account that trained it.
    #[serde(default)]
    account_bound: usize,
}

#[derive(Deserialize)]
struct Listing {
    techniques: Vec<Kept>,
}

/// What the panel asked for, applied after it is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    /// Place the project's own version, by its canvas.
    Place(CanvasId),
    AddTemplate(nodecraft_engine::templates::catalog::Identity),
    RetrieveTemplate(nodecraft_engine::templates::catalog::Identity),
    /// `templates.update` (#954).
    UpdateTemplates,
    /// `templates.clear_cache`.
    ClearTemplates,
    /// Publish this canvas or the selection, or the next version of a technique from its canvas.
    Publish(Option<(TechniqueId, CanvasId)>),
    /// Keep the project's version in the library.
    Add(CanvasId),
    /// Place a version from the library.
    PlaceKept(TechniqueId, u32),
    Remove(TechniqueId, u32),
    /// Place a library shader's latest version.
    PlaceShader(String),
    /// Take a shader, every version, out of the library.
    RemoveShader(String),
    /// Ask before a removal (#1111); `Keep` answers no.
    Ask(Confirm),
    Keep,
}

impl NodeCraftApp {
    pub(super) fn toggle_techniques(&mut self) {
        self.library.open = !self.library.open;
        self.library.listed = None;
        self.library.confirm = None;
        self.library.to_templates = false;
    }

    /// Opens the panel at the starter templates, below whatever is kept here.
    pub(super) fn show_templates(&mut self) {
        self.library.browsers.tab = super::library_browsers::Tab::Library;
        if !self.library.open {
            self.toggle_techniques();
        }
        self.library.to_templates = true;
    }

    /// Whether this window keeps a technique library.
    fn has_library(&self) -> bool {
        self.session.enabled("library.list", &json!({})).is_ok()
    }

    /// The panel listing the project's published versions and the library's.
    pub(super) fn techniques_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        // A library import keeps going, and shows its progress, with the panel closed.
        #[cfg(not(target_arch = "wasm32"))]
        self.poll_library_import(ctx, t);
        if !self.library.open {
            return;
        }
        let identity = self.session.view_identity();
        let stamp = nodecraft_engine::templates::catalog::stamp(&self.session);
        if self.library.template_stamp != Some(stamp) || !self.library.template_owner.as_ref().is_some_and(|old| std::sync::Arc::ptr_eq(old, &identity)) {
            self.library.templates = None;
            self.library.template_owner = Some(identity);
            self.library.contents = Default::default();
            self.library.template_stamp = Some(stamp);
        }
        if self.library.templates.is_none() {
            self.library.templates = Some(
                self.session
                    .dispatch("template.list", &json!({}))
                    .map_err(|e| e.message)
                    .and_then(|value| serde_json::from_value(value).map_err(|_| "Starter templates could not be listed".into())),
            );
        }
        // The engine's own reason, shown on the disabled Update templates button (#1113).
        let fetch_reason = self.session.enabled("template.refresh", &json!({})).map_err(|error| error.message);
        let can_fetch_templates = fetch_reason.is_ok();
        let template_status = self.template_status();
        let template_waiting = self.template_fetch.as_ref().is_some_and(template_fetch::TemplateFetcher::waiting)
            || nodecraft_engine::templates::disk::is_clearing(&self.session)
            || nodecraft_engine::templates::disk::is_loading(&self.session);
        let can_clear_templates = !template_waiting
            && self.session.enabled("templates.clear_cache", &json!({})).is_ok()
            && nodecraft_engine::templates::catalog::cached(&self.session) > 0;
        let library = self.has_library();
        if library && self.library.listed.is_none() {
            self.library.listed = Some(self.list_library());
            self.library.shaders = self.library_shaders();
        }
        let mut own: Vec<(CanvasId, TechniqueId, u32, String, String)> = self
            .session
            .document()
            .canvases()
            .values()
            .filter_map(|canvas| {
                canvas
                    .technique_info()
                    .filter(|info| !info.retired)
                    .map(|info| (canvas.id(), info.id, info.version, info.name.clone(), info.description.clone()))
            })
            .collect();
        own.sort_by(|a, b| (&a.3, a.2).cmp(&(&b.3, b.2)));
        self.refresh_browser();
        let selected = self.browse_selected_card();
        let mut browse = None;
        let kept: &[Kept] = match &self.library.listed {
            Some(Ok(kept)) => kept,
            _ => &[],
        };
        // A number names one version in a project and one in the library, and going back to before a
        // version was published frees it here only: they can be two things.
        let revision = self.session.revision();
        if self.library.contents.0 != revision {
            self.library.contents = (revision, BTreeMap::new());
        }
        let mut same: BTreeMap<(TechniqueId, u32), bool> = BTreeMap::new();
        for (id, technique, version, ..) in &own {
            if let Some(kept) = kept.iter().find(|k| k.technique == *technique && k.version == *version)
                && let Some(canvas) = self.session.document().canvases().get(id)
            {
                let content = self.library.contents.1.entry(*id).or_insert_with(|| nodecraft_engine::library::content(canvas));
                same.insert((*technique, *version), *content == kept.content);
            }
        }
        let mut action = None;
        let mut open = self.library.open;
        // Escape answers a pending removal with Keep while its question is on screen, and is
        // consumed so the panels and popups drawn after this one don't also act on it.
        if self.library.confirm.is_some() && self.library.confirm_shown && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.library.confirm = None;
        }
        let confirm = self.library.confirm.clone();
        let mut confirm_focus = self.library.confirm_focus;
        let mut confirm_shown = false;
        let cached_templates = nodecraft_engine::templates::catalog::cached(&self.session);
        let width = t.side_panel_width.min(crate::floating::body_width(ctx, t));
        let panel = crate::floating::panel(ctx, "Techniques", egui::Id::new("nodecraft.techniques"), crate::floating::Home::RightTop, t);
        let panel = panel.open(&mut open).default_width(width);
        let publishable = self.can_publish();
        // The latest version of each, while the canvas it came from is here to be published again.
        let sources: Vec<(CanvasId, CanvasId)> = own
            .iter()
            .filter(|(_, technique, version, ..)| !own.iter().any(|other| other.1 == *technique && other.2 > *version))
            .filter_map(|(canvas, ..)| {
                let canvases = self.session.document().canvases();
                let source = canvases.get(canvas)?.technique_info()?.source.filter(|source| canvases.contains_key(source))?;
                Some((*canvas, source))
            })
            .collect();
        let mut tab = self.library.browsers.tab;
        let mut ticked = self.library.browsers.ticked(&self.session, self.canvas);
        // The tabs stay above what scrolls, where there is the room.
        let pinned = crate::floating::roomy(ctx, t);
        let footer_below = ticked.is_some();
        let mut rest = |ui: &mut egui::Ui| {
            if self.library.browsers.tab != super::library_browsers::Tab::Library {
                browse = super::library_browsers::show(ui, t, &mut self.library.browsers, &mut self.previews, &self.session, self.canvas, selected);
                return;
            }
            controls::section_head(ui, t, "This project", "");
            if own.is_empty() {
                controls::note(ui, t, "Nothing published yet. A Technique packs wired cards into one, to use again or open as an app.");
            }
            for (canvas, technique, version, name, description) in &own {
                let name = format!("{} · v{version}", sheet_view::line(name));
                kept_row(ui, t, Icon::Technique, &name, &about(description), |ui| {
                    if library {
                        const COPY: &str = "Keep a copy for every project, without its example results";
                        let kept = same.get(&(*technique, *version));
                        let (icon, label, why_not) = match kept {
                            Some(true) => (Icon::Check, "In library", COPY),
                            Some(false) => (Icon::Plus, "Add to library", "The library has another version of this number, and keeps it"),
                            None => (Icon::Plus, "Add to library", COPY),
                        };
                        let add = ui.add_enabled_ui(kept.is_none(), |ui| controls::icon_button(ui, t, icon, label, None, Size::Card, false)).inner;
                        if add.on_hover_text(COPY).on_disabled_hover_text(why_not).clicked() {
                            action = Some(Action::Add(*canvas));
                        }
                    }
                    if place_button(ui, t, Ok("A card running this version, in the middle of the view")) {
                        action = Some(Action::Place(*canvas));
                    }
                    if let Some(source) = sources.iter().find(|(published, _)| published == canvas).map(|(_, source)| *source)
                        && controls::icon_button(ui, t, Icon::Publish, "Publish new version…", None, Size::Card, false).clicked()
                    {
                        action = Some(Action::Publish(Some((*technique, source))));
                    }
                });
                if library && same.get(&(*technique, *version)) == Some(&false) {
                    let other = format!("The library has a different version {version}, so this one can't be added. The next version you publish can.");
                    controls::standing(ui, t, Icon::Info, t.text_muted, &other);
                }
            }
            controls::entry_buttons(ui, t, |ui| {
                let why_not = publishable.as_ref().err().map(String::as_str);
                let publish = controls::button(super::publish_technique::LABEL).size(Size::Card).icon(Icon::Publish).enabled(why_not).show(ui, t);
                if publish.on_hover_text("The selected cards, or this whole canvas when fewer than two are selected").clicked() {
                    action = Some(Action::Publish(None));
                }
            });
            controls::section_head(ui, t, "Library", "");
            match &self.library.listed {
                _ if !library => {
                    controls::note(ui, t, "The technique library isn't available here.");
                }
                Some(Err(error)) => {
                    crate::feedback::inline_error(ui, t, error);
                }
                Some(Ok(kept)) if kept.is_empty() => {
                    controls::note(ui, t, "The library is empty. Add a version to use it in other projects.");
                }
                _ => {}
            }
            for k in kept {
                const TAKEN_OUT: &str = "Take it out of the library; projects that placed it keep their copy";
                if confirm == Some(Confirm::Technique(k.technique, k.version)) {
                    let question = format!("Remove {} v{}?", sheet_view::line(&k.name), k.version);
                    confirm_shown = true;
                    action = confirm_row(ui, &question, "Projects that placed it keep their copy.", &mut confirm_focus, t)
                        .map(|remove| if remove { Action::Remove(k.technique, k.version) } else { Action::Keep })
                        .or(action.take());
                    continue;
                }
                let name = format!("{} · v{}", sheet_view::line(&k.name), k.version);
                let here = same.get(&(k.technique, k.version)).copied();
                kept_row(ui, t, Icon::Technique, &name, &about(&k.description), |ui| {
                    if remove_button(ui, t, TAKEN_OUT) {
                        action = Some(Action::Ask(Confirm::Technique(k.technique, k.version)));
                    }
                    let hint = match here {
                        Some(true) => Ok("This project has this version; a card running it, in the middle of the view"),
                        Some(false) => Err("This project has another version of this number, and can't hold both"),
                        None => Ok("Copy this version into the project, and a card running it in the middle of the view"),
                    };
                    if place_button(ui, t, hint) {
                        action = Some(Action::PlaceKept(k.technique, k.version));
                    }
                });
                if here == Some(false) {
                    let other = format!("Not the version {} this project has. Place it in another project.", k.version);
                    controls::standing(ui, t, Icon::Info, t.text_muted, &other);
                }
                if k.account_bound > 0 {
                    let bound = "Uses a Higgsfield Soul ID: it runs only on the account that trained it, in any project";
                    controls::standing(ui, t, Icon::Lock, t.text_muted, bound);
                }
            }
            if let Some(listing) = &self.library.shaders {
                controls::section_head(ui, t, "Shaders", "");
                let shaders: &[(String, u32)] = match listing {
                    Ok(shaders) => shaders,
                    Err(error) => {
                        crate::feedback::inline_error(ui, t, error);
                        &[]
                    }
                };
                if listing.is_ok() && shaders.is_empty() {
                    controls::note(ui, t, "No shaders saved yet. Save one from a custom shader card's editor.");
                }
                for (name, latest) in shaders {
                    if confirm.as_ref() == Some(&Confirm::Shader(name.clone())) {
                        let question = format!("Remove {} and its versions?", sheet_view::line(name));
                        confirm_shown = true;
                        action = confirm_row(ui, &question, "Cards placed from it keep their shader.", &mut confirm_focus, t)
                            .map(|remove| if remove { Action::RemoveShader(name.clone()) } else { Action::Keep })
                            .or(action.take());
                        continue;
                    }
                    kept_row(ui, t, Icon::Wand, &format!("{} · v{latest}", sheet_view::line(name)), "", |ui| {
                        if remove_button(ui, t, "Take it and its versions out of the library; cards placed from it keep their shader") {
                            action = Some(Action::Ask(Confirm::Shader(name.clone())));
                        }
                        if place_button(ui, t, Ok("A custom shader card with its latest version, in the middle of the view")) {
                            action = Some(Action::PlaceShader(name.clone()));
                        }
                    });
                }
            }
            let listing = match &self.library.templates {
                Some(Ok(listing)) if !listing.templates.is_empty() => listing,
                Some(Err(error)) => {
                    crate::feedback::inline_error(ui, t, error);
                    return;
                }
                _ => return,
            };
            let templates = controls::section_head(ui, t, "Starter templates", "").rect;
            const BUSY: &str = "Templates are being updated, read or cleared; wait for it to finish";
            const CLEARS: &str = "Remove downloaded templates from this computer. Bundled templates and templates in your projects stay.";
            controls::note(
                ui,
                t,
                "Bundled examples work offline. Downloaded ones are verified and kept on this computer; adding one copies it into your project.",
            );
            controls::entry_buttons(ui, t, |ui| {
                let why_not = if template_waiting { Some(BUSY) } else { fetch_reason.as_ref().err().map(String::as_str) };
                let update = controls::button("Update templates").size(Size::Card).icon(Icon::Download).enabled(why_not).show(ui, t);
                if update
                    .on_hover_text(
                        "Download new and changed templates from the NodeCraft templates repository. Each is checked against its published digest before it is kept.",
                    )
                    .clicked()
                {
                    ui.ctx().request_repaint();
                    action = Some(Action::UpdateTemplates);
                }
                let why_not = (!can_clear_templates).then_some(if template_waiting { BUSY } else { "Nothing has been downloaded yet" });
                let clear = controls::button("Clear downloaded").look(Look::Quiet).size(Size::Card).enabled(why_not).show(ui, t);
                if clear.on_hover_text(CLEARS).clicked() {
                    action = Some(Action::Ask(Confirm::ClearTemplates));
                }
            });
            if confirm == Some(Confirm::ClearTemplates) && can_clear_templates {
                let question = match cached_templates {
                    1 => "Clear 1 downloaded template?".to_owned(),
                    n => format!("Clear {n} downloaded templates?"),
                };
                confirm_shown = true;
                action = confirm_row(ui, &question, CLEARS, &mut confirm_focus, t)
                    .map(|remove| if remove { Action::ClearTemplates } else { Action::Keep })
                    .or(action.take());
            }
            controls::standing(ui, t, if template_waiting { Icon::Clock } else { Icon::Info }, t.text_muted, &template_status.0);
            if let Some(problem) = &template_status.1 {
                crate::feedback::inline_error(ui, t, problem);
            }
            ui.add_space(t.space_xs);
            let room = ui.available_width();
            let find = controls::search_field(ui, t, &mut self.library.template_query, "Find a template", 200, room).rect;
            if std::mem::take(&mut self.library.to_templates) {
                // From their head on; in a low window from the search on, so that some of them are in sight.
                let low = find.bottom() - templates.top() > ui.clip_rect().height() * 0.6;
                ui.scroll_to_rect_animation(if low { find } else { templates }, Some(egui::Align::TOP), egui::style::ScrollAnimation::none());
            }
            ui.add_space(t.space_xs);
            let query = self.library.template_query.to_lowercase();
            for entry in listing.templates.iter().filter(|entry| {
                query.is_empty() || entry.title.to_lowercase().contains(&query) || entry.features.iter().any(|feature| feature.contains(&query))
            }) {
                let added = self.session.document().canvases().contains_key(&entry.canvas);
                let identity = nodecraft_engine::templates::catalog::Identity::from(entry);
                let available = listing.available(entry);
                const ADDED: &str = "Open this canvas from Canvases; duplicate its cards for another copy";
                let (label, hover) = if added {
                    ("In project", ADDED)
                } else if available {
                    ("Add template", "Add this exact version as a new canvas; save its assets with your project. Undo removes the addition.")
                } else {
                    ("Retrieve template", "Retrieve and verify this exact version without adding or running it. It stays available for this project session.")
                };
                let why_not = if added {
                    Some(ADDED)
                } else if available || can_fetch_templates {
                    None
                } else {
                    Some(fetch_reason.as_ref().err().map_or("This window can't download templates; only bundled ones can be added", String::as_str))
                };
                kept_row(ui, t, Icon::File, &format!("{} · v{}", entry.title, entry.version), &entry.description, |ui| {
                    if controls::button(label).size(Size::Card).enabled(why_not).show(ui, t).on_hover_text(hover).clicked() {
                        ui.ctx().request_repaint();
                        action = Some(if available { Action::AddTemplate(identity) } else { Action::RetrieveTemplate(identity) });
                    }
                });
            }
        };
        let body = |ui: &mut egui::Ui| {
            controls::segmented(ui, t, "Show", &mut tab, &super::library_browsers::Tab::ALL.map(|tab| (tab, tab.label())));
            ui.add_space(t.space_xs);
            match (pinned, footer_below) {
                (false, _) => rest(ui),
                (true, true) => crate::floating::scrolled(ui, f32::INFINITY, t, &mut rest),
                (true, false) => crate::floating::to_the_end(ui, t, &mut rest),
            }
        };
        panel.vscroll(!pinned).show_with(ctx, body, ticked.as_mut().map(|ticked| |ui: &mut egui::Ui| ticked.show(ui, t)));
        if let Some(ticked) = ticked {
            if ticked.clear {
                self.library.browsers.clear_picks();
            }
            browse = browse.or(ticked.action);
        }
        if tab != self.library.browsers.tab {
            self.library.browsers.tab = tab;
            ctx.request_repaint();
        }
        self.library.open = open;
        self.library.confirm_focus = confirm_focus;
        self.library.confirm_shown = confirm_shown;
        // A question whose row wasn't drawn (another tab, the item gone, clearing no longer
        // possible) is dropped rather than left waiting.
        if !confirm_shown {
            self.library.confirm = None;
        }
        if !open {
            self.library.confirm = None;
        }
        if let Some(action) = action {
            self.library_action(action, t);
        }
        if let Some(browse) = browse {
            self.browse_action(browse, t);
        }
    }

    /// The Starter templates status line (#954): what the last update did, or that the bundled
    /// set is in use; and the first cache problem, if any.
    fn template_status(&self) -> (String, Option<String>) {
        let waiting = self.template_fetch.as_ref().is_some_and(template_fetch::TemplateFetcher::waiting);
        let line = if nodecraft_engine::templates::disk::is_clearing(&self.session) {
            "Removing downloaded templates…".to_owned()
        } else if nodecraft_engine::templates::disk::is_loading(&self.session) {
            "Reading downloaded templates…".to_owned()
        } else if waiting {
            "Updating templates…".to_owned()
        } else if self.template_fetch.is_none() || self.session.enabled("templates.update", &json!({})).is_err() {
            "Bundled templates only: this window can't download templates.".to_owned()
        } else {
            match nodecraft_engine::templates::update::last(&self.session) {
                Some(outcome) => nodecraft_engine::templates::update::notice(&outcome),
                None => "Using the bundled templates. Update to get new and changed ones.".to_owned(),
            }
        };
        let problems = nodecraft_engine::templates::disk::problems(&self.session);
        let problem = problems.first().map(|first| match problems.len() {
            1 => format!("Template cache: {first}"),
            n => format!("Template cache: {first} (and {} more)", n.saturating_sub(1)),
        });
        (line, problem)
    }

    fn list_library(&mut self) -> Result<Vec<Kept>, String> {
        let listed = self.session.dispatch("library.list", &json!({})).map_err(|error| error.message)?;
        serde_json::from_value::<Listing>(listed).map(|listing| listing.techniques).map_err(|_| "The library's list couldn't be read.".to_owned())
    }

    fn library_action(&mut self, action: Action, t: &Tokens) {
        match action {
            Action::Ask(confirm) => {
                self.library.confirm = Some(confirm);
                self.library.confirm_focus = true;
                return;
            }
            Action::Keep => {
                self.library.confirm = None;
                return;
            }
            Action::Remove(..) | Action::RemoveShader(_) | Action::ClearTemplates => self.library.confirm = None,
            _ => {}
        }
        let result = match action {
            Action::Ask(_) | Action::Keep => Ok(()),
            Action::Publish(None) => {
                self.publish_canvas(None);
                return;
            }
            Action::Publish(Some((technique, source))) => {
                if self.open_publishing(source, Vec::new(), Some(technique)) {
                    self.open_canvas(source);
                }
                return;
            }
            Action::UpdateTemplates => self.session.dispatch("templates.update", &json!({})).map(|_| ()),
            Action::ClearTemplates => self.session.dispatch("templates.clear_cache", &json!({})).map(|_| ()),
            Action::RetrieveTemplate(ref identity) => {
                self.session.dispatch("template.retrieve", &json!({"id":identity.id,"version":identity.version,"blake3":identity.blake3})).map(|_| ())
            }
            Action::AddTemplate(ref identity) => {
                self.session.dispatch("template.add", &json!({"id":identity.id,"version":identity.version,"blake3":identity.blake3})).and_then(|value| {
                    let canvas = serde_json::from_value(value.get("canvas").cloned().unwrap_or(Json::Null))
                        .map_err(|_| Error::new(ErrorKind::Internal, "The template canvas could not be opened"))?;
                    self.open_canvas(canvas);
                    Ok(())
                })
            }
            Action::Place(version) => self.place_technique(t, "technique.place", json!({"version": version})),
            Action::PlaceKept(technique, version) => ids::random_id(|bytes| self.session.document().canvases().contains_key(&CanvasId::from_bytes(*bytes)))
                .map(CanvasId::from_bytes)
                .and_then(|copy| self.place_technique(t, "library.place", json!({"technique": technique, "version": version, "copy": copy}))),
            Action::Add(canvas) => self.session.dispatch("library.add", &json!({"canvas": canvas})).map(|_| ()),
            Action::Remove(technique, version) => self.session.dispatch("library.remove", &json!({"technique": technique, "version": version})).map(|_| ()),
            Action::PlaceShader(ref name) => self.place_technique(t, "shader.place", json!({"name": name})),
            Action::RemoveShader(ref name) => self.session.dispatch("library.remove_shader", &json!({"name": name})).map(|_| ()),
        };
        // What the library holds may have changed, even for a refused request (another window).
        if !matches!(action, Action::Place(_)) {
            self.library.listed = None;
        }
        match result {
            Ok(()) => self.notice = None,
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }

    /// Dispatches `command` (`technique.place`, `library.place` or `shader.place`) with `params` for a new node
    /// centred in the view, and selects it.
    pub(super) fn place_technique(&mut self, t: &Tokens, command: &str, mut params: Json) -> Result<(), Error> {
        let usable = self.usable_canvas(t);
        let centre = self.view.to_world(self.viewport.min, usable.center());
        if !canvas::valid_rect(usable) || !centre.is_finite() {
            return Err(Error::new(ErrorKind::Conflict, "There is no canvas space to place it in."));
        }
        let id = ids::node_id(self.session.document(), ("library-place", self.session.revision()))
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "Couldn't make an ID for the new card; try again."))?;
        let pos = json!({"x": centre.x, "y": centre.y});
        let fields = params.as_object_mut().ok_or_else(|| Error::new(ErrorKind::Internal, "placing needs its parameters"))?;
        fields.insert("canvas".into(), json!(self.canvas));
        fields.insert("id".into(), json!(id));
        fields.insert("pos".into(), pos);
        self.centered_command(command, &mut params, id)?;
        Ok(())
    }
}
