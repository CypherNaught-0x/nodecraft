## 2026-12-22 · Geist for the interface, one definition for desktop and browser

egui's own text fonts have one light weight, so nothing could be a title or a name by weight, and the
desktop and the browser each had their own list of them. The interface now draws with **Geist** and
**Geist Mono**, and with **Inter** for what those lack (Greek, Vietnamese, ⌘ ⌥ ⇧ ⌃ and other signs).
Geist has open shapes that hold up at 12 and 13 points, a weight axis and a monospaced partner drawn
with it. egui's two emoji fonts stay as the last fallback.

- **`fonts.rs` has the one list**, installed with the theme. Native builds embed the files; for the
  browser `build.rs` compresses them, since hosts cap the size of the `.wasm`. Our three files take
  87,053 bytes there, where egui's Ubuntu-Light and Hack took 318,145.
- **Weights are variations, not families.** `type_roles.rs` sets the `wght` axis on egui's two built-in
  families. A named family would panic in any context that hasn't bound it.
- **The files are cut down**, from the official releases Geist 1.10.0 and Inter 4.1 (their sums are in
  `ATTRIBUTION.md`), both under the OFL without reserved names. With fontTools: `instancer` limits
  the variable fonts to `wght` 400–600 (Geist), 400–500 (Geist Mono) and pins Inter at `opsz` 14,
  `wght` 450; Geist's tabular digits (the `tnum` alternates) replace the default ones in the character
  map, so that digits have one width without egui having to ask for a feature; `subset` keeps Basic
  Latin to Latin Extended-A, Cyrillic, punctuation, currency, arrows and a few signs for Geist, and for
  Inter only what Geist lacks out of Greek, Vietnamese and key signs; kerning stays, hinting and other
  layout features go. To take a new release, repeat this and update the sums; the tests in `fonts.rs`
  say which letters and widths must be there.
- **Chinese, Japanese, Korean and Arabic are still missing**, as before: those fonts are megabytes each.
