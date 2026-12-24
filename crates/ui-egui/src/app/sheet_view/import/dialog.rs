//! The dialog between a table and a sheet: how the table is read, where each column goes, the first
//! rows as they would be, and the rows that can't be used, each with the reason.
use super::*;
use crate::controls::{Entry, Field, Look, MenuRow, Tile};
use crate::{feedback, floating};

const QUESTION: &str = "nodecraft.sheet.import";
const TITLE: &str = "Rows from a table";
/// How long reading may take before the wait is shown, in seconds.
const PATIENCE: f64 = 0.25;
/// Problems shown before the rest are folded away.
const PROBLEMS: usize = 4;
/// The most letters of a heading shown beside the place its column has.
const HEADING_CHARS: usize = 14;
/// Values of a column shown under its heading.
const VALUES: usize = 3;
const SPLITS: [(Split, &str); 4] =
    [(Split::Comma, "Commas"), (Split::Semicolon, "Semicolons"), (Split::Tab, "Tabs"), (Split::Line, "Nothing: each line is one prompt")];
const KINDS: [(&str, &str); 6] = [
    (generation::KIND, "Images"),
    (generation::TEXT_KIND, "Text"),
    (generation::VIDEO_KIND, "Videos"),
    (generation::AUDIO_KIND, "Audio"),
    (generation::MESH_KIND, "3D models"),
    (generation::STYLE_KIND, "Styles"),
];

/// What was pressed in the dialog.
#[derive(Default)]
struct Pressed {
    split: Option<Split>,
    headings: Option<bool>,
    kind: Option<&'static str>,
    template: Option<bool>,
    typed: bool,
    target: Option<(usize, Target)>,
    add: bool,
    close: bool,
}

impl NodeCraftApp {
    /// The dialog while a table waits for its answer. It owns the input, as every question does.
    pub(in crate::app) fn sheet_import_overlay(&mut self, ctx: &egui::Context) -> bool {
        self.poll_table(ctx);
        if self.sheet.import.draft.as_ref().is_some_and(|draft| draft.canvas != self.canvas) || !self.on_sheet() {
            // The sheet is gone: undone or removed by somebody else.
            self.sheet.import.draft = None;
            self.sheet.import.waits = None;
            return false;
        }
        let t = *self.theme.tokens();
        let id = egui::Id::new(QUESTION);
        let Some(mut draft) = self.sheet.import.draft.take() else { return self.reading_table(ctx, id, &t) };
        if draft.table.is_some() {
            self.check_table(&mut draft);
        }
        let field = id.with("template");
        // An open list takes both keys itself.
        let keys = if egui::Popup::is_any_open(ctx) {
            floating::Answer::default()
        } else {
            floating::answer_keys(ctx, id, Some(field), floating::Keys::EnterAndEscape)
        };
        let mut pressed = Pressed { add: keys.enter, close: keys.escape, ..Pressed::default() };
        // The title and the answers stay on the screen while the rest scrolls between them. A window too
        // small for that scrolls all of it.
        let room = Some(floating::question_height(ctx, &t) - t.toolbar_height * 2.5 - t.space_m).filter(|room| *room >= 3.0 * t.toolbar_height);
        let can = can_add(&draft);
        // A press beside the dialog doesn't leave it: what was set up here would be lost.
        floating::ask(ctx, id, TITLE, &t, |ui| {
            match room {
                Some(room) => floating::scrolled(ui, room, &t, |ui| contents(ui, &t, &mut draft, field, &mut pressed)),
                None => contents(ui, &t, &mut draft, field, &mut pressed),
            }
            floating::answers(ui, &t, |ui| {
                let words = match &can {
                    Ok(count) => format!("Add {}", rows_of(*count)),
                    Err(_) => "Add rows".to_owned(),
                };
                let why_not = can.as_ref().err().copied();
                pressed.add |= controls::button(words).look(Look::Primary).enabled(why_not).show(ui, &t).clicked();
                pressed.close |= controls::button("Cancel").show(ui, &t).clicked();
            });
        });
        if pressed.close {
            self.sheet.import.waits = None;
            ctx.request_repaint();
            return true;
        }
        if pressed.add && can.is_ok() && self.add_table(&mut draft) {
            ctx.request_repaint();
            return true;
        }
        self.apply_pressed(ctx, &mut draft, pressed);
        self.sheet.import.draft = Some(draft);
        true
    }

    fn apply_pressed(&mut self, ctx: &egui::Context, draft: &mut Draft, pressed: Pressed) {
        let mut changed = true;
        if let Some(split) = pressed.split.filter(|split| *split != draft.split) {
            self.split_table(ctx, draft, split);
        } else if let Some(headings) = pressed.headings {
            draft.headings = headings;
            self.guess_columns(draft, false);
        } else if let Some(kind) = pressed.kind {
            draft.kind = Some(kind);
            self.guess_columns(draft, false);
        } else if let Some(on) = pressed.template {
            draft.from_template = on;
            if on && draft.template.trim().is_empty() {
                draft.template = starting_template(draft);
            }
            self.settle_columns(draft);
            // What the template had is the prompt again; the other columns stay where they were put.
            let guess = draft.places.guess(draft.heads(), draft.rows(), draft.columns());
            if !on
                && let Some(prompt) = guess.iter().position(|target| *target == Target::Prompt)
                && let Some(own) = draft.targets.get_mut(prompt).filter(|own| **own == Target::Out)
            {
                *own = Target::Prompt;
                self.settle_columns(draft);
            }
        } else if pressed.typed {
            self.settle_columns(draft);
        } else if let Some((at, target)) = pressed.target {
            // A place takes one column: the one that had it is left out.
            for other in &mut draft.targets {
                if *other == target {
                    *other = Target::Out;
                }
            }
            if let Some(own) = draft.targets.get_mut(at) {
                *own = target;
            }
            self.settle_chosen(draft);
        } else {
            changed = false;
        }
        if changed {
            ctx.request_repaint();
        }
    }

    /// [`Self::settle_columns`] after a person placed a column: none is moved to another place for them.
    fn settle_chosen(&self, draft: &mut Draft) {
        let chosen = draft.targets.clone();
        self.settle_columns(draft);
        let kept: Vec<Target> = chosen.into_iter().zip(&draft.targets).map(|(own, now)| if *now == Target::Out { Target::Out } else { own }).collect();
        draft.targets = kept;
        draft.files = columns::leaves_files(&draft.targets, draft.heads(), draft.rows());
    }

    /// While the table is read: nothing at first, then the wait, which can be ended.
    fn reading_table(&mut self, ctx: &egui::Context, id: egui::Id, t: &Tokens) -> bool {
        let Some(Wait::Reading { name, since, .. }) = &self.sheet.import.waits else { return false };
        let left = PATIENCE - (ctx.input(|input| input.time) - since);
        if left > 0.0 {
            ctx.request_repaint_after(std::time::Duration::try_from_secs_f64(left).unwrap_or_default());
            return true;
        }
        let words = format!("Reading {name}\u{2026}");
        let keys = floating::answer_keys(ctx, id, None, floating::Keys::EscapeOnly);
        let mut close = keys.escape;
        floating::ask(ctx, id, TITLE, t, |ui| {
            controls::busy(ui, t, &words);
            floating::answers(ui, t, |ui| close |= controls::button("Cancel").show(ui, t).clicked());
        });
        if close {
            self.sheet.import.waits = None;
        }
        true
    }
}

/// How many rows can be added, or why none can.
fn can_add(draft: &Draft) -> Result<u64, &'static str> {
    match (&draft.table, draft.checked.as_ref().map(|(_, _, checked)| checked)) {
        (None, _) => Err("The table is still being read"),
        (Some(Err(_)), _) => Err("The table can\u{2019}t be read this way"),
        (_, Some(Ok(checked))) if checked.problem.is_none() && checked.count > 0 => Ok(checked.count),
        _ => Err("There is nothing to add yet; the dialog says why"),
    }
}

/// A template to start from: a variable for each column that has a name one can have and no other place.
fn starting_template(draft: &Draft) -> String {
    let heads = draft.heads().unwrap_or_default().iter();
    let free = heads.zip(&draft.targets).filter(|(_, target)| matches!(target, Target::Out | Target::Prompt));
    let mut seen = BTreeSet::new();
    let names = free.filter_map(|(heading, _)| columns::variable(heading)).filter(|name| seen.insert(name.to_lowercase()));
    names.take(8).map(|name| format!("{{{{{name}}}}}")).collect::<Vec<_>>().join(" ")
}

fn contents(ui: &mut egui::Ui, t: &Tokens, draft: &mut Draft, field: egui::Id, pressed: &mut Pressed) {
    ui.spacing_mut().item_spacing.y = t.space_s;
    let size = match &draft.table {
        Some(Ok(_)) => {
            let columns = draft.columns();
            let size = format!("{}, {columns} {}", rows_of(draft.rows().len() as u64), if columns == 1 { "column" } else { "columns" });
            // Said here too: the list of them may be out of sight.
            match &draft.checked {
                Some((_, _, Ok(checked))) if checked.unusable > 0 => format!("{size}, {} can\u{2019}t be used", checked.unusable),
                _ => size,
            }
        }
        Some(Err(_)) => String::new(),
        None => "Reading\u{2026}".to_owned(),
    };
    Entry { picture: Some(Tile::Kind(Icon::Table, t.text_muted)), name: &draft.name, hint: &size, ..Default::default() }.show(ui, t, |_| {});
    if draft.encoding == Some(Encoding::Windows1252) {
        controls::note(
            ui,
            t,
            "This file isn\u{2019}t Unicode, so it was read as Western European (Windows-1252). If letters look wrong, save it again as CSV UTF-8.",
        );
    }
    let shown = SPLITS.iter().find(|(split, _)| *split == draft.split).map_or("", |(_, name)| *name);
    let error = match &draft.table {
        Some(Err(error)) => Some(sentence(error)),
        _ => None,
    };
    Field { label: "What separates the columns", error: error.as_deref(), ..Default::default() }.choice(ui, t, shown, |ui| {
        for (split, name) in SPLITS {
            if (MenuRow { name, chosen: Some(split == draft.split), ..Default::default() }).show(ui, t).clicked() {
                pressed.split = Some(split);
                ui.close();
            }
        }
    });
    if !matches!(draft.table, Some(Ok(_))) {
        return;
    }
    let mut headings = draft.headings;
    if controls::checkbox(ui, t, "The first row is headings", &mut headings).changed() {
        pressed.headings = Some(headings);
    }
    if let Some(kind) = draft.kind {
        let shown = KINDS.iter().find(|(known, _)| *known == kind).map_or("", |(_, name)| *name);
        Field { label: "What the rows make", ..Default::default() }.choice(ui, t, shown, |ui| {
            for (known, name) in KINDS {
                if (MenuRow { name, chosen: Some(known == kind), ..Default::default() }).show(ui, t).clicked() {
                    pressed.kind = Some(known);
                    ui.close();
                }
            }
        });
    }
    let mut on = draft.from_template;
    if controls::checkbox(ui, t, "Write the prompts from a template", &mut on)
        .on_hover_text("One prompt for every row, with {{name}} where a column goes")
        .changed()
    {
        pressed.template = Some(on);
    }
    if draft.from_template {
        let field = Field {
            label: "Template",
            empty: Some("a {{colour}} mug on {{surface}}"),
            limit: Some(rows_template::MAX_TEMPLATE_BYTES),
            id: Some(field),
            ..Default::default()
        };
        pressed.typed |= field.text(ui, t, &mut draft.template).changed();
    }
    controls::section_head(ui, t, "Columns", "");
    for at in 0..draft.targets.len() {
        column(ui, t, draft, at, pressed);
    }
    if draft.kind.is_some() && draft.places.settings.is_empty() {
        controls::note(
            ui,
            t,
            "Settings belong to a model. To fill them, include a column with the model\u{2019}s name, or first add a row and choose its model.",
        );
    }
    if draft.files {
        controls::note(ui, t, "A table brings no pictures or other files: only their names. Drop the files on the sheet and wire them into the rows.");
    }
    match draft.checked.as_ref().map(|(_, _, checked)| checked) {
        Some(Ok(checked)) => outcome(ui, t, checked, draft.kind.is_some()),
        Some(Err(error)) => {
            feedback::inline_error(ui, t, error);
        }
        None => {}
    }
}

/// One column: its heading, its first values and where it goes.
fn column(ui: &mut egui::Ui, t: &Tokens, draft: &Draft, at: usize, pressed: &mut Pressed) {
    let (Some(name), Some(target)) = (draft.names.get(at), draft.targets.get(at)) else { return };
    let mut values: Vec<String> = Vec::new();
    // The first rows with something in it: a table with a thousand blank cells isn't searched each frame.
    for cell in draft.rows().iter().take(VALUES * 8).filter_map(|row| row.cells.get(at)) {
        let cell = super::super::line(cell.trim());
        if !cell.is_empty() && !values.contains(&cell) && values.len() < VALUES {
            values.push(cell);
        }
    }
    let values = if values.is_empty() { "Nothing in the first rows".to_owned() } else { values.join(" \u{b7} ") };
    let shown = target_name(target, &draft.places);
    let about = format!("{name} goes to");
    ui.push_id(("column", at), |ui| {
        Entry { name, hint: &values, ..Default::default() }.show(ui, t, |ui| {
            let button = controls::small_choice(ui, t, &about, &shown, None);
            crate::stock::menu_popup(egui::Popup::menu(&button)).show(|ui| {
                let screen = ui.ctx().content_rect().size() - Vec2::splat(t.navigation_margin * 2.0);
                let wide = t.file_menu_width.min(screen.x.max(t.control_height));
                ui.set_min_width(wide);
                ui.set_max_width(wide);
                let tall = screen.y.max(t.control_height);
                egui::ScrollArea::vertical().max_height(tall).min_scrolled_height(tall).show(ui, |ui| {
                    if let Some(target) = target_rows(ui, t, draft, target) {
                        pressed.target = Some((at, target));
                    }
                });
            });
        });
    });
}

fn target_name(target: &Target, places: &Places) -> String {
    match target {
        Target::Out => "Leave out".into(),
        Target::Prompt => "Prompt".into(),
        Target::Model => "Model".into(),
        Target::Setting(name) => {
            places.settings.iter().find(|(setting, _)| setting == name).map_or_else(|| name.clone(), |(_, label)| super::super::line(label))
        }
        Target::Variable(name) => format!("{{{{{name}}}}}"),
    }
}

/// Every place a column can go, with the column that has it now.
fn target_rows(ui: &mut egui::Ui, t: &Tokens, draft: &Draft, now: &Target) -> Option<Target> {
    use crate::stock::StockUi as _;
    let mut chosen = None;
    let mut row = |ui: &mut egui::Ui, target: Target| {
        let name = target_name(&target, &draft.places);
        let other = draft.targets.iter().position(|taken| *taken == target && taken != now && target != Target::Out).and_then(|at| draft.names.get(at));
        let other = other.map(|name| {
            let short: String = name.chars().take(HEADING_CHARS).collect();
            format!("used by {short}{}", if short.len() < name.len() { "\u{2026}" } else { "" })
        });
        let row = MenuRow { name: &name, detail: other.as_deref(), chosen: Some(target == *now), ..Default::default() };
        if row.show(ui, t).clicked() {
            chosen = Some(target);
        }
    };
    row(ui, Target::Out);
    ui.menu_line();
    match &draft.places.variables {
        Some(variables) => variables.iter().for_each(|name| row(ui, Target::Variable(name.clone()))),
        None => row(ui, Target::Prompt),
    }
    row(ui, Target::Model);
    if !draft.places.settings.is_empty() {
        ui.menu_line();
    }
    for (name, _) in &draft.places.settings {
        row(ui, Target::Setting(name.clone()));
    }
    chosen
}

/// What would come of the table. On an empty sheet the rows are `alone`, with none to copy.
fn outcome(ui: &mut egui::Ui, t: &Tokens, checked: &Checked, alone: bool) {
    if let Some(problem) = &checked.problem {
        feedback::inline_error(ui, t, problem);
    }
    if checked.unusable > 0 {
        let says = if checked.unusable == 1 {
            "1 row can\u{2019}t be used and is left out:".to_owned()
        } else {
            format!("{} rows can\u{2019}t be used and are left out:", checked.unusable)
        };
        feedback::remark(ui, t, feedback::Tone::Warning, says);
        let (first, rest) = checked.problems.split_at(PROBLEMS.min(checked.problems.len()));
        let list = |ui: &mut egui::Ui, problems: &[(String, String)]| {
            for (at, (place, says)) in problems.iter().enumerate() {
                ui.push_id(at, |ui| Entry { name: place, hint: says, whole: true, ..Default::default() }.show(ui, t, |_| {}));
            }
        };
        ui.push_id("first", |ui| list(ui, first));
        if !rest.is_empty() {
            controls::fold(ui, t, "more_problems", &format!("{} more", rest.len()), |ui| {
                list(ui, rest);
                if checked.problems.len() >= rows_import::MAX_PROBLEMS {
                    controls::note(ui, t, "There are more than are listed here.");
                }
            });
        }
    }
    if checked.blank > 0 {
        let says = if checked.blank == 1 {
            "1 row has nothing in these columns and is left out.".to_owned()
        } else {
            format!("{} rows have nothing in these columns and are left out.", checked.blank)
        };
        controls::note(ui, t, &says);
    }
    if !checked.preview.is_empty() {
        controls::section_head(ui, t, "First rows", "");
        for (at, (prompt, rest)) in checked.preview.iter().enumerate() {
            ui.push_id(("row", at), |ui| Entry { name: &super::super::line(prompt), hint: rest, ..Default::default() }.show(ui, t, |_| {}));
        }
    }
    let says =
        if alone { "Nothing runs until you run the rows." } else { "New rows copy the last row, also where a cell is blank. Nothing runs until you run them." };
    controls::note(ui, t, says);
}
