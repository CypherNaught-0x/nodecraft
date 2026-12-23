## 2026-12-22 · A backup adds to the other computer and replaces nothing

`nodecraft_format::backup` had a container and no way to use it. Moving to another computer meant
copying a project file and finding five library folders by hand.

- **It holds the open project and the libraries**: the project as it is now with its media, the
  techniques, saved files, Elements, shaders and skills. Other projects are files the person can copy; the
  app doesn't read files they haven't opened.
- **No settings file.** It names accounts, folders and servers of one computer. Keys are in the OS keychain,
  which this code never reads, so they can't end up in a backup by mistake. Plugins are installed software
  and are installed again.
- **Encrypted unless the person says otherwise.** `backup.create` refuses a call that has neither a
  passphrase nor `unencrypted: true`. A passphrase has at least 8 characters.
- **Restoring merges.** Asking "replace or keep?" for every entry is no question anyone can answer, and
  replacing loses work. What is here stays, what is new is added, and what clashes by name but differs is
  added under a numbered name. That holds for a skill that came over before and was edited since, too. The
  same backup can be restored twice without doubling anything.
- **A technique version that differs is named, not added.** Two computers can each have published a version
  2. Cards name a technique by its number, so the one here has to stay what it is; the result says which
  of the backup's weren't restored (`different`), so nobody wipes the other computer believing they were.
- **Everything is checked before anything is added.** The whole file is read into a staging folder in the
  destination, on the disk the project will be on. A wrong passphrase, damage, a full disk or a cancel
  changes nothing.
- **The libraries can't be added in one step**, since each has its own file and lock. One that fails is
  named and doesn't undo the others; restoring again fills the gap.
- **Restored skills are off.** They are instructions to the assistant, and the file may be someone else's.
- **Human only.** Agents get none of the three commands: a passphrase would pass through a conversation, and
  a restore writes into the libraries every project uses.
- **Desktop only.** The browser has no folder to restore into and no libraries on a disk.
