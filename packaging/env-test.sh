#!/usr/bin/env bash
# Checks expect_version in packaging/env.sh, the release's "does the packaged app start" test, and that
# nothing packages a dev channel build
# (CI: .github/workflows/packaging-lint.yml).
set -euo pipefail
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
unset NODECRAFT_CHANNEL
export NODECRAFT_VERSION=1.2.3 DIST="$TMP/dist" CARGO_TARGET_DIR="$TMP/target"
# shellcheck source=env.sh
. "$(dirname "${BASH_SOURCE[0]}")/env.sh"
fail() { echo "FAIL: $*" >&2; exit 1; }

expect_version nodecraft echo 'nodecraft 1.2.3 (abc, 2026-01-01)' >/dev/null || fail "the right version was refused"
if expect_version nodecraft echo 'nodecraft 1.2.3-rc.1 (abc)' >/dev/null 2>&1; then fail "a pre-release passed as the release"; fi
if expect_version nodecraft echo 'nodecraft-cli 1.2.3 (abc)' >/dev/null 2>&1; then fail "the CLI passed as the app"; fi
if expect_version nodecraft echo 'nodecraft 1.2.3 (NodeCraft Dev, abc, 2026-01-01)' >/dev/null 2>&1; then fail "a dev channel build passed as the release"; fi
if expect_version nodecraft true >/dev/null 2>&1; then fail "a program that prints nothing passed"; fi
if expect_version nodecraft false >/dev/null 2>&1; then fail "a program that exits non-zero passed"; fi
if expect_version nodecraft "$TMP/missing" >/dev/null 2>&1; then fail "a program that is not there passed"; fi
echo "expect_version ok"

HERE="$ROOT/packaging"
for channel in dev nightly; do
  # shellcheck source=env.sh
  if (NODECRAFT_CHANNEL="$channel"; . "$HERE/env.sh") 2>/dev/null; then fail "packaging ran with the $channel channel"; fi
done
# shellcheck source=env.sh
(NODECRAFT_CHANNEL=release; . "$HERE/env.sh") || fail "the release channel was refused"
# Each script that builds refuses before it does anything.
for script in macos/package.sh linux/package.sh web/package.sh linux/flatpak-bundle.sh; do
  said="$(NODECRAFT_CHANNEL=dev "$HERE/$script" 2>&1)" && fail "$script ran with the dev channel"
  case "$said" in *NODECRAFT_CHANNEL*) ;; *) fail "$script failed for another reason: $said" ;; esac
done

# A dev channel build that --skip-build finds in the target folder. `lipo` is only on macOS.
mkdir -p "$TMP/bin" "$TMP/target/aarch64-apple-darwin/release"
printf '#!/bin/sh\necho arm64\n' >"$TMP/bin/lipo"
for bin in nodecraft nodecraft-cli; do
  printf '#!/bin/sh\necho "%s 1.2.3 (NodeCraft Dev, abc, 2026-01-01)"\n' "$bin" >"$TMP/target/aarch64-apple-darwin/release/$bin"
done
chmod +x "$TMP/bin/lipo" "$TMP/target/aarch64-apple-darwin/release"/*
said="$(PATH="$TMP/bin:$PATH" "$HERE/macos/package.sh" --skip-build 2>&1)" && fail "macos/package.sh packaged a dev channel build"
case "$said" in *"a dev channel build, not a release"*) ;; *) fail "macos/package.sh failed for another reason: $said" ;; esac
if [ -e "$TMP/target/macos-package/NodeCraft.app" ]; then fail "macos/package.sh assembled an app from a dev channel build"; fi
echo "release channel ok"
