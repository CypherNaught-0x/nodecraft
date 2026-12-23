//! What was spent day by day, as stacked bars drawn with the painter. How sure an amount is shows in
//! the fill's strength and pattern, not in its hue alone, and the scale and the highest bars are
//! written out, so that nothing needs a hover. The table by day has every value.
use super::figures::{Bar, Figures, Kind, day_words, jobs, made_of, number};
use crate::theme::Tokens;
use crate::type_roles::Role;
use egui::{Align2, Color32, CornerRadius, Galley, Rect, Response, Sense, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType, pos2, vec2};
use nodecraft_exec::cost::format_money;
use nodecraft_types::Money;
use std::sync::Arc;

/// Steps of the scale at most, above its zero.
const STEPS: u64 = 3;

/// The scale's lines from zero up: a round step, and the last at or above `most`.
fn scale(most: u64) -> Vec<u64> {
    let least = most.div_ceil(STEPS).max(1);
    let mut ten: u64 = 1;
    while ten.checked_mul(10).is_some_and(|next| next <= least) {
        ten = ten.saturating_mul(10);
    }
    let step = [1, 2, 5, 10].into_iter().filter_map(|times| ten.checked_mul(times)).find(|step| *step >= least).unwrap_or(least);
    (0..=most.div_ceil(step)).map(|n| step.saturating_mul(n)).collect()
}

fn words(ui: &Ui, text: &str) -> Arc<Galley> {
    ui.painter().layout_job(egui::text::LayoutJob::single_section(text.to_owned(), Role::Hint.format(Color32::PLACEHOLDER)))
}

/// Fills `rect` the way amounts of `kind` are drawn, in the chart and beside their names.
pub(super) fn fill(painter: &egui::Painter, rect: Rect, round: CornerRadius, kind: Kind, t: &Tokens) {
    let line = |color| Stroke::new(t.stroke_hairline, color);
    match kind {
        Kind::Charged => {
            painter.rect_filled(rect, round, t.accent);
        }
        Kind::Estimated => {
            painter.rect_filled(rect, round, t.control_stroke);
        }
        Kind::Running => {
            painter.rect_stroke(rect, round, line(t.control_stroke), StrokeKind::Inside);
        }
        Kind::Unresolved => {
            painter.rect_stroke(rect, round, line(t.stale), StrokeKind::Inside);
            let inside = painter.with_clip_rect(rect.shrink(t.stroke_hairline).intersect(painter.clip_rect()));
            let (height, apart) = (rect.height(), t.space_xs);
            let mut at = rect.left() - height;
            while at < rect.right() {
                inside.line_segment([pos2(at, rect.bottom()), pos2(at + height, rect.top())], Stroke::new(t.stroke_medium, t.stale));
                at += apart;
            }
        }
        Kind::Apart => {}
    }
}

/// The days `bar` stands for.
fn days(bar: &Bar, today: i64) -> String {
    match bar.last {
        last if last == bar.first => day_words(last, today),
        last => format!("{} to {}", day_words(bar.first, today), day_words(last, today)),
    }
}

/// All there is to say about `bar`.
pub(super) fn said(bar: &Bar, figures: &Figures) -> String {
    let total = bar.tally.total();
    let amount = format_money(Money::new(figures.currency, total.micros));
    format!("{}: {amount}, {} ({})", days(bar, figures.today), jobs(total.jobs), made_of(&bar.tally, figures.currency))
}

/// Draws the bars over the width there is. Nothing is drawn while no day has an amount.
pub(super) fn show(ui: &mut Ui, t: &Tokens, figures: &Figures) -> Option<Response> {
    let bars = &figures.bars;
    let highest = bars.iter().max_by_key(|bar| bar.total()).filter(|bar| bar.total() > 0)?;
    let ticks = scale(highest.total());
    let top = ticks.last().copied().unwrap_or(1).max(1);
    let line = Role::Hint.line_height();

    let (rect, whole) = ui.allocate_exact_size(vec2(ui.available_width(), t.chart_height), Sense::hover());
    let each = if figures.days_per_bar == 1 { "day".to_owned() } else { format!("{} days", figures.days_per_bar) };
    whole.widget_info(|| {
        let name = format!("Spending per {each}. The highest is {}", said(highest, figures));
        WidgetInfo::labeled(WidgetType::Image, true, name)
    });
    if !ui.is_rect_visible(rect) {
        return Some(whole);
    }
    let labels: Vec<_> = ticks.iter().map(|tick| words(ui, &number(*tick))).collect();
    let gutter = labels.iter().map(|label| label.size().x).fold(0.0, f32::max) + t.space_s;
    // A line of words above for the highest bar's amount, one below for the days.
    let plot = Rect::from_min_max(pos2(rect.left() + gutter, rect.top() + line), pos2(rect.right(), rect.bottom() - line - t.space_xs));
    if plot.width() < t.space_xl || plot.height() < t.space_l {
        return Some(whole);
    }
    let height = |micros: u64| (micros as f64 / top as f64).clamp(0.0, 1.0) as f32 * plot.height();
    let painter = ui.painter().clone();
    for (tick, label) in ticks.iter().zip(labels) {
        let y = plot.bottom() - height(*tick);
        painter.hline(plot.x_range(), y, Stroke::new(t.stroke_hairline, if *tick == 0 { t.control_stroke } else { t.hairline }));
        painter.galley(pos2(plot.left() - t.space_s - label.size().x, y - label.size().y / 2.0), label, t.text_muted);
    }

    let slot = plot.width() / bars.len().max(1) as f32;
    let gap = (slot * 0.25).clamp(t.stroke_hairline, t.space_s);
    let wide = (slot - gap).clamp(t.stroke_hairline, t.chart_bar_width);
    let sharp = |x: f32| (x * ui.pixels_per_point()).round() / ui.pixels_per_point();
    let columns: Vec<_> =
        (0..bars.len()).map(|n| Rect::from_x_y_ranges(plot.left() + slot * n as f32..=plot.left() + slot * (n as f32 + 1.0), plot.y_range())).collect();

    // Every bar with an amount has it written above when they all have the room, else the highest.
    let amounts: Vec<_> = bars.iter().map(|bar| (bar.total() > 0).then(|| words(ui, &number(bar.total())))).collect();
    let every = amounts.iter().flatten().all(|words| words.size().x + t.space_xs <= slot);
    for (n, ((bar, column), amount)) in bars.iter().zip(&columns).zip(amounts).enumerate() {
        let Some(amount) = amount else { continue };
        let response = ui.interact(column.with_min_y(rect.top()), whole.id.with(n), Sense::hover());
        let about = said(bar, figures);
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, &about));
        if response.hovered() {
            painter.rect_filled(*column, 0.0, t.control_fill_hover);
        }
        response.on_hover_text(about);
        let left = sharp(column.center().x - wide / 2.0);
        // However little it is, it can be seen.
        let end = plot.bottom() - height(bar.total()).max(t.stroke_strong);
        let body = Rect::from_min_max(pos2(left, sharp(end)), pos2(left + sharp(wide).max(1.0 / ui.pixels_per_point()), plot.bottom()));
        stack(&painter, body, bar, t);
        if every || std::ptr::eq(bar, highest) {
            let x = (column.center().x - amount.size().x / 2.0).clamp(plot.left(), (plot.right() - amount.size().x).max(plot.left()));
            painter.galley(pos2(x, body.top() - amount.size().y), amount, t.text);
        }
    }

    // The days, from today back: every so many bars, as many as stand clear of each other.
    let days: Vec<_> = bars.iter().map(|bar| words(ui, &day_words(bar.last, figures.today))).collect();
    let widest = days.iter().map(|day| day.size().x).fold(0.0, f32::max);
    // The last ends with the scale, which moves it towards the one before.
    let moved = ((widest - slot) / 2.0).max(0.0);
    let every = ((widest + moved + t.space_m) / slot).ceil().max(1.0) as usize;
    for (n, (day, column)) in days.into_iter().zip(&columns).rev().enumerate() {
        let half = day.size().x / 2.0;

        let x = column.center().x.min(plot.right() - half);
        if n % every == 0 && x - half >= plot.left() - gutter {
            painter.galley(Align2::CENTER_TOP.anchor_size(pos2(x, plot.bottom() + t.space_xs), day.size()).min, day, t.text_muted);
        }
    }
    Some(whole)
}

/// One bar: its parts from the baseline up with the panel showing between them, and round at the end.
fn stack(painter: &egui::Painter, body: Rect, bar: &Bar, t: &Tokens) {
    let parts: Vec<_> = Kind::STACK.into_iter().map(|kind| (kind, kind.of(&bar.tally).micros)).filter(|(_, micros)| *micros > 0).collect();
    let total = bar.total().max(1) as f64;
    let (mut below, mut bottom) = (0_u64, body.bottom());
    for (n, (kind, micros)) in parts.iter().enumerate() {
        below = below.saturating_add(*micros);
        let last = n + 1 == parts.len();
        let top = if last { body.top() } else { body.bottom() - (below as f64 / total) as f32 * body.height() };
        let gap = if last || bottom - top <= t.stroke_strong * 1.5 { 0.0 } else { t.stroke_strong };
        let round = if last { ((body.width() / 2.0).min(f32::from(t.key_radius)).min(bottom - top)).max(0.0) as u8 } else { 0 };
        fill(
            painter,
            Rect::from_min_max(pos2(body.left(), top + gap), pos2(body.right(), bottom)),
            CornerRadius { nw: round, ne: round, sw: 0, se: 0 },
            *kind,
            t,
        );
        bottom = top;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_has_round_steps_and_reaches_the_highest_bar() {
        assert_eq!(scale(1_000_000), [0, 500_000, 1_000_000]);
        assert_eq!(scale(1_340_000), [0, 500_000, 1_000_000, 1_500_000]);
        assert_eq!(scale(30_000), [0, 10_000, 20_000, 30_000]);
        assert_eq!(scale(1), [0, 1]);
        for most in [0, 7, 999_999, 123_456_789, u64::MAX / 2, u64::MAX] {
            let ticks = scale(most);
            assert!(ticks.len() <= 5 && ticks.last().copied().unwrap() >= most, "{most}: {ticks:?}");
        }
    }

    /// Every fill stands out from the panel, and the two that are plain from each other.
    #[test]
    fn fills_stand_out_in_both_themes() {
        fn lum(c: Color32) -> f32 {
            let [r, g, b, _] = egui::Rgba::from(c).to_array();
            0.2126 * r + 0.7152 * g + 0.0722 * b
        }
        let contrast = |a: Color32, b: Color32| (lum(a).max(lum(b)) + 0.05) / (lum(a).min(lum(b)) + 0.05);
        for t in [crate::theme::DARK, crate::theme::LIGHT] {
            for color in [t.accent, t.control_stroke, t.stale] {
                assert!(contrast(color, t.panel_fill) >= 3.0, "{color:?}: {}", contrast(color, t.panel_fill));
            }
            assert!(contrast(t.accent, t.control_stroke) >= 3.0, "{}", contrast(t.accent, t.control_stroke));
        }
    }
}
