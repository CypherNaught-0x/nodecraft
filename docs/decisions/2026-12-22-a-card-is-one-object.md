## 2026-12-22 · A card is one solid object, title row included, and the selected one lies on top

A card was a rectangle barely lighter than the canvas, with its title in small capitals floating above it. It
read as a form on a page rather than as a thing one can pick up. A selected card could also lie under its
neighbour: it was painted last, but egui orders card layers by when each was first seen, so painting order had
no effect on what lay on top.

**The title row is painted in the space above the body.** The geometry stays: `world_rect` is still the body,
ports and wires still go by it, and saved positions mean what they meant. The row takes `outer_insets`, the
space every caller already kept free for the title, and 8 points of the body's 16-point margin.
`card::object(body, zoom, tokens)` gives the whole card; whatever is drawn round a card (rings, the tag
filter's outline, a drop target's) goes round that. Moving the title into the body, with rows for the ports,
is a later change of geometry of its own.

**Under 55 % zoom there is no title row, tile or shadow.** A title keeps its size on screen, so far out a row
for it would be taller than the card under it. Shadows are also the dearest part to paint, and that is the
zoom at which a thousand cards are on screen.

**Selecting a card raises its layer once.** `raised` remembers which selected cards have been to the front, so
order isn't fought over every frame and a card that is let go stays where it is. A card that comes into view
for the first time arrives on top of all others, so the selected ones are raised again then. A card's layer id
comes from the canvas's layer and the node, not from the `Ui` that draws it: under an open menu another `Ui`
does, and cards would have changed their order whenever a menu opened. Anything that asks which card is on top
reads the order of the layers (`card::layer`), and never the selection.

**See-through means bypassed, and nothing else does.** `card::bypass` draws the whole state by handing the
rest of the card another set of tokens, so no other part of a card needs to know about it.
