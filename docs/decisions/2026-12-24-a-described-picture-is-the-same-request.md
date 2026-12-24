## 2026-12-24 · What a file is known to be doesn't make another request (#1248)

A job that was lost, or a held result, is found again by a digest of what it asked for (`JobRequest`). It
hashed each file's whole reference. A model's result says little about its picture, and the source card made
from it by Continue says how large it is, so a job kept before Continue wasn't recognised after it, and the same
picture was bought twice.

- **The digest takes a file's hash, its MIME type and what was chosen for it**, not what describes it. A provider
  gets the bytes, the type and the role, and nothing else of a reference (`JobInput::Media`).
- **`MediaMeta::choices` says which is which**, and names every field, so a new one doesn't compile until someone
  decides. New parts of a request itself (a role, a parameter, an output) are hashed as they are.

  | Field | | Used before sending for |
  |---|---|---|
  | `width`, `height` | description | whether a source video's frames are large enough to edit; the offer to reduce a photo |
  | `duration_ms` | description | a mode's length limits; the price of editing a video by the second |
  | `page_count` | description | a mode's page limit; the price of reading a PDF |
  | `sample_rate`, `channels`, `vertices`, `triangles`, `has_alpha`, `bits_per_channel` | description | nothing; shown |
  | `color_space` | description | the offer to use an embedded profile |
  | `color_profile` | choice | how the colors are read; one that converts nothing counts as none |

  What is known can still refuse a job or change its price. It doesn't change what a job that was already
  sent asked for.
- **Digests saved before this still match.** The saved form is the same. `Asks` compares a kept request with
  today's digest, and with the two an earlier version may have saved for it: of the reference as a result has it,
  and as it is now. Each of them is of the same file with the same profile, so no other request can match.
- **Two cases are not covered**, both of jobs kept by a development build between 0.6.0 and this change. They are
  bought anew. No release saved such digests.
  - A file kept with a full description, asked for again with a different one.
  - A request with several files of which only some were described, such as a model's bare result as the first
    frame and an imported picture as the last, asked for again once all of them are. The two earlier digests are
    of all files as a result has them and of all as they are now, not of a mixture.
