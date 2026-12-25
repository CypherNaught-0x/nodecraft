//! The project bar: whose project this is, whether it is saved, and the project menu behind it. An
//! active tag filter stands beside it as a chip.
use super::super::*;
use super::entries::{Control, Entry};
use super::{Drawn, Frame, Room, Want, bar};
use crate::controls::{self, Look, Size};
use crate::icons::Icon;
use crate::type_roles::Role;
use egui::Color32;
use nodecraft_engine::file_cmds::FileOperationKind;
use nodecraft_format::StorageLocation;

/// The least of a long name that is shown.
const LEAST_NAME: f32 = 72.0;

/// What the bar says.
pub(in crate::app) struct Words {
    pub name: String,
    /// Whether the project is saved, or what is being done with its file.
    pub state: Option<&'static str>,
    /// There are changes no file has.
    pub unsaved: bool,
    /// Its file can't be written; the state says so.
    pub read_only: bool,
    /// How full its storage is, once that matters.
    pub storage: Option<String>,
}

/// The bar's own measures, from left to right.
struct Metrics {
    before: f32,
    mark: f32,
    gap: f32,
    arrow: f32,
    after: f32,
}

impl Metrics {
    fn of(room: Room, t: &Tokens) -> Self {
        let wide = room == Room::Wide;
        Self {
            before: if wide { t.space_m } else { t.space_s + t.stroke_hairline },
            mark: t.icon_rail_size,
            gap: t.space_s,
            arrow: t.icon_size,
            after: if wide { t.space_s + t.stroke_hairline } else { t.space_s },
        }
    }

    fn fixed(&self) -> f32 {
        self.before + self.mark + self.gap + self.arrow + self.after
    }
}

impl Words {
    /// The state in words, where there is room for it or it says that something is open.
    fn said(&self, room: Room) -> Option<&'static str> {
        self.state.filter(|_| room == Room::Wide || (room == Room::Small && self.state != Some(SAVED)))
    }

    /// In the smallest windows a dot stands for each thing to know.
    fn dots(&self, room: Room, t: &Tokens) -> Vec<Color32> {
        if room != Room::Tiny {
            return Vec::new();
        }
        [self.unsaved.then_some(t.text_muted), self.read_only.then_some(t.stale), self.storage.is_some().then_some(t.stale)].into_iter().flatten().collect()
    }

    pub(super) fn want(&self, ui: &egui::Ui, room: Room, t: &Tokens) -> Want {
        let m = Metrics::of(room, t);
        if room == Room::Tiny {
            let width = m.fixed() + self.dots(room, t).len() as f32 * t.space_s;
            return Want { full: width, least: width };
        }
        let name = controls::width_of(ui, &self.name, Role::Name.weight(600.0)).ceil();
        let rest: f32 = [self.said(room), self.storage.as_deref()].into_iter().flatten().map(|words| word_width(ui, words) + m.gap).sum();
        let fixed = m.fixed() + m.gap + rest;
        Want { full: fixed + name, least: fixed + name.min(LEAST_NAME) }
    }
}

fn word_width(ui: &egui::Ui, words: &str) -> f32 {
    controls::width_of(ui, words, Role::Hint.weight(400.0)).ceil()
}

const SAVED: &str = "Saved";

/// The name of the file without its ending.
fn title(location: Option<&StorageLocation>) -> String {
    let file = match location {
        Some(StorageLocation::Path(path)) => path.file_name().map(|name| name.to_string_lossy().into_owned()),
        // The browser counts what it opened before the file's name.
        Some(StorageLocation::Key(key)) => Some(key.split_once('/').map_or(key.as_str(), |(_, name)| name).to_owned()),
        None => None,
    };
    let clean: String = file.unwrap_or_default().chars().filter(|c| !c.is_control()).take(200).collect();
    let name = clean.strip_suffix(".ncraft").unwrap_or(&clean).trim();
    if name.is_empty() { "Untitled".to_owned() } else { name.to_owned() }
}

impl NodeCraftApp {
    pub(in crate::app) fn project_words(&self, room: Room) -> Words {
        #[cfg(test)]
        if let Some(words) = self.shell.words {
            return words(room);
        }
        let status = self.session.file_status();
        #[cfg(target_arch = "wasm32")]
        let unsaved = self.web_unsaved();
        #[cfg(not(target_arch = "wasm32"))]
        let unsaved = status.available && status.dirty;
        let state = match status.operation.as_ref().map(|operation| operation.kind) {
            Some(FileOperationKind::Save) => Some("Saving…"),
            Some(FileOperationKind::Open) => Some("Opening…"),
            Some(FileOperationKind::Recover) => Some("Recovering…"),
            None if status.read_only => Some(if unsaved { "Read-only, not saved" } else { "Read-only" }),
            None if unsaved => Some("Not saved"),
            None if status.location.is_some() => Some(SAVED),
            None => None,
        };
        let storage = self.storage_nearly_full().map(|percent| if room == Room::Wide { format!("{percent}% full") } else { format!("{percent}%") });
        Words { name: title(status.location.as_ref()), state, unsaved, read_only: status.read_only, storage }
    }

    pub(super) fn project_bar(&mut self, ui: &mut egui::Ui, words: &Words, controls: &[Control], frame: &Frame, drawn: &mut Drawn, action: &mut Option<Entry>) {
        let t = self.theme.tokens();
        let Some(control) = controls.iter().find(|control| control.entry == Entry::File) else { return };
        let mut off = None;
        let layer = bar(ui, egui::Id::new("nodecraft.shell.project"), frame.project, t, |ui| {
            let name = control.name(ui.ctx());
            let said = words.state.map_or_else(|| words.name.clone(), |state| format!("{}, {}", words.name, state.to_lowercase()));
            let response = control.gate(ui, |ui, off| {
                let (rect, response) = ui.allocate_exact_size(frame.project.size(), Sense::click());
                response.widget_info(|| {
                    let mut info = egui::WidgetInfo::selected(egui::WidgetType::Button, control.enabled, control.active, name.as_str());
                    info.current_text_value = Some(said.clone());
                    info
                });
                self.shell.file = Some(response.id);
                paint(ui, &response, rect, words, frame.room, control.active, off, t);
                response
            });
            if !control.enabled {
                off = Some(response.rect);
            }
            if response.clicked() {
                *action = Some(Entry::File);
            }
            let tip = match self.read_only_words() {
                Some(why) => format!("{said}\n{why}\n{}", control.hint),
                None => format!("{said}\n{}", control.hint),
            };
            response.on_hover_text(&tip).on_disabled_hover_text(tip);
        });
        drawn.layers.push((layer, frame.project));
        drawn.off.extend(off);
    }

    /// An active tag filter, which changes how every card looks: how many cards it found, and the
    /// way to clear it.
    pub(super) fn tag_chip(&mut self, ui: &mut egui::Ui, controls: &[Control], frame: &Frame, drawn: &mut Drawn, action: &mut Option<Entry>) {
        let t = self.theme.tokens();
        let Some((rect, control)) = frame.chip.zip(controls.iter().find(|control| control.entry == Entry::Tags)) else { return };
        let matches = self.tag_filter.results.len();
        let folded = frame.room != Room::Wide || rect.width() + 0.5 < self.shell.chip.full;
        // Its sign alone: the panel it opens clears the filter, too.
        let bare = rect.width() + 0.5 < self.shell.chip.least;
        let name = format!("{} ({matches} matches)", Entry::Tags.label());
        let mut clear = false;
        let mut off = None;
        let layer = bar(ui, egui::Id::new("nodecraft.shell.tags"), rect, t, |ui| {
            let size = bar_size(frame.room);
            let around = ((rect.height() - bar_control(frame.room, t)) / 2.0).max(0.0);
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink(around)).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                let words = chip_words(matches, folded);
                let filter = control.gate(ui, |ui, off| {
                    if bare {
                        return controls::icon_button(ui, t, Icon::Tag, &name, None, size, control.active);
                    }
                    let look = if control.active { Look::Secondary } else { Look::Quiet };
                    controls::button(words).icon(Icon::Tag).look(look).size(size).name(&name).enabled(off.then_some("")).show(ui, t)
                });
                if filter.on_hover_text("An active tag filter: choose other tags").clicked() {
                    *action = Some(Entry::Tags);
                }
                if bare {
                    return;
                }
                let remove = control.gate(ui, |ui, _| controls::icon_button(ui, t, Icon::Close, "Clear the tag filter", None, Size::Card, false));
                clear = remove.clicked();
            });
            if !control.enabled {
                off = Some(rect);
            }
        });
        drawn.layers.push((layer, rect));
        drawn.off.extend(off);
        if clear && let Err(error) = self.dispatch_tag_filter(ui.ctx(), "canvas.tag_filter_set", &json!({"tags": [], "untagged": false})) {
            self.notice = self.notices.error(error.message);
        }
    }
}

/// The buttons of a bar: 32 high in one of 44, 28 in one of 36.
pub(in crate::app) fn bar_size(room: Room) -> Size {
    if room == Room::Wide { Size::Panel } else { Size::Card }
}

pub(in crate::app) fn bar_control(room: Room, t: &Tokens) -> f32 {
    if room == Room::Wide { t.control_height } else { t.card_row_height }
}

fn chip_words(matches: usize, folded: bool) -> String {
    match (matches, folded) {
        (_, true) => matches.to_string(),
        (1, false) => "1 match".to_owned(),
        (_, false) => format!("{matches} matches"),
    }
}

pub(super) fn chip_want(ui: &egui::Ui, room: Room, matches: usize, t: &Tokens) -> Want {
    let around = ((room.bar_height(t) - bar_control(room, t)) / 2.0).max(0.0) * 2.0;
    let [full, least] = [false, true].map(|folded| {
        let button = controls::button(chip_words(matches, folded)).icon(Icon::Tag).size(bar_size(room)).width(ui, t);
        around + button + t.icon_button_height.max(t.min_target)
    });
    Want { full: if room == Room::Wide { full } else { least }, least }
}

#[allow(clippy::too_many_arguments)]
fn paint(ui: &egui::Ui, response: &egui::Response, rect: Rect, words: &Words, room: Room, open: bool, off: bool, t: &Tokens) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let m = Metrics::of(room, t);
    let face = rect.shrink(t.space_xs);
    let rest = if open { t.control_fill_hover } else { Color32::TRANSPARENT };
    ui.painter().rect_filled(face, t.control_radius, controls::fill(ui, response, rest, t.control_fill_hover, t.control_fill_pressed));
    controls::ring(ui, response, face, f32::from(t.control_radius), t);
    let (strong, quiet) = if off { (t.text_off, t.text_off) } else { (t.text, t.text_muted) };
    let middle = rect.center().y;
    let mut left = rect.left() + m.before;
    mark(ui.painter(), Rect::from_center_size(Pos2::new(left + m.mark / 2.0, middle), Vec2::splat(m.mark)), t);
    left += m.mark + m.gap;
    let arrow = Rect::from_center_size(Pos2::new(rect.right() - m.after - m.arrow / 2.0, middle), Vec2::splat(m.arrow));
    Icon::Down.paint(ui.ctx(), ui.painter(), arrow, quiet, t);
    for color in words.dots(room, t) {
        ui.painter().circle_filled(Pos2::new(left + t.space_xs / 2.0, middle), t.space_xs / 2.0 + t.stroke_hairline / 2.0, color);
        left += t.space_s;
    }
    if room == Room::Tiny {
        return;
    }
    // From the right, so that the name gives way.
    let mut right = arrow.left() - m.gap;
    for (said, color) in [(words.storage.as_deref(), t.stale), (words.said(room), if words.read_only && !off { t.stale } else { quiet })] {
        let Some(said) = said else { continue };
        let galley = controls::cut(ui, said, Role::Hint.weight(400.0), (right - left).max(0.0));
        right -= galley.size().x.ceil();
        ui.painter().galley(Pos2::new(right, middle - galley.size().y / 2.0), galley, color);
        right -= m.gap;
    }
    let name = controls::cut(ui, &words.name, Role::Name.weight(600.0), (right - left + 0.5).max(0.0));
    ui.painter().galley(Pos2::new(left, middle - name.size().y / 2.0), name, strong);
}

/// NodeCraft's mark: two sources wired into what is made of them, as in the app's icon
/// (`assets/app-icon/nodecraft.svg`), in a square as wide as it is.
fn mark(painter: &egui::Painter, rect: Rect, t: &Tokens) {
    // The icon's own drawing is 362 units wide, from 78 to 440, about a middle of 259, 256.
    let unit = rect.width() / 362.0;
    let at = |x: f32, y: f32| rect.center() + Vec2::new(x - 259.0, y - 256.0) * unit;
    let line = egui::Stroke::new(t.stroke_medium, t.text_muted);
    for y in [178.0, 334.0] {
        let wire = [at(150.0, y), at(250.0, y), at(236.0, 256.0), at(310.0, 256.0)];
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(wire, false, Color32::TRANSPARENT, line));
        painter.rect_filled(Rect::from_min_max(at(78.0, y - 46.0), at(180.0, y + 46.0)), 30.0 * unit, t.text_muted);
    }
    painter.rect_filled(Rect::from_min_max(at(290.0, 166.0), at(440.0, 346.0)), 40.0 * unit, t.done);
}
