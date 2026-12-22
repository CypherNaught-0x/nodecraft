//! The list of keyboard shortcuts, and opening it and the quick-add palette when asked. The list
//! is read from the commands' and node kinds' own metadata, so it can't fall behind them; only the
//! keys the canvas handles itself are written out here.
use super::*;
use nodecraft_engine::shell_view_cmds::{PALETTE, View};

pub(super) const PANEL_ID: &str = "nodecraft.shortcuts";

/// Keys of the canvas that belong to no command: the clipboard's events, zoom and focus.
const CANVAS_KEYS: [(&str, &str); 12] = [
    ("Select all cards", "Command+A"),
    ("Copy the selected cards", "Command+C"),
    ("Cut the selected cards", "Command+X"),
    ("Paste", "Command+V"),
    ("Duplicate the selected cards", "Command+D"),
    ("Rename the focused card", "F2"),
    ("Zoom to 100 %", "Command+0"),
    ("Zoom in", "Command+Plus"),
    ("Zoom out", "Command+Minus"),
    ("Start or finish a connection on a focused port", "Enter"),
    ("Disconnect a focused port", "Shift+Delete"),
    ("Close, cancel or clear the selection", "Escape"),
];

pub(super) struct Section {
    pub title: &'static str,
    /// What it does and its keys, as the engine writes them.
    pub rows: Vec<(String, Vec<String>)>,
}

impl NodeCraftApp {
    pub(super) fn shortcut_sections(&self) -> [Section; 3] {
        let mut commands: Vec<_> = self
            .session
            .registry()
            .specs()
            .filter_map(|spec| {
                let keys: Vec<String> = spec.shortcut.into_iter().chain(spec.alternate_shortcuts.iter().copied()).map(str::to_owned).collect();
                (!keys.is_empty()).then(|| (spec.label.to_owned(), keys))
            })
            .collect();
        commands.sort();
        let mut kinds: Vec<_> = self.session.kinds().descriptors().filter_map(|kind| Some((kind.label.clone(), vec![kind.quick_add.clone()?]))).collect();
        kinds.sort();
        let mut canvas: Vec<_> = CANVAS_KEYS.iter().map(|(what, key)| ((*what).to_owned(), vec![(*key).to_owned()])).collect();
        // The desktop window's own key: the browser has no agent sidebar.
        if cfg!(not(target_arch = "wasm32")) {
            canvas.push(("Show or hide the agent".to_owned(), vec!["Command+/".to_owned()]));
        }
        [
            Section { title: "Commands", rows: commands },
            Section { title: "Add a node under the pointer", rows: kinds },
            Section { title: "Canvas", rows: canvas },
        ]
    }

    /// Opens what a `view.*` command asked for since the last frame.
    fn open_asked_views(&mut self) {
        match self.asked_views.take() {
            Some(View::Shortcuts) => self.shortcuts_open = true,
            Some(View::Palette) if self.on_sheet() => self.notice = self.notices.warning("Open a canvas to add nodes or run its commands."),
            Some(View::Palette) => self.open_palette_in_middle(self.viewport),
            None => {}
        }
    }

    /// The palette's own shortcut, taken unless something else holds the keyboard.
    pub(super) fn palette_key(&mut self, ui: &egui::Ui) {
        let Some(shortcut) = self.session.registry().specs().find(|spec| spec.id == PALETTE).and_then(|spec| spec.shortcut) else { return };
        if ui.input_mut(|input| consume_shortcut(input, shortcut))
            && let Err(error) = self.session.dispatch(PALETTE, &json!({}))
        {
            self.notice = self.notices.error(error.message);
        }
        self.open_asked_views();
    }

    pub(super) fn shortcuts_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        self.open_asked_views();
        if self.tool_escape.take_if(|tool| *tool == ToolEscape::Shortcuts).is_some() {
            self.shortcuts_open = false;
        }
        if !self.shortcuts_open {
            return;
        }
        let sections = self.shortcut_sections();
        let mut open = true;
        crate::floating::panel(ctx, "Keyboard shortcuts", egui::Id::new(PANEL_ID), crate::floating::Home::CenterTop, t)
            .open(&mut open)
            .default_width(t.dialog_width)
            .vscroll(true)
            .show(ctx, |ui| {
                for section in &sections {
                    ui.label(egui::RichText::new(section.title).color(t.text).strong());
                    egui::Grid::new(section.title).num_columns(2).striped(true).spacing([t.card_padding * 2.0, t.control_gap]).show(ui, |ui| {
                        for (what, keys) in &section.rows {
                            let mut shown: Vec<String> = keys.iter().map(|key| crate::shortcut::format_shortcut(ctx, key)).collect();
                            // Two spellings can read the same on one platform (Command+F, Ctrl+F).
                            shown.dedup();
                            ui.label(shown.join(" or "));
                            ui.label(egui::RichText::new(what).color(t.text_muted));
                            ui.end_row();
                        }
                    });
                    ui.add_space(t.card_padding);
                }
            });
        self.shortcuts_open = open;
    }
}
