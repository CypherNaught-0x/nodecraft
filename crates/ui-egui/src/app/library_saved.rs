//! My library in the Assets tab (#96), and the row Import from URL is typed in.
//!
//! My library is the one every project of this person shares: "Save to My library" copies ticked
//! files into it (`library.save_assets`), its scope lists them (`library.saved`), and Place puts
//! them on the open canvas, copying their bytes into the project (`library.place_saved`), as one
//! undo step. Only a person saves or removes; nothing is added on its own.
use super::library_browsers::{Browse, Browsers, Pick, SavedPage, Tab, bounded, facts, kind_name, kind_tile, tick};
use super::*;
use crate::controls::{self, Look, Size};
use crate::icons::Icon;
use nodecraft_types::Blake3;

/// What the browser build says when Import from URL is asked for.
pub(super) const NO_URL_IMPORT: &str =
    "Importing from a web address needs the desktop app, which checks where the address leads. Download the file, then drop it on the canvas.";

/// `bytes` for people: "512 B", "1.4 MB", "1.0 GB".
pub(super) fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS.get(unit).copied().unwrap_or("TB"))
}

/// The Import from URL… button; it opens the row the address is typed in.
pub(super) fn url_button(ui: &mut egui::Ui, t: &Tokens, browsers: &mut Browsers, busy: bool) {
    let available = cfg!(not(target_arch = "wasm32"));
    let why_not = if available { busy.then_some("A file is being imported") } else { Some(NO_URL_IMPORT) };
    let button = controls::button("Import from URL…").size(Size::Card).enabled(why_not).show(ui, t);
    if button.on_hover_text("Fetch one image, video, sound, 3D model or PDF from a public https address; only its file name is kept").clicked() {
        browsers.url = if browsers.url.is_some() { None } else { Some(String::new()) };
    }
}

/// The address row, while it is open: the field, Import and Close, and why an address won't do.
pub(super) fn url_row(ui: &mut egui::Ui, t: &Tokens, browsers: &mut Browsers, busy: bool, action: &mut Option<Browse>) {
    let Some(address) = browsers.url.as_mut() else { return };
    // Checked once a frame; the row says why when it won't do.
    let refusal = nodecraft_engine::url_import::check(address).err().map(|error| format!("{}.", crate::palette::sentence(error.message.trim_end_matches('.'))));
    let said = refusal.as_deref().filter(|_| !address.trim().is_empty()).map(str::to_owned);
    ui.add_space(t.space_xs);
    let field = controls::Field { label: "Web address", error: said.as_deref(), empty: Some("https://example.com/photo.png"), ..Default::default() };
    let field = field.text(ui, t, address);
    let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let (mut submit, mut close) = (false, false);
    controls::entry_buttons(ui, t, |ui| {
        let why_not = if busy { Some("A file is being imported") } else { refusal.as_deref() };
        let import = controls::button("Import").size(Size::Card).enabled(why_not).show(ui, t);
        submit = (import.on_hover_text("Fetch it now; you can cancel while it downloads").clicked() || entered) && why_not.is_none();
        close = controls::button("Close").look(Look::Quiet).size(Size::Card).show(ui, t).clicked();
    });
    if submit {
        *action = Some(Browse::FetchUrl(bounded(address.trim(), nodecraft_engine::url_import::MAX_URL_CHARS * 4).to_owned()));
    }
    if submit || close {
        browsers.url = None;
    }
}

/// Over My library's list: how full it is, Refresh, and Repair when its index is damaged.
pub(super) fn header(ui: &mut egui::Ui, t: &Tokens, browsers: &mut Browsers, action: &mut Option<Browse>) {
    controls::note(ui, t, "Files you saved to use in any project.");
    let used = browsers.saved_page().map(|page| {
        let files = if page.entries == 1 { "1 file".to_owned() } else { format!("{} files", page.entries) };
        format!("{files} · {} of {}", size(page.used_bytes), size(page.max_bytes))
    });
    let row = controls::Entry { name: used.as_deref().unwrap_or("Reading…"), ..Default::default() };
    row.show(ui, t, |ui| {
        let refresh = controls::button("Refresh").icon(Icon::Retry).look(Look::Quiet).size(Size::Card).show(ui, t);
        if refresh.on_hover_text("Read My library again, with what other windows saved").clicked() {
            browsers.saved_stamp = browsers.saved_stamp.wrapping_add(1);
        }
    });
    if cfg!(target_arch = "wasm32") {
        controls::note(ui, t, "In the browser, My library lasts until the page is closed.");
    }
    let Some(page) = browsers.saved_page() else { return };
    if let Some(why) = &page.index_damaged {
        crate::feedback::inline_error(
            ui,
            t,
            &format!(
                "My library's index can't be read ({}). Repair keeps it aside and rebuilds the list from the saved files; their names are lost.",
                sheet_view::line(why)
            ),
        );
        controls::entry_buttons(ui, t, |ui| {
            let repair = controls::button("Repair").size(Size::Card).show(ui, t);
            if repair.on_hover_text("Rebuild My library's list from the files it kept; nothing is deleted").clicked() {
                *action = Some(Browse::RepairSaved);
            }
        });
    }
    if !page.damaged.is_empty() {
        let kept = format!("{} entries can't be used by this version of NodeCraft; they are kept as they are.", page.damaged.len());
        controls::standing(ui, t, Icon::Info, t.text_muted, &kept);
    }
}

/// My library's page: each entry with its tick, kind, origin and size, Place and Remove. It shows
/// the sign of its kind, not a thumbnail: the file isn't in the project until it is placed.
pub(super) fn list(
    ui: &mut egui::Ui,
    t: &Tokens,
    page: &SavedPage,
    picked: &std::collections::BTreeMap<String, Pick>,
    ticks: &mut Vec<(String, Option<Pick>)>,
    action: &mut Option<Browse>,
) {
    if page.total == 0 && page.index_damaged.is_none() {
        let empty = if page.entries > 0 {
            "Nothing in My library matches."
        } else {
            "Nothing saved yet. Tick assets or results in this project and press Save to My library."
        };
        controls::note(ui, t, empty);
    }
    for entry in &page.assets {
        let shows = format!("{} {}", entry.kind.map_or("File", kind_name), entry.name);
        let place = controls::button("Place").size(Size::Card);
        let column = place.width(ui, t) + t.space_s + t.min_target;
        let words = |ui: &mut egui::Ui| {
            let pick = Pick { tab: Tab::Assets, mine: true, save: None, place: None, export: None, asset: Some(entry.hash), result: None };
            tick(ui, t, picked, format!("saved:{}", entry.hash), &sheet_view::line(&entry.name), pick, ticks);
            let mut said = vec![entry.kind.map_or_else(|| entry.mime.essence().to_owned(), |kind| kind_name(kind).to_owned())];
            said.extend(entry.origin.iter().map(|origin| format!("from {}", sheet_view::line(origin))));
            said.push(size(entry.bytes));
            facts(ui, t, said.join(" · "));
        };
        controls::entry_row(ui, t, (kind_tile(t, entry.kind), &shows), column, words, |ui| {
            let remove = controls::icon_button(ui, t, Icon::Trash, "Remove from My library", None, Size::Card, false);
            if remove.on_hover_text("Take it out of My library; cards placed from it keep their own copy").clicked() {
                *action = Some(Browse::Unsave(vec![entry.hash]));
            }
            if place.show(ui, t).on_hover_text("A card holding it, in the middle of the view, copied into this project; one undo step").clicked() {
                *action = Some(Browse::PlaceSaved(vec![entry.hash]));
            }
        });
    }
}

/// The kind of [`saved_summary`]: an error when nothing was saved and some failed, a warning
/// when only some failed, a success otherwise.
fn saved_kind(result: &serde_json::Value) -> NoticeKind {
    let items = result["saved"].as_array().map(Vec::as_slice).unwrap_or_default();
    let failed = items.iter().filter(|item| item["state"] == "failed").count();
    match failed {
        0 if items.is_empty() => NoticeKind::Info,
        0 => NoticeKind::Success,
        failed if failed == items.len() => NoticeKind::Error,
        _ => NoticeKind::Warning,
    }
}

/// "2 saved · 1 already there · 1 failed: the file is missing from this project".
fn saved_summary(result: &serde_json::Value) -> String {
    let items = result["saved"].as_array().cloned().unwrap_or_default();
    let count = |state: &str| items.iter().filter(|item| item["state"] == state).count();
    let mut parts = Vec::new();
    for (state, said) in [("saved", "saved to My library"), ("already", "already in My library")] {
        let n = count(state);
        if n > 0 {
            parts.push(format!("{n} {said}"));
        }
    }
    let failed: Vec<String> = items
        .iter()
        .filter(|item| item["state"] == "failed")
        .map(|item| format!("{}: {}", sheet_view::line(item["name"].as_str().unwrap_or("a file")), item["reason"].as_str().unwrap_or("it wasn't saved")))
        .collect();
    if !failed.is_empty() {
        parts.push(format!("{} failed ({})", failed.len(), failed.join("; ")));
    }
    if parts.is_empty() { "Nothing was saved.".into() } else { parts.join(" · ") }
}

impl NodeCraftApp {
    /// Copies the ticked project files into My library, and says what became of each.
    pub(super) fn save_to_library(&mut self, hashes: Vec<Blake3>) -> Result<(), Error> {
        let items: Vec<serde_json::Value> = hashes.iter().map(|hash| json!({"hash": hash})).collect();
        let result = self.session.dispatch("library.save_assets", &json!({"items": items}))?;
        self.library.browsers.clear_picks();
        self.library.browsers.saved_stamp = self.library.browsers.saved_stamp.wrapping_add(1);
        self.notify(saved_kind(&result), saved_summary(&result));
        Ok(())
    }

    /// My library's entries as source cards in a grid centred in the view, selected.
    pub(super) fn place_saved(&mut self, t: &Tokens, hashes: Vec<Blake3>) -> Result<(), Error> {
        let mut fresh: Vec<NodeId> = Vec::with_capacity(hashes.len());
        for index in 0..hashes.len() {
            let id = ids::node_id(self.session.document(), ("library-saved", self.session.revision(), index))
                .filter(|id| !fresh.contains(id))
                .ok_or_else(|| Error::new(ErrorKind::Conflict, "Couldn't make IDs for the new cards; try again."))?;
            fresh.push(id);
        }
        let step = t.card_width + t.card_padding * 4.0;
        let columns = nodecraft_engine::library_attach_cmds::columns(hashes.len());
        let rows = hashes.len().div_ceil(columns);
        let at = self.free_corner(Vec2::new(step * columns as f32, self.source_step(step) * rows as f32))?;
        let items: Vec<serde_json::Value> = hashes.iter().map(|hash| json!({"hash": hash})).collect();
        let params = json!({"canvas": self.canvas, "items": items, "ids": fresh, "at": card::position(at, t), "step": step});
        self.session.dispatch("library.place_saved", &params)?;
        self.bring_into_view(&fresh);
        self.selection.replace(fresh.into_iter().collect());
        self.library.browsers.clear_picks();
        Ok(())
    }

    /// Rebuilds My library's damaged index, and says what it recovered.
    pub(super) fn repair_saved(&mut self) -> Result<(), Error> {
        let result = self.session.dispatch("library.repair_saved", &json!({}))?;
        self.library.browsers.saved_stamp = self.library.browsers.saved_stamp.wrapping_add(1);
        let kind = if result["repaired"] == true { NoticeKind::Success } else { NoticeKind::Info };
        self.notify(
            kind,
            if result["repaired"] == true {
                let (entries, kept) = (result["entries"].as_u64().unwrap_or_default(), result["kept"].as_u64().unwrap_or_default());
                let kept = if kept > 0 { format!("; {kept} it can't use were kept") } else { String::new() };
                format!(
                    "Rebuilt My library from {entries} intact files{kept}. The damaged index was kept as {}.",
                    sheet_view::line(result["kept_as"].as_str().unwrap_or("library.damaged.json"))
                )
            } else {
                "My library's index is fine; nothing was changed.".into()
            },
        );
        Ok(())
    }

    /// Takes entries out of My library.
    pub(super) fn unsave(&mut self, hashes: Vec<Blake3>) -> Result<(), Error> {
        let result = self.session.dispatch("library.unsave_assets", &json!({"hashes": hashes}))?;
        self.library.browsers.clear_picks();
        self.library.browsers.saved_stamp = self.library.browsers.saved_stamp.wrapping_add(1);
        let removed = result["removed"].as_u64().unwrap_or_default();
        self.notice =
            self.notices.success(if removed == 1 { "Removed 1 file from My library.".into() } else { format!("Removed {removed} files from My library.") });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::size;

    #[test]
    fn sizes_read_as_people_say_them() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(999), "999 B");
        assert_eq!(size(1_400_000), "1.4 MB");
        assert_eq!(size(1024 * 1024 * 1024), "1.1 GB");
        assert_eq!(size(u64::MAX), "18446744.1 TB");
    }
}
