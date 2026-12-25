## 2026-12-22 · A card shows the price of its run, from the read-only quote

The run button said nothing about money: one had to press it to see a price. It now carries the price, and
that must never be a different one from what the confirmation asks for, nor cost anything to find out.

**The same request, the same quote, the same words.** `app/price_cache.rs` asks for the run the button makes
and reads the answer with the confirmation's own `Quote`, so "up to", "so far" and an unknown price are said
exactly as it says them. A run that is blocked has no price and shows **Price not known**, not **Free**.
Pressing the button quotes afresh and asks; what a card showed is never handed on.

**Priced as if its provider were set up** (`run_cmds::quote_ahead`). A run is routed to its provider only when
it is asked for, because that reads a key and may start an adapter. `run.quote` refuses an unrouted card, so
every card would have said **Price not known** until its first run. `quote_ahead` is the same quote over a
stand-in for each provider that is missing, made from the settings alone: its id, its custom address (a free
model is of unknown price there) and whether its ComfyUI is hosted (which bills time). It reads no key, changes
nothing in the session and gives no token, so no run can start from it. A test holds it to the answer of
`run.quote` with the real adapters in place. A provider the settings refuse, and ComfyUI without a server, have
no price.

**Never `run.estimate`.** That command sends a card's inputs to its provider. A by-usage card says **Price not
known** until a confirmation has asked; when that closes, the cards in sight are quoted again and show what it
learnt.

**One a frame, and only when it can be seen.** A quote reads the whole document. So nothing is quoted until
the document has been left alone for 250 ms, while a pointer is held down or while a confirmation is open;
then one card a frame, the selected ones first. Only cards that drew a run button inside the view count, which
leaves out those off screen and everything under 55 % zoom. Once each has its price no further frame is asked
for.

**A price outlives an edit it doesn't depend on.** Prices are kept by document revision and card, and dropped
when the canvas, the project or the catalogue changes; a new routing, which every change of a key, a server or
an address brings, has them asked again. Any edit would also have blanked every price for a
moment, moving a card included. So a price is stored with a hash of what it was worked out from: the card and
everything that feeds it, by wire or by mention, without titles and positions. While that is the same the old
price stays until the new one is there. Two kinds of card have no such hash, because their price may depend on
anything in the project, and are blank meanwhile: those that reuse identical results and those that name an
Element.
