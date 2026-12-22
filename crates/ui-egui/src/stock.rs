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
    /// `ui.checkbox`.
    fn check<'a>(&mut self, on: &'a mut bool, text: impl egui::IntoAtoms<'a>) -> Response;
    /// Runs `add` with a checkbox's box: a field's outline and small corners, so that it can't be
    /// taken for a radio button.
    fn tick<R>(&mut self, add: impl FnOnce(&mut Ui) -> R) -> R;
    /// `ui.small_button`: a button in a line of words, `icon_button_height` tall, or as tall as the
    /// controls around it where those are lower (a card's).
    fn low_button<'a>(&mut self, text: impl egui::IntoAtoms<'a>) -> Response;
    /// `ui.menu_button`, in a menu or outside one.
    fn menu<'a, R>(&mut self, name: impl egui::IntoAtoms<'a>, contents: impl FnOnce(&mut Ui) -> R) -> InnerResponse<Option<R>>;
    /// A row of a menu that opens another one, `width` wide.
    fn submenu<R>(&mut self, icon: Icon, name: &str, width: f32, contents: impl FnOnce(&mut Ui) -> R) -> Option<R>;
    /// A line of text in a menu, in line with the words of its rows.
    fn menu_note(&mut self, text: impl Into<RichText>);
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
        self.tick(|ui| ui.checkbox(on, text))
    }

    fn tick<R>(&mut self, add: impl FnOnce(&mut Ui) -> R) -> R {
        let t = tokens(self);
        self.field(|ui| {
            let widgets = &mut ui.visuals_mut().widgets;
            for widget in [&mut widgets.noninteractive, &mut widgets.inactive, &mut widgets.hovered, &mut widgets.active, &mut widgets.open] {
                widget.corner_radius = t.key_radius.into();
            }
            add(ui)
        })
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
        let config = MenuConfig::find(self).style(menu_rows);
        let room = (self.ctx().content_rect().width() - t.navigation_margin * 2.0).max(t.control_height);
        let shown = SubMenu::new().config(config).show(self, &row, |ui| {
            ui.set_min_width(width.min(room));
            ui.set_max_width(width.min(room));
            contents(ui)
        });
        over_parent(self, shown.as_ref());
        shown.map(|shown| shown.inner)
    }

    fn menu_note(&mut self, text: impl Into<RichText>) {
        let t = tokens(self);
        note(self, t, |ui| ui.add(egui::Label::new(text.into().size(t.label_size)).wrap()));
    }

    fn menu_problem(&mut self, text: &str) {
        let t = tokens(self);
        note(self, t, |ui| {
            ui.style_mut().override_text_style = Some(egui::TextStyle::Small);
            crate::feedback::inline_error(ui, t, text)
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
        egui::Frame::NONE.inner_margin(egui::vec2(t.space_s, t.space_xs)).show(ui, add);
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
    style.spacing.button_padding = egui::vec2(t.space_s, 0.0);
    style.spacing.item_spacing.y = 0.0;
    style.spacing.interact_size.y = t.control_height;
}

/// Room for the small controls of a bar over the canvas or a card, in `ui` and what it holds.
pub(crate) fn compact(ui: &mut Ui, t: &Tokens) {
    let spacing = ui.spacing_mut();
    spacing.interact_size.y = t.icon_button_height;
    spacing.button_padding = egui::vec2(t.space_s, t.control_vertical_padding);
    spacing.item_spacing = egui::Vec2::splat(t.space_xs);
}

/// Stops `ui` taking input without fading it: what is behind a menu or a question still shows its
/// true colours. A control in it that is switched off for its own reasons is dimmed as usual.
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

/// `response.context_menu`, scrolling when the window is too short for all of it.
pub(crate) fn context_menu(response: &Response, contents: impl FnOnce(&mut Ui)) -> Option<InnerResponse<()>> {
    menu_popup(Popup::context_menu(response)).show(|ui| {
        let t = tokens(ui);
        let room = (ui.ctx().content_rect().height() - t.navigation_margin * 2.0).max(t.control_height);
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
            ui.tick(|ui| assert!(f32::from(ui.visuals().widgets.inactive.corner_radius.nw) < ui.spacing().icon_width / 4.0));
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
