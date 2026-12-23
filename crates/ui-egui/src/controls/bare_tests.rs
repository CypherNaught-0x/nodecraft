//! egui's own buttons and selectable labels in the shell, file by file. `bare_widgets.txt` has the
//! number each file may still hold; it only goes down, until the shell has none.
use std::collections::BTreeMap;
use std::path::Path;

const KNOWN: &str = include_str!("bare_widgets.txt");

/// What the shell's own controls replace.
const BARE: [&str; 9] = [
    ".button(",
    ".small_button(",
    ".low_button(",
    ".selectable_label(",
    ".selectable_value(",
    ".radio_value(",
    ".radio(",
    "Button::new(",
    "Button::selectable(",
];

fn bare(code: &str) -> usize {
    code.lines().filter(|line| !line.trim_start().starts_with("//")).map(|line| BARE.iter().map(|call| line.matches(call).count()).sum::<usize>()).sum()
}

/// The bare widgets of every shipped source file under `root`, by its path from the repository.
fn count(repository: &Path, root: &str, found: &mut BTreeMap<String, usize>) {
    let mut stack = vec![repository.join(root)];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
            if !name.ends_with(".rs") || name == "tests.rs" || name.ends_with("_tests.rs") || path.components().any(|part| part.as_os_str() == "tests") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let number = bare(crate::theme::non_test_code(&text));
            if number > 0 {
                found.insert(path.strip_prefix(repository).unwrap().display().to_string().replace('\\', "/"), number);
            }
        }
    }
}

#[test]
fn the_count_sees_every_spelling_and_no_comment() {
    let code = "ui.button(\"a\");\n// ui.button(\"b\")\nui.small_button(x); ui.selectable_label(true, \"c\");\negui::Button::new(\"d\");\ncontrols::button(\"ours\").show(ui, t);";
    assert_eq!(bare(code), 4);
}

/// Use `controls::button`, `icon_button`, `segmented` or a row for something new. After replacing
/// some of egui's own, write the smaller number down, or drop the file's line at none.
#[test]
fn the_shell_only_loses_bare_buttons() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let mut found = BTreeMap::new();
    for root in ["crates/ui-egui/src", "apps/nodecraft/src"] {
        count(&repository, root, &mut found);
    }
    let known: BTreeMap<String, usize> = KNOWN
        .lines()
        .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
        .map(|line| {
            let (number, path) = line.trim().split_once(' ').unwrap();
            (path.to_owned(), number.parse().unwrap())
        })
        .collect();
    let number = |list: &BTreeMap<String, usize>, path: &str| list.get(path).copied().unwrap_or(0);
    let more: Vec<_> = found.iter().filter(|(path, now)| **now > number(&known, path)).collect();
    assert!(more.is_empty(), "these files gained a bare egui button; use `controls` instead: {more:?}");
    let fewer: Vec<_> = known.keys().map(|path| (path, number(&found, path))).filter(|(path, now)| *now < number(&known, path)).collect();
    assert!(fewer.is_empty(), "well done: write the smaller numbers down in controls/bare_widgets.txt: {fewer:?}");
}
