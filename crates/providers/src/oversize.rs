//! Finished files too large to fetch: a run keeps what fits, and says what stayed behind and
//! where it still is, rather than losing the whole result to one long video.
use crate::{ErrorKind, ProviderError};

/// Most file names a message lists, and characters of each.
const NAMED: usize = 5;
const NAME_CHARS: usize = 80;

/// The files left where they are.
pub(crate) struct LeftBehind {
    /// The most one run keeps, in bytes.
    limit: usize,
    /// Where the files still are, such as "the ComfyUI server's output folder".
    place: &'static str,
    names: Vec<String>,
}

impl LeftBehind {
    pub(crate) fn new(limit: usize, place: &'static str) -> Self {
        Self { limit, place, names: Vec::new() }
    }

    pub(crate) fn add(&mut self, name: &str) {
        self.names.push(name.chars().filter(|c| !c.is_control()).take(NAME_CHARS).collect());
    }

    /// What to tell the user beside the files that were kept; `None` when all were.
    pub(crate) fn notice(&self) -> Option<String> {
        let (named, rest) = (self.names.iter().take(NAMED).cloned().collect::<Vec<_>>().join(", "), self.names.len().saturating_sub(NAMED));
        let more = if rest > 0 { format!(" and {rest} more") } else { String::new() };
        let what = match self.names.len() {
            0 => return None,
            1 => "1 file was too large to fetch".to_owned(),
            n => format!("{n} files were too large to fetch"),
        };
        let them = if self.names.len() == 1 { "It is" } else { "They are" };
        Some(format!("{what}: {named}{more}. One run keeps at most {} of results. {them} still in {}", size(self.limit), self.place))
    }

    /// The failure when nothing else was usable.
    pub(crate) fn error(&self) -> Option<ProviderError> {
        self.notice().map(|notice| ProviderError::new(ErrorKind::TooLarge, notice))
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
        let mut left = LeftBehind::new(256 * 1024 * 1024, "the output folder");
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
    }
}
