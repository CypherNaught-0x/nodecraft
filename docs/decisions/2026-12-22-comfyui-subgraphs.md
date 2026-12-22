## 2026-12-22 · ComfyUI subgraphs and group nodes are opened up on import

This replaces "Subgraphs and group nodes are refused with a clear message for now" in
[2026-10-17 · protocol layer](2026-10-17-comfyui-protocol-layer.md).

**A card holds the flat workflow.** ComfyUI's API format has no subgraphs: the editor replaces each
one with its nodes before it queues. `nodecraft_comfy::expand` does the same while an editor file
is read, so mapping, checks, quotes and submission see ordinary nodes and need no changes. A card
doesn't remember where a subgraph was, and NodeCraft doesn't turn one into a Technique.

**Ids are the path.** An inner node is `outer:inner`, at any depth. ComfyUI's own export uses the
same ids, which its progress and error messages then name. An id still holds no dot, so
`<node>.<input>` splits as before.

**The outside wins, by name when the file has names.** ComfyUI saves the values set on a placed
subgraph in three ways, by version: by input name, by position, and as a list of the inner widgets
it shows. All three are read; a name beats a position, and a value that isn't there leaves the
inner node's own. A group node's values are one list over all its inner nodes, in order, without
the widgets wired inside it.

**The format was studied from outside.** ComfyUI and its editor are GPL. The rules were worked out
by building small workflows in a running editor and comparing the file it saves with the API export
it makes. `examples/comfyui/soft-negative.ui.json` and its export in the engine's test fixtures
were made that way, and a test holds the conversion to that export.

**Hostile files.** Opening up can multiply nodes, so one budget covers the whole result: the usual
node limit, the usual limits on copied JSON, 32 levels, and a path of definitions that refuses one
inside itself.
