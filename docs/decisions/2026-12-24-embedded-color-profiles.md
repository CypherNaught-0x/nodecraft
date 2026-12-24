## 2026-12-24 · Embedded color profiles are applied when the reference says so

Photos from phones and cameras often embed a Display P3 or Adobe RGB profile. NodeCraft read their
numbers as sRGB, so they looked dull on the canvas and in everything made from them.

- **One place converts.** `nodecraft_format::decode_image` decodes a project image and converts it
  to sRGB. Actions, thumbnails, the viewer, layers, stills and exports all follow it, so an image can't
  look one way on its card and another in a result. The pixels after it are always sRGB.
- **The reference says whether to convert.** `MediaMeta::color_profile` names the profile in use.
  Import fills it in. An image that was already in a project has none, so its card, its results and
  their input hashes stay exactly as they were: nothing is silently recolored and nothing goes out
  of date by opening a project in a newer version. The card's menu offers "Use embedded color
  profile" for those. Taking the offer changes the reference, which is part of the input hash, so
  what was made from the image is then shown as out of date. It is one undo step.
- **Not a version bump of the actions.** The actions compute what they always did from the pixels
  they are given; a bump would have marked every image result in every project out of date for a
  change that touches a few of them.
- **An older NodeCraft** ignores the field it doesn't know and shows the image as before.
- **The file is not rewritten.** The original bytes, with their profile, stay in the project, and
  providers and exports of the original still get them.
- **The claim is checked.** A project whose reference names a profile while the file has no ICC
  block is refused, like other image claims its bytes contradict.
- **`moxcms`** (BSD-3-Clause or Apache-2.0, pure Rust, already in the tree through `image`) parses
  the profile. Only its parser is used. The conversion itself is a small table and matrix in
  `nodecraft-media`, so the browser build doesn't carry the library's much larger
  transform code.
- Profiles are capped at 256 KiB and curves at 8192 points. Lookup-table, CMYK, gray and HDR
  profiles are not applied; those images are read as sRGB, as before. An image added with one is
  recorded as `unsupported`, so that its card doesn't offer what can't be done.
