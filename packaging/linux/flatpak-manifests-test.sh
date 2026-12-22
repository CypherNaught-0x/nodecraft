#!/usr/bin/env bash
# The two Flatpak manifests must ask for the same runtime and the same permissions: the bundle on
# GitHub releases and the Flathub build are the same app (CI: .github/workflows/packaging-lint.yml).
#
# Usage: packaging/linux/flatpak-manifests-test.sh [<manifest> <manifest>]
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_ID=io.github.cyphernaught0x.nodecraft
A="${1:-$HERE/flatpak/$APP_ID.yml}"
B="${2:-$HERE/flatpak/$APP_ID.bundle.yml}"

# The keys that must agree, one `key value` line each, comments left out. The order counts: a later
# finish-arg can undo an earlier one.
shared() {
  awk '
    /^[^ #-]/ { key = $1; sub(/:$/, "", key) }
    /^[[:space:]]*#/ { next }
    key ~ /^(id|runtime|runtime-version|sdk|command)$/ && /^[^ ]/ { print; next }
    key == "finish-args" && /^[[:space:]]*-/ { sub(/[[:space:]]+#.*/, ""); sub(/^[[:space:]]*-[[:space:]]*/, ""); print "finish-args " $0 }
  ' "$1"
}

if [ "$(shared "$A" | grep -c '^finish-args ')" -eq 0 ] || ! shared "$A" | grep -q '^runtime-version:'; then
  echo "FAIL: no runtime-version or finish-args found in $A" >&2
  exit 1
fi
if ! diff -u --label "$A" --label "$B" <(shared "$A") <(shared "$B"); then
  echo "FAIL: the Flatpak manifests differ; keep the runtime and finish-args identical" >&2
  exit 1
fi
echo "Flatpak manifests agree"
