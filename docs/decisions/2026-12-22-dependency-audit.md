## 2026-12-22 · Dependencies are audited with cargo-deny

- **`deny.toml` is the policy, the *Dependencies* workflow applies it**: when a manifest or the
  lockfile changes, and once a day, because an advisory arrives without any change here. It is not
  a required check: a new advisory should not freeze unrelated pull requests.
- **Advisories fail**, including yanked versions. An ignored one carries the reason it can't reach
  NodeCraft. *Unmaintained* only fails for crates we depend on directly; for the ones below them
  there is nothing to do here but wait for the crate in between.
- **Licences are an allow-list** of the permissive ones in `AGENTS.md`. `option-ext` (through
  `dirs`) is the one MPL-2.0 crate: it is used unmodified, and MPL's terms stop at its own files.
  A new exception needs the same kind of reason next to it.
- **Sources are crates.io and our two pinned git repositories**; a git dependency needs a `rev`.
- **Duplicate versions only warn.** Most come from upstream crates that move at their own pace.
