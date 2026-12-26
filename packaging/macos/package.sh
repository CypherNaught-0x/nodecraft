#!/usr/bin/env bash
# Build, sign and (optionally) notarize the macOS release artifacts:
#
#   $DIST/nodecraft-<version>-macos-<arch>.dmg          NodeCraft.app on a drag-to-Applications DMG
#   $DIST/nodecraft-cli-<version>-macos-<arch>.zip      the headless CLI
#   $DIST/nodecraft-<version>-macos-<arch>.app.zip      the stapled NodeCraft.app, which the app
#                                                       installs as an update (#540)
#
# Usage: packaging/macos/package.sh [--arch arm64] [--build-only | --skip-build]
#
# --build-only compiles and stops there. The release workflow compiles that way first and packages
# with --skip-build, so no dependency's build script runs in a step that has a signing secret.
#
# Apple Silicon only (docs/decisions/2026-12-18-macos-apple-silicon-only.md); `aarch64` is accepted
# as another name for arm64.
#
# Signing (env):
#   MACOS_SIGN_IDENTITY   codesign identity (name or SHA-1). Default "-" = ad-hoc (local testing;
#                         Gatekeeper will reject the result on other Macs). In CI, import-cert.sh sets it.
#   MACOS_KEYCHAIN        keychain holding the identity (optional)
# Notarization (env; all three needed, and a real identity):
#   APPLE_ID, APPLE_PASSWORD (app-specific password), APPLE_TEAM_ID
set -euo pipefail
# shellcheck source=../env.sh
. "$(dirname "${BASH_SOURCE[0]}")/../env.sh"
HERE="$ROOT/packaging/macos"

ARCH=arm64
SKIP_BUILD=0
BUILD_ONLY=0
while [ $# -gt 0 ]; do
  case "$1" in
    --arch) ARCH="$2"; shift 2 ;;
    --skip-build) SKIP_BUILD=1; shift ;;
    --build-only) BUILD_ONLY=1; shift ;;
    -h | --help) sed -n '2,22p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
if [ "$SKIP_BUILD" = 1 ] && [ "$BUILD_ONLY" = 1 ]; then
  echo "--build-only and --skip-build exclude each other" >&2
  exit 2
fi
case "$ARCH" in
  arm64 | aarch64) ARCH=arm64 ;;
  *) echo "unknown --arch $ARCH (macOS builds are Apple Silicon only: arm64)" >&2; exit 2 ;;
esac
TARGET=aarch64-apple-darwin

# Keep in sync with LSMinimumSystemVersion in Info.plist.in.
export MACOSX_DEPLOYMENT_TARGET=11.0

# ---- build -------------------------------------------------------------------------------------
if [ "$SKIP_BUILD" = 0 ]; then
  (cd "$ROOT" && cargo build --release --locked -p nodecraft -p nodecraft-cli --target "$TARGET")
fi
if [ "$BUILD_ONLY" = 1 ]; then
  echo "==> built NodeCraft $VERSION for macOS ($ARCH); package it with --skip-build"
  exit 0
fi

# ---- package -----------------------------------------------------------------------------------
IDENTITY="${MACOS_SIGN_IDENTITY:--}"
SHORT_VERSION="${VERSION%%-*}"
WORK="$CARGO_TARGET_DIR/macos-package"
APP="$WORK/NodeCraft.app"
DMG="$DIST/nodecraft-$VERSION-macos-$ARCH.dmg"
CLI_ZIP="$DIST/nodecraft-cli-$VERSION-macos-$ARCH.zip"
APP_ZIP="$DIST/nodecraft-$VERSION-macos-$ARCH.app.zip"

NOTARIZE=0
if [ "$IDENTITY" = "-" ]; then
  warn "macOS: ad-hoc signing (no MACOS_SIGN_IDENTITY); artifacts are not notarized"
elif [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_PASSWORD:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ]; then
  NOTARIZE=1
else
  warn "macOS: APPLE_ID / APPLE_PASSWORD / APPLE_TEAM_ID incomplete; signed but not notarized"
fi

echo "==> NodeCraft $VERSION for macOS ($ARCH), identity: $IDENTITY, notarize: $NOTARIZE"

rm -rf "$WORK"
mkdir -p "$WORK/bin"
for bin in nodecraft nodecraft-cli; do
  cp "$CARGO_TARGET_DIR/$TARGET/release/$bin" "$WORK/bin/$bin"
  archs="$(lipo -archs "$WORK/bin/$bin")"
  if [ "$archs" != "arm64" ]; then
    echo "error: $bin is built for '$archs', expected arm64 only" >&2
    exit 1
  fi
  lipo -info "$WORK/bin/$bin"
  # Before it is signed: --skip-build takes what is in the target folder, maybe a dev channel build.
  expect_version "$bin" "$WORK/bin/$bin" --version
done

# ---- signing helpers ---------------------------------------------------------------------------
sign() {
  # Hardened runtime + secure timestamp for a real identity; ad-hoc can't be timestamped.
  local ts=(--timestamp)
  [ "$IDENTITY" = "-" ] && ts=(--timestamp=none)
  local kc=()
  [ -n "${MACOS_KEYCHAIN:-}" ] && kc=(--keychain "$MACOS_KEYCHAIN")
  codesign --force --sign "$IDENTITY" ${kc[@]+"${kc[@]}"} "${ts[@]}" "$@"
}

notarize() {
  local file="$1" out id status
  echo "==> notarizing $(basename "$file") (this can take a few minutes)"
  out="$(xcrun notarytool submit "$file" --apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" \
    --team-id "$APPLE_TEAM_ID" --wait --timeout 1h --output-format json)" || true
  echo "$out"
  id="$(printf '%s' "$out" | plutil -extract id raw -o - - 2>/dev/null || true)"
  status="$(printf '%s' "$out" | plutil -extract status raw -o - - 2>/dev/null || true)"
  if [ "$status" != "Accepted" ]; then
    if [ -n "$id" ]; then
      xcrun notarytool log "$id" --apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" --team-id "$APPLE_TEAM_ID" || true
    fi
    echo "error: notarization of $(basename "$file") failed (status: ${status:-unknown})" >&2
    exit 1
  fi
}

# ---- NodeCraft.app ----------------------------------------------------------------------------
echo "==> assembling $APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
# Executable and icon carry the display name (CFBundleExecutable / CFBundleIconFile).
cp "$WORK/bin/nodecraft" "$APP/Contents/MacOS/NodeCraft"
cp "$ROOT/assets/app-icon/nodecraft.icns" "$APP/Contents/Resources/NodeCraft.icns"
sed -e "s/@VERSION@/$VERSION/g" -e "s/@SHORT_VERSION@/$SHORT_VERSION/g" \
  -e "s/@BUILD_SHA@/${NODECRAFT_BUILD_SHA:-unknown}/g" \
  "$HERE/Info.plist.in" >"$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist"
printf 'APPL????' >"$APP/Contents/PkgInfo"

# Sign inside-out: nested code first, then the bundle itself (no --deep on the final signature).
# Today the only nested code is the main executable; frameworks/helpers would be signed here too.
sign --options runtime --entitlements "$HERE/entitlements.plist" "$APP/Contents/MacOS/NodeCraft"
sign --options runtime --entitlements "$HERE/entitlements.plist" "$APP"
codesign --verify --strict --deep --verbose=2 "$APP"

if [ "$NOTARIZE" = 1 ]; then
  ditto -c -k --keepParent "$APP" "$WORK/NodeCraft-notarize.zip"
  notarize "$WORK/NodeCraft-notarize.zip"
  xcrun stapler staple "$APP"
  xcrun stapler validate "$APP"
  spctl --assess --type execute -vvv "$APP"
fi

# ---- update payload ----------------------------------------------------------------------------
# The bundle as stapled; the signed update feed (cargo xtask update-feed) names its hash.
echo "==> building $APP_ZIP"
rm -f "$APP_ZIP"
# No `._*` files for extended attributes: unpacked as plain files they break the signature.
ditto -c -k --norsrc --noextattr --keepParent "$APP" "$APP_ZIP"

# ---- DMG ---------------------------------------------------------------------------------------
echo "==> building $DMG"
STAGE="$WORK/dmg"
mkdir -p "$STAGE"
ditto "$APP" "$STAGE/NodeCraft.app"
ln -s /Applications "$STAGE/Applications"
rm -f "$DMG" "$WORK/raw.dmg"
# makehybrid + convert builds the image without attaching a device, unlike `create -srcfolder`,
# which is flaky on CI runners ("Resource busy") and hangs in sandboxed sessions.
hdiutil makehybrid -hfs -hfs-volume-name "NodeCraft" -hfs-openfolder "$STAGE" -o "$WORK/raw.dmg" "$STAGE"
hdiutil convert "$WORK/raw.dmg" -format UDZO -imagekey zlib-level=9 -o "$DMG"
rm -f "$WORK/raw.dmg"
sign "$DMG"
codesign --verify --strict --verbose=2 "$DMG"
if [ "$NOTARIZE" = 1 ]; then
  notarize "$DMG"
  xcrun stapler staple "$DMG"
  xcrun stapler validate "$DMG"
  spctl --assess --type open --context context:primary-signature -vvv "$DMG"
fi

# ---- CLI ---------------------------------------------------------------------------------------
echo "==> building $CLI_ZIP"
CLI_DIR="$WORK/nodecraft-cli-$VERSION-macos-$ARCH"
mkdir -p "$CLI_DIR"
cp "$WORK/bin/nodecraft-cli" "$CLI_DIR/"
copy_docs "$CLI_DIR"
# Same Developer ID and hardened runtime as the app, with an explicit reverse-DNS identifier
# (codesign would otherwise use the bare file name).
sign --options runtime --identifier io.github.cyphernaught0x.nodecraft-cli "$CLI_DIR/nodecraft-cli"
codesign --verify --strict --verbose=2 "$CLI_DIR/nodecraft-cli"
rm -f "$CLI_ZIP"
ditto -c -k --keepParent "$CLI_DIR" "$CLI_ZIP"
# notarytool accepts a zip of the bare binary. A bare Mach-O can't carry a stapled ticket, so
# Gatekeeper looks the notarization up online when a quarantined copy first runs.
if [ "$NOTARIZE" = 1 ]; then notarize "$CLI_ZIP"; fi

echo "==> done (check the artifacts as shipped with packaging/macos/verify.sh --arch $ARCH)"
ls -lh "$DMG" "$CLI_ZIP" "$APP_ZIP"
