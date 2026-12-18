## 2026-12-18 · macOS releases are Apple Silicon only

macOS releases now ship one arm64 build instead of a universal (arm64 + x86_64) binary. The
release job builds only `aarch64-apple-darwin`, and `packaging/macos/package.sh` and `verify.sh`
take `--arch arm64` (`aarch64` is accepted as another name for it) and check that every shipped
binary has an arm64 slice and nothing else.

**Why.** Apple stopped selling Intel Macs in 2023, and we could not test what we shipped for them.
No Intel runner was involved anywhere: CI runs on `macos-latest` and the release job on
`macos-15`, both Apple Silicon. The x86_64 slice was cross-compiled on an ARM runner and joined
with `lipo`, so no test ever ran that code. Dropping it shortens the macOS release build, shrinks the
downloads, and removes a platform we claimed to support without checking. CI's
`nextest-target: universal-apple-darwin` stays: it names the nextest download, not our build.

**Asset rename.** The files are now `nodecraft-<v>-macos-arm64.dmg`,
`nodecraft-cli-<v>-macos-arm64.zip` and `nodecraft-<v>-macos-arm64.app.zip`. The update feed
lists the app bundle under the target `macos-arm64` (`xtask/src/update_feed.rs`), and an Apple
Silicon build asks for that target (`update_install::target()`). An x86_64 macOS build has no
target, so its updater says it can't update itself and the banner keeps the release notes link.

**One manual download.** A copy installed from a universal release asks the feed for
`macos-universal`, which new feeds don't list. Its updater reports that there is no update for this
platform and points to the releases page. People on Apple Silicon download the arm64 release once
by hand; from then on updates install from inside the app. Intel Macs keep the last universal
release; [`install.md`](../install.md) says so.

**Why `macos-universal` is not aliased.** Listing the arm64 payload under the old key as well
would spare Apple Silicon users that one download, but the universal build also runs on Intel
Macs, which ask for the same key. They would download and install an app they cannot run,
replacing a working one. The feed cannot tell the two apart, so the old key stays unlisted.
