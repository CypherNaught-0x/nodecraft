## 2026-12-23 · A smaller module for the browser, and a budget for it

The `.wasm` was back at 98 % of the 26,214,400 bytes hosts take per file, a day after
[the first round](2026-12-22-web-build-size.md). It is now 22,271,671 bytes, 85 %. Nothing left the
app, everything is still in the one file, and the desktop app is built as before:

| Change | Module, bytes |
|---|---|
| before | 25,713,151 |
| wasm-opt knows that nothing lives in the lowest kilobyte (`--low-memory-unused`) | 25,580,768 |
| the model catalog is packed as JSON, so no TOML parser | 25,310,719 |
| `regex` without its literal searches | 25,190,313 |
| `cargo xtask web-pack` keeps one copy of 365 functions that do the same (0.28 MB) | about 24,910,000 |
| `cargo xtask web-pack` deflates the module's data, 5.26 MB to 2.57 MB | 22,271,671 |

- **The data is compressed as a whole, after wasm-opt.** 5.3 MB of the module was what its memory holds
  before any code runs: texts, tables, fonts, most of it from dependencies, so packing files crate by
  crate can't reach it. A start function inside the module unpacks it into place before the browser
  hands the module to the loader. It is written out by `xtask/src/web_pack/unpacker.rs`, because
  compiled Rust would itself need data that isn't there yet. The page, the loader and the number of
  requests stay the same, so there is no new way for a load to fail. It works in the empty stack and
  clears it afterwards: memory ends up byte for byte the same, which the nightly tests check in Chrome.
- **Separate files were not needed.** Fonts or the catalog in files of their own would each save less
  than this, and need loading, checking, caching and a way to try again.
- **Equal functions are folded by what they call.** Generic code comes out equal for many types.
  wasm-opt merges equal functions, but not those that call themselves or each other, because each calls
  its own copy. The others become a call to the first, so taking a function's address still gives
  different answers for different functions. An instruction the reader doesn't know stops the build
  with a message.
- **Start-up doesn't change measurably.** Creating the module takes 13 to 16 ms instead of 1 to 3 on an
  M-series Mac. `cargo xtask web-boot` took 5.2 to 6.1 s with the packed module and 5.3 to 6.3 s before
  (five runs each, 3 s of which it waits for the page to settle).
- **The canvas isn't noticeably slower.** With 64 cards in headless Chrome, a frame took the app 4.4 ms
  while panning and 4.4 ms while zooming, against 4.35 and 4.2 before: the middle of six runs each,
  whose own medians went from 3.4 to 4.7 ms on a busy machine.
- **The download is smaller with gzip and slightly larger with the strongest brotli**, which packed the
  raw data better than deflate does:

  | | before | now |
  |---|---|---|
  | gzip -9 | 10,394,529 | 10,155,264 |
  | brotli 4 (packed on request) | 9,576,862 | 9,427,195 |
  | brotli 11 (packed ahead) | 7,636,303 | 7,779,728 |
  | the zip we ship | 10,499,361 | 10,250,856 |

- **The module has a budget**: `WASM_BUDGET_BYTES` in `packaging/web/package.sh`, 23,000,000 bytes at
  first, 24,000,000 after [the first features on top](#the-second-budget-24000000-bytes) and
  [25,000,000 now](#the-budget-is-25000000-bytes). Over it packaging warns and the nightly workflow
  fails. The warning at 90 % of the cap stays, but it had been passed without anybody looking. Raise
  the budget in a commit that says what the room went to.
- **`rig-core`'s model list stays.** The first record says we never read it; rig does, when it is told
  nothing about a model. Compressed with the rest it costs a fraction of its 1.1 MB.
- **Tried, and not worth it:**
  - wasm-opt: a second `-Oz` (−28 kB), `--converge` (−29 kB for three times the time), global effects
    (−2 kB), merging similar functions (nothing), other inlining limits (nothing or larger). Outlining
    saves 14 kB.
  - LLVM: inline thresholds of 0 and 25 (+0.2 and +1.5 MB), the IR outliner (nothing), global function
    merging (wasm-bindgen can't read the result), less jump threading (+25 kB).
  - `opt-level = "s"` for everything (+5.4 MB) or for `nodecraft-media` alone (+0.1 MB).
  - Zopfli for the data: larger than what `flate2` makes of it (2.67 instead of 2.58 MB).
  - LZMA for the data: 0.3 MB less, but slower to unpack at every start.
  - Telling wasm-opt that traps never happen: it could then drop checks that stop a bug early.
- **What is next.** The font stack's extra copies (0.6 to 0.7 MB) still wait on craft-libs and egui, as
  the first record explains. If the cap comes close again, the whole module can be stored compressed
  and started by a small one: about 10 MB as a file. That makes start-up depend on a second step, so it
  should wait until it is needed.

### The second budget: 24,000,000 bytes

Seven changes used up the room of the first budget. Each was measured as it was added to the ones before:

| With | Module, bytes | More |
|---|---|---|
| this record | 22,271,671 | |
| solid cards (#1209) | 22,434,506 | 162,835 |
| named versions and backups (#1213) | 22,641,983 | 207,477 |
| the spending breakdown (#1218) | 22,687,770 | 45,787 |
| the bars, the rail and the dock (#1211) | 22,751,447 | 63,677 |
| Tripo's version 3 and publishing a Technique (#1221, #1220) | 22,930,472 | 179,025 |
| many results as one ZIP (#1224) | 23,011,766 | 81,294 |

None of it is a copy or a dependency that could go: `web-pack` folds 380 equal functions, 15 more than
before, and no new crate came in. What was cheap to cut is cut (above). A change of this size costs 45 to
210 kB, about 100 on average, so the new budget has room for about ten more and stays 2.2 MB below the cap.
The warning at 90 % of the cap (23,592,960 bytes) comes about halfway there. It stops nothing; it is
the time to look for the next saving.

### The budget is 25,000,000 bytes

The second budget lasted until 24 December 2026. With #1249 merged the module had 23,686,164 bytes, and
seven changes took the rest. Each was built and measured on top of the ones before:

| With | Module, bytes | More |
|---|---|---|
| the features up to the new look (#1249) | 23,686,164 | |
| more media formats (#1252) | 23,744,719 | 58,555 |
| results in App mode (#1253) | 23,763,072 | 18,353 |
| rows from a spreadsheet (#1255) | 23,873,466 | 110,394 |
| spending limits (#1257) | 23,955,538 | 82,072 |
| going on with chosen variations (#1259) | 23,996,236 | 40,698 |
| small rough edges (#1260) | 23,997,441 | 1,205 |
| steps that wait for storage, and the cards between (#1256) | 24,024,098 | 26,657 |

These are features people asked for, and no crate came in that wasn't there. The last one was looked through
for savings first, function by function. It brought no second copy of anything and no single large piece, and
waiting is left out of the browser app, which has one thread; what remains is spread over planning, prices and
the texts that explain them.

The new budget had room for 975,902 bytes, about twenty changes like these seven or ten as large as the
first ones. What has used some of it since:

| With | Module, bytes | More |
|---|---|---|
| the way to a missing provider, and starting without asking (#1261) | 24,056,895 | 32,797 |
| why a project is read-only (#1263) | 24,060,836 | 3,941 |
| bypassed cards and Run from here (#1258) | 24,116,477 | 55,641 |
| what a job has cost or may still cost (#1264) | 24,224,827 | 108,350 |

#1258 was cut from 100 kB ([how](2026-12-24-bypassed-cards-and-run-from-here.md#size-in-the-browser)). A rebuild
of the same commit can differ by a few bytes.

That leaves 775,173 bytes. The cap stays the limit that counts: hosts take 26,214,400 bytes per file, 1,214,400 more than
the budget. The warning at 90 % of the cap (23,592,960 bytes) now shows on every build. Before the budget
is raised a third time, take the next saving instead ("What is next" above).
