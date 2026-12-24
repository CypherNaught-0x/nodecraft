## 2026-12-24 · Videos that aren't edited are converted by a card, not on import

HEVC, AV1, ProRes, 10-bit, HDR and interlaced videos were refused as "format isn't supported".
FFmpeg decodes them all, so NodeCraft now offers to convert them.

- **One working format stays.** Editing them directly would put every color space, bit depth and frame
  layout into every filter graph, preview and test. A conversion puts them in one place, and everything
  after it works as it did.
- **A card, not a hidden step.** Import keeps the file it was given. The converted video is the result of a
  Convert for editing card, so what it was made from, with which quality, is on the canvas, in its history
  and in what makes it stale, like any other result. It can be undone, run again or exported.
- **Nothing converts by itself.** It can take minutes and hundreds of megabytes, so it is offered and
  starts with a press. That press starts the run without a price question, but only when the quote says
  the whole run is free; otherwise the usual question comes first.
- **Only cards that edit get the converted video.** A model or an export may want the original, and quality
  lost for it can't be won back.
- **One conversion a video.** Asking again uses the card there is, whoever asks: a second one would only
  cost the same minutes again.
- **Behind a Batch, one press starts two runs.** A Batch collects what is there and starts nothing itself, so a
  run of the card behind it would be refused until the video is converted. The app runs the Convert for editing cards
  first and the waiting card after them, rather than teach the planner an exception for one kind. The second run
  starts without a question only when its quote says it is free, as the first does.
- **The sound ends with the picture.** Recorders leave the microphone on for a moment longer, and a
  WebM is as long as its longest stream, so the converted video would be longer than the original.
- **The offer and `video.convert` are desktop-only.** A browser can't run the conversion, so its module
  doesn't carry them. It still knows the card's kind: a project with one opens, and the card says it
  needs the desktop app.
- **The video is named from a list.** What the file says about itself is hostile input, so a codec is
  matched to a name written here, never repeated.
- **The tone mapping is our own table.** FFmpeg's `zscale` and `libplacebo` are missing from common builds,
  and `tonemap` alone expects linear light none of the rest can give it. `lut3d` is in all of them. The
  table follows ITU-R BT.2100, BT.2390 and BT.2408. It is fixed, and takes the peak as 1000 cd/m²
  rather than trusting each file's own metadata, so the same light looks the same in every clip.
- **The starter template follows later.** The template set is pinned from its own repository; until its
  next pin bump the inventory test lists this kind as newer, as it does Export to folder.
