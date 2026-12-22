## 2026-12-22 · Exported images can carry their recipe

An exported image can hold how it was made, and a dropped one can be made into cards again.

**A model's catalog version is recorded first.** Each provider job in `Generation.settings` now
keeps the catalog's id for its model and a version, so a model that changed behind the same id can
be told apart (this completes the [settings record](2026-10-20-generation-settings.md)). The
version is the first 128 bits of a BLAKE3 digest over the definition as the generation card uses
it: provider, remote name, parameters, modes and style family. Equal definitions have equal
versions on every machine, and nobody has to remember to raise a number. It also changes when
NodeCraft starts describing models in more detail, so a different version means "check the
settings", never "this can't work".

**The person turns it on.** "Include recipe" is an app setting (`[export] include_recipe` in
`config.toml`), off until someone turns it on and remembered from then on. It is not a card
parameter, because a shared project would then turn it on for someone else, and it has no command:
an agent can't turn it on. Export commands take `recipe: true` per call and default to false. The
frontend passes the setting. Agents can't run these exports today. Should one ever be opened to
them, its approval already says when recipes are included, and when a replaced image's recipe file
goes with it.

**Only listed fields can get in.** `recipe::build` names every field it stores, and takes nothing
else from the recorded settings:

- the app version, and per model call the card kind, the provider id, the catalog id and version,
  and the provider's name for the model as the catalog spells it (a recorded name is never copied:
  it can hold an account number);
- the model's own settings that are numbers, switches, colours or one of the choices the catalog
  lists. A choice fetched from an account (a voice, a style, an identity) isn't listed, so it stays
  out. Of the free-text settings only a checkpoint's name and voice instructions are stored;
- text inputs, with what looks like a web address, file path, email address or key replaced by
  `[removed]`: a prompt is the one free text a recipe needs, and people paste into it;
- media inputs by content hash and type, never by name.

The list of fields is a guarantee; cleaning free text isn't, because it goes by how things look. In
doubt it takes out more. An address or a path goes as a whole, up to the next space, since the
secret part (a query, a signature, a file's name) comes last, and its start counts after any mark
or label, not only at the start of a word. Spaces in a path, or in the address of a file
(`file://`, `smb://`), are followed while more of it or a file's name comes within three words, and
within twelve when what comes can only be more of a path (`Corp/cat.png`, but not `black/white`).
An unquoted folder's name of several words with nothing like that after it (`/Users/jane/my secret
project at night`) can't be told from the prompt, so its end stays. A password written as ordinary words can still pass, so the switch says
that the preview shows what is left, and never promises more.

Which account or server ran the job, what it billed, how long it took, card and project titles and
imported ComfyUI workflows are left out. The preview (`export.recipe_preview`) shows exactly the
contents that are stored, and says what was left out.

**Where it goes.** In a PNG it is one uncompressed `iTXt` chunk, keyword `NodeCraft recipe`,
straight after the header: the first one a reader meets, and the image data and every other chunk
stay byte for byte. Another image format gets `<file name>.recipe.json` beside it, holding the same
text. That file only ever replaces another NodeCraft recipe, never anything else, and never through
a link. When an image is replaced and no new recipe file takes its place (the choice is off, or the
result has none), the old one is removed: it would say the new image was made like the old one. The
export says so (`old_recipe`: `removed`, or `kept` when it couldn't be). When no image was
replaced, a recipe file already under the new name is never touched: it may belong to a picture that
was moved. `old_recipe` is then `left`, and the notice says that it may describe another image. Only images carry one. The
text is JSON, at most 64 KiB and 16 model calls, with `"nodecraft_recipe": 1` as its version; a
reader ignores fields it doesn't know and refuses a later version. An image is always exported,
whatever happens to its recipe, and the result says what did: `embedded`, `sidecar`, `not_recorded`
or `not_saved`.

ComfyUI writes its own workflow into the PNGs it saves. An export copies stored bytes, so that text
is still in the file whether or not the recipe is included, as before. The preview says so, for
every kind of text it finds and also when that text is too large or damaged to rebuild from. Other
formats can hold text too (ComfyUI writes its workflow into a WebP's EXIF data), but only PNG files
are read, so for the others the preview says that it didn't check.

A deck's slides and the tiles of **Split into grid** are new pictures drawn from others: how their
source was made isn't how they were, so they carry no recipe, and none of the text the source held.
A recipe file already under a slide's name follows the same rule as beside any other image.

**A result cut short has no recipe.** Its settings ask for the whole, so they don't say how this
part was made. A provider that stops early says so, and the result keeps that with its settings
(`cut_short`), also when it was held first and recorded later. The image is exported, and the
notice and the preview say why there is no recipe.

**Busy storage is waited for.** A large import can hold the project's storage for a while. Reading
or exporting an image then waits as every export does, and says to try again after that. The
preview says `busy`, with **Check again**, and never that the file couldn't be read.

**Reading is hostile input.** Only chunks before the image data are looked at: 256 at most,
lengths and checksums checked, with one size cap over all of them that holds for inflated text too,
so a small compressed bomb stops at the cap. JSON is depth-limited, and counts and names are
checked. Rebuilding goes through the same doors as working by hand: the model must be in this
catalog, each setting must pass the model's contract, and an input is wired only when the project
already has that file. What can't be restored is said. A ComfyUI workflow becomes the card
`comfy.workflow.import` makes, checked against the server's nodes. Nothing is fetched and nothing
runs, so nothing is spent until the person runs the cards.

**The picture lands first.** A dropped PNG is still added as a picture, and "Rebuild as cards" is an
offer beside it, because most people who drop a picture want the picture. Each canvas has its own
offers. One drop offers eight at most and says how many more there were. A sheet can't hold the
cards, so a recipe file dropped there says to use a canvas.

A signed provenance record (C2PA) is a different promise (who made it, provably) and isn't part of
this.
