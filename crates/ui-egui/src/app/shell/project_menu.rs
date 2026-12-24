//! The project menu (#1123), whose button is the project bar and still answers to "File": the popup
//! and the rows that the desktop's and the browser's menus share.
use super::super::*;
use super::entries::{Control, Entry, Group};
use super::{Frame, Room};
use crate::icons::Icon;

/// The start of a File menu frame (#1123), shared by the desktop and the browser: remembers in
/// `was_open` whether the menu was open as the frame began (so the File entry's click, which
/// also closes it as a click outside, doesn't reopen it) and takes a fresh Escape to close it,
/// so the key never reaches the canvas. Returns whether the menu was open.
pub(in crate::app) fn begin_file_menu(ctx: &egui::Context, open: &mut bool, was_open: &mut bool) -> bool {
    *was_open = *open;
    if *open && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        *open = false;
    }
    *was_open
}

/// Drops this frame's remaining input once the File menu (or a file dialog) has used it, so the
/// canvas drawn after it sees no keys, text, drops or scroll (#407, #1123).
pub(in crate::app) fn clear_menu_input(ctx: &egui::Context) {
    ctx.input_mut(|i| {
        i.events.clear();
        i.raw.events.clear();
        i.raw.dropped_files.clear();
        i.keys_down.clear();
        i.modifiers = egui::Modifiers::NONE;
        i.smooth_scroll_delta = egui::Vec2::ZERO;
    });
}

/// The File menu's popup id (#1123).
pub(in crate::app) fn file_popup_id() -> egui::Id {
    egui::Id::new("nodecraft.topbar.file")
}

/// The project menu (#1123), opening just below `anchor` (the project bar), on the screen and scrolling when the window is short. `open` is its open state;
/// clicking outside it or Escape clears it. Entries close it by clearing `open` themselves.
pub(in crate::app) fn file_popup<R>(ctx: &egui::Context, anchor: Rect, open: &mut bool, t: &Tokens, add: impl FnOnce(&mut egui::Ui) -> R) -> Option<R> {
    if !*open || !anchor.is_finite() {
        return None;
    }
    let screen = ctx.content_rect();
    // The menu frame's own margins and stroke sit outside the scrolled body: leave room for them
    // too, or a short window would push the menu up over File.
    let mut style = (*ctx.global_style()).clone();
    crate::stock::menu_rows(&mut style);
    let frame = egui::Frame::menu(&style).total_margin().sum().y;
    let gap = t.space_xs;
    let room = (screen.bottom() - anchor.bottom() - gap - t.space_s - frame).max(t.navigation_toolbar_height);
    let width = t.project_menu_width.min((screen.width() - t.navigation_margin * 2.0).max(t.navigation_toolbar_height));
    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::new("nodecraft.shell.project"));
    crate::stock::lasting_menu_popup(egui::Popup::new(file_popup_id(), ctx.clone(), anchor, layer))
        .kind(egui::PopupKind::Menu)
        .layout(egui::Layout::top_down_justified(egui::Align::Min))
        .gap(gap)
        .width(width)
        .open_bool(open)
        .show(|ui| {
            ui.set_min_width(width);
            ui.set_max_width(width);
            if width < t.project_menu_width {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            }
            // Asked for outright: a popup offers its content 400 points at most.
            egui::ScrollArea::vertical().max_height(room).min_scrolled_height(room).show(ui, add).inner
        })
        .map(|shown| shown.inner)
}

/// One File menu entry: its sign where it has one of its own, its label, its shortcut on the right as
/// this platform spells it (and in its accessible name), disabled with `blocked` as the reason when
/// project storage is unavailable.
pub(in crate::app) fn menu_item(ui: &mut egui::Ui, icon: Option<Icon>, label: &str, key: Option<&str>, blocked: Option<&str>, t: &Tokens) -> egui::Response {
    // A menu squeezed into a tiny window keeps the words; the shortcut is in the entry's name.
    let roomy = ui.available_width() >= t.file_menu_width / 2.0;
    let keys = key.filter(|_| roomy).map(|key| crate::shortcut::format_shortcut(ui.ctx(), key));
    let response = crate::controls::MenuRow { icon, name: label, keys: keys.as_deref(), why_not: blocked, ..Default::default() }.show(ui, t);
    let name = key.map_or_else(|| label.to_owned(), |key| crate::shortcut::with_shortcut(ui.ctx(), label, key));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, blocked.is_none(), name.as_str()));
    response
}

/// The menu's entry for the Project storage panel, which says how full it is once that matters.
pub(in crate::app) fn storage_item(ui: &mut egui::Ui, controls: &[Control], t: &Tokens) -> egui::Response {
    let full = controls.iter().find(|control| control.entry == Entry::File).and_then(|control| control.badge.as_deref());
    crate::controls::MenuRow { icon: Some(Icon::File), name: "Project storage…", detail: full, alert: true, ..Default::default() }
        .show(ui, t)
        .on_hover_text("How full this project is, and removing media nothing uses")
}

/// Whether [`storage_item`] stands in the menu itself: once it says how full the project is. Before that
/// it is needed rarely and stands under [`COPIES`], or the menu wouldn't fit a window 720 high.
pub(in crate::app) fn storage_matters(controls: &[Control]) -> bool {
    controls.iter().any(|control| control.entry == Entry::File && control.badge.is_some())
}

/// The File menu's entry for the Copy diagnostics panel.
pub(in crate::app) fn diagnostics_item(ui: &mut egui::Ui, t: &Tokens) -> egui::Response {
    menu_item(ui, Some(Icon::Info), "Copy diagnostics…", None, None, t).on_hover_text("Shows what a bug report needs, for you to read and copy")
}

/// The menus' entry for the window that saves many results at once, which says where they can go here (#1224).
pub(in crate::app) fn results_item(ui: &mut egui::Ui, t: &Tokens) -> egui::Response {
    menu_item(ui, Some(Icon::Download), RESULTS, None, None, t)
        .on_hover_text(format!("Save all history for the selected cards, or all cards when none are selected, {}", super::super::zip_places()))
}

/// What the menus call the window of workflow results; the palette leaves the ellipsis out.
pub(in crate::app) const RESULTS: &str = "Save workflow results…";

/// The project menu's own menus of what is needed rarely.
pub(in crate::app) const COPIES: &str = "Copies and backups";
pub(in crate::app) const HELP: &str = "Help";

/// What was chosen of [`shared_rows`].
#[derive(Default)]
pub(in crate::app) struct Chosen {
    pub entry: Option<Entry>,
    pub storage: bool,
    pub appearance: Option<(&'static str, serde_json::Value)>,
    pub diagnostics: bool,
    /// One of the zoom pill's, where the window has no room for it.
    pub view: Option<&'static str>,
}

impl Chosen {
    pub fn any(&self) -> bool {
        self.entry.is_some() || self.storage || self.appearance.is_some() || self.diagnostics || self.view.is_some()
    }
}

impl NodeCraftApp {
    /// What both menus have below the rows about files: what the rail and the run bar have no room for,
    /// what is set up once, how the window looks, and help, with `more` below the rest of that. Help has
    /// a menu of its own, so that all of this fits a window 720 high.
    pub(in crate::app) fn shared_rows(&self, ui: &mut egui::Ui, controls: &[Control], t: &Tokens, more: impl FnOnce(&mut egui::Ui)) -> Chosen {
        let Frame { room, fold, .. } = self.shell_frame();
        let mut chosen = Chosen::default();
        let mut rows = |ui: &mut egui::Ui, group| {
            if let Some(entry) = self.entry_rows(ui, controls, group, t) {
                chosen.entry = Some(entry);
            }
        };
        if controls.iter().any(|control| control.listed(room, fold, Group::Tools)) {
            ui.separator();
            rows(ui, Group::Tools);
        }
        ui.separator();
        let storage = storage_matters(controls) && storage_item(ui, controls, t).clicked();
        rows(ui, Group::Setup);
        ui.separator();
        rows(ui, Group::View);
        let view = if room == Room::Tiny && !self.on_sheet() { self.zoom_rows(ui, t) } else { None };
        let appearance = self.appearance_menu(ui);
        let mut diagnostics = false;
        ui.submenu(Icon::Info, HELP, t.file_menu_width, |ui| {
            rows(ui, Group::Help);
            diagnostics = diagnostics_item(ui, t).clicked();
            more(ui);
        });
        Chosen { storage, appearance, diagnostics, view, ..chosen }
    }

    /// What the zoom pill does, for a window with no room for that.
    fn zoom_rows(&self, ui: &mut egui::Ui, t: &Tokens) -> Option<&'static str> {
        let cards = self.session.document().canvases().get(&self.canvas).is_some_and(|canvas| !canvas.nodes().is_empty());
        let mut chosen = None;
        for (id, icon, label, key, why_not) in [
            ("canvas.fit_all", Some(Icon::Fit), "Fit all", Some("Shift+1"), (!cards).then_some("There are no cards yet")),
            ("canvas.fit_selection", Some(Icon::FitSelected), "Fit selected", Some("Shift+2"), self.selection.is_empty().then_some("Select a card first")),
            ("reset", None, "Zoom to 100 %", None, None),
        ] {
            if menu_item(ui, icon, label, key, why_not, t).clicked() {
                chosen = Some(id);
            }
        }
        chosen
    }

    /// The rows of one group of entries, in the order of `controls`. Returns the one chosen.
    pub(in crate::app) fn entry_rows(&self, ui: &mut egui::Ui, controls: &[Control], group: Group, t: &Tokens) -> Option<Entry> {
        let Frame { room, fold, .. } = self.shell_frame();
        let mut chosen = None;
        for control in controls.iter().filter(|control| control.listed(room, fold, group)) {
            if entry_row(ui, control, t).clicked() {
                chosen = Some(control.entry);
            }
        }
        chosen
    }

    pub(in crate::app) fn open_chosen(&mut self, chosen: Chosen, ctx: &egui::Context) {
        if chosen.storage {
            self.project_storage.open();
        }
        if let Some(choice) = chosen.appearance {
            self.set_appearance(choice);
        }
        if chosen.view.is_some() {
            self.shell.view_asked = chosen.view;
            ctx.request_repaint();
        }
        if chosen.diagnostics {
            self.open_diagnostics();
        }
        if let Some(entry) = chosen.entry {
            self.open_entry(entry, ctx);
        }
    }
}

/// An entry as a row of a menu.
pub(in crate::app) fn entry_row(ui: &mut egui::Ui, control: &Control, t: &Tokens) -> egui::Response {
    let name = control.name(ui.ctx());
    let keys =
        (control.entry == Entry::Settings && ui.available_width() >= t.file_menu_width / 2.0).then(|| crate::shortcut::format_shortcut(ui.ctx(), "Command+,"));
    let row = crate::controls::MenuRow {
        icon: Some(control.entry.icon()),
        name: control.entry.label(),
        say: Some(&name),
        keys: keys.as_deref(),
        detail: control.under_way.as_deref().or(control.badge.as_deref()),
        open: control.active,
        why_not: (!control.enabled).then_some(control.hint.as_str()),
        ..Default::default()
    };
    row.show(ui, t).on_hover_text(&control.hint)
}
