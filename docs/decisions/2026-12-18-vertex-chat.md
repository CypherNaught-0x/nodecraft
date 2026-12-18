## 2026-12-18 · Vertex AI chat speaks rig's Gemini wire, as a service account, without express-mode keys (#1151)

Follows [the rig-core decision](2026-11-06-llm-layer-rig.md) and
[Gemini images on Vertex AI](2026-10-23-vertex-gemini-images.md).

- **Through rig's Gemini wire, not a crate of its own.** `rig-core` 0.46 has no Vertex AI
  provider (it points to the separate `rig-vertexai` crate, a transport over Google's SDK, which
  would bring its own HTTP stack), but its `GenerateContent` wire builds Gemini's REST request
  and reads its replies, whole and `alt=sse`, and its decoder is written to be shared with
  Vertex AI. `Dialect::Gemini`
  (`crates/providers/src/llm/gemini.rs`) drives that wire over `RigHttp`, with our own URL (the
  wire's carries a `key=` query) and our own credential.
- **The shapes match; what differs is fixed in the body hook.** Checked against Vertex AI's
  function-calling reference and model pages on 2026-12-18: every content carries a `role` (the
  wire writes one), function calls and responses carry `id`, parts carry `thoughtSignature` and
  `thought`, tools carry `parametersJsonSchema`, and `usageMetadata` uses the same names
  (`promptTokenCount`, `candidatesTokenCount`, `thoughtsTokenCount`, `toolUsePromptTokenCount`).
  The body hook leaves out the fields the wire spells as `null`, the system instruction's role
  (ignored there) and `"thought": false`. Errors use Google's `{"error": {"status"}}` envelope and
  are mapped by status name.
- **`v1beta1`, not `v1`.** Vertex AI documents `functionCall.id` and `functionResponse.id` in
  `v1beta1` only ("Supported in the v1beta1 API for Gemini 3 and later models"); Gemini 3 needs
  them to pair parallel calls with their results, and Google's own SDKs default to `v1beta1`.
- **Thought signatures stay in NodeCraft's terms.** A signature belongs to the text or call part
  that carried it. The reply keeps it as a `Part::Opaque { dialect: Gemini }` holding
  `{"signature_of_previous_part": …}` right after that part, so `Part::ToolUse` and `Part::Text`
  stay what the agent and other dialects read; on the next turn the part goes back with its
  signature, through the wire's provider items. Thought summaries and anything else Gemini sends
  are kept whole as opaque parts. Another dialect drops them all, as with Claude's thinking.
- **Signed in as the stored service account.** The `google-cloud` account Veo, Cloud TTS and the
  Gemini image models use; its project is the request's project. The access token is fetched per
  request (held for its hour) and added by the transport as a secret header: it never reaches the
  crate, Debug output or an error message (a reply that echoed it would be scrubbed). A 401 drops
  the held token.
- **The location is a setting, `global` by default.** `[providers] google_cloud_location`, checked
  like Bedrock's Region (`validate_vertex_location`): `global`, served from
  `aiplatform.googleapis.com`, or a region code served from `{region}-aiplatform.googleapis.com`.
  The global endpoint serves the most models; the `us` and `eu` multi-regions use other hosts and
  aren't taken. The image adapters stay on `global`.
- **No express-mode API keys.** Vertex AI express mode serves a reduced set of Gemini models to
  an API key with no project, mainly as a trial path. Anyone with a key-only setup already has the
  Gemini API (`gemini-llm`, the same models with a `gemini` key), and a key in a URL query is one
  more place a secret could leak. An `Endpoint` of this dialect that carries a key is refused.
- **Usage pricing.** Google's Standard PayGo price for Gemini 3.8 Flash doubles on 2027-01-01 and
  is 10% higher off the global endpoint, so the catalog card is `by_usage`; replies report tokens,
  never a charge.
