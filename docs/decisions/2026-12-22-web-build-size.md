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
| the model catalog and templates compressed too, cargo's folders cut out of panic messages | 24,877,871 |

The packaged site's module is 94.9 % of the cap; before the last row it was 97.6 % (25,594,054
bytes). Compressing inside the module doesn't shorten the download, which stays at 10.2 MB with gzip:
only leaving something out does.

Since then the interface's own fonts, icons and controls, recipes in images and the ComfyUI features
came in: 25,666,648 bytes on 23 December, 97.9 % of the cap, with 547,752 bytes left.

- **egui's fonts and Lato are packed by a build script** (`crates/ui-egui/build.rs`,
  `crates/actions/build.rs`) for wasm only and unpacked at startup or on first use. Hosts cap the
  file as stored, not as transferred, so compressing 2 MB inside it counts. Native builds embed them
  as before. The interface has its own text fonts since
  [Geist for the interface](2026-12-22-geist-for-the-interface.md), which take less room than egui's.
- **`skrifa` follows the version the PDF renderer uses**, and `harfrust` reads the font with its own
  copy of the parser.
- **The model catalog and the templates are packed the same way** (`crates/catalog/build.rs`,
  `crates/engine/build.rs`), on every platform, so that native tests compare the copies with the
  originals.
- **What is in it.** By crate, before wasm-opt, of 22.6 MB of code (names are in the `.wasm` cargo
  leaves in `target/`; generic code is counted for the first crate in its name):

  | | MB | share |
  |---|---|---|
  | NodeCraft's own crates | 10.1 | 45 % |
  | fonts and 2D raster (`skrifa`, `read-fonts`, `harfrust`, `vello_*`, `kurbo`, …) | 2.7 | 12 % |
  | reading and writing PDF, without its fonts and raster | 1.6 | 7 % |

- **Every copy of the font stack is linked**: three of `skrifa`, four of `read-fonts`, two each of
  `harfrust` and `vello_cpu`. The extra ones are 1.5 MB before wasm-opt. None can go from here:
  - 0.7 MB is craft-libs': its krilla is on `skrifa` 0.42 and its hayro on `vello_cpu` 0.0.8. Its
    `main` was still on both on 22 December, so a newer pin alone doesn't help. `subsetter` 0.2.6,
    the latest, which krilla uses, asks for `skrifa` 0.42 too. Moving all three to the workspace's
    versions is one change there and a pin bump here.
  - 0.7 MB is epaint 0.36's `skrifa` 0.44 and `harfrust` 0.12. They go with an egui update: epaint
    0.38 is on `skrifa` 0.49, so the copies meet only if craft-libs moves to that version as well.
  - `harfrust` went from `read-fonts` 0.43 to 0.45, so no release shares `skrifa` 0.47's 0.44. The
    fourth copy is 40 kB.
- **PDF stays in the browser.** With its own copies of the font stack it is 2.3 MB of code, a tenth. It
  doesn't dominate, and without it documents and deck export would stop working there.
- **Extra wasm-opt passes don't pay**: converging, `-O3` first, type refinement and merging similar
  functions each change less than 0.2 %.
- **`+simd128` was not used**: it drops browsers the app runs in today.
- **The next step is upstream.** `rig-core` embeds a 1.1 MB model list we never read, with no
  feature to leave it out. The font stack above comes second.
- **The size is watched**: the nightly workflow builds the package, the script warns from 90 % of the
  cap, and a failed web build no longer stops the desktop release
  ([release gates](2026-12-22-release-gates.md)).
