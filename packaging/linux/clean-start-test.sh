#!/usr/bin/env bash
# Start the packaged desktop app and CLI on a bare Ubuntu: the .deb with only the packages it asks
# for, then the AppImage beside it. The build machine has every -dev package installed, so a
# library the packages forgot to name would be found there and missed.
#
# Usage: packaging/linux/clean-start-test.sh      after package.sh; needs Docker and network
#
# `--version` returns before a window opens, so this proves the binaries load and start, not that
# a display works.
set -euo pipefail
# shellcheck source=../env.sh
. "$(dirname "${BASH_SOURCE[0]}")/../env.sh"

shopt -s nullglob
debs=("$DIST"/*.deb)
appimages=("$DIST"/*.AppImage)
shopt -u nullglob
if [ "${#debs[@]}" -ne 1 ] || [ "${#appimages[@]}" -ne 1 ]; then
  echo "error: expected one .deb and one .AppImage in $DIST, found ${#debs[@]} and ${#appimages[@]}" >&2
  exit 1
fi

# in_ubuntu <command>: run it in a fresh Ubuntu 22.04, the oldest release we support, after
# installing the .deb. Only the command's own output reaches stdout.
in_ubuntu() {
  docker run --rm -e APPIMAGE_EXTRACT_AND_RUN=1 -e DEBIAN_FRONTEND=noninteractive \
    -v "${debs[0]}:/packages/nodecraft.deb:ro" -v "${appimages[0]}:/packages/nodecraft.AppImage:ro" \
    ubuntu:22.04 bash -euc "
      { apt-get update -q && apt-get install -yq --no-install-recommends /packages/nodecraft.deb; } >&2
      $1"
}
expect_version nodecraft in_ubuntu 'nodecraft --version'
expect_version nodecraft-cli in_ubuntu 'nodecraft-cli --version'
expect_version nodecraft in_ubuntu 'cp /packages/nodecraft.AppImage /tmp/ && chmod +x /tmp/nodecraft.AppImage && /tmp/nodecraft.AppImage --version'
echo "the packages start on a clean Ubuntu 22.04"
