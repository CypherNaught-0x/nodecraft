## 2026-12-24 · Results in App mode are shown, played and read in the form (#1250)

**Looking isn't choosing.** A press on an older result used to make it the one its card uses, which is a change to the project: it can be
undone, makes later cards out of date and isn't allowed to someone who may only view. Now a press only looks at it, and **Use this result**
changes the project. Which result and which piece is looked at is view state, and is let go of when the results change.

**The canvas's own viewer and players.** The form draws with `card::show_video`, `card::show_audio`, `mesh_view::show` and the preview cache, and
opens the image viewer, the PDF reader, Details and Settings that the canvas has. The form is a question to egui, which lies over every
panel, so `floating::raise` names the one panel that is drawn over it and has the keyboard. A new panel that is to open over the form
goes into `over::Over`; nothing else about it changes.

**One player, with an id of its own.** `app_mode::PLAYER` is a node id no card has. One id for the whole form means one sound at a time, and
ending what plays is dropping that player. The frame that tidies up players of cards that went keeps it only while the form is open.

**A run is told in its card's words.** The form shows the message and the main action `card::states` has for the card, whatever they are. A new way
for a run to end, with an action of its own, needs nothing here. **Show details** and **Show in the queue** go back to the canvas, since that is where
the queue is. **Try again** and **Run** ask for the price as before.

**A run that fails can have made something.** A batch that ends short of its items records a result and then says why it is short (#480), so a
failure alone doesn't make the result below it an older one. `RunHost::made` says which results the run a card tells about put on it, and the form
goes by that. The form scrolls to its result only for a run that was accepted, not for a price that was looked at.

**Two columns in a wide window.** At 1280 points and more the result stands beside the form, so that a change to an input and what
came of it are seen together. Run stays below the form, where its price is about what was filled in.

**Bounds.** At most 64 KiB of a text are laid out; **Copy** takes all of it. The tiles of a result's pieces are only as many as fit in one row,
round the one shown: a row that scrolls sideways would also keep the form from scrolling to what the Tab key is on. Of more than 60 results only
those near what is in sight are drawn.
