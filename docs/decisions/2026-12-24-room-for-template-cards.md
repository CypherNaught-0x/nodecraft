## 2026-12-24 · A template's cards are arranged when it is added (#1254)

The bundled templates were published while a card was at most as tall as its first rows: 43 of the 73 had
cards on top of each other by the time cards grew to the height of what they show, and some had a wire that
ran backwards. Their files can't be corrected. A published version is immutable: its path holds the hash of
its bytes, the index records that hash and the owner signs the index. A better arrangement is a new version
in the templates repository, with canvas IDs of its own, for every template, and what a person downloads
later may again be from before the next change of the cards.

So `template.add` makes the room. A canvas that came as `compact`, or without a say, is made `roomy` and
arranged as **Tidy up all cards** does, in the same undo step as adding it: along its wires, its groups fitted
round their cards. One without wires or groups keeps the rows it was saved in, further apart, since that order
is all it has. The window says how tall the cards will be (`templates::arrange::CardSizes`, a host resource);
without one, as in the CLI, each gets the room any card of its sort needs.

What this doesn't touch:

- a canvas saved as `roomy`. Its author arranged it for tall cards, so a template published from now on opens
  exactly as it was saved. Author new versions that way;
- a published Technique, which is pinned as it is, and a generation sheet, whose cards are in its rows.

`every_template_opens_with_its_cards_apart_and_its_wires_running_to_the_right` opens each bundled template in the
window and measures its cards as they are drawn.
