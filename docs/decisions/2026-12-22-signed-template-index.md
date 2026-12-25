## 2026-12-22 · The template index can be signed, with a serial against old copies

[Template updates](2026-11-03-template-updates-verified-cache.md) left two things for when a key
exists: signing the index, and refusing an old signed index sent again.

- **The serial is in the signature file.** `index.json.sig` is 8 bytes of serial (big-endian) and
  64 bytes that sign `NodeCraft templates index v2\n`, the serial and the index. Putting it in
  `index.json`, as that record proposed, would need a new `schema_version` there, which every
  released app refuses. Nothing was ever signed as v1.
- **A lower serial than the one held is refused**, and what is held stays, also after a restart:
  the cached index's signature is checked again and gives its serial. *Clear downloaded* forgets
  it with the rest of the cache.
- **The serial is the time of signing,** or one more than the last if that is later, so the
  publishing job has nothing to remember.
- **Its own key.** `packaging/template-index-key.pub` holds the public keys; the private one is the
  templates repository's secret, not the update feed's, whose reach is much larger.
- **No key is in the build yet.** Only the owner can create it and store the secret. Until then
  updates work as before, trusted for the repository they come from.
- **Sign first, ship the key after.** An app with a key refuses an index without a signature.
  The steps are in [Releasing](../releasing.md#signing-the-template-index).
