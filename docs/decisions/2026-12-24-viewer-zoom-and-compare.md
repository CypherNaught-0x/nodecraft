## 2026-12-24 · Zooming into results and comparing two (#1245)

The image viewer zooms, pans and goes through a card's results, and **Compare** turns a second picture on.

**Comparing is view state.** What is looked at, the zoom, the wipe and the way of comparing are never in the
document and make no undo entry. The one change the viewer offers is `history.select`, the command the
results strip uses. The zoom isn't remembered after the viewer closes. The way of comparing is, until NodeCraft
closes: it isn't worth a setting.

**Two pictures, no more.** A result is named by a `Spot`: card, result and place in a batch. The viewer holds
one or two of them. Choosing several results to go on with is for a selection of spots beside these, not for a
third picture.

**One frame for both.** Two pictures are shown in a frame as wide as the wider and as high as the higher of the two,
each as large as fits in the middle. One zoom and one place then hold for both, and the wipe and the difference
compare the same part, whatever the sizes. Nothing is stretched to another shape, and neither is made smaller for
the other: a standing picture beside a lying one of as many pixels is as sharp.

**The size comes from the picture.** What a model makes has no size recorded, and a small copy, which tells it, may
come late or, for a larger file in a browser, never. The thread that decodes the pictures then reads it first. Until
it is known the viewer says that it loads the picture: it never shows or compares one at a size that is a guess.

**Fixed memory instead of tiles.** `loupe.rs` keeps two textures for a picture: the whole, at most 2048 pixels
on a side, and one part in the sharpness the screen needs, at most 8 megapixels. For two pictures that is at most
about 100 MB, and less on a graphics card with smaller textures. A part is made with room round it, so most
panning needs no new one. Tiles would need an eviction order and show seams while they arrive, for the same
sharpness. The preview cache isn't used for this: it holds small copies for cards, and pictures this large
would push those out. Its copy is what stands there until the large one comes.

**Work off the UI thread.** One thread reads, decodes, scales and works out differences. It keeps at most 128 MB
of decoded pixels, so moving about doesn't decode again. A picture larger than that is decoded for each new part,
never for each frame. What is no longer looked at is stopped. A browser has no such thread, so there pictures up
to 16 MB of file and of 16 megapixels are worked on at once, and larger ones say that they are too large. SVG drawings
have no such bound on their work, so a browser says that it can't show them.

**The difference** is the distance of each colour channel, or of the transparency where that is larger, so that a
change in transparency alone shows as well. **Show small differences brighter** multiplies it by 8. The number
beside it is the largest one in what was looked at: the whole picture, and the part in sight once that is sharper. A
picture larger than 2048 pixels is averaged as a whole, which can hide a faint difference, so there the viewer never
says that there is none, only that none can be seen at this size.

**Videos aren't compared.** They would have to run in step, frame by frame. The viewer says that a result is a
video rather than offering a control that does nothing.

**A lock is never taken inside another.** While this was built, a tool panel's Escape turned out to ask egui
something from a lazy iterator inside `ctx.memory`; a worker that asked for a frame in between stopped the window for
good. `tool_escape_tests::while_workers_ask` draws a window while two threads ask for frames all the time. Use it
for new panels.
