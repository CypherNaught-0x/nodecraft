## 2026-12-22 · A card's ports sit in rows under its title, and the title is inside the card

Ports were spread over the side of a card, without names. Half way down the side is another place for each
height, so a result, a setting or a longer prompt moved them and bent every wire. What a port took could only
be read by hovering it.

**A port's place counts from the card's top.** The title row is the first 36 points, then every port has a
row of 24: input 1 beside output 1, input 2 beside output 2. `noodle::anchor` is `top + 52 + 24 × index` and
is the only place that knows; the dot, what takes the pointer, the end of a wire, the keyboard's connections
and the comments pinned to a card all ask it. The row names the port and says what is wired to it: up to
three pictures and how many more, or the name of the card it comes from. What a card holds begins under the
last row. A card without ports has no empty row for them; keeping one would have put every card's body at the
same height, but on a note it read as something missing.

**`world_rect` is now the whole card.** This replaces the first part of
[a card is one solid object](2026-12-22-a-card-is-one-object.md), where the title was painted above the
rectangle everything else went by. There is no second rectangle for "the card with its title" any more.

**Saved positions keep their meaning.** A node's position is still where the part under the title used to
begin, so a card's rectangle starts `card_lift` (18 points) above it, inside the space that was always kept
free for the title. `card::place` turns a position into a rectangle and `card::position` turns one back; use
them rather than `node.pos`, which is not the card's corner. No file changes by being opened.

**On a saved canvas no card reaches lower than it did.** The rows need room that the cards on those canvases
don't have below them. `Metrics::size` therefore caps the new height at the old one, with the old spacing of
ports in it, plus the lift; the picture and the prompt give way first, then the rows scroll. Two cases are
taller on screen: a card from a plugin of another version, when it is so low that **Update card** would be cut
off, and a card whose migration would add inputs, by the rows of those inputs.

**A collapsed group is not a card.** Its header is one line, so its wires stay spread over its side as they
were (`fields::anchor`).

**A wire let go over the row of a free input goes to that input** if it takes it. Anywhere else on the card it
is still the first free input that takes it. The names invite aiming, and landing in another row than the one
under the pointer would be a surprise.
