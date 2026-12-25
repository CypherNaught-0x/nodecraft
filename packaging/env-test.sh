#!/usr/bin/env bash
# Checks expect_version in packaging/env.sh, the release's "does the packaged app start" test
# (CI: .github/workflows/packaging-lint.yml).
set -euo pipefail
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
export NODECRAFT_VERSION=1.2.3 DIST="$TMP/dist" CARGO_TARGET_DIR="$TMP/target"
# shellcheck source=env.sh
. "$(dirname "${BASH_SOURCE[0]}")/env.sh"
fail() { echo "FAIL: $*" >&2; exit 1; }

expect_version nodecraft echo 'nodecraft 1.2.3 (abc, 2026-01-01)' >/dev/null || fail "the right version was refused"
if expect_version nodecraft echo 'nodecraft 1.2.3-rc.1 (abc)' >/dev/null 2>&1; then fail "a pre-release passed as the release"; fi
if expect_version nodecraft echo 'nodecraft-cli 1.2.3 (abc)' >/dev/null 2>&1; then fail "the CLI passed as the app"; fi
if expect_version nodecraft true >/dev/null 2>&1; then fail "a program that prints nothing passed"; fi
if expect_version nodecraft false >/dev/null 2>&1; then fail "a program that exits non-zero passed"; fi
if expect_version nodecraft "$TMP/missing" >/dev/null 2>&1; then fail "a program that is not there passed"; fi
echo "expect_version ok"
