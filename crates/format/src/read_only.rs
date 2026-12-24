//! Why a project can be read but not written here. Every reason is what the system answered, never a
//! guess at what lies behind the answer. It holds no path or file name, so it can be shown, logged and
//! given to programs as it is.
use std::io::ErrorKind as Io;

/// Why [`crate::ProjectAccess::ReadOnly`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadOnlyReason {
    /// NodeCraft can't use a lock file it needs, so it can't tell whether another window writes this
    /// project.
    Lock(LockRefusal),
    /// Another window took the file that a save has just made.
    OpenElsewhere,
    /// The project file is marked read-only.
    FileMarked,
    /// The project's folder is marked read-only.
    FolderMarked,
    /// The project's folder takes no new file, so a save couldn't replace the project's.
    Folder(Refusal),
    /// The project's file or folder can't be found again, so it isn't locked.
    Unresolved,
    /// The storage doesn't say.
    Unsaid,
}
/// A lock file, or the folder of them, that can't be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LockRefusal {
    pub refusal: Refusal,
    /// It isn't about one lock file alone: other projects, and with that Save as, meet it too.
    pub everywhere: bool,
}
/// What the system answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub cause: Cause,
    /// The system's own error number, where it gave one.
    pub os_error: Option<i32>,
}
/// What the system's answer lets one tell apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// Another program or window has it for itself.
    InUse,
    /// NodeCraft may not. Windows also answers so while a file being deleted is still open elsewhere.
    Denied,
    /// It is on a disk that can't be written.
    ReadOnlyDisk,
    /// No space is left for it.
    Full,
    /// The disk it is on has no locks.
    Unsupported,
    /// The folder of lock files is open to others, so what it holds proves nothing.
    NotPrivate,
    /// Something else is in its place.
    Misplaced,
    /// There is no folder for lock files.
    Missing,
    /// Anything else; the number says what.
    Other,
}

impl Cause {
    pub const fn code(self) -> &'static str {
        match self {
            Self::InUse => "in_use",
            Self::Denied => "denied",
            Self::ReadOnlyDisk => "read_only_disk",
            Self::Full => "full",
            Self::Unsupported => "unsupported",
            Self::NotPrivate => "not_private",
            Self::Misplaced => "misplaced",
            Self::Missing => "missing",
            Self::Other => "other",
        }
    }
    /// `windows` because the same numbers mean other things elsewhere.
    fn of(kind: Io, os_error: Option<i32>, windows: bool) -> Self {
        // A sharing violation, a locked range, and a file whose deletion waits for its last user.
        if windows && matches!(os_error, Some(32 | 33 | 303)) {
            return Self::InUse;
        }
        match kind {
            Io::ResourceBusy | Io::ExecutableFileBusy => Self::InUse,
            Io::PermissionDenied => Self::Denied,
            Io::ReadOnlyFilesystem => Self::ReadOnlyDisk,
            Io::StorageFull | Io::QuotaExceeded => Self::Full,
            Io::Unsupported => Self::Unsupported,
            Io::AlreadyExists | Io::NotADirectory | Io::IsADirectory => Self::Misplaced,
            _ => Self::Other,
        }
    }
}
impl Refusal {
    pub fn of(error: &std::io::Error) -> Self {
        let os_error = error.raw_os_error();
        Self { cause: Cause::of(error.kind(), os_error, cfg!(windows)), os_error }
    }
    /// One that NodeCraft makes itself, about what it found.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) const fn found(cause: Cause) -> Self {
        Self { cause, os_error: None }
    }
    /// " (error 13)", where nothing else says what happened.
    fn number(self) -> String {
        self.os_error.map(|number| format!(" (error {number})")).unwrap_or_default()
    }
}

/// The folder of lock files, as a person finds it.
const LOCKS: &str = "NodeCraft's folder project-locks-v1";

impl ReadOnlyReason {
    /// Names the reason to programs.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Lock(_) => "lock_refused",
            Self::OpenElsewhere => "open_elsewhere",
            Self::FileMarked => "file_marked",
            Self::FolderMarked => "folder_marked",
            Self::Folder(_) => "folder_refused",
            Self::Unresolved => "unresolved",
            Self::Unsaid => "unknown",
        }
    }
    /// What the system answered, where a refusal of its is the reason.
    pub const fn refusal(self) -> Option<Refusal> {
        match self {
            Self::Lock(LockRefusal { refusal, .. }) | Self::Folder(refusal) => Some(refusal),
            _ => None,
        }
    }
    /// Whether Save as would be refused as well, wherever it goes: only a copy can be written then.
    pub const fn everywhere(self) -> bool {
        matches!(self, Self::Lock(LockRefusal { everywhere: true, .. }))
    }
    /// Whether somebody made it so, or the disk is like that: nothing went wrong.
    pub const fn expected(self) -> bool {
        matches!(self, Self::FileMarked | Self::FolderMarked | Self::Folder(Refusal { cause: Cause::Denied | Cause::ReadOnlyDisk, .. }))
    }
    /// Why, as a sentence.
    pub fn why(self) -> String {
        match self {
            Self::Lock(LockRefusal { refusal, .. }) => match refusal.cause {
                Cause::InUse => "Another program or window is using the project's lock file.".into(),
                Cause::Denied => "The system doesn't let NodeCraft use the project's lock file.".into(),
                Cause::ReadOnlyDisk => "The project's lock file is on a disk that can't be written.".into(),
                Cause::Full => "There is no space left for the project's lock file.".into(),
                Cause::Unsupported => "The disk with the project's lock file has no file locks.".into(),
                Cause::NotPrivate => "The folder with NodeCraft's lock files is open to others.".into(),
                Cause::Misplaced => "Something else is in the place of NodeCraft's lock files.".into(),
                Cause::Missing => "NodeCraft has no folder for its lock files.".into(),
                Cause::Other => format!("The system refused the project's lock file{}.", refusal.number()),
            },
            Self::OpenElsewhere => "Another NodeCraft window has this file open.".into(),
            Self::FileMarked => "The project's file is marked read-only.".into(),
            Self::FolderMarked => "The project's folder is marked read-only.".into(),
            Self::Folder(refusal) => match refusal.cause {
                Cause::Denied => "The system doesn't let NodeCraft write to the project's folder.".into(),
                Cause::ReadOnlyDisk => "The project is on a disk that can't be written.".into(),
                Cause::Full => "There is no space left in the project's folder.".into(),
                _ => format!("The system refused a new file in the project's folder{}.", refusal.number()),
            },
            Self::Unresolved => "NodeCraft can't find the project's file again to lock it.".into(),
            Self::Unsaid => "It can't be written where it is stored.".into(),
        }
    }
    /// What the person can do about it.
    pub fn what_to_do(self) -> String {
        self.advice("open the project again")
    }
    /// The same where this kept a save from being made.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn to_save(self) -> String {
        self.advice("save again")
    }
    fn advice(self, again: &str) -> String {
        let fix = match self {
            Self::Lock(LockRefusal { refusal, .. }) => match refusal.cause {
                Cause::InUse => "Close what may hold it, such as a backup or a virus scanner".into(),
                Cause::Denied => format!("Check that you can write to {LOCKS}, and that no other program holds the file"),
                Cause::ReadOnlyDisk => format!("Make {LOCKS} writable"),
                Cause::Full => "Make some room".into(),
                Cause::NotPrivate => format!("Let only your own account use {LOCKS}"),
                Cause::Misplaced => format!("Look at {LOCKS} and move away what isn't NodeCraft's"),
                Cause::Unsupported | Cause::Missing | Cause::Other => String::new(),
            },
            Self::OpenElsewhere => "Close it there".into(),
            Self::FileMarked | Self::FolderMarked => "Take that mark away".into(),
            Self::Folder(Refusal { cause: Cause::Full, .. }) => "Make some room".into(),
            Self::Folder(Refusal { cause: Cause::Denied, .. }) => "Check that you can write there".into(),
            Self::Folder(_) | Self::Unresolved | Self::Unsaid => String::new(),
        };
        let fix = if fix.is_empty() { String::new() } else { format!("{fix}, then {again}. ") };
        // Save as needs a lock as well.
        let keep = if self.everywhere() { "To keep changes, use Save a copy." } else { "To keep changes, use Save as in another folder." };
        fix + keep
    }
    /// The whole of it, for a program or a person.
    pub fn message(self) -> String {
        format!("{} {}", self.why(), self.what_to_do())
    }
    /// For the log, in few words.
    pub fn for_log(self) -> String {
        let mut said = self.code().replace('_', " ");
        if let Some(refusal) = self.refusal() {
            said.push_str(": ");
            said.push_str(&refusal.cause.code().replace('_', " "));
            if let Some(number) = refusal.os_error {
                said.push_str(&format!(", os error {number}"));
            }
        }
        if self.everywhere() {
            said.push_str(", for every project");
        }
        said
    }
}

/// What saving a project over its own, read-only file fails with.
pub fn source(reason: ReadOnlyReason) -> nodecraft_types::Error {
    nodecraft_types::Error::new(nodecraft_types::ErrorKind::Conflict, format!("this project is read-only. {}", reason.message()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cause_is_what_the_system_said_and_no_more() {
        for (kind, number, windows, cause) in [
            (Io::PermissionDenied, Some(13), false, Cause::Denied),
            // Windows' "access denied" may also be a file that is being deleted: not told apart.
            (Io::PermissionDenied, Some(5), true, Cause::Denied),
            (Io::Other, Some(32), true, Cause::InUse),
            (Io::PermissionDenied, Some(303), true, Cause::InUse),
            // Elsewhere these numbers are other errors (a broken pipe, for one).
            (Io::BrokenPipe, Some(32), false, Cause::Other),
            (Io::ReadOnlyFilesystem, Some(30), false, Cause::ReadOnlyDisk),
            (Io::StorageFull, Some(28), false, Cause::Full),
            (Io::QuotaExceeded, None, false, Cause::Full),
            (Io::Unsupported, None, false, Cause::Unsupported),
            (Io::AlreadyExists, Some(17), false, Cause::Misplaced),
            (Io::TimedOut, Some(60), false, Cause::Other),
        ] {
            assert_eq!(Cause::of(kind, number, windows), cause, "{kind:?} {number:?} {windows}");
        }
    }

    /// Every reason says why and what to do in whole sentences, and offers only what works.
    #[test]
    fn every_reason_says_what_to_do_that_works() {
        use Cause::*;
        let refusals =
            [InUse, Denied, ReadOnlyDisk, Full, Unsupported, NotPrivate, Misplaced, Missing, Other].map(|cause| Refusal { cause, os_error: Some(77) });
        let locks = refusals.into_iter().flat_map(|refusal| [true, false].map(|everywhere| ReadOnlyReason::Lock(LockRefusal { refusal, everywhere })));
        let others =
            [ReadOnlyReason::OpenElsewhere, ReadOnlyReason::FileMarked, ReadOnlyReason::FolderMarked, ReadOnlyReason::Unresolved, ReadOnlyReason::Unsaid];
        let mut codes = std::collections::BTreeSet::new();
        for reason in locks.chain(refusals.map(ReadOnlyReason::Folder)).chain(others) {
            let message = reason.message();
            assert!(message.ends_with('.') && !message.contains("  ") && !message.contains(".."), "{message}");
            assert_eq!(message.contains("use Save a copy"), reason.everywhere(), "a save needs a lock too: {message}");
            assert_eq!(message.contains("use Save as"), !reason.everywhere(), "{message}");
            assert_eq!(reason.for_log().contains("os error 77"), reason.refusal().is_some(), "{}", reason.for_log());
            codes.insert(reason.code());
        }
        assert_eq!(codes.len(), 7);
        let refused = ReadOnlyReason::Lock(LockRefusal { refusal: Refusal { cause: Other, os_error: Some(77) }, everywhere: false });
        assert!(refused.why().contains("(error 77)"), "nothing else says what happened");
        assert_eq!(refused.for_log(), "lock refused: other, os error 77");
    }
}
