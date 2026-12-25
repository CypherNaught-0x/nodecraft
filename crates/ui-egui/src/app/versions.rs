//! Versions: the states of the project kept under a name (`version.*`), with what changed since
//! each, going back to one, and opening one as a copy.
use super::*;
use crate::controls::{self, Field, Look, ObjectRow, Size, Tile};
use crate::feedback::inline_error;
use crate::icons::Icon;
use crate::type_roles::Role;
use nodecraft_graph::{MAX_VERSION_NAME_BYTES, MAX_VERSION_NOTE_BYTES, Version};
use nodecraft_types::VersionId;

/// A kept state of a project to open here as an unsaved copy: the command that opens it, what it
/// takes, and how messages name it, as in the middle of a sentence.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Kept {
    pub(super) command: &'static str,
    pub(super) params: serde_json::Value,
    pub(super) name: String,
}
impl Kept {
    /// The id of the earlier save this is, if it is one.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn earlier_save(&self) -> Option<&str> {
        self.id_for("file.restore_version")
    }
    /// The id of the recovery copy this is, if it is one.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) fn recovery_copy(&self) -> Option<&str> {
        self.id_for("recovery.open_copy")
    }
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    fn id_for(&self, command: &str) -> Option<&str> {
        self.params.get("id").and_then(serde_json::Value::as_str).filter(|_| self.command == command)
    }
}

/// What changed since a version, for the document revision it was said at.
type Since = ((VersionId, u64), Result<Vec<String>, String>);
/// The earlier saves of a file, for what the file held when they were listed.
type Saves = ((nodecraft_format::StorageLocation, Option<nodecraft_types::Blake3>), Result<Vec<Save>, String>);

/// An earlier save of the project's file, as `file.versions` says it.
#[derive(Clone, Debug, serde::Deserialize)]
struct Save {
    id: String,
    saved_ms: u64,
    cards: u32,
    canvases: u32,
    bytes: u64,
}

/// What the panel remembers between frames.
#[derive(Default)]
pub(super) struct VersionsPanel {
    pub(super) open: bool,
    /// The name being given to the project as it is now.
    name: String,
    /// The version whose details are shown, and whether they are to be scrolled into view.
    chosen: Option<VersionId>,
    reveal: bool,
    since: Option<Since>,
    saves: Option<Saves>,
    /// Asking whether to delete the earlier saves.
    forgetting: bool,
    /// The chosen version's name and note while they are being changed.
    renaming: Option<(String, String)>,
    /// Asking whether to delete the chosen version.
    deleting: bool,
    /// What went wrong with the last thing asked for.
    error: Option<String>,
    /// In the browser: a copy waiting for the person to let go of unsaved changes.
    #[cfg(target_arch = "wasm32")]
    asking: Option<Kept>,
}

/// What the person asked for in this frame.
enum Asked {
    Save,
    Choose(Option<VersionId>),
    Restore(VersionId),
    Open(Kept),
    Rename(VersionId, String, String),
    Delete(VersionId),
    Forget,
}

impl VersionsPanel {
    pub(super) fn open(&mut self) {
        *self = Self { open: true, ..Default::default() };
    }

    pub(super) fn toggle(&mut self) {
        if self.open {
            self.open = false;
        } else {
            self.open();
        }
    }

    /// Another project is in the window: nothing said about the last one holds.
    pub(super) fn replaced(&mut self) {
        *self = Self { open: self.open, ..Default::default() };
    }

    fn choose(&mut self, version: Option<VersionId>) {
        self.chosen = version;
        self.reveal = version.is_some();
        self.renaming = None;
        self.deleting = false;
        self.error = None;
    }
}

/// Now, in milliseconds since 1970.
fn now_ms() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    use std::time::{SystemTime, UNIX_EPOCH};
    #[cfg(target_arch = "wasm32")]
    use web_time::{SystemTime, UNIX_EPOCH};
    SystemTime::now().duration_since(UNIX_EPOCH).ok().and_then(|since| u64::try_from(since.as_millis()).ok()).unwrap_or(0)
}

/// `ms` since 1970 as "22 Dec 2026, 14:03", in local time.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn date(ms: u64) -> Option<String> {
    std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_millis(ms)).and_then(super::when::date)
}
/// [`date`] with the seconds.
#[cfg(not(target_arch = "wasm32"))]
fn exact_date(ms: u64) -> Option<String> {
    std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_millis(ms)).and_then(super::when::date_to_the_second)
}
#[cfg(target_arch = "wasm32")]
fn exact_date(ms: u64) -> Option<String> {
    Some(format!("{}:{:02}", date(ms)?, ms / 1000 % 60))
}
#[cfg(target_arch = "wasm32")]
pub(super) fn date(ms: u64) -> Option<String> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let date = js_sys::Date::new_0();
    date.set_time(ms as f64);
    let month = usize::try_from(date.get_month()).ok().and_then(|month| MONTHS.get(month))?;
    Some(format!("{} {month} {}, {:02}:{:02}", date.get_date(), date.get_full_year(), date.get_hours(), date.get_minutes()))
}

/// What each of `saves` is called: its date, with the seconds where others are of the same minute.
fn dates(saves: &[Save]) -> Vec<String> {
    let minutes: Vec<_> = saves.iter().map(|save| date(save.saved_ms)).collect();
    let alone = |minute: &Option<String>| minutes.iter().filter(|other| *other == minute).count() < 2;
    let name = |(save, minute): (&Save, &Option<String>)| if alone(minute) { minute.clone() } else { exact_date(save.saved_ms) };
    saves.iter().zip(&minutes).map(|save| name(save).unwrap_or_else(|| "Unknown date".into())).collect()
}

/// "12 cards", or "12 cards on 3 canvases".
fn holds(cards: u32, canvases: u32) -> String {
    match (cards, canvases) {
        (1, 0 | 1) => "1 card".to_owned(),
        (cards, 0 | 1) => format!("{cards} cards"),
        (cards, canvases) => format!("{cards} card{} on {canvases} canvases", if cards == 1 { "" } else { "s" }),
    }
}

/// "22 Dec 2026, 14:03 · 12 cards".
fn facts(version: &Version) -> String {
    let cards = holds(version.cards, version.canvases);
    // A version kept where there is no clock has no date.
    match (version.created_ms > 0).then(|| date(version.created_ms)).flatten() {
        Some(date) => format!("{date} · {cards}"),
        None => cards,
    }
}

impl NodeCraftApp {
    /// Draws the Versions panel while it is open.
    pub(super) fn versions_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        #[cfg(target_arch = "wasm32")]
        self.ask_before_copy(ctx, t);
        if !self.versions.open {
            return;
        }
        let versions: Vec<Version> = nodecraft_engine::version_cmds::newest_first(self.session.document()).into_iter().cloned().collect();
        if self.versions.chosen.is_some_and(|chosen| !versions.iter().any(|version| version.id == chosen)) {
            self.versions.choose(None);
        }
        self.say_what_changed();
        self.list_earlier_saves();
        let why_not_save = self.why_not_keep();
        let why = |id: &str, params: serde_json::Value| self.session.enabled(id, &params).err().map(|error| error.message);
        let chosen = self.versions.chosen.map(|id| Offers {
            restore: why("version.restore", json!({"id": id})),
            open: why("version.open", json!({"id": id, "discard_dirty": true})),
            change: why("version.delete", json!({"id": id})),
        });
        let why_not_open = why("file.restore_version", json!({"id": "1", "discard_dirty": true}));
        let mut open = true;
        let mut asked = None;
        let panel = &mut self.versions;
        crate::floating::panel(ctx, "Versions", egui::Id::new("nodecraft.versions"), crate::floating::Home::RightTop, t)
            .default_width(t.side_panel_width.min(crate::floating::body_width(ctx, t)))
            .open(&mut open)
            .show(ctx, |ui| {
                asked = body(ui, panel, &versions, why_not_save.as_deref(), chosen.as_ref(), t);
                if let Some(wanted) = earlier_saves(ui, panel, why_not_open.as_deref(), t) {
                    asked = Some(wanted);
                }
            });
        self.versions.open = open;
        if let Some(asked) = asked {
            self.versions_asked(ctx, asked);
            ctx.request_repaint();
        }
    }

    /// Why the project can't be kept as a version now.
    fn why_not_keep(&self) -> Option<String> {
        let name = self.versions.name.trim();
        if name.is_empty() {
            return Some("Give the version a name first".into());
        }
        self.session.enabled("version.save", &json!({"id": VersionId::from_bytes([0xff; 16]), "name": name})).err().map(|error| error.message)
    }

    /// Compares the chosen version with the project, once for each state of either.
    fn say_what_changed(&mut self) {
        let Some(id) = self.versions.chosen else { return };
        let at = (id, self.session.revision());
        if self.versions.since.as_ref().is_some_and(|(said, _)| *said == at) {
            return;
        }
        let since = self.session.dispatch("version.compare", &json!({"id": id})).map_err(|error| error.message).map(|since| {
            let lines = since.get("lines").and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
            lines.into_iter().filter_map(|line| line.as_str().map(str::to_owned)).collect()
        });
        self.versions.since = Some((at, since));
    }

    /// Lists the earlier saves of the project's file, again after each save.
    fn list_earlier_saves(&mut self) {
        let status = self.session.file_status();
        let Some(location) = status.location else {
            self.versions.saves = None;
            return;
        };
        // Its storage is with the save or open while that runs.
        let at = (location, self.session.saved_file());
        if status.operation.is_some() || self.versions.saves.as_ref().is_some_and(|(listed, _)| *listed == at) {
            return;
        }
        let saves = self.session.dispatch("file.versions", &json!({})).and_then(|mut found| {
            let saves = found.get_mut("versions").map(serde_json::Value::take).unwrap_or_default();
            serde_json::from_value(saves).map_err(|_| Error::new(ErrorKind::Internal, "the earlier saves couldn't be listed"))
        });
        self.versions.saves = Some((at, saves.map_err(|error| error.message)));
    }

    fn versions_asked(&mut self, ctx: &egui::Context, asked: Asked) {
        let fields = self.fields_uncommitted();
        if fields && matches!(asked, Asked::Save | Asked::Restore(_)) {
            self.versions.error = Some("Finish or discard the current field edits first.".into());
            return;
        }
        let result = match asked {
            Asked::Choose(version) => {
                self.versions.choose(version);
                return;
            }
            Asked::Open(kept) => {
                self.open_kept_here(ctx, kept);
                return;
            }
            Asked::Save => {
                let used = |id: &[u8; 16]| self.session.document().versions().contains_key(&VersionId::from_bytes(*id));
                ids::random_id(used).map(VersionId::from_bytes).and_then(|id| {
                    self.session.dispatch("version.save", &json!({"id": id, "name": self.versions.name.trim(), "at_ms": now_ms()}))?;
                    self.versions.name.clear();
                    self.versions.choose(Some(id));
                    Ok(())
                })
            }
            Asked::Restore(id) => self.session.dispatch("version.restore", &json!({"id": id, "at_ms": now_ms()})).map(|done| {
                let name = self.session.document().versions().get(&id).map(|version| version.name.clone()).unwrap_or_default();
                let kept = done.get("kept").is_some_and(|kept| !kept.is_null());
                let safe = if kept { " What was here before is kept as a version too." } else { "" };
                let private = done.get("private").and_then(serde_json::Value::as_array).map_or(0, Vec::len);
                let private = match private {
                    0 => "",
                    1 => " The canvas that came back is private. Turn that off under Share if the others should see it.",
                    _ => " The canvases that came back are private. Turn that off under Share for those the others should see.",
                };
                self.notify(NoticeKind::Success, format!("The project is back as “{name}” kept it.{safe}{private}"));
            }),
            Asked::Rename(id, name, note) => self.session.dispatch("version.rename", &json!({"id": id, "name": name, "note": note})).map(|_| {
                self.versions.renaming = None;
            }),
            Asked::Forget => self.session.dispatch("file.forget_versions", &json!({"confirm": true})).map(|_| {
                self.versions.forgetting = false;
                self.versions.saves = None;
            }),
            Asked::Delete(id) => self.session.dispatch("version.delete", &json!({"id": id})).map(|_| ()),
        };
        self.versions.error = result.err().map(|error| error.message);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn open_kept_here(&mut self, ctx: &egui::Context, kept: Kept) {
        self.open_kept(kept, ctx);
    }
    #[cfg(target_arch = "wasm32")]
    pub(super) fn open_kept_here(&mut self, ctx: &egui::Context, kept: Kept) {
        if !self.ready_to_leave(ctx, "opening a copy") {
            self.hold_open(super::held_open::Wanted::Copy(kept));
            return;
        }
        if self.web_unsaved() {
            self.versions.asking = Some(kept);
        } else {
            self.web_open_kept(&kept);
        }
    }

    /// Asks before a copy replaces a project with unsaved changes.
    #[cfg(target_arch = "wasm32")]
    fn ask_before_copy(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(kept) = self.versions.asking.clone() else { return };
        let id = egui::Id::new("nodecraft.versions.unsaved");
        let keys = crate::floating::answer_keys(ctx, id, None, crate::floating::Keys::EscapeOnly);
        let mut choice = keys.escape.then_some(false);
        crate::floating::ask(ctx, id, "Unsaved changes", t, |ui| {
            ui.label(egui::RichText::new(format!("Open {}? This project's unsaved changes will be lost.", kept.name)).color(t.text));
            self.remark_waiting(ui, t);
            crate::floating::answers(ui, t, |ui| {
                if controls::button("Discard and open").look(Look::DangerFinal).show(ui, t).clicked() {
                    choice = Some(true);
                }
                if controls::button("Cancel").look(Look::Quiet).show(ui, t).clicked() {
                    choice = Some(false);
                }
            });
        });
        if let Some(discard) = choice {
            self.versions.asking = None;
            if discard {
                self.web_open_kept(&kept);
            }
        }
    }
}

/// Why each thing can't be done with the chosen version now.
struct Offers {
    restore: Option<String>,
    open: Option<String>,
    /// Renaming or deleting it.
    change: Option<String>,
}

fn body(ui: &mut egui::Ui, panel: &mut VersionsPanel, versions: &[Version], why_not_save: Option<&str>, offers: Option<&Offers>, t: &Tokens) -> Option<Asked> {
    let mut asked = None;
    controls::note(ui, t, "Keep the project as it is under a name, and go back to it later. Media isn't copied, so a version takes little room.");
    ui.add_space(t.space_s);
    let field = Field { label: "Name", empty: Some("Before the client call"), limit: Some(MAX_VERSION_NAME_BYTES), ..Default::default() };
    let named = field.text(ui, t, &mut panel.name);
    let entered = named.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
    ui.add_space(t.space_xs);
    let save = controls::button("Save version").look(Look::Primary).enabled(why_not_save).show(ui, t);
    if save.clicked() || (entered && why_not_save.is_none()) {
        asked = Some(Asked::Save);
    }
    if let Some(error) = &panel.error {
        inline_error(ui, t, error);
    }
    let count = if versions.is_empty() { String::new() } else { versions.len().to_string() };
    controls::section_head(ui, t, "Named versions", &count);
    if versions.is_empty() {
        controls::note(ui, t, "No versions yet.");
    }
    for version in versions {
        let open = panel.chosen == Some(version.id);
        let row = ObjectRow {
            picture: Tile::Kind(Icon::Clock, t.text_muted),
            name: &version.name,
            hint: &facts(version),
            lit: open,
            low: true,
            ..Default::default()
        };
        if row.show(ui, t).clicked() {
            asked = Some(Asked::Choose((!open).then_some(version.id)));
        }
        if open && let Some(offers) = offers {
            let shown = ui.scope(|ui| {
                crate::floating::facts(ui, t, |ui| {
                    if let Some(wanted) = details(ui, panel, version, offers, t) {
                        asked = Some(wanted);
                    }
                })
            });
            if std::mem::take(&mut panel.reveal) {
                shown.response.scroll_to_me(None);
            }
        }
    }
    asked
}

/// The chosen version: what changed since, and what can be done with it.
fn details(ui: &mut egui::Ui, panel: &mut VersionsPanel, version: &Version, offers: &Offers, t: &Tokens) -> Option<Asked> {
    let mut asked = None;
    if let Some((name, note)) = &mut panel.renaming {
        Field { label: "Version name", limit: Some(MAX_VERSION_NAME_BYTES), ..Default::default() }.text(ui, t, name);
        Field { label: "Note", empty: Some("None"), limit: Some(MAX_VERSION_NOTE_BYTES), ..Default::default() }.text(ui, t, note);
        let mut done = false;
        crate::floating::answers(ui, t, |ui| {
            let why_not = name.trim().is_empty().then_some("Give the version a name");
            if controls::button("Rename").enabled(why_not).show(ui, t).clicked() {
                asked = Some(Asked::Rename(version.id, name.trim().to_owned(), note.clone()));
            }
            done = controls::button("Cancel").look(Look::Quiet).show(ui, t).clicked();
        });
        if done {
            panel.renaming = None;
        }
        return asked;
    }
    if panel.deleting {
        ui.add(egui::Label::new(Role::Hint.text(format!("Delete “{}”? Undo brings it back until the project is closed.", version.name), t.text)).wrap());
        crate::floating::answers(ui, t, |ui| {
            if controls::button("Delete version").look(Look::DangerFinal).show(ui, t).clicked() {
                asked = Some(Asked::Delete(version.id));
            }
            if controls::button("Keep").look(Look::Quiet).show(ui, t).clicked() {
                panel.deleting = false;
            }
        });
        return asked;
    }
    if !version.note.is_empty() {
        ui.add(egui::Label::new(Role::Hint.text(&version.note, t.text)).wrap());
    }
    let mut same = false;
    match panel.since.as_ref().map(|(_, since)| since) {
        Some(Ok(lines)) if lines.is_empty() => {
            same = true;
            controls::note(ui, t, "Nothing has changed since.");
        }
        Some(Ok(lines)) => {
            controls::note(ui, t, "Since then:");
            for line in lines {
                ui.add(egui::Label::new(Role::Hint.text(line, t.text)).wrap());
            }
        }
        Some(Err(why)) => {
            inline_error(ui, t, why);
        }
        None => {}
    }
    controls::entry_buttons(ui, t, |ui| {
        let why_not = same.then_some("The project is already as this version kept it").or(offers.restore.as_deref());
        let restore = controls::button("Restore").size(Size::Card).enabled(why_not).show(ui, t);
        if restore.on_hover_text("Put every canvas and card back as this version kept them. The project as it is now is kept as a version first.").clicked() {
            asked = Some(Asked::Restore(version.id));
        }
        let copy = controls::button("Open as copy").size(Size::Card).enabled(offers.open.as_deref()).show(ui, t);
        if copy.on_hover_text("Open it in this window as an unsaved project. This project's file stays as it is.").clicked() {
            let name = format!("“{}”", version.name);
            asked = Some(Asked::Open(Kept { command: "version.open", params: json!({"id": version.id}), name }));
        }
    });
    ui.horizontal(|ui| {
        if controls::button("Rename…").look(Look::Quiet).size(Size::Card).enabled(offers.change.as_deref()).show(ui, t).clicked() {
            panel.renaming = Some((version.name.clone(), version.note.clone()));
        }
        if controls::button("Delete…").look(Look::Quiet).size(Size::Card).enabled(offers.change.as_deref()).show(ui, t).clicked() {
            panel.deleting = true;
        }
    });
    asked
}

/// What the project's file held before each of its last saves.
fn earlier_saves(ui: &mut egui::Ui, panel: &mut VersionsPanel, why_not_open: Option<&str>, t: &Tokens) -> Option<Asked> {
    let mut asked = None;
    let (_, saves) = panel.saves.as_ref()?;
    let saves = match saves {
        // Nothing keeps them here, or nothing was saved over yet.
        Ok(saves) if saves.is_empty() => return None,
        Ok(saves) => saves,
        Err(why) => {
            controls::section_head(ui, t, "Earlier saves", "");
            inline_error(ui, t, why);
            return None;
        }
    };
    controls::section_head(ui, t, "Earlier saves", &saves.len().to_string());
    controls::note(ui, t, "What this project's file held before each save: the last ten, then one a day for a month.");
    for (save, name) in saves.iter().zip(dates(saves)) {
        let hint = format!("{} · {}", holds(save.cards, save.canvases), super::project_storage::amount(save.bytes));
        controls::Entry { name: &name, hint: &hint, ..Default::default() }.show(ui, t, |ui| {
            let open = controls::button("Open as copy").name(&format!("Open as copy, {name}")).size(Size::Card).enabled(why_not_open).show(ui, t);
            if open.on_hover_text("Open it in this window as an unsaved project. This project's file stays as it is.").clicked() {
                let said = format!("the save of {name}");
                asked = Some(Asked::Open(Kept { command: "file.restore_version", params: json!({"id": save.id}), name: said }));
            }
        });
    }
    if panel.forgetting {
        let bytes = saves.iter().fold(0u64, |sum, save| sum.saturating_add(save.bytes));
        ui.add(egui::Label::new(Role::Hint.text(format!("Delete these earlier saves ({}) for good?", super::project_storage::amount(bytes)), t.text)).wrap());
        crate::floating::answers(ui, t, |ui| {
            if controls::button("Delete for good").look(Look::DangerFinal).show(ui, t).clicked() {
                asked = Some(Asked::Forget);
            }
            if controls::button("Keep them").look(Look::Quiet).show(ui, t).clicked() {
                panel.forgetting = false;
            }
        });
    } else if controls::button("Delete earlier saves…").look(Look::Quiet).size(Size::Card).show(ui, t).clicked() {
        panel.forgetting = true;
    }
    asked
}

#[cfg(test)]
mod tests;
