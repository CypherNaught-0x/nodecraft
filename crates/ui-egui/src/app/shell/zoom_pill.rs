//! The lower right corner of the canvas: the zoom pill, which shows the whole board, the selected
//! cards or 100 %, and the map above it, closed until it is opened. Where they are is
//! `crate::navigation::layout`; whether they may act, `crate::navigation` and `app/navigation.rs`.
use crate::controls::{self, Look, Size};
use crate::icons::Icon;
use crate::navigation::{Layout, Mapping, decorated_min};
use crate::theme::Tokens;
use egui::{Color32, Id, Rect, Vec2};

/// The layer the pill, and the one the map, draws in, on the canvas drawn by `canvas`.
pub(crate) fn ids(canvas: Id) -> [Id; 2] {
    [canvas.with("navigation_overlay"), canvas.with("navigation_map")]
}

/// One of the pill's buttons.
pub(crate) struct Button {
    /// What it dispatches; `reset` for 100 %, which is the shell's alone.
    pub id: &'static str,
    pub enabled: bool,
    /// It is off only while something else has the input, so it isn't dimmed.
    pub waits: bool,
}

fn face(id: &str, open: bool) -> Option<(Icon, &'static str, &'static str)> {
    match id {
        "canvas.minimap_toggle" => Some((Icon::Map, if open { "Hide map" } else { "Show map" }, "Shift+M")),
        "canvas.fit_all" => Some((Icon::Fit, "Fit all", "Shift+1")),
        "canvas.fit_selection" => Some((Icon::FitSelected, "Fit selected", "Shift+2")),
        _ => None,
    }
}

/// Draws the pill and returns what was pressed.
pub(crate) fn pill(ui: &egui::Ui, layout: &Layout, open: bool, zoom: f32, buttons: &[Button], t: &Tokens) -> Vec<&'static str> {
    let mut pressed = Vec::new();
    let [id, _] = ids(ui.id());
    super::bar(ui, id, layout.toolbar, t, |ui| {
        let around = (layout.toolbar.height() - t.card_row_height) / 2.0;
        let inside = egui::UiBuilder::new().max_rect(layout.toolbar.shrink(around)).layout(egui::Layout::left_to_right(egui::Align::Center));
        ui.scope_builder(inside, |ui| {
            for button in buttons {
                let response = crate::stock::waiting(ui, button.waits, |ui| {
                    ui.add_enabled_ui(button.enabled, |ui| match face(button.id, open) {
                        Some((icon, name, keys)) => controls::icon_button(ui, t, icon, name, Some(keys), Size::Panel, open && icon == Icon::Map),
                        None => {
                            let percent = (zoom * 100.0).round();
                            let (words, name) = (format!("{percent:.0} %"), format!("{percent:.0}%"));
                            let zoom = controls::button(words).name(&name).look(Look::Quiet).size(Size::Card);
                            zoom.at_least(ui.available_width()).show(ui, t).on_hover_text("Back to 100 %")
                        }
                    })
                    .inner
                });
                if response.clicked() {
                    pressed.push(button.id);
                }
            }
        });
    });
    pressed
}

/// What the map shows of the canvas.
pub(crate) struct Board<'a> {
    pub mapping: Option<Mapping>,
    /// Every card and the header of every collapsed field, in its colour; `true` beside that for only its
    /// outline, and at the end for a selected one.
    pub shapes: &'a [(Rect, (Color32, bool), bool)],
    /// The part of the canvas in the window.
    pub visible: Option<Rect>,
    /// Not every card's place is known.
    pub partial: bool,
    pub pan: bool,
}

/// Draws the map.
pub(crate) fn map(ui: &egui::Ui, layout: &Layout, board: &Board<'_>, t: &Tokens) {
    let [_, id] = ids(ui.id());
    let widget = ui.id().with("minimap");
    super::bar(ui, id, layout.map, t, |ui| {
        let sense = if board.pan { egui::Sense::click_and_drag() } else { egui::Sense::hover() };
        let response = ui.interact(layout.map, widget, sense);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, board.pan, "Minimap: click or drag to pan canvas"));
        // Inside the map: its painter clips at the edge.
        let painter = ui.painter_at(layout.map);
        if crate::focus::keyboard_focused(ui, &response) {
            crate::focus::paint_ring_inside(&painter, layout.map, f32::from(t.panel_radius), t);
        }
        let inside = painter.with_clip_rect(layout.map.shrink(t.space_xs));
        if let Some(mapping) = board.mapping {
            for (body, (color, outline), selected) in board.shapes {
                let rect = decorated_min(mapping.rect(*body), t.minimap_node_min);
                if *outline {
                    inside.rect_stroke(rect, t.space_xs / 2.0, egui::Stroke::new(t.stroke_hairline, *color), egui::StrokeKind::Inside);
                } else {
                    inside.rect_filled(rect, t.space_xs / 2.0, *color);
                }
                if *selected {
                    let edge = egui::Stroke::new(t.handle_stroke, t.accent);
                    inside.rect_stroke(rect.expand(t.stroke_hairline), t.space_xs / 2.0, edge, egui::StrokeKind::Outside);
                }
            }
            if let Some(visible) = board.visible {
                let edge = egui::Stroke::new(t.handle_stroke, t.text);
                inside.rect_stroke(mapping.rect(visible), t.space_xs, edge, egui::StrokeKind::Inside);
            }
        }
        if board.partial {
            let words = egui::Rect::from_center_size(layout.map.center(), layout.map.size() - Vec2::splat(t.space_l));
            let why = crate::type_roles::Role::Hint.text("Some node geometry is unavailable", t.text);
            ui.put(words, egui::Label::new(why).wrap());
        }
    });
}
