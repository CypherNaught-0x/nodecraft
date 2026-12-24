//! What is asked before something in a shared project that can't be taken back (#1237): a link's end,
//! stopping while links still let people in, and showing others a canvas that was private.
use super::*;

/// What is being asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Question {
    /// Takes a share link back.
    Revoke { id: String },
    /// Stops sharing while there are links.
    Stop,
    /// Shows a private canvas to everyone here.
    Show(CanvasId),
    /// Takes a canvas out of a project shared from elsewhere, by someone else or from another device.
    Take(CanvasId),
    /// A step through the history that shows these to everyone here.
    Step { redo: bool, shows: Vec<CanvasId> },
}

enum Reply {
    Yes,
    /// The other way to do it.
    Also,
    No,
}

/// A question as it is put.
struct Put {
    title: String,
    words: Vec<String>,
    yes: (&'static str, Look),
    also: Option<&'static str>,
}

fn people(n: usize) -> String {
    if n == 1 { "1 person".into() } else { format!("{n} people") }
}

impl NodeCraftApp {
    /// The question that is open, if any, with what its answer does.
    pub(super) fn sharing_question(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(question) = self.sharing.as_ref().and_then(|sharing| sharing.question.clone()) else { return };
        let put = self.put(&question);
        let reply = match put {
            // What it was about has gone meanwhile.
            None => Some(Reply::No),
            Some(put) => ask(ctx, t, put),
        };
        let Some(reply) = reply else { return };
        if let Some(sharing) = &mut self.sharing {
            sharing.question = None;
        }
        match (reply, question) {
            (Reply::No, _) => {}
            (Reply::Also, Question::Stop) => {
                let links = self.sharing.as_ref().map(Sharing::links_now).unwrap_or_default();
                for (id, _) in links {
                    self.revoke(&id);
                }
                self.stop_asked();
            }
            (_, Question::Stop) => self.stop_asked(),
            (_, Question::Revoke { id }) => {
                let named = self.sharing.as_ref().and_then(|sharing| sharing.links_now().into_iter().find(|(link, _)| *link == id));
                if self.revoke(&id)
                    && let Some((_, grant)) = named
                {
                    self.notice = self.notices.success(format!("The link for “{}” is revoked.", presence::plain(&grant.name)));
                }
            }
            (_, Question::Show(id)) => self.set_private(id, false),
            (_, Question::Take(id)) => self.set_private(id, true),
            (_, Question::Step { redo, .. }) => {
                self.session.swap_resource(Some(nodecraft_engine::private_cmds::MayShare));
                let stepped = self.step_history_now(if redo { "edit.redo" } else { "edit.undo" });
                self.session.swap_resource::<nodecraft_engine::private_cmds::MayShare>(None);
                self.notice = stepped.err().and_then(|error| self.notices.error(crate::palette::sentence(&error.message)));
            }
        }
    }

    fn revoke(&mut self, id: &str) -> bool {
        let done = self.session.dispatch("share.link_revoke", &json!({"id": id}));
        match done {
            Ok(_) => {
                if let Some(sharing) = &mut self.sharing {
                    sharing.link_keys.remove(id);
                }
                true
            }
            Err(error) => {
                self.notice = self.notices.error(crate::palette::sentence(&error.message));
                false
            }
        }
    }

    /// Asks how to stop when there are links that still let people in: whether it does.
    pub(in crate::app) fn asks_before_stop(&mut self) -> bool {
        let Some(sharing) = self.sharing.as_mut().filter(|sharing| sharing.live.is_some() && !sharing.links_now().is_empty()) else { return false };
        sharing.question = Some(Question::Stop);
        true
    }

    fn stop_asked(&mut self) {
        if let Err(error) = self.session.dispatch("share.stop", &json!({})) {
            self.notice = self.notices.error(crate::palette::sentence(&error.message));
        }
    }

    /// `question` in words, or `None` once there is nothing left to ask.
    fn put(&self, question: &Question) -> Option<Put> {
        let sharing = self.sharing.as_ref()?;
        let live = sharing.live.as_ref()?;
        let connected = matches!(live.state, State::Connected(_));
        let there = |id: &CanvasId, private: bool| self.session.document().canvases().get(id).is_some_and(|canvas| canvas.is_private() == private);
        Some(match question {
            Question::Revoke { id } => {
                let links = sharing.links_now();
                let (_, grant) = links.iter().find(|(link, _)| link == id)?;
                let mut words = vec!["Nobody can come in with it any more, and it can't be brought back.".to_owned()];
                match links::holders(live, id) {
                    Some(0) => {}
                    Some(1) => words.push("1 person is here with it and is put out. What they already received stays with them.".into()),
                    Some(n) => words.push(format!("{n} people are here with it and are put out. What they already received stays with them.")),
                    None => words.push("Whoever is here with it is put out. What they already received stays with them.".into()),
                }
                if !connected {
                    words.push("The relay can't be reached right now: until it is, the link still works.".into());
                }
                Put {
                    title: format!("Revoke the link for “{}”?", presence::plain(&grant.name)), words, yes: ("Revoke link", Look::DangerFinal), also: None
                }
            }
            Question::Stop => {
                let (title, yes, also) = if live.from_here {
                    ("Stop sharing?", "Stop sharing", "Revoke links and stop")
                } else {
                    ("Leave the shared project?", "Leave", "Revoke links and leave")
                };
                let count = sharing.links_now().len();
                if count == 0 {
                    return Some(Put { title: title.into(), words: Vec::new(), yes: (yes, Look::Primary), also: None });
                }
                let links = if count == 1 { "1 link still lets".to_owned() } else { format!("{count} links still let") };
                let mut words = vec![format!(
                    "{links} people in. The relay may keep the project after you stop, and links go on working there. They also work once you resume."
                )];
                if !connected {
                    words.push("The relay can't be reached right now, so links revoked now still work until you share this project again.".into());
                }
                let here = live.status.people.len();
                if connected && here > 0 {
                    words.push(format!("{} here now. What they have stays with them.", if here == 1 { "1 person is".into() } else { people(here) + " are" }));
                }
                Put { title: title.into(), words, yes: (yes, Look::Primary), also: Some(also) }
            }
            Question::Show(id) => {
                there(id, true).then_some(())?;
                let words =
                    vec!["Everyone in this project gets the canvas with its media. Making it private again doesn't take back what they received.".into()];
                Put { title: format!("Show “{}” to the others?", self.canvas_name(*id)), words, yes: ("Show it", Look::Primary), also: None }
            }
            Question::Take(id) => {
                there(id, false).then_some(())?;
                let words = vec![
                    "It is taken out of the shared project, and stays only in this window. Everyone else loses it, and so does the project it is shared from, even if that is yours on another device.".into(),
                    "Save a copy here to keep it.".into(),
                ];
                Put { title: format!("Take “{}” from the others?", self.canvas_name(*id)), words, yes: ("Keep it private", Look::DangerFinal), also: None }
            }
            Question::Step { redo, shows } => {
                // Something else was changed since: that step isn't the one that was asked about.
                if shows.is_empty() || self.session.step_would_share(*redo) != *shows {
                    return None;
                }
                let step = if *redo { "Redo" } else { "Undo" };
                let names: Vec<String> = shows.iter().take(3).map(|id| format!("“{}”", self.canvas_name(*id))).collect();
                let more = shows.len().saturating_sub(names.len());
                let more = if more > 0 { format!(" and {more} more") } else { String::new() };
                let words = vec![format!(
                    "This shows {}{more} to everyone in the project. Making it private again doesn't take back what they received.",
                    names.join(", ")
                )];
                Put { title: format!("{step} and share?"), words, yes: (step, Look::Primary), also: None }
            }
        })
    }
}

fn ask(ctx: &egui::Context, t: &Tokens, put: Put) -> Option<Reply> {
    let id = egui::Id::new("nodecraft.share.question");
    // None of these is undone by another key: Enter answers nothing.
    let keys = floating::answer_keys(ctx, id, None, floating::Keys::EscapeOnly);
    let mut reply = keys.escape.then_some(Reply::No);
    floating::ask(ctx, id, &put.title, t, |ui| {
        for words in &put.words {
            ui.label(egui::RichText::new(words).color(t.text));
        }
        floating::answers(ui, t, |ui| {
            let (yes, look) = put.yes;
            if controls::button(yes).look(look).show(ui, t).clicked() {
                reply = Some(Reply::Yes);
            }
            if controls::button("Cancel").look(Look::Quiet).show(ui, t).clicked() {
                reply = Some(Reply::No);
            }
            if let Some(also) = put.also
                && floating::apart(ui, t, controls::button(also).look(Look::Danger)).clicked()
            {
                reply = Some(Reply::Also);
            }
        });
    });
    reply
}
