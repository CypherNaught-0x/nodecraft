#!/usr/bin/env bash
# Checks packaging/web/package.sh in a temporary folder: its size limits on a stand-in site, the
# compiler flags it hands to a stand-in trunk, and that it packs the module's data after wasm-opt.
# Builds nothing (CI: .github/workflows/packaging-lint.yml).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

export CARGO_TARGET_DIR="$TMP/target" DIST="$TMP/dist" NODECRAFT_VERSION=0.0.1 GITHUB_STEP_SUMMARY="$TMP/summary"
export MAX_FILE_BYTES=100000 WASM_BUDGET_BYTES=50000
# The messages below are the ones people read outside Actions too.
unset GITHUB_ACTIONS
SITE="$CARGO_TARGET_DIR/web-package/nodecraft-web-0.0.1"
ZIP="$DIST/nodecraft-web-0.0.1.zip"
mkdir -p "$SITE"
echo '<!doctype html>' >"$SITE/index.html"

# try <wasm bytes> [option...]: package a site with a .wasm of that size; sets `out` and `status`.
try() {
  head -c "$1" /dev/zero >"$SITE/app_bg.wasm"
  shift
  status=0
  out="$("$HERE/package.sh" --skip-build "$@" 2>&1)" || status=$?
}

try 1000
[ "$status" = 0 ] || fail "a small site was refused: $out"
[ -f "$ZIP" ] || fail "no zip for a small site"
case "$out" in *warning:*) fail "a small site warned: $out" ;; esac
grep -q 'app_bg.wasm.*1000 bytes' "$GITHUB_STEP_SUMMARY" || fail "the size is not in the step summary"

try 50000 --check-budget
[ "$status" = 0 ] || fail "a module within its budget was refused: $out"
case "$out" in *warning:*) fail "a module within its budget warned: $out" ;; esac

try 50001
[ "$status" = 0 ] || fail "a module over its budget stopped a package nobody checks: $out"
[ -f "$ZIP" ] || fail "no zip for a module over its budget"
case "$out" in *"warning: app_bg.wasm is 50001 bytes, 1 over its budget of 50000 (49999 left"*"raise WASM_BUDGET_BYTES"*) ;; *) fail "no warning over the budget: $out" ;; esac

try 50001 --check-budget
[ "$status" = 1 ] || fail "a module over its budget passed the check (exit $status): $out"
case "$out" in *"error: app_bg.wasm is 50001 bytes, 1 over its budget of 50000"*) ;; *) fail "no error over the budget: $out" ;; esac

try 95000
[ "$status" = 0 ] || fail "a site under the limit was refused: $out"
case "$out" in *"warning: app_bg.wasm is 95000 bytes, 95% of"*) ;; *) fail "no warning at 95% of the limit: $out" ;; esac

try 100001
[ "$status" = 1 ] || fail "an oversized file passed (exit $status): $out"
[ ! -f "$ZIP" ] || fail "an oversized site left a zip behind"
echo "web package size limits ok"

# What the build would get. The stand-ins come first in PATH, so no real build runs.
mkdir -p "$TMP/bin" "$TMP/cargo/registry/src/index"
cat >"$TMP/bin/trunk" <<'EOF'
#!/usr/bin/env bash
printf '%s' "$CARGO_ENCODED_RUSTFLAGS" | tr '\037' '\n' >"$TRUNK_FLAGS"
while [ "$1" != --dist ]; do shift; done
mkdir -p "$2"
echo '<!doctype html>' >"$2/index.html"
head -c 1000 /dev/zero >"$2/app_bg.wasm"
EOF
cat >"$TMP/bin/wasm-opt" <<'EOF'
#!/usr/bin/env bash
while [ "$1" != -o ]; do shift; done
cp "$3" "$2"
printf optimised >>"$2"
EOF
# `cargo xtask web-pack <file.wasm>`; it notes the flags it would be built with.
cat >"$TMP/bin/cargo" <<'EOF'
#!/usr/bin/env bash
if [ "$1 $2 $#" != "xtask web-pack 3" ] || [ ! -f "$3" ]; then
  echo "unexpected: cargo $*" >&2
  exit 1
fi
printf '%s' "${CARGO_ENCODED_RUSTFLAGS-none}" >"$TRUNK_FLAGS.xtask"
printf packed >>"$3"
EOF
chmod +x "$TMP/bin/trunk" "$TMP/bin/wasm-opt" "$TMP/bin/cargo"
export PATH="$TMP/bin:$PATH" CARGO_HOME="$TMP/cargo" TRUNK_FLAGS="$TMP/flags"
REMAPS="--remap-path-prefix=$TMP/cargo/=
--remap-path-prefix=$TMP/cargo/registry/src/index/="

# flags <expected, one per line> [VAR=value...]: package with those variables set.
flags() {
  local want="$1" got
  shift
  out="$(env -u RUSTFLAGS -u CARGO_ENCODED_RUSTFLAGS "$@" "$HERE/package.sh" 2>&1)" || fail "packaging with $* failed: $out"
  got="$(cat "$TRUNK_FLAGS")"
  [ "$got" = "$want" ] || fail "with $* the build got these flags:
$got
instead of:
$want"
  [ "$(tail -c 15 "$SITE/app_bg.wasm")" = optimisedpacked ] || fail "the module was not optimised and then packed: $out"
}

flags "$REMAPS"
flags "$REMAPS" RUSTFLAGS="  "
flags "-Cdebuginfo=0
--cfg
*
$REMAPS" RUSTFLAGS=$' -Cdebuginfo=0  --cfg\t*\n '
flags "--cfg
a b
$REMAPS" RUSTFLAGS=-ignored CARGO_ENCODED_RUSTFLAGS=$'--cfg\037a b'
[ "$(cat "$TRUNK_FLAGS.xtask")" = $'--cfg\037a b' ] || fail "the browser build's flags reached the build of xtask"
flags "$REMAPS"
[ "$(cat "$TRUNK_FLAGS.xtask")" = none ] || fail "the browser build's flags reached the build of xtask"
echo "web package compiler flags ok"
