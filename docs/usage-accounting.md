# Usage accounting and historical ownership

`UsageLog` retains exact reported project/session totals separately from admission totals.
An old unmarked log can contain a positive named open charge and earlier-session spend
without enough evidence to decide which owns the open amount. This is uncertainty about
historical session ownership, not a claim that provider execution or billing is unknown.
Loading preserves that log
for inspection; settling or releasing the uncertain provider/key returns an error. It does
not guess ownership from the amount or promote an uncertain entry during save/load.
Unrelated established charges remain usable. Session admission adds the original uncertain
open costs to the named reported total and clamps that upper bound to project spend.
Project admission uses exact project spend. `budget_view` exposes both values explicitly.

Wire marker 1 means established ownership. Marker 2 additionally retains group evidence and
uncertain identities, including entries evicted from the ordinary FIFO. The original named
floor plus established open charges must remain covered. Cross-group evidence for one
currency must agree. A marker-2 file cannot be loaded by the older strict wire reader, nor a marker-3 file by a
marker-2 reader.
`write_csv` exports ordinary listed entries; `write_quarantine_csv` separately exports retained
uncertain entries, including those outside the FIFO. Neither export invents a currency or
turns an unknown cost into zero.

A person can resolve a group after checking their own provider records (#325):
`usage.ownership` lists the groups, then one group's evidence, totals and charges with a token;
`usage.reconcile_ownership` (human only) states which total holds each charge, as a default
holder plus at most 1,000 exceptions. A large group is decided in stages: `only` lists at most
1,000 charges for one stage, the rest stay quarantined under the same evidence, and each stage
is reviewed against a fresh token. The decision is refused when the token is stale, when
named-held charges exceed the named total at import, when earlier-held charges exceed what the
earlier total held at import or holds now (less what folded sessions' listed charges need
from it), or when the named total would not cover its open charges. `dry_run: true` reports the
record and resulting totals first. Earlier-held money moves to the named session with the project unchanged; the charges
become established and settle or release normally afterwards. Reconciliation itself settles
nothing. Marker 3 adds the immutable audit records, one per stage. On load, a group's stages
carry its evidence unchanged, their named-held sum stays within the named total at import (the
group's named floor shrinks by it while the rest is quarantined), and the staged charges plus
the still-quarantined ones equal the open amount at import, each charge once; see
[the decision](decisions/2026-10-18-ownership-reconciliation.md).

In the desktop app, "Review quarantined charges" in the palette opens a panel for this (#362).
It lists the groups, shows one group's evidence, totals and charges, and requires a preview
before Confirm is enabled. The run host applies a confirmed decision to a copy of the usage log
and saves the copy in the run journal before the live log takes it. A failed save therefore
leaves both unchanged, and the same review can be confirmed again. See
[the decision](decisions/2026-10-20-ownership-host.md).

A reconciled charge is established again, but no run is left to settle it: the run that held it
ended in an older NodeCraft. A person states its outcome after checking their provider's records
(#332). `usage.unsettled` lists these charges, each with a token over the charge as reviewed;
`usage.resolve_charge` (human only) records it as `settled` at the billed amount, as an actual
charge, or `released` because it was never billed, which takes it out of the totals. Releasing
an unresolved charge is allowed here, unlike the automatic path, because a person confirmed it.
A changed charge is refused as stale, and `dry_run: true` reports the session and project totals
afterwards. Each decision is final and kept as an immutable audit record (marker 4), at most one
per reconciled charge. A charge a saved run still follows is refused, since that run settles it
when it resumes. The desktop lists these charges below the quarantined groups. See
[the decision](decisions/2026-10-20-charge-resolution.md).

An ordinary charge can stay **unresolved** too: a 401/403/400 after the request left, a lost
reply or a run given up on after its retries doesn't prove the provider didn't bill it, so its
estimate keeps counting toward the caps. Nothing settles or releases it from an error kind,
status or timer. A person checks their provider's records instead (#298): `usage.unresolved`
lists these charges (unresolved, established, and not on the reconciled path above), each with
a token over the charge as reviewed; `usage.resolve_unresolved` (human only) records it as
`settled` at the billed amount or `released` because it was never billed, with an optional
note of what was checked. A changed charge is refused as stale, a decided one is not offered
again, and `dry_run: true` reports the totals afterwards. The run host refuses a decision while
any run is waiting or going, while a restored job is followed, and for the charge of a job that
waits for its project or provider to be followed, since that would settle it itself. A job that
is only kept in case its card runs again doesn't hold the decision up: deciding its charge lets go
of the job, and the card's next run buys a new one. The decision is
saved in the run journal before the live log keeps it. The newest 10,000 decisions are kept as
immutable `billing_resolutions` audit records; a log without any stays readable by older
NodeCraft. In the desktop app the same review panel lists them under "Charges that may have
been billed". See [the decision](decisions/2026-10-28-unresolved-charge-resolution.md).

Unknown-price jobs reserve metadata capacity before invoking the provider. A non-cloneable
permit captures a live ledger identity, exact provider/key, metadata and one serial. Its
lifetime owns the admitted slot; ordinary mutations cannot steal it. Dropping a permit only
marks abandonment. The next ledger operation reclaims its slot. Cloning/loading a ledger
creates a new live identity and omits active holds while retaining finalized actual entries.
Replacing the object behind the same shared lock therefore invalidates old permits.

Finalization moves admitted metadata into an inline actual entry without allocating, on
success or typed failure. It uses checked integer arithmetic rather than allocating general
errors. Ordinary transactions may later fold finalized entries into the base representation.
All totals, ordered entry iteration, serialization and exports include finalized entries.
Logical limits bound retained entries, text, pending identities and metadata shells; these
are not allocator-RSS or whole-pipeline out-of-memory guarantees. Native-only dev tests use
the exactly pinned MIT/Apache-2.0 `allocation-counter` 0.8.1 safe measurement API. Its installed
global allocator counts per thread; a parallel-allocation control checks test isolation.
Production and wasm dependency graphs do not include this instrumentation.

`ProviderRunner` delivers the original `Completed` once in `CompletionDelivery`, with an
explicit accounting result. An accounting failure retains the output and original hold,
then reports a non-transient scheduler failure. A supplied retry capability performs only
accounting against that captured identity/report: it never invokes a provider, restarts a
scheduler job or redelivers output. A currency mismatch is a failure, not an estimated-currency
actual charge. No reported or estimated cost is explicitly unknown, not free. A job whose
provider reports tokens but no cost, in an authorized run of one model with catalog token
rates, is charged those tokens at the rates (#595); otherwise it is charged its estimate. A job
resumed after a restart carries no rates, and token counts too large to price fall back to the
estimate. Because prompt tokens are now charged, a run with a long prompt can settle above the
quote, which bounds output only. Existing
provider idempotency and handle behavior remain separate from this accounting capability;
this does not provide durable restart recovery or fix handle re-registration issue #290.

## Retention worksheet

The ordinary listed limit is 100,000 entries/32 MiB text; established pending entries
add at most 10,000 entries with four 512-byte fields each. Quarantine and metadata holds
share that combined 110,000-entry and 32 MiB + 20,480,000-byte ceiling. Moving a listed
uncertain entry into quarantine frees no combined capacity. Quarantine digests are full
32-byte identities; group session strings share an immutable owner across currencies.
Original open evidence remains charged even after an uncertain entry leaves the FIFO.

Metadata shell and identity arrays have at most 10,000 actual backing slots each.
Their capacity is checked after fallible exact reservation, before installing the new
buffers. The retained header bound is
`capacity(shells) * size_of::<Shell>() + capacity(indices) * size_of::<([u8; 32], u64)>()`;
statistics retain these bytes through vacancy. Admission can temporarily hold old plus
new arrays, each bounded by that same limit. Text is copied once into bounded owned
fields; caller-owned spare String/Vec capacity is compacted on admission. Finalization
moves those strings and writes inline Money, without growing either array.

Runner active invocation/serial tables and inactive metadata transfers are capped at
10,000 attempts. Each bounded provider/model identifier is at most 512 bytes, and the
scheduler key is at most 64 ASCII bytes. Registration incarnation proof is attached to
the existing registered job, not an independent map. Old active incarnations survive
only through bounded invocation guards. Existing host registration/handle inventories
retain their preexisting host-controlled lifetime contract; this change does not claim
a new global memory quota for every ProviderRunner payload.

## Current run-command resources

`BudgetState::from_usage(budgets, log, session)` constructs the host resource using conservative
admission spend, including finalized Actuals. Hosts that populate its public `spent` field
manually remain responsible for supplying that admission view rather than raw reporting totals.
`UsageSnapshot` exports ordinary listed rows: `listed` includes finalized Actual overlays, and
`write_csv_rows` paginates the same reserved-sequence merge as full listed CSV, skipping held
shells. An evicted uncertain row is retained in marker2 JSON and the separate quarantine CSV;
it does not masquerade as a listed row or consume a listed pagination offset. The existing
command page-size policy is unchanged by this integration.

## Scheduler requeues and provider generations

A fresh scheduler key abandons only obsolete inactive metadata owned by that JobId.
An older active invocation keeps its own permit until its outcome; unrelated JobIds retain
their holds. At the 10,000-attempt cap an exact inactive retry transfers its existing permit
rather than requesting another slot. Claimed-but-not-yet-transferred representations count
once. New identities still refuse before provider callbacks; foreign ledger retries preserve
the original capability for explicit restoration.

The landed provider-generation API remains authoritative: `Sent` reports actual sent key
and generation, `restore_generation` restores that generation, and accounting uses the sent
key while registration retains the scheduler base. A provider-reported failure advances via
`max(existing, captured_generation + 1)`; a lost reply resumes the same sent key. Strict active
exclusion applies to provider plus sent key, including runs without budgets, so the earlier
concurrent shared-key acceptance test is intentionally replaced by Busy/no-duplicate proof
and a controlled public restore/late-older-failure ordering regression. That host-restore
scenario is not claimed to be ordinary normally admitted concurrent same-key execution.
Both base and sent identities are retained in bounded attempt records; the existing strict
runner scheduler-base limit remains 64 ASCII bytes. The standalone `sent_key` normalization
API retains its broader deterministic input support.

## Delivery evidence and strict accounting

Provider failures use the landed whole-submit delivery proof boundary. A fresh reservation
can be released for pre-invocation cancellation or audited nonacceptance; Auth, UnsupportedInput,
Budget and other diagnostic names alone never establish that nothing was accepted. A returned
handle or earlier ambiguous submission keeps its monetary hold even if a later attempt proves
a local failure. Strict ledger ownership and live-capability checks still apply independently.

A currency-free metadata shell is only retained accounting capacity: reclaiming it after a
failed unknown-price invocation proves neither billing nor nonbilling and records no zero-cost
Actual. Completed output still carries its typed accounting result exactly once. See
[provider delivery contracts](providers.md) for audited LLM/native opt-in and conservative
legacy, Comfy and browser paths.

## What the provider really charged

A finished job is charged what its provider says it cost when the provider's public documentation
describes such a field and gives its price; otherwise the charge is an estimate, and is called one
(see `docs/decisions/2026-12-22-what-a-charge-is-based-on.md`). `providers::Usage::cost` carries it:

| Provider | Field | Price |
|---|---|---|
| Runway | the task's `cost.credits` ([API](https://docs.dev.runwayml.com/api)) | [0.01 USD a credit](https://docs.dev.runwayml.com/guides/pricing/) |
| Tripo | the finished task's `credits_consumed` (`consumed_credit` for one created with version 2) ([API](https://developers.tripo3d.ai/en/docs/task-query)) | [0.01 USD a credit](https://developers.tripo3d.ai/en/docs/billing) |
| Black Forest Labs | the receipt's `cost` in credits ([API](https://docs.bfl.ai/api-reference/)) | [0.01 USD a credit](https://docs.bfl.ai/quick_start/pricing) |
| xAI (chat) | `usage.cost_in_usd_ticks` ([cost tracking](https://docs.x.ai/developers/cost-tracking)) | 10,000,000,000 ticks a dollar |
| LiteLLM | the `x-litellm-response-cost` header | US dollars |

Read on 2026-12-23. From Tripo, Black Forest Labs and xAI a missing, zero, negative or absurd value
reads as nothing said, so the estimate stands: a reply can't make a paid job free. Their amounts are read as exact decimals and rounded up to a
micro-dollar. A server at a custom base URL is never believed about costs.

A settled charge notes what its amount is based on (`UsageEntry::basis`): `reported` by the provider,
`measured` from its token counts at the catalog's rates, or `confirmed` by a person from the
provider's records. No basis means an estimate. The estimate it was reserved at stays beside it as
`quoted`. Neither changes what a budget counts.

A job whose price isn't known has no amount at all. It is noted in the log's `unpriced` list just before it
is sent, so that a crash leaves the note: `unknown` until it finishes and `finished` when it ended without a
cost. If it is proven that the provider took nothing, the note is taken back. It is only ever counted. Free work
is never noted. The log also keeps the file name of each charged project, never its folder.

## What was spent

`usage.summary` (read-only: control channel, MCP, the in-canvas agent, and the app's Spending view)
adds the log up by `day`, `provider`, `model` or `project`, for the last `days` or from `from_ms` to
`to_ms`. Days are UTC unless `utc_offset_minutes` gives another calendar.

```json
{"id": "usage.summary", "params": {"by": "provider", "days": 30}}
```

- Every amount is in one currency; two currencies are never added or compared. Sums use the log's
  whole micros.
- Each amount is split into `charged` (the provider said so, or a person confirmed it), `estimated`
  (finished, NodeCraft's own figure), `running` (held for jobs still going) and `unresolved` (may
  have been billed). Together they are what budgets count.
- Jobs without a known price are counted beside the amounts (`unpriced_jobs`, and
  `unpriced_unresolved_jobs` for those that may still be at their provider).
- At most 500 rows; `rest` adds up the others, and `total` all of them. `unlisted` is older spending
  the log keeps only as a total: it no longer knows its day, model or project, so it is in no row.
- `price_drift` names models whose provider repeatedly charged more than 10 % more or less than
  quoted. Their catalog price is probably out of date.

## The agent's own chat model

The in-canvas agent asks its model outside of any run, so the host that sends the request says what came
of it (`RunHost::charge_agent_chat`, #1264). It goes into the same log, as a kind of its own:

- Its model is written as `agent-chat/<model>` and it belongs to no card. What a card's jobs of the same
  model usually cost isn't mixed up with a conversation. `usage.summary` gives the part of `total` that
  is the chat's as `agent_chat`.
- The amount is what the provider reports, else the tokens it counted at the catalog's rates. Without
  either it is a job without a known price, and the sidebar says before anything is asked that what the
  chat costs isn't in Spending.
- A request that got no answer, was cancelled on its way or was still out when the window closed is noted as
  one that may have been billed. One that was refused, or provably never left, isn't.
- It counts in the session, project and total caps. Nothing more is asked once one of them is used up.
- A server on this computer (Ollama, LM Studio) costs nothing and isn't written down.

## Billable-unit evidence

A provider may report how many of its own units it billed a job (fal's `X-Fal-Billable-Units`,
#437; Meshy's credits; Kling's units) without saying what they cost. `providers::Usage::billable_units` carries that count as a
`nodecraft_types::BillableUnits`: millionths of a unit, at most a billion units, a decimal string
in JSON. The run records it as `billable_units` on the job's `JobSettings` in the result's history
entry, beside the provider and model that give it meaning, and a result recorded after a restart
keeps it too. It is evidence, not money: it never settles a charge, enters the usage log, or
replaces the unknown-price job count a run is accepted with, so a `NoReportedCost` completion
stays unpriced. A missing or untrusted report leaves the field out and keeps the result. A
mapping layer (#489) should map units into this shape rather than into tokens or cost.

The field records what one result was billed, not a ledger to add up. A result the cache copies
onto another node carries no units, since nothing was billed for the copy. A result too large to
keep its settings drops them, units included. Duplicating a node copies its history as it is.

## Held results

A paid result the run can't keep on its card is held by the run host, not dropped (#369; see
`docs/decisions/2026-10-21-held-results.md`). Its charge is settled as for any finished job: it
is in the usage log once. Retrying, placing or discarding it never calls the provider and never
charges again. The run host's write-ahead refuses every new job that costs something, before it is sent, while
`MAX_HELD` results wait, and a free one while that many free results do. It runs for every job that
has no provider handle yet, priced or not. `run.held` says of each result whether it was paid for. A fanned step's jobs are held together as one result when the step can't be
recorded (#611).

A finished job whose step is still going has its result saved too, unlisted, until the step is
recorded or held (`docs/decisions/2026-12-22-paid-results-survive.md`). A job that failed here
although its provider accepted it keeps its unresolved charge, and its handle: the next run of its
card that asks for the same, or the next launch, follows it and settles that same charge. When the
provider has answered five times without giving the result (an expired link, a refused key; not a
rate limit or an overload, which say nothing about the job), the job is let go and its charge stays
unresolved for a person to decide.

A request whose reply was lost has no handle. A provider that answers a key it knows with the job it
has is asked under that key by the card's next run, after a restart too. At any other provider the
next run buys it again, under a key and a charge of its own, and so it does once the provider's API key or address
is another one than the request was sent with, for it may be at another account. The journal keeps a mark of that
key with each request, from which the key can't be told, and every launch and quote compares it with the one in
use, so it doesn't matter who changed the key and when. A batch item of a saved project whose job another program's log has
is bought under a key and a charge of its own too, as nothing says which key it was sent with; one that no log on this
computer knows is asked for under the key its partial result kept. A request saved by an earlier version has none: it isn't
known which account has it, and the question says so. A request of another key doesn't wait
for its provider or its project any more: its charge can be decided at once, and it is kept only for the warning.
`run.quote` lists such cards in `may_pay_again` (with `account_unknown` where nobody can tell), and in `asked_again` those whose requests are asked for under the
key they had, which buys nothing twice. The price question says so before anything is sent, and so do
`nodecraft-cli quote`, `run` and `batch`, which read it from the common spending record. The in-canvas agent waits
for a person's yes, in auto mode too
(`docs/decisions/2026-12-24-one-verdict-on-what-a-job-cost.md`).
