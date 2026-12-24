//! The Budgets panel (#201): the most runs may spend per call, per session, in the open project
//! (#847) and in total, in US dollars. An empty field means no cap. The caps are the person's settings (`[budgets]`), not
//! a command: no agent or script can raise them. A run a cap blocks says which one, and its
//! confirmation opens this panel.

use nodecraft_engine::settings::BudgetSettings;
use nodecraft_exec::cost::{Spent, format_money};
use nodecraft_types::{Currency, Money};
use std::collections::BTreeMap;

use crate::controls::{self, Look};
use crate::theme::Tokens;
use crate::type_roles::Role;

/// Longest amount read from a field.
const MAX_FIELD_CHARS: usize = 16;

/// Each cap's field: its label, and what it limits.
const CAPS: [(&str, &str); 4] = [
    ("Per call", "The most one provider job may cost."),
    ("This session", "The most runs may spend until NodeCraft closes."),
    ("This project", "The most this project may spend, in every session."),
    ("In total", "The most all projects may spend, in every session."),
];

#[derive(Default)]
pub struct BudgetsPanel {
    pub open: bool,
    /// What the fields show, filled from the settings each time the panel opens.
    fields: Option<[String; 4]>,
    /// Why the typed amounts weren't saved, until the next edit.
    pub notice: Option<String>,
    /// The field `notice` is about.
    wrong: Option<usize>,
    /// Said after a save, until the next edit.
    pub status: Option<String>,
}

impl BudgetsPanel {
    /// Opens the panel on the caps `settings` hold now.
    pub fn open(&mut self) {
        self.open = true;
        self.fields = None;
    }

    /// Draws the panel when open, as a floating panel (`crate::floating`); returns the caps to
    /// save when the person saves them.
    /// `elsewhere` is what of `spent` other NodeCraft programs spent that still run.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        settings: &BudgetSettings,
        spent: Option<&Spent>,
        elsewhere: Option<&BTreeMap<Currency, Money>>,
        t: &Tokens,
    ) -> Option<BudgetSettings> {
        if !self.open {
            self.fields = None;
            return None;
        }
        let fields = self.fields.get_or_insert_with(|| {
            [settings.per_call_usd_cents, settings.session_usd_cents, settings.project_usd_cents, settings.total_usd_cents]
                .map(|cents| cents.map(dollars).unwrap_or_default())
        });
        let mut save = None;
        let mut open = self.open;
        let panel = crate::floating::panel(ctx, "Budgets", egui::Id::new("nodecraft.budgets"), crate::floating::Home::RightTop, t)
            .open(&mut open)
            .default_width(t.side_panel_width.min(crate::floating::body_width(ctx, t)));
        let notice = self.notice.clone();
        let wrong = self.wrong.filter(|_| notice.is_some());
        let (mut edited, mut pressed) = (false, false);
        let body = |ui: &mut egui::Ui| {
            ui.label(Role::Hint.text(
                "Runs that would go past a cap don't start, here or in nodecraft-cli. Leave a field empty for no cap. Amounts are in US dollars.",
                t.text_muted,
            ));
            ui.add_space(t.space_xs);
            ui.spacing_mut().item_spacing.y = t.space_m;
            for (at, ((label, hint), value)) in CAPS.iter().zip(fields.iter_mut()).enumerate() {
                let field = controls::Field {
                    label,
                    hint: Some(hint),
                    error: notice.as_deref().filter(|_| wrong == Some(at)),
                    unit: Some("USD"),
                    empty: Some("No cap"),
                    limit: Some(MAX_FIELD_CHARS),
                    ..Default::default()
                };
                edited |= field.text(ui, t, value).changed();
            }
            if let Some(notice) = notice.as_ref().filter(|_| wrong.is_none()) {
                crate::feedback::inline_error(ui, t, notice);
            }
            if let Some(spent) = spent {
                ui.label(Role::Hint.text(
                    format!(
                        "Spent this session: {}. In this project: {}. In total: {}.",
                        listed(&spent.session),
                        listed(&spent.this_project),
                        listed(&spent.project)
                    ),
                    t.text_muted,
                ));
            }
            if let Some(elsewhere) = elsewhere {
                ui.label(
                    Role::Hint.text(format!("Of the total, {} was spent by other NodeCraft programs that are still running.", listed(elsewhere)), t.text_muted),
                );
            }
        };
        let status = self.status.clone();
        panel.show_with_footer(ctx, body, |ui| {
            pressed = controls::button("Save").look(Look::Primary).show(ui, t).clicked();
            if let Some(status) = status {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(Role::Hint.text(status, t.text_muted)).wrap());
                });
            }
        });
        if edited {
            (self.status, self.notice, self.wrong) = (None, None, None);
        }
        if pressed {
            match parse(fields) {
                Ok(caps) => {
                    (self.notice, self.wrong) = (None, None);
                    self.status = Some("Runs are checked against these caps from now on.".into());
                    save = Some(caps);
                }
                Err((at, why)) => (self.notice, self.wrong) = (Some(why), Some(at)),
            }
        }
        self.open = open;
        save
    }
}

/// Amounts in each currency, or "nothing".
fn listed(amounts: &BTreeMap<Currency, Money>) -> String {
    let listed: Vec<String> = amounts.values().copied().map(format_money).collect();
    if listed.is_empty() { "nothing".to_owned() } else { listed.join(", ") }
}

/// What runs spent since NodeCraft opened, beside the cap on it when there is one.
pub(crate) fn session_line(spent: &Spent, settings: &BudgetSettings) -> String {
    let spent = listed(&spent.session);
    match settings.session_usd_cents {
        Some(cap) => format!("Spent this session: {spent} of {} USD", dollars(cap)),
        None => format!("Spent this session: {spent}"),
    }
}

/// The four fields as caps, or which of them is wrong and why.
fn parse(fields: &[String; 4]) -> Result<BudgetSettings, (usize, String)> {
    let mut cents = [None; 4];
    for (at, ((slot, field), (label, _))) in cents.iter_mut().zip(fields).zip(CAPS).enumerate() {
        *slot = cents_of(field).map_err(|why| (at, format!("{label}: {why}")))?;
    }
    let [per_call_usd_cents, session_usd_cents, project_usd_cents, total_usd_cents] = cents;
    Ok(BudgetSettings { per_call_usd_cents, session_usd_cents, project_usd_cents, total_usd_cents })
}

/// An amount in dollars, such as `5`, `0.25` or `$12.50`, as cents; empty is no cap.
pub fn cents_of(text: &str) -> Result<Option<u64>, String> {
    let bad = || "type an amount in dollars, such as 5 or 0.25, or leave it empty".to_owned();
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    // A lone `$` is a typo, not "no cap".
    let text = text.strip_prefix('$').unwrap_or(text).trim();
    if text.is_empty() {
        return Err(bad());
    }
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    if (whole.is_empty() && fraction.is_empty()) || !digits(whole) || !digits(fraction) || fraction.len() > 2 || whole.len() > 9 {
        return Err(bad());
    }
    let whole: u64 = if whole.is_empty() { 0 } else { whole.parse().map_err(|_| bad())? };
    let fraction: u64 = if fraction.is_empty() { 0 } else { format!("{fraction:0<2}").parse().map_err(|_| bad())? };
    let cents = whole.checked_mul(100).and_then(|c| c.checked_add(fraction)).ok_or_else(bad)?;
    if cents > BudgetSettings::MAX_USD_CENTS {
        return Err(format!("the most a cap can be is {}", dollars(BudgetSettings::MAX_USD_CENTS)));
    }
    Ok(Some(cents))
}

/// Cents as a dollar amount for a field: `5`, `0.25`, `12.5`.
pub fn dollars(cents: u64) -> String {
    let (whole, fraction) = (cents / 100, cents % 100);
    if fraction == 0 { whole.to_string() } else { format!("{whole}.{}", format!("{fraction:02}").trim_end_matches('0')) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_are_read_in_dollars_and_hostile_ones_refused() {
        assert_eq!(cents_of(""), Ok(None));
        assert_eq!(cents_of("  "), Ok(None));
        assert_eq!(cents_of("5"), Ok(Some(500)));
        assert_eq!(cents_of("$0.25"), Ok(Some(25)));
        assert_eq!(cents_of(".5"), Ok(Some(50)));
        assert_eq!(cents_of("12.50"), Ok(Some(1250)));
        assert_eq!(cents_of("100000"), Ok(Some(10_000_000)));
        for bad in ["$", " $ ", "-1", "1.234", "1e3", "abc", ".", "1.2.3", "99999999999999", "100000.01", "５", "NaN"] {
            assert!(cents_of(bad).is_err(), "{bad}");
        }
        for cents in [0, 5, 25, 50, 1250, 10_000_000] {
            assert_eq!(cents_of(&dollars(cents)), Ok(Some(cents)));
        }
        let fields = ["0.5".to_owned(), String::new(), "x".to_owned(), String::new()];
        assert!(parse(&fields).is_err_and(|(at, why)| at == 2 && why.starts_with("This project:")));
        let fields = ["0.5".to_owned(), String::new(), "3".to_owned(), "x".to_owned()];
        assert!(parse(&fields).is_err_and(|(at, why)| at == 3 && why.starts_with("In total:")));
        let fields = [String::new(), String::new(), "3".to_owned(), "10".to_owned()];
        assert_eq!(parse(&fields).map(|caps| (caps.project_usd_cents, caps.total_usd_cents)), Ok((Some(300), Some(1000))));
    }
}
