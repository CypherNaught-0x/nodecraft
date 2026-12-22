#!/usr/bin/env bash
# Checks packaging/web/package.sh in a temporary folder: its size limits on a stand-in site, and the
# compiler flags it hands to a stand-in trunk. Builds nothing (CI: .github/workflows/packaging-lint.yml).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

export CARGO_TARGET_DIR="$TMP/target" DIST="$TMP/dist" NODECRAFT_VERSION=0.0.1 GITHUB_STEP_SUMMARY="$TMP/summary"
export MAX_FILE_BYTES=100000
# The messages below are the ones people read outside Actions too.
unset GITHUB_ACTIONS
SITE="$CARGO_TARGET_DIR/web-package/nodecraft-web-0.0.1"
ZIP="$DIST/nodecraft-web-0.0.1.zip"
mkdir -p "$SITE"
echo '<!doctype html>' >"$SITE/index.html"

# try <wasm bytes>: package a site with a .wasm of that size; sets `out` and `status`.
try() {
  head -c "$1" /dev/zero >"$SITE/app_bg.wasm"
  status=0
  out="$("$HERE/package.sh" --skip-build 2>&1)" || status=$?
}

try 1000
[ "$status" = 0 ] || fail "a small site was refused: $out"
[ -f "$ZIP" ] || fail "no zip for a small site"
case "$out" in *warning:*) fail "a small site warned: $out" ;; esac
grep -q 'app_bg.wasm.*1000 bytes' "$GITHUB_STEP_SUMMARY" || fail "the size is not in the step summary"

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
EOF
chmod +x "$TMP/bin/trunk" "$TMP/bin/wasm-opt"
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
echo "web package compiler flags ok"
