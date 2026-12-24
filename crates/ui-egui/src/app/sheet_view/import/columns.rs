//! Where the columns of a table go: the places there are, and a first guess from the headings and the
//! cells. A guess only picks a place; what a cell means is the engine's to say (`sheet.rows_import`).
use nodecraft_engine::table::Record;
use std::collections::{BTreeMap, BTreeSet};

/// Headings that mean the prompt, in the languages spreadsheets are often in, as [`normal`] writes them.
const PROMPT: [&str; 13] =
    ["prompt", "prompts", "prompttext", "text", "description", "beschreibung", "texte", "texto", "testo", "descripción", "descrição", "descrizione", "caption"];
const MODEL: [&str; 9] = ["model", "models", "modelname", "modell", "modelle", "modèle", "modelo", "modello", "modelid"];
/// Headings that mean files, which a table doesn't bring.
const FILES: [&str; 18] = [
    "image",
    "images",
    "picture",
    "pictures",
    "photo",
    "reference",
    "references",
    "file",
    "files",
    "filename",
    "path",
    "filepath",
    "bild",
    "bilder",
    "datei",
    "imagen",
    "fichier",
    "foto",
];
/// Ends of names that say a cell names a file.
const FILE_ENDS: [&str; 16] = ["png", "jpg", "jpeg", "webp", "gif", "tif", "tiff", "heic", "mp4", "mov", "webm", "mp3", "wav", "glb", "pdf", "psd"];
/// Rows a guess looks at.
const SAMPLE: usize = 32;

/// Where a column goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum Target {
    #[default]
    Out,
    Prompt,
    Model,
    /// A setting, by its parameter's name.
    Setting(String),
    /// A variable of the template.
    Variable(String),
}

/// Where a person put columns, by their place in the table; `Out` for one they left out, or whose place
/// they gave to another.
#[derive(Clone, Debug, Default)]
pub(super) struct ByHand(Vec<(usize, Target)>);

impl ByHand {
    pub(super) fn set(&mut self, at: usize, target: Target) {
        self.0.retain(|(placed, _)| *placed != at);
        self.0.push((at, target));
    }

    pub(super) fn get(&self, at: usize) -> Option<&Target> {
        self.0.iter().find(|(placed, _)| *placed == at).map(|(_, target)| target)
    }

    pub(super) fn all(&self) -> &[(usize, Target)] {
        &self.0
    }
}

/// What a table can fill on this sheet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Places {
    /// The settings of the row to copy, and of the models the table names: their names and labels.
    pub(super) settings: Vec<(String, String)>,
    /// The variables of the template, while the prompts come from one.
    pub(super) variables: Option<Vec<String>>,
    /// Every name a model has, lowercase.
    pub(super) models: BTreeSet<String>,
}

/// A heading or name without what people write it differently in: case, spaces, `_`, `-` and signs.
pub(super) fn normal(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).take(64).flat_map(char::to_lowercase).collect()
}

/// Without what stands in brackets behind it: "Duration (s)".
fn short(text: &str) -> String {
    normal(text.split(['(', '[']).next().unwrap_or_default())
}

impl Places {
    /// Every heading there is a place for, which tells headings from rows. Not those that mean files: a
    /// cell or a phrase that says `photo` is as often a style.
    pub(super) fn known(&self) -> BTreeSet<String> {
        let mut known = BTreeSet::new();
        for word in PROMPT.iter().chain(&MODEL) {
            known.insert((*word).to_owned());
        }
        for (name, label) in &self.settings {
            for word in [normal(name), normal(label), short(label)] {
                known.insert(word);
            }
        }
        for name in self.variables.iter().flatten() {
            known.insert(normal(name));
        }
        known.remove("");
        known
    }

    fn setting(&self, heading: &str) -> Option<&str> {
        let wanted = normal(heading);
        let brief = short(heading);
        let by = |same: &dyn Fn(&str, &str) -> bool| self.settings.iter().find(|(name, label)| same(name, label)).map(|(name, _)| name.as_str());
        by(&|name, label| normal(name) == wanted || normal(label) == wanted).or_else(|| by(&|name, label| short(label) == brief || normal(name) == brief))
    }

    /// What a column headed `heading` most likely is.
    fn place(&self, heading: &str) -> Target {
        let name = normal(heading);
        if name.is_empty() {
            return Target::Out;
        }
        if let Some(variable) = self.variables.iter().flatten().find(|variable| normal(variable) == name) {
            return Target::Variable(variable.clone());
        }
        if self.variables.is_none() && PROMPT.contains(&name.as_str()) {
            return Target::Prompt;
        }
        if MODEL.contains(&name.as_str()) {
            return Target::Model;
        }
        self.setting(heading).map_or(Target::Out, |setting| Target::Setting(setting.to_owned()))
    }

    /// Whether a column brings whole prompts by its heading, which no template should then replace.
    pub(super) fn has_prompts(&self, headings: Option<&[String]>) -> bool {
        headings.into_iter().flatten().any(|heading| PROMPT.contains(&normal(heading).as_str()) && !matches!(self.place(heading), Target::Variable(_)))
    }

    /// Whether there is such a place.
    pub(super) fn holds(&self, target: &Target) -> bool {
        match target {
            Target::Out | Target::Model => true,
            Target::Prompt => self.variables.is_none(),
            Target::Setting(name) => self.settings.iter().any(|(setting, _)| setting == name),
            Target::Variable(name) => self.variables.as_ref().is_some_and(|variables| variables.contains(name)),
        }
    }

    /// The first guess: each place once, by the headings (`None`: there are none), then by the cells.
    pub(super) fn guess(&self, headings: Option<&[String]>, rows: &[Record], columns: usize) -> Vec<Target> {
        let mut targets = vec![Target::Out; columns];
        for (target, heading) in targets.iter_mut().zip(headings.into_iter().flatten()) {
            *target = self.place(heading);
        }
        // A heading written twice: the first column has it.
        let mut taken: Vec<Target> = Vec::new();
        for target in &mut targets {
            if *target != Target::Out && taken.contains(target) {
                *target = Target::Out;
            }
            taken.push(target.clone());
        }
        let cells = |at: usize| rows.iter().take(SAMPLE).filter_map(move |row| row.cells.get(at)).map(|cell| cell.trim()).filter(|cell| !cell.is_empty());
        let free = |targets: &[Target], at: usize| targets.get(at) == Some(&Target::Out);
        if !targets.contains(&Target::Model)
            && let Some(at) = (0..columns).find(|at| free(&targets, *at) && mostly(cells(*at), |cell| self.models.contains(&cell.to_lowercase())))
            && let Some(target) = targets.get_mut(at)
        {
            *target = Target::Model;
        }
        if self.variables.is_none() && !targets.contains(&Target::Prompt) {
            // The column with the most to say, unless that is numbers or files.
            let long = |at: usize| {
                let (count, letters) = cells(at).fold((0usize, 0usize), |(n, sum), cell| (n.saturating_add(1), sum.saturating_add(cell.chars().count())));
                letters.checked_div(count).unwrap_or(0)
            };
            let words =
                |at: &usize| free(&targets, *at) && !names_files(headings, *at, cells(*at)) && mostly(cells(*at), |cell| cell.chars().any(char::is_alphabetic));
            if let Some(at) = (0..columns).filter(words).rev().max_by_key(|at| long(*at))
                && let Some(target) = targets.get_mut(at)
            {
                *target = Target::Prompt;
            }
        }
        targets
    }

    /// `targets` after what the table can fill has changed: a column whose place is gone is left out, one
    /// that a person placed (`by_hand`) has its place back once that is there again, and a new variable or
    /// setting takes the first column with its name. What a person left out stays out.
    pub(super) fn keep(&self, targets: &mut [Target], headings: Option<&[String]>, by_hand: &ByHand) {
        for target in targets.iter_mut() {
            if !self.holds(target) {
                *target = Target::Out;
            }
        }
        let mut give = |at: usize, place: &Target| {
            if targets.get(at) == Some(&Target::Out)
                && !targets.contains(place)
                && let Some(target) = targets.get_mut(at)
            {
                *target = place.clone();
            }
        };
        by_hand.all().iter().filter(|(_, place)| self.holds(place)).for_each(|(at, place)| give(*at, place));
        let mut seen: Vec<Target> = Vec::new();
        for (at, heading) in headings.into_iter().flatten().enumerate() {
            let place = self.place(heading);
            if matches!(place, Target::Variable(_) | Target::Setting(_)) && !seen.contains(&place) {
                if by_hand.get(at) != Some(&Target::Out) {
                    give(at, &place);
                }
                seen.push(place);
            }
        }
    }
}

/// Whether more than half of some cells are `so`.
fn mostly<'a>(cells: impl Iterator<Item = &'a str>, so: impl Fn(&str) -> bool) -> bool {
    let (all, some) = cells.fold((0usize, 0usize), |(all, some), cell| (all.saturating_add(1), some.saturating_add(usize::from(so(cell)))));
    some.saturating_mul(2) > all
}

/// Whether a column names files: by its heading, or by what is in it.
fn names_files<'a>(headings: Option<&[String]>, at: usize, cells: impl Iterator<Item = &'a str>) -> bool {
    let headed = headings.and_then(|headings| headings.get(at)).is_some_and(|heading| FILES.contains(&normal(heading).as_str()));
    headed || mostly(cells, |cell| cell.rsplit_once('.').is_some_and(|(_, end)| FILE_ENDS.iter().any(|known| end.eq_ignore_ascii_case(known))))
}

/// Whether the first row says that a column has files, and the cells below it name some.
pub(super) fn heads_files(records: &[Record]) -> bool {
    let [first, rest @ ..] = records else { return false };
    first.cells.iter().enumerate().any(|(at, heading)| {
        let cells = rest.iter().take(SAMPLE).filter_map(|row| row.cells.get(at)).map(|cell| cell.trim()).filter(|cell| !cell.is_empty());
        FILES.contains(&normal(heading).as_str()) && names_files(None, at, cells)
    })
}

/// Whether a column that is left out names files.
pub(super) fn leaves_files(targets: &[Target], headings: Option<&[String]>, rows: &[Record]) -> bool {
    targets.iter().enumerate().any(|(at, target)| {
        let cells = rows.iter().take(SAMPLE).filter_map(|row| row.cells.get(at)).map(|cell| cell.trim()).filter(|cell| !cell.is_empty());
        *target == Target::Out && names_files(headings, at, cells)
    })
}

/// What to call each column: its heading, with its place where two say the same.
pub(super) fn names(headings: Option<&[String]>, columns: usize) -> Vec<String> {
    let heading =
        |at: usize| headings.and_then(|headings| headings.get(at)).map(|heading| super::super::line(heading.trim())).filter(|heading| !heading.is_empty());
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    for name in (0..columns).filter_map(heading) {
        let count = count.entry(name.to_lowercase()).or_default();
        *count = count.saturating_add(1);
    }
    (0..columns)
        .map(|at| match heading(at) {
            Some(name) if count.get(&name.to_lowercase()).is_some_and(|count| *count > 1) => format!("{name} (column {})", at.saturating_add(1)),
            Some(name) => name,
            None => format!("Column {}", at.saturating_add(1)),
        })
        .collect()
}

/// A heading as the name of a variable, if it can be one.
pub(super) fn variable(heading: &str) -> Option<String> {
    let name: String = heading.trim().chars().map(|c| if c.is_whitespace() { '_' } else { c }).collect();
    nodecraft_engine::sheet_cmds::template::valid_name(&name).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(rows: &[&[&str]]) -> Vec<Record> {
        rows.iter().enumerate().map(|(at, row)| Record { number: at + 1, cells: row.iter().map(|cell| (*cell).to_owned()).collect() }).collect()
    }
    fn head(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }
    fn places() -> Places {
        let settings = [("steps", "Steps"), ("cfg", "Guidance"), ("duration", "Duration (s)"), ("aspect_ratio", "Aspect ratio")];
        Places {
            settings: settings.map(|(name, label)| (name.to_owned(), label.to_owned())).to_vec(),
            variables: None,
            models: ["sdxl (local)".to_owned(), "comfyui.sdxl".to_owned()].into(),
        }
    }
    fn setting(name: &str) -> Target {
        Target::Setting(name.into())
    }

    #[test]
    fn columns_go_by_their_headings_each_place_once() {
        let headings = head(&["ID", "Beschreibung", "Modell", "GUIDANCE", "aspect ratio", "Duration", "cfg", "Steps", "Image"]);
        let guessed = places().guess(Some(&headings), &rows(&[&["1", "a", "", "7", "", "5", "8", "20", "fox.png"]]), 9);
        use Target::{Model, Out, Prompt};
        assert_eq!(guessed, [Out, Prompt, Model, setting("cfg"), setting("aspect_ratio"), setting("duration"), Out, setting("steps"), Out]);
        assert!(leaves_files(&guessed, Some(&headings), &rows(&[])));
    }

    #[test]
    fn columns_without_headings_go_by_their_cells() {
        let table = rows(&[&["1", "a red fox in the snow", "SDXL (local)", "C:\\a very long folder name\\fox.png"], &["2", "a cat", "comfyui.sdxl", "x.JPG"]]);
        assert_eq!(places().guess(None, &table, 4), [Target::Out, Target::Prompt, Target::Model, Target::Out]);
        assert_eq!(places().guess(None, &rows(&[&["1", "2"]]), 2), [Target::Out, Target::Out], "numbers are no prompt");
        assert_eq!(places().guess(Some(&head(&["Animal", "Steps"])), &rows(&[&["fox", "20"]]), 2), [Target::Prompt, setting("steps")]);
        assert_eq!(places().guess(None, &[], 0), []);
    }

    #[test]
    fn a_templates_variables_take_the_columns_named_like_them() {
        let headings = head(&["Prompt", "Colour", "Steps"]);
        let mut places = places();
        places.variables = Some(vec!["colour".into()]);
        let mut targets = places.guess(Some(&headings), &rows(&[&["x", "red", "20"]]), 3);
        assert_eq!(targets, [Target::Out, Target::Variable("colour".into()), setting("steps")]);
        places.variables = Some(vec!["prompt".into()]);
        places.settings.clear();
        assert!(!places.has_prompts(Some(&headings)), "the template asks for that column");
        places.keep(&mut targets, Some(&headings), &ByHand::default());
        assert_eq!(targets, [Target::Variable("prompt".into()), Target::Out, Target::Out]);
        places.variables = Some(vec!["colour".into()]);
        assert!(places.has_prompts(Some(&headings)) && !places.has_prompts(Some(&head(&["Colour"]))) && !places.has_prompts(None));
        assert_eq!(variable(" Main colour "), Some("Main_colour".into()));
        assert_eq!(variable("Größe"), None);
    }

    #[test]
    fn what_a_person_placed_or_left_out_stays_so() {
        let headings = head(&["Steps", "steps", "Idea", "cfg"]);
        let mut places = places();
        let mut by_hand = ByHand::default();
        for (at, target) in [(0, Target::Model), (2, Target::Prompt), (0, Target::Out)] {
            by_hand.set(at, target);
        }
        let mut targets = vec![Target::Out, Target::Out, Target::Prompt, Target::Out];
        places.keep(&mut targets, Some(&headings), &by_hand);
        assert_eq!(targets, [Target::Out, Target::Out, Target::Prompt, setting("cfg")], "nor does its double take the place");
        // While a template writes the prompts there is no such place; afterwards it is that column's again.
        places.variables = Some(Vec::new());
        places.keep(&mut targets, Some(&headings), &by_hand);
        assert_eq!(targets, [Target::Out, Target::Out, Target::Out, setting("cfg")]);
        places.variables = None;
        places.keep(&mut targets, Some(&headings), &by_hand);
        assert_eq!(targets, [Target::Out, Target::Out, Target::Prompt, setting("cfg")]);
    }

    #[test]
    fn a_word_for_files_heads_a_column_only_above_files() {
        assert!(heads_files(&rows(&[&["Idea", "Image"], &["a red fox", "fox.png"], &["an owl", ""]])));
        assert!(!heads_files(&rows(&[&["photo", "a red fox"], &["painting", "an owl"]])), "a style");
        assert!(!heads_files(&rows(&[&["Idea", "Image"]])) && !heads_files(&[]));
        assert!(!heads_files(&rows(&[&["Idea", "Notes"], &["a red fox", "fox.png"]])), "no word for files");
    }

    #[test]
    fn columns_have_names_that_tell_them_apart() {
        let headings = head(&["Colour", " ", "colour", "Size"]);
        assert_eq!(names(Some(&headings), 5), ["Colour (column 1)", "Column 2", "colour (column 3)", "Size", "Column 5"]);
        assert_eq!(names(None, 1), ["Column 1"]);
    }
}
