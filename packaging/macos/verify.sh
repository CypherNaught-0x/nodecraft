#!/usr/bin/env bash
# Check the macOS release artifacts exactly as users download them:
#
#   $DIST/nodecraft-<version>-macos-<arch>.dmg       signed, notarized, ticket stapled
#   $DIST/nodecraft-cli-<version>-macos-<arch>.zip   unpacked here; the binary inside must be
#                                                    Developer ID signed with the hardened runtime,
#                                                    timestamped and notarized
#   $DIST/nodecraft-<version>-macos-<arch>.app.zip   the update payload: only NodeCraft.app, intact
#
# Usage: packaging/macos/verify.sh [--arch arm64]
#
# Apple Silicon only (docs/decisions/2026-12-18-macos-apple-silicon-only.md); `aarch64` is accepted
# as another name for arm64. Every shipped binary must be arm64 and nothing else.
#
# With a real signing identity and notarization credentials in the environment (the same
# MACOS_SIGN_IDENTITY / APPLE_ID / APPLE_PASSWORD / APPLE_TEAM_ID that package.sh uses), every
# check is strict and a failure exits non-zero. Without them (local ad-hoc builds, or a release run
# whose secrets are missing) only the signature's integrity is checked and the rest is a warning,
# matching package.sh. Nothing here reads or prints a secret's value; it only tests whether one is set.
#
# A bare Mach-O can't carry a stapled notarization ticket (only .app, .dmg and .pkg can), so for the
# CLI Gatekeeper looks the ticket up online the first time a quarantined copy runs. `spctl --assess
# --type install` does that same online lookup here, which is how this script proves the CLI was
# notarized.
set -euo pipefail
# shellcheck source=../env.sh
. "$(dirname "${BASH_SOURCE[0]}")/../env.sh"

ARCH=arm64
while [ $# -gt 0 ]; do
  case "$1" in
    --arch) ARCH="$2"; shift 2 ;;
    -h | --help) sed -n '2,24p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
case "$ARCH" in
  arm64 | aarch64) ARCH=arm64 ;;
  *) echo "unknown --arch $ARCH (macOS builds are Apple Silicon only: arm64)" >&2; exit 2 ;;
esac

# Each binary must hold exactly one slice, arm64: no x86_64 (or universal) build ships.
check_arm64_only() {
  local name="$1" file="$2" archs
  archs="$(lipo -archs "$file")"
  if [ "$archs" != "arm64" ]; then
    echo "error: $name is built for '$archs', expected arm64 only" >&2
    exit 1
  fi
  echo "$name: arm64"
}

DMG="$DIST/nodecraft-$VERSION-macos-$ARCH.dmg"
CLI_ZIP="$DIST/nodecraft-cli-$VERSION-macos-$ARCH.zip"
APP_ZIP="$DIST/nodecraft-$VERSION-macos-$ARCH.app.zip"
IDENTITY="${MACOS_SIGN_IDENTITY:--}"
STRICT=0
if [ "$IDENTITY" != "-" ] && [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_PASSWORD:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ]; then
  STRICT=1
fi

FAILED=0
fail() {
  if [ "$STRICT" = 1 ]; then
    echo "error: $*" >&2
    FAILED=1
  else
    warn "$* (expected without signing secrets)"
  fi
}

# spctl's online ticket lookup can lag a few seconds behind notarytool's "Accepted".
assess() {
  local out attempt tries=1
  [ "$STRICT" = 1 ] && tries=5
  for attempt in $(seq "$tries"); do
    if out="$(spctl "$@" 2>&1)"; then
      printf '%s\n' "$out"
      return 0
    fi
    [ "$attempt" = "$tries" ] || sleep 10
  done
  printf '%s\n' "$out"
  return 1
}

for f in "$DMG" "$CLI_ZIP" "$APP_ZIP"; do
  if [ ! -f "$f" ]; then
    echo "error: missing $f" >&2
    exit 1
  fi
done

WORK="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/nodecraft-verify.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

# ---- update payload ----------------------------------------------------------------------------
# What the app unpacks when it updates itself (#540): one intact, signed NodeCraft.app.
echo "==> $(basename "$APP_ZIP")"
if zipinfo -1 "$APP_ZIP" | grep -Eq '(^|/)(\._|__MACOSX)'; then
  echo "error: $(basename "$APP_ZIP") holds macOS metadata (._* or __MACOSX); the app refuses it" >&2
  exit 1
fi
# Unpacked as plain files, as the app does (not ditto -x, which restores extended attributes).
mkdir -p "$WORK/update"
unzip -q "$APP_ZIP" -d "$WORK/update"
if [ "$(ls -A "$WORK/update")" != "NodeCraft.app" ]; then
  echo "error: $(basename "$APP_ZIP") must hold only NodeCraft.app (has: $(ls -A "$WORK/update" | tr '\n' ' '))" >&2
  exit 1
fi
codesign --verify --deep --strict --verbose=2 "$WORK/update/NodeCraft.app"
check_arm64_only "NodeCraft.app (update payload)" "$WORK/update/NodeCraft.app/Contents/MacOS/NodeCraft"
# The desktop app starts, as this version. (`--version` returns before a window opens.)
expect_version nodecraft "$WORK/update/NodeCraft.app/Contents/MacOS/NodeCraft" --version

# ---- CLI zip -----------------------------------------------------------------------------------
echo "==> $(basename "$CLI_ZIP")"
ditto -x -k "$CLI_ZIP" "$WORK/cli"
CLI="$WORK/cli/nodecraft-cli-$VERSION-macos-$ARCH/nodecraft-cli"
if [ ! -x "$CLI" ]; then
  echo "error: $(basename "$CLI_ZIP") has no executable nodecraft-cli-$VERSION-macos-$ARCH/nodecraft-cli" >&2
  exit 1
fi

check_arm64_only nodecraft-cli "$CLI"

# Integrity first: this must hold even for ad-hoc builds.
codesign --verify --strict --verbose=2 "$CLI"
details="$(codesign -d --verbose=2 "$CLI" 2>&1)"
printf '%s\n' "$details" | grep -E '^(Identifier|Format|CodeDirectory|Authority|Timestamp|TeamIdentifier)[= ]' || true

printf '%s\n' "$details" | grep -Eq '^CodeDirectory .*flags=0x[0-9a-f]+\([^)]*runtime' \
  || fail "nodecraft-cli is not signed with the hardened runtime"
printf '%s\n' "$details" | grep -q '^Authority=Developer ID Application:' \
  || fail "nodecraft-cli is not signed with a Developer ID Application identity"
printf '%s\n' "$details" | grep -q '^Timestamp=' \
  || fail "nodecraft-cli signature has no secure timestamp"
if [ -n "${APPLE_TEAM_ID:-}" ]; then
  printf '%s\n' "$details" | grep -qx "TeamIdentifier=$APPLE_TEAM_ID" \
    || fail "nodecraft-cli is signed by a different team"
fi
if gk="$(assess --assess --type install -vv "$CLI")"; then
  printf '%s\n' "$gk"
  printf '%s\n' "$gk" | grep -q 'source=Notarized Developer ID' \
    || fail "Gatekeeper accepts nodecraft-cli but not as notarized"
else
  printf '%s\n' "$gk"
  fail "Gatekeeper rejects nodecraft-cli (not notarized?)"
fi
expect_version nodecraft-cli "$CLI" --version

# ---- DMG ---------------------------------------------------------------------------------------
echo "==> $(basename "$DMG")"
codesign --verify --strict --verbose=2 "$DMG"
if [ "$STRICT" = 1 ]; then
  xcrun stapler validate "$DMG" || fail "no notarization ticket stapled to the DMG"
  assess --assess --type open --context context:primary-signature -vv "$DMG" \
    || fail "Gatekeeper rejects the DMG"
fi

if [ "$FAILED" != 0 ]; then
  echo "error: macOS artifacts failed verification" >&2
  exit 1
fi

if [ "$STRICT" = 1 ]; then
  result="signed (Developer ID, hardened runtime), notarized; DMG stapled"
else
  result="signature intact; Developer ID and notarization not required (no signing secrets)"
fi
echo "==> verified: $result"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  {
    echo "- macOS \`$(basename "$DMG")\`, \`$(basename "$CLI_ZIP")\`: $result"
  } >>"$GITHUB_STEP_SUMMARY"
fi
