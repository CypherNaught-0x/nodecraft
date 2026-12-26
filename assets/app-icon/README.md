# App icon

`nodecraft.svg` is the master (original artwork for NodeCraft, CC0-1.0, see `ATTRIBUTION.md`).
Everything else in this folder is generated from it by `packaging/icons.sh` and committed, so
packaging needs no image tools. Edit the SVG, then rerun the script.

`dev/` is the same icon in amber with a DEV band, for the builds `cargo xtask install-dev` makes. The
script derives it from the master as well; release packages don't include it.
