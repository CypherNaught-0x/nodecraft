//! The frame of the editors that take the whole window (layers, slides, the timeline, a mask): one row of tools at
//! the top, which every one of them closes at the same place, lists at the left, settings at the right and
//! what is edited between them.
//!
//! Nothing is cut off in a small window. The tools give way in one order ([`plan`]): first those at the right
//! lose their words, then those at the left from the last on, then the last ones go to the menu. The columns do too
//! ([`panes`]): beside the picture there is one with tabs, or the picture is a tab itself.
use super::app_mode::{band, line, margins};
use crate::controls::{self, Look, MenuRow, Setting, Size};
use crate::icons::Icon;
use crate::stock::StockUi as _;
use crate::theme::Tokens;
use crate::type_roles::Role;
use egui::{Color32, Id, Pos2, Rect, Sense, Shape, Stroke, UiBuilder, Vec2};

/// The button with the tools a narrow window has no room for.
pub(super) const MORE: &str = "More tools";
pub(super) const DONE: &str = "Done";
pub(super) const CLOSE: &str = "Close";
/// What the columns keep at least: a list, the settings, and the picture between them.
const LIST: f32 = 200.0;
const SETTINGS: f32 = 240.0;
const STAGE: f32 = 320.0;

/// What a tool does.
pub(super) enum Does<'a, K> {
    /// This, at once.
    Act(K),
    /// This, from now on: one of a few ways to work, and whether it is the one in use.
    Be(K, bool),
    /// One of these, from a menu, or what it says while there are none.
    Offer(&'a [(String, K)], &'a str),
}

pub(super) struct Tool<'a, K> {
    /// It says enough where there is no room for words. A tool without one goes to the menu instead.
    pub icon: Option<Icon>,
    pub name: &'a str,
    pub about: &'a str,
    pub why_not: Option<&'a str>,
    pub does: Does<'a, K>,
}

/// The row at the top.
pub(super) struct Head<'a, K> {
    /// What is edited here, the card's name, and a fact about it.
    pub title: &'a str,
    pub name: &'a str,
    pub note: &'a str,
    /// What makes or changes something, in groups, the most wanted first.
    pub make: Vec<Vec<Tool<'a, K>>>,
    /// What is done with the whole.
    pub give: Vec<Tool<'a, K>>,
    /// What the way back to the canvas is called: [`DONE`], or [`CLOSE`] where there is more to be done.
    pub close: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Asked<K> {
    Undo,
    Redo,
    Done,
    Tool(K),
}

/// How a tool stands in the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Face {
    Menu,
    Icon,
    Words,
}

/// How each tool stands in `room`. `tools` has how wide each is in words and, if it can be, as an icon; the
/// first `make` of them stand at the left. `more` is what the menu of the rest takes.
fn plan(room: f32, tools: &[(f32, Option<f32>)], make: usize, more: f32) -> Vec<Face> {
    let small = |n: usize, from: usize| if n >= from && tools.get(n).is_some_and(|(_, icon)| icon.is_some()) { Face::Icon } else { Face::Words };
    let faces = |from: usize, kept: usize| (0..tools.len()).map(|n| if n < kept { small(n, from) } else { Face::Menu }).collect::<Vec<_>>();
    let fits = |faces: &[Face]| {
        let wide = |(face, (words, icon)): (&Face, &(f32, Option<f32>))| match face {
            Face::Words => *words,
            Face::Icon => icon.unwrap_or(*words),
            Face::Menu => 0.0,
        };
        let menu = if faces.contains(&Face::Menu) { more } else { 0.0 };
        faces.iter().zip(tools).map(wide).sum::<f32>() + menu <= room
    };
    let all = tools.len();
    let steps = std::iter::once(all).chain((0..=make).rev()).map(|from| (from, all)).chain((0..all).rev().map(|kept| (0, kept)));
    steps.map(|(from, kept)| faces(from, kept)).find(|faces| fits(faces)).unwrap_or_else(|| faces(0, 0))
}

/// Where the id of the editor's window is kept.
const WINDOW: &str = "editor_frame.window";

/// The window itself, all of it; `id` tells one editor from another.
pub(super) fn window<R>(ctx: &egui::Context, t: &Tokens, id: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ctx.data_mut(|data| data.insert_temp(Id::new(WINDOW), Id::new(id)));
    let size = ctx.content_rect().size().max(Vec2::splat(1.0));
    let shell = egui::Frame::NONE.fill(t.panel_fill);
    let shown = egui::Modal::new(Id::new(id)).frame(shell).backdrop_color(t.canvas_bg).show(ctx, |ui| {
        ui.set_min_size(size);
        ui.set_max_size(size);
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui)
    });
    shown.inner
}

/// Whether an editor's window is over everything else: no menu, question or notice is.
pub(super) fn on_top(ctx: &egui::Context) -> bool {
    let id = ctx.data(|data| data.get_temp::<Id>(Id::new(WINDOW)));
    // What was closed keeps its place among the areas for later.
    let top = ctx.memory(|memory| memory.layer_ids().filter(|layer| layer.order == egui::Order::Foreground && memory.areas().is_visible(layer)).last());
    id.is_some() && top.map(|layer| layer.id) == id
}

/// Where notices go while an editor has the `window`, and how far from the edges: below the row of tools.
pub(super) fn notices(window: Rect, t: &Tokens) -> (Rect, f32) {
    let (margin, pad) = margins(window.size(), t);
    let head = window.top() + t.control_height + pad * 2.0 + t.stroke_hairline;
    (window.with_min_y(head.min(window.bottom())), margin)
}

/// A line over a picture, `closed` or not, that shows on every ground: the accent with its opposite around it.
pub(super) fn traced(painter: &egui::Painter, points: Vec<Pos2>, closed: bool, width: f32, t: &Tokens) {
    let line = if closed { Shape::closed_line } else { Shape::line };
    painter.add(line(points.clone(), Stroke::new(width + t.stroke_hairline * 2.0, t.accent_ink)));
    painter.add(line(points, Stroke::new(width, t.accent)));
}

/// A line under the row of tools, such as a warning, while there is something to say.
pub(super) fn say(ui: &mut egui::Ui, t: &Tokens, add: impl FnOnce(&mut egui::Ui)) {
    band(ui, Vec2::new(t.space_m, t.space_s), add);
    line(ui, t);
}

/// [`say`] in one row, in a window where every point of height counts.
pub(super) fn say_briefly(ui: &mut egui::Ui, t: &Tokens, add: impl FnOnce(&mut egui::Ui)) {
    band(ui, Vec2::new(t.space_m, t.space_xs), add);
    line(ui, t);
}

/// Draws the row and the line under it. Returns what was asked for.
pub(super) fn head<K: Copy>(ui: &mut egui::Ui, t: &Tokens, head: &Head<'_, K>) -> Option<Asked<K>> {
    let (_, pad) = margins(ui.ctx().content_rect().size(), t);
    let mut asked = None;
    band(ui, Vec2::new(t.space_m, pad), |ui| {
        let high = Vec2::new(ui.available_width(), t.control_height);
        ui.allocate_ui_with_layout(high, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_height(t.control_height);
            row(ui, t, head, &mut asked);
        });
    });
    line(ui, t);
    asked
}

fn row<K: Copy>(ui: &mut egui::Ui, t: &Tokens, head: &Head<'_, K>, asked: &mut Option<Asked<K>>) {
    let gap = t.space_xs;
    ui.spacing_mut().item_spacing.x = gap;
    let ways = [("Undo", "Take the last change back", Asked::Undo), ("Redo", "Make the last undone change again", Asked::Redo)];
    let quiet = |name: &'static str| controls::button(name).look(Look::Quiet);
    // It stands at the same place in every editor.
    let wide = [DONE, CLOSE].map(|name| controls::button(name).width(ui, t)).into_iter().fold(0.0, f32::max);
    let done = controls::button(head.close).at_least(wide);
    let ends = ways.iter().map(|(name, ..)| quiet(name).width(ui, t) + gap).sum::<f32>() + wide;
    // A hairline with room on both sides sets one group off from the next.
    let set_off = t.space_s * 2.0 + t.stroke_hairline + gap;

    let title = controls::width_of(ui, head.title, Role::Title.weight(600.0)).ceil();
    let hint = |ui: &egui::Ui, text: &str| if text.is_empty() { 0.0 } else { controls::width_of(ui, text, Role::Hint.weight(400.0)).ceil() + t.space_s };
    let (name, note) = (hint(ui, head.name), hint(ui, head.note));

    let tools: Vec<(usize, &Tool<'_, K>)> =
        head.make.iter().flat_map(|group| group.iter().enumerate()).chain(head.give.iter().map(|tool| (usize::MAX, tool))).collect();
    let make = head.make.iter().map(Vec::len).sum::<usize>();
    let widths: Vec<(f32, Option<f32>)> = tools
        .iter()
        .map(|(at, tool)| {
            let around = gap + if *at == 0 { set_off } else { 0.0 };
            (worded(tool).width(ui, t) + around, tool.icon.map(|_| Size::Panel.side(t) + around))
        })
        .collect();
    // The name gives way to the tools' words, down to this much; the fact stays.
    let least = title + note + name.min(t.app_thumbnail);
    let room = ui.available_width();
    let apart = if head.give.is_empty() { 0.0 } else { set_off };
    let faces = plan(room - ends - apart - least, &widths, make, Size::Panel.side(t) + gap);

    let taken: f32 = faces
        .iter()
        .zip(&widths)
        .map(|(face, (words, icon))| match face {
            Face::Words => *words,
            Face::Icon => icon.unwrap_or(*words),
            Face::Menu => 0.0,
        })
        .sum();
    let menu = if faces.contains(&Face::Menu) { Size::Panel.side(t) + gap } else { 0.0 };
    let apart = if head.give.is_empty() && menu == 0.0 { 0.0 } else { set_off };
    let left = (room - ends - apart - taken - menu).max(0.0);
    words(ui, head.title, Role::Title.weight(600.0), left, t.text);
    // Each keeps its room before it: the space between them is in their widths.
    let spare = left - title - gap * 2.0;
    let fact = if spare >= note { note } else { 0.0 };
    let shown = if spare - fact >= name.min(t.control_height * 1.5) { (spare - fact).min(name) - t.space_s } else { 0.0 };
    if shown > 0.0 {
        ui.add_space(t.space_s - gap);
        words(ui, head.name, Role::Hint.weight(400.0), shown, t.text_muted);
    }
    if fact > 0.0 {
        ui.add_space(t.space_s - gap);
        words(ui, head.note, Role::Hint.weight(400.0), fact, t.text_muted);
    }
    let mut shown = tools.iter().zip(&faces);
    for ((at, tool), face) in shown.by_ref().take(make) {
        if *face != Face::Menu {
            if *at == 0 {
                divider(ui, t);
            }
            stand(ui, t, tool, *face, asked);
        }
    }
    let after: f32 = faces
        .iter()
        .zip(&widths)
        .skip(make)
        .map(|(face, (words, icon))| match face {
            Face::Words => *words,
            Face::Icon => icon.unwrap_or(*words),
            Face::Menu => 0.0,
        })
        .sum();
    // The menu stands beside what it goes on from: the last tool that kept its place.
    let rest: Vec<&Tool<'_, K>> = tools.iter().zip(&faces).filter(|(_, face)| **face == Face::Menu).map(|((_, tool), _)| *tool).collect();
    let beside = after == 0.0;
    if beside && !rest.is_empty() {
        more(ui, t, &rest, asked);
    }
    ui.add_space((ui.available_width() - ends - apart - after - if beside { 0.0 } else { menu }).max(0.0));
    for ((_, tool), face) in shown {
        if *face != Face::Menu {
            stand(ui, t, tool, *face, asked);
        }
    }
    if !beside && !rest.is_empty() {
        more(ui, t, &rest, asked);
    }
    if apart > 0.0 {
        divider(ui, t);
    }
    for (name, about, way) in ways {
        if quiet(name).show(ui, t).on_hover_text(about).clicked() {
            *asked = Some(way);
        }
    }
    if done.show(ui, t).on_hover_text("Back to the canvas").clicked() {
        *asked = Some(Asked::Done);
    }
}

fn worded<'a, K>(tool: &Tool<'a, K>) -> controls::Button<'a> {
    let look = if matches!(tool.does, Does::Be(_, true)) { Look::Secondary } else { Look::Quiet };
    let button = controls::button(tool.name).look(look).enabled(tool.why_not);
    match (&tool.does, tool.icon) {
        // An arrow says that a menu opens.
        (Does::Offer(..), _) => button.icon_after(Icon::Down),
        (Does::Act(_) | Does::Be(..), Some(icon)) => button.icon(icon),
        (Does::Act(_) | Does::Be(..), None) => button,
    }
}

/// One tool, in the row.
fn stand<K: Copy>(ui: &mut egui::Ui, t: &Tokens, tool: &Tool<'_, K>, face: Face, asked: &mut Option<Asked<K>>) {
    let button = match (face, tool.icon) {
        (Face::Icon, Some(icon)) => controls::tool_button(ui, t, icon, tool.name, None, tool.about, tool.why_not),
        _ => worded(tool).show(ui, t).on_hover_text(tool.about),
    };
    if let Does::Be(_, on) = tool.does {
        button.ctx.accesskit_node_builder(button.id, |node| node.set_toggled(on.into()));
    }
    match &tool.does {
        Does::Act(does) | Does::Be(does, _) if button.clicked() => *asked = Some(Asked::Tool(*does)),
        Does::Act(_) | Does::Be(..) => {}
        Does::Offer(choices, none) => {
            crate::stock::menu_popup(egui::Popup::menu(&button)).show(|ui| offers(ui, t, choices, none, asked));
        }
    }
}

fn offers<K: Copy>(ui: &mut egui::Ui, t: &Tokens, choices: &[(String, K)], none: &str, asked: &mut Option<Asked<K>>) {
    let room = ui.ctx().content_rect().size() - Vec2::splat(t.navigation_margin * 2.0);
    ui.set_width(t.choice_menu_width.min(room.x.max(t.control_height)));
    if choices.is_empty() {
        ui.menu_note(none);
    }
    egui::ScrollArea::vertical().max_height(room.y.max(t.control_height)).show(ui, |ui| {
        for (n, (name, does)) in choices.iter().enumerate() {
            let row = ui.push_id(n, |ui| MenuRow { name, ..Default::default() }.show(ui, t)).inner;
            if row.clicked() {
                *asked = Some(Asked::Tool(*does));
            }
        }
    });
}

/// The menu of the tools that have no room.
fn more<K: Copy>(ui: &mut egui::Ui, t: &Tokens, rest: &[&Tool<'_, K>], asked: &mut Option<Asked<K>>) {
    let id = Id::new("editor_more");
    let open = egui::Popup::is_id_open(ui.ctx(), id);
    let button = controls::icon_button(ui, t, Icon::More, MORE, None, Size::Panel, open);
    crate::stock::menu_popup(egui::Popup::menu(&button).id(id)).show(|ui| {
        let room = ui.ctx().content_rect().size() - Vec2::splat(t.navigation_margin * 2.0);
        ui.set_width(t.file_menu_width.min(room.x.max(t.control_height)));
        let tall = room.y.max(t.control_height);
        egui::ScrollArea::vertical().max_height(tall).min_scrolled_height(tall).show(ui, |ui| {
            for tool in rest {
                match &tool.does {
                    Does::Act(does) | Does::Be(does, _) => {
                        let chosen = if let Does::Be(_, on) = tool.does { Some(on) } else { None };
                        let row = MenuRow { icon: tool.icon, name: tool.name, why_not: tool.why_not, chosen, ..Default::default() }.show(ui, t);
                        if row.on_hover_text(tool.about).clicked() {
                            *asked = Some(Asked::Tool(*does));
                        }
                    }
                    Does::Offer(..) if tool.why_not.is_some() => {
                        let _ = MenuRow { icon: tool.icon, name: tool.name, why_not: tool.why_not, submenu: true, ..Default::default() }.show(ui, t);
                    }
                    Does::Offer(choices, none) => {
                        ui.submenu(tool.icon.unwrap_or(Icon::More), tool.name, t.choice_menu_width, |ui| offers(ui, t, choices, none, asked));
                    }
                }
            }
        });
    });
}

/// `text` on one line, cut at `room`: then it is said in full on hover.
fn words(ui: &mut egui::Ui, text: &str, role: crate::type_roles::StyledRole, room: f32, color: Color32) {
    if text.is_empty() {
        return;
    }
    let galley = controls::cut(ui, text, role, room.max(0.0));
    let cut = galley.elided;
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text));
    ui.painter().galley(rect.min, galley, color);
    if cut {
        response.on_hover_text(text);
    }
}

fn divider(ui: &mut egui::Ui, t: &Tokens) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(t.space_s * 2.0 + t.stroke_hairline, t.icon_size), Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range(), egui::Stroke::new(t.stroke_hairline, t.hairline));
}

/// Where the columns are; one that isn't in sight now has no place.
pub(super) struct Panes<const N: usize> {
    pub lists: [Option<Rect>; N],
    pub stage: Option<Rect>,
    pub settings: Option<Rect>,
}

/// Shares out what is left of the window. `names` are the lists' and `stage` the picture's, for the tabs of a
/// narrow one. `held` is the column with a field that is still being typed in, the settings being the one
/// after the lists: it stays until the field has let go.
pub(super) fn panes<const N: usize>(ui: &mut egui::Ui, t: &Tokens, names: [&str; N], stage: &str, held: Option<usize>) -> Panes<N> {
    let all = ui.available_rect_before_wrap();
    ui.allocate_rect(all, Sense::hover());
    let edge = |ui: &egui::Ui, x: f32| ui.painter().vline(x, all.y_range(), egui::Stroke::new(t.stroke_hairline, t.hairline));
    let columns = N as f32;
    // Without a list there is nothing to share a column with.
    let stage_least = if N == 0 { SETTINGS } else { STAGE };
    let spare = all.width() - stage_least - LIST * columns - SETTINGS;
    if spare >= 0.0 {
        let grow = spare / 2.0 / (columns + 1.0);
        let list = (LIST + grow).min(t.layers_panel_width);
        let settings = (SETTINGS + grow).min(t.editor_settings_width);
        let mut left = all.left();
        let lists = std::array::from_fn(|_| {
            let place = Rect::from_x_y_ranges(left..=left + list, all.y_range());
            left += list;
            edge(ui, left);
            Some(place)
        });
        let right = all.right() - settings;
        edge(ui, right);
        return Panes {
            lists,
            // Past the line of the last list, if there is one.
            stage: Some(Rect::from_x_y_ranges(if N == 0 { left } else { left + t.stroke_hairline }..=right, all.y_range())),
            settings: Some(all.with_min_x(right + t.stroke_hairline)),
        };
    }
    // One column beside the picture, or the picture is a tab like the others.
    let beside = all.width() >= SETTINGS * 2.0;
    let column = if beside { all.with_min_x((all.right() - t.layers_panel_width).max(all.center().x)) } else { all };
    let picture = names.len().saturating_add(1);
    // Another set of tabs has its own choice.
    let id = ui.id().with(("pane", N));
    let last = if beside { picture.saturating_sub(1) } else { picture };
    let mut chosen = ui.data(|data| data.get_temp::<usize>(id)).unwrap_or(last).min(last);
    let mut tabs: Vec<(usize, &str)> = names.into_iter().chain(["Settings"]).enumerate().collect();
    if beside {
        edge(ui, column.left());
    } else {
        tabs.insert(0, (picture, stage));
    }
    let bar = t.control_height + t.space_s * 2.0;
    let place = Rect::from_min_size(column.min, Vec2::new(column.width(), bar)).shrink2(Vec2::new(t.space_m, t.space_s));
    let mut top = ui.new_child(UiBuilder::new().id_salt("tabs").max_rect(place));
    if controls::segmented(&mut top, t, "Show", &mut chosen, &tabs).changed() {
        ui.data_mut(|data| data.insert_temp(id, chosen));
    }
    let below = column.with_min_y((column.top() + bar).min(column.bottom()));
    let shown = held.unwrap_or(chosen);
    Panes {
        lists: std::array::from_fn(|n| (shown == n).then_some(below)),
        stage: if beside { Some(all.with_max_x(column.left())) } else { (shown == picture).then_some(below) },
        settings: (shown == N).then_some(below),
    }
}

/// What stands in a column: `add` in its room, less a margin.
pub(super) fn column(ui: &mut egui::Ui, t: &Tokens, name: &str, place: Option<Rect>, add: impl FnOnce(&mut egui::Ui)) {
    let Some(place) = place else { return };
    let id = ui.id().with(name);
    let mut inner = ui.new_child(UiBuilder::new().id(id).max_rect(place.shrink2(Vec2::new(t.space_m, t.space_s))));
    inner.set_clip_rect(place.intersect(ui.clip_rect()));
    inner.spacing_mut().item_spacing = Vec2::splat(t.space_xs);
    add(&mut inner);
}

/// The settings' column, which scrolls.
pub(super) fn settings(ui: &mut egui::Ui, t: &Tokens, name: &str, place: Option<Rect>, add: impl FnOnce(&mut egui::Ui)) {
    column(ui, t, name, place, |ui| scrolled(ui, t, name, add));
}

/// What scrolls in a column. The bar stands in the column's margin, so that nothing moves aside when there is
/// more to scroll than before.
pub(super) fn scrolled(ui: &mut egui::Ui, t: &Tokens, name: &str, add: impl FnOnce(&mut egui::Ui)) {
    let room = ui.available_rect_before_wrap();
    let wide = room.with_max_x(room.right() + t.space_m - t.stroke_strong);
    let mut inner = ui.new_child(UiBuilder::new().id_salt(name).max_rect(wide));
    egui::ScrollArea::vertical().id_salt(name).auto_shrink([false, false]).show(&mut inner, |ui| {
        ui.set_max_width(room.width());
        add(ui);
    });
}

/// Something the card has that is only named here: a font or a track.
#[derive(Clone, Copy, Default)]
pub(super) struct Kept<'a> {
    pub icon: Option<(Icon, Color32)>,
    pub name: &'a str,
    /// Quieter words after it, and whether they ask for something to be done.
    pub about: &'a str,
    pub alert: bool,
    /// The button that takes it away: its name, what that means, and why it can't.
    pub remove: Option<(&'a str, &'a str, Option<&'a str>)>,
}

impl Kept<'_> {
    /// Whether it is to go.
    pub(super) fn show(self, ui: &mut egui::Ui, t: &Tokens) -> bool {
        ui.horizontal(|ui| {
            ui.set_min_height(t.card_row_height);
            ui.spacing_mut().item_spacing.x = t.space_s;
            if let Some((icon, color)) = self.icon {
                controls::mark(ui, t, icon, color, t.card_row_height);
            }
            let end = if self.remove.is_some() { t.min_target + t.space_s } else { 0.0 };
            let room = (ui.available_width() - end).max(1.0);
            let name = controls::cut(ui, self.name, Role::Label.weight(500.0), room).size().x;
            words(ui, self.name, Role::Label.weight(500.0), room, t.text);
            words(ui, self.about, Role::Hint.weight(400.0), room - name - t.space_s, if self.alert { t.stale } else { t.text_muted });
            let Some((remove, about, why_not)) = self.remove else { return false };
            ui.add_space((ui.available_width() - t.min_target).max(0.0));
            controls::small_tool(ui, t, Icon::Trash, remove, why_not).on_hover_text(about).clicked()
        })
        .inner
    }
}

/// A setting that is one of several, from a menu as wide as its row.
pub(super) fn choice(ui: &mut egui::Ui, t: &Tokens, label: &str, shown: &str, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let row = controls::setting_row(ui, t, label, Setting::Choice { shown }, None);
    let room = ui.ctx().content_rect().height() - t.navigation_margin * 2.0;
    crate::stock::menu_popup(egui::Popup::menu(&row)).show(|ui| {
        ui.set_width((row.rect.width() - ui.spacing().menu_margin.sum().x).max(t.control_height));
        egui::ScrollArea::vertical().max_height(room.max(t.control_height)).show(ui, add);
    });
    row
}

/// One of a few, side by side after their name, or below it where there is no room. Whether it changed.
pub(super) fn either<T: PartialEq + Copy>(ui: &mut egui::Ui, t: &Tokens, label: &str, value: &mut T, items: &[(T, &str)]) -> bool {
    let name = controls::width_of(ui, label, Role::Label.weight(500.0)) + t.space_s;
    let wide = controls::segmented_width(ui, t, items);
    let room = ui.available_width();
    if name + wide > room {
        ui.label(Role::Label.text(label, t.text_muted));
        return controls::segmented_across(ui, t, label, value, items).changed();
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.label(Role::Label.text(label, t.text_muted));
        ui.add_space((ui.available_width() - wide).max(0.0));
        controls::segmented(ui, t, label, value, items).changed()
    })
    .inner
}

/// On or off, in a row. Whether it changed.
pub(super) fn switch(ui: &mut egui::Ui, t: &Tokens, label: &str, on: &mut bool) -> bool {
    controls::setting_row(ui, t, label, Setting::Switch(on), None).changed()
}

/// Two short rows beside each other.
pub(super) fn pair<T>(ui: &mut egui::Ui, t: &Tokens, parts: [T; 2], mut add: impl FnMut(&mut egui::Ui, T)) {
    let half = ((ui.available_width() - t.space_xs) / 2.0).max(1.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = t.space_xs;
        for part in parts {
            ui.vertical(|ui| {
                ui.set_width(half);
                add(ui, part);
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wider row never shows less of a tool, and what it shows always fits.
    #[test]
    fn the_tools_give_way_in_one_order() {
        let tools = [(110.0, Some(32.0)), (95.0, Some(32.0)), (120.0, None), (140.0, Some(32.0)), (90.0, Some(32.0))];
        let mut before = vec![Face::Menu; tools.len()];
        for room in 0..700 {
            let faces = plan(room as f32, &tools, 3, 32.0);
            assert!(faces.iter().zip(&before).all(|(now, before)| now >= before), "at {room}: {faces:?} after {before:?}");
            let wide: f32 = faces
                .iter()
                .zip(&tools)
                .map(|(face, (words, icon))| match face {
                    Face::Words => *words,
                    Face::Icon => icon.unwrap(),
                    Face::Menu => 0.0,
                })
                .sum();
            assert!(faces.iter().all(|face| *face == Face::Menu) || wide <= room as f32, "at {room}");
            before = faces;
        }
        assert!(before.iter().all(|face| *face == Face::Words));
        assert_eq!(plan(400.0, &tools, 3, 32.0), [Face::Words, Face::Words, Face::Words, Face::Icon, Face::Icon], "those at the right give way first");
    }
}
