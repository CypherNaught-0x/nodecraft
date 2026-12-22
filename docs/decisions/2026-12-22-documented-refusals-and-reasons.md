## 2026-12-22 · Documented refusals release the reservation, and providers' reasons are shown (#631)

- **What proves a refusal.** Only the reply to the paid request itself, at a status the provider
  documents for a request it doesn't take, with that provider's own error body parsed. The table is
  in [`providers.md`](../providers.md#submission-certainty). A status alone is never enough: a proxy
  or gateway answers with the same numbers. A 5xx, a redirect, an unreadable body and a lost reply
  stay possibly billed and are never sent again on their own, even at a provider that says it
  doesn't bill them, because a wrong guess there costs the person money and a kept reservation
  costs them nothing real. This widens the rule in the
  [Seedream record](2026-10-18-seedream-local-delivery-and-resource-limits.md), which held every
  HTTP reply uncertain, and the one in the [Runway record](2026-10-24-runway-video-tasks.md),
  which held every error after sending uncertain.
- **fal's 422 is not a refusal.** It comes from the model, after the queue took the job, and fal
  says such a request may be charged.
- **Reasons come through one filter.** `reason::said` cuts a provider's message short and drops it
  whole if it holds the key, a signature, or anything that looks like a token or encoded data, since
  cutting out only the part that was recognised could leave the rest of a secret. Any other link
  becomes "(link)": providers point to their help pages, and the words around the link are what the
  person needs. A shortened key counts as the key: `reason::repeats` compares the text with the real
  one, so it can catch `sk-ab***wxyz` without hiding messages that merely contain dots or stars, and
  it allows the public words an issuer starts its keys with. Adapters pass it only documented
  message fields, never the body. This replaces "diagnostics never include provider messages" in the
  Runway record for rejected requests. A failed Runway task keeps NodeCraft's own wording: Runway
  asks that its text not be shown.
- **Pictures fal's safety filter blacked out are dropped.** fal returns them as ordinary black
  images. Only an explicit `true` in a list as long as the pictures counts, so a change on fal's
  side can't lose a paid picture. A job whose every picture was filtered ends as blocked content;
  it may still have been charged, and is not run again.
- **A cause proves a refusal only when it answers the create.** Blocked content, a wrong key or
  missing credit reported about a job the provider already took says nothing about whether it was
  billed: the filter may have withheld a finished result, or only the status check was refused. Such
  a job counts as possibly charged (`JobView::may_have_been_charged`), so "Retry failed" leaves it
  out. The same goes for blocked content in the reply of a service that answers at once, unless
  the adapter proved a refusal: that reply may come after the model ran. ModelArk's `Output…`
  content codes are such a verdict on a finished picture, so they prove nothing. An adapter tells
  its error wording which request a reply answers (`reason::About`), so a refused status check never
  says "add credits, then run again" about a job that is still running.
- **Kling's `external_task_id` is a reference, not idempotency.** Kling now documents it for images
  as well, so every create sends it. Kling says it must be unique within an account but not what a
  repeated one does. Nothing relies on it: a create is never sent twice. This corrects the
  [Kling record](2026-10-23-kling-adapter.md).

Not checked live: none of this was run against a paid service. Where a provider's reference
doesn't show an error's body (fal's 401 and 403, Replicate's 422), the shape follows observed
replies reported elsewhere, and a body of any other shape keeps the job possibly billed.
