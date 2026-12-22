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
- **A package must start before it is uploaded.** The jobs run what they packaged and compare the
  version it reports. The Linux packages do so on a clean Ubuntu 22.04 with only their declared
  dependencies, because the build machine has the development libraries installed.
- **The web build doesn't hold back the desktop.** It is a preview; when it fails, the draft is made
  without it and the run says so.
- **The packaging scripts are checked when they change**, not on release day (*Packaging lint*), and
  the web package is built every night, so its size limit shows up early.
