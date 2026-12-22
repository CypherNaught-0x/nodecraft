## 2026-12-22 · One pinned Rust toolchain

- **`rust-toolchain.toml` names the exact version**, with `rustfmt`, `clippy` and the wasm target.
  Local builds, every CI job and every release job use it (`rustup toolchain install`, with no
  version of their own). Before, CI took whatever stable was current, so a new Rust release could
  turn `main` red through a new lint, and a release was built with a compiler no pull request had
  been checked with.
- **`rust-version` in `Cargo.toml` is the same version.** It used to name an older one nothing
  tested. NodeCraft is an application, not a library others build on, so there is no older compiler
  to support. A test in `xtask/src/version.rs` keeps the two equal and the workflows free of a
  version of their own.
- **Moving to a new Rust is a change of its own**: both version lines plus whatever clippy finds.
  Performance baselines are only comparable within one toolchain, so they are renewed with it.
