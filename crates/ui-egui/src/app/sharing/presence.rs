//! Who else is in a shared project, and where (#120). Each frame says where this person is (the
//! open canvas, the pointer over it and the selected cards) when that has changed, at most every
//! [`SAY_EVERY`]; the others are drawn on the same canvas: a pointer with their name, an outline
//! round each card they have selected, and their initials in the bar beside Share, which take you
//! to them. The Share panel lists them all with what they may do, and who came with a share link
//! can be removed there (#1237).
use super::*;
use crate::controls::{Entry, Size};
use nodecraft_sync::{Grant, MAX_SELECTION, OWNER_NAME, Person, Presence};

/// How often this person says where they are, at most.
const SAY_EVERY: Duration = Duration::from_millis(50);
/// The people listed in the Share panel before the person asks for all of them.
const FIRST: usize = 6;
/// The most of a name drawn on a pointer.
const MAX_NAME_CHARS: usize = 24;

/// What `person` is drawn in: one of the theme's presence colours, by their place in the room.
pub(super) fn color(t: &Tokens, person: &Person) -> egui::Color32 {
    let n = t.presence_colors.len().max(1) as u64;
    usize::try_from(person.peer % n).ok().and_then(|i| t.presence_colors.get(i)).copied().unwrap_or(t.accent)
}

/// `name` as it is shown: someone else chose it, and it may hold anything, or nothing one can see.
pub(super) fn plain(name: &str) -> String {
    let unseen = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{ad}');
    let plain: String = name.chars().filter(|c| !unseen(*c)).collect();
    if plain.trim().is_empty() { "No name".into() } else { plain.trim().into() }
}

/// `name`, cut short for a pointer or a list.
pub(super) fn short(name: &str) -> String {
    let name = plain(name);
    if name.chars().count() <= MAX_NAME_CHARS {
        return name;
    }
    let mut cut: String = name.chars().take(MAX_NAME_CHARS - 1).collect();
    cut.push('…');
    cut
}

/// The first letter of `name`, for its avatar.
fn initial(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map_or_else(|| "?".into(), |c| c.to_uppercase().collect())
}

/// What someone in the room may do, after their name.
fn may(role: Role) -> &'static str {
    match role {
        Role::Owner => "has full control",
        Role::Edit => "can edit",
        Role::Comment => "can comment",
        Role::View => "can look",
    }
}

impl NodeCraftApp {
    /// Where this person is: the open canvas, the pointer if it is over it, and the selection.
    fn presence_here(&self, ctx: &egui::Context) -> Presence {
        // A private canvas isn't shared, nor is anything about being on it.
        if self.session.document().canvases().get(&self.canvas).is_none_or(|canvas| canvas.is_private()) {
            return Presence::default();
        }
        let cursor = ctx
            .pointer_hover_pos()
            .filter(|pointer| self.viewport.contains(*pointer))
            .map(|pointer| self.view.to_world(self.viewport.min, pointer))
            .map(|world| [world.x, world.y]);
        let selection = self.selection.nodes().iter().take(MAX_SELECTION).copied().collect();
        let presence = Presence { canvas: Some(self.canvas), cursor, selection };
        // A pointer far off the canvas (or a view gone wrong) isn't said; the selection still is.
        if presence.validate().is_ok() { presence } else { Presence { cursor: None, ..presence } }
    }

    /// Tells the room where this person is, if that changed and it has been long enough.
    pub(super) fn say_presence(&mut self, ctx: &egui::Context) {
        let presence = self.presence_here(ctx);
        let Some(live) = self.sharing.as_mut().and_then(|sharing| sharing.live.as_mut()) else { return };
        if !matches!(live.state, State::Connected(_)) || live.joining || live.said.as_ref() == Some(&presence) {
            return;
        }
        let now = Instant::now();
        if let Some(next) = live.said_at.map(|at| at + SAY_EVERY)
            && now < next
        {
            // Said once the wait is over, even if nothing moves meanwhile.
            ctx.request_repaint_after(next - now);
            return;
        }
        // A worker that has gone is noticed, and reported, by the next drive.
        if live.worker.presence(presence.clone()).is_ok() {
            live.said = Some(presence);
            live.said_at = Some(now);
        }
    }

    /// The others on this canvas: an outline round each card they have selected, its title row
    /// with it, and their pointer with their name, above the cards.
    pub(in crate::app) fn draw_people(&self, ui: &egui::Ui, viewport: Rect, t: &Tokens) {
        // While reconnecting, where the others were is out of date: nobody is drawn until then.
        let Some(live) = self.sharing.as_ref().and_then(|sharing| sharing.live.as_ref()).filter(|live| matches!(live.state, State::Connected(_))) else {
            return;
        };
        // Above the cards, which are layers of the canvas too, and below every panel.
        let layer = egui::LayerId::new(ui.layer_id().order, ui.id().with("people"));
        ui.ctx().set_sublayer(ui.layer_id(), layer);
        ui.ctx().move_to_top(layer);
        let painter = ui.ctx().layer_painter(layer).with_clip_rect(viewport);
        let here = live.status.people.iter().filter(|person| person.presence.canvas == Some(self.canvas));
        for person in here {
            let color = color(t, person);
            for id in &person.presence.selection {
                if let Some(rect) = self.painted.get(id) {
                    let rect = self.view.rect_to_screen(viewport.min, *rect).expand(t.presence_gap);
                    painter.rect_stroke(rect, t.card_radius, egui::Stroke::new(t.presence_ring, color), egui::StrokeKind::Outside);
                }
            }
            let Some([x, y]) = person.presence.cursor else { continue };
            let tip = self.view.to_screen(viewport.min, egui::pos2(x, y));
            if !viewport.contains(tip) {
                continue;
            }
            let size = t.presence_pointer;
            let arrow = vec![tip, tip + egui::vec2(0.0, size), tip + egui::vec2(size * 0.66, size * 0.66)];
            painter.add(egui::Shape::convex_polygon(arrow, color, egui::Stroke::new(t.presence_outline, t.presence_ink)));
            let galley = painter.layout_no_wrap(short(&person.name), egui::FontId::proportional(t.label_size), t.presence_ink);
            let pad = egui::vec2(t.label_gap * 2.0, t.label_gap);
            let pill = Rect::from_min_size(tip + egui::vec2(size * 0.6, size * 0.8), galley.size() + pad * 2.0);
            painter.rect_filled(pill, pill.height() * 0.5, color);
            painter.galley(pill.min + pad, galley, t.presence_ink);
        }
    }

    /// How many others are here now.
    pub(in crate::app) fn people_here(&self) -> usize {
        let live = self.sharing.as_ref().and_then(|sharing| sharing.live.as_ref()).filter(|live| matches!(live.state, State::Connected(_)));
        live.map_or(0, |live| live.status.people.len())
    }

    /// Each other person's initial, `most` of them in circles of `side`; clicking one goes to where
    /// they are.
    pub(in crate::app) fn people_avatars(&mut self, ui: &mut egui::Ui, most: usize, side: f32, t: &Tokens) {
        let Some(live) = self.sharing.as_ref().and_then(|sharing| sharing.live.as_ref()).filter(|live| matches!(live.state, State::Connected(_))) else {
            return;
        };
        let people = &live.status.people;
        let mut go = None;
        for person in people.iter().take(most) {
            if avatar(ui, person, side, t).clicked() {
                go = Some(person.presence.clone());
            }
        }
        if people.len() > most {
            ui.label(Type::Hint.text(format!("+{}", people.len() - most), t.text_muted));
        }
        if let Some(presence) = go {
            self.go_to(&presence);
        }
    }

    /// Opens the canvas another person is on and centres where they point, or the first card
    /// they have selected.
    pub(super) fn go_to(&mut self, presence: &Presence) {
        let Some(canvas) = presence.canvas else {
            self.notice = Some("They aren't on a canvas.".into());
            return;
        };
        if !self.session.document().canvases().contains_key(&canvas) {
            self.notice = Some("They're on a canvas you can't see.".into());
            return;
        }
        self.open_canvas(canvas);
        let at =
            presence.cursor.map(|[x, y]| egui::pos2(x, y)).or_else(|| presence.selection.iter().find_map(|id| self.painted.get(id)).map(|rect| rect.center()));
        if let Some(at) = at
            && self.view.center_on(self.viewport, f64::from(at.x), f64::from(at.y))
        {
            // Placed by hand: the canvas mustn't fit itself to its cards over it.
            self.centred = true;
        }
    }
}

/// `person`'s initial in a circle of `side`, to go to where they are.
fn avatar(ui: &mut egui::Ui, person: &Person, side: f32, t: &Tokens) -> egui::Response {
    // The hit square is at least `min_target`, the painted circle stays `side` (#1114).
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(side.max(t.min_target)), egui::Sense::click());
    ui.painter().circle_filled(rect.center(), side * 0.5, color(t, person));
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, initial(&person.name), egui::FontId::proportional(t.label_size), t.presence_ink);
    controls::ring(ui, &response, Rect::from_center_size(rect.center(), egui::Vec2::splat(side)), side * 0.5, t);
    let hint = if person.presence.canvas.is_some() { "click to go to them" } else { "not on a canvas" };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, short(&person.name)));
    response.on_hover_text(format!("{} · {} · {hint}", short(&person.name), may(person.role)))
}

/// What can be done about someone who came with a link.
enum Theirs {
    /// It is this one of the links made here.
    One(String),
    /// It isn't, or nobody can tell: why it can't be done here.
    Not(&'static str),
}

/// The link `person` came with, as the relay says. A name and role don't tell: two links may share
/// both, in this window or in another of the owner's.
fn theirs(person: &Person, links: &[(String, Grant)]) -> Theirs {
    match &person.link {
        Some(id) if links.iter().any(|(link, _)| link == id) => Theirs::One(id.clone()),
        Some(_) => Theirs::Not("Another window made the link they came with. Revoke it there."),
        None => Theirs::Not("This relay is an older one and doesn't say which link they came with. Revoke their link under Links."),
    }
}

/// The section of the panel: everyone else in the project, and what they may do. Its `links` are this
/// person's own; `asked` is what the person asked for.
pub(super) fn section(ui: &mut egui::Ui, t: &Tokens, live: &Live, links: &[(String, Grant)], all: &mut bool, asked: &mut Option<Act>) {
    let people = &live.status.people;
    controls::section_head(ui, t, "People", &if people.is_empty() { String::new() } else { people.len().to_string() });
    if people.is_empty() {
        controls::note(ui, t, "Nobody else is here.");
        return;
    }
    let owner = live.status.role == Some(Role::Owner);
    let shown = if *all { people.len() } else { people.len().min(FIRST) };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        controls::rows_in_view(
            ui,
            t.bar_height,
            shown,
            |at| people.get(at).map(|person| person.peer),
            |ui, at| {
                let Some(person) = people.get(at) else { return };
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = t.space_m;
                    if avatar(ui, person, t.presence_avatar, t).clicked() {
                        *asked = Some(Act::GoTo(person.presence.clone()));
                    }
                    let name = plain(&person.name);
                    let hint = match person.role {
                        // The relay passes on what they typed, or calls them this.
                        Role::Owner if person.name == OWNER_NAME => "Full control, by the join link".to_owned(),
                        Role::Owner => "Full control · chose this name themselves".to_owned(),
                        role => format!("{}, by a link", links::lets(role)),
                    };
                    Entry { name: &name, hint: &hint, ..Default::default() }.show(ui, t, |ui| {
                        if !owner || person.role == Role::Owner {
                            return;
                        }
                        let theirs = theirs(person, links);
                        let why_not = if let Theirs::Not(why) = &theirs { Some(*why) } else { None };
                        let say = format!("Remove {name}");
                        let clicked = controls::button("Remove").look(Look::Quiet).size(Size::Card).name(&say).enabled(why_not).show(ui, t).clicked();
                        if clicked && let Theirs::One(id) = theirs {
                            *asked = Some(Act::Ask(Question::Revoke { id }));
                        }
                    });
                });
            },
        );
    });
    if people.len() > shown && controls::button(format!("Show all {}", people.len())).size(Size::Card).name("Show everyone").show(ui, t).clicked() {
        *all = true;
    }
    if owner && people.iter().any(|person| person.role == Role::Owner) {
        controls::note(ui, t, "People who came by the join link can't be removed. To keep them out, stop and share the project in a new room.");
    }
}
