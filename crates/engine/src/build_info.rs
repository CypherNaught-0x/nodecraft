//! Version, build provenance and channel, shared by every frontend (About dialog, `--version`).
//!
//! The version is the workspace version (`[workspace.package] version` in the root `Cargo.toml`,
//! managed by `cargo xtask version`). The commit and build date are optional and come from
//! environment variables at compile time, set by CI and the packaging scripts:
//!
//! - `NODECRAFT_BUILD_SHA`: the git commit (any length; shown shortened to 9 characters)
//! - `NODECRAFT_BUILD_DATE`: the build date, conventionally `YYYY-MM-DD`
//!
//! Without them (a plain `cargo build`) the build reports itself as a dev build. Nothing here
//! shells out to git, so builds work from a source tarball and for wasm.
//!
//! `NODECRAFT_CHANNEL` is read at compile time too: `dev` makes the build `cargo xtask install-dev`
//! installs beside the released app ([`Channel`]). Unset, empty or `release` is NodeCraft as it is
//! released, which a plain `cargo build` also makes, and any other value fails the build.

/// The workspace version, such as `0.1.0` or `0.2.0-rc.1`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Which NodeCraft a build is. A dev build is an app of its own to the system and to the person:
/// its name, app id, settings folder and keychain service are not the release's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Release,
    Dev,
}

/// This build's channel.
pub const CHANNEL: Channel = match Channel::parse(option_env!("NODECRAFT_CHANNEL")) {
    Some(channel) => channel,
    // Never built: the assertion below fails first.
    None => Channel::Release,
};
const _: () = assert!(
    Channel::parse(option_env!("NODECRAFT_CHANNEL")).is_some(),
    "NODECRAFT_CHANNEL must be `dev`, `release` or unset (crates/engine/src/build_info.rs)"
);

/// What this build is called: `NodeCraft`, or `NodeCraft Dev`.
pub const APP_NAME: &str = CHANNEL.app_name();
/// The app id of this build: the keychain service, the Wayland app id and X11 WM class, and the
/// macOS bundle id.
pub const APP_ID: &str = CHANNEL.app_id();

impl Channel {
    /// The channel `NODECRAFT_CHANNEL` names; `None` for a value that names none.
    pub const fn parse(value: Option<&str>) -> Option<Self> {
        match value {
            None => Some(Self::Release),
            Some(name) => match name.as_bytes() {
                b"" | b"release" => Some(Self::Release),
                b"dev" => Some(Self::Dev),
                _ => None,
            },
        }
    }

    pub const fn is_dev(self) -> bool {
        matches!(self, Self::Dev)
    }

    pub const fn app_name(self) -> &'static str {
        match self {
            Self::Release => "NodeCraft",
            Self::Dev => "NodeCraft Dev",
        }
    }

    pub const fn app_id(self) -> &'static str {
        match self {
            Self::Release => "io.github.cyphernaught0x.nodecraft",
            Self::Dev => "io.github.cyphernaught0x.nodecraft.dev",
        }
    }

    /// The name of the settings folder.
    pub const fn settings_name(self) -> &'static str {
        match self {
            Self::Release => "nodecraft",
            Self::Dev => "nodecraft-dev",
        }
    }

    /// The settings folder beside the app in portable mode. Both apps can stand beside one
    /// `portable.txt`, so it isn't the same either.
    pub const fn portable_dir(self) -> &'static str {
        match self {
            Self::Release => "config",
            Self::Dev => "config-dev",
        }
    }
}

/// The full git commit this build was made from, when the build environment recorded it.
pub fn git_sha() -> Option<&'static str> {
    non_empty(option_env!("NODECRAFT_BUILD_SHA"))
}

/// The build date (`YYYY-MM-DD`), when the build environment recorded it.
pub fn build_date() -> Option<&'static str> {
    non_empty(option_env!("NODECRAFT_BUILD_DATE"))
}

/// The commit shortened for display.
pub fn short_sha() -> Option<&'static str> {
    git_sha().map(shorten)
}

/// `0.1.0 (3f2a9c1d0, 2026-10-01)`, or `0.1.0 (dev build)` without provenance. A dev channel build
/// says so first: `0.1.0 (NodeCraft Dev, 3f2a9c1d0, 2026-10-01)`.
pub fn long_version() -> String {
    format_long(CHANNEL, VERSION, short_sha(), build_date())
}

fn non_empty(s: Option<&'static str>) -> Option<&'static str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

/// The first nine characters; one that says the tree had other changes (`3f2a9c1d0-dirty`) stays whole.
fn shorten(sha: &str) -> &str {
    if sha.ends_with("-dirty") {
        return sha;
    }
    sha.char_indices().nth(9).and_then(|(i, _)| sha.get(..i)).unwrap_or(sha)
}

fn format_long(channel: Channel, version: &str, sha: Option<&str>, date: Option<&str>) -> String {
    let dev = channel.is_dev().then(|| channel.app_name());
    let known: Vec<&str> = [dev, sha, date].into_iter().flatten().collect();
    if known.is_empty() { format!("{version} (dev build)") } else { format!("{version} ({})", known.join(", ")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_version_formats() {
        assert_eq!(format_long(Channel::Release, "1.2.3", Some("abc"), Some("2026-10-01")), "1.2.3 (abc, 2026-10-01)");
        assert_eq!(format_long(Channel::Release, "1.2.3", Some("abc"), None), "1.2.3 (abc)");
        assert_eq!(format_long(Channel::Release, "1.2.3", None, Some("2026-10-01")), "1.2.3 (2026-10-01)");
        assert_eq!(format_long(Channel::Release, "1.2.3-rc.1", None, None), "1.2.3-rc.1 (dev build)");
        assert_eq!(format_long(Channel::Dev, "1.2.3", Some("abc-dirty"), Some("2026-10-01")), "1.2.3 (NodeCraft Dev, abc-dirty, 2026-10-01)");
        assert_eq!(format_long(Channel::Dev, "1.2.3", None, None), "1.2.3 (NodeCraft Dev)");
    }

    #[test]
    fn only_dev_and_release_name_a_channel() {
        for release in [None, Some(""), Some("release")] {
            assert_eq!(Channel::parse(release), Some(Channel::Release), "{release:?}");
        }
        assert_eq!(Channel::parse(Some("dev")), Some(Channel::Dev));
        for bad in ["Dev", " dev", "nightly", "true", "develop"] {
            assert_eq!(Channel::parse(Some(bad)), None, "{bad} fails the build");
        }
    }

    #[test]
    fn a_dev_build_shares_no_name_with_the_release() {
        let (release, dev) = (Channel::Release, Channel::Dev);
        assert_eq!((release.app_name(), release.app_id(), release.settings_name()), ("NodeCraft", "io.github.cyphernaught0x.nodecraft", "nodecraft"));
        assert_eq!((dev.app_name(), dev.app_id(), dev.settings_name()), ("NodeCraft Dev", "io.github.cyphernaught0x.nodecraft.dev", "nodecraft-dev"));
        assert!(dev.is_dev() && !release.is_dev());
        assert_eq!((APP_NAME, APP_ID), (CHANNEL.app_name(), CHANNEL.app_id()));
    }

    #[test]
    fn sha_is_shortened_to_nine_characters() {
        assert_eq!(shorten("0123456789abcdef"), "012345678");
        assert_eq!(shorten("abc"), "abc");
        assert_eq!(shorten("012345678-dirty"), "012345678-dirty");
        assert_eq!(shorten(""), "");
    }

    #[test]
    fn version_is_the_workspace_version() {
        assert!(!VERSION.is_empty());
        assert!(long_version().starts_with(VERSION));
    }
}
