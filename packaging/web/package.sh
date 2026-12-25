#!/usr/bin/env bash
# Build and package NodeCraft for the browser (preview, #99):
#
#   $DIST/nodecraft-web-<version>.zip   a static site: index.html, the JS loader wasm-bindgen
#                                       generates, the .wasm and the licence files. Serve the
#                                       unzipped folder from any static host (any path).
#
# Usage: packaging/web/package.sh [--skip-build] [--check-budget] [--serve]
#
# Needs: the wasm32-unknown-unknown target, trunk and wasm-bindgen-cli at the version in
# Cargo.lock (trunk runs offline, so it never downloads tools), zip. Optional: wasm-opt
# (binaryen) shrinks the .wasm further; without it the script warns and ships it as built. Last,
# `cargo xtask web-pack` drops functions that are copies of another and compresses the module's
# data, which it unpacks itself when it starts.
# --serve instead runs `trunk serve` on http://127.0.0.1:8080: a debug-profile development
# build (no wasm-opt, no zip) that rebuilds on change; the other options do not apply to it.
#
# Every file must fit the per-file cap of common static hosts (MAX_FILE_BYTES, 25 MiB:
# Cloudflare Pages; GitHub Pages and Netlify allow more). The script fails if one does not, and
# warns from 90% of the cap. The .wasm also has a budget below it (WASM_BUDGET_BYTES), so that
# growth is noticed while there is time to look into it: over it the script warns, and with
# --check-budget it fails (the nightly workflow). packaging/web/package-test.sh checks all three.

set -euo pipefail
# shellcheck source=../env.sh
. "$(dirname "${BASH_SOURCE[0]}")/../env.sh"
HERE="$ROOT/apps/nodecraft-web"
# trunk runs in $HERE, so relative paths (AGENTS.md suggests `target/agent-<name>`) would
# resolve there instead of where the caller meant them.
absolute() { case "$1" in /*) printf '%s' "$1" ;; *) printf '%s/%s' "$PWD" "$1" ;; esac; }
CARGO_TARGET_DIR="$(absolute "$CARGO_TARGET_DIR")"
DIST="$(absolute "$DIST")"
export CARGO_TARGET_DIR DIST
MAX_FILE_BYTES="${MAX_FILE_BYTES:-26214400}"
# What the .wasm may grow to before somebody looks at why, 1,214,400 bytes below the cap above. Raising
# it is fine when the growth is worth it: change it in a commit that says what the room went to. It was
# 24,000,000 until 24 December 2026, when the module had gone from 23,686,164 to 24,024,098 bytes:
#   media formats               +58,555    chosen variations           +40,698
#   App mode results            +18,353    small rough edges            +1,205
#   spreadsheet rows           +110,394    steps that wait for storage,
#   spending limits             +82,072    and cards between           +26,657
# Of the room this gave, these have used some (24,259,176 bytes now):
#   the way to a provider, and starting without asking   +32,797
#   why a project is read-only                            +3,941
#   bypassed cards, Run from here                        +55,641
#   what a job has cost or may still cost               +142,699
WASM_BUDGET_BYTES="${WASM_BUDGET_BYTES:-25000000}"

SKIP_BUILD=0
CHECK_BUDGET=0
SERVE=0
while [ $# -gt 0 ]; do
  case "$1" in
    --skip-build) SKIP_BUILD=1; shift ;;
    --check-budget) CHECK_BUDGET=1; shift ;;
    --serve) SERVE=1; shift ;;
    -h | --help) sed -n '2,23p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

BASENAME="nodecraft-web-$VERSION"
SITE="$CARGO_TARGET_DIR/web-package/$BASENAME"
echo "==> NodeCraft $VERSION for the web"

if [ "$SERVE" = 1 ]; then
  (cd "$HERE" && exec trunk serve --offline --locked --dist "$CARGO_TARGET_DIR/web-serve" --address 127.0.0.1 --port 8080)
  exit 0
fi

# Panic messages name their source file, a thousand of them below cargo's own folders: 80 kB of the
# .wasm, and the home folder of whoever built it. Cut to `<crate>-<version>/src/...`.
short_source_paths() {
  local cargo_home="${CARGO_HOME:-$HOME/.cargo}" dir flags="" word words=()
  # cargo reads this one with a separator that paths can't hold, and then ignores RUSTFLAGS. It
  # passes an empty flag on to rustc, which fails, so spaces around RUSTFLAGS have to go.
  if [ -n "${CARGO_ENCODED_RUSTFLAGS+set}" ]; then
    flags="$CARGO_ENCODED_RUSTFLAGS"
  else
    read -r -d '' -a words <<<"${RUSTFLAGS:-}" || true
    for word in ${words[@]+"${words[@]}"}; do flags="$flags${flags:+$'\037'}$word"; done
  fi
  # Where several match, rustc takes the last.
  for dir in "$cargo_home" "$cargo_home"/registry/src/* "$cargo_home"/git/checkouts/*; do
    if [ -d "$dir" ]; then flags="$flags${flags:+$'\037'}--remap-path-prefix=$dir/="; fi
  done
  export CARGO_ENCODED_RUSTFLAGS="$flags"
}

if [ "$SKIP_BUILD" = 0 ]; then
  rm -rf "$SITE"
  # A relative public URL lets the site live under any path (a project page, a subfolder). The
  # flags are for this build alone: xtask below is built with the caller's.
  (short_source_paths && cd "$HERE" && trunk build --offline --locked --release --dist "$SITE" --public-url ./)
fi
if [ ! -f "$SITE/index.html" ]; then
  echo "error: no build in $SITE (run without --skip-build)" >&2
  exit 1
fi

shopt -s nullglob
wasm=("$SITE"/*.wasm)
shopt -u nullglob
if [ "${#wasm[@]}" -ne 1 ]; then
  echo "error: expected one .wasm in $SITE, found ${#wasm[@]}" >&2
  exit 1
fi
if [ "$SKIP_BUILD" = 1 ]; then
  echo "wasm-opt and web-pack: skipped (--skip-build reuses the already optimised site)"
elif command -v wasm-opt >/dev/null; then
  before="$(wc -c <"${wasm[0]}" | tr -d ' ')"
  # The features rustc enables by default for wasm32, so wasm-opt accepts the module. Nothing lives
  # in the first kilobyte of memory (the stack ends there), so constant offsets fold into loads.
  wasm-opt -Oz --low-memory-unused --enable-bulk-memory --enable-mutable-globals --enable-nontrapping-float-to-int \
    --enable-sign-ext --enable-reference-types --enable-multivalue \
    -o "${wasm[0]}.opt" "${wasm[0]}"
  mv "${wasm[0]}.opt" "${wasm[0]}"
  echo "wasm-opt: $before -> $(wc -c <"${wasm[0]}" | tr -d ' ') bytes"
else
  warn "wasm-opt (binaryen) not found: the .wasm ships unoptimised by it"
fi
if [ "$SKIP_BUILD" = 0 ]; then
  # After wasm-opt, which leaves fewer differences between functions and has to read the data.
  (cd "$ROOT" && cargo xtask web-pack "${wasm[0]}")
fi

copy_docs "$SITE"
# A failed run below must not leave an earlier zip looking like this build's.
ZIP="$DIST/$BASENAME.zip"
rm -f "$ZIP"

wasm_size="$(wc -c <"${wasm[0]}" | tr -d ' ')"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  echo "- Web \`$(basename "${wasm[0]}")\`: $wasm_size bytes, $((wasm_size * 100 / MAX_FILE_BYTES))% of the $MAX_FILE_BYTES-byte per-file host cap (budget: $WASM_BUDGET_BYTES)" >>"$GITHUB_STEP_SUMMARY"
fi

# Every file under the host cap, or the site can't be deployed as is.
too_big=0
while IFS= read -r -d '' f; do
  size="$(wc -c <"$f" | tr -d ' ')"
  if [ "$size" -gt "$MAX_FILE_BYTES" ]; then
    echo "error: ${f#"$SITE"/} is $size bytes, over the $MAX_FILE_BYTES-byte per-file host cap" >&2
    too_big=1
  elif [ "$size" -ge "$((MAX_FILE_BYTES / 10 * 9))" ]; then
    warn "${f#"$SITE"/} is $size bytes, $((size * 100 / MAX_FILE_BYTES))% of the $MAX_FILE_BYTES-byte per-file host cap; shrink it before it stops a release"
  fi
done < <(find "$SITE" -type f -print0)
if [ "$too_big" = 1 ]; then exit 1; fi
if [ "$wasm_size" -gt "$WASM_BUDGET_BYTES" ]; then
  over="$(basename "${wasm[0]}") is $wasm_size bytes, $((wasm_size - WASM_BUDGET_BYTES)) over its budget of $WASM_BUDGET_BYTES ($((MAX_FILE_BYTES - wasm_size)) left to the host cap). See what grew and shrink it (docs/decisions/2026-12-23-smaller-browser-build.md), or raise WASM_BUDGET_BYTES in packaging/web/package.sh and say why"
  if [ "$CHECK_BUDGET" = 1 ]; then
    echo "error: $over" >&2
    exit 1
  fi
  warn "$over"
fi

(cd "$(dirname "$SITE")" && zip -q -r -X "$ZIP" "$BASENAME")
echo "==> $ZIP ($(wc -c <"$ZIP" | tr -d ' ') bytes)"
find "$SITE" -type f -exec wc -c {} + | sort -n
