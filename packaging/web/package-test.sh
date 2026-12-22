#!/usr/bin/env bash
# Checks the size limits of packaging/web/package.sh on a stand-in site, with no build and in a
# temporary folder (CI: .github/workflows/packaging-lint.yml).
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
