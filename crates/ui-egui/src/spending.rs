//! The Spending view: what was spent day by day, what that is made of, and tables by model,
//! provider, project and day. It reads the usage log and changes nothing.
//!
//! Every amount is in the one currency chosen: two are never added or drawn on one scale. What the
//! provider said, what NodeCraft estimates, what still runs and what may have been billed are told
//! apart everywhere, and jobs without a known price are counted beside the amounts, never in them.
mod calendar;
mod chart;
mod figures;

use crate::controls::{self, Size};
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::type_roles::{Role, StyledRole};
use calendar::Calendar;
use egui::{Color32, CornerRadius, Galley, Rect, Sense, Ui, WidgetInfo, WidgetType, pos2, vec2};
use figures::{Ask, Figures, Kind, Line, Names, Row, Span, TABLES};
use nodecraft_catalog::Catalog;
use nodecraft_exec::cost::{Period, UsageLog};
use nodecraft_types::ProjectId;
use std::sync::Arc;

/// What the view reads.
pub struct Source<'a> {
    pub log: &'a Arc<UsageLog>,
    pub catalog: Option<&'a Catalog>,
    /// The open project.
    pub project: ProjectId,
}

/// What the person asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Save every charge and unpriced job of the period shown as CSV.
    SaveCsv(Period),
    /// Decide about charges that may have been billed.
    Review,
}

/// What was last worked out, and from what.
struct Read {
    log: Arc<UsageLog>,
    project: ProjectId,
    figures: Figures,
}

#[derive(Default)]
pub struct SpendingPanel {
    pub open: bool,
    ask: Ask,
    calendar: Option<Calendar>,
    read: Option<Read>,
}

pub fn panel_id() -> egui::Id {
    egui::Id::new("nodecraft.spending")
}

impl SpendingPanel {
    /// The day it is, as a file is named after it.
    pub fn today(&self) -> String {
        let day = self.calendar.clone().unwrap_or_else(Calendar::here).today();
        nodecraft_catalog::Date::from_unix_ms(u64::try_from(day).unwrap_or(0).saturating_mul(86_400_000)).iso()
    }

    /// The figures for what is asked, worked out again only when they can have changed.
    fn figures(&mut self, source: &Source<'_>) -> &Figures {
        let calendar = self.calendar.get_or_insert_with(Calendar::here);
        let today = calendar.today();
        let ask = self.ask;
        let same = |read: &Read| Arc::ptr_eq(&read.log, source.log) && read.project == source.project && (read.figures.ask, read.figures.today) == (ask, today);
        let read = self.read.take().filter(same).unwrap_or_else(|| {
            let names = Names { catalog: source.catalog, project: source.project };
            Read { log: Arc::clone(source.log), project: source.project, figures: Figures::read(source.log, ask, today, calendar, &names) }
        });
        // A currency that is gone gives way to one that is there.
        self.ask = read.figures.ask;
        &self.read.insert(read).figures
    }

    /// Draws the view when open, as a floating panel. `source` is missing where nothing can run;
    /// `busy` says why the CSV can't be saved now, `review` whether open charges can be decided here.
    pub fn show(&mut self, ctx: &egui::Context, source: Option<&Source<'_>>, busy: Option<&str>, review: bool, t: &Tokens) -> Option<Action> {
        if !self.open {
            // The zone is asked for again next time: a laptop travels.
            (self.read, self.calendar) = (None, None);
            return None;
        }
        let figures = source.map(|source| self.figures(source));
        let mut ask = figures.map(|figures| figures.ask).unwrap_or_default();
        let mut open = true;
        let mut action = None;
        let panel = crate::floating::panel(ctx, "Spending", panel_id(), crate::floating::Home::RightTop, t)
            .open(&mut open)
            .default_width(t.side_panel_width.min(crate::floating::body_width(ctx, t)));
        match figures.filter(|figures| figures.any) {
            None => {
                panel.show(ctx, |ui| {
                    controls::empty(ui, t, Icon::Chart, "Nothing spent yet", "Jobs you run on a paid provider are listed here, with what they cost.", None);
                });
            }
            Some(figures) => {
                let period = figures.period;
                let nothing = (figures.jobs == 0).then_some("Nothing was charged in these days");
                let body = |ui: &mut Ui| {
                    if body(ui, t, figures, &mut ask, review) {
                        action = Some(Action::Review);
                    }
                };
                let mut save = false;
                panel.show_with_footer(ctx, body, |ui| {
                    let button = controls::button("Save CSV…").icon(Icon::Download).enabled(busy.or(nothing)).show(ui, t);
                    save = button.on_hover_text("One line for each job of the time shown, in every currency").clicked();
                });
                if save {
                    action = Some(Action::SaveCsv(period));
                }
            }
        }
        self.ask = ask;
        self.open = open;
        action
    }
}

/// Everything between the header and the footer. Whether to go through what may have been billed.
fn body(ui: &mut Ui, t: &Tokens, figures: &Figures, ask: &mut Ask, review: bool) -> bool {
    ui.spacing_mut().item_spacing.y = t.space_s;
    choices(ui, t, figures, ask);
    if figures.is_empty() {
        controls::empty(ui, t, Icon::Chart, "Nothing spent in these days", "Choose a longer time to see earlier jobs.", None);
        return false;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = t.space_s;
        ui.spacing_mut().interact_size.y = Role::Title.line_height();
        ui.label(Role::Title.text(&figures.total, t.text));
        ui.label(Role::Hint.text(format!("{}, {}", figures.ask.span.words(), figures::jobs(figures.jobs)), t.text_muted));
    });
    chart::show(ui, t, figures);
    if figures.days_per_bar > 1 {
        controls::note(ui, t, &format!("Each bar is {} days", figures.days_per_bar));
    }
    let mut decide = false;
    for line in &figures.lines {
        decide |= part(ui, t, line, review);
    }
    for drift in &figures.drift {
        crate::feedback::remark(ui, t, crate::feedback::Tone::Warning, drift);
    }
    controls::section_head(ui, t, "Listed by", "");
    controls::segmented(ui, t, "Listed by", &mut ask.by, &TABLES);
    for row in &figures.rows {
        entry(ui, t, row);
    }
    decide
}

/// How far back, and in which currency where there are several.
fn choices(ui: &mut Ui, t: &Tokens, figures: &Figures, ask: &mut Ask) {
    let codes: Vec<String> = figures.currencies.iter().map(|currency| currency.to_string()).collect();
    let currencies: Vec<_> = figures.currencies.iter().copied().zip(codes.iter().map(String::as_str)).collect();
    let mut all = |ui: &mut Ui| {
        controls::segmented(ui, t, "Time shown", &mut ask.span, &Span::ITEMS);
        let mut currency = figures.currency;
        if currencies.len() > 1 && controls::segmented(ui, t, "Currency", &mut currency, &currencies).changed() {
            ask.currency = Some(currency);
        }
    };
    let wide = controls::segmented_width(ui, t, &Span::ITEMS) + t.space_s + controls::segmented_width(ui, t, &currencies);
    if wide <= ui.available_width() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = t.space_s;
            all(ui);
        });
    } else {
        all(ui);
    }
}

fn laid(ui: &Ui, text: &str, role: StyledRole, width: f32) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::single_section(text.to_owned(), role.format(Color32::PLACEHOLDER));
    job.wrap.max_width = width;
    ui.painter().layout_job(job)
}

/// A name with a quieter line below it, and at the right an amount with its jobs. The words wrap, so
/// that none is lost in a narrow panel; `mark` is drawn before the name.
fn words(ui: &mut Ui, t: &Tokens, [name, hint, amount, jobs]: [&str; 4], indent: f32, mark: impl FnOnce(&Ui, Rect)) {
    let (strong, quiet) = (Role::Name.weight(500.0), Role::Hint.weight(400.0));
    let right = [laid(ui, amount, strong, f32::INFINITY), laid(ui, jobs, quiet, f32::INFINITY)];
    let facts = right.iter().map(|fact| fact.size().x).fold(0.0, f32::max);
    let room = (ui.available_width() - indent - facts - t.space_m).max(t.control_row_height);
    let left = [laid(ui, name, strong, room), laid(ui, hint, quiet, room)];
    let tall = |words: &[Arc<Galley>; 2]| words.iter().filter(|words| !words.is_empty()).map(|words| words.size().y).sum::<f32>();
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), tall(&left).max(tall(&right))), Sense::hover());
    let said: Vec<_> = [name, amount, jobs, hint].into_iter().filter(|part| !part.is_empty()).collect();
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, said.join(", ")));
    if !ui.is_rect_visible(rect) {
        return;
    }
    mark(ui, Rect::from_min_size(rect.min, vec2(indent, Role::Name.line_height())));
    let mut below = rect.top();
    for (words, ink) in left.into_iter().zip([t.text, t.text_muted]).filter(|(words, _)| !words.is_empty()) {
        let height = words.size().y;
        ui.painter().galley(pos2(rect.left() + indent, below), words, ink);
        below += height;
    }
    let mut below = rect.top();
    for (words, ink) in right.into_iter().zip([t.text, t.text_muted]).filter(|(words, _)| !words.is_empty()) {
        let size = words.size();
        ui.painter().galley(pos2(rect.right() - size.x, below), words, ink);
        below += size.y;
    }
}

/// One line of what the total is made of, with the fill its amounts have in the chart. Whether to
/// decide about it.
fn part(ui: &mut Ui, t: &Tokens, line: &Line, review: bool) -> bool {
    let side = t.icon_small_size;
    words(ui, t, [line.name, line.hint, &line.amount, &line.jobs], side + t.space_s, |ui, place| {
        let mark = Rect::from_center_size(pos2(place.left() + side / 2.0, place.center().y), vec2(side, side));
        chart::fill(ui.painter(), mark, CornerRadius::same(t.key_radius), line.kind, t);
        if line.kind == Kind::Apart {
            // It has no place in the chart.
            let dash = egui::Stroke::new(t.stroke_medium, t.text_muted);
            ui.painter().hline(mark.shrink(t.space_xs).x_range(), mark.center().y, dash);
        }
    });
    line.open
        && review
        && ui
            .horizontal(|ui| {
                ui.add_space(side + t.space_s);
                controls::button("Review…").size(Size::Card).show(ui, t).on_hover_text("Say what the provider's records show").clicked()
            })
            .inner
}

/// One row of the table, with a line as long as its part of the row that cost most.
fn entry(ui: &mut Ui, t: &Tokens, row: &Row) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = t.space_xs;
        words(ui, t, [&row.name, &row.hint, &row.amount, &row.jobs], 0.0, |_, _| {});
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), t.focus_ring_width), Sense::hover());
        ui.painter().rect_filled(rect, t.focus_ring_width / 2.0, t.hairline);
        ui.painter().rect_filled(rect.with_max_x(rect.left() + rect.width() * row.share), t.focus_ring_width / 2.0, t.text_muted);
    });
}
