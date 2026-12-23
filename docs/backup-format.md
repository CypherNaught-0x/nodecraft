# Backup file format

A NodeCraft backup (#182) is one `.ncbackup` file holding named entries (projects, library items
and their media) with a manifest and integrity checks, optionally encrypted. Encryption is
recommended: an unencrypted backup can be read by anyone who has the file. A lost passphrase
can't be recovered; there is no reset. `nodecraft_format::backup` reads and writes the
container. Choosing what goes in, staging a restore and publishing it are `nodecraft_engine::backup`'s
work ([below](#what-the-app-puts-in-one), [decision](decisions/2026-12-22-backup-and-restore.md)).

## Layout (version 1)

All integers are little-endian.

| Bytes | Field |
|---|---|
| 8 | magic `NCBACKUP` |
| 2 | version, `1` |
| 1 | flags: `0` unencrypted, `1` encrypted (any other value is refused) |
| *encrypted only:* 1 | key derivation: `1` = Argon2id v0x13 |
| 4 + 4 + 4 | Argon2id memory (KiB), passes, lanes |
| 16 | salt (random per backup; never reuse one with the same passphrase) |

Then the **payload**: a 4-byte manifest length, the manifest as JSON, and every entry's bytes in
manifest order.

- **Unencrypted:** the payload follows the header as is, then a 32-byte BLAKE3 hash of the
  header and payload together. This catches truncation and accidental corruption. The hash has no
  key, though, so someone who edits the file on purpose can recompute it. Only encryption detects
  deliberate edits.
- **Encrypted:** the payload is split into 64 KiB chunks. Each chunk is sealed with
  XChaCha20-Poly1305 and stored as ciphertext plus a 16-byte tag. Each nonce is the 19-byte
  prefix, a big-endian 32-bit chunk counter and a final byte, `1` for the last chunk and `0`
  otherwise. The header bytes are the associated data of every chunk. The writer never makes an
  empty last chunk, but readers accept one. Argon2id(passphrase, salt) with the header's
  parameters produces 51 bytes: the first 32 are the key, the last 19 the nonce prefix. A fresh
  salt therefore gives a fresh key and prefix, and no caller-chosen nonce can repeat a keystream
  (#385).

## Manifest

```json
{"label": "Weekly", "created_ms": 1760000000000,
 "entries": [{"path": "projects/brief.ncraft", "size": 13, "blake3": "<64 lowercase hex>"}]}
```

Unknown fields are refused.

**Paths** are relative and use `/` between components. Each component may contain ASCII
letters, digits, `.`, `-`, `_` and inner spaces. A component may not be `.` or `..`, may not end
in `.`, and may not start or end with a space. A path is at most 255 bytes and 16 components deep.
Windows device names (`con`, `prn`, `aux`, `nul`, `com0`–`com9`, `lpt0`–`lpt9`, with or without
an extension, and with spaces before it) are refused. Paths are unique ignoring case, and no path may also be a folder of
another entry. So no entry
can escape its restore folder or collide on a case-insensitive disk.

## Checks

| Check | Limit |
|---|---|
| entries | 100,000 |
| one entry | 64 GiB |
| all entries | 1 TiB |
| manifest | 32 MiB |
| Argon2id read bounds | 19–256 MiB memory, 1–6 passes, 1–8 lanes (refused before deriving) |
| Argon2id for new backups | 64 MiB, 3 passes, 1 lane |

**Writing** checks every entry's bytes against the manifest's size and hash as they stream. A
source that changed after it was listed is an error (`Conflict`).

**Reading** reports an entry complete only after its hash matches, and the backup complete only
after the end checks pass:
- for an encrypted backup, the last chunk ends exactly where the manifest says, with nothing
  after it;
- for an unencrypted backup, the trailer hash matches and nothing follows it.

For an encrypted backup, a wrong passphrase, tampering and truncation read as `Authentication`.
For an unencrypted one, a bad trailer or entry hash reads as `Authentication`, and truncation
reads as `InvalidInput`. Extra data and unsafe paths read as `InvalidInput`, and a newer version
or option as `Unsupported`. A passphrase given for an unencrypted backup is refused
(`Authentication`): an encrypted backup may have been swapped for a crafted plain one. A writer
whose entry failed refuses further entries and `finish`, so no incomplete backup looks complete.
A reader also remains failed after any entry hash, authentication, truncation, source-I/O or
destination-I/O error. Later entry reads and `finish` return the first actionable error before
further source or destination work; they cannot resume a partially consumed entry. Partial output
must be discarded. Repeated end-of-entry `None` results remain successful, but do not replace the
whole-container checks in `finish`. Hosts write restored entries to a staging folder and publish
them only after `finish` succeeds, so a failed restore leaves existing work untouched.

## Secrets

Passphrases and derived keys are never stored or included in errors. The derived key and the
cipher's key state are zeroed when dropped; Argon2id's working memory and decrypted buffers are
freed but not wiped. Key derivation takes
seconds on purpose, so hosts run it off the UI thread. Passphrases are used as typed; they are not
Unicode-normalized. Provider credentials and keychain entries are never offered as backup entries. After a
restore, connections need their keys entered again.

## What the app puts in one

**File > Copies and backups > Back up…** (`backup.create`) writes the open project as it is now, unsaved changes included,
and the person's libraries. Either can be left out. The manifest's label is the project's name.

| Entry | What |
|---|---|
| `projects/<name>.ncraft` | the project with its media and named versions, as Save writes it |
| `library/techniques.json` | techniques |
| `assets/library.json`, `assets/media/<BLAKE3>` | saved files |
| `elements/elements.json`, `elements/element-media/<BLAKE3>` | Elements and their pictures |
| `shaders/shaders.json` | shaders, every version |
| `skills/skills.json` | skills |

Settings, accounts, API keys, plugins, recovery copies, earlier saves and logs are not in it. A library
that can't be read is left out and named in the result (`skipped`), and media that is gone from the disk
is counted (`missing_media`); neither stops the rest.

**File > Copies and backups > Restore a backup…** (`backup.restore`) reads and checks the whole file into a hidden folder,
`.nodecraft-restore-*`, inside the folder chosen for the project, and only then adds anything. It
replaces nothing:

- The project becomes a new file. A taken name gets a number: `Sea 2.ncraft`. If one of several can't be
  put into the folder, those already there are taken out again.
- A technique version, saved file, Element, shader version or skill that is already here stays as it is
  here. An Element, shader or skill of the same name with other contents is added under a numbered name, also when
  it is the same skill, edited on one of the computers since.
- A technique version of the same number with other contents isn't restored. The result names it
  (`different`): add it to the library as a new version on the other computer to bring it over.
- Restored skills are turned off until the person turns them on, since they are instructions to the
  assistant.
- Libraries are added one after the other. One that fails (busy, or full) is named in the result
  (`failed`), and restoring the same backup again adds only what is still missing.

Entries the app doesn't know are passed over and counted (`unknown`), so a later version can add kinds
of entry. No entry's path is used as a path on disk. `backup.inspect` tells whether a file is encrypted
and, given the passphrase, lists what it holds without checking the contents.
