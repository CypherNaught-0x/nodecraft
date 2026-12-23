## 2026-12-22 · What a release has to pass

- **Only the `release` branch drafts a release.** A test build from another branch used to replace
  the assets of a waiting draft with its own. Now its artifacts stay on the run, and it runs in the
  `release-test` environment, which has no secrets. A workflow can be edited on a branch, so the rule
  that protects the secrets is the environment's own branch policy, which the owner sets
  ([owner checklist](../releasing.md#owner-checklist)).
- **The update key is both halves or neither.** Signing stays optional: without a key the app only
  links the release notes, and `install.md` says so. With the public half alone the app would offer
  updates nobody signs, and with the private half alone it would refuse every feed, so
  `cargo xtask update-key --check` stops the release at the start in both cases.
- **What the runners can start must start before it is uploaded.** The jobs run what they packaged
  and compare the version it reports. The .deb and the AppImage do so on a clean Ubuntu 22.04 with
  only their declared dependencies, because the build machine has the development libraries
  installed. The Windows ARM64 build can't run on its x64 runner, and no job installs the .rpm or an
  MSI: [`releasing.md`](../releasing.md#cutting-a-release) says to try those by hand.
- **Nothing compiles in a step that has a secret.** A dependency's build script runs with whatever its
  step can see. So macOS and Windows compile first (`--build-only`, `-BuildOnly`), and only then are
  the certificate and the signing secrets there, for a step that packages what was built. The job
  that drafts the release builds `xtask` before the update key is set, and its checkout leaves no
  token behind. This guards against a script that looks around, not against one that changes the
  packaging scripts or stays running: both steps share one machine. Keeping those out takes a
  signing job of its own that is only given the built programs.
- **The web build doesn't hold back the desktop.** It is a preview; when it fails, the draft is made
  without it and the run says so.
- **The packaging scripts are checked when they change**, not on release day (*Packaging lint*), and
  the web package is built every night, so its size limit shows up early.
