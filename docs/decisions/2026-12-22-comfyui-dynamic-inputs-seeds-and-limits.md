## 2026-12-22 · ComfyUI: dynamic inputs, seed modes, tokens, and what a long or large run costs

Choices made while bringing the ComfyUI adapter and workflow card up to ComfyUI 0.49.

**Dynamic inputs are flattened, by type, not by node.** `/object_info` describes a dynamic input
(`COMFY_DYNAMICCOMBO_V3`, `COMFY_AUTOGROW_V3`, `COMFY_DYNAMICGROUP_V3`) with templates.
`nodecraft_comfy::NodeInfo::active` expands them for a node's current values into plain inputs
under the names the API format uses (`resize_type.width`, `images.image0`, `loras.0.strength`),
and conversion, checks, discovery, mapping and submission all work on that list. No node class is
named in the code. An input name may therefore hold dots; a node id may not, so
`<node>.<input>` still splits at the first dot. An input type NodeCraft doesn't know is passed
through as a connection, never guessed at. Whether an editor (UI) file saved a value for such an
input is read from the node's own list of inputs, which marks widgets; a default on the server's
description alone doesn't make a socket a widget.

**Seed modes belong to the workflow card.** This supersedes "Seeds are not re-randomised per run"
in [2026-10-23 · workflow card](2026-10-23-comfy-workflow-card.md). A mapped seed may carry a mode
parameter holding ComfyUI's own words (`fixed`, `randomize`, `increment`, `decrement`).

- The run picks the seed after admission, as [random seeds](2026-10-20-random-seeds.md) are: a
  random one is derived from the run, the node, the job and the name, so a retry sends the same.
- The parameter keeps the number the person set. The result's settings record the seed sent, with
  the mode `fixed`, so reusing them repeats the result. Counting modes also record the number they
  started from, and go on from the last number sent only while that one is unchanged.
- The last number sent is kept by the run host (`exec::run::SeedCounts`), shared by its runs, and
  taken up from the card's whole history when a run starts. A run's own copy of the canvas holds
  only the active result, two runs of a card can overlap, and a card inside a Technique records
  no result. Each number is recorded with its place in the order they were sent
  (`<mode>_order`), and the one with the highest place is the last: overlapping runs may finish,
  and a completed batch may list its jobs, in another order. The numbers themselves don't tell,
  since they wrap and can change direction. A failed run uses up its number. A batch item sent
  again under its old key takes its old number, which is
  [kept with the key](2026-10-20-batch-partial.md), and no new one.
- After a restart only saved results count, so a job still being followed from before it isn't
  counted until its result is recorded, and a card inside a Technique starts over: saving its count
  would put inner settings on the Technique's result, which nothing else needs.
- Any whole-number input ComfyUI offers the modes for can have one, signed ones included
  (`PrimitiveInt`). A drawn number isn't negative, since it may be wired into a seed.
- The mode is part of the card's identity and the drawn seed isn't, so drawing never makes a card
  stale.
- Mapping format 3 marks cards with a mode or a dotted input. Older cards are read as before, with
  every seed fixed.

**One address policy.** `providers::base_url::ServerUrl` checks every address a person sets, and
`may_send_key` says where a key may go: HTTPS, or plain HTTP to the local hosts listed in
[2026-11-03 · custom base URLs](2026-11-03-custom-base-urls.md). `BaseUrl` is a `ServerUrl` that
passes it. ComfyUI is useful without a token on any network, so an address that fails the test is
refused only while a token is stored for it, and one server can be allowed by name
(`allow_insecure_token`). The permission is a setting of that server, not a global switch, and a
new address starts without it. Setups that sent a token over HTTP to a named host stop working
until the person chooses; the message says how.

**Running time and queue time are separate.** A job's hour starts when the provider first reports
it running; a separate six hours covers its queue. `Provider::job_deadline_ms` lets an adapter
lift the first limit, and local ComfyUI does: nothing is billed by the minute there, and expiring
a render that is still working throws the work away. Hosted providers keep the hour.

**A partial download is a success with a warning.** A file over the size limit, or more files than
are fetched, used to fail the whole step after the work was done and, on Comfy Cloud, paid for. Now what fits is kept,
`Completed::notice` names what stayed behind and where, and the run raises `RunNotice::Partial`.
Only a run where nothing fits fails, as `ErrorKind::TooLarge`, which isn't retried.
