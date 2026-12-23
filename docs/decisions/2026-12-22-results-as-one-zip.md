## 2026-12-22 · Results are saved as one ZIP on every platform (#1224)

Saving many results at once needed a folder, and folders are written only on macOS and Linux
([workflow saves](2026-10-27-workflow-result-saves.md)). Windows and the browser had no bulk export.

- **A ZIP is the folder export in one file.** `export.results_zip` and `export.node_zip` use the folder
  exports' own selection, file names, numbering, manifest and recipes. A change to either changes both.
  The card's collision setting has no folder to look at, so it applies to results that get the same name.
- **One writer.** `nodecraft_format::media_zip` is the timeline archive's writer, moved out and shared.
  Project files are ZIPs with their own layout, which the app reads back, and a backup isn't a ZIP; both
  keep their writers. Media is stored, not compressed again; dates are fixed, so the same results make the same
  bytes.
- **Names are safe on any system.** Entries use `/`, never `..`, a drive, a device name or two names that
  differ only by case. A card's subfolder keeps its name as a folder export would write it; only what
  some system refuses is changed: `< > " | ? *`, dots at the end and device names. Each name may have
  255 bytes, as on disk, and a longer folder name is refused before anything is written.
- **All or nothing.** A folder export keeps what it finished when it is cancelled. A ZIP is written beside
  its destination and moved there when complete, so a cancel, an error or a full disk leaves an existing
  file as it was. One result that can't be read is named in the outcome and the manifest, and the
  others are saved.
- **No limit on the desktop, 256 MB in the browser.** The desktop streams from the asset store and writes
  ZIP64 when needed. The browser holds the file in memory. The plan says `limit` and `fits`, and the window
  says it before anything starts.
- **Only a person writes.** Agents get the plans, as with folders. `export.local_run` has no ZIP twin:
  its only caller names each result itself, and `export.results_zip` takes the same targets.
- **The window previews first.** It asked for the folder before showing what would be saved. With two places
  to choose from, the choice comes last.

**Folders on Windows stay refused.** The Unix writer opens every folder relative to the one before it,
refuses links and renames within the folder it holds. Looked at for the same on Windows, without `unsafe`
here:

- `cap-std` / `cap-primitives` (Apache-2.0 or MIT) is the candidate. It opens files relative to a held folder. It
  renames by full path, and holds folders without delete sharing so that they can't be moved meanwhile. It
  checks for links after opening. Its README names no security audit.
- `fs_at` (Apache-2.0) opens, creates and unlinks relative to a folder, but has no rename, so a file can't
  be staged and then moved into place.
- `rustix` has no `fs` module on Windows. `openat` wraps Unix calls. `pathrs` is Linux only, and MPL or LGPL.

Using `cap-std` means a second writer for a rule about hostile folders. It should be written and tested on a
Windows machine; until then the ZIP covers the need.
