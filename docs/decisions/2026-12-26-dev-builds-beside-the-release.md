## 2026-12-26 · Dev builds install beside the release as an app of their own (#1279)

Contributors want their checkout installed and in daily use without risking the settings, keys and
projects of the released app. `cargo xtask install-dev` builds and installs it as NodeCraft Dev.

- **The channel is compiled in** (`NODECRAFT_CHANNEL=dev`, `build_info::Channel`), not a flag or a file
  beside the program: whatever starts the binary, it is the dev app. A plain `cargo build` stays the
  release channel, since contributors' settings and keys are there today. A value that names no channel
  fails the build, so a typo never makes a release.
- **Separate:** name, app id (`….nodecraft.dev`), settings folder (`nodecraft-dev`) with all that is in it,
  keychain service, and the default MCP port. Nothing is copied from the release. Spending is recorded in
  the settings folder, so caps hold for each app on its own. Portable mode has a folder of its own too
  (`config-dev`), since both apps can stand beside one `portable.txt`.
- **`NODECRAFT_CONFIG_DIR` keeps its name.** `craft-settings` derives the variable from the folder's name and
  would have read `NODECRAFT_DEV_CONFIG_DIR`. Everyone who isolates a build uses the first, and would have
  reached a real profile without noticing.
- **Project locks stay shared.** They are what keeps two windows from writing one project, so
  `project_locks::APP_ID` is the release's id in every channel. Don't derive it from the channel.
- **No updates.** No release is a newer dev build. A dev build has no update keys, isn't an installed app to
  the updater, and registers no install service, so a release payload can't replace it.
- **The release owns `.ncraft`.** The dev bundle imports the type and ranks `Alternate`; the Linux entry
  names no MIME type, and nothing is registered on Windows.
- **The installer trusts what it finds, not what it asked for.** It runs the built programs' `--version`
  before installing, and replaces or removes only what has the dev bundle id or its marker file. The
  marker's folder isn't named like the settings folder: the two may be in one place.
- **Packages are releases.** The packaging scripts refuse any other channel, and run the desktop programs'
  `--version`, which refuses a dev build that was left in `target/`. Two reused builds can't be run there
  and aren't checked: a web site packaged with `--skip-build` (`install-dev` never builds one), and a
  Windows ARM64 build packaged with `-SkipBuild` on an x64 machine. The release workflow builds both itself.
