## 2026-12-24 · Share links, people and private canvases in the app (#1237)

The engine and the relay had role links and private canvases ([share links](2026-10-22-share-links.md),
[private canvases](2026-10-22-private-canvases.md)), but the app offered only the join link, which gives
full control for good. The Share panel now makes links, and the join link is for one's own devices.

**A person's link is the usual invitation.** The form is open when a project is first shared, set to edit
for 7 days. The join link stays below everything else and says that it gives full control and can't be
taken back.

**A link's key stays in the memory of the window that made it.** The relay, the project file and other
windows know its hash and terms only. So **Copy** works until that window closes, also after stopping and
resuming, and other windows are told to make a new link. Keeping keys on disk was turned down: a lost link
costs one click, a leaked one lets someone in. A link goes to the clipboard only when a person presses the
button that says so; no command result shown in the app, notice or log has it.

**Removing someone is revoking their link.** There is no other way to keep a person out, so the panel says
what it does, and that others on that link go too. The relay tells the owners, and nobody else, which link
each person came by (its hash), so Remove takes back that one, whatever the names are. Where another
window made the link, or an older relay doesn't say which it was, Remove is off and says why. An owner's app
asks for this in its hello, since NodeCraft 0.6.0 couldn't read it. People who came by the join link can't
be removed, and nothing offers it.

**Names by the join link are self-declared.** This changes [presence](2026-10-23-presence.md), where
everyone with the room id was "Owner". `share.set_name` keeps a name in settings (`[share] name`); the
relay passes it on for holders of the join link only, and the panel marks it as chosen by themselves. A
link holder's name still comes from the link, whatever their app says. The protocol number didn't change.

**The relay says at once who came in.** Before, someone was announced with their first presence, so a person
who never moved the pointer was invisible to the owner. Now they are announced on entry, and as gone on leaving.

**Expiry is the relay's to decide.** Its clock counts, and whoever shares the project also takes a link back
5 seconds after it ran out by their own clock, so a relay whose clock is behind doesn't keep it going.

**A link taken back stays so.** A room remembers the last 1024 links that were taken back, and a relay with a
store keeps them with the room, so a window that still has one can't bring it back. A relay without a store
forgets the room once it is empty. There, a window that resumes first takes over what other windows on the
same computer revoked since.

**Techniques are as private as the canvas they come from.** A version is a copy of its cards, so publishing
from a private canvas makes a private version and `canvas.set_private` takes the versions along, both ways.
A shared card that uses a private version still shows its interface (name, ports, settings) but can't be opened
or run by others; the panel counts such cards.

**Nothing shares a private canvas as a side effect.** Restoring a version leaves canvases as private as they
are. While the project is shared live, a canvas that isn't in the project any more comes back private, whatever the version
says, as it may have been private when it was removed; the notice says so, and one switch shares it. In a live session an undo or redo that would show one is refused, for programs too; the app asks the
person, and then lets that one step through (`private_cmds::MayShare`); an editor that fills the window says to
do it on the canvas, where the question is. Showing one asks as well, since it can't be taken back. Making one
private doesn't ask in the window that shares the project. In one that joined it does, also by the join link:
it takes the canvas from the project it is shared from, and leaves the only copy in that window.

**Stopping asks while there are links.** Links outlive the session on a relay that keeps rooms, so the
question offers to revoke them first. The `share.stop` command itself still stops at once, for agents and
scripts. What was changed about links a moment before stopping is sent before the connection closes, which waits
up to a second; if the relay couldn't be reached, the app says that it doesn't know of the change yet.
