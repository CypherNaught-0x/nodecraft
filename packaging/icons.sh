#!/usr/bin/env bash
# Regenerate every app icon from assets/app-icon/nodecraft.svg (the canonical master).
#
# Needs: resvg (brew install resvg / cargo install resvg) and ImageMagick (`magick`, for the
# Windows .ico). On macOS, iconutil also writes the .icns. The outputs are committed, so
# packaging never needs these tools.
#
# The icon of `cargo xtask install-dev` builds is made from the same master, in amber with a DEV
# band, and kept apart in assets/app-icon/dev/ so that no release package picks it up.
#
#   packaging/icons.sh
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIR="$ROOT/assets/app-icon"
SVG="$DIR/nodecraft.svg"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

command -v resvg >/dev/null || { echo "error: resvg not found (brew install resvg)" >&2; exit 1; }
command -v magick >/dev/null || { echo "error: magick not found (brew install imagemagick)" >&2; exit 1; }

# The artwork is a full-bleed 512-unit tile (rx=112). macOS icons pad it to Apple's 824/1024 body
# grid (transparent margin). Windows and Linux icons crop 22 units off each side (into the
# rounded corners) so the artwork reads at 16-48 px.
MAC="$TMP/mac.svg"
TIGHT="$TMP/tight.svg"
views() {
  grep -q 'viewBox="0 0 512 512"' "$1" || { echo "error: expected viewBox=\"0 0 512 512\" in $1" >&2; exit 1; }
  sed 's/viewBox="0 0 512 512"/viewBox="-62 -62 636 636"/' "$1" >"$MAC"
  sed 's/viewBox="0 0 512 512"/viewBox="22 22 468 468"/' "$1" >"$TIGHT"
}

render() { resvg -w "$2" -h "$2" "$1" "$3" </dev/null; }

# icons <master svg> <output folder> <app id>: the Linux theme, .ico and .icns.
icons() {
  local DIR="$2" APP_ID="$3"
  views "$1"

  # Linux hicolor theme.
  for s in 16 24 32 48 64 128 256 512; do
    mkdir -p "$DIR/hicolor/${s}x${s}/apps"
    render "$TIGHT" "$s" "$DIR/hicolor/${s}x${s}/apps/$APP_ID.png"
  done
  mkdir -p "$DIR/hicolor/scalable/apps"
  cp "$TIGHT" "$DIR/hicolor/scalable/apps/$APP_ID.svg"

  # Windows .ico.
  ICO_PNGS=()
  for s in 16 20 24 32 40 48 64 128 256; do
    render "$TIGHT" "$s" "$TMP/ico-$s.png"
    ICO_PNGS+=("$TMP/ico-$s.png")
  done
  magick "${ICO_PNGS[@]}" "$DIR/nodecraft.ico"

  # macOS .icns.
  if command -v iconutil >/dev/null; then
    SET="$TMP/nodecraft.iconset"
    mkdir -p "$SET"
    for s in 16 32 128 256 512; do
      render "$MAC" "$s" "$SET/icon_${s}x${s}.png"
      render "$MAC" $((s * 2)) "$SET/icon_${s}x${s}@2x.png"
    done
    iconutil -c icns -o "$DIR/nodecraft.icns" "$SET"
  else
    echo "warning: iconutil not found (macOS only); nodecraft.icns not regenerated" >&2
  fi
  echo "icons written to $DIR"
}

# The dev build's master: another colour, and a DEV band whose letters are paths (no fonts).
dev_svg() {
  local band="$TMP/band.svg"
  cat >"$band" <<'BAND'
  <!-- dev band -->
  <path d="M0 388 H512 V400 A112 112 0 0 1 400 512 H112 A112 112 0 0 1 0 400 Z" fill="#ffb454"/>
  <g fill="none" stroke="#08080a" stroke-width="18" stroke-linecap="round" stroke-linejoin="round">
    <path d="M156 413 V467 H170 A27 27 0 0 0 170 413 Z"/>
    <path d="M278 413 H238 V467 H278 M238 440 H271"/>
    <path d="M314 413 L335 467 L356 413"/>
  </g>
BAND
  sed -e 's/#7ee2b1/#ffcf8a/' -e 's/#2fa36c/#e07b1a/' "$SVG" |
    awk -v band="$band" '/<\/svg>/ { while ((getline line < band) > 0) print line } { print }'
}

icons "$SVG" "$DIR" io.github.cyphernaught0x.nodecraft
render "$MAC" 1024 "$DIR/nodecraft-1024.png"

mkdir -p "$DIR/dev"
dev_svg >"$DIR/dev/nodecraft.svg"
for colour in '#ffcf8a' '#e07b1a' '<!-- dev band -->'; do
  grep -qF "$colour" "$DIR/dev/nodecraft.svg" || { echo "error: the dev icon lost $colour; $SVG changed" >&2; exit 1; }
done
icons "$DIR/dev/nodecraft.svg" "$DIR/dev" io.github.cyphernaught0x.nodecraft.dev
