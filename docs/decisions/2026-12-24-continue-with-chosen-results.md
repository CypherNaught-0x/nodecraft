## 2026-12-24 · Going on with several chosen results (#1248)

Results are ticked in a card's results, in the image viewer, in the Library's History tab and among a batch's
items. **Continue with 4** is the command `history.continue`: each result becomes a source card, a Batch collects
them, and the Batch takes over the wires the results' card feeds other cards with.

**The old wire is replaced.** With both wired, an input for one file would refuse, and one for several would run on
the result in use as well as on the chosen ones, which would be paid for without being noticed. The wires are
replaced in the same undo step as the new cards, so undo brings them back. The card the results came from, its
results and the one in use don't change. It just feeds nothing for now.

**Wires that stay are named.** The command answers `kept` with a reason, and the shell says it: a wire from one
chosen card into another, a wire from another output of the card into the same card, and a prompt that names the
card with an `@mention`, which has no wire and takes one text.

**Nothing runs, and the price is the usual one.** The command makes cards and wires only. The shell then asks the
read-only quote for the cards that take the results and says how many jobs that is and what they cost. Its button
opens the question every run asks, which shows the number of jobs beside the model. The number and the price come
from the planner's jobs, not from a multiplication here, so they are exact wherever prices are. Free cards behind
the Batch work by themselves as they do after any change to what feeds them.

**A card that feeds nothing** gets the source cards and the Batch without wires, and the shell says what to connect.
That is more use than a refusal: the choice is made, and the next card may not exist yet.

**Edits made for the result in use go on with a chosen one.** A Timeline's clips and a Layer Editor's image
layers are stored by the card their file comes from, so with only the wire replaced a trimmed clip would drop out of
the edit and the chosen takes would come at its end, whole. The same step therefore stores them under the new card:
with the same file where that is among the chosen, else with the next chosen one of the same card. That is what they do
as well when another result of the card is put in use, so a cut that ends after a shorter take does is refused by the
run in the same words. Chosen results without a clip or layer come last, as anything newly wired does. Where fewer
were chosen than the edit used, the rest show nothing. The answer names both (`edits`), and the shell says so. For
this the editors list a Batch's items as a run receives them, not one empty place for all of it. Where another card in
such a Batch has no result, its places can't be told. The edit is left untouched then, `edits`
says `unfollowed`, and the notice says to check it; guessing could put a trim on the wrong take.

**A bypassed card on the way** is looked through as a router is; the rules are in the
[decision on those](2026-12-24-bypassed-cards-and-run-from-here.md).

**What a file's header says is recorded with its card.** A model's result records how its colors are read and nothing
else, while an added file records its size and embedded profile, which the offers for a large photo and a color profile
go by. The step fills in what is missing for pictures, and keeps how the colors were read, so the card looks as the result
did. The result itself doesn't change.

**The viewer over App mode's form doesn't choose.** The form is for people who don't see the canvas, and Continue makes
and selects cards there. So the viewer has no boxes and no Continue over it, and `T` does nothing. **Send to canvas** is the
form's way there. Ticks made on the canvas are still there after the form closes.

**One value needs no Batch.** Its source card is wired in directly.

**All or nothing.** A Batch holds one kind of thing, so pictures and texts together are refused, as are a result
whose file is missing, one of another kind than its card gives now, one that is gone, and more than 32, the most
`library.attach` takes. The shell says why at the ticks, before the button is pressed. Sheets and published
Techniques are refused as a place to do this. A Technique card is a target like any other.

**A role for one file runs once for each.** Media roles of generation cards collected a batch into one job, which
for a first frame could only be refused. A role that takes at most one file in every mode of the model now
`fans_out`, as prompts do. Roles that take several files still get all of them in one job, and the answer says
`"takes": "together"`. A result that was made before from a batch of one item into such a role counts as out of
date once, since the same input is now one of a batch.

**A source card made this way remembers the result** in the node config `nodecraft.from_result`: card, result,
output and place in the list. Result details shows that result for the card while it still holds the same thing.
The record changes nothing else, and one that can't be read is ignored.

**The Batch is selected, not everything that was made.** Cards of two kinds have no settings in common, so
selecting all would open an empty Shared parameters panel over them.

**Ticks are view state**, kept for each canvas until they went on or were let go. They name values
(card, result, output, place in the list), so the same tick shows in the strip and in the viewer.
