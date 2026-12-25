## 2026-12-24 · Bypassed cards, and running from a card on (#1258)

A card can be left out of runs without taking it off the canvas (`node.bypass_set`), and a run can start at
chosen cards (`run.from_here`). Both are read by the planner, so every way to run and to price has them: the
app, live recompute, `run.*`, the CLI, MCP and the agent.

### What a bypassed card does

It is resolved away as a router is (`exec::routing`): in no plan, quote or run, never sent, never billed, never
out of date itself. What it feeds reads what is wired into the input it passes on, through any chain of
bypassed cards and routers.

**Which input goes to which output** is one fixed rule, `nodes::bypass::passages`, which the planner and the
dots on the card both read:

- Only inputs with a wire count, from the top.
- Each output, from the top too, takes the first of its type that no output above it took. When all are taken it
  takes the first again.
- A port called `mask` pairs only with another one called that: a mask isn't a picture to go on with.

An input passes on everything wired into it, in its order: lists stay lists and a batch still fans out after
it. Where that is several values and the next input takes one, the run is refused and names the card.

**Nothing to pass on.** An output without such an input gives nothing. A run of what it feeds is refused with
both names ("“Grade” gets nothing from “Dune”, which is bypassed and has nothing to pass on."), even where the
next card could run without that input, as a result made without it is not what was asked for. The bypassed card
and the one that waits both say so before a run.

**Which cards have the switch:**

| Card | Bypass |
|---|---|
| Generation, ComfyUI workflow, every action (Layers, Timeline, Mask and Shader included) | yes |
| A Technique's card | yes, as one card: its version isn't opened and nothing in it is priced |
| A card whose kind isn't installed here | yes: it is a way to go on without it |
| Sources, folders, Elements | no, they hold what a person put in; take the wire off |
| Router, Batch | no, they only pass values on |
| Export, Deck, Note, comments, fields | no, a run never touches them |
| A sheet's rows | no, a row is run by choosing it and nothing follows it |

A file that sets the switch on one of the others, or on a sheet's row, changes nothing. A mentioned text card that is bypassed gives
the text it passes on. Ports, wiring rules, the model picker and the parameters treat a bypassed card as if it
were on, so switching back never finds a wire gone.

**Clips and layers stay with their card.** What comes past a bypassed card still counts as that card's (the
nearest one to the card that reads it): a Timeline's clip and a Layers card's layer are stored for the card on the
wire, so their trims, order and places hold while it is bypassed, and an edit made meanwhile holds afterwards. A
prompt's mention works the same way.

**Masks.** A mask is checked against the picture a run would read: what comes past the bypassed cards before it,
with the margins of an Expand card only while that one is on. Bypassing a Crop, or an Expand card with margins,
therefore marks the mask as reshaped, and a run that uses it waits until the strokes are kept or fitted, as when
an image changes shape ([masks](2026-10-22-mask-binding.md)). Switching alone never touches the mask, so switching
back needs no answer. Strokes that are painted or fitted while an Expand card's margins are bypassed carry the
`margins` they are placed in, and only those do; NodeCraft 0.6.0 refuses a mask that has them.

**Results.** The switch is no part of any input hash. What follows a bypassed card has another hash because it
reads something else, and has its old one again when the card is back; projects without a bypassed card keep
every hash. For a Timeline and a Layers card the hash also says which card an input came past, as another clip's or
layer's edits would apply to it without that card on the wire.

`node.bypass_set` also looks through the histories of the switched cards and those after them: one that holds a
result of exactly what it reads now shows it again, in the same undo step. Comparing with and without a card
therefore buys each side once. A reselected result was the card's own; no other card's is taken.

A card can hold several results of the same inputs (another take of a prompt), and what follows was made from one
of them. Where the histories alone don't say which was shown, a bypassed card keeps it in its config
(`nodecraft.bypass.shown`: card, input hash, result, newest result; at most 512), so switching off brings back exactly
what was there. Nothing of it stays once no card is bypassed, and a published version never has it. Switched on again after
that, a card with several takes shows the one most of the cards after it have a result from, the newest where that
is no help. Rejected: always the newest, which showed another picture than before and left what followed to be paid
for again.

**A run that is still going** when a card before it is bypassed records its result as any other, on the side it was
started for. Switched back, a result that came since and was made from just what the card reads again is shown, also
where the one shown before was out of date: it is paid for, and it is what the card would show without the switch. A
part of a batch counts too, so only the rest is bought: also one of a card's very first run, which nothing remembers
as it wasn't shown before the switch, and which is found in the card's history. A result that lacks less goes before
one that lacks more; of those that are alike the newest is shown, unless another of them is in use. That is what the
newest result of then is remembered for.

A result that comes for the side that isn't on any more joins the card's history without being shown, when what the
card shows was made from exactly what it reads now. Taking its place would only put the card out of date, and what is
there already would be paid for again. The rule asks for nothing but that, so it also holds where somebody changed a text
and changed it back while the run was going, and for a result that comes after a restart. In all other cases what
comes is shown as ever. So is a held result that somebody keeps by hand (**Keep result**).

Results kept aside and jobs whose answer was lost go by what was asked for, so either side finds its own again.

**Going on with chosen results** ([#1248](2026-12-24-continue-with-chosen-results.md)) looks through a bypassed card
as it does through a router. The Batch is wired into the bypassed card, the jobs and the price are those of the cards
that take what it passes on, one for each item where they take one file, and clips and layers go on under the bypassed
card's name. Chosen from the bypassed card itself, the results take over its own wires. Where nothing takes them
because of the bypass, the notice says so and shows the card.

**Reduce and Convert for editing** look past a bypassed card at what comes into it, never at what it last made and
never through one that passes nothing on. A converted video goes into a bypassed card only if that card and all that
follows it edit video: a bypassed model takes the original again when it is back.

**Techniques.** A card bypassed inside a version is part of that version and stays so wherever it runs. A bypassed
card can't be an output or stand for an input when publishing, as its result isn't the one the Technique would
give; the draft suggests the card before a bypassed last step. An upgrade keeps the switch of the placed card.
Taking a bypassed Technique's card apart is refused, as its cards would run. A form in App mode says that its card
is bypassed.

### Files and sharing

The switch is `nodecraft.bypass` in a card's config. NodeCraft 0.6.0 keeps config it doesn't know, so it would
open such a project, show the card as an ordinary one and **run and bill it**. A project with a bypassed card is
therefore written with number 5 ([storage](../storage.md)), which 0.6.0 refuses with "unsupported project format version;
use a compatible NodeCraft build". Switching every bypass off writes the old number again. Projects that never
used it stay readable by 0.6.0. A sheet's row with the switch set doesn't raise the number, as it means nothing there.

The technique library is a file of its own that all projects share. It is written as version 2 while a version in it
has a bypassed card, and as 1 otherwise. 0.6.0 refuses a library with version 2 as a whole and leaves the file alone:
its other Techniques can't be placed from there until that version is removed here. Projects bring their own versions
and aren't affected.

**Known gap: recovery after a crash.** The recovery journal has the number the project had at its last checkpoint. A
bypass switched on after that is in a later entry, which 0.6.0 replays. Only this order meets it: a crash of this
build before its next checkpoint, then opening the recovered project with 0.6.0. The card is then shown as on there,
and a run names and prices it before anything is sent. This build reads the switch back as it was.

A shared canvas needs no new protocol version. A person on 0.6.0 keeps the switch through their own edits; their
window shows the card as on, and a run there names and prices it before anything is sent. Who may edit may switch.

### Run from here

`run.quote` and `run.start` have a mode `from_here` with `nodes`. It runs:

1. the chosen cards, up to date or not, as with **Run** on one card;
2. every card after them that this puts out of date, or that already was or never ran.

A chosen card without work of its own (a source, a router, a batch, a bypassed card) stands for what follows it.
**What follows a card** is what reads something of it, by a wire or a mention, past routers and bypassed cards. What
comes into an input that a bypassed card doesn't pass on goes nowhere, so a card that mentions the bypassed one doesn't
follow from there. This run, a run of the whole canvas, one that
[goes on after a failure](2026-12-24-cards-between-go-on-too.md) and the switch itself all ask
`nodecraft_exec::planner::Links`, which is built from the inputs the plan reads.

**Nothing before the chosen cards runs.** Their results are used as they are. The quote lists in `reads` which of
these are out of date, and the price dialog and the CLI name them; one that is missing blocks the run and is named
too. That also holds for a card beside the chosen ones that feeds something later in the run.

The rest is what the other runs do, on purpose: a result that can be reused isn't bought, a batch with a partial
result runs only what it lacks, cards after a batch that the run itself feeds are named as waiting, a card that is
running keeps the start button off, a held paid result is named, and the exact price is accepted by token, so an
edit in between starts nothing.

Rejected: running stale cards before the chosen ones too, which is `with_upstream` and exists. Rejected: refusing a
run because something before it is out of date, as using what is there is the reason to start in the middle.

### In the app and the CLI

Cmd/Ctrl+B switches the chosen cards, off only when all of them are bypassed. Cmd/Ctrl+Shift+Enter runs from them, also
from a prompt that is being written. Both are in the card's menu and the palette; bypass is on the card's toolbar
and Run from here in its run settings too. `nodecraft-cli` has `--from-here` and `--bypass <id>`; the latter holds for one call and
doesn't change the project file.

The dots join each input to the output it is passed to and are drawn only where a wire comes in, so a card that
passes nothing on has none. This replaces "from the first input to the first output of the same type" of the first
drawing. Far out the card is a dashed outline, on the minimap a plain one.

### Size in the browser

The first version added 100 kB to the browser module, more than its budget had left; this one adds 56 kB. Of these,
13 kB are for masks, clips, layers and the results shown before, about 4 kB for chosen results and converted videos
that go past a bypassed card, and 6 kB for one rule of what follows a card, every paid part being found again and
naming in the window what stops a run. The last 2 kB came with the merge: one question for a missing key and what
else is in the way, and which outdated results come past a bypassed card. Most of the difference is `collect()` into a `BTreeMap`: each one brings its own
copy of the sorting code, 3 to 4 kB, even for a map type that exists already. `extend` on an empty map inserts one by
one and shares that code. The maps here hold one entry per card at most, so it costs no time that matters; code that
runs for a canvas uses it.
