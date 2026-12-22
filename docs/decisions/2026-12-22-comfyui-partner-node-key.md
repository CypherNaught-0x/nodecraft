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

**A key that can't be used blocks only partner workflows.** With no key stored, or an address it
may not go to, the rest of the server works as before.

**No test runs a partner node.** They cost money; the tests use a scripted server.
