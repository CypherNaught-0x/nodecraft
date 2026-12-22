//! Finished files past a limit, too large or too many to fetch: a run keeps what fits, and says
//! what stayed behind and where it still is, rather than losing the whole result to one long video.
use crate::{ErrorKind, ProviderError};

/// Most file names a message lists, and characters of each.
const NAMED: usize = 5;
const NAME_CHARS: usize = 80;

/// The files left where they are.
pub(crate) struct LeftBehind {
    /// The most one run keeps, in bytes.
    limit: usize,
    /// The most files one run fetches.
    files: usize,
    /// Where the files still are, such as "the ComfyUI server's output folder".
    place: &'static str,
    /// Too large.
    names: Vec<String>,
    /// Small enough, but past the number of files.
    extra: Vec<String>,
}

impl LeftBehind {
    pub(crate) fn new(limit: usize, files: usize, place: &'static str) -> Self {
        Self { limit, files, place, names: Vec::new(), extra: Vec::new() }
    }

    /// A file that is too large.
    pub(crate) fn add(&mut self, name: &str) {
        self.names.push(shown(name));
    }

    /// A file past the most a run fetches.
    pub(crate) fn add_extra(&mut self, name: &str) {
        self.extra.push(shown(name));
    }

    /// What to tell the user beside the files that were kept; `None` when all were.
    pub(crate) fn notice(&self) -> Option<String> {
        let mut said = Vec::new();
        match self.names.len() {
            0 => {}
            1 => said.push(format!("1 file was too large to fetch: {}. One run keeps at most {} of results", listed(&self.names), size(self.limit))),
            n => said.push(format!("{n} files were too large to fetch: {}. One run keeps at most {} of results", listed(&self.names), size(self.limit))),
        }
        match self.extra.len() {
            0 => {}
            1 => said.push(format!("1 file was one too many to fetch: {}. One run fetches at most {} files", listed(&self.extra), self.files)),
            n => said.push(format!("{n} files were too many to fetch: {}. One run fetches at most {} files", listed(&self.extra), self.files)),
        }
        let them = match self.names.len().saturating_add(self.extra.len()) {
            0 => return None,
            1 => "It is",
            _ => "They are",
        };
        said.push(format!("{them} still in {}", self.place));
        Some(said.join(". "))
    }

    /// The failure when nothing else was usable.
    pub(crate) fn error(&self) -> Option<ProviderError> {
        self.notice().map(|notice| ProviderError::new(ErrorKind::TooLarge, notice))
    }
}

/// A name safe and short enough for a message.
fn shown(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(NAME_CHARS).collect()
}

/// The first of `names`, and how many more there are.
fn listed(names: &[String]) -> String {
    let named = names.iter().take(NAMED).map(String::as_str).collect::<Vec<_>>().join(", ");
    match names.len().saturating_sub(NAMED) {
        0 => named,
        rest => format!("{named} and {rest} more"),
    }
}

fn size(bytes: usize) -> String {
    const MIB: usize = 1024 * 1024;
    if bytes >= MIB { format!("{} MiB", bytes / MIB) } else { format!("{bytes} bytes") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notice_names_the_files_the_limit_and_the_place() {
        let mut left = LeftBehind::new(256 * 1024 * 1024, 512, "the output folder");
        assert!(left.notice().is_none() && left.error().is_none());
        left.add("long\nvideo.mp4");
        assert_eq!(
            left.notice().unwrap(),
            "1 file was too large to fetch: longvideo.mp4. One run keeps at most 256 MiB of results. It is still in the output folder"
        );
        for n in 0..6 {
            left.add(&format!("{n}.png"));
        }
        assert!(left.notice().unwrap().contains("7 files were too large to fetch: longvideo.mp4, 0.png, 1.png, 2.png, 3.png and 2 more."));
        assert_eq!(left.error().unwrap().kind, ErrorKind::TooLarge);

        left.add_extra("late\u{7}.png");
        let notice = left.notice().unwrap();
        assert!(
            notice.ends_with(". 1 file was one too many to fetch: late.png. One run fetches at most 512 files. They are still in the output folder"),
            "{notice}"
        );
        let mut many = LeftBehind::new(1, 2, "the output folder");
        many.add_extra("c.png");
        many.add_extra("d.png");
        assert_eq!(
            many.notice().unwrap(),
            "2 files were too many to fetch: c.png, d.png. One run fetches at most 2 files. They are still in the output folder"
        );
    }
}
