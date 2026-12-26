# shellcheck shell=bash
# Shared setup for the packaging scripts. Source it: `. "$(dirname "$0")/../env.sh"`.
#
# Exports:
#   ROOT                    workspace root
#   VERSION                 [workspace.package] version from Cargo.toml (override: NODECRAFT_VERSION)
#   DIST                    output directory for release artifacts (default: $ROOT/dist/release)
#   NODECRAFT_BUILD_SHA     git commit baked into the binaries (crates/engine/src/build_info.rs);
#                           falls back to BUILD_SHA (set by the shared Craft workflow), then git
#   NODECRAFT_BUILD_DATE    UTC build date, YYYY-MM-DD; falls back to BUILD_DATE, then today
#   CARGO_TARGET_DIR        cargo's target dir (default: $ROOT/target)

# A dev channel build is for `cargo xtask install-dev` only: it has other settings and keys, and never
# updates itself.
case "${NODECRAFT_CHANNEL:-}" in
  "" | release) ;;
  *) echo "error: NODECRAFT_CHANNEL is '$NODECRAFT_CHANNEL', but packages are releases; unset it" >&2; exit 1 ;;
esac

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export ROOT

# The version lives in exactly one place: `[workspace.package] version` in the root Cargo.toml.
# (`cargo xtask version` prints the same thing; awk avoids compiling xtask here.)
workspace_version() {
  awk '
    /^\[/ { in_pkg = ($0 == "[workspace.package]") ; next }
    in_pkg && $1 == "version" { gsub(/[" ]/, "", $3); print $3; exit }
  ' "$ROOT/Cargo.toml"
}

VERSION="${NODECRAFT_VERSION:-$(workspace_version)}"
if [ -z "$VERSION" ]; then
  echo "error: could not read [workspace.package] version from $ROOT/Cargo.toml" >&2
  exit 1
fi
export VERSION

DIST="${DIST:-$ROOT/dist/release}"
mkdir -p "$DIST"
export DIST

# Our release workflow sets NODECRAFT_BUILD_SHA/DATE; the shared Craft workflow sets only
# BUILD_SHA/BUILD_DATE on some platforms. Otherwise fall back to git and today.
NODECRAFT_BUILD_SHA="${NODECRAFT_BUILD_SHA:-${BUILD_SHA:-}}"
if [ -z "$NODECRAFT_BUILD_SHA" ]; then
  NODECRAFT_BUILD_SHA="$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || true)"
fi
export NODECRAFT_BUILD_SHA
export NODECRAFT_BUILD_DATE="${NODECRAFT_BUILD_DATE:-${BUILD_DATE:-$(date -u +%Y-%m-%d)}}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

# Emit a GitHub Actions warning (plain stderr outside Actions).
warn() {
  if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::warning::$*"; else echo "warning: $*" >&2; fi
}

# Copy licence, notice and readme files into a package directory.
copy_docs() {
  local dest="$1" f
  for f in README.md LICENSE-MIT LICENSE-APACHE NOTICE ATTRIBUTION.md; do
    if [ -f "$ROOT/$f" ]; then cp "$ROOT/$f" "$dest/"; fi
  done
}

# Portable SHA-256 of a file (prints just the hash).
sha256() {
  if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

# expect_version <binary name> <command…>: run a packaged binary's `--version` and fail unless it
# starts, names this build's version and isn't a dev channel build. What it
# prints is `<name> <version> (<commit>, <date>)`.
expect_version() {
  local name="$1" out
  shift
  if ! out="$("$@")"; then
    echo "error: $name did not start: $*" >&2
    return 1
  fi
  printf '%s\n' "$out"
  case "$out" in
    *"NodeCraft Dev"*) echo "error: a dev channel build, not a release: $out" >&2; return 1 ;;
    *"$name $VERSION ("*) ;;
    *) echo "error: expected $name $VERSION, got: $out" >&2; return 1 ;;
  esac
}
