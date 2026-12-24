//! What others see of a shared project, and what stays with this person (#1237): every canvas, sheet
//! and Technique goes to the people who are let in unless it is kept private
//! (`canvas.set_private`). The Share panel lists them before sharing starts and while it goes on,
//! and a canvas's own menu has the same switch.
use super::*;
use crate::app::canvases::Listed;
use crate::controls::{Entry, Size, Tile};
use nodecraft_graph::{CanvasKind, Project};
use nodecraft_types::TechniqueId;
use std::collections::BTreeMap;

/// The rows shown before the person asks for all of them.
const FIRST: usize = 6;

/// One thing others see or don't.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Part {
    pub(super) id: CanvasId,
    pub(super) name: String,
    pub(super) kind: CanvasKind,
    pub(super) private: bool,
    /// The canvas a Technique goes with: it can't be kept private apart from it.
    pub(super) with: Option<String>,
}

/// The parts of the project, and the cards others see but can't run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Parts {
    pub(super) parts: Vec<Part>,
    /// Cards on shared canvases whose Technique is private.
    pub(super) cut_off: usize,
}

impl Parts {
    pub(super) fn of(project: &Project, canvases: Vec<Listed>) -> Self {
        let there = project.canvases();
        let private = |id: &CanvasId| there.get(id).is_some_and(|canvas| canvas.is_private());
        let kind = |sheet| if sheet { CanvasKind::Sheet } else { CanvasKind::Canvas };
        let mut parts: Vec<Part> =
            canvases.into_iter().map(|row| Part { private: private(&row.id), id: row.id, name: row.title, kind: kind(row.sheet), with: None }).collect();
        // The versions of a Technique go with the canvas they were published from, in one row, as long
        // as they are as private as it is; any other is one row of its own.
        let mut with: BTreeMap<(TechniqueId, CanvasId), Part> = BTreeMap::new();
        let mut alone: Vec<Part> = Vec::new();
        for canvas in there.values() {
            let Some(info) = canvas.technique_info().filter(|info| !info.retired) else { continue };
            let source = info.source.and_then(|source| parts.iter().find(|part| part.id == source)).filter(|part| part.private == canvas.is_private());
            let part = |name: String, with| Part { id: canvas.id(), name, kind: CanvasKind::Technique, private: canvas.is_private(), with };
            match source {
                Some(source) => {
                    with.entry((info.id, source.id)).or_insert_with(|| part(presence::plain(&info.name), Some(source.name.clone())));
                }
                None => alone.push(part(format!("{}, version {}", presence::plain(&info.name), info.version), None)),
            }
        }
        let mut techniques: Vec<Part> = with.into_values().chain(alone).collect();
        techniques.sort_by(|a, b| nodecraft_nodes::folder::natural(&a.name, &b.name).then_with(|| a.id.cmp(&b.id)));
        parts.extend(techniques);
        let hidden = |node: &nodecraft_graph::Node| nodecraft_nodes::technique::interface(node).is_ok_and(|interface| private(&interface.canvas));
        // Only a project with something private has any.
        let any = there.values().any(|canvas| canvas.technique_info().is_some() && canvas.is_private());
        let shared = there.values().filter(|canvas| any && !canvas.is_private());
        let cut_off = shared.flat_map(|canvas| canvas.nodes().values()).filter(|node| hidden(node)).count();
        Self { parts, cut_off }
    }
}

/// The section of the panel; `live` while the project is shared. `asked` is what the person asked for.
pub(super) fn section(ui: &mut egui::Ui, t: &Tokens, about: &Parts, live: bool, all: &mut bool, asked: &mut Option<Act>) {
    let parts = &about.parts;
    let shared = parts.iter().filter(|part| !part.private).count();
    let title = if live { "What others see" } else { "What others will see" };
    controls::section_head(ui, t, title, &format!("{shared} of {}", parts.len()));
    if shared == 0 {
        controls::standing(ui, t, Icon::Lock, t.text_muted, "All of it is private: others would see an empty project.");
    } else {
        controls::note(ui, t, "Whoever you let in gets these with their media, and any canvas you add later. Keep private what is only for you.");
    }
    if about.cut_off > 0 {
        let cards = if about.cut_off == 1 { "1 card on a shared canvas uses".into() } else { format!("{} cards on shared canvases use", about.cut_off) };
        remark(ui, t, Tone::Warning, format!("{cards} a private Technique. Others see the card, but can't open or run it."));
    }
    let shown = if *all { parts.len() } else { parts.len().min(FIRST) };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        controls::rows_in_view(
            ui,
            t.bar_height,
            shown,
            |at| parts.get(at).map(|part| part.id),
            |ui, at| {
                if let Some(part) = parts.get(at) {
                    row(ui, t, part, live, asked);
                }
            },
        );
    });
    if parts.len() > shown && controls::button(format!("Show all {}", parts.len())).size(Size::Card).name("Show all of the project").show(ui, t).clicked() {
        *all = true;
    }
}

fn row(ui: &mut egui::Ui, t: &Tokens, part: &Part, live: bool, asked: &mut Option<Act>) {
    let (icon, what) = match part.kind {
        CanvasKind::Sheet => (Icon::Table, "Sheet · "),
        CanvasKind::Technique => (Icon::Technique, "Technique · "),
        _ => (Icon::Canvas, ""),
    };
    let icon = if part.private { Icon::Lock } else { icon };
    let state = match (&part.with, part.private) {
        (Some(with), true) => format!("private, as “{with}” is"),
        (Some(with), false) => format!("shared, as “{with}” is"),
        (None, true) => "private, stays with you".into(),
        (None, false) if live => "others see it".into(),
        (None, false) => "others will see it".into(),
    };
    let mut hint = format!("{what}{state}");
    if what.is_empty() {
        // The first word of the line.
        hint = crate::palette::sentence(&hint);
    }
    let color = if part.private { t.text_muted } else { t.accent_text };
    Entry { picture: Some(Tile::Kind(icon, color)), name: &part.name, hint: &hint, ..Default::default() }.show(ui, t, |ui| {
        if part.with.is_some() {
            return;
        }
        let mut private = part.private;
        controls::switch(ui, t, &format!("Keep “{}” private", part.name), &mut private).on_hover_text(KEEP_PRIVATE);
        ui.label(Type::Hint.text("Private", t.text_muted));
        if private != part.private {
            *asked = Some(Act::KeepPrivate(part.id, private));
        }
    });
}

/// What keeping a canvas private does, said wherever it can be chosen.
pub(in crate::app) const KEEP_PRIVATE: &str =
    "A private canvas stays with you when the project is shared live. Others never get it, or the media only it uses.";

impl NodeCraftApp {
    /// Whether the project is shared live, so that what is private or not counts at once.
    pub(in crate::app) fn is_shared_live(&self) -> bool {
        self.sharing.as_ref().and_then(|sharing| sharing.live.as_ref()).is_some_and(|live| !live.joining)
    }

    /// Keeps canvas `id` private, or shares it again, as the person asked. While the project is shared
    /// live, what can't be taken back is asked about first: showing it to everyone here, and in a project
    /// that was joined, taking it out of the one it is shared from. Whoever joined by the join link is
    /// asked too: full control doesn't make this window the one that has the project.
    pub(in crate::app) fn keep_private(&mut self, id: CanvasId, private: bool) {
        if self.is_shared_live()
            && (!private || self.shared_from_here() == Some(false))
            && let Some(sharing) = &mut self.sharing
        {
            sharing.question = Some(if private { Question::Take(id) } else { Question::Show(id) });
            return;
        }
        self.set_private(id, private);
    }

    /// Asks before the next step back, or forth if `redo`, when that shows others a private canvas:
    /// whether it does.
    pub(in crate::app) fn asks_before_step(&mut self, redo: bool) -> bool {
        let shows = if self.is_shared_live() { self.session.step_would_share(redo) } else { Vec::new() };
        let asks = !shows.is_empty();
        if let Some(sharing) = self.sharing.as_mut().filter(|_| asks) {
            sharing.question = Some(Question::Step { redo, shows });
        }
        asks
    }

    /// Why the next step back, or forth if `redo`, can't be taken in an editor that fills the window: it
    /// shows others a private canvas, which is asked about on the canvas.
    pub(in crate::app) fn step_needs_asking(&self, command: &str) -> Option<String> {
        let (redo, step) = match command {
            "edit.undo" => (false, "Undo"),
            "edit.redo" => (true, "Redo"),
            _ => return None,
        };
        let first = *self.is_shared_live().then(|| self.session.step_would_share(redo))?.first()?;
        Some(format!(
            "{step} would show your private canvas “{}” to the others. Press Done, then {step} on the canvas: it asks you first.",
            self.canvas_name(first)
        ))
    }

    /// Does it, and says what came of it.
    pub(super) fn set_private(&mut self, id: CanvasId, private: bool) {
        let name = self.canvas_name(id);
        if let Err(error) = self.session.dispatch("canvas.set_private", &json!({"canvas": id, "private": private})) {
            self.notice = self.notices.error(crate::palette::sentence(&error.message));
            return;
        }
        let joined = self.is_shared_live() && self.shared_from_here() == Some(false);
        if private && joined {
            // The only copy there is now.
            self.notice = self.notices.warning(format!("“{name}” is private now, and only in this window. Save a copy to keep it."));
            return;
        }
        let said = match (private, self.is_shared_live()) {
            (true, true) => format!("“{name}” is private now. The others no longer see it, but may keep what they already received."),
            (true, false) => format!("“{name}” is private: it stays with you when you share this project."),
            (false, true) => format!("Everyone here sees “{name}” now."),
            (false, false) => format!("“{name}” is no longer private: it goes with the project when you share it."),
        };
        self.notice = self.notices.success(said);
    }
}
