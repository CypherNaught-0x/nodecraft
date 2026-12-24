//! The sheet as a grid of its rows' results, to look through them.
use super::*;
use crate::controls::Look;
use crate::type_roles::Role;

impl NodeCraftApp {
    /// The rows the filter shows that have a result, as a grid of thumbnails with their status.
    /// Clicking a tile selects its row; a row run more than once steps through its results.
    pub(super) fn sheet_grid(&mut self, ui: &mut egui::Ui, t: &Tokens, rows: &Rows, shown: &[usize], actions: &mut Vec<Action>) {
        let tiles: Vec<(usize, &Row)> =
            shown.iter().filter_map(|index| rows.rows.get(*index).map(|row| (*index, row))).filter(|(_, row)| row.generation.is_some()).collect();
        let waiting = shown.len().saturating_sub(tiles.len());
        let note = match waiting {
            0 => None,
            1 => Some("1 row shown has no result yet.".to_owned()),
            n => Some(format!("{n} rows shown have no result yet.")),
        };
        if tiles.is_empty() {
            let (name, hint) =
                note.as_deref().map_or(("No rows match the filter.", "Try other words, or show all statuses."), |note| (note, "Run them to see them here."));
            controls::empty(ui, t, Icon::Image, name, hint, None);
            return;
        }
        if let Some(note) = note {
            controls::note(ui, t, &note);
            ui.add_space(t.space_s);
        }
        let gap = t.space_m;
        let room = ui.available_width();
        let columns = (((room + gap) / (t.sheet_thumbnail + gap)).floor() as usize).max(1);
        let foot = t.space_xs + t.card_row_height;
        let lines = tiles.len().div_ceil(columns);
        ui.spacing_mut().item_spacing = Vec2::splat(gap);
        egui::ScrollArea::vertical().id_salt("sheet_grid").auto_shrink([false, false]).show_rows(ui, t.sheet_thumbnail + foot, lines, |ui, range| {
            for line in range {
                let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), t.sheet_thumbnail + foot), Sense::hover());
                for (at, (index, row)) in tiles.iter().skip(line.saturating_mul(columns)).take(columns).enumerate() {
                    let corner = all.min + Vec2::new(at as f32 * (t.sheet_thumbnail + gap), 0.0);
                    let place = Rect::from_min_size(corner, Vec2::new(t.sheet_thumbnail, all.height()));
                    let mut tile = ui.new_child(egui::UiBuilder::new().id_salt(("sheet_tile", row.id)).max_rect(place));
                    self.sheet_tile(&mut tile, t, *index, row, actions);
                }
            }
        });
    }

    fn sheet_tile(&mut self, ui: &mut egui::Ui, t: &Tokens, index: usize, row: &Row, actions: &mut Vec<Action>) {
        let side = t.sheet_thumbnail;
        let number = index.saturating_add(1);
        let place = ui.max_rect();
        let rect = Rect::from_min_size(place.min, Vec2::splat(side));
        let response = ui.interact(rect, ui.id().with("picture"), Sense::click());
        let chosen = self.selection.contains(row.id);
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, chosen, format!("Row {number}")));
        let radius = f32::from(t.control_radius);
        ui.painter().rect_filled(rect, radius, t.prompt_fill);
        match &row.preview {
            Preview::Image(asset) => {
                let edge = side * ui.ctx().pixels_per_point();
                let assets = self.session.assets();
                let preview = self.previews.request_asset(ui.ctx(), asset.hash, edge, || assets.preview_read(asset));
                crate::card::show_tile_image(ui, rect.shrink(t.stroke_hairline), radius, &preview, t);
            }
            Preview::Text(text) => {
                // Below the badge.
                let words = rect.shrink(t.space_s).with_min_y(rect.top() + t.space_s * 2.0 + t.min_target);
                ui.put(words, egui::Label::new(Role::Hint.text(text, t.text)).wrap().selectable(false));
            }
            Preview::Nothing => {
                ui.put(rect.shrink(t.space_s), egui::Label::new(Role::Hint.text("Result", t.text_muted)).selectable(false));
            }
        }
        // The status badge, over the image's top-left corner.
        let (label, color) = state_badge(self.row_state(row), t);
        let words = controls::cut(ui, label, Role::Label.weight(500.0), side);
        let badge = Rect::from_min_size(rect.min + Vec2::splat(t.space_s), Vec2::new(words.size().x + t.space_s * 2.0, t.min_target));
        let said = ui.interact(badge, ui.id().with("badge"), Sense::hover());
        said.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label));
        ui.painter().rect_filled(badge, t.tile_radius, t.panel_fill);
        ui.painter().galley(badge.center() - words.size() / 2.0, words, color);

        let over = response.contains_pointer() && ui.is_enabled();
        let stroke = match (chosen, over) {
            (true, _) => egui::Stroke::new(t.stroke_strong, t.accent),
            (false, true) => egui::Stroke::new(t.stroke_hairline, t.card_stroke_hover),
            (false, false) => egui::Stroke::new(t.stroke_hairline, t.hairline),
        };
        ui.painter().rect_stroke(rect, radius, stroke, egui::StrokeKind::Inside);
        if chosen || over {
            controls::tick_box(ui, &response, rect.right_top() + Vec2::new(-1.0, 1.0) * (t.space_s + t.min_target / 2.0), Some(chosen), t);
        }
        controls::ring(ui, &response, rect, radius, t);
        if response.on_hover_text(line(&row.prompt)).clicked() {
            actions.push(Action::Toggle(row.id));
        }

        let foot = Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() + t.space_xs), place.max);
        let layout = egui::Layout::left_to_right(egui::Align::Center);
        ui.scope_builder(egui::UiBuilder::new().max_rect(foot).layout(layout), |ui| {
            ui.spacing_mut().item_spacing.x = t.space_xs;
            ui.label(Role::Hint.text(number.to_string(), t.text_muted));
            ui.add(egui::Label::new(Role::Hint.text(line(&row.prompt), t.text)).truncate().selectable(false));
        });
        self.sheet_steps(ui, t, number, rect, row, actions);
    }

    /// On the picture of a row that was run more than once: which result it is, and the ones before and after.
    fn sheet_steps(&self, ui: &mut egui::Ui, t: &Tokens, number: usize, picture: Rect, row: &Row, actions: &mut Vec<Action>) {
        let Some(position) = row.position.filter(|_| row.results > 1) else { return };
        let place = format!("{position} of {}", row.results);
        let wide = t.min_target * 2.0 + t.space_xs * 2.0 + controls::width_of(ui, &place, Role::Hint.weight(400.0)).ceil();
        let chip = Rect::from_min_max(picture.max - Vec2::splat(t.space_s) - Vec2::new(wide, t.min_target), picture.max - Vec2::splat(t.space_s));
        // The picture under it doesn't take what misses its buttons.
        ui.interact(chip, ui.id().with("steps"), Sense::click());
        ui.painter().rect_filled(chip, t.tile_radius, t.panel_fill);
        let layout = egui::Layout::left_to_right(egui::Align::Center);
        ui.scope_builder(egui::UiBuilder::new().max_rect(chip).layout(layout), |ui| {
            ui.spacing_mut().item_spacing.x = t.space_xs;
            let mut turn = |ui: &mut egui::Ui, icon, name: &str, about: &str, why_not: Option<&str>, newer| {
                if controls::small_tool(ui, t, icon, name, why_not).on_hover_text(about).clicked() {
                    actions.push(Action::Step(row.id, newer));
                }
            };
            let first = (position <= 1).then_some("This is the row's oldest result");
            turn(ui, Icon::Left, &format!("Previous result, row {number}"), "Show this row's older result", first, false);
            ui.label(Role::Hint.text(&place, t.text_muted));
            let last = (position >= row.results).then_some("This is the row's newest result");
            turn(ui, Icon::Right, &format!("Next result, row {number}"), "Show this row's newer result", last, true);
        });
    }

    /// What a sheet without rows shows: how to get some.
    pub(super) fn sheet_empty(&mut self, ui: &mut egui::Ui, t: &Tokens, actions: &mut Vec<Action>) {
        controls::empty(
            ui,
            t,
            Icon::Table,
            "No rows yet. Add one, then type its prompt.",
            "Or paste cells copied in a spreadsheet, or drop a CSV file here.",
            None,
        );
        let add = controls::button("Add row").look(Look::Primary).icon(Icon::Plus);
        let template = controls::button("From template").look(Look::Quiet).icon(Icon::Technique);
        let table = controls::button(header::TABLE).look(Look::Quiet).icon(Icon::Table);
        let about = "Write a prompt with {{variables}} and make one row per combination of their values";
        let ways = [(add, "Then type its prompt", Action::Add), (template, about, Action::Template), (table, header::TABLE_ABOUT, Action::Table)];
        let room = ui.available_width();
        let widths = ways.each_ref().map(|(button, ..)| button.width(ui, t));
        // Side by side, or under each other where there is no room for that.
        let row = widths.iter().sum::<f32>() + t.space_s * 2.0;
        let layout = if row <= room { egui::Layout::left_to_right(egui::Align::Center) } else { egui::Layout::top_down(egui::Align::Center) };
        let size = if row <= room { Vec2::new(room, t.control_height) } else { Vec2::new(room, (t.control_height + t.space_xs) * 3.0) };
        ui.allocate_ui_with_layout(size, layout, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(t.space_s, t.space_xs);
            if row <= room {
                ui.add_space((room - row) / 2.0);
            }
            for (button, about, action) in ways {
                if button.show(ui, t).on_hover_text(about).clicked() {
                    actions.push(action);
                }
            }
        });
    }
}

/// A grid tile's badge for a row in `state`.
fn state_badge(state: StatusFilter, t: &Tokens) -> (&'static str, egui::Color32) {
    match state {
        StatusFilter::Running => ("Running", t.accent_text),
        StatusFilter::Failed => ("Failed", t.danger),
        StatusFilter::Held => ("Held", t.stale),
        StatusFilter::Cancelled => ("Cancelled", t.text_muted),
        StatusFilter::OutOfDate => ("Out of date", t.stale),
        StatusFilter::Partial => ("Partial", t.stale),
        StatusFilter::Done => ("Done", t.text),
        StatusFilter::NotRun | StatusFilter::All => ("Not run", t.text_muted),
    }
}
