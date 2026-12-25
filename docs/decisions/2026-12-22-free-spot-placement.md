## 2026-12-22 · A card added without pointing at a place goes to a free spot

"+ Add node", Import folder and the Techniques, Elements and library panels all put new cards in the
middle of the view. On first launch that is where the sample card is, and every further card landed
on the one before, so it looked as if nothing was added.

They now share one rule (`app::free_spot`): the middle of the uncovered canvas if it is clear, or
else the nearest place a step of the card's own size away that keeps `layout_gap` from every card,
to the right and below before left and above, and inside the view before outside it. The search is
bounded; when nothing within reach is free, the card goes past the right of everything. The view
moves only when the card would be outside it, and then only as far as needed.

**Where a person points still wins.** Double-clicking the canvas, a quick-add key under the pointer,
a drop, a paste and a noodle dropped on empty canvas all keep the exact place, over another card if
that is where it is. New ways of adding a card without a place should call `free_spot`.
