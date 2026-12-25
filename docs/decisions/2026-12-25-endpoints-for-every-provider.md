## 2026-12-25 · A custom endpoint for every provider that takes a key (#1271)

Only OpenAI chat, Anthropic chat and OpenAI Images could be sent to another server. Now every
provider with a key can, under the rules of
[custom base URLs](2026-11-03-custom-base-urls.md), which are unchanged.

- **The transport moves, not the adapter.** `providers::moved` wraps the HTTP client an adapter is
  built with: a request below one of the provider's own bases goes to the person's address with the
  rest of its path kept. Giving some twenty adapters a base URL each would have been as many chances
  to leave one request at the old host. Chat clients and OpenAI Images keep the setting they had.
- **The key goes there or nowhere.** A request with a credential that is below none of the bases is
  refused before it is sent, and one with a credential never follows a redirect (the text clients, which
  had a custom address before, still follow one on the same server); only a file that is
  read is followed to another host, without the credential. OpenAI's Realtime socket isn't an HTTP
  request, so that adapter is told the address itself. A conformance test
  runs each adapter's whole job this way and checks where every request went.
- **What doesn't carry over.** The adapter's checks on what comes back stay: one that takes files only
  from its provider's hosts refuses a server that gives out its own links. An exact stand-in works;
  relaxing those checks for other servers is left until someone needs it.
- **Not a repeat, not a price.** A moved adapter never resends a request whose reply was lost, also
  after a restart, and doesn't ask the server what a job will cost.
- **Who can't.** Amazon Bedrock, Google Cloud, Azure OpenAI and Comfy Cloud: their address is part of
  the credentials, of the signature, or a setting of its own. The panel says so
  (`custom_endpoints::fixed`), and a test keeps every catalog provider in one group or the other.
- **The panel lists few.** Thirty address fields would bury the three most used. It shows those, the
  ones that are set, and those of the provider chosen in the key form.
- **Not in the browser.** Its `fetch` may follow a redirect with a key; only OpenAI chat stays allowed.
