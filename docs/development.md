# Development

## Prerequisites

- [rustup](https://rustup.rs). [`rust-toolchain.toml`](../rust-toolchain.toml) names the Rust
  version, `rustfmt`, `clippy` and the wasm target, and rustup installs them the first time you run
  `cargo` here. For an editor, add `rustup component add rust-src rust-analyzer`. CI and releases use
  the same file, so a new Rust release can't turn a green tree red. To move to one, change the
  version there and `rust-version` in `Cargo.toml` together, and fix what clippy finds in that change.
- Linux: the usual eframe/wgpu system libraries (X11/Wayland, xkbcommon, Vulkan or GL drivers).
- Optional: [cargo-nextest](https://nexte.st) for faster test runs (`.config/nextest.toml`).

## Build and run

```sh
cargo run -p nodecraft              # the desktop app
cargo run -p nodecraft -- --version
cargo run -p nodecraft-cli -- --help
```

### macOS: keychain prompts on rebuilds

API keys live in the macOS keychain, which trusts an app by its code signature. A `cargo build`
is only ad-hoc signed by the linker, so its signature is the hash of that exact binary. "Always
Allow" therefore trusts one build only, and every rebuild asks again for every key it reads.

To stop the prompts, sign dev builds with a certificate of your own. The keychain then trusts
"this identifier, signed by this certificate", which every rebuild matches.

1. **Create the certificate once.** In Keychain Access, choose Certificate Assistant → Create a
   Certificate…, name it `NodeCraft Dev`, and set Certificate Type to *Code Signing*.
   - It needs no Apple developer account.
   - `security find-identity -p codesigning` lists it. *Not trusted* there is fine: the
     keychain only needs a stable signature.
2. **Sign before running.** [`scripts/macos/dev-sign.sh`](../scripts/macos/dev-sign.sh) signs
   `nodecraft` and `nodecraft-cli` as `io.github.cyphernaught0x.nodecraft[-cli]` and runs
   every other binary unchanged. Make it the Cargo runner in your personal
   `~/.cargo/config.toml`, not the repository's:

   ```toml
   [target.aarch64-apple-darwin]   # x86_64-apple-darwin on Intel Macs
   runner = "/path/to/NodeCraft/scripts/macos/dev-sign.sh"
   ```

   - `cargo run -p nodecraft` and `cargo run -p nodecraft-cli` are now signed on each rebuild,
     which adds about 1–2 s.
   - Tests and other projects aren't affected.
   - A binary you start directly, such as `target/debug/nodecraft --control`, needs signing
     first: `scripts/macos/dev-sign.sh --sign target/debug/nodecraft`.
   - Use another certificate name with `NODECRAFT_DEV_SIGN_IDENTITY`. Without the certificate,
     the script just runs the binary.
3. **Answer "Always Allow" once more** for each key. The next rebuilds don't ask again.

Don't set "Allow all applications to access this item" on the keys instead. Any program running
as you could then read them without asking.

## Installing a dev build

```sh
cargo xtask install-dev                 # build this checkout and install it as "NodeCraft Dev"
cargo xtask install-dev --open          # and start it
cargo xtask install-dev --uninstall
```

This installs your checkout for the current user beside the released app. It needs no admin rights.
Run it again to update. `--debug` builds the dev profile, which builds faster and runs slower.
`--dest <folder>` puts the whole install in a folder of your choice; pass the same `--dest` to
`--uninstall`.

| | Installed as |
|---|---|
| macOS | `~/Applications/NodeCraft Dev.app`, with the command line in `Contents/MacOS/nodecraft-cli` |
| Linux | `~/.local/bin/nodecraft-dev` and `nodecraft-cli-dev`, with a desktop entry and icons in `~/.local/share` |
| Windows | `%LOCALAPPDATA%\Programs\NodeCraft Dev` with `nodecraft-dev.exe` and `nodecraft-cli-dev.exe`, and a Start menu shortcut |

The build is compiled with `NODECRAFT_CHANNEL=dev` (`crates/engine/src/build_info.rs`), which makes it
an app of its own. Its icon is amber with a DEV band, the window and menus say NodeCraft Dev, and
`--version` says `(NodeCraft Dev, <commit>, <date>)`, with `-dirty` after the commit when the checkout
had uncommitted changes. A plain `cargo run` or `cargo build` isn't a dev channel build: it uses the
released app's settings and keys, as before.

**Separate from the released app:**

- Settings, and everything in that folder: libraries, plugins, crash recovery, logs, the control
  channel, and what was spent. **Spending caps are counted apart too**, so set them again in the dev
  build. The folder is `nodecraft-dev` beside the release's `nodecraft`. `NODECRAFT_CONFIG_DIR` has
  the same name and meaning as in every other build. In portable mode (a `portable.txt` beside the
  app) the folder is `config-dev`, where the release has `config`.
- API keys, under the keychain service `io.github.cyphernaught0x.nodecraft.dev`. The release's keys are
  neither read nor copied.
- The built-in MCP server's port: 41118, where the release has 41116.
- The app id: macOS bundle id, Wayland app id and X11 window class. The window's size and place are kept
  in a folder of that name, which `NODECRAFT_CONFIG_DIR` doesn't move (in any build).

**Shared with it:** the locks on open projects, so the two can't write one project at once, and the
clipboard, so cards can be pasted from one to the other.

A dev build never looks for updates and can't install one. `.ncraft` files keep opening in the
release; on macOS the dev build is offered under **Open With**.

The installer replaces or removes only an install of NodeCraft Dev, and refuses to go through a symbolic
link. On macOS and Windows, quit the dev app first. On macOS it signs with the `NodeCraft Dev`
certificate from [the section above](#macos-keychain-prompts-on-rebuilds) when you have one. Without it
the keychain asks again for each key after every install.

An installed folder that holds something the installer didn't put there, such as portable settings in
the Windows one, is neither replaced nor removed until you move that away.

`--uninstall` leaves your settings and keys. To remove them by hand:

| | Settings folder | Keys |
|---|---|---|
| macOS | `~/Library/Application Support/nodecraft-dev` | Keychain Access: search for `nodecraft.dev`, and delete those items |
| Linux | `~/.config/nodecraft-dev` | Passwords and Keys (Seahorse) or KWalletManager: the same service name |
| Windows | `%APPDATA%\nodecraft-dev` | Credential Manager › Windows Credentials: the same service name |

The window's size and place are in `io.github.cyphernaught0x.nodecraft.dev`, in
`~/Library/Application Support`, `~/.local/share` or `%APPDATA%`.

The release's folder and keys are called `io.github.cyphernaught0x.nodecraft`, without `.dev`. Leave
those: that folder also holds the project locks both apps share.

## Test

```sh
cargo xtask ci                       # the full gate: fmt, clippy -D warnings, tests, layers, wasm
cargo xtask ci --quick               # the quick gate, for iterating (below)
cargo test -p nodecraft-ui-egui      # one crate
cargo nextest run --workspace        # parallel across test binaries
node --test scripts/claim/*.test.js  # the claim bot
```

### Quick and full

Run the **full** gate, `cargo xtask ci`, before you open a pull request or push to one. With
cargo-nextest installed its test step runs every test with `cargo nextest run --workspace`, then the
doctests with `cargo test --doc`; without nextest it falls back to `cargo test --workspace`, which
runs the test binaries one at a time and takes several times as long.

While iterating, `cargo xtask ci --quick` runs fmt, clippy and layers as the full gate does, and
then:

- tests only the packages changed since the merge base with `origin/main` (`--base REF` picks
  another), counting committed, staged, unstaged and untracked files, together with every package
  that depends on them (nextest's `rdeps()`; a stray untracked file outside every package therefore
  tests everything). A change outside every package that a build can read
  (`Cargo.toml`, `Cargo.lock`, `.config/`, `assets/`, …) tests everything; one only in `docs/`,
  `.github/`, `scripts/` or a top-level Markdown file tests nothing;
- leaves out the slow tests, the doctests and the wasm check.

Quick needs nextest. It compiles with the same `--workspace` and features as the full gate, so the
two share one build: Cargo resolves features per selection, and `cargo test -p <crate>` rebuilds the
crate's dependencies with a different feature set.

The slow tests are the generated block at the end of `.config/nextest.toml`: every test that took
at least five seconds in a full parallel run. The block also gives them a high nextest
`priority`, so every profile, CI's included, starts them first and the longest test does not finish
last. Regenerate it with `cargo xtask slow-tests [--threshold SECS]` after adding a heavy test or
when the list looks stale; it runs every test once and reads the timings from nextest's JUnit report.
Don't edit the block by hand.

### One integration test binary per crate

Each `tests/*.rs` file is normally its own binary, and each binary statically links the crate and
everything under it: engine's 67 files were 67 links of 40–170 MB each. Crates with more than one
integration test file therefore set `autotests = false` and build them as one binary,
`tests/it.rs`, which pulls each file in as a module with `#[path]`. The files stay where they are,
so a test in `tests/share.rs` is now `share::<test>` in the binary `nodecraft-engine::it`
rather than `<test>` in `nodecraft-engine::share`; run one file's tests with
`cargo nextest run -p nodecraft-engine -E 'binary(it) & test(/^share::/)'` or
`cargo test -p nodecraft-engine --test it share::`.

A test stays its own `[[test]]` when it must: one that docs or scripts run with `--test <name>`
(`panic_hunt`, `catalog_files`, the live provider tests that `docs/providers.md` names) or one that re-runs its own executable
by test name. Add a new file to `tests/it.rs`; `cargo xtask layers` and xtask's tests fail when a
`tests/*.rs` file is in neither, since Cargo would otherwise never build it.

UI behaviour is tested headless with `egui_kittest` (see `crates/ui-egui/src/app.rs`): the tests
drive pointer and key events through the real canvas and check the resulting view and card state.
Work on a thread is done whenever it is done, so a test shows frames until its result is there
(`pictures` and `cards_done` in `app/tests.rs`) before it looks or presses, and new workers ask for
their frame with `crate::wake::wake`, which doesn't disturb a `Harness::run`.

Native file-drop tests live under `app::drop` in `ui-egui`. They use isolated instances of the
same fixed-worker machinery with bounded backend gates, fake monotonic clocks and real temporary
files. On Unix one test drops a real FIFO with no writer, which the non-blocking open refuses
at once; none waits on a hanging one. Run `cargo test -p nodecraft-ui-egui --lib app::drop`.
The ordinary UI tests include persistent Session Open/Save, cancellation, stale delivery, pointer
ownership, captured placement and one-step undo. Acquisition tests cap reported read work and
owned buffer capacity; those counters are not total process RSS or physical device I/O. Windows
and other platforms still need their native CI; local macOS results do not prove them.

Video import metadata (#572) has an opt-in real-tool contract in
`app::drop::tests::imported_video_lengths_reach_timeline_before_any_render`. With absolute
`NODECRAFT_VIDEO_TEST_FFMPEG` and `NODECRAFT_VIDEO_TEST_FFPROBE` paths set, run that test with
`-- --ignored`. It imports generated MP4/WebM/MOV files through real file-drop acquisition and
checks `duration_ms` and `timeline.list` clips' `media_us` before rendering (the issue's older
`video_us` field was generalized to `media_us`). A fragmented MP4 additionally
proves configured ffprobe fills an unknown header duration while missing tools leave it unknown.

Clipboard regression ports also simulate failed file-reference probes, unavailable file
acquisition and worker-start failure; plain egui text must survive each without a pixel read.
The public-safe `render_clipboard922_probe_failure` capture uses an injected probe error and
`NODECRAFT_CLIPBOARD922_CAPTURE` for its output path; it never reads the OS clipboard.

Clipboard regressions use `app::paste_image`, `app::web_clipboard` and `app::drop::web::tests`
filters in `nodecraft-ui-egui`. Fake completions exercise permission refusal, deadlines, late
results and input ownership without reading the developer's clipboard. The ignored
`the_system_clipboard_imports_copied_file_references` test reads real file references: create
public `note.txt` and `picture.png` fixtures, copy both with Finder/Explorer, and set
`NODECRAFT_CLIPBOARD_FIXTURE_ROOT` to their directory. It validates references before import and
checks text/image delivery plus one undo. Preserve and restore clipboard contents around manual
evidence. Actual browser permission and user-gesture behavior requires a served wasm build;
native fake ports alone do not verify that browser behavior.

GitHub CI runs `cargo nextest run --workspace --profile ci` and then `cargo test --doc --workspace`
on Linux, Windows and macOS. The workflow pins nextest and verifies each release archive against
a checked-in SHA-256 before extracting it. When updating nextest, update the version and all three
checksums together from the `.sha256` files published beside the archives on the
[official nextest release](https://github.com/nextest-rs/nextest/releases). `cargo xtask ci` uses
nextest when it is installed and `cargo test` otherwise, so the full local gate does not require it.

A pull request that changes nothing but documentation and repository tooling skips those three legs:
a `rust scope` job classifies the change set and the three `rust (<os>)` legs run on its answer.
`scripts/ci/rust-scope.sh` holds the whitelist and is deliberately the short list — anything unknown
builds — because a change to a file the build reads (a manifest, `clippy.toml`, `.gitattributes`,
anything in `assets/`) can break tests while touching no code. Only a pull request based on `main` may
skip, the classifier CI runs is the copy committed on the base revision, that copy runs before CI runs
anything the pull request wrote and in a scrubbed environment, and a change anywhere in `scripts/ci/`,
`.github/workflows/` or `.github/actions/` forces a full build — together, the four things that stop a
pull request rewriting the whitelist to excuse itself. The legs are three named jobs rather than one
matrix, because a conditional that stops a matrix from expanding publishes an unexpanded job name and
the required checks then never report; they share `.github/actions/rust-leg/action.yml`. The
classifier's own tests, `scripts/ci/rust-scope.test.sh`, run in the scope job *after* the decision is
recorded, and they assert that ordering along with the rest of the wiring. Skipped change sets get a
`docs gate` job instead: `git diff --check` over the same merge base, plus `cargo xtask decisions` —
which the Linux leg also runs, since `cargo xtask layers` does not include it on its own. Pushes to
`main` and manual runs always build everything, and `claim bot tests` is unconditional and fails if its
test files disappear. The reasons, including why this is a job and not `paths-ignore`, are in
[the decision record](decisions/2026-10-18-rust-ci-skips-prose-only-changes.md).

All six checks, the three legs, `claim bot tests`, `rust scope` and `docs gate`, are required on
`main`. The ruleset names them exactly as the workflow does, so renaming a job freezes every open
pull request until the ruleset follows. Pushes to `main` each get their own run, however close
together they land.

Other workflows cover what the legs leave out:

- **Nightly** runs `panic_hunt`, the GPU parity tests on a software Vulkan driver, and the web
  package with its size limit. It then
  [starts that package in headless Chrome](#starting-the-packaged-browser-app) and checks that
  unsaved work is offered back after a crash, which no pull request check does. Run it by hand on a
  branch that touches any of them, the browser app (`apps/nodecraft-web`) or its recovery storage
  (`crates/ui-egui/src/app/web_journal/`).
- **Dependencies** checks `Cargo.lock` against `deny.toml` with
  [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) (advisories, licences, sources), when a
  manifest or the lockfile changes and once a day. Locally: `cargo deny check`. An advisory needs an
  update, or an entry in `deny.toml` that says why it doesn't apply.
- **Packaging lint** checks the scripts in `packaging/`.
- **Performance** collects the [performance workloads](performance.md) once a week.

## Text and this computer's fonts

Text draws with the font it names, then the bundled Lato, then, in the desktop app and the CLI, this
computer's own fonts ([decision](decisions/2026-12-22-text-falls-back-to-system-fonts.md)).
`NODECRAFT_SYSTEM_FONTS=0` leaves the last out, which shows what another computer without them would
draw. Tests never turn them on.

## Image actions on the GPU

The desktop app runs built-in image actions on the GPU and falls back to the CPU reference
([decision](decisions/2026-11-06-image-actions-on-gpu.md)); `NODECRAFT_IMAGE_GPU=0` keeps it on
the CPU. Tests never turn the GPU path on, so their results stay exact. The GPU parity tests are
ignored by default; on Linux without a GPU, a software Vulkan driver (`mesa-vulkan-drivers`,
lavapipe) runs them:

```sh
cargo test -p nodecraft-engine --lib image_gpu -- --ignored --nocapture
cargo test -p nodecraft-gpu -- --ignored
```

## Benchmarks

For the bounded release collect/compare matrix, baseline policy, CI artifacts and precise timing
boundaries, see [performance regression measurements](performance.md). `cargo xtask perf help`
prints the tooling entry points. The older manual workloads below remain available.

- `cargo test -p nodecraft-ui-egui --release perf -- --ignored --nocapture`: canvas frame time over
  200- and 1,000-node graphs (see `docs/ui-design.md`, "Level of detail and performance"). The
  ignored `app::tests::perf281_visual_current` render capture is opt-in: with
  `NODECRAFT_PERF281_RENDER_ROOT` unset it prints why it skipped and the run still passes, and with
  it set to a directory it cannot capture into the run fails loudly.
- `cargo test -p nodecraft-ui-egui --release perf::sheet163 -- --ignored --nocapture`: a Batch
  Generate sheet at its 1,000-row limit, every row with a result: the table and the review grid
  scrolling, and the table's frame after an edit, at 1 and 2 pixels per point, on the same frame
  loop with the performance recorder on (its p50/p95/p99 and over-budget count are printed). CPU
  side only, like the canvas workload; it is not part of the `cargo xtask perf` matrix.

## Performance capture

The app can time itself on demand (#151). Nothing is recorded until a capture starts, nothing
leaves the machine, and the report holds only numbers, metric names and build and platform
labels, never document contents or paths.

1. Start the app with the project and window size you want to measure, and wait for it to
   settle.
2. Run **Start performance capture** from the quick-add palette (double-click empty canvas,
   type "perf"), or call `perf.start` from the CLI, MCP or the control channel.
3. Optionally run **Clear performance capture** after warming up: every sample since the last
   clear counts.
4. Do the work being measured (pan, zoom, edit, undo, save).
5. Read the report with `perf.report`. From the palette, **Performance report** copies it to the
   clipboard. Stop with **Stop performance capture**. The headless CLI session (`control`, `mcp`)
   records too.

The report (`schema: "nodecraft.perf/3"`) gives, per metric, p50/p95/p99/max in microseconds,
the samples kept (the latest 4,096), recorded/invalid counts and an explicit availability reason.
Metrics:

- `frame_prepare`: shell CPU preparation, including workload collection;
- `frame_interval`: time between frame starts;
- `dispatch`: successful commands, including handlers and durable I/O;
- `graph_stage` and `graph_stage_refused`: successful and refused `Changeset::stage_certified` calls,
  respectively, including draft cloning, applying changes, validation, inverse construction and
  the inverse-certification probe;
- `undo`, `redo`, `load` and `save`: overlapping classifications of successful dispatch;
- `presentation`: presented-frame intervals, only from a host that names a
  `presentation_source`. The desktop's `--perf-run` names `vsync_frame_pump`: every frame asks
  for the next at once and presenting waits for vsync, so the time between two pumped frames is
  a presented interval. Its `dropped_frames` sums whole 60 Hz frames missed past 25 ms and
  `longest_drop` is the longest such run. Otherwise (normal use, the CLI, wasm) it has zero
  samples, null percentiles and `presentation_timestamps_not_available`.

Stage samples exclude handler work, subsequent actual-redo and replay/history/asset admission, durable append and final
publication. Successful staging followed by a later refusal still counts as executed staging;
preview/availability checks and nonmutating effects do not. Refusals are not mixed with successful
stage or dispatch latencies. These are overlapping boundaries, not additive phases.

The frame metrics count samples over 16,667 µs preparation and 1.5 times that between starts.
The app redraws on input: intervals over 250 ms are filtered as idle. These are interval-gap
heuristics, not observed dropped/presented frames. CPU preparation cannot prove 60 fps; the
pumped `presentation` metric can.

To time presented frames in a real window, run the desktop app in release mode:

```sh
cargo run -p nodecraft --release -- --perf-run perf-run.json
```

It opens generated 200- and 1,000-node graphs, settles each for 30 frames, then times 600 pumped
frames of steady panning (zoom 0.2) and of a zoom sweep (0.1 to about 1.0 and back), writes one
report per workload (`schema: "nodecraft.perf-run/1"`) and quits. Leave the window on screen and
uncovered: a hidden window may not be presented at all.

`workload` is the paint snapshot's visible/total nodes and edges, before later frame intents.
`visible_edges` uses the submitted cubic's adaptive flattening tolerance, actual painter clip,
and widest selected stroke/halo. The open-stroke envelope includes joins and antialiasing; it is
conservative near clip corners, not pixel-exact or an occlusion test. Both cards can be offscreen
while their curve crosses the clip. Neither endpoints nor the control hull alone decide visibility.
Invalid geometry/options gives `visible_edges: null` and a static `visibility_unavailable` reason,
not a plausible zero. Capturing adds a streaming flatten pass proportional to renderer work with
constant local geometry state; it allocates no per-edge point buffer or second tessellated mesh.
Disabled capture bypasses that pass. Rendering remains unchanged.

`environment` adds CPU count and the host's renderer label. Without a CPU clock (currently wasm),
CPU metrics are unsupported; previously retained samples can survive a subsequently failed clock.
Reports contain no document data and are never uploaded. Timing buffers stay bounded; this is not
a global memory/RSS guarantee.

The ignored `recorder_push_microbenchmark_on_and_off` measures only bounded recorder pushes,
excluding clock callbacks, dispatch and workload collection. It is not end-to-end capture cost.
For complete collection overhead, run the three bounded native paired benchmark tests once:

```sh
cargo test -p nodecraft-engine -p nodecraft-ui-egui --lib perf371_ -- --ignored --nocapture
```

They retain ordered off/on/on/off observations, include clock callbacks and all capture work,
and use fixed public fixtures with warmup excluded. UI timings cover actual show and equivalent
CPU tessellation on both sides, including adaptive visibility collection; no GPU, presentation,
window or assistive-technology-free production speed is inferred. Output includes workload,
callback/curve counts, build/platform and elapsed totals; no flaky timing threshold runs in CI.
Results depend on the machine, build and sampling order. Report the actual run and provenance
rather than reusing an old recorder-only nanosecond estimate.

## xtask

| Command | Does |
|---|---|
| `cargo xtask layers` | print the crate → layer table and fail on layering violations |
| `cargo xtask wasm` | `cargo check --target wasm32-unknown-unknown` for every layered crate and the `nodecraft-web` app |
| `cargo xtask browser` | the browser tests (#1038), compiled to wasm32 and run in headless Chrome by `wasm-bindgen-test-runner`; needs `cargo install wasm-bindgen-cli --version <Cargo.lock's wasm-bindgen> --locked` and a `chromedriver` matching the installed Chrome (on `PATH`, or `CHROMEDRIVER`). CI's Linux leg runs it |
| `cargo xtask web-boot [SITE] [--shots DIR]` | start the packaged browser app in headless Chrome and fail if it doesn't come up ([below](#starting-the-packaged-browser-app)); needs Chrome, no WebDriver. The nightly and release workflows run it |
| `cargo xtask web-pack FILE.wasm` | shrink a finished WebAssembly module after wasm-opt: keep one copy of functions that do the same, and compress the data section, which the module then unpacks itself when it starts; `packaging/web/package.sh` does this to the browser app ([why](decisions/2026-12-23-smaller-browser-build.md)) |
| `cargo xtask catalog-check` | validate `assets/catalog/*.toml` and that each file is built in (`docs/catalog.md`), and warn about prices last checked more than 90 days ago; also part of `cargo test` |
| `cargo xtask decisions` | check `docs/decisions/`: dated record files with matching headings, and no entries in `docs/decisions.md`; also part of the `layers` step of `ci` |
| `cargo xtask ci` | all of the above plus fmt, clippy and tests; stops at the first failure |
| `cargo xtask ci --quick [--base REF]` | fmt, clippy, layers and the changed packages' tests without the slow ones ([Quick and full](#quick-and-full)) |
| `cargo xtask slow-tests [--threshold SECS]` | time every test and regenerate the slow-test block of `.config/nextest.toml` |
| `cargo xtask install-dev [--debug] [--open] [--dest DIR]` | build this checkout as NodeCraft Dev and install it beside the released app; `--uninstall` removes it ([Installing a dev build](#installing-a-dev-build)) |
| `cargo xtask version [set X.Y.Z]` | print or set the workspace version (Cargo.toml + Cargo.lock) |
| `cargo xtask shared -- <cargo args>` | run a supported Cargo command in the shared build directory, or remove the owned cache with `shared --clean` ([Sharing one build directory](#sharing-one-build-directory)) |

`xtask` resolves the invoking workspace at runtime with Cargo's
[`locate-project --workspace`](https://doc.rust-lang.org/cargo/commands/cargo-locate-project.html),
including invocation from nested member directories. It validates workspace metadata with
`--locked --offline` and requires the `xtask` workspace member at `xtask/Cargo.toml` before
running a task. This read-only metadata preflight does not create or refresh a lockfile;
subsequent explicit tasks retain their normal Cargo lockfile behavior. The selected canonical root is printed to stderr as `xtask workspace: …`; `version` stdout remains
parseable. All child checks and version lockfile updates use that same validated root.

Neither compiled-in nor runtime `CARGO_MANIFEST_DIR` selects a checkout: Cargo documents it as
[package compilation/execution metadata](https://doc.rust-lang.org/cargo/reference/environment-variables.html),
which may refer to the binary's original package when a target cache is shared. A built xtask
can therefore be reused from another compatible workspace without checking or modifying the old
one. Invoke from inside the intended workspace (`cd` there first); invoking its binary from an
unrelated/outside directory fails instead of falling back. Selecting a workspace with an outer
`cargo --manifest-path` while remaining outside it is not an xtask root override.

## Sharing one build directory

Every worktree's own `target/` costs about 15 GB, and most of that is the same third-party
dependencies in every checkout. When several worktrees build on one machine and disk is short, set
`NODECRAFT_SHARED_TARGET` to one absolute, dedicated directory with an existing parent. Keep it
outside Git checkouts, and start with a new or empty directory. Use the same directory only from
worktrees with the updated shared-cache protocol. Earlier caches lack the ownership marker, so
choose a fresh path when moving from the original #1033 implementation. The path must be valid
UTF-8 and omit braces reserved for Cargo directory templates.

```sh
mkdir -p "$HOME/.cache"
export NODECRAFT_SHARED_TARGET="$HOME/.cache/nodecraft-target"
export CARGO_INCREMENTAL=0
cargo xtask ci --quick                                   # also ci, wasm, catalog-check, slow-tests
cargo xtask shared -- test -p nodecraft-engine --test panic_hunt -- --ignored
cargo xtask shared -- run -p nodecraft                   # holds the lock while the app runs
cargo xtask shared --clean                               # remove the owned cache
```

Reserve `CARGO_TARGET_DIR`, `CARGO_BUILD_TARGET_DIR`, `CARGO_BUILD_BUILD_DIR` and the corresponding
Cargo config for isolated builds. Cargo builds the outer xtask before xtask can take the lock.
Each worktree's own `target/` then holds only xtask, about 200 MB. Run `perf collect` outside a
shared command so it uses an isolated target.

`shared --` accepts explicit workspace commands such as `build`, `check`, `test`, `run`, `bench`
and `doc`, along with `fmt`, `clippy` and `nextest`. xtask invokes those three extensions directly.
Aliases, arbitrary extensions, `clean` and arguments that override the workspace, build or target
directory are refused. Select a toolchain on the outer Cargo command.

To keep the app running without holding the lock, copy the binary out first:
`cargo xtask shared -- build -p nodecraft`, then copy
`$NODECRAFT_SHARED_TARGET/debug/nodecraft` somewhere of your own. Running it in place lets another
checkout relink it underneath, and on Windows a running `.exe` makes other checkouts' builds fail.

What xtask does with the directory:

- **One build at a time.** xtask holds a permanent sibling lock for the whole command. That
  reservation also prevents a second shared cache from being placed below the first. xtask passes
  the shared paths to the intended Cargo command without exporting them to its descendants.
  A nested `cargo xtask` launcher and the commands it starts use an isolated workspace target.
  Start explicit `shared` commands from outside a managed build.
- **Cleanup and recovery.** `shared --clean` waits for the lock and removes the owned directory.
  Leave the sibling `*.nodecraft-shared.lock` file in place so waiting worktrees keep using the
  same reservation. Interrupted wrappers, signaled Cargo children and failed waits leave
  `.nodecraft-build-active` behind. On Windows, any failed Cargo exit leaves the marker because
  external termination can report the same status as an ordinary failure. Both reuse and
  cleanup refuse a marked cache. Confirm that any Cargo, compiler and build-script processes
  from that build have stopped. Then remove the marker from the owned cache and run
  `cargo xtask shared --clean` to rebuild from an empty cache.
- **Never another checkout's code.** Cargo names a workspace crate's artifacts the same in every
  checkout and judges freshness by file times, so a plain shared `CARGO_TARGET_DIR` can link
  another checkout's code without rebuilding. The directory records the checkout that built last.
  When a different checkout takes it, xtask deletes the workspace crates' fingerprints and
  incremental state in every profile and target, and nothing else. Cargo then rebuilds the NodeCraft
  crates in place and reuses every third-party dependency.
- **Never bypass it.** A plain cargo command whose target dir is the shared directory skips both the
  lock and the invalidation.
- **The cost.** Switching checkouts rebuilds the workspace crates, and builds queue rather than run
  in parallel. Consecutive builds from one checkout are incremental as usual. Feature sets and
  profiles still each keep their own copy of what they link, so keep building through
  `cargo xtask ci`, and use `shared --clean` when the directory grows.

The safety policy is recorded in
[`decisions/2026-11-04-shared-cache-safety.md`](decisions/2026-11-04-shared-cache-safety.md).

## Build provenance

Set `NODECRAFT_BUILD_SHA` and `NODECRAFT_BUILD_DATE` at build time to stamp `--version` and the
About box; the packaging scripts do this (`packaging/env.sh`). Without them a build reports
`(dev build)`.

`NODECRAFT_CHANNEL` picks the channel at build time: `dev` for
[`install-dev`](#installing-a-dev-build), and unset or `release` for everything else. Any other value
fails the build, and the packaging scripts refuse `dev`.


## Optional video service

See [media-video.md](media-video.md) for explicit installed-tool configuration, a real roundtrip
consumer, protocol tests and native fixture checks. `cargo test -p nodecraft-media --features video`
requires no FFmpeg installation; actual codec tests are explicit and never download tools.

Native `nodecraft-exec` tests use the pinned `allocation-counter` dev-dependency to measure
allocation-free metadata finalization. Its allocator applies to the entire exec test binary, including
unrelated tests, so coordinate any additional test allocator instrumentation. Production and wasm
allocators are unchanged.

### Checking stale canvas results

Double-click empty canvas space, search for **List stale results**, and choose it to run the
existing `canvas.stale` command for that canvas. The notice at the bottom shows the last explicit
check, its stale-result count and the number of checked results whose inputs could not be hashed.
A diagnostic distinguishes the checked result from its failing input node. Only results with
recorded hashes are hash-checked; downstream staleness can propagate, and unrecorded results are
not verified fresh. Changing the document, canvas or session clears the display. View changes
and Save can retain the historical check; rerun it after changing external configuration.

## Physical storage validation

Ordinary tests run only small same-path calibration:

```sh
cargo test -p nodecraft-engine --test physical_zip64147 physical_zip64_session_small_calibration -- --nocapture
cargo test -p nodecraft-format --lib physical_zip64_atomic_small_calibration -- --nocapture
```

The two ignored large tests each physically write/verify `u32::MAX + 2` asset bytes, without a
sparse file, reflink or giant buffer. They are manual resource-intensive proof, not ordinary CI.
Before running, review the exact frozen harness and simultaneous extent/reader/debt inventory,
obtain separate resource approval, refresh free space on the selected volume, and run these
commands sequentially in a dedicated existing parent directory. Each owned fixture is removed
before its test returns. The engine test must finish and clean up before the atomic test starts.

```sh
NODECRAFT_PHYSICAL147=1 NODECRAFT_PHYSICAL147_ROOT=/chosen/existing/parent CARGO_INCREMENTAL=0 cargo test -p nodecraft-engine --test physical_zip64147 physical_zip64_session_large -- --ignored --exact --nocapture
NODECRAFT_PHYSICAL147=1 NODECRAFT_PHYSICAL147_ROOT=/chosen/existing/parent CARGO_INCREMENTAL=0 cargo test -p nodecraft-format --lib storage::native::physical147::physical_zip64_atomic_large -- --ignored --exact --nocapture
```

Retain full logs, exact source/toolchain/binary provenance, successful write counters and per-phase
extent inventories. Source reads, logical reservations and allocated filesystem blocks are
separate measures. On 2026-10-18 both large commands passed sequentially on native macOS with
4,294,967,297-byte assets; the atomic fault followed 4,294,967,296 successfully forwarded file-write
bytes, above u32::MAX. Small calibration does not establish those results. The accepted physical
run does not replace final CI or later source-composition checks; future runs still need their
own resource review. See [storage.md](storage.md) for measured values and platform/RSS/device-write
limitations.

### Recovery safety checks

Desktop recovery retains every unselected copy, including divergent snapshots with the same
project id and path. A recovered copy is retired only after an actual save of its still-current
document lineage. Opening another file does not count as saving it. If the recorded last save
cannot be opened, the selected copy remains and the notice names it. At 99 occupied canonical
slots startup refuses before replacing the live journal; do not remove unknown copies automatically.

The recovery kittests cover real native journals, streamed assets above the classic byte cap,
programmatic Open/Recover between frames, failed publication, and modal navigation ownership.
The ignored `render_recovery_safety450_evidence` test records public-safe warning and failed-open
frames when `NODECRAFT_REVIEW_EVIDENCE` names an output folder and
`NODECRAFT_450_EXPECT_RETAINED=1`. Captures are local evidence and must not be committed.

## Desktop project files

Use **File** for New project, Open, Save, Save As and recent projects, or Cmd/Ctrl+N, Cmd/Ctrl+O,
Cmd/Ctrl+S and Cmd/Ctrl+Shift+S. The same four actions are in the quick-add palette. An untitled or read-only
project uses Save As. A project that can only be read says why when it opens, and in the project bar and its
menu for as long as it is so. Cancelling a picker changes nothing. Opening or starting a project over unsaved work asks whether
to Save, Discard or Cancel; a failed or cancelled Save keeps the current project open. Finish or
discard uncommitted card-field drafts before file actions.

When project storage cannot start, the startup notice and File actions retain the same reason.
A second desktop window that cannot acquire the shared recovery journal opens in memory only;
its File menu offers **Focus the other window**. This asks the owner to come forward so its File
menu can be used; it never transfers the unsaved document. If the window manager refuses focus,
use the system window switcher. Older owners without the focus endpoint must also be switched to
manually. An unreadable startup project instead leaves a new project with working storage and an
Open action to choose another file. A deliberately closed recovery session asks for a window
restart before reopening the saved project.

The desktop owner endpoint reuses the authenticated local control transport in an owner-only
folder beside recovery. It accepts only the empty `file.focus_owner` command, has no general
control or file authority, and removes its token on drop. Focus requests run on a worker with at
most one outstanding request per window. A failed request leaves both documents untouched.

Recent projects are kept in local settings (16 entries); missing files report an error and can be
removed individually or cleared. File picks and recents still pass native storage admission; there
is no small-file buffering path in the UI. Programmatic file commands always require locations
and never open dialogs.

In the browser (#118), Open, Save and Save As use the File System Access pickers where the
browser has them (Chromium-based browsers), and save back to the picked file. Elsewhere, Open
uses a file field and every save is a download. The session's storage holds only the picked
file's bytes for one `file.open`, and the saved bytes until the browser writes them. Locations
are `<n>/<file name>` keys that are unique per pick. Leaving the page with unsaved work, or with
a save the browser failed to write, asks first. Projects over 64 MiB are refused before they are
read. `app/web_files/tests.rs` drives the flow through a fake browser port.

Unsaved work is also kept for recovery (#717). Each tab writes the session's recovery checkpoint
and journal to its own slot in the site's IndexedDB, and holds a Web Lock on that slot while it is
open. On load, the newest slot no open tab holds is offered back, as the desktop offers its
recovery file. A full quota is said once, and frames then wait for the next checkpoint
(`app/web_journal.rs`). `app/web_journal/tests.rs` drives reloads, other tabs, quota failures and
damaged slots over a fake shelf.

Recovery payloads share a 256 MiB retention budget across tabs (#726). Cleanup removes the oldest
unlocked copies first and reports how many were removed. Open tabs and a copy offered or kept
by this page are protected, even if their combined work exceeds the budget. Clean checkpoint-only
slots and orphan frames outside the eight-slot offer window are also cleaned up at load.
Pruning and new journal writes commit together; failed batches keep the previous copies. An
independent five-minute inventory refresh catches other tabs growing and closing, even while idle.
See [the budget decision](decisions/2026-10-22-browser-recovery-budget.md) for inventory bounds
and the behavior of concurrently growing tabs.

Runs work in the browser too (#118), through the same run host as the desktop. Its tasks run on
the page's queue, its sleeps are `setTimeout`s and its clock is `performance.now()`
(`app/runs/browser.rs`). Adapters are built at once from the keys in the page's storage, and are
handed over on the next frame as the desktop's keychain thread hands them over; the
`with_inline_maker` kittest covers that path natively. Providers are called directly from the
page, so only providers that accept cross-origin requests work. Anthropic is sent its
`anthropic-dangerous-direct-browser-access` header, and a request the browser blocks says the
provider may not accept requests from web pages. The browser's Providers panel saves ComfyUI and
LiteLLM server addresses per origin (#721), separately from keys. The servers must allow the
page's origin in their CORS settings; an HTTPS page may also block an HTTP server. Save creates
and persists the ComfyUI installation salt, and a failed save preserves the prior configuration.
`providers.settings_get` and `providers.settings_set` expose the same settings to commands.
`options.refresh` polls an owned future on the page and installs its result on a later frame;
an endpoint change drops a pending old-server reply and clears its cached lists/adapters. Native
kittests cover that async hand-over and per-origin persistence. Video tools and the run journal
still require the desktop.

Kittests inject picker futures and exercise actual native temporary-file persistence. They verify
UI routing and lifecycle/refusal behavior; they do not prove OS dialog operation on every platform.

## Browser tests

`cargo xtask browser` runs the tests that need a real browser, today the example plugin import
through the browser's session-only store (`crates/engine/tests/browser_plugins_wasm.rs`, which
compiles the native `browser_plugins866.rs` tests for wasm32 under `wasm-bindgen-test`). It
checks that `wasm-bindgen-test-runner` is Cargo.lock's wasm-bindgen version first. It also fails when fewer tests ran than the target holds, so tests that stopped
compiling in can't pass unseen. Without a matching `chromedriver`, run the runner by hand with
`NO_HEADLESS=1` on the test's `.wasm` (`wasm32-unknown-unknown/debug/deps/browser_plugins_wasm-*.wasm`
under the target directory, built by
`cargo test -p nodecraft-engine --target wasm32-unknown-unknown --test browser_plugins_wasm --no-run`)
and open the address it prints in any browser: the page shows each test's result.

### Starting the packaged browser app

A browser build that compiles can still panic at start or draw nothing, and there no guard catches a
panic. So after `packaging/web/package.sh`:

```sh
cargo xtask web-boot                          # the site package.sh just built
cargo xtask web-boot path/to/site --shots out # another one, keeping pictures of each step
```

It serves the site from this machine and opens it in headless Chrome with a throwaway profile. The
check fails when the page doesn't finish loading, says the app stopped, stays blank, or puts an error
in its console. Then it adds a card with the pointer and the keyboard, waits until the edit is in
IndexedDB, kills the tab's process and loads the page again: the app has to offer the work back.

Chrome is found where it is normally installed, or through `CHROME`. It draws WebGL in software and
resolves no host name, so the check does the same on every machine and reaches no provider. A console
*error* is a failure, so log what a person can go on working with as a warning.

`cargo test -p xtask --bin xtask web_ -- --ignored` tries the check on small pages that fail in
each of these ways, and has the browser run small modules that `web-pack` packed.
