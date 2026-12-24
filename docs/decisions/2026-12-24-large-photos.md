## 2026-12-24 · Photos of 24 to 48 megapixels are worked on where memory allows it

Every action refused a photo of more than 16.7 megapixels, Resize included, so the advice to make it
smaller first couldn't be followed inside NodeCraft.

- **Two sets of ceilings.** `ImageLimits::default()` stays what it was. `ImageLimits::large()` is for
  photos of up to 50 megapixels and only for the actions that need nothing besides the photo and its
  result: those that make it smaller or cut a part out, and those that work on one pixel at a time.
  `ImageRequest::takes_large` says which, and the library refuses the large ceilings for the others,
  whatever a caller asks.
- **No tiles.** Working on a pixel at a time already uses no scratch memory. The memory goes into the
  decoded photo and the result, which exist in full either way, so tiles would save nothing.
- **Reduce is a card.** The error on a card offers "Reduce to 16 MP". It adds an ordinary Resize card
  in front of it, at the largest whole percentage that fits. The canvas shows what happened, and the
  scale can be changed or the card taken out. Shrinking silently would hide a loss of detail. A photo
  of more than 50 megapixels gets no offer, as the Resize card would refuse it too.
- **A JPEG where a PNG doesn't fit.** A project keeps no result of more than 16 MiB, and a graded 24
  megapixel photo is far larger as a PNG. Such a result used to be an error; now it is stored as a
  JPEG if nothing in it is transparent. Results that fit as a PNG are the same bytes as before, so no
  stored result changes and nothing goes out of date.
- **The GPU keeps to the ordinary limits**; a larger photo is worked on by the CPU.
