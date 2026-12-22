## 2026-12-22 · Text is shaped by script, and falls back to this computer's fonts by name

Captions, slides, text layers and video watermarks drew a box for every character their font
lacked, and shaped a line as one run in one direction. A Japanese caption was found to be boxes
only after minutes of rendering, and Arabic mixed with English came out in the wrong order.

- **Text runs the way its script does.** A line is cut by direction (UAX #9, `unicode-bidi`), then
  by font and script, and each part is shaped with the text around it as context, so Arabic
  letters join and Indic syllables form. Tracking goes between characters as a reader sees them,
  and not between letters that join.
- **The fonts tried, in order:** the one the text names, the bundled Lato, then this computer's
  own. The desktop app and the CLI turn the last on (`text_fonts::enable`;
  `NODECRAFT_SYSTEM_FONTS=0` keeps them off). `fontdb` (MIT) lists them, so no more fonts are
  bundled and the browser build does not grow. A short list names the plain font each system has
  for each script; failing those, any installed font with the character is taken, in an order that
  doesn't depend on the disk. What each font maps is read once, on a thread at start, so a character
  no font has costs no search. A borrowed variable font is drawn at weight 400, or the nearest it
  has, because some start at Thin (Noto Sans CJK does); one the project holds is drawn as its file
  declares it, the same as before. Private-use characters are never borrowed: what one means is up to
  the font it was typed for.
- **Exports are the same everywhere only for text the project's own fonts cover.** Text in Lato or
  a font held by the card draws identically on every computer, as before. A character that needed
  one of this computer's fonts may look different, or be missing, on another. The editor names the
  font that was borrowed and says to add a font file, which is what makes the output repeatable;
  the file then travels with the project. We chose this over refusing such text, because a
  person who types their own language should see it drawn. A cached result isn't redrawn because
  the computer's fonts changed.
- **A box is never drawn.** A character no font here has is left as a space and named, with its
  code point, since the app's own font may lack it too. A Timeline and a video watermark refuse to
  render with one, before anything is imported, because a video takes minutes. The Layer Editor,
  the deck editor and presenter say so and go on; `deck.export` lists them in
  `missing_characters`. Colour emoji count as missing: their fonts hold pictures, which the
  renderer's outlines can't use.
- **A Timeline card holds fonts for its captions**, with `timeline.font_add` and
  `timeline.font_remove`, stored and drawn as a Layer Editor's are. The editor's preview draws
  captions with the renderer itself, so it shows the font and the direction the video will have.
- **Tests never see this computer's fonts.** They are off until a host turns them on. One test on
  macOS, whose fonts are known, draws the scripts Lato lacks.

Amends [2026-10-22 · A Layer Editor card keeps its own fonts](2026-10-22-layer-fonts.md) and
[2026-10-21 · Timeline captions](2026-10-21-timeline-captions.md), where any missing glyph was
Lato's box and "the render looks the same on every machine" held for all text.
