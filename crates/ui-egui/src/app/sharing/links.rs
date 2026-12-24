//! The share links in the Share panel (#1237): each lets whoever has it into this project in one
//! role, until it runs out or is taken back. Making, changing and revoking one are the
//! `share.link_*` commands. The working link is made of a key only this window has, in memory: it
//! goes to the clipboard when the person asks for that, and nowhere else.
use super::*;
use crate::controls::{Entry, Field, MenuRow, Size, Tile};
use nodecraft_sync::{Grant, LinkKey, MAX_LINKS};
use std::collections::BTreeMap;

/// The links shown before the person asks for all of them.
const FIRST: usize = 6;
/// The most characters a name takes; what they may hold is checked in bytes.
pub(super) const NAME_CHARS: usize = nodecraft_graph::MAX_AUTHOR_BYTES;

const HOUR: u64 = 60 * 60;
const DAY: u64 = 24 * HOUR;

/// The working links made in this window, by id: the relay and the other windows know only their
/// hashes. Never written anywhere.
pub(super) type Keys = BTreeMap<String, LinkKey>;

/// The links as the panel shows them.
#[derive(Default)]
pub(super) struct LinksView {
    form: Option<Form>,
    all: bool,
    /// The name field takes the keyboard in the next frame.
    focus: bool,
}

/// A link being made, or changed.
struct Form {
    /// The link that is changed, and the terms it had; none for a new one.
    of: Option<(String, Grant)>,
    name: String,
    role: Role,
    lasts: Lasts,
    /// What the last try said.
    refused: Option<String>,
}

/// How long a link lets people in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lasts {
    /// As long as it did before it was changed.
    AsBefore,
    For(u64),
    UntilRevoked,
}

const CHOICES: [(Lasts, &str); 5] = [
    (Lasts::For(HOUR), "1 hour"),
    (Lasts::For(DAY), "1 day"),
    (Lasts::For(7 * DAY), "7 days"),
    (Lasts::For(30 * DAY), "30 days"),
    (Lasts::UntilRevoked, "Until you revoke it"),
];

impl Form {
    fn new(links: &[(String, Grant)]) -> Self {
        Self { of: None, name: free_name(links), role: Role::Edit, lasts: Lasts::For(7 * DAY), refused: None }
    }

    fn change(id: &str, grant: &Grant) -> Self {
        Self { of: Some((id.to_owned(), grant.clone())), name: grant.name.clone(), role: grant.role, lasts: Lasts::AsBefore, refused: None }
    }

    /// When it runs out, counted from `now`.
    fn expires(&self, now: u64) -> Option<u64> {
        match self.lasts {
            Lasts::AsBefore => self.of.as_ref().and_then(|(_, before)| before.expires),
            Lasts::For(secs) => Some(now.saturating_add(secs)),
            Lasts::UntilRevoked => None,
        }
    }

    fn lasts_shown(&self) -> String {
        match self.lasts {
            Lasts::AsBefore => format!("As now: {}", time_left(self.of.as_ref().and_then(|(_, before)| before.expires), now())),
            lasts => CHOICES.iter().find(|(choice, _)| *choice == lasts).map_or("", |(_, words)| words).into(),
        }
    }
}

/// A name no link has: people are told apart by it.
fn free_name(links: &[(String, Grant)]) -> String {
    let taken = |name: &str| links.iter().any(|(_, grant)| grant.name == name);
    // One more than there are links is always free.
    (1..=links.len().saturating_add(1)).map(|n| if n == 1 { "Guest".to_owned() } else { format!("Guest {n}") }).find(|name| !taken(name)).unwrap_or_default()
}

/// What is wrong with `name` as someone's name, if anything.
pub(super) fn wrong_name(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() { Some("Give the link a name, so you know whose it is.") } else { too_much(name) }
}

/// What is wrong with `name`, which may be left out.
pub(super) fn too_much(name: &str) -> Option<&'static str> {
    let name = name.trim();
    (!name.is_empty() && nodecraft_graph::validate_author(name).is_err()).then_some("That name is too long, or has something other than text in it.")
}

/// How much longer a link with `expires` works at `now`, short enough for its row.
fn time_left(expires: Option<u64>, now: u64) -> String {
    let Some(expires) = expires else { return "until revoked".into() };
    let secs = expires.saturating_sub(now);
    let count = |unit: u64, name: &str| {
        // Rounded, so a link just made for 7 days says so.
        let n = secs.saturating_add(unit / 2) / unit;
        format!("{n} {name}{} left", if n == 1 { "" } else { "s" })
    };
    match secs {
        0..60 => "under a minute left".into(),
        60..3570 => count(60, "minute"),
        3570..171_000 => count(HOUR, "hour"),
        _ => count(DAY, "day"),
    }
}

/// What a link in `role` lets its holder do, in a few words.
pub(super) fn lets(role: Role) -> &'static str {
    match role {
        Role::Owner => "Full control",
        Role::Edit => "Can edit",
        Role::Comment => "Can comment",
        Role::View => "Can look",
    }
}

/// The same in a sentence, below the choice.
fn explained(role: Role) -> &'static str {
    match role {
        Role::Owner | Role::Edit => "They change the project as you do. They can't make or revoke links.",
        Role::Comment => "They look around and write in discussions, and change nothing else.",
        Role::View => "They look around and change nothing.",
    }
}

/// The section of the panel. `asked` is what the person asked for.
pub(super) fn section(ui: &mut egui::Ui, t: &Tokens, live: &Live, links: &[(String, Grant)], keys: &Keys, view: &mut LinksView, asked: &mut Option<Act>) {
    let count = if links.is_empty() { String::new() } else { links.len().to_string() };
    controls::section_head(ui, t, "Links", &count);
    if links.is_empty() {
        controls::note(ui, t, "Give each person a link of their own. You can change it or take it back at any time.");
    }
    if !matches!(live.state, State::Connected(_)) {
        controls::standing(ui, t, Icon::Warning, t.stale, "The relay can't be reached: what you change here counts once it is.");
    }
    if !live.from_here {
        controls::note(ui, t, "Links made in another window aren't listed here.");
    }
    let shown = if view.all { links.len() } else { links.len().min(FIRST) };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        controls::rows_in_view(
            ui,
            t.bar_height,
            shown,
            |at| links.get(at).map(|(id, _)| id.clone()),
            |ui, at| {
                if let Some((id, grant)) = links.get(at) {
                    row(ui, t, (id, grant), keys.contains_key(id), view, asked);
                }
            },
        );
    });
    if links.len() > shown && controls::button(format!("Show all {}", links.len())).size(Size::Card).show(ui, t).clicked() {
        view.all = true;
    }
    // The form is there from the start where there is no link yet: that is what to do here.
    if links.is_empty() && view.form.is_none() {
        view.form = Some(Form::new(links));
    }
    if view.form.is_some() {
        form(ui, t, links, view, asked);
    } else {
        let why_not = (links.len() >= MAX_LINKS).then_some("A project has at most 256 links. Revoke one you no longer need.");
        if controls::button("New link").look(Look::Primary).icon(Icon::Plus).enabled(why_not).show(ui, t).clicked() {
            view.form = Some(Form::new(links));
            view.focus = true;
        }
    }
}

fn row(ui: &mut egui::Ui, t: &Tokens, (id, grant): (&str, &Grant), copies: bool, view: &mut LinksView, asked: &mut Option<Act>) {
    let name = presence::plain(&grant.name);
    let until = time_left(grant.expires, now());
    let hint = format!("{} · {until}", lets(grant.role));
    Entry { picture: Some(Tile::Letter(&name)), name: &name, hint: &hint, ..Default::default() }.show(ui, t, |ui| {
        let more = controls::icon_button(ui, t, Icon::More, &format!("Options for the link for {name}"), None, Size::Card, false);
        crate::stock::menu_popup(egui::Popup::menu(&more)).show(|ui| {
            ui.set_width(t.file_menu_width.min(ui.ctx().content_rect().width() - t.navigation_margin * 2.0));
            if (MenuRow { icon: Some(Icon::Sliders), name: "Change…", ..Default::default() }).show(ui, t).clicked() {
                view.form = Some(Form::change(id, grant));
                view.focus = true;
                ui.close();
            }
            if (MenuRow { icon: Some(Icon::Trash), name: "Revoke…", ..Default::default() }).show(ui, t).clicked() {
                *asked = Some(Act::Ask(Question::Revoke { id: id.to_owned() }));
                ui.close();
            }
        });
        let why_not = (!copies).then_some("Only the window that made a link can copy it, until it closes. Make a new one to invite someone.");
        let say = format!("Copy the link for {name}");
        if controls::button("Copy").size(Size::Card).name(&say).enabled(why_not).show(ui, t).clicked() {
            *asked = Some(Act::CopyLink(id.to_owned()));
        }
    });
}

fn form(ui: &mut egui::Ui, t: &Tokens, links: &[(String, Grant)], view: &mut LinksView, asked: &mut Option<Act>) {
    let Some(form) = &mut view.form else { return };
    let mut close = false;
    if let Some((id, before)) = &form.of {
        controls::section_head(ui, t, &format!("Change the link for {}", presence::plain(&before.name)), "");
        let others = links.iter().filter(|(other, _)| other != id);
        name_field(ui, t, others, &mut form.name, &mut view.focus);
    } else {
        if !links.is_empty() {
            controls::section_head(ui, t, "New link", "");
        }
        name_field(ui, t, links.iter(), &mut form.name, &mut view.focus);
    }
    let gap = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = t.space_xs;
    ui.label(Type::Label.text("What they can do", t.text_muted));
    controls::radios(ui, t, "What they can do", &mut form.role, &[(Role::View, "Look"), (Role::Comment, "Comment"), (Role::Edit, "Edit")]);
    controls::note(ui, t, explained(form.role));
    ui.spacing_mut().item_spacing.y = gap;
    let shown = form.lasts_shown();
    let changes = form.of.is_some();
    Field { label: "How long it works", ..Default::default() }.choice(ui, t, &shown, |ui| {
        let as_before = changes.then_some((Lasts::AsBefore, "As now"));
        for (lasts, words) in as_before.into_iter().chain(CHOICES) {
            if (MenuRow { name: words, chosen: Some(form.lasts == lasts), ..Default::default() }).show(ui, t).clicked() {
                form.lasts = lasts;
                ui.close();
            }
        }
    });
    if changes {
        controls::note(ui, t, "It stays the same link, and whoever is here with it goes on under the new terms.");
    }
    if let Some(refused) = &form.refused {
        remark(ui, t, Tone::Error, refused);
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(t.space_s);
        let why_not = wrong_name(&form.name);
        let words = if changes { "Save changes" } else { "Create and copy link" };
        let main = controls::button(words).look(Look::Primary);
        let main = if changes { main } else { main.icon(Icon::Copy) };
        if main.enabled(why_not).show(ui, t).clicked() {
            *asked = Some(Act::PutLink);
        }
        if (changes || !links.is_empty()) && controls::button("Cancel").look(Look::Quiet).show(ui, t).clicked() {
            close = true;
        }
    });
    if close {
        view.form = None;
    }
}

fn name_field<'a>(ui: &mut egui::Ui, t: &Tokens, mut others: impl Iterator<Item = &'a (String, Grant)>, name: &mut String, focus: &mut bool) {
    let same = others.any(|(_, grant)| grant.name == name.trim());
    let hint = if same {
        "Another link is called that. With a name of its own you can tell the two people apart."
    } else {
        "The others see it on this person's pointer and comments."
    };
    let id = egui::Id::new("nodecraft.share.link_name");
    let field = Field { label: "Who it is for", hint: Some(hint), error: wrong_name(name), limit: Some(NAME_CHARS), id: Some(id), ..Default::default() };
    let response = field.text(ui, t, name);
    if std::mem::take(focus) {
        response.request_focus();
        controls::select_all(ui, id, name);
    }
}

/// How many are here through the link with `grant`'s terms, which the relay calls them by; `None`
/// where another link has the same name and role, so nobody can tell.
pub(super) fn holders(live: &Live, links: &[(String, Grant)], grant: &Grant) -> Option<usize> {
    let same = |name: &str, role: Role| name == grant.name && role == grant.role;
    if links.iter().filter(|(_, other)| same(&other.name, other.role)).count() > 1 {
        return None;
    }
    let here = matches!(live.state, State::Connected(_));
    Some(live.status.people.iter().filter(|person| here && same(&person.name, person.role)).count())
}

impl Sharing {
    /// The links that let people in now, with their terms.
    pub(super) fn links_now(&self) -> Vec<(String, Grant)> {
        self.desk.try_borrow().map(|desk| desk.links.list(now())).unwrap_or_default()
    }

    /// The working link with `id`, if this window has its key and is still shared.
    pub(super) fn working_link(&self, id: &str) -> Option<String> {
        let relay = self.live.as_ref()?.link.relay();
        Some(JoinLink::new(relay, Key::Link(self.link_keys.get(id)?.clone())).ok()?.reveal())
    }

    /// Whether the link being changed is still there; one that isn't is let go of.
    pub(super) fn changed_link_is_gone(&mut self, links: &[(String, Grant)]) -> bool {
        let form = &mut self.panel.links.form;
        let gone = form.as_ref().and_then(|form| form.of.as_ref()).is_some_and(|(id, _)| !links.iter().any(|(link, _)| link == id));
        if gone {
            *form = None;
        }
        gone
    }
}

impl NodeCraftApp {
    /// Makes or changes the link as filled in, and copies one that is new: this was asked for with a
    /// press of the button that says so.
    pub(super) fn put_link(&mut self, ctx: &egui::Context) {
        let Some(form) = self.sharing.as_ref().and_then(|sharing| sharing.panel.links.form.as_ref()) else { return };
        let (command, mut params) = match &form.of {
            Some((id, _)) => ("share.link_update", json!({"id": id})),
            None => ("share.link_create", json!({})),
        };
        let changes = form.of.is_some();
        if let Some(params) = params.as_object_mut() {
            params.insert("role".into(), json!(form.role));
            params.insert("name".into(), json!(form.name.trim()));
            params.insert("expires".into(), json!(form.expires(now())));
        }
        let name = presence::plain(form.name.trim());
        let made = self.session.dispatch(command, &params);
        let Some(sharing) = &mut self.sharing else { return };
        let made = match made {
            Ok(made) => made,
            Err(error) => {
                if let Some(form) = &mut sharing.panel.links.form {
                    form.refused = Some(crate::palette::sentence(&error.message));
                }
                return;
            }
        };
        sharing.panel.links.form = None;
        if changes {
            self.notice = self.notices.success(format!("The link for “{name}” is changed."));
            return;
        }
        let text = |field| made.get(field).and_then(serde_json::Value::as_str);
        if let (Some(id), Some(key)) = (text("id"), text("key").and_then(|key| key.parse().ok())) {
            sharing.link_keys.insert(id.to_owned(), key);
            let id = id.to_owned();
            self.copy_link(ctx, &id);
        }
    }

    /// Puts the working link `id` on the clipboard, as the person asked. The notice doesn't hold it.
    pub(super) fn copy_link(&mut self, ctx: &egui::Context, id: &str) {
        let Some(sharing) = &self.sharing else { return };
        let link = sharing.working_link(id);
        let name = sharing.links_now().into_iter().find(|(link, _)| link == id).map(|(_, grant)| presence::plain(&grant.name));
        self.notice = match (link, name) {
            (Some(link), Some(name)) => {
                ctx.copy_text(link);
                self.notices.success(format!("The link for “{name}” is copied. They paste it under Share, Join in NodeCraft."))
            }
            _ => self.notices.warning("That link no longer works, so it isn't copied."),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_says_how_much_longer_it_works() {
        let now = 1_000_000;
        for (secs, says) in [
            (0, "under a minute left"),
            (59, "under a minute left"),
            (60, "1 minute left"),
            (3569, "59 minutes left"),
            (3599, "1 hour left"),
            (DAY - 3, "24 hours left"),
            (170_999, "47 hours left"),
            (171_000, "2 days left"),
            (7 * DAY - 3, "7 days left"),
        ] {
            assert_eq!(time_left(Some(now + secs), now), says, "{secs}");
        }
        assert_eq!(time_left(Some(now - 5), now), "under a minute left", "a clock that is ahead");
        assert!(time_left(Some(u64::MAX), 0).ends_with(" days left"));
        assert_eq!(time_left(None, now), "until revoked");
    }
}
