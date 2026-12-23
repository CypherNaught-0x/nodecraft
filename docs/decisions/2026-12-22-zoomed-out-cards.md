## 2026-12-22 · A zoomed-out card shows an overview, not a blank body

Below 55% zoom (`card::BODY_MIN_ZOOM`) a card's controls are too small to read, so the body was
left out and the card was a blank rectangle under its title. "Fit all" on a board of any size
ends up there, which made the view meant for finding your way around the least informative one.

`card::overview` now fills that space with what still reads at that size:

- a thumbnail of the card's image (the first one, for a gallery), or else
- the card's kind, under a bar in the colour of what it makes, and whether it has a result
  ("Has a result", "No result yet") when it is one that runs.

Its words, like the title, keep 9 screen points at any zoom, and so do the run status and stale
badge under the card. What no longer fits is left out rather than shrunk or spilled over a
neighbour: first the state, then the kind, leaving the bar.

**It takes no input.** The decision of 2026-12-18 (#1114) stands: a control too small to aim at
isn't offered, so clicks and drags on an overview are the card's, and it adds nothing to the
accessibility tree beyond the card's own name.

**Videos, sounds and 3D models show their kind here, not a picture.** Their players decode ahead
and hold memory per card, and an overview can have a thousand cards on screen. Images come from
the preview cache, which decodes the smallest size (128 px) and is bounded.

**Since changed:** the picture fills the card and the name lies on it; see
[a card's state is on the card](2026-12-22-a-cards-state-is-on-the-card.md).
