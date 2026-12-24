//! Publishing a Technique (#93): a panel over the canvas that is filled in from the start.
//! `technique.draft` suggests the names, inputs, outputs and settings of the cards it was opened
//! for, or of the last version; `technique.check` judges it again whenever it or the document
//! changes, and what it finds stands beside the field it is about; `technique.publish` does it.
//! Afterwards the panel says where the version went and offers to use it.
use super::NodeCraftApp;
use super::notices::{NoticeKind, Target};
use crate::controls::{self, Field, Look, Size, Tile};
use crate::feedback::{Tone, remark};
use crate::icons::Icon;
use crate::ids;
use crate::preview::Previews;
use crate::stock::StockUi as _;
use crate::theme::Tokens;
use crate::type_roles::Role;
use egui::{Layout, Stroke, StrokeKind, Ui, vec2};
use nodecraft_engine::Session;
use nodecraft_engine::session::DocumentLineage;
use nodecraft_engine::settings::ProviderSettings;
use nodecraft_engine::technique_cmds::{
    self, TechniqueChangeKind, TechniqueCheck, TechniqueDraft, TechniqueDraftParam, TechniqueDraftPort, TechniqueIssue, TechniqueParamChoice, TechniquePart,
    TechniquePortChoice,
};
use nodecraft_engine::technique_node_cmds::{MAX_UPGRADES, behind};
use nodecraft_graph::{Canvas, MAX_TECHNIQUE_NAME_BYTES, Node, Project};
use nodecraft_types::{CanvasId, Error, ErrorKind, Modality, NodeId, PortType, TechniqueId, Value};
use serde_json::{Value as Json, json};
use std::collections::BTreeSet;

/// What the command is called wherever it can be chosen.
pub(super) const LABEL: &str = "Publish as Technique…";
/// The command behind it, which the palette lists under [`LABEL`].
pub(super) const COMMAND: &str = "technique.draft";
/// Most techniques a card's menu offers a new version of; the Techniques panel has them all.
const MAX_OFFERED: usize = 5;
/// Said when another panel than the one asked for has to be dealt with first.
const ANOTHER_FIRST: &str = "Publish or cancel this one first. It has changes of yours.";
/// Nothing in sight was changed, but there is something to lose.
const ANOTHER_DRAFT_FIRST: &str = "Publish or cancel this one first. It has changes of yours under another choice of “Publish as”.";
/// Longest description, in characters: it is a line or two, not a manual.
const MAX_DESCRIPTION: usize = 1000;
/// The parts of a draft that are lists.
const LISTS: [TechniquePart; 3] = [TechniquePart::Inputs, TechniquePart::Outputs, TechniquePart::Params];

/// The panel, while it is open.
pub(super) struct Publishing {
    canvas: CanvasId,
    lineage: DocumentLineage,
    /// The cards it was opened for; all of the canvas when there are none.
    nodes: Vec<NodeId>,
    stage: Stage,
    /// It was asked for again, and goes in front of the other panels.
    front: bool,
    /// Set aside, and it was said that it waits though its canvas is back.
    said: bool,
}

enum Stage {
    Fill(Box<Form>),
    Done(Published),
}

impl Publishing {
    /// What was published is told in a panel of its own: it opens at its top, at its own size.
    pub(super) fn panel_id(&self) -> egui::Id {
        egui::Id::new(if matches!(self.stage, Stage::Fill(_)) { "nodecraft.publish_technique" } else { "nodecraft.published_technique" })
    }

    /// Whether it holds what a person filled in, which would be lost with it.
    fn edited(&self) -> bool {
        matches!(&self.stage, Stage::Fill(form) if form.holds())
    }
}

/// A technique that was published from a canvas.
pub(super) struct Before {
    technique: TechniqueId,
    name: String,
    /// The last version there is.
    version: u32,
    /// The number the next one gets: that of a version that was removed isn't used again.
    next: u32,
}

/// What is being filled in.
struct Form {
    /// What can be published from this canvas again.
    before: Vec<Before>,
    /// The names of what the last version had and this canvas no longer has.
    missing: Vec<String>,
    /// The fields that aren't lists. The lists are in the three sections until it is checked.
    of: TechniqueDraft,
    tags: String,
    /// The [`Form::texts`] as they were drafted; none for one that was changed by hand since.
    drafted: [Option<String>; 4],
    inputs: Section,
    outputs: Section,
    settings: Section,
    checked: Option<Checked>,
    /// Why the last try to publish failed.
    error: Option<String>,
}

/// The inputs, the outputs or the settings: what the draft has by itself, and what a person did about it.
/// These are kept apart and put together to be shown ([`Section::rows`]). So another draft can take the
/// place of this one, or a card can go and come back, and nothing a person did has to be found again.
#[derive(Default)]
struct Section {
    /// What was drafted.
    own: Vec<Line>,
    /// In the order its rows are shown in.
    did: Vec<Did>,
    choices: Vec<Choice>,
    /// The cards of any of these that aren't on the canvas now. Their rows are back when they are.
    gone: BTreeSet<NodeId>,
    /// What an earlier draft had by itself of a card that was gone when this one was filled in.
    away: Vec<At>,
}

/// A port or a parameter of a card.
#[derive(Clone, Debug, PartialEq)]
struct At {
    node: NodeId,
    of: String,
}

/// One input, output or setting.
#[derive(Clone)]
struct Line {
    at: At,
    name: String,
    description: String,
    key: Option<String>,
}

/// What a person did about one port or parameter, in this draft or in one before.
#[derive(Clone)]
struct Did {
    at: At,
    name: Typed,
    description: Typed,
    /// Put into a draft that doesn't have it by itself.
    added: bool,
    /// Taken out. Only a person takes a row out for good.
    taken: bool,
    /// Whether it was taken out before it was added to a draft that doesn't have it by itself.
    was_taken: bool,
    /// Added to such a draft and taken out again, with the words typed meanwhile. That says nothing about a
    /// draft that has it by itself.
    dropped: Option<[Typed; 2]>,
    /// Whether this draft has it or has offered it. If not, what was done about it waits for one that does.
    here: bool,
    /// The name of its row in a draft that doesn't have it by itself.
    given: String,
}

/// A name or a description, as far as a person typed it. Else the words are those of the draft it is in.
#[derive(Clone, Default)]
struct Typed {
    text: Option<String>,
    /// It was typed in a draft before this one, so to write what this one says is a choice as well.
    before: bool,
}

/// Something that could be one.
struct Choice {
    at: At,
    /// The name it would get, and what its card is called.
    name: String,
    card: String,
    /// What it is, and what the card holds or is set to now.
    what: String,
    now: String,
    /// None for a setting.
    port_type: Option<PortType>,
}

/// The last check, and what it was a check of.
struct Checked {
    /// [`technique_cmds::check_stamp`]: the document, the catalog and the providers.
    basis: [u8; 32],
    /// Everything that was filled in, whether or not it is used.
    all: TechniqueDraft,
    /// The draft as the commands take it: without an input or a setting none of the outputs is made from.
    sent: TechniqueDraft,
    /// The rows of `inputs` and `settings` that are in it.
    inputs: Vec<usize>,
    settings: Vec<usize>,
    found: Result<TechniqueCheck, String>,
}

/// A version that was just published.
struct Published {
    name: String,
    technique: TechniqueId,
    version: u32,
    canvas: CanvasId,
    kept: bool,
    /// Why the library can't keep it.
    unkeepable: Option<String>,
    /// How many cards were upgraded to it, and how many of their values it didn't take.
    upgraded: Option<(usize, u64)>,
    error: Option<String>,
}

/// What was asked for, done once the panel is drawn.
enum Ask {
    /// Fill it in for a new technique, or for the next version of this one.
    Start(Option<TechniqueId>),
    Publish,
    Select(Vec<NodeId>),
    Show(NodeId),
    Use,
    OpenAsApp,
    Upgrade,
    Keep,
    Close,
}

/// The techniques last published from `canvas`, by name.
pub(super) fn published_from(document: &Project, canvas: CanvasId) -> Vec<Before> {
    let versions = || document.canvases().values().filter_map(Canvas::technique_info);
    let mut found: Vec<Before> = Vec::new();
    for info in versions().filter(|info| !info.retired && info.source == Some(canvas)) {
        match found.iter_mut().find(|known| known.technique == info.id) {
            Some(known) if known.version < info.version => (known.name, known.version) = (info.name.clone(), info.version),
            Some(_) => {}
            None => {
                // By name; there are only ever a few.
                let at = found.iter().position(|known| (&known.name, known.technique) > (&info.name, info.id)).unwrap_or(found.len());
                found.insert(at, Before { technique: info.id, name: info.name.clone(), version: info.version, next: 0 });
            }
        }
    }
    for known in &mut found {
        known.next = versions().filter(|info| info.id == known.technique).map(|info| info.version).max().unwrap_or(0).saturating_add(1);
    }
    found
}

/// The rows of a card's menu: publishing the selection, or the next version of what this canvas
/// was published as. `Some(None)` is a new technique.
pub(super) fn menu(ui: &mut Ui, document: &Project, canvas: CanvasId) -> Option<Option<TechniqueId>> {
    let mut chosen = None;
    if ui.menu_row(Icon::Publish, LABEL, None).on_hover_text("Pack the selected cards into one card, to use again or to open as an app").clicked() {
        chosen = Some(None);
    }
    let before = published_from(document, canvas);
    for Before { technique, name, version, .. } in before.iter().take(MAX_OFFERED) {
        let name = super::sheet_view::line(name);
        // Its name is only needed to tell it from others.
        let label = if before.len() == 1 { "Publish new version…".to_owned() } else { format!("New version of “{name}”…") };
        if ui.menu_row(Icon::Publish, &label, None).on_hover_text(format!("Publish “{name}” again, filled in from version {version}")).clicked() {
            chosen = Some(Some(*technique));
        }
    }
    chosen
}

fn unreadable() -> Error {
    Error::new(ErrorKind::Internal, "The Technique couldn't be read. Try again.")
}

/// Those of `nodes` that are still on the canvas; none when they were all deleted, which isn't the
/// same as an empty list: that means the whole canvas.
fn still_there(nodes: &[NodeId], source: &Canvas) -> Option<Vec<NodeId>> {
    let there: Vec<NodeId> = nodes.iter().copied().filter(|node| source.nodes().contains_key(node)).collect();
    (nodes.is_empty() || !there.is_empty()).then_some(there)
}

impl Typed {
    fn write(&mut self, text: &str, own: &str) {
        self.text = (self.before || text != own).then(|| text.to_owned());
    }
}

impl Did {
    fn new(at: &At) -> Self {
        let (name, description) = Default::default();
        Self { at: at.clone(), name, description, added: false, taken: false, was_taken: false, dropped: None, here: true, given: String::new() }
    }

    fn typed(&self) -> bool {
        self.name.text.is_some() || self.description.text.is_some()
    }
}

impl Section {
    fn ports(rows: Vec<TechniqueDraftPort>, choices: Vec<TechniquePortChoice>, input: bool) -> Self {
        let row = |row: TechniqueDraftPort| Line { at: At { node: row.node, of: row.port }, name: row.name, description: row.description, key: row.key };
        let choice = |choice: TechniquePortChoice| {
            let now = match choice.example {
                _ if !input => String::new(),
                _ if !choice.fillable => "can only be wired, not filled in as an app".to_owned(),
                Some(example) => format!("for example “{example}”"),
                None => String::new(),
            };
            let (at, what) = (At { node: choice.node, of: choice.port }, kind_words(choice.port_type).to_owned());
            Choice { at, name: choice.name, card: choice.card, what, now, port_type: Some(choice.port_type) }
        };
        Self { own: rows.into_iter().map(row).collect(), choices: choices.into_iter().map(choice).collect(), ..Self::default() }
    }

    fn settings(rows: Vec<TechniqueDraftParam>, choices: Vec<TechniqueParamChoice>) -> Self {
        let row = |row: TechniqueDraftParam| Line { at: At { node: row.node, of: row.param }, name: row.name, description: row.description, key: row.key };
        let choice = |choice: TechniqueParamChoice| {
            let now = match choice.problem {
                Some(_) => "on a choice its provider switched off".to_owned(),
                None => choice.example.map(|now| format!("now “{now}”")).unwrap_or_default(),
            };
            let at = At { node: choice.node, of: choice.param };
            Choice { at, name: choice.name, card: choice.card, what: choice.label, now, port_type: None }
        };
        Self { own: rows.into_iter().map(row).collect(), choices: choices.into_iter().map(choice).collect(), ..Self::default() }
    }

    /// What this draft has by itself there.
    fn own(&self, at: &At) -> Option<&Line> {
        self.own.iter().find(|own| own.at == *at)
    }

    /// The rows as they are shown and published: the draft's own, then those there because of a person.
    fn rows(&self) -> Vec<Line> {
        let more = self.did.iter().filter(|did| did.here && did.dropped.is_none() && (did.added || did.typed()) && self.own(&did.at).is_none());
        let more = more.map(|did| Line { at: did.at.clone(), name: did.given.clone(), description: String::new(), key: None });
        let there = self.own.iter().cloned().chain(more).filter(|row| !self.gone.contains(&row.at.node));
        let done = |mut row: Line| {
            let Some(did) = self.did.iter().find(|did| did.at == row.at) else { return Some(row) };
            for (words, typed) in [(&mut row.name, &did.name), (&mut row.description, &did.description)] {
                if let Some(text) = &typed.text {
                    words.clone_from(text);
                }
            }
            (!did.taken).then_some(row)
        };
        there.filter_map(done).collect()
    }

    fn draft(&self) -> Vec<TechniqueDraftPort> {
        let port = |row: Line| TechniqueDraftPort {
            node: row.at.node,
            port: row.at.of,
            name: row.name.trim().to_owned(),
            description: row.description.trim().to_owned(),
            key: row.key,
        };
        self.rows().into_iter().map(port).collect()
    }

    /// Whether a person made it other than it is by itself. What waits for another draft is no change of
    /// this one, nor is it to have added there what this one has anyway.
    fn edited(&self) -> bool {
        self.did.iter().any(|did| {
            let own = self.own(&did.at).is_some();
            did.here && ((did.typed() && (own || did.dropped.is_none())) || if did.taken { own } else { did.added && !own })
        })
    }

    /// Whether anything a person did is in it, for this draft or for one before.
    fn holds(&self) -> bool {
        self.did.iter().any(|did| did.typed() || did.added || did.taken)
    }

    /// Notes what a person does there, given what the draft has by itself.
    fn act(&mut self, at: &At, act: impl FnOnce(&mut Did, Option<&Line>)) {
        let own = self.own.iter().find(|own| own.at == *at);
        if let Some(did) = self.did.iter_mut().find(|did| did.at == *at) {
            return act(did, own);
        }
        let mut did = Did::new(at);
        act(&mut did, own);
        self.did.push(did);
    }

    /// A person made `row` say this.
    fn write(&mut self, row: &Line, name: &str, description: &str) {
        self.act(&row.at, |did, own| {
            let words = own.map_or((did.given.as_str(), ""), |own| (&own.name, &own.description));
            if name != row.name {
                did.name.write(name, words.0);
            }
            if description != row.description {
                did.description.write(description, words.1);
            }
        });
    }

    fn take_out(&mut self, at: &At) {
        self.act(at, |did, own| {
            if own.is_some() || !did.added {
                did.taken = true;
                return;
            }
            (did.added, did.taken) = (false, did.was_taken);
            let mut typed = [Typed::default(), Typed::default()];
            for (words, kept) in [&mut did.name, &mut did.description].into_iter().zip(&mut typed) {
                if !words.before {
                    std::mem::swap(words, kept);
                }
            }
            did.dropped = Some(typed);
        });
    }

    /// Puts a row in, or back as it was; `name` is for one that never had any. It comes last, unless it has
    /// a place in the draft.
    fn put(&mut self, at: &At, name: String) {
        if self.own(at).is_none()
            && let Some(before) = self.did.iter().position(|did| did.at == *at)
        {
            let did = self.did.remove(before);
            self.did.push(did);
        }
        self.act(at, |did, own| {
            if own.is_none() && !did.added {
                did.was_taken = did.taken;
            }
            (did.taken, did.here) = (false, true);
            did.added |= own.is_none();
            if own.is_none()
                && let Some(typed) = did.dropped.take()
            {
                for (words, kept) in [&mut did.name, &mut did.description].into_iter().zip(typed) {
                    if words.text.is_none() {
                        *words = kept;
                    }
                }
            }
            if did.given.is_empty() {
                did.given = name;
            }
        });
    }

    /// Goes along with a change of the document, which `now` was drafted from. The rows stay as they are,
    /// and one whose card was away since before this draft comes in where it is drafted now.
    /// `again` is for the next version, which also takes in what the last one had and is only found now.
    fn follow(&mut self, source: &Canvas, now: Option<Self>, again: bool) {
        let there = |node: &NodeId| source.nodes().contains_key(node);
        let all = self.own.iter().map(|own| &own.at).chain(self.did.iter().map(|did| &did.at)).chain(&self.away);
        self.gone = all.map(|at| at.node).filter(|node| !there(node)).collect();
        let Some(now) = now else {
            self.choices.retain(|choice| there(&choice.at.node));
            return;
        };
        self.choices = now.choices;
        let mut place = 0;
        for row in now.own {
            match self.own.iter_mut().zip(1..).find(|(mine, _)| mine.at == row.at) {
                Some((mine, next)) => {
                    place = next;
                    if again && mine.key.is_none() {
                        *mine = row;
                    }
                }
                None if again || self.away.contains(&row.at) => {
                    self.own.insert(place.min(self.own.len()), row);
                    place += 1;
                }
                None => {}
            }
        }
        self.away.retain(|at| !there(&at.node));
        self.look_for_done();
    }

    /// Takes over what a person did in `from`, which was filled in for something else.
    fn carry(&mut self, from: Self) {
        let lost = from.own.into_iter().map(|own| own.at).filter(|at| from.gone.contains(&at.node));
        self.away = from.away.into_iter().chain(lost).filter(|at| self.own(at).is_none()).collect();
        (self.gone, self.did) = (from.gone, from.did);
        for did in &mut self.did {
            did.here = false;
            if let Some(dropped) = &mut did.dropped {
                *dropped = Default::default();
            }
            for typed in [&mut did.name, &mut did.description] {
                typed.before = typed.text.is_some();
            }
        }
        self.look_for_done();
    }

    /// Notes which of the things a person did something about are here, or are now.
    fn look_for_done(&mut self) {
        let Self { own, did, choices, .. } = self;
        for did in did.iter_mut().filter(|did| !did.here) {
            did.here = own.iter().any(|own| own.at == did.at) || choices.iter().any(|choice| choice.at == did.at);
        }
    }

    /// Names the rows that are here for what a person did in another draft, as none was added by that
    /// name. No two are called the same, nor like one of `taken`.
    fn name_rows(&mut self, mut taken: Vec<String>) {
        let Self { own, did, choices, .. } = self;
        for did in did.iter_mut().filter(|did| did.here && did.given.is_empty() && !own.iter().any(|own| own.at == did.at)) {
            if let Some(choice) = choices.iter().find(|choice| choice.at == did.at) {
                did.given = free_name(&choice.name, &taken);
                taken.push(did.given.clone());
            }
        }
    }
}

impl Form {
    fn new(session: &Session, canvas: CanvasId, nodes: &[NodeId], technique: Option<TechniqueId>) -> Result<Self, Error> {
        let suggestion = technique_cmds::suggestion(session, canvas, nodes.to_vec(), technique)?;
        let mut of = suggestion.draft;
        let tags = of.tags.join(", ");
        Ok(Self {
            drafted: [&of.name, &of.description, &of.category, &tags].map(|text| Some(text.clone())),
            before: published_from(session.document(), canvas),
            missing: suggestion.missing,
            tags,
            inputs: Section::ports(std::mem::take(&mut of.inputs), suggestion.inputs, true),
            outputs: Section::ports(std::mem::take(&mut of.outputs), suggestion.outputs, false),
            settings: Section::settings(std::mem::take(&mut of.params), suggestion.params),
            of,
            checked: None,
            error: None,
        })
    }

    /// [`Self::new`] for those of `nodes` that are left.
    fn anew(session: &Session, canvas: CanvasId, nodes: &[NodeId], technique: Option<TechniqueId>) -> Result<Self, Error> {
        let left = session.document().canvases().get(&canvas).and_then(|source| still_there(nodes, source));
        match left {
            // The next version is about the cards of the last one, whatever was selected.
            None if technique.is_none() => Err(Error::new(ErrorKind::Conflict, "The cards you selected are gone. Cancel, and select others.")),
            left => Self::new(session, canvas, &left.unwrap_or_default(), technique),
        }
    }

    /// What is written in a field of its own: the name, what it does, the category and the tags.
    fn texts(&mut self) -> [&mut String; 4] {
        [&mut self.of.name, &mut self.of.description, &mut self.of.category, &mut self.tags]
    }

    fn sections(&mut self) -> [&mut Section; 3] {
        [&mut self.inputs, &mut self.outputs, &mut self.settings]
    }

    /// Whether a person changed something in it, which would be lost with it.
    fn edited(&self) -> bool {
        let texts = [&self.of.name, &self.of.description, &self.of.category, &self.tags];
        texts.iter().zip(&self.drafted).any(|(text, drafted)| drafted.as_ref() != Some(text))
            || [&self.inputs, &self.outputs, &self.settings].into_iter().any(Section::edited)
    }

    /// Whether it holds anything a person did, also for what else it can be published as.
    fn holds(&self) -> bool {
        self.edited() || [&self.inputs, &self.outputs, &self.settings].into_iter().any(Section::holds)
    }

    /// Takes over what a person did in `from`, which was filled in for something else.
    fn carry(&mut self, mut from: Self) {
        let drafted = std::mem::take(&mut from.drafted);
        let texts = from.texts().map(std::mem::take);
        let changed: Vec<Option<String>> = texts.into_iter().zip(drafted).map(|(text, drafted)| (drafted.as_ref() != Some(&text)).then_some(text)).collect();
        for (drafted, _) in self.drafted.iter_mut().zip(&changed).filter(|(_, changed)| changed.is_some()) {
            *drafted = None;
        }
        for (mine, changed) in self.texts().into_iter().zip(changed) {
            *mine = changed.unwrap_or_else(|| std::mem::take(mine));
        }
        for (mine, theirs) in self.sections().into_iter().zip(from.sections()) {
            mine.carry(std::mem::take(theirs));
        }
        self.name_rows();
    }

    /// The names in `part`, and for a port those of the inputs and the outputs together.
    fn names(&self, part: TechniquePart) -> Vec<String> {
        let sections = if part == TechniquePart::Params { vec![&self.settings] } else { vec![&self.inputs, &self.outputs] };
        sections.into_iter().flat_map(Section::rows).map(|row| row.name).collect()
    }

    fn name_rows(&mut self) {
        for part in LISTS {
            let taken = self.names(part);
            self.section_mut(part).name_rows(taken);
        }
    }

    /// Everything as it is filled in now.
    fn draft(&self) -> TechniqueDraft {
        let mut tags: Vec<String> = Vec::new();
        for tag in self.tags.split(',').map(str::trim).filter(|tag| !tag.is_empty()) {
            if !tags.iter().any(|known| known == tag) {
                tags.push(tag.to_owned());
            }
        }
        let param =
            |row: TechniqueDraftPort| TechniqueDraftParam { node: row.node, param: row.port, name: row.name, description: row.description, key: row.key };
        TechniqueDraft {
            canvas: self.of.canvas,
            technique: self.of.technique,
            name: self.of.name.trim().to_owned(),
            description: self.of.description.trim().to_owned(),
            category: self.of.category.trim().to_owned(),
            tags,
            inputs: self.inputs.draft(),
            outputs: self.outputs.draft(),
            params: self.settings.draft().into_iter().map(param).collect(),
        }
    }

    /// Checks it again when it, the document, the catalog or a provider isn't what was last
    /// checked. Only local work: nothing is asked of a provider.
    fn check(&mut self, session: &Session, canvas: CanvasId, nodes: &[NodeId], settings: impl FnOnce() -> ProviderSettings) {
        let basis = technique_cmds::check_stamp(session);
        let mut all = self.draft();
        let moved_on = match &self.checked {
            Some(checked) if checked.basis == basis && checked.all == all => return,
            Some(checked) => checked.basis != basis,
            None => false,
        };
        let Some(source) = session.document().canvases().get(&canvas) else { return };
        if moved_on {
            self.before = published_from(session.document(), canvas);
            // The project may have gone back to before it was published: this makes a new one then.
            if self.of.technique.is_some_and(|technique| !self.before.iter().any(|before| before.technique == technique)) {
                self.of.technique = None;
                self.missing.clear();
                self.sections().into_iter().flat_map(|section| &mut section.own).for_each(|row| row.key = None);
            }
            let again = self.of.technique.is_some();
            let now = Self::anew(session, canvas, nodes, self.of.technique).ok().map(|mut now| {
                self.missing = std::mem::take(&mut now.missing);
                now.sections().map(std::mem::take)
            });
            let mut now = now.into_iter().flatten();
            for section in self.sections() {
                section.follow(source, now.next(), again);
            }
            self.name_rows();
            all = self.draft();
        }
        let made_from = nodecraft_graph::upstream_of(source, all.outputs.iter().map(|output| output.node));
        let used = |rows: &[NodeId]| -> Vec<usize> { rows.iter().enumerate().filter(|(_, node)| made_from.contains(node)).map(|(at, _)| at).collect() };
        let inputs = used(&all.inputs.iter().map(|row| row.node).collect::<Vec<_>>());
        let settings_used = used(&all.params.iter().map(|row| row.node).collect::<Vec<_>>());
        let mut sent = all.clone();
        sent.inputs.retain(|row| made_from.contains(&row.node));
        sent.params.retain(|row| made_from.contains(&row.node));
        let found = technique_cmds::check(session, &sent, &settings()).map_err(|error| crate::palette::sentence(&error.message));
        self.checked = Some(Checked { basis, all, sent, inputs, settings: settings_used, found });
    }

    fn found(&self) -> Option<&TechniqueCheck> {
        self.checked.as_ref()?.found.as_ref().ok()
    }

    /// What keeps it from being published.
    fn why_not(&self) -> Option<&str> {
        match self.checked.as_ref().map(|checked| &checked.found) {
            Some(Ok(found)) => found.issues.first().map(|issue| issue.message.as_str()),
            Some(Err(error)) => Some(error),
            None => Some("It is still being checked"),
        }
    }

    /// The first thing wrong with row `at` of `part`; of the section itself without one.
    fn issue(&self, part: TechniquePart, at: Option<usize>) -> Option<&TechniqueIssue> {
        let checked = self.checked.as_ref()?;
        let sent = |rows: &[usize], at: usize| rows.iter().position(|row| *row == at);
        let index = match (part, at) {
            (TechniquePart::Inputs, Some(at)) => Some(sent(&checked.inputs, at)?),
            (TechniquePart::Params, Some(at)) => Some(sent(&checked.settings, at)?),
            _ => at,
        };
        let found = checked.found.as_ref().ok()?;
        found.issues.iter().find(|issue| issue.part == part && issue.index == index)
    }

    /// Whether row `at` counts: some output is made from its card.
    fn used(&self, part: TechniquePart, at: usize) -> bool {
        self.checked.as_ref().is_none_or(|checked| match part {
            TechniquePart::Inputs => checked.inputs.contains(&at),
            TechniquePart::Params => checked.settings.contains(&at),
            _ => true,
        })
    }

    fn section(&self, part: TechniquePart) -> &Section {
        match part {
            TechniquePart::Inputs => &self.inputs,
            TechniquePart::Outputs => &self.outputs,
            _ => &self.settings,
        }
    }

    fn section_mut(&mut self, part: TechniquePart) -> &mut Section {
        match part {
            TechniquePart::Inputs => &mut self.inputs,
            TechniquePart::Outputs => &mut self.outputs,
            _ => &mut self.settings,
        }
    }
}

/// What kind of thing a port takes or gives, in a word or two.
fn kind_words(port_type: PortType) -> &'static str {
    match (port_type.modality, port_type.many) {
        (Modality::Text, false) => "Text",
        (Modality::Text, true) => "Several texts",
        (Modality::Image, false) => "Image",
        (Modality::Image, true) => "Several images",
        (Modality::Video, false) => "Video",
        (Modality::Video, true) => "Several videos",
        (Modality::Audio, false) => "Sound",
        (Modality::Audio, true) => "Several sounds",
        (Modality::Mesh, false) => "3D model",
        (Modality::Mesh, true) => "Several 3D models",
        (Modality::Style, false) => "Style",
        (Modality::Style, true) => "Several styles",
        (Modality::Document, false) => "Document",
        (Modality::Document, true) => "Several documents",
    }
}

impl Choice {
    /// What stands under the name: what it is, its card, and what is on it now.
    fn words(&self, name: &str) -> String {
        let port = self.port_type.is_some();
        let mut words = String::new();
        let parts = [(&self.what, port || self.what != name.trim()), (&self.card, !port || self.card != name.trim()), (&self.now, !self.now.is_empty())];
        for (part, _) in parts.iter().filter(|(_, said)| *said) {
            if !words.is_empty() {
                words.push_str(" · ");
            }
            words.push_str(part);
        }
        words
    }
}

fn counted(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// What one use does and costs, as far as this computer knows without asking anyone, and in a narrow
/// panel what it costs.
fn each_use(check: &TechniqueCheck) -> [String; 2] {
    let jobs = match check.jobs {
        None => return Default::default(),
        Some(0) => return ["Each use runs nothing", "Runs nothing"].map(str::to_owned),
        Some(n) => counted(n, "job", "jobs"),
    };
    let price = check.price.as_ref().map(|price| {
        let totals: Vec<String> = price.totals.iter().map(|amount| nodecraft_exec::cost::format_money(*amount)).collect();
        super::generate::price_words(&totals, price.complete, price.up_to)
    });
    match price {
        Some(price) => [format!("Each use: {jobs} · {price}"), format!("Each use: {price}")],
        None => [format!("Each use: {jobs}"), jobs],
    }
}

/// The picture of what `node` gives at `port` now, or the sign of its kind.
fn picture(ui: &Ui, t: &Tokens, previews: &mut Previews, session: &Session, node: Option<&Node>, port: &str, port_type: PortType) -> (Tile<'static>, String) {
    let shown = node.and_then(|node| {
        let at = node.outputs.iter().position(|output| output.name == port)?;
        let made = node.active.and_then(|id| node.history.iter().find(|generation| generation.id == id)).and_then(|generation| generation.outputs.get(at));
        let value = made.or_else(|| node.params.get("asset"))?;
        match value {
            Value::Media(asset) => Some(asset),
            Value::List(items) => items.iter().find_map(|item| if let Value::Media(asset) = item { Some(asset) } else { None }),
            _ => None,
        }
    });
    match shown {
        Some(asset) => super::library_browsers::thumbnail(ui.ctx(), t, previews, session, asset, "this card"),
        None => (super::library_browsers::kind_tile(t, Some(port_type.modality)), kind_words(port_type).to_owned()),
    }
}

/// One input, output or setting: its picture, its name to edit, and what it is.
struct Row<'a> {
    salt: egui::Id,
    /// "Input", "Output" or "Setting", for a screen reader.
    what: &'a str,
    picture: (Tile<'static>, String),
    words: String,
    error: Option<&'a TechniqueIssue>,
    /// None of the outputs is made from its card.
    used: bool,
}

impl Row<'_> {
    /// Returns whether it was taken out, and whether its card is to be shown.
    fn show(self, ui: &mut Ui, t: &Tokens, name: &mut String, description: &mut String) -> (bool, bool) {
        let noted = self.salt.with("note");
        let mut open = !description.is_empty() || ui.data(|data| data.get_temp::<bool>(noted)).unwrap_or(false);
        let (mut taken_out, mut show_card) = (false, false);
        let error = self.error.map(|issue| issue.message.as_str());
        let called = if name.trim().is_empty() { "this one".to_owned() } else { super::sheet_view::line(name) };
        ui.push_id(self.salt, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = t.space_m;
                let (tile, says) = self.picture;
                controls::tile(ui, t, tile, t.object_picture).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, &says));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = vec2(t.space_xs, t.space_xs);
                    ui.spacing_mut().interact_size.y = t.control_height;
                    let line = vec2(ui.available_width(), t.control_height);
                    ui.allocate_ui_with_layout(line, Layout::right_to_left(egui::Align::Center), |ui| {
                        let off = controls::icon_button(ui, t, Icon::Close, &format!("Take out {called}"), None, Size::Panel, false);
                        taken_out = off.clicked();
                        let note = controls::icon_button(ui, t, Icon::Info, &format!("Say what {called} is for"), None, Size::Panel, open);
                        if note.clicked() && description.is_empty() {
                            open = !open;
                            ui.data_mut(|data| data.insert_temp(noted, open));
                        }
                        let field = field(ui, t, name, &format!("{} name", self.what), "Name", MAX_TECHNIQUE_NAME_BYTES);
                        if error.is_some() && !field.has_focus() {
                            ui.painter().rect_stroke(field.rect, t.control_radius, Stroke::new(t.stroke_medium, t.danger), StrokeKind::Inside);
                        }
                        if let Some(error) = error {
                            ui.ctx().accesskit_node_builder(field.id, |node| {
                                node.set_invalid(egui::accesskit::Invalid::True);
                                node.set_description(error);
                            });
                        }
                    });
                    if let Some(error) = error {
                        controls::standing(ui, t, Icon::Error, t.danger, error);
                        // What is wrong with its card is put right there.
                        if self.error.is_some_and(|issue| issue.node.is_some()) {
                            show_card = controls::button("Show the card").size(Size::Card).show(ui, t).clicked();
                        }
                    } else if !self.used {
                        controls::note(ui, t, "None of the outputs is made from it, so it is left out.");
                    } else {
                        super::library_browsers::facts(ui, t, self.words);
                    }
                    if open {
                        field(ui, t, description, &format!("What {called} is for"), "What it is for, in a few words", MAX_DESCRIPTION);
                    }
                });
            });
        });
        (taken_out, show_card)
    }
}

/// A line of text that says what it is in its place, not above it.
fn field(ui: &mut Ui, t: &Tokens, value: &mut String, name: &str, empty: &str, limit: usize) -> egui::Response {
    ui.spacing_mut().interact_size.y = t.control_height;
    let edit = egui::TextEdit::singleline(value).hint_text(empty).char_limit(limit).desired_width(ui.available_width());
    let response = ui.add_field(edit);
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(name));
    response
}

fn free_name(name: &str, taken: &[String]) -> String {
    let mut own = name.to_owned();
    let mut n = 1u32;
    while taken.contains(&own) {
        n = n.saturating_add(1);
        own = format!("{name} {n}");
    }
    own
}

/// The inputs, the outputs or the settings: what they are, a row for each, and what else could be one.
fn section(ui: &mut Ui, t: &Tokens, form: &mut Form, part: TechniquePart, source: &Canvas, session: &Session, previews: &mut Previews) -> Option<Ask> {
    let (what, title, about, none, add, all_listed) = match part {
        TechniquePart::Inputs => (
            "Input",
            "Inputs",
            "What someone gives it at each use, such as a photo or a text. What is on the card now is their example.",
            "It asks for nothing: each use makes what these cards make now.",
            "Add an input",
            "Every card that could be one is listed. An input is a card nothing is wired into.",
        ),
        TechniquePart::Outputs => {
            let about = "What someone gets back, to save it or to wire it on.";
            ("Output", "Outputs", about, about, "Add an output", "Every result is listed")
        }
        _ => (
            "Setting",
            "Settings",
            "What someone may change at each use. Every other setting stays as it is now.",
            "Nothing else can be changed: the cards inside keep the settings they have now.",
            "Add a setting",
            "These cards have no other setting",
        ),
    };
    let choices = &form.section(part).choices;
    let rows = form.section(part).rows();
    controls::section_head(ui, t, title, &if rows.is_empty() { String::new() } else { rows.len().to_string() });
    controls::note(ui, t, if rows.is_empty() { none } else { about });
    ui.add_space(t.space_xs);
    let (mut written, mut taken_out, mut ask) = (Vec::new(), None, None);
    for (at, line) in rows.iter().enumerate() {
        let node = line.at.node;
        let choice = choices.iter().find(|choice| choice.at == line.at);
        let picture = match choice.and_then(|choice| choice.port_type) {
            Some(port_type) => picture(ui, t, previews, session, source.nodes().get(&node), &line.at.of, port_type),
            None => (Tile::Kind(Icon::Sliders, t.text_muted), what.to_owned()),
        };
        let row = Row {
            salt: egui::Id::new((what, node, &line.at.of)),
            what,
            picture,
            words: choice.map(|choice| choice.words(&line.name)).unwrap_or_default(),
            error: form.issue(part, Some(at)),
            used: form.used(part, at),
        };
        let (mut name, mut description) = (line.name.clone(), line.description.clone());
        let (out, show_card) = row.show(ui, t, &mut name, &mut description);
        if name != line.name || description != line.description {
            written.push((line, name, description));
        }
        if out {
            taken_out = Some(&line.at);
        }
        if show_card && source.nodes().contains_key(&node) {
            ask = Some(Ask::Show(node));
        }
    }
    if let Some(issue) = form.issue(part, None) {
        remark(ui, t, Tone::Error, &issue.message);
    }
    // What cards that use the last version would lose, said where the change was made.
    for change in form.found().into_iter().flat_map(|found| &found.changes).filter(|change| change.part == part && change.affected > 0) {
        remark(ui, t, Tone::Warning, &change.message);
    }
    let inside = form.found().map(|found| &found.nodes);
    let made_from = nodecraft_graph::upstream_of(source, form.outputs.rows().iter().map(|output| output.at.node));
    let [inputs, outputs] = [&form.inputs, &form.outputs].map(|section| section.rows().iter().map(|row| row.at.node).collect::<BTreeSet<_>>());
    let others: Vec<&Choice> = choices
        .iter()
        .filter(|choice| choice.port_type.is_some() || inside.is_some_and(|inside| inside.contains(&choice.at.node)))
        .filter(|choice| !rows.iter().any(|row| choice.at == row.at))
        .collect();
    let button = controls::button(add).look(Look::Quiet).size(Size::Card).icon(Icon::Plus).enabled(others.is_empty().then_some(all_listed)).show(ui, t);
    let mut chosen = None;
    crate::stock::menu_popup(egui::Popup::menu(&button)).show(|ui| {
        ui.set_min_width(t.file_menu_width);
        ui.set_max_width(t.file_menu_width);
        let tall = (ui.ctx().content_rect().height() - t.navigation_margin * 2.0).max(t.control_height);
        egui::ScrollArea::vertical().max_height(tall).show(ui, |ui| {
            let mut card = None;
            for choice in others {
                let why_not = match part {
                    TechniquePart::Inputs if outputs.contains(&choice.at.node) => Some("It is an output already"),
                    TechniquePart::Inputs if !made_from.contains(&choice.at.node) => Some("None of the outputs is made from it"),
                    TechniquePart::Outputs if inputs.contains(&choice.at.node) => Some("It is an input already"),
                    _ => None,
                };
                // A card's settings stand under its name; most cards have one result, which goes by it.
                let (icon, name) = match choice.port_type {
                    Some(port_type) => {
                        let several = choices.iter().filter(|other| other.at.node == choice.at.node).count() > 1;
                        (Icon::of(port_type.modality), if several { format!("{}: {}", choice.card, choice.name) } else { choice.card.clone() })
                    }
                    None => {
                        if card.replace(choice.at.node) != Some(choice.at.node) {
                            ui.menu_head(&super::sheet_view::line(&choice.card));
                        }
                        (Icon::Sliders, choice.what.clone())
                    }
                };
                if ui.menu_row(icon, &super::sheet_view::line(&name), why_not).on_hover_text(choice.words(&choice.card)).clicked() {
                    chosen = Some(choice);
                }
            }
        });
    });
    let chosen = chosen.map(|choice| (choice.at.clone(), free_name(&choice.name, &form.names(part))));
    let section = form.section_mut(part);
    for (line, name, description) in written {
        section.write(line, &name, &description);
    }
    if let Some(at) = taken_out {
        section.take_out(at);
    }
    if let Some((at, name)) = chosen {
        section.put(&at, name);
    }
    ask
}

/// What is different from the last version, and what that means for the cards that use it.
fn since(ui: &mut Ui, t: &Tokens, found: &TechniqueCheck, missing: &[String]) {
    let Some(last) = found.since else { return };
    controls::section_head(ui, t, &format!("Since version {last}"), "");
    if !missing.is_empty() {
        let (names, it) = (missing.join("”, “"), if missing.len() == 1 { "it" } else { "them" });
        let words = format!("This canvas no longer has “{names}” of version {last}. Version {} would be without {it}.", found.version);
        remark(ui, t, Tone::Warning, words);
    }
    if found.changes.is_empty() {
        controls::note(ui, t, "Nothing has changed.");
    }
    for change in &found.changes {
        let icon = match change.change {
            TechniqueChangeKind::Added => Icon::Plus,
            TechniqueChangeKind::Removed => Icon::Minus,
            TechniqueChangeKind::Renamed => Icon::Text,
            TechniqueChangeKind::Retyped | TechniqueChangeKind::Edited => Icon::Sliders,
        };
        controls::standing(ui, t, icon, t.text_muted, &change.message);
    }
    if !found.uses.is_empty() {
        let cards = counted(found.uses.len(), "card uses this Technique. It stays", "cards use this Technique. They stay");
        controls::note(ui, t, &format!("{cards} as before until upgraded."));
    }
}

/// How many cards it is made of, and which weren't picked.
fn inside(ui: &mut Ui, t: &Tokens, found: &TechniqueCheck, picked: &[NodeId]) -> Option<Ask> {
    controls::section_head(ui, t, "Cards inside", &found.nodes.len().to_string());
    let more = found.nodes.iter().filter(|node| !picked.is_empty() && !picked.contains(node)).count();
    let words = match more {
        0 => "The outputs and every card they are made from. They are copied, so you can go on changing these.".to_owned(),
        n => format!(
            "{} you didn't select: the outputs are made from {} too.",
            counted(n, "of them is one", "of them are ones"),
            if n == 1 { "it" } else { "them" }
        ),
    };
    controls::note(ui, t, &words);
    let mut ask = None;
    controls::entry_buttons(ui, t, |ui| {
        let select = controls::button("Select them").look(Look::Quiet).size(Size::Card).show(ui, t);
        if select.on_hover_text("Select these cards on the canvas").clicked() {
            ask = Some(Ask::Select(found.nodes.iter().copied().collect()));
        }
    });
    ask
}

impl Form {
    /// Everything between the panel's header and its footer.
    fn show(&mut self, ui: &mut Ui, t: &Tokens, picked: &[NodeId], source: &Canvas, session: &Session, previews: &mut Previews) -> Option<Ask> {
        let mut ask = None;
        ui.spacing_mut().item_spacing.y = t.space_s;
        if self.of.technique.is_none() {
            controls::note(ui, t, "A Technique is a few cards packed into one. Use it on any canvas, or open it as an app with a form to fill in.");
            ui.add_space(t.space_xs);
        }
        if !self.before.is_empty() {
            let words = |of: Option<&Before>| {
                of.map_or_else(|| "A new Technique".to_owned(), |of| format!("Version {} of “{}”", of.next, super::sheet_view::line(&of.name)))
            };
            let shown = words(self.before.iter().find(|before| Some(before.technique) == self.of.technique));
            Field { label: "Publish as", ..Default::default() }.choice(ui, t, &shown, |ui| {
                for of in self.before.iter().map(Some).chain([None]) {
                    let technique = of.map(|of| of.technique);
                    let row = controls::MenuRow { name: &words(of), chosen: Some(self.of.technique == technique), ..Default::default() };
                    if row.show(ui, t).clicked() && self.of.technique != technique {
                        ask = Some(Ask::Start(technique));
                    }
                }
            });
        }
        let first = |part: TechniquePart| {
            let found = self.checked.as_ref().and_then(|checked| checked.found.as_ref().ok());
            found.and_then(|found| found.issues.iter().find(|issue| issue.part == part)).map(|issue| issue.message.clone())
        };
        let named = first(TechniquePart::Name);
        let limit = Some(MAX_TECHNIQUE_NAME_BYTES);
        Field { label: "Name", error: named.as_deref(), limit, ..Default::default() }.text(ui, t, &mut self.of.name);
        Field { label: "What it does", empty: Some("Optional"), limit: Some(MAX_DESCRIPTION), ..Default::default() }.text(ui, t, &mut self.of.description);
        // What is wrong with a card is said before the rows, where it is seen.
        if let Some(found) = self.found() {
            for issue in found
                .issues
                .iter()
                .filter(|issue| matches!(issue.part, TechniquePart::Cards | TechniquePart::Description | TechniquePart::Category | TechniquePart::Tags))
            {
                remark(ui, t, Tone::Error, crate::palette::sentence(&issue.message));
                if let Some(node) = issue.node.filter(|node| source.nodes().contains_key(node)) {
                    ui.push_id(node, |ui| {
                        if controls::button("Show the card").size(Size::Card).show(ui, t).clicked() {
                            ask = Some(Ask::Show(node));
                        }
                    });
                }
            }
        }
        for part in LISTS {
            ask = section(ui, t, self, part, source, session, previews).or(ask);
        }
        if let Some(Checked { found: Ok(found), .. }) = &self.checked {
            since(ui, t, found, &self.missing);
            if !found.nodes.is_empty() {
                ask = inside(ui, t, found, picked).or(ask);
            }
        }
        controls::fold(ui, t, "publish.filing", "Category and tags", |ui| {
            Field { label: "Category", empty: Some("None"), limit: Some(MAX_TECHNIQUE_NAME_BYTES), ..Default::default() }.text(ui, t, &mut self.of.category);
            Field { label: "Tags", hint: Some("With commas between them"), limit: Some(MAX_DESCRIPTION), ..Default::default() }.text(ui, t, &mut self.tags);
        });
        if let Some(error) = &self.error {
            remark(ui, t, Tone::Error, error);
        }
        ask
    }

    fn footer(&self, ui: &mut Ui, t: &Tokens) -> Option<Ask> {
        let mut ask = None;
        let publish = match self.found().map(|found| found.version) {
            Some(version) if version > 1 => format!("Publish version {version}"),
            _ => "Publish".to_owned(),
        };
        if controls::button(publish).look(Look::Primary).enabled(self.why_not()).show(ui, t).clicked() {
            ask = Some(Ask::Publish);
        }
        let said = self.found().filter(|found| found.issues.is_empty()).map(each_use);
        let wide = |words: &str| controls::width_of(ui, words, Role::Hint.weight(400.0));
        let cancel = controls::button("Cancel").look(Look::Quiet);
        let room = ui.available_width();
        let beside = room - cancel.width(ui, t) - ui.spacing().item_spacing.x;
        // The header's button closes it too, so what a use costs has the room of this one first.
        let shows = said.as_ref().is_none_or(|[_, price]| wide(price) <= beside);
        let room = if shows { beside } else { room };
        let said = said.map(|[all, price]| if wide(&all) <= room { all } else { price });
        if shows && cancel.show(ui, t).clicked() {
            ask = Some(Ask::Close);
        }
        ui.with_layout(Layout::left_to_right(egui::Align::Center), |ui| {
            let Some(checked) = &self.checked else { return };
            match (&checked.found, said) {
                (_, Some(said)) => super::library_browsers::facts(ui, t, said),
                (Ok(found), None) => {
                    controls::mark(ui, t, Icon::Error, t.danger, Role::Hint.line_height());
                    super::library_browsers::facts(ui, t, counted(found.issues.len(), "thing to fix", "things to fix"));
                }
                (Err(error), None) => super::library_browsers::facts(ui, t, error.as_str()),
            }
        });
        ask
    }
}

impl Published {
    /// How many cards still run an older version of it.
    fn older(&self, document: &Project) -> usize {
        let older = |node: &&Node| {
            nodecraft_nodes::technique::interface(node).is_ok_and(|pinned| pinned.technique == self.technique && behind(&pinned, self.canvas, self.version))
        };
        let plain = document.canvases().values().filter(|canvas| canvas.kind() == nodecraft_graph::CanvasKind::Canvas);
        plain.flat_map(|canvas| canvas.nodes().values()).filter(|node| node.kind == nodecraft_nodes::technique::ID).filter(older).count()
    }

    fn show(&self, ui: &mut Ui, t: &Tokens, document: &Project, library: bool) -> Option<Ask> {
        let mut ask = None;
        ui.spacing_mut().item_spacing.y = t.space_s;
        let hint = "It is in this project now, listed under Techniques. You can go on changing its cards here: what is published stays as it is.";
        let name = format!("“{}” is published as version {}", super::sheet_view::line(&self.name), self.version);
        controls::Entry { picture: Some(Tile::Kind(Icon::Success, t.done)), name: &name, hint, whole: true, say: None }.show(ui, t, |_| {});
        let older = self.older(document);
        if older > 0 {
            let name = counted(older, "card runs an older version", "cards run an older version");
            let hint = "Upgrading keeps the wires and values that still fit. One undo takes it back.";
            let picture = Some(Tile::Kind(Icon::Technique, t.text_muted));
            controls::Entry { picture, name: &name, hint, whole: true, say: None }.show(ui, t, |ui| {
                let name = format!("Upgrade {}", counted(older.min(MAX_UPGRADES), "card", "cards"));
                if controls::button("Upgrade").size(Size::Card).name(&name).show(ui, t).clicked() {
                    ask = Some(Ask::Upgrade);
                }
            });
        } else if let Some((n, dropped)) = self.upgraded {
            let mut words = format!("{} version {} now.", counted(n, "card runs", "cards run"), self.version);
            if dropped > 0 {
                let dropped = usize::try_from(dropped).unwrap_or(usize::MAX);
                words.push_str(&format!(" {} didn't fit it any more; this version's own is used instead.", counted(dropped, "value", "values")));
            }
            controls::standing(ui, t, Icon::Success, t.done, &words);
        }
        if library {
            let picture = Some(Tile::Kind(Icon::Save, t.text_muted));
            let (name, hint) = if self.kept {
                ("Kept in your library", "Every project can place it from the Techniques panel.")
            } else {
                ("Use it in other projects", self.unkeepable.as_deref().unwrap_or("Your library keeps a copy, without its example results."))
            };
            controls::Entry { picture, name, hint, whole: true, say: None }.show(ui, t, |ui| {
                if !self.kept && controls::button("Add to library").size(Size::Card).enabled(self.unkeepable.as_deref()).show(ui, t).clicked() {
                    ask = Some(Ask::Keep);
                }
            });
        }
        if let Some(error) = &self.error {
            remark(ui, t, Tone::Error, error);
        }
        ask
    }

    fn footer(ui: &mut Ui, t: &Tokens, why_not: Option<&str>) -> Option<Ask> {
        let mut ask = None;
        let place = controls::button("Use it here").look(Look::Primary).enabled(why_not).show(ui, t);
        if place.on_hover_text("A card running this version, in the middle of the view").clicked() {
            ask = Some(Ask::Use);
        }
        let app = controls::button("Open as app").enabled(why_not).show(ui, t);
        if app.on_hover_text("Place it and open its form").clicked() {
            ask = Some(Ask::OpenAsApp);
        }
        if controls::button("Done").look(Look::Quiet).show(ui, t).clicked() {
            ask = Some(Ask::Close);
        }
        ask
    }
}

impl NodeCraftApp {
    /// Whether this canvas has something to publish, else why not.
    pub(super) fn can_publish(&self) -> Result<(), String> {
        self.session.enabled(COMMAND, &json!({"canvas": self.canvas})).map_err(|error| error.message)
    }

    /// Opens the panel for the selection, or for the whole canvas when no more than one card is
    /// selected: from the palette or a panel, that one may be there by chance.
    pub(super) fn publish_canvas(&mut self, technique: Option<TechniqueId>) -> bool {
        let nodes = if self.selection.nodes().len() > 1 { self.selected_ids() } else { Vec::new() };
        self.open_publishing(self.canvas, nodes, technique)
    }

    /// Opens the panel for the cards a menu was opened on.
    pub(super) fn publish_selection(&mut self, technique: Option<TechniqueId>) {
        let nodes = self.selected_ids();
        self.open_publishing(self.canvas, nodes, technique);
    }

    fn selected_ids(&self) -> Vec<NodeId> {
        self.selection.nodes().iter().copied().collect()
    }

    /// Opens the panel to publish `nodes` of `canvas`; whether it could. What a person filled in is
    /// never replaced: while there is any, that panel comes to the front.
    pub(super) fn open_publishing(&mut self, canvas: CanvasId, nodes: Vec<NodeId>, technique: Option<TechniqueId>) -> bool {
        self.resume_publishing(canvas);
        if let Some(Publishing { canvas: open, nodes: picked, stage: Stage::Fill(form), front, .. }) = &mut self.publishing {
            let same = *open == canvas && form.of.technique == technique;
            let same_cards = technique.is_some() || *picked == nodes;
            if (same && same_cards) || form.holds() {
                *front = true;
                if !(same && same_cards) {
                    self.notice = self.notices.warning(if form.edited() { ANOTHER_FIRST } else { ANOTHER_DRAFT_FIRST });
                }
                self.leave_filled_dock();
                return same;
            }
        }
        match Form::new(&self.session, canvas, &nodes, technique) {
            Ok(form) => {
                self.publishing =
                    Some(Publishing { canvas, lineage: self.session.document_lineage(), nodes, stage: Stage::Fill(Box::new(form)), front: true, said: false });
                self.leave_filled_dock();
                true
            }
            Err(error) => {
                self.notice = self.notices.error(crate::palette::sentence(&error.message));
                false
            }
        }
    }

    /// What is filled in here to publish from this project, in the panel or set aside with its canvas.
    fn filled_in(&self) -> impl Iterator<Item = &Publishing> {
        let open = self.publishing.iter().filter(|open| open.edited());
        open.chain(&self.publishing_aside).filter(|kept| self.session.is_current_document(&kept.lineage))
    }

    /// Whether a Technique is being filled in here and not published.
    pub(super) fn unpublished(&self) -> bool {
        self.filled_in().next().is_some()
    }

    /// Whether nothing filled in here to publish would be lost with this project, in the panel or set aside
    /// with its canvas. Else says so, and how to get back to it or let it go.
    fn published_or_cancelled(&mut self) -> bool {
        let canvases = self.session.document().canvases();
        let gone: Vec<CanvasId> = self.filled_in().map(|kept| kept.canvas).collect();
        if let Some(there) = gone.iter().copied().find(|canvas| canvases.contains_key(canvas)) {
            let text = "A Technique you are filling in isn't published yet. Publish or cancel it first.";
            self.notice = self.notices.with_target(NoticeKind::Warning, text, "Show it", Target::Publishing(there));
            return false;
        }
        if gone.is_empty() {
            return true;
        }
        // None of them has a canvas to show it on.
        let (text, label) = if gone.len() == 1 {
            let text =
                "A Technique you are filling in isn't published yet, and its canvas was removed. Bring the canvas back, or discard what you filled in first.";
            (text.to_owned(), "Discard it")
        } else {
            let n = gone.len();
            let text = format!(
                "{n} Techniques you are filling in aren't published yet, and their canvases were removed. Bring the canvases back, or discard what you filled in first."
            );
            (text, "Discard them")
        };
        self.notice = self.notices.with_target(NoticeKind::Warning, text, label, Target::DiscardPublishing(gone));
        false
    }

    /// Whether another project can take this one's place without losing what is typed in a panel but not
    /// in the project: a shader's changes, or a Technique being filled in. Else a notice says which.
    pub(super) fn panels_applied(&mut self) -> bool {
        self.shaders_applied() && self.published_or_cancelled()
    }

    /// Lets go of what was filled in to publish from `canvases`, from a notice about it. One that is back
    /// keeps it: it is shown there.
    pub(super) fn discard_publishing(&mut self, canvases: &[CanvasId]) {
        let there = self.session.document().canvases();
        let before = self.publishing_aside.len();
        self.publishing_aside.retain(|aside| there.contains_key(&aside.canvas) || !canvases.contains(&aside.canvas));
        if self.publishing_aside.len() < before {
            self.notify(NoticeKind::Info, "What you filled in is discarded.");
        }
    }

    /// Puts what was filled in for `canvas` and set aside into the panel again, unless another one is being
    /// filled in there or that canvas is gone.
    fn resume_publishing(&mut self, canvas: CanvasId) {
        let session = &self.session;
        if self.publishing.as_ref().is_some_and(|open| open.edited() && session.is_current_document(&open.lineage))
            || !session.document().canvases().contains_key(&canvas)
        {
            return;
        }
        let here = |aside: &Publishing| aside.canvas == canvas && session.is_current_document(&aside.lineage);
        if let Some(at) = self.publishing_aside.iter().rposition(here) {
            self.publishing = Some(Publishing { front: true, ..self.publishing_aside.remove(at) });
        }
    }

    /// Whether a technique is being filled in from `canvas`.
    pub(super) fn publishes_from(&self, canvas: CanvasId) -> bool {
        self.publishing.iter().chain(&self.publishing_aside).any(|publishing| publishing.canvas == canvas)
    }

    /// Goes to what is being filled in to publish from `canvas`, from a notice about it. While another one is
    /// being filled in, that comes first.
    pub(super) fn show_publishing(&mut self, canvas: CanvasId) {
        self.resume_publishing(canvas);
        // One for another canvas is only in the way when it holds something.
        let Some(publishing) = self.publishing.as_mut().filter(|open| open.canvas == canvas || open.edited()) else { return };
        publishing.front = true;
        // On a sheet it isn't drawn.
        let open = publishing.canvas;
        self.show_canvas(open);
        if open != canvas {
            self.notice = self.notices.warning(ANOTHER_FIRST);
        }
        self.leave_filled_dock();
    }

    /// Closes the panel if the canvas it is for is gone. What a person filled in there is set aside until
    /// the canvas is back; whether there was any.
    pub(super) fn set_publishing_aside(&mut self) -> bool {
        let canvases = self.session.document().canvases();
        let Some(gone) = self.publishing.take_if(|open| !canvases.contains_key(&open.canvas)) else { return false };
        let edited = gone.edited() && self.session.is_current_document(&gone.lineage);
        if edited {
            self.publishing_aside.push(Publishing { said: false, ..gone });
        }
        edited
    }

    /// Keeps the panel to a canvas that is there: it goes with its canvas and comes back with it, as it
    /// was filled in. While something else is typed or edited on another canvas, or another panel is open
    /// there, it waits, and a notice says so.
    pub(super) fn keep_publishing(&mut self) {
        if self.set_publishing_aside() {
            let said = self.notice.take();
            let text =
                "The canvas you were publishing from was removed. What you filled in is kept while this project is open, and comes back with the canvas.";
            self.notice = self.notices.add(NoticeKind::Info, said, text, false);
        }
        if self.publishing_aside.is_empty() {
            return;
        }
        let (session, canvases) = (&self.session, self.session.document().canvases());
        self.publishing_aside.retain(|aside| session.is_current_document(&aside.lineage));
        for aside in &mut self.publishing_aside {
            aside.said &= canvases.contains_key(&aside.canvas);
        }
        let there = |aside: &Publishing| canvases.contains_key(&aside.canvas);
        // One nobody changed gives way on the canvas it isn't for: opening it fills it in again.
        let way = self.publishing.as_ref().is_none_or(|open| matches!(open.stage, Stage::Fill(_)) && !open.edited());
        let free = self.publishing.is_none() && !self.at_work();
        if let Some(at) = self.publishing_aside.iter().rposition(|aside| there(aside) && (free || way && aside.canvas == self.canvas)) {
            self.publishing = Some(Publishing { front: true, ..self.publishing_aside.remove(at) });
        }
        let Some(waits) = self.publishing_aside.iter_mut().rfind(|aside| there(aside) && !aside.said) else { return };
        waits.said = true;
        let canvas = waits.canvas;
        let title = self.canvas_name(canvas);
        // Said here in full.
        self.notices.retract(&super::canvases::is_back(&title), &mut self.notice);
        self.notice = if self.publishing.as_ref().is_some_and(Publishing::edited) {
            let text = format!("“{title}” is back. What you filled in to publish from it opens once you publish or cancel this one.");
            self.notices.notify(NoticeKind::Info, text)
        } else {
            let text = format!("“{title}” is back, with what you filled in to publish from it.");
            self.notices.with_target(NoticeKind::Info, text, "Show it", Target::Publishing(canvas))
        };
    }

    /// The panel, while it is open.
    pub(super) fn publishing_window(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(mut publishing) = self.publishing.take() else { return };
        // A tool the person works in beside the canvas (#1116).
        if self.tool_escape.take_if(|tool| *tool == super::ToolEscape::Publishing).is_some() || !self.session.is_current_document(&publishing.lineage) {
            return;
        }
        // Gone in this frame: what was filled in is set aside in the next.
        if !self.session.document().canvases().contains_key(&publishing.canvas) {
            self.publishing = Some(publishing);
            ctx.request_repaint();
            return;
        }
        let panel_id = publishing.panel_id();
        if std::mem::take(&mut publishing.front) {
            ctx.move_to_top(crate::floating::layer(panel_id));
        }
        let Publishing { canvas, nodes, stage, .. } = &mut publishing;
        if let Stage::Fill(form) = stage {
            form.check(&self.session, *canvas, nodes, || self.provider_settings());
        }
        let (session, previews) = (&self.session, &mut self.previews);
        let Some(source) = session.document().canvases().get(canvas) else { return };
        let library = session.enabled("library.list", &json!({})).is_ok();
        let here = session.document().canvases().get(&self.canvas).is_some_and(|canvas| canvas.kind() == nodecraft_graph::CanvasKind::Canvas);
        // Undone, or the project went back to a version of it from before this was published.
        if matches!(&*stage, Stage::Done(done) if !session.document().canvases().contains_key(&done.canvas)) {
            return;
        }
        let mut open = true;
        let (mut ask, mut foot) = (None, None);
        let width = t.dialog_width.min(crate::floating::body_width(ctx, t));
        let title = match stage {
            Stage::Fill(form) if form.of.technique.is_some() => "Publish new version",
            Stage::Fill(_) => "Publish as Technique",
            Stage::Done(_) => "Published",
        };
        let panel = crate::floating::panel(ctx, title, panel_id, crate::floating::Home::CenterTop, t).open(&mut open).default_width(width);
        // Two borrows of the same stage: the body edits it, the footer reads what the body left.
        let stage = std::cell::RefCell::new(stage);
        panel.show_with_footer(
            ctx,
            |ui| {
                ask = match &mut **stage.borrow_mut() {
                    Stage::Fill(form) => form.show(ui, t, nodes, source, session, previews),
                    Stage::Done(done) => done.show(ui, t, session.document(), library),
                };
            },
            |ui| {
                foot = match &**stage.borrow() {
                    Stage::Fill(form) => form.footer(ui, t),
                    Stage::Done(_) => Published::footer(ui, t, (!here).then_some("Open a canvas with cards first")),
                };
            },
        );
        if let Some(ask) = ask.or(foot) {
            ctx.request_repaint();
            open &= self.publishing_ask(&mut publishing, ask, t);
            if publishing.panel_id() != panel_id {
                crate::floating::gives_way(ctx, panel_id);
            }
        }
        if open && self.publishing.is_none() {
            self.publishing = Some(publishing);
        }
    }

    /// Does what the panel asked for; whether it stays open.
    fn publishing_ask(&mut self, publishing: &mut Publishing, ask: Ask, t: &Tokens) -> bool {
        match ask {
            Ask::Close => return false,
            Ask::Select(nodes) => {
                self.open_canvas(publishing.canvas);
                self.selection.replace(nodes.into_iter().collect());
            }
            Ask::Show(node) => self.show_card(publishing.canvas, node),
            Ask::Start(technique) => {
                let Stage::Fill(form) = &mut publishing.stage else { return true };
                match Form::anew(&self.session, publishing.canvas, &publishing.nodes, technique) {
                    Ok(new) => {
                        let old = std::mem::replace(&mut **form, new);
                        form.carry(old);
                    }
                    Err(error) => form.error = Some(crate::palette::sentence(&error.message)),
                }
            }
            Ask::Publish => {
                if let Stage::Fill(form) = &mut publishing.stage {
                    match self.publish_form(form) {
                        Ok(done) => {
                            publishing.stage = Stage::Done(done);
                            // The library's list and the panel's rows are read again.
                            self.library.reset();
                        }
                        Err(error) => form.error = Some(crate::palette::sentence(&error.message)),
                    }
                }
            }
            Ask::Use | Ask::OpenAsApp | Ask::Upgrade | Ask::Keep => {
                let Stage::Done(done) = &mut publishing.stage else { return true };
                let result = match ask {
                    Ask::Upgrade => self.session.dispatch("technique.upgrade_all", &json!({"version": done.canvas})).map(|made| {
                        let more = made.get("nodes").and_then(Json::as_array).map_or(0, Vec::len);
                        let dropped = made.get("dropped_params").and_then(Json::as_u64).unwrap_or(0);
                        let (cards, values) = done.upgraded.unwrap_or_default();
                        done.upgraded = Some((cards.saturating_add(more), values.saturating_add(dropped)));
                    }),
                    Ask::Keep => self.session.dispatch("library.add", &json!({"canvas": done.canvas})).map(|_| {
                        done.kept = true;
                        self.library.reset();
                    }),
                    _ => self.place_technique(t, "technique.place", json!({"version": done.canvas})),
                };
                match result {
                    Err(error) => done.error = Some(crate::palette::sentence(&error.message)),
                    Ok(()) => {
                        done.error = None;
                        let placed = self.selected_technique();
                        if let (Ask::OpenAsApp, Some(node)) = (&ask, placed) {
                            self.open_app_mode(node);
                        }
                        return matches!(ask, Ask::Upgrade | Ask::Keep);
                    }
                }
            }
        }
        true
    }

    fn publish_form(&mut self, form: &Form) -> Result<Published, Error> {
        let checked = form.checked.as_ref().ok_or_else(unreadable)?;
        let draft = &checked.sent;
        let document = self.session.document();
        let canvas = ids::random_id(|bytes| document.canvases().contains_key(&CanvasId::from_bytes(*bytes))).map(CanvasId::from_bytes)?;
        let seed = ids::random_id(|_| false).map(NodeId::from_bytes)?;
        let technique = match draft.technique {
            Some(technique) => technique,
            None => ids::random_id(|_| false).map(TechniqueId::from_bytes)?,
        };
        let mut params = serde_json::to_value(draft).map_err(|_| unreadable())?;
        let fields = params.as_object_mut().ok_or_else(unreadable)?;
        fields.insert("published".into(), json!(canvas));
        fields.insert("seed".into(), json!(seed));
        fields.insert("technique".into(), json!(technique));
        let made = self.session.dispatch("technique.publish", &params)?;
        let version = made.get("version").and_then(Json::as_u64).and_then(|version| u32::try_from(version).ok()).unwrap_or(1);
        let entry = self.session.document().canvases().get(&canvas).map(nodecraft_engine::library::entry);
        let unkeepable = entry.and_then(Result::err).map(|error| format!("{}.", crate::palette::sentence(&error.message)));
        Ok(Published { name: draft.name.clone(), technique, version, canvas, kept: false, unkeepable, upgraded: None, error: None })
    }
}

#[cfg(test)]
#[path = "publish_technique_tests.rs"]
pub(super) mod tests;
