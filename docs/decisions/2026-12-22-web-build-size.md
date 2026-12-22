## 2026-12-22 · Keeping the browser build under the host cap

The `.wasm` had grown from 8.6 MB to 28,529,872 bytes after wasm-opt, over the 26,214,400 bytes
(25 MiB) `packaging/web/package.sh` allows per file, so the next release would have failed. Nothing
was taken out of the app to get back under it:

| Change | After wasm-opt |
|---|---|
| before | 28,529,872 |
| dependencies at `opt-level = "z"`; the browser logger's unused levels and `tracing` compiled out | 28,233,295 |
| pixel crates back at `"s"`: their small generic functions shrink only once inlined | 26,871,398 |
| fonts compressed in the module, one `skrifa` copy less, egui at `"z"` too | 25,583,436 |

The packaged site's module is 25,593,835 bytes, 97 % of the cap.

- **egui's fonts and Lato are packed by a build script** (`crates/ui-egui/build.rs`,
  `crates/actions/build.rs`) for wasm only and unpacked at startup or on first use. Hosts cap the
  file as stored, not as transferred, so compressing 2 MB inside it counts. Native builds embed them
  as before. A test compares the browser's font list with egui's own.
- **`skrifa` follows the version the PDF renderer uses**, and `harfrust` reads the font with its own
  copy of the parser. Four versions of the font stack are in the tree; the others are pinned by
  epaint, krilla and hayro.
- **Extra wasm-opt passes don't pay**: converging, `-O3` first, type refinement and merging similar
  functions each change less than 0.2 %.
- **`+simd128` was not used**: it drops browsers the app runs in today.
- **The next step is upstream.** `rig-core` embeds a 1.1 MB model list we never read, with no
  feature to leave it out. After that, the templates and the model catalog (0.7 MB of text) could be
  packed like the fonts.
- **The size is watched**: the nightly workflow builds the package, the script warns from 90 % of the
  cap, and a failed web build no longer stops the desktop release
  ([release gates](2026-12-22-release-gates.md)).
