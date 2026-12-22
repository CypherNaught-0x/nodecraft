## 2026-12-22 · A ComfyUI server can be given the Comfy key for its partner nodes

**One key, turned on per server.** Partner nodes and Comfy Cloud take the same account key, so the
stored `comfy-cloud` key is used for both. It isn't sent to a server until the person turns
`send_comfy_key` on for that server, because whoever runs it can read the key. A new address
starts without it, like `allow_insecure_token`. Unlike that setting, this one never permits plain
HTTP to a host that isn't local: the server's token is the server's own secret, while this key
spends the person's money.

**The adapter must know that the person agreed to pay.** The quote learns of partner nodes from
the card or from the server's last node list, and either can miss one. The adapter sees the
server's current list, so it has the last word: `RunLimits::charged` (whether the admitted price
was anything but free) reaches it as `SubmitContext::charge_accepted`, and a workflow with a
partner node in a run quoted as free is refused before anything is uploaded. Any adapter that finds
out late that a job costs money can use the same flag.

**Failures end the job.** ComfyUI's submit is safe to repeat only where the server honours prompt
ids chosen by the client, and a new attempt after a failure is a new prompt that may pay again. So
a partner prompt's failure is `JobFailed`, whatever its cause, and a lost answer is resolved by
looking for the prompt on the server, never by sending it again. If the server can't be reached to
ask, the prompt is followed as if it had been queued, so a short outage doesn't lose a paid
result. The job's handle carries a mark (`comfy_partner_v1`), so this holds after a restart too.
Other workflows keep their retries.

**An old key helps only while the server remembers it.** [Nothing already paid for is bought
twice](2026-12-22-paid-results-survive.md) has a card's next run ask for a lost job under its old
key, which is right here too: the prompt's id comes from the key, and the server is searched for it
before anything is sent. But a restarted server has forgotten every prompt, and would run it again.
So an adapter can say that a job may be billed again (`Provider::may_bill_again`,
`SubmitContext::may_bill_again`). Its card then says so instead of promising a free second try, and
a prompt the server said it doesn't have is bought under a new key, with a charge of its own.

**Only ComfyUI's own queue and history say anything about a paid prompt.** ComfyUI answers both
addresses whatever it knows: a queue with both its lists, and an object that holds the prompt's
entry or is empty. Every other answer comes from something in front of it: a tunnel's 404, 502 or
530, a sign-in page or an error's JSON with HTTP 200. It counts as a lost connection: the prompt is
followed through it, and it uses up none of the tries after which a job is let go. The rule is in
one place (`partner::unheard`, with the strict parsing in `nodecraft_comfy`), so it holds while
following, at a launch, before sending and when stopping. Two answers stay what they are. A refused
token (401, 403) ends the run at once, because waiting doesn't mend it and the person has to know;
it does use up tries. An answer of ComfyUI's own that is too large to read can never be used. A
saved file that isn't found, or comes back as a page, keeps the prompt too, but does use up tries:
by then the server has answered. Free workflows keep the plain reading, except that JSON which is no
queue or history is an unreadable reply for them too, no longer an empty queue.

**A stop that comes too late keeps the result.** The adapter has no rule of its own for this: as at
every provider, [the job's own state decides](2026-12-22-a-cancel-never-drops-a-result.md), whether
the prompt had finished before the stop, or finishes after the interrupt because its last node was
already running. That holds for paid and free prompts alike.

**Paid doesn't depend on NodeCraft's key.** A server can have a key of its own, so every prompt sent
with a partner node counts as one that may have been paid for, and is sent, followed and marked the
same way, whether or not the key goes along. For a prompt found again under its earlier id, whose
workflow isn't read again, it follows from the run having been quoted as costing money: the key may
have been removed, or the keychain locked, since then.

**The key stays out of saved pictures.** ComfyUI's save nodes write the prompt and every entry of
`extra_data.extra_pnginfo` into the files. NodeCraft sends the key as `extra_data.api_key_comfy_org`,
next to both, and sends no `extra_pnginfo`. A run with a made-up key on ComfyUI 0.49.3 (core nodes
only) confirmed it: an `extra_pnginfo` entry turned up in the PNG, the key in neither the PNG nor
the server's queue and history. Some older versions list it in those two.

**What proves that nothing was spent.** With the key turned on for a server, a run that ends before
its prompt is sent, or that gets ComfyUI's own validation error (HTTP 400 with a typed `error`),
releases its charge. Every other answer, a redirect included, keeps it.

**A key that can't be used blocks only partner workflows.** With no key stored, or an address it
may not go to, the rest of the server works as before.

**No test runs a partner node.** They cost money; the tests use a scripted server.
