//! egui's own widgets where the theme alone can't give them the shell's look.
//!
//! egui draws a button and a text field with the same outline and a menu's rows with the same
//! spacing as a panel's, so one style can't fit both. [`StockUi`] has the few calls that differ:
//! use it for anything that takes a value and for every menu.

use egui::containers::menu::{MenuButton, MenuConfig, MenuState, SubMenu, SubMenuButton, is_in_menu, menu_style};
use egui::{InnerResponse, Popup, PopupCloseBehavior, Response, RichText, Stroke, Ui, UiKind, UiStackInfo, Widget};

use crate::controls::MenuRow;
use crate::icons::Icon;
use crate::theme::{ThemeKind, Tokens};
use crate::type_roles::Role;

/// The shell's variants of `egui::Ui`'s own calls.
pub trait StockUi {
    /// Runs `add` with the outline of a field: at least 3:1 on every surface, where a button only
    /// has a soft edge. No scope of its own, so widget ids don't change.
    fn field<R>(&mut self, add: impl FnOnce(&mut Ui) -> R) -> R;
    /// `ui.add` for a text field or a number, as tall as the buttons beside it.
    fn add_field(&mut self, widget: impl Field) -> Response;
    /// `ui.add_enabled`, dimmed when `enabled` is false even on a surface that waits ([`inert`]), where
    /// egui dims nothing further.
    fn add_when(&mut self, enabled: bool, widget: impl Widget) -> Response;
    /// `ui.checkbox`.
    fn check<'a>(&mut self, on: &'a mut bool, text: impl egui::IntoAtoms<'a>) -> Response;
    /// Runs `add` with a checkbox's box: a field's outline and small corners, so that it can't be
    /// taken for a radio button, and the accent under its check when it is `on`.
    fn tick<R>(&mut self, on: bool, add: impl FnOnce(&mut Ui) -> R) -> R;
    /// `ui.small_button`: a button in a line of words, `icon_button_height` tall, or as tall as the
    /// controls around it where those are lower (a card's).
    fn low_button<'a>(&mut self, text: impl egui::IntoAtoms<'a>) -> Response;
    /// `ui.menu_button`, in a menu or outside one.
    fn menu<'a, R>(&mut self, name: impl egui::IntoAtoms<'a>, contents: impl FnOnce(&mut Ui) -> R) -> InnerResponse<Option<R>>;
    /// A row of a menu that opens another one, `width` wide.
    fn submenu<R>(&mut self, icon: Icon, name: &str, width: f32, contents: impl FnOnce(&mut Ui) -> R) -> Option<R>;
    /// A row of a menu: what it does. `why_not` switches it off and is said on hover.
    fn menu_row(&mut self, icon: Icon, name: &str, why_not: Option<&str>) -> Response;
    /// The head of a group of a menu's rows.
    fn menu_head(&mut self, title: &str);
    /// A line of text in a menu, in line with the words of its rows.
    fn menu_note(&mut self, text: impl Into<RichText>);
    /// The line between two groups of a menu's rows, set in from the menu's edges as far as they are.
    fn menu_line(&mut self);
    /// What is wrong, in a menu.
    fn menu_problem(&mut self, text: &str);
    /// `ui.heading`: the title of a panel, a dialog or a part of one.
    fn title(&mut self, text: impl Into<String>) -> Response;
    /// A link: underlined at rest, since its colour is the text's.
    fn text_link(&mut self, text: impl Into<String>) -> Response;
}

fn tokens(ui: &Ui) -> &'static Tokens {
    crate::theme::applied(ui.ctx()).unwrap_or(if ui.visuals().dark_mode { ThemeKind::Dark } else { ThemeKind::Light }).tokens()
}

impl StockUi for Ui {
    fn field<R>(&mut self, add: impl FnOnce(&mut Ui) -> R) -> R {
        let t = tokens(self);
        let before = self.visuals().widgets.clone();
        field_visuals(self.visuals_mut(), t);
        let added = add(self);
        self.visuals_mut().widgets = before;
        added
    }

    fn add_field(&mut self, widget: impl Field) -> Response {
        let widget = widget.fitted(self);
        self.field(|ui| ui.add(widget))
    }

    fn check<'a>(&mut self, on: &'a mut bool, text: impl egui::IntoAtoms<'a>) -> Response {
        self.tick(*on, |ui| ui.checkbox(on, text))
    }

    fn tick<R>(&mut self, on: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
        let t = tokens(self);
        // egui writes the words in the colour of the check, unless told.
        let words = self.visuals().override_text_color;
        let added = self.field(|ui| {
            if on {
                ui.visuals_mut().override_text_color = words.or(Some(t.text));
                let widgets = &mut ui.visuals_mut().widgets;
                for (widget, fill) in [
                    (&mut widgets.inactive, t.accent),
                    (&mut widgets.hovered, t.accent_hover),
                    (&mut widgets.active, t.accent_pressed),
                    (&mut widgets.open, t.accent),
                    // What egui draws one with that is off.
                    (&mut widgets.noninteractive, t.accent),
                ] {
                    widget.bg_fill = fill;
                    widget.bg_stroke = Stroke::NONE;
                    widget.fg_stroke = Stroke::new(t.stroke_medium, t.accent_ink);
                }
            }
            let widgets = &mut ui.visuals_mut().widgets;
            for widget in [&mut widgets.noninteractive, &mut widgets.inactive, &mut widgets.hovered, &mut widgets.active, &mut widgets.open] {
                widget.corner_radius = t.check_radius.into();
            }
            add(ui)
        });
        self.visuals_mut().override_text_color = words;
        added
    }

    fn add_when(&mut self, enabled: bool, widget: impl Widget) -> Response {
        if enabled || self.is_enabled() {
            return self.add_enabled(enabled, widget);
        }
        let shown = self.opacity();
        self.multiply_opacity(self.visuals().disabled_alpha());
        let response = self.add(widget);
        self.set_opacity(shown);
        response
    }

    fn low_button<'a>(&mut self, text: impl egui::IntoAtoms<'a>) -> Response {
        let t = tokens(self);
        let height = t.icon_button_height.min(self.spacing().interact_size.y);
        let padding = std::mem::replace(&mut self.spacing_mut().button_padding.x, t.space_s);
        let response = self.add(egui::Button::new(text).small().min_size(egui::vec2(0.0, height)));
        self.spacing_mut().button_padding.x = padding;
        response
    }

    fn menu<'a, R>(&mut self, name: impl egui::IntoAtoms<'a>, contents: impl FnOnce(&mut Ui) -> R) -> InnerResponse<Option<R>> {
        let (response, shown) = if is_in_menu(self) {
            // It closes the way its parent does.
            let config = MenuConfig::find(self).style(menu_rows);
            let (button, shown) = SubMenuButton::new(name).config(config).ui(self, contents);
            over_parent(self, shown.as_ref());
            (button, shown)
        } else {
            MenuButton::new(name).config(menu_config()).ui(self, contents)
        };
        InnerResponse::new(shown.map(|shown| shown.inner), response)
    }

    fn submenu<R>(&mut self, icon: Icon, name: &str, width: f32, contents: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let t = tokens(self);
        // As egui's own `SubMenuButton` asks, before the row is there.
        let id = SubMenu::id_from_widget_id(self.next_auto_id());
        let open = MenuState::from_ui(self, |state, _| state.open_item == Some(id));
        let row = MenuRow { icon: Some(icon), name, submenu: true, open, ..Default::default() }.show(self, t);
        // egui opens it under the pointer wherever the row is, also scrolled out of the menu's list: then
        // it came up over the rows by itself while the pointer still stood on the button of the menu.
        let pointed = self.ctx().pointer_latest_pos().is_some_and(|pos| self.clip_rect().contains(pos));
        if !(open || pointed || row.clicked() || row.has_focus()) {
            return None;
        }
        let config = MenuConfig::find(self).style(menu_rows);
        let screen = self.ctx().content_rect();
        let room = (screen.width() - t.navigation_margin * 2.0).max(t.control_height);
        // A menu that hangs from a bar at the top has its own no higher than itself: in a low window
        // one with more rows came to lie over the bar.
        let top = self.clip_rect().top();
        let around = egui::Frame::menu(self.style()).total_margin().sum().y + t.space_s;
        let hangs = top <= screen.top() + t.navigation_margin * 2.0 + t.bar_height;
        let below = if hangs { screen.bottom() - top - around } else { f32::INFINITY };
        let shown = SubMenu::new().config(config).show(self, &row, |ui| {
            ui.set_min_width(width.min(room));
            ui.set_max_width(width.min(room));
            // As tall as the window at most, as `context_menu`.
            let tall = (screen.height() - t.navigation_margin * 2.0).min(below).max(t.control_height);
            egui::ScrollArea::vertical().max_height(tall).min_scrolled_height(tall).show(ui, contents).inner
        });
        over_parent(self, shown.as_ref());
        shown.map(|shown| shown.inner)
    }

    fn menu_row(&mut self, icon: Icon, name: &str, why_not: Option<&str>) -> Response {
        MenuRow { icon: Some(icon), name, why_not, ..Default::default() }.show(self, tokens(self))
    }

    fn menu_head(&mut self, title: &str) {
        let t = tokens(self);
        egui::Frame::NONE.inner_margin(egui::vec2(t.space_s, 0.0)).show(self, |ui| crate::controls::section_head(ui, t, title, ""));
    }

    fn menu_note(&mut self, text: impl Into<RichText>) {
        let t = tokens(self);
        note(self, t, |ui| ui.add(egui::Label::new(text.into().size(t.label_size)).wrap()));
    }

    fn menu_line(&mut self) {
        let t = tokens(self);
        let (rect, _) = self.allocate_exact_size(egui::vec2(self.available_width(), t.space_s + t.stroke_hairline), egui::Sense::hover());
        let span = rect.shrink2(egui::vec2(t.space_s, 0.0)).x_range();
        self.painter().hline(span, rect.center().y, Stroke::new(t.stroke_hairline, t.hairline));
    }

    fn menu_problem(&mut self, text: &str) {
        let t = tokens(self);
        // Its sign stands where the rows have theirs, and its words where they have their names.
        egui::Frame::NONE.inner_margin(egui::vec2(t.space_s, t.space_xs)).show(self, |ui| {
            ui.set_min_width(ui.available_width());
            ui.style_mut().override_text_style = Some(egui::TextStyle::Small);
            ui.spacing_mut().item_spacing.x = t.space_s;
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| crate::feedback::inline_error(ui, t, text));
        });
    }

    fn title(&mut self, text: impl Into<String>) -> Response {
        let color = tokens(self).text;
        self.label(Role::Title.text(text, color))
    }

    fn text_link(&mut self, text: impl Into<String>) -> Response {
        self.link(RichText::new(text).underline())
    }
}

/// Words in a menu, set in as far as the rows' are.
fn note(ui: &mut Ui, t: &Tokens, add: impl FnOnce(&mut Ui) -> Response) {
    // Not the menu's justified layout, which would stretch the words apart.
    ui.vertical(|ui| {
        ui.set_max_width(t.file_menu_width.min(ui.available_width()));
        // In line with the names above and below it, where that leaves room for words.
        let icons = if ui.available_width() >= t.choice_menu_width { t.space_s + t.icon_size } else { 0.0 };
        let around = egui::Margin { left: (t.space_s + icons) as i8, ..egui::Margin::symmetric(t.space_s as i8, t.space_xs as i8) };
        egui::Frame::NONE.inner_margin(around).show(ui, add);
    });
}

/// Draws an open submenu over its parent: in a small window it opens there, and egui may draw the
/// parent on top of it.
fn over_parent<R>(ui: &Ui, shown: Option<&InnerResponse<R>>) {
    if let Some(shown) = shown
        && shown.response.layer_id.order == ui.layer_id().order
    {
        ui.ctx().set_sublayer(ui.layer_id(), shown.response.layer_id);
    }
}

/// What [`StockUi::add_field`] takes.
pub trait Field: Widget {
    /// With room around its text, so that one line is as tall as a button.
    fn fitted(self, ui: &Ui) -> Self;
}

impl Field for egui::TextEdit<'_> {
    fn fitted(self, ui: &Ui) -> Self {
        let t = tokens(ui);
        let height = ui.spacing().interact_size.y;
        // A card's rows are lower than a panel's: there a field keeps egui's own small margin.
        if height < t.icon_button_height {
            return self;
        }
        let around = ((height - ui.text_style_height(&egui::TextStyle::Body)) / 2.0).floor().max(0.0);
        self.margin(egui::vec2(t.space_s, around)).min_size(egui::vec2(0.0, height))
    }
}

impl Field for egui::DragValue<'_> {
    fn fitted(self, _: &Ui) -> Self {
        self
    }
}

/// How many lines of body text fit in a field `height` tall with egui's own margin, at least one:
/// a field asked for more would show a scroll bar before anything is typed.
pub(crate) fn lines_in(ui: &Ui, height: f32) -> usize {
    const MARGIN: f32 = 4.0;
    let lines = (height - MARGIN) / ui.text_style_height(&egui::TextStyle::Body).max(1.0);
    if lines.is_finite() { (lines.floor() as usize).max(1) } else { 1 }
}

/// The outline and fill of what takes a value, in every state.
pub(crate) fn field_visuals(visuals: &mut egui::Visuals, t: &Tokens) {
    let widgets = &mut visuals.widgets;
    for (widget, fill) in [
        (&mut widgets.inactive, t.prompt_fill),
        (&mut widgets.hovered, t.control_fill_hover),
        (&mut widgets.active, t.control_fill_pressed),
        (&mut widgets.open, t.control_fill_hover),
    ] {
        widget.bg_stroke = Stroke::new(t.stroke_hairline, t.control_stroke);
        // A checkbox's box and a radio's circle; text fields have their own fill.
        widget.bg_fill = fill;
        // The mark inside them.
        widget.fg_stroke = Stroke::new(t.stroke_medium, t.text);
    }
    // The number of a `DragValue` and a combo box's arrow read as part of a field too.
    widgets.inactive.weak_bg_fill = t.prompt_fill;
}

/// The rows of a menu: `control_height` tall with nothing between them, no edges, a fill under
/// the pointer.
pub(crate) fn menu_rows(style: &mut egui::Style) {
    let t = if style.visuals.dark_mode { ThemeKind::Dark } else { ThemeKind::Light }.tokens();
    menu_style(style);
    let [_, wide] = t.shadow_float;
    style.visuals.popup_shadow = wide;
    style.visuals.menu_corner_radius = t.panel_radius.into();
    style.spacing.menu_margin = t.space_xs.into();
    style.spacing.button_padding = egui::vec2(t.space_s, 0.0);
    style.spacing.item_spacing.y = 0.0;
    style.spacing.interact_size.y = t.control_height;
}

/// Stops `ui` taking input without fading it: what is behind a menu or a question still shows its
/// true colours. A control in it that is off for its own reasons is dimmed by [`StockUi::add_when`]
/// and `ui.add_enabled_ui`, but not by `ui.add_enabled`.
pub(crate) fn inert(ui: &mut Ui) {
    waiting(ui, true, Ui::disable);
}

/// Adds a control that, when `waits`, is off only until a menu, a gesture or typing elsewhere is
/// over: it isn't dimmed for that, or a whole bar would flicker with every one of them.
pub(crate) fn waiting<R>(ui: &mut Ui, waits: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    // `disable` fades by the alpha it finds now.
    let alpha = ui.visuals().disabled_alpha;
    if waits {
        ui.visuals_mut().disabled_alpha = 1.0;
    }
    let added = add(ui);
    ui.visuals_mut().disabled_alpha = alpha;
    added
}

/// `ui.add_enabled_ui` for a whole surface that waits while something else has the input: [`inert`]
/// rather than faded when it isn't `live`.
pub(crate) fn live_ui<R>(ui: &mut Ui, live: bool, add: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    ui.scope(|ui| {
        if !live {
            inert(ui);
        }
        add(ui)
    })
}

fn menu_config() -> MenuConfig {
    MenuConfig::new().style(menu_rows)
}

/// As [`menu_popup`], for a menu that stays open while its entries are used: a click closes it
/// only outside it. Its submenus do the same.
pub(crate) fn lasting_menu_popup(popup: Popup<'_>) -> Popup<'_> {
    let close = PopupCloseBehavior::CloseOnClickOutside;
    let config = menu_config().close_behavior(close);
    popup.close_behavior(close).style(menu_rows).info(UiStackInfo::new(UiKind::Menu).with_tag_value(MenuConfig::MENU_CONFIG_TAG, config))
}

/// A popup menu with the shell's rows, for menus that aren't opened by [`StockUi::menu`].
pub(crate) fn menu_popup(popup: Popup<'_>) -> Popup<'_> {
    let config = menu_config();
    popup.style(menu_rows).info(UiStackInfo::new(UiKind::Menu).with_tag_value(MenuConfig::MENU_CONFIG_TAG, config))
}

/// Sets how wide a menu is, less in a narrow window.
fn menu_width(ui: &mut Ui, t: &Tokens) {
    let room = (ui.ctx().content_rect().width() - t.navigation_margin * 2.0).max(t.control_height);
    ui.set_min_width(t.file_menu_width.min(room));
    ui.set_max_width(t.file_menu_width.min(room));
}

/// `response.context_menu`, scrolling when the window is too short for all of it. One that a button opens
/// is `at` a place of its own; the flag opens it.
pub(crate) fn context_menu(response: &Response, at: Option<(egui::Pos2, bool)>, contents: impl FnOnce(&mut Ui)) -> Option<InnerResponse<()>> {
    let mut popup = Popup::context_menu(response);
    if let Some((at, open)) = at {
        popup = popup.at_position(at);
        if open {
            popup = popup.open_memory(egui::SetOpenCommand::Bool(true));
        }
    }
    menu_popup(popup).show(|ui| {
        let t = tokens(ui);
        let room = (ui.ctx().content_rect().height() - t.navigation_margin * 2.0).max(t.control_height);
        // As wide as the other menus: egui would offer the rows all there is.
        menu_width(ui, t);
        // Asked for outright: the popup only offers what lies below the pointer, and moves up for more.
        egui::ScrollArea::vertical().max_height(room).min_scrolled_height(room).show(ui, contents);
    })
}

/// `ComboBox::show_ui`, with the outline of a field, a small arrow and the rows of a menu.
pub trait StockChoice {
    fn show_choice<R>(self, ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> InnerResponse<Option<R>>;
}

impl StockChoice for egui::ComboBox {
    fn show_choice<R>(self, ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> InnerResponse<Option<R>> {
        let t = tokens(ui);
        let arrow = |ui: &Ui, rect: egui::Rect, _: &egui::style::WidgetVisuals, _: bool| {
            let t = tokens(ui);
            let tint = if ui.is_enabled() { t.text_muted } else { t.text_off };
            // `Icon::Down`, drawn as a line: cards have many of these, and a zoom would raster each size.
            let unit = t.icon_small_size / 24.0;
            let points = [(-5.5, -2.75), (0.0, 2.75), (5.5, -2.75)].map(|(x, y)| rect.center() + egui::vec2(x, y) * unit);
            ui.painter().add(egui::Shape::line(points.to_vec(), egui::Stroke::new(t.stroke_hairline, tint)));
        };
        // Its words start where a text field's do.
        let padding = std::mem::replace(&mut ui.spacing_mut().button_padding.x, t.space_s);
        let shown = ui.field(|ui| self.icon(arrow).popup_style(menu_rows.into()).show_ui(ui, contents));
        ui.spacing_mut().button_padding.x = padding;
        shown
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;

    /// A bare call would draw a field like a button, or a menu with a panel's spacing.
    #[test]
    fn the_shell_uses_its_own_variants() {
        const BARE: [&str; 13] = [
            ".small_button(",
            "ui.heading(",
            ".strong()",
            ".menu_button(",
            ".context_menu(",
            ".show_ui(",
            ".checkbox(",
            ".add(egui::TextEdit",
            ".add(egui::DragValue",
            ".add_field(egui::Checkbox",
            ".field(|ui| ui.add_enabled(",
            ".link(",
            "ComboBox::show_index",
        ];
        let mut found = Vec::new();
        for (path, code) in crate::theme::shell_sources() {
            if path.ends_with("stock.rs") {
                continue;
            }
            for (n, line) in code.lines().enumerate() {
                let radio = line.contains(".radio(") && !line.contains("ui.field(");
                let popup = line.contains("Popup::menu(") && !line.contains("menu_popup(");
                if radio || popup || BARE.iter().any(|bare| line.contains(bare)) {
                    found.push(format!("{}:{}: {}", path.display(), n + 1, line.trim()));
                }
            }
        }
        assert!(found.is_empty(), "use crate::stock here: {found:#?}");
    }

    /// WCAG 1.4.11 on what takes a value, in every state (#1112), and the style is as it was after.
    #[test]
    fn fields_have_a_strong_outline_and_buttons_keep_theirs() {
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let t = kind.tokens();
            let mut harness = Harness::new_ui(move |ui| {
                crate::theme::apply(ui.ctx(), kind);
                // This `Ui` was made before the theme was there.
                ui.set_style(ui.ctx().global_style());
                let before = ui.visuals().clone();
                ui.field(|ui| {
                    let w = &ui.visuals().widgets;
                    for state in [&w.inactive, &w.hovered, &w.active, &w.open] {
                        assert_eq!(state.bg_stroke, Stroke::new(t.stroke_hairline, t.control_stroke), "{kind:?}");
                        assert_ne!(state.bg_fill, state.bg_stroke.color, "{kind:?}");
                    }
                });
                assert_eq!(ui.visuals(), &before, "{kind:?}: the outline leaked into what follows");
                assert_eq!(ui.visuals().widgets.inactive.bg_stroke.color, t.button_stroke);
            });
            harness.run();
        }
    }

    /// A field lines up with the button beside it, and a checkbox's box isn't a radio's circle.
    #[test]
    fn a_line_of_text_is_as_tall_as_a_button() {
        let mut harness = Harness::builder().with_size([600.0, 200.0]).build_ui(|ui| {
            crate::theme::apply(ui.ctx(), ThemeKind::Dark);
            ui.set_style(ui.ctx().global_style());
            let mut text = String::from("0.08");
            ui.horizontal(|ui| {
                let label = ui.label("Cap");
                ui.add_field(egui::TextEdit::singleline(&mut text)).labelled_by(label.id);
                let _ = ui.button("Save");
            });
            ui.tick(false, |ui| assert!(f32::from(ui.visuals().widgets.inactive.corner_radius.nw) < ui.spacing().icon_width / 3.0));
        });
        harness.run();
        let field = harness.get_by_role_and_label(egui::accesskit::Role::TextInput, "Cap").rect();
        let button = harness.get_by_label("Save").rect();
        assert_eq!((field.height(), button.height()), (32.0, 32.0));
        assert_eq!(field.top(), button.top());
    }

    /// A small button can be hit, looks like the others and is lower where all controls are.
    #[test]
    fn a_small_button_is_a_target_of_its_own() {
        let mut harness = Harness::builder().with_size([400.0, 200.0]).build_ui(|ui| {
            crate::theme::apply(ui.ctx(), ThemeKind::Dark);
            ui.set_style(ui.ctx().global_style());
            let _ = ui.low_button("Rename");
            ui.spacing_mut().interact_size.y = 20.0;
            let _ = ui.low_button("On a card");
        });
        harness.run();
        assert_eq!(harness.get_by_label("Rename").rect().height(), 24.0);
        assert_eq!(harness.get_by_label("On a card").rect().height(), 20.0);
    }

    /// What is off for its own reasons looks off, also while the surface it is on waits.
    #[test]
    fn a_control_that_is_off_stays_dimmed_on_a_surface_that_waits() {
        let mut harness = Harness::builder().with_size([400.0, 200.0]).build_ui(|ui| {
            crate::theme::apply(ui.ctx(), ThemeKind::Dark);
            ui.set_style(ui.ctx().global_style());
            let off = ui.visuals().disabled_alpha();
            assert!(off < 1.0);
            for live in [true, false] {
                live_ui(ui, live, |ui| {
                    for (on, strength) in [(true, 1.0), (false, off), (true, 1.0)] {
                        ui.add_when(on, |ui: &mut Ui| {
                            assert_eq!((ui.opacity(), ui.is_enabled()), (strength, on && live), "on {on}, live {live}");
                            ui.button("Improve prompt")
                        });
                    }
                    assert_eq!(ui.opacity(), 1.0);
                });
            }
        });
        harness.run();
    }

    /// egui's checkbox and the shell's own can stand in one panel: both have the accent under the check.
    #[test]
    fn a_ticked_box_looks_like_the_shells_own() {
        let mut harness = Harness::builder().with_size([400.0, 200.0]).build_ui(|ui| {
            crate::theme::apply(ui.ctx(), ThemeKind::Dark);
            ui.set_style(ui.ctx().global_style());
            let before = ui.visuals().clone();
            ui.check(&mut true, "Ticked");
            assert_eq!(ui.visuals(), &before);
            crate::controls::checkbox(ui, tokens(ui), "Own", &mut true);
            ui.check(&mut false, "Empty");
        });
        harness.run();
        let t = ThemeKind::Dark.tokens();
        let boxes: Vec<_> = harness
            .output()
            .shapes
            .iter()
            .filter_map(|clipped| if let egui::Shape::Rect(shape) = &clipped.shape { Some(shape) } else { None })
            .filter(|shape| shape.rect.size() == egui::Vec2::splat(t.check_size))
            .map(|shape| (shape.fill, shape.corner_radius))
            .collect();
        assert_eq!(boxes, [(t.accent, t.check_radius.into()), (t.accent, t.check_radius.into()), (t.prompt_fill, t.check_radius.into())]);
        let inks = harness.output().shapes.iter().filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => Some(text.override_text_color.unwrap_or_else(|| {
                text.galley
                    .job
                    .sections
                    .first()
                    .map(|section| section.format.color)
                    .filter(|color| *color != egui::Color32::PLACEHOLDER)
                    .unwrap_or(text.fallback_color)
            })),
            _ => None,
        });
        assert!(inks.into_iter().all(|ink| ink == t.text), "the words stay the colour of all words");
    }

    /// A tooltip is too low for the wide shadow, which egui would draw with lines through its corners, and
    /// its words need more room around them than the rows of a menu.
    #[test]
    fn menus_and_tooltips_have_their_own_shadow_and_margin() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, ThemeKind::Light);
        let mut style = (*ctx.global_style()).clone();
        let [near, wide] = ThemeKind::Light.tokens().shadow_float;
        assert_eq!(style.visuals.popup_shadow, near);
        assert_eq!((style.spacing.menu_margin, style.visuals.menu_corner_radius), (egui::Margin::symmetric(10, 6), 8.into()));
        menu_rows(&mut style);
        assert_eq!(style.visuals.popup_shadow, wide);
        assert_eq!((style.spacing.menu_margin, style.visuals.menu_corner_radius), (4.into(), 12.into()));
    }

    /// A menu at the pointer is as wide as the others, not as wide as what it was opened on, and never
    /// wider than the window.
    #[test]
    fn a_menu_at_the_pointer_is_as_wide_as_the_others() {
        let t = ThemeKind::Dark.tokens();
        for (window, wanted) in [(900.0, t.file_menu_width), (200.0, 200.0 - 2.0 * t.navigation_margin)] {
            let mut harness = Harness::builder().with_size([window, 300.0]).build_ui(|ui| {
                crate::theme::apply(ui.ctx(), ThemeKind::Dark);
                let field = ui.add_sized([ui.available_width(), 28.0], egui::Label::new("Field").sense(egui::Sense::click()));
                context_menu(&field, None, |ui| {
                    ui.menu_row(crate::icons::Icon::Copy, "Copy", None);
                    ui.menu_line();
                    ui.menu_row(crate::icons::Icon::File, "Paste", None);
                });
            });
            harness.run();
            harness.get_by_label("Field").click_secondary();
            harness.run();
            assert_eq!(harness.get_by_label("Copy").rect().width(), wanted, "{window}");
        }
    }

    /// A menu in the middle of the window, as a card's, has no bar above it: its own menus move up rather
    /// than scroll while the window has room for all their rows.
    #[test]
    fn a_menu_in_the_middle_opens_one_that_uses_the_whole_window() {
        let mut harness = Harness::builder().with_size([700.0, 600.0]).build_ui(|ui| {
            crate::theme::apply(ui.ctx(), ThemeKind::Dark);
            ui.add_space(220.0);
            let card = ui.add_sized([80.0, 40.0], egui::Label::new("Card").sense(egui::Sense::click()));
            context_menu(&card, None, |ui| {
                ui.submenu(crate::icons::Icon::Tag, "Tags", 200.0, |ui| {
                    for n in 0..15 {
                        ui.menu_row(crate::icons::Icon::Tag, &format!("Tag {n}"), None);
                    }
                });
            });
        });
        harness.run();
        harness.get_by_label("Card").click_secondary();
        harness.run();
        harness.get_by_label("Tags").click();
        harness.run_steps(8);
        let screen = harness.ctx.content_rect();
        for name in ["Tag 0", "Tag 14"] {
            let row = harness.get_by_label(name).rect();
            assert!(screen.contains_rect(row), "{name} {row:?} has to be scrolled to");
        }
    }

    /// Rows are 32 high and touch, in a menu and in its submenu, and keep their names.
    #[test]
    fn a_menus_rows_are_tall_and_touch() {
        let mut harness = Harness::builder().with_size([400.0, 300.0]).build_ui(|ui| {
            crate::theme::apply(ui.ctx(), ThemeKind::Dark);
            ui.menu("More", |ui| {
                let _ = ui.button("First");
                let _ = ui.button("Second");
                ui.menu("Inner", |ui| {
                    let _ = ui.button("Deep one");
                    let _ = ui.button("Deep two");
                });
            });
        });
        harness.run();
        harness.get_by_label("More").click();
        harness.run();
        let (first, second) = (harness.get_by_label("First").rect(), harness.get_by_label("Second").rect());
        assert_eq!(first.height(), 32.0);
        assert_eq!(first.bottom(), second.top());
        harness.get_by_label_contains("Inner").click();
        harness.run();
        let (one, two) = (harness.get_by_label("Deep one").rect(), harness.get_by_label("Deep two").rect());
        assert_eq!(one.height(), 32.0);
        assert_eq!(one.bottom(), two.top());
    }
}
