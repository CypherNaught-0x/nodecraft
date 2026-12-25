## 2026-12-22 · A card is as tall as what it shows, and the canvas says whether it may be

A card's height was a sum of fixed regions: 180 points for a picture, 220 for a prompt, two rows for its
history. A landscape picture lay between two bands of colour, an empty card was a flat strip, and a card with
a short prompt had as much room for it as one with a long one.

**The height follows from the document.** `card/layout.rs` adds up the ports, the settings, the prompt and the
place for the picture, in the picture's own shape. That shape is the size stored with the result, never the
one of a loaded texture: a card must not change its height when a picture arrives from the disk, nor differ
between two people on one canvas. A card with no result yet has the shape it is set to make.

**Saved canvases keep the old limit.** Their cards were placed for the old heights, and a card that grows
covers the one below. So a canvas has an optional field, `card_layout`. Without it a canvas is `compact`: a
card may not reach lower than it did, and its picture, its prompt and then its settings give way. New canvases
are `roomy`. We did not move the cards of old projects when they are opened, since opening must not edit, and
did not guess from the distances between cards, since then moving one card would change the height of others.

**The field is additive.** It is written only when it is roomy, so an old project opened and saved is the same
bytes. A version that doesn't know the field, or a value from a later one, shows the canvas compact.
Published techniques are pinned by a hash of their content, so theirs stays as it was.

**Tidy up is one command.** Changing the heights without moving the cards would leave them on top of one
another. `canvas.auto_format` therefore takes `card_layout` and does both in one undo step; it refuses when it
isn't given all cards. `canvas.set_card_layout` is for a canvas that is empty or will be arranged by the caller.

**Commands that stack cards keep estimates.** The document has no heights, and the engine can't ask the shell
for them. The distances are named in `engine::card_layout_cmds`, and a test of the shell fails when a card it
draws is taller.

**What acts on a card is in its toolbar, what changes its run is on the card.** The toolbar repeated the model,
the ratio and the strengths. It has icons now for Expand, Save result, Duplicate, Improve prompt, Open as app
and the card's menu, which was only to be had by a right-click. That
toolbar is the one place in sight for Open as app, which the run bar had as well; the palette keeps it.

**A version, a backup and a copy keep the field.** It is part of the canvas, so restoring a named version or a
backup brings it back as it was saved, and comparing with a version doesn't call a canvas that only differs in
this the same.
